//! Finds the files in the content library that no instance uses anymore, and removes the ones that the user picks.
//!
//! Whether a file is used is decided from the files on disk instead of from the loaded instances, so an instance that
//! couldn't be loaded keeps its files too. If anything can't be read then nothing counts as unused.

use std::{collections::HashSet, ffi::OsStr, io::{Error, ErrorKind}, path::{Path, PathBuf}, sync::Arc, time::{Duration, SystemTime}};

use bridge::{instance::{ContentFolder, ContentType}, message::SyncFailure, storage::{StorageCleanResult, StorageReport, UnusedFile}};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use schema::content::ContentSource;
use strum::IntoEnumIterator;

use crate::{BackendState, fs::FileMetadata, mod_metadata::ModMetadataManager};

/// Newer files could belong to an installation that is still going on
const MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
struct UsedFiles {
    hashes: FxHashSet<[u8; 20]>,
    /// A CurseForge modpack has files that couldn't be looked up, so any CurseForge file might be one of them
    unknown_curseforge: bool,
}

struct LibraryFile {
    hash: [u8; 20],
    name: String,
    path: PathBuf,
    size: u64,
}

fn read_dir_if_exists(path: &Path) -> std::io::Result<Vec<std::fs::DirEntry>> {
    match std::fs::read_dir(path) {
        Ok(entries) => entries.collect(),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(Vec::new()),
        Err(error) => Err(Error::new(error.kind(), format!("Unable to read {}: {error}", path.display()))),
    }
}

/// Everything that the instances have installed, including the files of the modpacks in them
fn find_used(instances_dir: &Path, metadata: &Arc<ModMetadataManager>) -> std::io::Result<UsedFiles> {
    let mut files = Vec::new();
    for instance in read_dir_if_exists(instances_dir)? {
        let instance = instance.path();
        let folders = ContentFolder::iter().map(|folder| instance.join(".minecraft").join(folder.folder_name()))
            // The mods are here while the instance is running
            .chain([instance.join("original_mods")]);
        for folder in folders {
            for entry in read_dir_if_exists(&folder)? {
                let path = entry.path();
                // Follows links, and a link to nothing doesn't use any file
                match std::fs::metadata(&path) {
                    Ok(info) if info.is_file() => files.push(path),
                    Ok(_) => {},
                    Err(error) if error.kind() == ErrorKind::NotFound => {},
                    Err(error) => return Err(Error::new(error.kind(), format!("Unable to read {}: {error}", path.display()))),
                }
            }
        }
    }

    let summaries = files.par_iter().map(|path| {
        let hash = crate::verify_cache::sha1(path)
            .map_err(|error| Error::new(error.kind(), format!("Unable to read {}: {error}", path.display())))?;
        Ok((hash, metadata.get_path(path)))
    }).collect::<std::io::Result<Vec<_>>>()?;

    let mut used = UsedFiles::default();
    for (hash, summary) in summaries {
        used.hashes.insert(hash);
        if let Some(files) = summary.extra.modpack_files() {
            used.hashes.extend(files.iter().map(|file| file.hash));
        }
        if let ContentType::CurseforgeModpack { unknown_files, .. } = &summary.extra && !unknown_files.is_empty() {
            used.unknown_curseforge = true;
        }
    }
    Ok(used)
}

fn hash_from_name(path: &Path) -> Option<[u8; 20]> {
    let mut hash = [0; 20];
    hex::decode_to_slice(path.file_stem()?.to_str()?, &mut hash).ok()?;
    Some(hash)
}

/// When the file was put there. Copying a file on Windows keeps the time of its last change.
fn is_old(info: &std::fs::Metadata, now: SystemTime) -> bool {
    let newest = info.modified().ok().max(info.created().ok());
    newest.and_then(|time| now.duration_since(time).ok()).is_some_and(|age| age >= MIN_AGE)
}

