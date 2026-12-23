use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Arc, time::SystemTime};

use bridge::{message::{SyncState, SyncTargetState}, safe_path::SafePath};
use once_cell::sync::Lazy;
use relative_path::PathExt;
use rustc_hash::FxHashMap;
use schema::{backend_config::SyncTargets, instance::InstanceConfiguration};

use crate::{directories::LauncherDirectories, BackendStateInstances};

/// Link the shared folders to an instance and copy the newest files to it. Returns what went wrong.
/// Without `copy_files` nothing that is already there is replaced
pub fn apply_to_instance(sync_targets: &SyncTargets, directories: &LauncherDirectories, dot_minecraft: Arc<Path>, copy_files: bool, instances: &mut BackendStateInstances) -> Vec<String> {
    let mut errors = Vec::new();
    _ = std::fs::create_dir_all(&dot_minecraft);

    remove_old_links(sync_targets, &directories.synced_dir, &dot_minecraft, &mut errors);

    for file_target in sync_targets.files.iter().filter(|_| copy_files) {
        if &**file_target == "options.txt" {
            let fallback = &directories.synced_dir.join("fallback_options.txt");
            let target = dot_minecraft.join("options.txt");
            let combined = create_combined_options_txt(fallback, &target, instances);
            // Nothing could be read, so there is nothing better to write either
            if combined.is_empty() {
                continue;
            }
            for path in [fallback, &target] {
                if let Err(error) = crate::fs::write_safe(path, combined.as_bytes()) {
                    errors.push(format!("Unable to sync options.txt: {error}"));
                }
            }
        } else if let Some(path) = SafePath::new(file_target) {
            if let Some(latest) = find_latest(&path, instances) {
                let target = path.to_path(&dot_minecraft);
                if latest != target {
                    if let Some(parent) = target.parent() {
                        _ = std::fs::create_dir_all(parent);
                    }
                    if let Err(error) = crate::fs::fastcopy(&latest, &target, true, false) {
                        errors.push(format!("Unable to sync {file_target}: {error}"));
                    }
                }
            }
        } else {
            log::warn!("Skipping file sync target because it is not a safe path: {}", file_target);
        }
    }

    for folder_target in sync_targets.folders.iter() {
        let Some(path) = SafePath::new(folder_target) else {
            log::warn!("Skipping folder sync target because it is not a safe path: {}", folder_target);
            continue;
        };

        let target_dir = path.to_path(&directories.synced_dir);
        let path = path.to_path(&dot_minecraft);

        if !path.exists() || std::fs::remove_dir(&path).is_ok() {
            _ = std::fs::create_dir_all(&target_dir);
            if let Some(parent) = path.parent() {
                _ = std::fs::create_dir_all(parent);
            }
            // A link whose shared folder was missing works again now
            if !linking::is_targeting(&target_dir, &path) && let Err(error) = linking::link_dir(&target_dir, &path) {
                errors.push(format!("Unable to sync the folder {folder_target}: {error}"));
            }
        }
    }

    errors
}

/// Remove the links to shared folders that aren't synced (anymore)
fn remove_old_links(sync_targets: &SyncTargets, synced_dir: &Path, dot_minecraft: &Path, errors: &mut Vec<String>) {
    let mut dir_iterator = walkdir::WalkDir::new(dot_minecraft).min_depth(1).into_iter();
    while let Some(Ok(entry)) = dir_iterator.next() {
        let is_dir = entry.file_type().is_dir();
        // This is also true for junctions
        let is_link = entry.file_type().is_symlink();
        if !is_dir && !is_link {
            continue;
        }

        let relative = entry.path().relative_to(dot_minecraft).ok().and_then(|relative| SafePath::from_relative_path(&relative));
        let shared = relative.as_ref().map(|relative| relative.to_path(synced_dir));
        let (Some(relative), Some(shared)) = (relative, shared) else {
            if is_dir {
                dir_iterator.skip_current_dir();
            }
            continue;
        };

        let is_synced = sync_targets.folders.contains(relative.as_str());
        if is_dir && (is_synced || !shared.is_dir()) {
            dir_iterator.skip_current_dir();
        } else if is_link && !is_synced && linking::is_targeting(&shared, entry.path())
            && let Err(error) = unlink(&relative, &shared, entry.path())
        {
            errors.push(format!("Unable to stop syncing the folder {}: {error}", relative.as_str()));
        }
    }
}

