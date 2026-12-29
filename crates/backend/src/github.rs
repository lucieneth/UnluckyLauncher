//! The parts of GitHub that modpacks are published to and downloaded from.
//!
//! Players only need public addresses that have no request limit. The API is used with the token of the owner, which is
//! never sent anywhere else and never logged.

use std::{collections::{BTreeMap, HashMap}, io::{Read, Write}, path::Path, time::Duration};

use base64::Engine;
use bridge::modal_action::{ModalAction, ProgressTracker, ProgressTrackerFinishType};
use reqwest::{Method, StatusCode, header};
use schema::{github::GithubRepo, mrpack::{UNLUCKY_PACK_FILE_NAME, UNLUCKY_PACK_FORMAT_VERSION, UnluckyPackGithub}};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const INDEX_FILE_NAME: &str = "modrinth.index.json";
const ICON_FILE_NAME: &str = "icon.png";

/// GitHub refuses larger files
const MAX_FILE_BYTES: usize = 100 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Text is sent together with the list of files, since GitHub only allows a limited number of uploads for each hour
const MAX_INLINE_FILE_BYTES: usize = 1024 * 1024;
const MAX_INLINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TREE_ENTRIES: usize = 500;
const MAX_ATTEMPTS: usize = 5;
const MAX_RETRY_WAIT: Duration = Duration::from_secs(90);

#[derive(thiserror::Error, Debug)]
pub enum GithubError {
    #[error("Cancelled")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

impl From<String> for GithubError {
    fn from(value: String) -> Self {
        Self::Other(value)
    }
}

impl From<&str> for GithubError {
    fn from(value: &str) -> Self {
        Self::Other(value.to_owned())
    }
}

impl From<reqwest::Error> for GithubError {
    fn from(error: reqwest::Error) -> Self {
        log::warn!("Unable to reach GitHub: {error:?}");
        Self::Other("Unable to reach GitHub. Check your internet connection".into())
    }
}

/// The newest version of the pack in a repository
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub commit: String,
    /// Only the API can download it, with a token
    private: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Published {
    pub commit: String,
    pub changed: usize,
    pub removed: usize,
}

pub struct Github {
    client: reqwest::Client,
    token: Option<String>,
    api: String,
    website: String,
    archives: String,
}

struct Response {
    status: StatusCode,
    body: Vec<u8>,
}

impl Response {
    fn json(&self) -> Result<Value, GithubError> {
        serde_json::from_slice(&self.body).map_err(|_| "GitHub sent an unexpected response".into())
    }

    /// What GitHub says about a request that didn't work
    fn error(&self) -> GithubError {
        let body = serde_json::from_slice::<Value>(&self.body).unwrap_or_default();
        let message = body["message"].as_str().unwrap_or("no details");
        match self.status {
            StatusCode::UNAUTHORIZED => "GitHub doesn't accept the token. It may have expired".into(),
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND =>
                format!("The token has no access to the repository. It needs the permission to read and write contents (GitHub says: {message})").into(),
            status => format!("GitHub refused the request ({status}): {message}").into(),
        }
    }

