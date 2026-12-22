//! While the game runs, `mods` holds copies made by the launcher and the user's real folder is kept as `original_mods`.
//! The manifest records what the launcher put into `mods`, so files the game wrote itself can be kept afterwards.
//!
//! The copies of a finished session stay in `.unlucky_kept_mods`, and the next launch moves them back into place
//! instead of copying everything again. They are never hard linked to the user's files or the content library,
//! so a game that writes to one of its mods can't damage those.

use std::{collections::BTreeMap, io::ErrorKind, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

const MANIFEST_NAME: &str = ".unlucky_mods_session.json";
const ASIDE_NAME: &str = ".unlucky_old_mods";
pub const KEPT_NAME: &str = ".unlucky_kept_mods";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileStamp {
    len: u64,
    modified_ns: u64,
}

/// Where a mod in `mods` was copied from
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    sha1: String,
    /// State of the source file, None if the mod was unpacked from a modpack
    stamp: Option<FileStamp>,
}

impl Source {
    pub fn file(sha1: [u8; 20], path: &Path) -> std::io::Result<Self> {
        Ok(Self { sha1: hex::encode(sha1), stamp: Some(stamp(path)?) })
    }

    pub fn bytes(sha1: [u8; 20]) -> Self {
        Self { sha1: hex::encode(sha1), stamp: None }
    }
}

/// Mods by their path relative to `mods`, separated by `/`
pub type Sources = FxHashMap<String, Source>;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    created_ns: u64,
    files: BTreeMap<String, FileStamp>,
    #[serde(default)]
    sources: Sources,
    /// False for sandboxed games, which could tamper with a mod without it being noticed
    #[serde(default)]
    reusable: bool,
}

fn nanos(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

fn stamp(path: &Path) -> std::io::Result<FileStamp> {
    let metadata = std::fs::metadata(path)?;
    Ok(FileStamp {
        len: metadata.len(),
        modified_ns: metadata.modified().map(nanos).unwrap_or(0),
    })
}

fn list_files(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(folder) {
        let entry = entry?;
        if entry.file_type().is_file() && let Ok(relative) = entry.path().strip_prefix(folder) {
            files.push(relative.to_path_buf());
        }
    }
    Ok(files)
}

fn manifest_key(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/")
}

/// Forget the previous session. Must be called before the launcher starts filling `mods`.
pub fn clear_manifest(root: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(root.join(MANIFEST_NAME)) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Create `mods`, containing those of the `wanted` mods that are unchanged since the last session.
/// Returns their paths, all other mods still have to be copied.
pub fn create_mods_folder(root: &Path, mods: &Path, wanted: &Sources) -> std::io::Result<FxHashSet<String>> {
    let kept = root.join(KEPT_NAME);
    let mut reused = FxHashSet::default();

    if kept.exists() {
        match reuse_kept(&kept, mods, wanted) {
            Ok(paths) => reused = paths,
            Err(err) => {
                log::warn!("Unable to reuse mods of the last session, copying all of them: {err}");
                crate::fs::remove_dir_if_exists(mods)?;
            },
        }
        if let Err(err) = std::fs::remove_dir_all(&kept) {
            log::warn!("Unable to remove {kept:?}: {err}");
        }
    }

    std::fs::create_dir_all(mods)?;
    Ok(reused)
}

fn reuse_kept(kept: &Path, mods: &Path, wanted: &Sources) -> std::io::Result<FxHashSet<String>> {
    let manifest: Manifest = crate::fs::read_json(&kept.join("manifest.json")).map_err(std::io::Error::other)?;
    std::fs::rename(kept.join("mods"), mods)?;
    retain_mods(mods, |key, path| {
        Ok(wanted.contains_key(key) && wanted.get(key) == manifest.sources.get(key)
            && manifest.files.get(key) == Some(&stamp(path)?))
    })
}

/// Delete everything in `mods` that `keep` doesn't return true for
fn retain_mods(mods: &Path, keep: impl Fn(&str, &Path) -> std::io::Result<bool>) -> std::io::Result<FxHashSet<String>> {
    let mut retained = FxHashSet::default();
    for entry in walkdir::WalkDir::new(mods).min_depth(1).contents_first(true) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            // Only succeeds if nothing in it was retained
            _ = std::fs::remove_dir(entry.path());
        } else if entry.file_type().is_file() {
            let key = manifest_key(entry.path().strip_prefix(mods).map_err(std::io::Error::other)?);
            if keep(&key, entry.path())? {
                retained.insert(key);
            } else {
                std::fs::remove_file(entry.path())?;
            }
        } else {
            return Err(std::io::Error::other(format!("{:?} is a link", entry.path())));
        }
    }
    Ok(retained)
}

