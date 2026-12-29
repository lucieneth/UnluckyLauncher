use super::*;

fn file(sha1: &str) -> SyncedFile {
    SyncedFile { sha1: sha1.into(), disabled: false, id: None }
}

fn module(sha1: &str, id: &str) -> SyncedFile {
    SyncedFile { id: Some(id.into()), ..file(sha1) }
}

fn files(files: &[(&str, SyncedFile)]) -> Files {
    files.iter().map(|(key, file)| ((*key).to_owned(), file.clone())).collect()
}

fn disk(files: &[(&str, &str, bool)]) -> HashMap<String, DiskFile> {
    files.iter().map(|(key, sha1, disabled)| ((*key).to_owned(), DiskFile { sha1: (*sha1).into(), disabled: *disabled, keep: false })).collect()
}

fn plan(base: &Files, new: &Files, disk: &HashMap<String, DiskFile>) -> Plan {
    plan_update(base, new, disk, &BTreeMap::new(), |key| PERSONAL_FILES.contains(&key))
}

fn write(files: &[(&str, bool)]) -> BTreeMap<String, bool> {
    files.iter().map(|(key, disabled)| ((*key).to_owned(), *disabled)).collect()
}

#[test]
fn updates_adds_and_removes() {
    let base = files(&[("config/a.toml", file("1")), ("config/b.toml", file("1")), ("mods/old.jar", module("1", "old"))]);
    let new = files(&[("config/a.toml", file("2")), ("config/b.toml", file("1")), ("mods/new.jar", module("1", "new"))]);
    let on_disk = disk(&[("config/a.toml", "1", false), ("config/b.toml", "1", false), ("mods/old.jar", "1", false)]);
    assert_eq!(plan(&base, &new, &on_disk), Plan {
        remove: vec!["mods/old.jar".into()],
        write: write(&[("config/a.toml", false), ("mods/new.jar", false)]),
        ..Default::default()
    });
    assert_eq!(plan(&new, &new, &disk(&[("config/a.toml", "2", false), ("config/b.toml", "1", false), ("mods/new.jar", "1", false)])), Plan::default());
}

#[test]
fn keeps_changes_of_the_player() {
    let base = files(&[("config/a.toml", file("1")), ("config/b.toml", file("1")), ("config/gone.toml", file("1")), ("config/deleted.toml", file("1"))]);
    let new = files(&[("config/a.toml", file("1")), ("config/b.toml", file("2")), ("config/deleted.toml", file("1"))]);
    let on_disk = disk(&[("config/a.toml", "own", false), ("config/b.toml", "own", false), ("config/gone.toml", "own", false)]);
    assert_eq!(plan(&base, &new, &on_disk), Plan {
        back_up: vec!["config/b.toml".into()],
        write: write(&[("config/b.toml", false)]),
        ..Default::default()
    });
}

#[test]
fn can_continue_after_an_interruption() {
    let base = files(&[("config/a.toml", file("1")), ("config/b.toml", file("1"))]);
    let new = files(&[("config/a.toml", file("2")), ("config/b.toml", file("2"))]);
    assert_eq!(plan(&base, &new, &disk(&[("config/a.toml", "2", false), ("config/b.toml", "1", false)])), Plan {
        write: write(&[("config/b.toml", false)]),
        ..Default::default()
    });
}

#[test]
fn personal_and_shared_files_are_never_replaced() {
    let base = files(&[("options.txt", file("1")), ("servers.dat", file("1")), ("config/shared.toml", file("1")), ("config/removed.toml", file("1"))]);
    let new = files(&[("options.txt", file("2")), ("config/shared.toml", file("2"))]);
    let mut on_disk = disk(&[("options.txt", "1", false), ("servers.dat", "1", false), ("config/shared.toml", "1", false), ("config/removed.toml", "1", false)]);
    on_disk.get_mut("config/shared.toml").unwrap().keep = true;
    on_disk.get_mut("config/removed.toml").unwrap().keep = true;
    assert_eq!(plan(&base, &new, &on_disk), Plan::default());
    assert_eq!(plan(&Files::new(), &new, &HashMap::new()).write, write(&[("config/shared.toml", false), ("options.txt", false)]));
}

#[test]
fn disabled_mods_stay_disabled() {
    let base = files(&[("mods/a.jar", module("1", "a")), ("mods/b-1.jar", module("1", "b")), ("mods/c.jar", module("1", "c"))]);
    let mut new = files(&[("mods/a.jar", module("2", "a")), ("mods/b-2.jar", module("2", "b")), ("mods/c.jar", module("1", "c"))]);
    let on_disk = disk(&[("mods/a.jar", "1", true), ("mods/b-1.jar", "1", true), ("mods/c.jar", "1", false)]);
    // The owner can still disable one
    new.get_mut("mods/c.jar").unwrap().disabled = true;
    assert_eq!(plan(&base, &new, &on_disk), Plan {
        remove: vec!["mods/b-1.jar".into()],
        write: write(&[("mods/a.jar", true), ("mods/b-2.jar", true)]),
        toggle: write(&[("mods/c.jar", true)]),
        ..Default::default()
    });
}