fn find_unused(library: &Path, used: &UsedFiles, source: impl Fn(&[u8; 20]) -> ContentSource, now: SystemTime) -> std::io::Result<Vec<LibraryFile>> {
    let mut unused = Vec::new();
    for folder in read_dir_if_exists(library)? {
        for entry in read_dir_if_exists(&folder.path())? {
            let path = entry.path();
            // Anything else wasn't put there by the launcher
            let Some(hash) = hash_from_name(&path) else {
                continue;
            };
            let (Some(name), Ok(info)) = (path.file_name().and_then(OsStr::to_str), entry.metadata()) else {
                continue;
            };
            if !info.is_file() || !is_old(&info, now) || used.hashes.contains(&hash) {
                continue;
            }
            if used.unknown_curseforge && !matches!(source(&hash), ContentSource::ModrinthProject { .. } | ContentSource::ModrinthUnknown) {
                continue;
            }
            // Something else is the same file on disk, so removing this one wouldn't free anything
            if FileMetadata::new(&path).map_or(true, |file| file.number_of_links() > 1) {
                continue;
            }
            unused.push(LibraryFile { hash, name: name.to_owned(), size: info.len(), path });
        }
    }
    unused.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    Ok(unused)
}

/// The size of everything in a folder. Links are not followed, their files are counted where they are.
fn folder_size(path: &Path) -> u64 {
    walkdir::WalkDir::new(path).into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok())
        .map(|info| info.len())
        .sum()
}

fn can_download_again(source: &ContentSource) -> bool {
    matches!(source, ContentSource::ModrinthProject { .. } | ContentSource::ModrinthUnknown | ContentSource::CurseforgeProject { .. })
}

fn failure(error: Error) -> SyncFailure {
    log::error!("Unable to look for unused files: {error}");
    SyncFailure::Other(error.to_string().into())
}

fn panicked() -> SyncFailure {
    SyncFailure::Other("Internal error, see the log".into())
}

impl BackendState {
    fn find_unused_library_files(&self) -> std::io::Result<Vec<LibraryFile>> {
        let used = find_used(&self.directories.instances_dir, &self.mod_metadata_manager)?;
        let source = |hash: &[u8; 20]| self.mod_metadata_manager.read_content_sources().get(hash);
        find_unused(&self.directories.content_library_dir, &used, source, SystemTime::now())
    }

    pub async fn scan_storage(self: &Arc<Self>) -> Result<StorageReport, SyncFailure> {
        let backend = self.clone();
        tokio::task::spawn_blocking(move || {
            let directories = &backend.directories;
            let unused = backend.find_unused_library_files().map_err(failure)?;
            let unused = unused.into_par_iter().map(|file| {
                let name = backend.mod_metadata_manager.get_path(&file.path).name.clone();
                let source = backend.mod_metadata_manager.read_content_sources().get(&file.hash);
                UnusedFile { id: file.name.into(), name, size: file.size, can_download_again: can_download_again(&source) }
            }).collect();

            let sizes = [
                &directories.instances_dir,
                &directories.content_library_dir,
                &directories.assets_root_dir,
                &directories.libraries_dir,
                &directories.runtime_base_dir,
                &directories.metadata_dir,
                &directories.world_backups_dir,
                &directories.sync_backups_dir,
            ].into_par_iter().map(|folder| folder_size(folder)).collect::<Vec<_>>();

            Ok(StorageReport {
                instances: sizes[0],
                content_library: sizes[1],
                game_files: sizes[2..6].iter().sum(),
                backups: sizes[6..].iter().sum(),
                library_folder: directories.content_library_dir.is_dir().then(|| directories.content_library_dir.clone()),
                unused,
            })
        }).await.unwrap_or_else(|_| Err(panicked()))
    }