    fn ok(self) -> Result<Self, GithubError> {
        if self.status.is_success() { Ok(self) } else { Err(self.error()) }
    }
}

fn string(value: &Value) -> Result<String, GithubError> {
    value.as_str().map(str::to_owned).ok_or_else(|| "GitHub sent an unexpected response".into())
}

/// Whether the launcher takes care of a file in the repository. Everything else in it belongs to the owner.
fn is_managed(path: &str) -> bool {
    matches!(path, INDEX_FILE_NAME | UNLUCKY_PACK_FILE_NAME | ICON_FILE_NAME) || path.starts_with("overrides/") || path.starts_with("client-overrides/")
}

fn blob_sha(content: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(format!("blob {}\0", content.len()));
    hasher.update(content);
    hex::encode(hasher.finalize())
}

fn inline_text(content: &[u8]) -> Option<&str> {
    if content.len() > MAX_INLINE_FILE_BYTES || content.contains(&0) {
        return None;
    }
    std::str::from_utf8(content).ok()
}

/// Finds the commit in the list of branches that git asks for before a clone. `None` if there are no commits yet.
fn parse_head(body: &[u8]) -> Result<Option<String>, GithubError> {
    let mut rest = body;
    while rest.len() >= 4 {
        let length = std::str::from_utf8(&rest[..4]).ok().and_then(|length| usize::from_str_radix(length, 16).ok())
            .ok_or("GitHub sent an unexpected response")?;
        if length < 4 {
            rest = &rest[4..];
            continue;
        }
        let line = rest.get(4..length).ok_or("GitHub sent an unexpected response")?;
        rest = &rest[length..];

        let line = String::from_utf8_lossy(line);
        let reference = line.split(['\0', '\n']).next().unwrap_or_default();
        if let Some((commit, "HEAD")) = reference.split_once(' ') && is_commit(commit) {
            return Ok(Some(commit.to_owned()));
        }
        if reference.ends_with(" capabilities^{}") {
            return Ok(None);
        }
    }
    Ok(None)
}

fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Github {
    pub fn new(client: reqwest::Client, token: Option<String>) -> Self {
        Self {
            client,
            token,
            api: "https://api.github.com".into(),
            website: "https://github.com".into(),
            archives: "https://codeload.github.com".into(),
        }
    }

    fn api_request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut request = self.client.request(method, format!("{}/repos/{path}", self.api))
            .header(header::ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        request
    }

    async fn api(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Response, GithubError> {
        for attempt in 1.. {
            let mut request = self.api_request(method.clone(), path).timeout(Duration::from_secs(300));
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().await?;
            let status = response.status();

            let wait = response.headers().get(header::RETRY_AFTER)
                .and_then(|seconds| seconds.to_str().ok()?.parse().ok()).map(Duration::from_secs);
            let body = response.bytes().await?.to_vec();
            if !status.is_success() {
                log::warn!("GitHub answered {status} to {method} {path}");
            }

            let limited = matches!(status, StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS) && wait.is_some();
            let failed = status.is_server_error() && method == Method::GET;
            if limited || failed {
                let wait = wait.unwrap_or(Duration::from_secs(2));
                if attempt < MAX_ATTEMPTS && wait <= MAX_RETRY_WAIT {
                    tokio::time::sleep(wait).await;
                    continue;
                }
                if limited {
                    return Err("GitHub doesn't allow more changes right now. Try again in an hour".into());
                }
            }
            return Ok(Response { status, body });
        }
        unreachable!()
    }

    /// The newest commit of the default branch
    pub async fn head(&self, repo: &GithubRepo) -> Result<Head, GithubError> {
        let response = self.client.get(format!("{}/{repo}/info/refs?service=git-upload-pack", self.website))
            .timeout(Duration::from_secs(10)).send().await?;
        match response.status() {
            status if status.is_success() => {
                let commit = parse_head(&response.bytes().await?)?.ok_or_else(|| format!("{repo} is still empty"))?;
                Ok(Head { commit, private: false })
            },
            // It could also be private
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                if self.token.is_none() {
                    return Err(format!("There is no public repository {repo} on GitHub").into());
                }
                let response = self.api(Method::GET, &format!("{repo}/commits/HEAD"), None).await?;
                if response.status == StatusCode::NOT_FOUND {
                    return Err(format!("There is no repository {repo} on GitHub, or your token has no access to it").into());
                }
                let commit = string(&response.ok()?.json()?["sha"])?;
                if !is_commit(&commit) {
                    return Err("GitHub sent an unexpected response".into());
                }
                Ok(Head { commit, private: true })
            },
            status => Err(format!("GitHub isn't available right now ({status})").into()),
        }
    }

    /// Download the pack as an ordinary modpack file, which knows where it came from
    pub async fn download(&self, repo: &GithubRepo, head: &Head, output: &Path, tracker: &ProgressTracker) -> Result<(), GithubError> {
        let request = if head.private {
            self.api_request(Method::GET, &format!("{repo}/zipball/{}", head.commit))
        } else {
            self.client.get(format!("{}/{repo}/zip/{}", self.archives, head.commit))
        };
        let mut response = request.send().await?;
        if !response.status().is_success() {
            return Err(format!("Unable to download {repo} from GitHub ({})", response.status()).into());
        }

        let mut archive = tempfile(output).map_err(|error| format!("Unable to save the download: {error}"))?;
        let mut downloaded = 0;
        while let Some(chunk) = response.chunk().await? {
            downloaded += chunk.len() as u64;
            if downloaded > MAX_ARCHIVE_BYTES {
                return Err(format!("{repo} is too large for a modpack").into());
            }
            archive.write_all(&chunk).map_err(|error| format!("Unable to save the download: {error}"))?;
            tracker.set_count(downloaded as usize / 1024);
        }

        let github = UnluckyPackGithub { repo: repo.clone(), commit: Some(head.commit.as_str().into()) };
        let output = output.to_path_buf();
        tokio::task::spawn_blocking(move || repack(archive, &output, &github)).await.map_err(|error| error.to_string())?
    }

    async fn blobs(&self, repo: &GithubRepo, commit_or_tree: &str) -> Result<HashMap<String, String>, GithubError> {
        let tree = self.api(Method::GET, &format!("{repo}/git/trees/{commit_or_tree}?recursive=1"), None).await?.ok()?.json()?;
        if tree["truncated"].as_bool() == Some(true) {
            return Err(format!("{repo} has too many files").into());
        }
        let entries = tree["tree"].as_array().ok_or("GitHub sent an unexpected response")?;
        entries.iter().filter(|entry| entry["type"] == "blob")
            .map(|entry| Ok((string(&entry["path"])?, string(&entry["sha"])?)))
            .filter(|entry: &Result<_, GithubError>| entry.as_ref().map_or(true, |(path, _)| is_managed(path)))
            .collect()
    }

    /// Check the token, and find the default branch
    pub async fn writable_branch(&self, repo: &GithubRepo) -> Result<String, GithubError> {
        let info = self.api(Method::GET, repo.as_str(), None).await?;
        if info.status == StatusCode::NOT_FOUND {
            return Err(format!("There is no repository {repo} on GitHub, or your token has no access to it").into());
        }
        let info = info.ok()?.json()?;
        if info["permissions"]["push"].as_bool() == Some(false) {
            return Err(format!("You aren't allowed to change {repo}").into());
        }
        string(&info["default_branch"])
    }

    async fn branch_head(&self, repo: &GithubRepo, branch: &str) -> Result<String, GithubError> {
        let path = format!("{repo}/git/ref/heads/{branch}");
        let mut response = self.api(Method::GET, &path, None).await?;
        // Nothing can be added to a repository without any commits in another way
        if matches!(response.status, StatusCode::CONFLICT | StatusCode::NOT_FOUND) {
            let name = repo.as_str().split('/').next_back().unwrap_or_default();
            let readme = format!("# {name}\n\nA modpack for [Unlucky Launcher](https://github.com/lucieneth/UnluckyLauncher). \
                To play it, choose *Add modpack*, *From GitHub* and enter `{repo}`.\n");
            self.api(Method::PUT, &format!("{repo}/contents/README.md"), Some(&json!({
                "message": "Add a description",
                "content": base64::engine::general_purpose::STANDARD.encode(readme),
            }))).await?.ok()?;
            response = self.api(Method::GET, &path, None).await?;
        }
        string(&response.ok()?.json()?["object"]["sha"])
    }

    /// Make the pack in the repository look like `files`, and only send what is different.
    ///
    /// `known` is the commit that this instance was last in sync with.
    pub async fn publish(
        &self,
        repo: &GithubRepo,
        branch: &str,
        files: &BTreeMap<String, Vec<u8>>,
        known: Option<&str>,
        message: &str,
        modal_action: &ModalAction,
    ) -> Result<Published, GithubError> {
        if let Some((path, _)) = files.iter().find(|(_, content)| content.len() > MAX_FILE_BYTES) {
            return Err(format!("{path} is larger than 100 MB, which GitHub doesn't allow").into());
        }

        let tracker = modal_action.push_tracker("Comparing with GitHub".into());
        let head = self.branch_head(repo, branch).await?;
        let remote = self.blobs(repo, &head).await?;

        // Somebody else could have changed the pack, which must not get lost
        match known {
            Some(known) if known == head => {},
            Some(known) => {
                if self.blobs(repo, known).await? != remote {
                    return Err(format!("The modpack in {repo} was changed by somebody else. Update from GitHub first, then publish again").into());
                }
            },
            None if remote.contains_key(INDEX_FILE_NAME) =>
                return Err(format!("{repo} already contains a modpack. Connect this instance to it and update first, or use another repository").into()),
            None => {},
        }

        let wanted = files.iter().map(|(path, content)| (path.clone(), blob_sha(content))).collect::<HashMap<_, _>>();
        let changed = files.iter().filter(|(path, _)| remote.get(*path) != wanted.get(*path)).collect::<Vec<_>>();
        let removed = remote.keys().filter(|path| !files.contains_key(*path)).collect::<Vec<_>>();
        tracker.set_finished(ProgressTrackerFinishType::Normal);
        if changed.is_empty() && removed.is_empty() {
            return Ok(Published { commit: head, changed: 0, removed: 0 });
        }

        let tracker = modal_action.push_tracker("Uploading changes".into());
        tracker.set_total(changed.len());

        let mut tree = head.clone();
        let mut entries = removed.iter().map(|path| json!({ "path": path, "mode": "100644", "type": "blob", "sha": null })).collect::<Vec<_>>();
        let mut inline_bytes = 0;
        let changed_count = changed.len();
        for (path, content) in changed {
            if modal_action.has_requested_cancel() {
                return Err(GithubError::Cancelled);
            }
            let mut entry = json!({ "path": path, "mode": "100644", "type": "blob" });
            if let Some(text) = inline_text(content) {
                inline_bytes += text.len();
                entry["content"] = text.into();
            } else {
                let blob = self.api(Method::POST, &format!("{repo}/git/blobs"), Some(&json!({
                    "content": base64::engine::general_purpose::STANDARD.encode(content),
                    "encoding": "base64",
                }))).await?.ok()?.json()?;
                entry["sha"] = string(&blob["sha"])?.into();
            }
            entries.push(entry);
            tracker.add_count(1);

            if inline_bytes >= MAX_INLINE_BYTES || entries.len() >= MAX_TREE_ENTRIES {
                tree = self.add_to_tree(repo, &tree, &mut entries).await?;
                inline_bytes = 0;
            }
        }
        if !entries.is_empty() {
            tree = self.add_to_tree(repo, &tree, &mut entries).await?;
        }

        if self.blobs(repo, &tree).await? != wanted {
            return Err("GitHub didn't receive all files correctly. Nothing was published, try again".into());
        }
        if modal_action.has_requested_cancel() {
            return Err(GithubError::Cancelled);
        }

        let commit = self.api(Method::POST, &format!("{repo}/git/commits"), Some(&json!({
            "message": message, "tree": tree, "parents": [head],
        }))).await?.ok()?.json()?;
        let commit = string(&commit["sha"])?;
        let update = self.api(Method::PATCH, &format!("{repo}/git/refs/heads/{branch}"), Some(&json!({ "sha": commit, "force": false }))).await?;
        update.ok()?;
        tracker.set_finished(ProgressTrackerFinishType::Normal);

        Ok(Published { commit, changed: changed_count, removed: removed.len() })
    }

    async fn add_to_tree(&self, repo: &GithubRepo, base: &str, entries: &mut Vec<Value>) -> Result<String, GithubError> {
        let body = json!({ "base_tree": base, "tree": std::mem::take(entries) });
        let tree = self.api(Method::POST, &format!("{repo}/git/trees"), Some(&body)).await?.ok()?.json()?;
        string(&tree["sha"])
    }
}

/// A file next to `output` that's gone as soon as it's closed
fn tempfile(output: &Path) -> std::io::Result<TempFile> {
    let path = output.with_extension("download");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&path)?;
    Ok(TempFile { file: Some(file), path })
}