fn find_latest(filename: &SafePath, instances: &mut BackendStateInstances) -> Option<PathBuf> {
    let mut candidates = Vec::new();

    for instance in instances.instances.iter_mut() {
        if !instance.configuration.get().syncs(filename.as_str()) {
            continue;
        }

        let path = filename.to_path(&instance.dot_minecraft_path);

        if let Ok(metadata) = std::fs::metadata(&path) {
            let mut time = SystemTime::UNIX_EPOCH;

            if let Ok(created) = metadata.created() {
                time = time.max(created);
            }
            if let Ok(modified) = metadata.modified() {
                time = time.max(modified);
            }

            candidates.push((time, path));
        }
    }

    // A file that was destroyed by a crash is often the newest one, and must not replace the good ones
    candidates.sort_by(|(a, _), (b, _)| b.cmp(a));
    candidates.into_iter().map(|(_, path)| path).find(|path| {
        std::fs::read(path).is_ok_and(|content| !crate::sync_backup::is_damaged(filename.as_str(), &content))
    })
}

fn create_combined_options_txt(fallback: &Path, current: &Path, instances: &mut BackendStateInstances) -> String {
    let mut values = read_options_txt(fallback);

    let mut paths = Vec::new();

    for instance in instances.instances.iter_mut() {
        if !instance.configuration.get().syncs("options.txt") {
            continue;
        }

        let mut path = instance.dot_minecraft_path.to_path_buf();
        path.push("options.txt");

        let mut time = SystemTime::UNIX_EPOCH;

        if let Ok(metadata) = std::fs::metadata(&path) {
            if let Ok(created) = metadata.created() {
                time = time.max(created);
            }
            if let Ok(modified) = metadata.modified() {
                time = time.max(modified);
            }
        }

        paths.push((time, path));
    }

    paths.sort_by_key(|(time, _)| *time);

    for (_, path) in paths {
        let mut new_values = read_options_txt(&path);

        if path != current {
            new_values.remove("resourcePacks");
            new_values.remove("incompatibleResourcePacks");
        }

        for (key, value) in new_values {
            values.insert(key, value);
        }
    }

    create_options_txt(values)
}

fn create_options_txt(values: FxHashMap<String, String>) -> String {
    let mut options = String::new();

    // Always in the same order, so that the same options are the same file
    for (key, value) in values.into_iter().collect::<BTreeMap<_, _>>() {
        options.push_str(&key);
        options.push(':');
        options.push_str(&value);
        options.push('\n');
    }

    options
}

fn read_options_txt(path: &Path) -> FxHashMap<String, String> {
    // Old versions of the game don't write UTF-8. Only the lines that can't be read are dropped then
    let Ok(content) = std::fs::read(path) else {
        return FxHashMap::default();
    };
    if crate::sync_backup::is_damaged("options.txt", &content) {
        return FxHashMap::default();
    }
    let content = String::from_utf8_lossy(&content);

    let mut values = FxHashMap::default();
    for line in content.split('\n') {
        let line = line.trim_ascii();
        if line.contains(char::REPLACEMENT_CHARACTER) {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            values.insert(key.to_string(), value.to_string());
        }
    }
    values
}