    /// Remove files from the content library, except for the ones that are used by now.
    ///
    /// Files that can't be downloaded again go to the recycle bin.
    pub async fn clean_storage(self: &Arc<Self>, files: Vec<Arc<str>>) -> Result<StorageCleanResult, SyncFailure> {
        let backend = self.clone();
        tokio::task::spawn_blocking(move || {
            let chosen: HashSet<&str> = files.iter().map(|file| &**file).collect();
            let mut result = StorageCleanResult::default();
            for file in backend.find_unused_library_files().map_err(failure)? {
                if !chosen.contains(file.name.as_str()) {
                    continue;
                }
                let source = backend.mod_metadata_manager.read_content_sources().get(&file.hash);
                let removed = if can_download_again(&source) {
                    std::fs::remove_file(&file.path)
                } else {
                    crate::fs::move_to_trash(&file.path)
                };
                match removed {
                    Ok(()) => {
                        result.removed += 1;
                        result.freed += file.size;
                    },
                    Err(error) => log::error!("Unable to remove {:?}: {error}", file.path),
                }
            }
            result.kept = chosen.len() - result.removed;
            log::info!("Removed {} unused files from the content library, kept {}", result.removed, result.kept);
            Ok(result)
        }).await.unwrap_or_else(|_| Err(panicked()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, content: &str) -> [u8; 20] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
        crate::fs::get_sha1_hash(path).unwrap()
    }

    fn add_to_library(library: &Path, content: &str) -> (PathBuf, [u8; 20]) {
        let temp = library.join("temp");
        let hash = write(&temp, content);
        let path = crate::fs::create_content_library_path(library, hash, Some("jar"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::rename(temp, &path).unwrap();
        (path, hash)
    }

    fn tomorrow() -> SystemTime {
        SystemTime::now() + MIN_AGE * 2
    }

    fn names(files: &[LibraryFile]) -> Vec<PathBuf> {
        files.iter().map(|file| file.path.clone()).collect()
    }

    #[test]
    fn keeps_files_that_an_instance_uses() {
        let dir = crate::fs::test_dir();
        let (library, instances) = (dir.join("library"), dir.join("instances"));
        for (index, content) in ["enabled", "disabled", "running", "pack"].into_iter().enumerate() {
            add_to_library(&library, content);
            let file = ["a/.minecraft/mods/a.jar", "a/.minecraft/mods/b.jar.disabled", "b/original_mods/c.jar", "b/.minecraft/resourcepacks/d.zip"][index];
            write(&instances.join(file), content);
        }
        let (unused, _) = add_to_library(&library, "unused");
        write(&library.join("ab/notes.txt"), "not from the launcher");

        let metadata = Arc::new(ModMetadataManager::load(dir.join("meta").into(), library.clone().into()));
        let used = find_used(&instances, &metadata).unwrap();
        assert_eq!(used.hashes.len(), 4);
        let found = find_unused(&library, &used, |_| ContentSource::Manual, tomorrow()).unwrap();
        assert_eq!(names(&found), [unused]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_new_and_linked_files() {
        let dir = crate::fs::test_dir();
        let (path, _) = add_to_library(&dir, "file");
        let used = UsedFiles::default();
        let find = |now| find_unused(&dir, &used, |_| ContentSource::Manual, now).unwrap().len();
        assert_eq!(find(SystemTime::now()), 0);
        assert_eq!(find(tomorrow()), 1);
        std::fs::hard_link(&path, dir.join("link")).unwrap();
        assert_eq!(find(tomorrow()), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unknown_modpack_files_keep_what_might_be_from_curseforge() {
        let dir = crate::fs::test_dir();
        let (_, from_modrinth) = add_to_library(&dir, "modrinth");
        add_to_library(&dir, "curseforge");
        let used = UsedFiles { unknown_curseforge: true, ..Default::default() };
        let source = |hash: &[u8; 20]| if *hash == from_modrinth {
            ContentSource::ModrinthProject { project_id: "a".into() }
        } else {
            ContentSource::CurseforgeProject { project_id: 1 }
        };
        let found = find_unused(&dir, &used, source, tomorrow()).unwrap();
        assert_eq!(found.iter().map(|file| file.hash).collect::<Vec<_>>(), [from_modrinth]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