struct TempFile {
    file: Option<std::fs::File>,
    path: std::path::PathBuf,
}

impl TempFile {
    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.file.as_mut().unwrap().write_all(bytes)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        self.file.take();
        _ = std::fs::remove_file(&self.path);
    }
}

/// Turn the archive of a repository into a modpack file with only the files that belong to the pack
fn repack(mut archive: TempFile, output: &Path, github: &UnluckyPackGithub) -> Result<(), GithubError> {
    let invalid = |error: zip::result::ZipError| format!("Unable to read the download from GitHub: {error}");
    let write_failed = |error: std::io::Error| format!("Unable to save the modpack: {error}");

    let mut zip = ZipArchive::new(archive.file.as_mut().unwrap()).map_err(invalid)?;
    let mut packed = ZipWriter::new(std::fs::File::create(output).map_err(write_failed)?);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).large_file(true);

    let mut has_index = false;
    let mut pack = json!({ "format_version": UNLUCKY_PACK_FORMAT_VERSION });
    let mut unpacked = 0;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(invalid)?;
        // Everything is in a folder with the name of the repository
        let Some((_, path)) = entry.name().split_once('/') else { continue };
        if !entry.is_file() || entry.is_symlink() || !is_managed(path) {
            continue;
        }
        let path = path.to_owned();
        has_index |= path == INDEX_FILE_NAME;

        let mut content = Vec::new();
        entry.take(MAX_UNPACKED_BYTES - unpacked + 1).read_to_end(&mut content).map_err(write_failed)?;
        unpacked += content.len() as u64;
        if unpacked > MAX_UNPACKED_BYTES {
            return Err("The repository is too large for a modpack".into());
        }

        if path == UNLUCKY_PACK_FILE_NAME {
            pack = serde_json::from_slice(&content).ok().filter(Value::is_object)
                .ok_or_else(|| format!("{UNLUCKY_PACK_FILE_NAME} in the repository can't be read"))?;
            continue;
        }
        packed.start_file(path, options).map_err(invalid)?;
        packed.write_all(&content).map_err(write_failed)?;
    }
    if !has_index {
        return Err(format!("{} doesn't contain a modpack", github.repo).into());
    }

    // A copy of the repository has to be updated from the copy, so what the file says about it doesn't matter
    pack["github"] = serde_json::to_value(github).map_err(|error| error.to_string())?;
    packed.start_file(UNLUCKY_PACK_FILE_NAME, options).map_err(invalid)?;
    packed.write_all(&serde_json::to_vec_pretty(&pack).map_err(|error| error.to_string())?).map_err(write_failed)?;
    packed.finish().map_err(invalid)?;
    Ok(())
}

/// The files of a modpack file, as they are stored in the repository
pub(crate) fn read_pack_files(pack: &Path, repo: &GithubRepo) -> Result<BTreeMap<String, Vec<u8>>, GithubError> {
    let invalid = |error: zip::result::ZipError| format!("Unable to read the pack: {error}");
    let mut zip = ZipArchive::new(std::fs::File::open(pack).map_err(|error| error.to_string())?).map_err(invalid)?;
    let mut files = BTreeMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(invalid)?;
        if !entry.is_file() || !is_managed(entry.name()) {
            continue;
        }
        let mut content = Vec::new();
        entry.read_to_end(&mut content).map_err(|error| error.to_string())?;
        files.insert(entry.name().to_owned(), content);
    }

    let pack = files.get_mut(UNLUCKY_PACK_FILE_NAME).ok_or("The pack is incomplete")?;
    let mut json = serde_json::from_slice::<Value>(pack).map_err(|error| error.to_string())?;
    json["github"] = json!({ "repo": repo.as_str() });
    *pack = serde_json::to_vec_pretty(&json).map_err(|error| error.to_string())?;
    Ok(files)
}

#[cfg(test)]
#[path = "github_tests.rs"]
mod tests;