pub fn get_sync_state(sync_targets: &SyncTargets, instances: &mut BackendStateInstances, directories: &LauncherDirectories) -> std::io::Result<SyncState> {
    let all_instances: Vec<(Arc<str>, Arc<Path>, InstanceConfiguration)> = instances.instances.iter_mut()
        .map(|instance| (instance.name.as_str().into(), instance.dot_minecraft_path.clone(), instance.configuration.get().clone()))
        .collect();
    let syncable = |target: &str| all_instances.iter()
        .filter(|(_, _, configuration)| configuration.syncs(target))
        .map(|(name, dot_minecraft, _)| (name.clone(), dot_minecraft.clone()))
        .collect::<Vec<_>>();

    let mut entries = BTreeMap::default();

    for file_target in sync_targets.files.iter() {
        let syncable_instances = syncable(file_target);
        let total = syncable_instances.len();
        if let Some(safe_file_target) = SafePath::new(file_target) {
            let mut cannot_sync_instances = Vec::new();

            for (instance_name, dot_minecraft) in &syncable_instances {
                let target = safe_file_target.to_path(dot_minecraft);
                if target.is_dir() {
                    cannot_sync_instances.push(instance_name.clone());
                }
            }
            cannot_sync_instances.sort_by_key(|name| name.to_ascii_lowercase());
            let cannot_sync_count = cannot_sync_instances.len();

            entries.insert(file_target.clone(), SyncTargetState {
                enabled: true,
                is_file: true,
                sync_count: total.saturating_sub(cannot_sync_count),
                cannot_sync_count,
                cannot_sync_instances,
                total_count: total,
            });
        } else {
            entries.insert(file_target.clone(), SyncTargetState {
                enabled: true,
                is_file: true,
                sync_count: 0,
                cannot_sync_count: total,
                cannot_sync_instances: syncable_instances.iter().map(|(name, _)| name.clone()).collect(),
                total_count: total,
            });
        }
    }

    let mut disabled = Vec::new();
    for default_folder in DEFAULT_FOLDERS.iter() {
        if !sync_targets.folders.contains(default_folder) {
            disabled.push(default_folder.clone());
        }
    }

    let enabled_iter = sync_targets.folders.iter().map(|f| (f, true));
    let disabled_iter = disabled.iter().map(|f| (f, false));

    for (folder_target, enabled) in enabled_iter.chain(disabled_iter) {
        let syncable_instances = syncable(folder_target);
        let total = syncable_instances.len();
        let Some(safe_path) = SafePath::new(folder_target) else {
            entries.insert(folder_target.clone(), SyncTargetState {
                enabled,
                is_file: false,
                sync_count: 0,
                cannot_sync_count: total,
                cannot_sync_instances: syncable_instances.iter().map(|(name, _)| name.clone()).collect(),
                total_count: total,
            });
            continue;
        };

        let target_dir = safe_path.to_path(&directories.synced_dir);

        let mut sync_count = 0;
        let mut cannot_sync_instances = Vec::new();

        for (instance_name, dot_minecraft) in &syncable_instances {
            let path = safe_path.to_path(dot_minecraft);

            if linking::is_targeting(&target_dir, &path) {
                sync_count += 1;
            } else if path.exists() && !is_empty_dir(&path) {
                cannot_sync_instances.push(instance_name.clone());
            }
        }
        cannot_sync_instances.sort_by_key(|name| name.to_ascii_lowercase());
        let cannot_sync_count = cannot_sync_instances.len();

        entries.insert(folder_target.clone(), SyncTargetState {
            enabled,
            is_file: false,
            sync_count,
            cannot_sync_count,
            cannot_sync_instances,
            total_count: total,
        });
    }

    Ok(SyncState {
        sync_folder: directories.synced_dir.clone(),
        targets: entries,
    })
}

fn is_empty_dir(path: &Path) -> bool {
    // Check that this is a real directory
    if !path.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false) {
        return false;
    }

    let Ok(mut read_dir) = path.read_dir() else {
        return false;
    };
    read_dir.next().is_none()
}