/// Keep the unchanged copies in `aside` for the next launch
fn keep_for_next_launch(root: &Path, aside: &Path, manifest: &Manifest) -> std::io::Result<()> {
    let kept = root.join(KEPT_NAME);
    crate::fs::remove_dir_if_exists(&kept)?;

    let retained = retain_mods(aside, |key, path| {
        Ok(manifest.sources.contains_key(key) && manifest.files.get(key) == Some(&stamp(path)?))
    })?;
    if retained.is_empty() {
        return std::fs::remove_dir_all(aside);
    }

    std::fs::create_dir(&kept)?;
    std::fs::rename(aside, kept.join("mods"))?;
    // Written last, the folder isn't used without it
    crate::fs::write_safe(&kept.join("manifest.json"), &serde_json::to_vec(manifest)?)
}

/// Record everything the launcher has put into `mods`. Must be called before the game starts.
pub fn write_manifest(root: &Path, mods: &Path, sources: Sources, reusable: bool) -> std::io::Result<()> {
    let mut files = BTreeMap::new();
    for relative in list_files(mods)? {
        files.insert(manifest_key(&relative), stamp(&mods.join(&relative))?);
    }
    let manifest = Manifest { created_ns: nanos(SystemTime::now()), files, sources, reusable };
    crate::fs::write_safe(&root.join(MANIFEST_NAME), &serde_json::to_vec(&manifest)?)
}

/// Put `original` back in place of `mods`. If `keep_game_files` is set, files that the game created
/// or changed are copied into it first. Nothing is deleted unless every earlier step succeeded.
pub fn restore(root: &Path, mods: &Path, original: &Path, keep_game_files: bool) -> std::io::Result<()> {
    let manifest: Option<Manifest> = match crate::fs::read_json(&root.join(MANIFEST_NAME)) {
        Ok(manifest) => Some(manifest),
        Err(err) => {
            // Either the game never started, or this session was started by an older version of the launcher
            log::info!("No usable mods session manifest: {err}");
            None
        },
    };

    if keep_game_files && mods.is_dir() {
        copy_game_files(manifest.as_ref(), mods, original)?;
    }

    let aside = move_aside(root, mods)?;
    if let Err(err) = std::fs::rename(original, mods) {
        if let Some(aside) = &aside {
            _ = std::fs::rename(aside, mods);
        }
        return Err(err);
    }

    if let Some(aside) = aside {
        if let Some(manifest) = &manifest && manifest.reusable && keep_game_files
            && let Err(err) = keep_for_next_launch(root, &aside, manifest)
        {
            log::warn!("Unable to keep mods for the next launch, they will be copied again: {err}");
        }
        if let Err(err) = crate::fs::remove_dir_if_exists(&aside) {
            log::warn!("Unable to remove {aside:?}, it will be removed after the next session: {err}");
        }
    }
    if let Err(err) = clear_manifest(root) {
        log::warn!("Unable to remove mods session manifest: {err}");
    }
    Ok(())
}