#[test]
fn own_version_of_a_mod_makes_room() {
    let base = files(&[("mods/a-1.jar", module("1", "a"))]);
    let new = files(&[("mods/a-3.jar", module("3", "a"))]);
    let own = BTreeMap::from([("mods/a-2.jar".to_owned(), Arc::from("a")), ("mods/mine.jar".to_owned(), Arc::from("mine"))]);
    let result = plan_update(&base, &new, &HashMap::new(), &own, |_| false);
    assert_eq!(result.back_up, ["mods/a-2.jar"]);
    // Mods aren't touched as long as the pack stays the same
    assert_eq!(plan_update(&base, &base, &HashMap::new(), &own, |_| false), Plan::default());
}

#[test]
fn paths_survive_a_round_trip() {
    for path in ["mods/a.jar", "resourcepacks/a.zip", "config/deep/a.toml", "options.txt"] {
        assert_eq!(key(&instance_path(path, false).unwrap()), path);
        assert_eq!(key(&instance_path(path, true).unwrap()), path);
    }
    assert!(instance_path("../outside", false).is_none());
}

#[test]
fn applies_to_the_folder() {
    let root = crate::fs::test_dir();
    let game = root.join(".minecraft");
    let directories = InstanceContentDirectories {
        dot_minecraft: game.as_path().into(),
        content_folders: enum_map::EnumMap::from_fn(|folder: ContentFolder| Arc::from(game.join(folder.folder_name()))),
    };
    let put = |path: &str, content: &str| {
        std::fs::create_dir_all(game.join(path).parent().unwrap()).unwrap();
        std::fs::write(game.join(path), content).unwrap();
    };
    put("mods/a-1.jar.disabled", "a1");
    put("mods/b.jar", "b1");
    put("mods/mine.jar", "mine");
    put("config/a.toml", "own");
    put("options.txt", "own");

    let sha1 = |content: &str| {
        use sha1::Digest;
        hex::encode(sha1::Sha1::digest(content))
    };
    let base = files(&[("mods/a-1.jar", module(&sha1("a1"), "a")), ("mods/b.jar", module(&sha1("b1"), "b")), ("config/a.toml", file(&sha1("1")))]);
    let new = files(&[("mods/a-2.jar", module(&sha1("a2"), "a")), ("config/a.toml", file(&sha1("2"))), ("config/new/b.toml", file(&sha1("b")))]);
    let on_disk = scan_disk(&directories, &root, base.keys().chain(new.keys()).cloned()).unwrap();
    assert!(on_disk["mods/a-1.jar"].disabled && !on_disk["mods/a-1.jar"].keep);

    let plan = plan(&base, &new, &on_disk);
    let sources = [("mods/a-2.jar", "a2"), ("config/a.toml", "2"), ("config/new/b.toml", "b")].into_iter()
        .map(|(key, content)| (key.to_owned(), UnpackSource::Bytes(content.as_bytes().into()))).collect();
    let backup = root.join("backup");
    let applied = apply_plan(&plan, &directories, &on_disk, &sources, &backup).unwrap();
    assert_eq!(applied, Applied { written: 3, removed: 2, backed_up: 1 });

    let read = |path: &str| std::fs::read_to_string(game.join(path)).ok();
    assert_eq!(read("mods/a-2.jar.disabled").as_deref(), Some("a2"));
    assert_eq!(read("mods/a-1.jar.disabled"), None);
    assert_eq!(read("mods/b.jar"), None);
    assert_eq!(read("mods/mine.jar").as_deref(), Some("mine"));
    assert_eq!(read("config/a.toml").as_deref(), Some("2"));
    assert_eq!(read("config/new/b.toml").as_deref(), Some("b"));
    assert_eq!(read("options.txt").as_deref(), Some("own"));
    assert_eq!(std::fs::read_to_string(backup.join("config/a.toml")).unwrap(), "own");
}

#[test]
fn state_is_saved() {
    let root = crate::fs::test_dir();
    assert!(SyncState::read(&root).is_none());
    let state = SyncState { repo: GithubRepo::parse("me/pack").unwrap(), commit: Some("abc".into()), files: files(&[("mods/a.jar", module("1", "a"))]), published: None };
    state.write(&root).unwrap();
    let read = SyncState::read(&root).unwrap();
    assert_eq!((read.repo, read.commit, read.files), (state.repo, state.commit, state.files));
}

#[test]
fn remembers_what_was_published() {
    let set = |paths: &[&str]| paths.iter().map(|path| Arc::from(*path)).collect();
    let request = ShareRequest {
        name: "Pack".into(), version: "1.2".into(), summary: None,
        selection: bridge::share::ShareSelection {
            content: set(&["mods/a.jar"]), bundled: set(&["mods/own.jar.disabled"]), settings: set(&["config/a"]),
            skipped: set(&["options.txt", "mods/no.jar"]), ..Default::default()
        },
    };
    let published = published_pack(&request);
    for path in ["mods/a.jar", "mods/a.jar.disabled", "mods/own.jar", "config/a"] {
        assert_eq!(published.is_included(path), Some(true), "{path}");
    }
    assert_eq!(published.is_included("options.txt"), Some(false));
    assert_eq!(published.is_included("mods/new.jar"), None);
}