static DEFAULT_FOLDERS: Lazy<Vec<Arc<str>>> = Lazy::new(|| {
    [
        "saves",
        "config",
        "screenshots",
        "resourcepacks",
        "downloads",
        "shaderpacks",
        "flashback",
        "Distant_Horizons_server_data",
        ".voxy",
        "xaero",
        "journeymap",
        ".bobby",
        "schematics",
    ].into_iter().map(Arc::from).collect()
});

pub fn default_folders<'a>() -> impl Iterator<Item = &'a Arc<str>> {
    DEFAULT_FOLDERS.iter()
}

pub fn enable_all(name: &str, is_file: bool, instances: &mut BackendStateInstances, directories: &LauncherDirectories) -> std::io::Result<bool> {
    if is_file {
        return Ok(true);
    }

    let Some(safe_path) = SafePath::new(name) else {
        log::warn!("Skipping folder sync because it is not a safe path: {}", name);
        return Ok(false);
    };

    let mut paths = Vec::new();
    for instance in instances.instances.iter_mut() {
        if instance.configuration.get().syncs(name) {
            paths.push(safe_path.to_path(&instance.dot_minecraft_path));
        }
    }

    let target_dir = safe_path.to_path(&directories.synced_dir);

    // Exclude links that already point to target_dir
    paths.retain(|path| {
        !linking::is_targeting(&target_dir, path)
    });

    for path in &paths {
        if path.exists() && std::fs::remove_dir(path).is_err() {
            return Ok(false);
        }
    }

    std::fs::create_dir_all(&target_dir)?;
    for (index, path) in paths.iter().enumerate() {
        if let Some(parent) = path.parent() {
            _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = linking::link_dir(&target_dir, path) {
            // All or nothing, the target stays disabled
            for linked in &paths[..index] {
                _ = linking::remove_link(linked);
            }
            return Err(error);
        }
    }

    Ok(true)
}

pub fn disable_all(name: &str, is_file: bool, directories: &LauncherDirectories) -> std::io::Result<()> {
    if is_file {
        return Ok(());
    }

    let Some(safe_path) = SafePath::new(name) else {
        log::warn!("Skipping folder sync because it is not a safe path: {}", name);
        return Ok(());
    };

    let mut paths = Vec::new();
    let read_dir = std::fs::read_dir(&directories.instances_dir)?;
    for entry in read_dir {
        paths.push(safe_path.to_path(&entry?.path().join(".minecraft")));
    }

    let target_dir = safe_path.to_path(&directories.synced_dir);

    for path in &paths {
        if linking::is_targeting(&target_dir, path) {
            unlink(&safe_path, &target_dir, path)?;
        }
    }

    Ok(())
}

/// Stop sharing a folder with an instance. The settings of mods are copied, so that the instance keeps them
fn unlink(folder: &SafePath, shared: &Path, link: &Path) -> std::io::Result<()> {
    if folder.as_str().split('/').next() != Some("config") || !shared.is_dir() {
        return linking::remove_link(link);
    }

    let copy = crate::fs::temp_sibling(link);
    std::fs::create_dir(&copy)?;
    let result = crate::fs::copy_content_recursive(shared, &copy, false, &|_, _| {})
        .and_then(|()| linking::remove_link(link))
        .and_then(|()| std::fs::rename(&copy, link));
    if result.is_err() {
        _ = std::fs::remove_dir_all(&copy);
        if link.symlink_metadata().is_err() {
            _ = linking::link_dir(shared, link);
        }
    }
    result
}

#[cfg(unix)]
pub mod linking {
    use std::path::Path;

    pub fn link_dir(original: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(original, link)
    }

    pub fn is_targeting(original: &Path, link: &Path) -> bool {
        let Ok(target) = std::fs::read_link(link) else {
            return false;
        };

        target == original
    }

    pub fn remove_link(link: &Path) -> std::io::Result<()> {
        std::fs::remove_file(link)
    }
}

#[cfg(windows)]
pub mod linking {
    use std::path::Path;

    pub fn link_dir(original: &Path, link: &Path) -> std::io::Result<()> {
        if link.symlink_metadata().is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }

        // A junction starts as an empty folder. The file watcher could open that one before it leads
        // anywhere, and creating the junction would fail. So it's only moved into place once it's done
        let temp = crate::fs::temp_sibling(link);
        let result = junction::create(original, &temp).and_then(|()| {
            let mut attempts = 0;
            loop {
                match std::fs::rename(&temp, link) {
                    // A folder that was just deleted is still there until everyone has closed it
                    Err(error) if attempts < 20 && matches!(error.raw_os_error(), Some(5 | 32)) => {
                        attempts += 1;
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    },
                    result => return result,
                }
            }
        });
        if result.is_err() {
            _ = remove_link(&temp);
        }
        result
    }

    pub fn is_targeting(original: &Path, link: &Path) -> bool {
        // Unlike junction::get_target this also works if the target doesn't exist
        let Ok(target) = std::fs::read_link(link) else {
            return false;
        };

        target == original
    }

    /// This removes only the link, not what it leads to
    pub fn remove_link(link: &Path) -> std::io::Result<()> {
        std::fs::remove_dir(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_links_are_removed_without_losing_anything() {
        let dir = crate::fs::test_dir();
        let (synced, dot_minecraft) = (dir.join("synced"), dir.join("instance/.minecraft"));
        std::fs::create_dir_all(&dot_minecraft).unwrap();
        for folder in ["config", "saves", "screenshots"] {
            std::fs::create_dir_all(synced.join(folder).join("sub")).unwrap();
            std::fs::write(synced.join(folder).join("sub/file.txt"), folder).unwrap();
            linking::link_dir(&synced.join(folder), &dot_minecraft.join(folder)).unwrap();
            assert!(linking::is_targeting(&synced.join(folder), &dot_minecraft.join(folder)));
        }

        let mut targets = SyncTargets::default();
        targets.folders.insert("screenshots".into());
        let mut errors = Vec::new();
        remove_old_links(&targets, &synced, &dot_minecraft, &mut errors);

        assert!(errors.is_empty(), "{errors:?}");
        // Settings stay in the instance, as its own copy
        let config = dot_minecraft.join("config");
        assert!(config.symlink_metadata().unwrap().is_dir());
        assert_eq!(std::fs::read_to_string(config.join("sub/file.txt")).unwrap(), "config");
        assert!(dot_minecraft.join("saves").symlink_metadata().is_err());
        assert!(linking::is_targeting(&synced.join("screenshots"), &dot_minecraft.join("screenshots")));
        for folder in ["config", "saves", "screenshots"] {
            assert_eq!(std::fs::read_to_string(synced.join(folder).join("sub/file.txt")).unwrap(), folder);
        }
        assert_eq!(std::fs::read_dir(&dot_minecraft).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn folders_that_are_being_watched_can_be_linked() {
        let dir = crate::fs::test_dir();
        let shared = dir.join("synced/saves");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("world.txt"), "world").unwrap();
        let link = dir.join("saves");

        // Open the folder as soon as it shows up, like the file watcher does
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        _ = std::fs::read_dir(&link).map(|entries| entries.count());
                    }
                });
            }
            let result = (0..200).try_for_each(|_| {
                linking::link_dir(&shared, &link)?;
                assert!(linking::is_targeting(&shared, &link));
                linking::remove_link(&link)
            });
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            result.unwrap();
        });

        assert_eq!(std::fs::read_to_string(shared.join("world.txt")).unwrap(), "world");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn options_that_are_not_utf8_are_still_read() {
        let dir = crate::fs::test_dir();
        let path = dir.join("options.txt");
        std::fs::write(&path, b"fov:0.5\nlastServer:\xe8au\ngamma:1.0\n").unwrap();
        assert_eq!(create_options_txt(read_options_txt(&path)), "fov:0.5\ngamma:1.0\n");
        std::fs::write(&path, [0; 64]).unwrap();
        assert!(read_options_txt(&path).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
