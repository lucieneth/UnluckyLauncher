use std::{collections::HashMap, sync::{Arc, Mutex}};

use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

use super::*;

const TOKEN: &str = "test-token";

/// As much of GitHub as is needed to publish and download
#[derive(Default)]
struct FakeGithub {
    private: bool,
    head: Option<String>,
    blobs: HashMap<String, Vec<u8>>,
    /// Trees and commits
    trees: HashMap<String, BTreeMap<String, String>>,
    uploads: usize,
    next: usize,
}

impl FakeGithub {
    fn add_blob(&mut self, content: Vec<u8>) -> String {
        let sha = blob_sha(&content);
        self.blobs.insert(sha.clone(), content);
        sha
    }

    fn add_tree(&mut self, tree: BTreeMap<String, String>) -> String {
        self.next += 1;
        let sha = format!("{:040x}", self.next);
        self.trees.insert(sha.clone(), tree);
        sha
    }

    fn commit(&mut self, change: impl FnOnce(&mut Self, &mut BTreeMap<String, String>)) {
        let mut tree = self.head.as_ref().map(|head| self.trees[head].clone()).unwrap_or_default();
        change(self, &mut tree);
        self.head = Some(self.add_tree(tree));
    }

    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        self.trees[self.head.as_ref().unwrap()].iter().map(|(path, sha)| (path.clone(), self.blobs[sha].clone())).collect()
    }

    fn zip(&self, commit: &str) -> Vec<u8> {
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (path, sha) in &self.trees[commit] {
            zip.start_file(format!("pack-{commit}/{path}"), SimpleFileOptions::default()).unwrap();
            zip.write_all(&self.blobs[sha]).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn answer(&mut self, method: &str, path: &str, authorized: bool, body: &[u8]) -> (u16, Vec<u8>) {
        let json_answer = |status: u16, value: Value| (status, serde_json::to_vec(&value).unwrap());
        let body = serde_json::from_slice::<Value>(body).unwrap_or_default();
        if let Some(rest) = path.strip_prefix("/me/pack/") {
            assert!(!authorized, "The token was sent to a public address");
            if self.private {
                return (404, Vec::new());
            }
            if let Some(commit) = rest.strip_prefix("zip/") {
                return (200, self.zip(commit));
            }
            let head = self.head.as_ref().map_or(format!("{} capabilities^{{}}\0caps\n", "0".repeat(40)), |head| format!("{head} HEAD\0caps\n"));
            let service = "# service=git-upload-pack\n";
            return (200, format!("{:04x}{service}0000{:04x}{head}0000", service.len() + 4, head.len() + 4).into_bytes());
        }
        if !authorized {
            return json_answer(401, json!({ "message": "Bad credentials" }));
        }
        match (method, path.strip_prefix("/repos/me/pack").unwrap()) {
            ("GET", "") => json_answer(200, json!({ "default_branch": "main", "permissions": { "push": true } })),
            ("GET", "/commits/HEAD") => json_answer(200, json!({ "sha": self.head })),
            ("GET", "/git/ref/heads/main") => match &self.head {
                Some(head) => json_answer(200, json!({ "object": { "sha": head } })),
                None => json_answer(409, json!({ "message": "Git Repository is empty." })),
            },
            ("PUT", "/contents/README.md") => {
                let content = base64::engine::general_purpose::STANDARD.decode(body["content"].as_str().unwrap()).unwrap();
                self.commit(|github, tree| _ = tree.insert("README.md".into(), github.add_blob(content)));
                json_answer(201, json!({}))
            },
            ("POST", "/git/blobs") => {
                self.uploads += 1;
                let content = base64::engine::general_purpose::STANDARD.decode(body["content"].as_str().unwrap()).unwrap();
                json_answer(201, json!({ "sha": self.add_blob(content) }))
            },
            ("POST", "/git/trees") => {
                let mut tree = self.trees[body["base_tree"].as_str().unwrap()].clone();
                for entry in body["tree"].as_array().unwrap() {
                    let path = entry["path"].as_str().unwrap().to_owned();
                    if let Some(content) = entry["content"].as_str() {
                        self.uploads += 1;
                        let sha = self.add_blob(content.into());
                        tree.insert(path, sha);
                    } else if let Some(sha) = entry["sha"].as_str() {
                        assert!(self.blobs.contains_key(sha));
                        tree.insert(path, sha.into());
                    } else {
                        assert!(tree.remove(&path).is_some());
                    }
                }
                json_answer(201, json!({ "sha": self.add_tree(tree) }))
            },
            ("POST", "/git/commits") => {
                assert_eq!(body["parents"][0].as_str(), self.head.as_deref());
                let tree = self.trees[body["tree"].as_str().unwrap()].clone();
                json_answer(201, json!({ "sha": self.add_tree(tree) }))
            },
            ("PATCH", "/git/refs/heads/main") => {
                assert_eq!(body["force"], json!(false));
                self.head = Some(body["sha"].as_str().unwrap().into());
                json_answer(200, json!({}))
            },
            ("GET", path) if path.starts_with("/zipball/") => (200, self.zip(&path[9..])),
            ("GET", path) if path.starts_with("/git/trees/") => {
                let tree = &self.trees[path[11..].strip_suffix("?recursive=1").unwrap()];
                json_answer(200, json!({ "truncated": false, "tree": tree.iter()
                    .map(|(path, sha)| json!({ "path": path, "sha": sha, "type": "blob" })).collect::<Vec<_>>() }))
            },
            request => panic!("Unexpected request {request:?}"),
        }
    }
}

async fn serve(github: FakeGithub, token: Option<&str>) -> (Github, Arc<Mutex<FakeGithub>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(github));
    let shared = state.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = shared.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let head_end = loop {
                    if stream.read_buf(&mut request).await.unwrap() == 0 {
                        return;
                    }
                    if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let head = String::from_utf8(request[..head_end].to_vec()).unwrap();
                let header = |name: &str| head.lines().find_map(|line| {
                    let (key, value) = line.split_once(": ")?;
                    key.eq_ignore_ascii_case(name).then(|| value.to_owned())
                });
                let length = header("content-length").map_or(0, |length| length.parse().unwrap());
                while request.len() < head_end + length {
                    assert!(stream.read_buf(&mut request).await.unwrap() > 0);
                }
                let authorized = header("authorization").as_deref() == Some(&format!("Bearer {TOKEN}"));
                let mut line = head.split(' ');
                let (method, path) = (line.next().unwrap(), line.next().unwrap());
                let (status, body) = state.lock().unwrap().answer(method, path, authorized, &request[head_end..]);
                let head = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(&body).await.unwrap();
            });
        }
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut github = Github::new(client, token.map(str::to_owned));
    (github.api, github.website, github.archives) = (address.clone(), address.clone(), address);
    (github, state)
}