fn move_aside(root: &Path, mods: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut result = None;
    for i in 0..16 {
        let aside = root.join(format!("{ASIDE_NAME}{i}"));
        // Anything here is left over from an earlier restore, which had already kept the game's files
        if aside.exists() && std::fs::remove_dir_all(&aside).is_err() {
            continue;
        }
        result = Some(aside);
        break;
    }
    let Some(aside) = result else {
        return Err(ErrorKind::AlreadyExists.into());
    };
    match std::fs::rename(mods, &aside) {
        Ok(()) => Ok(Some(aside)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn copy_game_files(manifest: Option<&Manifest>, mods: &Path, original: &Path) -> std::io::Result<()> {
    let Some(manifest) = manifest else {
        // Without a manifest only Sinytra Connector's folder is known to belong to the game
        let connector = mods.join(".connector");
        if connector.is_dir() {
            let original_connector = original.join(".connector");
            std::fs::create_dir_all(&original_connector)?;
            crate::fs::copy_content_recursive(&connector, &original_connector, false, &|_, _| {})?;
        }
        return Ok(());
    };

    for relative in list_files(mods)? {
        let from = mods.join(&relative);
        let to = original.join(&relative);

        match manifest.files.get(&manifest_key(&relative)) {
            Some(recorded) => {
                if stamp(&from)? == *recorded {
                    continue;
                }
                // Changed by the game. If the original is gone, it came from a modpack or
                // the user removed it while playing, so it must not be brought back.
                let Ok(original_stamp) = stamp(&to) else {
                    continue;
                };
                // The user replaced it while playing, theirs wins
                if original_stamp.modified_ns > manifest.created_ns {
                    continue;
                }
            },
            None => {
                // Created by the game, unless the user added the same file while playing
                if to.exists() {
                    // An earlier attempt might have copied an older version of this file
                    continue;
                }
            },
        }

        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::fs::fastcopy(&from, &to, true, false)?;
        log::info!("Kept {relative:?}, which was written to the mods folder by the game");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::test_dir;

    struct Setup {
        root: PathBuf,
        mods: PathBuf,
        original: PathBuf,
    }

    fn setup() -> Setup {
        let root = test_dir();
        let mods = root.join("mods");
        let original = root.join("original_mods");
        for (path, content) in [("a.jar", "a"), ("removed.jar", "removed"), ("config.txt", "old")] {
            crate::fs::write_safe(&original.join(path), content.as_bytes()).unwrap();
            crate::fs::write_safe(&mods.join(path), content.as_bytes()).unwrap();
        }
        crate::fs::write_safe(&mods.join("from_modpack.jar"), b"pack").unwrap();
        write_manifest(&root, &mods, sources(&original), true).unwrap();
        Setup { root, mods, original }
    }

    /// The mods a launch would ask for, the hash is only compared so any will do
    fn sources(folder: &Path) -> Sources {
        let mut sources = Sources::default();
        for name in ["a.jar", "removed.jar"] {
            if let Ok(source) = Source::file([1; 20], &folder.join(name)) {
                sources.insert(name.into(), source);
            }
        }
        sources.insert("from_modpack.jar".into(), Source::bytes([2; 20]));
        sources
    }

    /// Start the next session like the launcher does, returns the reused mods in order
    fn next_launch(s: &Setup, wanted: impl FnOnce(&Path) -> Sources) -> Vec<String> {
        clear_manifest(&s.root).unwrap();
        std::fs::rename(&s.mods, &s.original).unwrap();
        let mut reused: Vec<_> = create_mods_folder(&s.root, &s.mods, &wanted(&s.original)).unwrap().into_iter().collect();
        reused.sort();
        assert_eq!(list_files(&s.mods).unwrap().len(), reused.len(), "nothing else may be in the folder");
        assert!(!s.root.join(KEPT_NAME).exists());
        reused
    }

    #[test]
    fn unchanged_mods_are_reused() {
        let s = setup();
        crate::fs::write_safe(&s.mods.join("sub/new.txt"), b"new").unwrap();
        restore(&s.root, &s.mods, &s.original, true).unwrap();

        assert_eq!(next_launch(&s, sources), ["a.jar", "from_modpack.jar", "removed.jar"]);
        assert_eq!(read(s.mods.join("a.jar")), "a");
        assert!(!s.mods.join("sub").exists());
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn mods_changed_by_the_game_are_not_reused() {
        let s = setup();
        std::fs::write(s.mods.join("a.jar"), "changed").unwrap();
        std::fs::write(s.mods.join("from_modpack.jar"), "changed").unwrap();
        restore(&s.root, &s.mods, &s.original, true).unwrap();
        assert_eq!(next_launch(&s, sources), ["removed.jar"]);
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn mods_changed_by_the_user_are_not_reused() {
        let s = setup();
        restore(&s.root, &s.mods, &s.original, true).unwrap();
        // Replaced, removed, and a new version of the modpack
        std::fs::write(s.mods.join("a.jar"), "updated").unwrap();
        std::fs::remove_file(s.mods.join("removed.jar")).unwrap();
        let reused = next_launch(&s, |original| {
            let mut wanted = sources(original);
            wanted.insert("from_modpack.jar".into(), Source::bytes([3; 20]));
            wanted
        });
        assert!(reused.is_empty(), "{reused:?}");
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn damaged_kept_mods_are_not_reused() {
        let s = setup();
        restore(&s.root, &s.mods, &s.original, true).unwrap();
        std::fs::write(s.root.join(KEPT_NAME).join("manifest.json"), "{").unwrap();
        assert!(next_launch(&s, sources).is_empty());

        // Changed while it was kept
        write_manifest(&s.root, &s.mods, sources(&s.original), true).unwrap();
        restore(&s.root, &s.mods, &s.original, true).unwrap();
        assert!(next_launch(&s, sources).is_empty());
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn reused_mods_are_independent_of_the_users_files() {
        let s = setup();
        restore(&s.root, &s.mods, &s.original, true).unwrap();
        next_launch(&s, sources);
        std::fs::write(s.mods.join("a.jar"), "changed").unwrap();
        assert_eq!(read(s.original.join("a.jar")), "a");
        std::fs::remove_dir_all(s.root).unwrap();
    }

    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn keeps_only_files_written_by_the_game() {
        let s = setup();
        std::fs::remove_file(s.original.join("removed.jar")).unwrap();
        std::fs::write(s.mods.join("config.txt"), "changed").unwrap();
        crate::fs::write_safe(&s.mods.join("sub/new.txt"), b"new").unwrap();

        restore(&s.root, &s.mods, &s.original, true).unwrap();

        assert_eq!(read(s.mods.join("a.jar")), "a");
        assert_eq!(read(s.mods.join("config.txt")), "changed");
        assert_eq!(read(s.mods.join("sub/new.txt")), "new");
        assert!(!s.mods.join("removed.jar").exists());
        assert!(!s.mods.join("from_modpack.jar").exists());
        let mut left: Vec<_> = std::fs::read_dir(&s.root).unwrap().map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, [KEPT_NAME, "mods"]);
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn sandboxed_files_are_not_kept() {
        let s = setup();
        std::fs::write(s.mods.join("new.jar"), "new").unwrap();
        write_manifest(&s.root, &s.mods, sources(&s.original), false).unwrap();
        restore(&s.root, &s.mods, &s.original, false).unwrap();
        assert!(!s.root.join(KEPT_NAME).exists());
        assert!(!s.mods.join("new.jar").exists());
        assert!(s.mods.join("removed.jar").exists());
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn failure_to_keep_a_file_deletes_nothing() {
        let s = setup();
        std::fs::write(s.mods.join("a.jar"), "changed").unwrap();
        crate::fs::write_safe(&s.mods.join("sub/new.txt"), b"new").unwrap();
        // A file where a folder is needed makes the copy fail
        std::fs::write(s.original.join("sub"), "in the way").unwrap();

        assert!(restore(&s.root, &s.mods, &s.original, true).is_err());
        assert_eq!(read(s.mods.join("sub/new.txt")), "new");
        assert!(s.original.join("removed.jar").exists());

        std::fs::remove_file(s.original.join("sub")).unwrap();
        restore(&s.root, &s.mods, &s.original, true).unwrap();
        assert_eq!(read(s.mods.join("sub/new.txt")), "new");
        assert_eq!(read(s.mods.join("a.jar")), "changed");
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn failed_swap_puts_mods_back() {
        let s = setup();
        std::fs::remove_dir_all(&s.original).unwrap();
        assert!(restore(&s.root, &s.mods, &s.original, false).is_err());
        assert!(s.mods.join("a.jar").exists());
        std::fs::remove_dir_all(s.root).unwrap();
    }

    #[test]
    fn restores_when_mods_is_missing() {
        let s = setup();
        std::fs::remove_dir_all(&s.mods).unwrap();
        restore(&s.root, &s.mods, &s.original, true).unwrap();
        assert!(s.mods.join("a.jar").exists());
        std::fs::remove_dir_all(s.root).unwrap();
    }
}