fn repo() -> GithubRepo {
    GithubRepo::parse("me/pack").unwrap()
}

fn pack(files: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
    let index: (&str, &[u8]) = (INDEX_FILE_NAME, b"{}");
    files.iter().copied().chain([index]).map(|(path, content)| (path.to_owned(), content.to_vec())).collect()
}

async fn publish(github: &Github, files: &BTreeMap<String, Vec<u8>>, known: Option<&str>) -> Result<Published, GithubError> {
    let branch = github.writable_branch(&repo()).await?;
    github.publish(&repo(), &branch, files, known, "Test", &ModalAction::default()).await
}

#[test]
fn finds_head() {
    let commit = "a".repeat(40);
    let line = format!("{commit} HEAD\0multi_ack symref=HEAD:refs/heads/main\n");
    let body = format!("001e# service=git-upload-pack\n0000{:04x}{line}0000", line.len() + 4);
    assert_eq!(parse_head(body.as_bytes()).unwrap(), Some(commit));
    assert!(parse_head(b"<html>Sign in</html>").is_err());
    assert!(parse_head(b"00ffshort").is_err());
}

#[test]
fn hashes_like_git() {
    assert_eq!(blob_sha(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
    assert_eq!(blob_sha(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
}

#[tokio::test]
async fn publishes_only_changes() {
    let (github, state) = serve(FakeGithub::default(), Some(TOKEN)).await;
    let first = publish(&github, &pack(&[("overrides/config/a.toml", b"a = 1"), ("overrides/mods/own.jar", b"PK\0\x01")]), None).await.unwrap();
    assert_eq!((first.changed, first.removed), (3, 0));
    assert_eq!(github.head(&repo()).await.unwrap(), Head { commit: first.commit.clone(), private: false });
    {
        let mut state = state.lock().unwrap();
        assert!(state.files().contains_key("README.md"));
        state.uploads = 0;
    }

    let second = pack(&[("overrides/config/a.toml", b"a = 2")]);
    let published = publish(&github, &second, Some(&first.commit)).await.unwrap();
    assert_eq!((published.changed, published.removed), (1, 1));
    {
        let state = state.lock().unwrap();
        assert_eq!(state.uploads, 1);
        let mut files = state.files();
        assert!(files.remove("README.md").is_some());
        assert_eq!(files, second);
    }

    let again = publish(&github, &second, Some(&published.commit)).await.unwrap();
    assert_eq!(again, Published { commit: published.commit, changed: 0, removed: 0 });
}

#[tokio::test]
async fn many_files_are_sent_in_parts() {
    let (github, state) = serve(FakeGithub::default(), Some(TOKEN)).await;
    let mut files = pack(&[]);
    files.extend((0..1200).map(|i| (format!("overrides/config/{i}.txt"), i.to_string().into_bytes())));
    publish(&github, &files, None).await.unwrap();
    assert_eq!(state.lock().unwrap().files().len(), files.len() + 1);
}

#[tokio::test]
async fn never_replaces_unknown_changes() {
    let (github, state) = serve(FakeGithub::default(), Some(TOKEN)).await;
    let first = publish(&github, &pack(&[]), None).await.unwrap();
    assert!(publish(&github, &pack(&[("icon.png", b"1")]), None).await.unwrap_err().to_string().contains("already contains"));

    // Files that don't belong to the pack can be changed at any time
    state.lock().unwrap().commit(|github, tree| _ = tree.insert("LICENSE".into(), github.add_blob(b"MIT".to_vec())));
    let second = publish(&github, &pack(&[("icon.png", b"1")]), Some(&first.commit)).await.unwrap();
    assert!(state.lock().unwrap().files().contains_key("LICENSE"));

    state.lock().unwrap().commit(|github, tree| _ = tree.insert("overrides/other.txt".into(), github.add_blob(b"x".to_vec())));
    let error = publish(&github, &pack(&[]), Some(&second.commit)).await.unwrap_err();
    assert!(error.to_string().contains("changed by somebody else"));
    assert!(state.lock().unwrap().files().contains_key("overrides/other.txt"));
}

#[tokio::test]
async fn wrong_token_is_explained() {
    let (github, _) = serve(FakeGithub::default(), Some("wrong")).await;
    assert!(publish(&github, &pack(&[]), None).await.unwrap_err().to_string().contains("doesn't accept the token"));
}

#[tokio::test]
async fn downloads_public_and_private_packs() {
    for private in [false, true] {
        let mut fake = FakeGithub { private, ..Default::default() };
        fake.commit(|github, tree| {
            for (path, content) in [(INDEX_FILE_NAME, "{}"), ("README.md", "Hi"), ("src/overrides/no.txt", "no"), ("overrides/config/a.toml", "a"),
                (UNLUCKY_PACK_FILE_NAME, r#"{"format_version":1,"missing":["x"],"github":{"repo":"somebody/else"}}"#)] {
                let blob = github.add_blob(content.into());
                tree.insert(path.into(), blob);
            }
        });
        let (github, _) = serve(fake, private.then_some(TOKEN)).await;
        let head = github.head(&repo()).await.unwrap();
        assert_eq!(head.private, private);

        let dir = crate::fs::test_dir();
        let output = dir.join("pack.mrpack");
        let tracker = ModalAction::default().push_tracker("".into());
        github.download(&repo(), &head, &output, &tracker).await.unwrap();
        assert!(!output.with_extension("download").exists());

        let pack = crate::share::read_unlucky_pack(&output).unwrap().unwrap();
        assert_eq!(pack.missing.len(), 1);
        let link = pack.github.unwrap();
        assert_eq!((link.repo, link.commit.as_deref()), (repo(), Some(&*head.commit)));

        // The commit is only known after publishing, so it's not in the files
        let files = read_pack_files(&output, &repo()).unwrap();
        assert_eq!(files.keys().collect::<Vec<_>>(), [INDEX_FILE_NAME, "overrides/config/a.toml", UNLUCKY_PACK_FILE_NAME]);
        assert!(!String::from_utf8_lossy(&files[UNLUCKY_PACK_FILE_NAME]).contains("commit"));
    }
}

#[tokio::test]
async fn refuses_other_repositories() {
    let mut fake = FakeGithub::default();
    fake.commit(|github, tree| _ = tree.insert("README.md".into(), github.add_blob(b"Hi".to_vec())));
    let (github, _) = serve(fake, None).await;
    let head = github.head(&repo()).await.unwrap();
    let dir = crate::fs::test_dir();
    let tracker = ModalAction::default().push_tracker("".into());
    let error = github.download(&repo(), &head, &dir.join("pack.mrpack"), &tracker).await.unwrap_err();
    assert!(error.to_string().contains("doesn't contain a modpack"));

    let (github, _) = serve(FakeGithub::default(), None).await;
    assert!(github.head(&repo()).await.unwrap_err().to_string().contains("still empty"));
    let (github, _) = serve(FakeGithub { private: true, ..Default::default() }, None).await;
    assert!(github.head(&repo()).await.unwrap_err().to_string().contains("no public repository"));
}
