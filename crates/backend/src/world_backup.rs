//! Backups of worlds.
//!
//! Every backup is a zip in `world_backups/<instance>/<world>`, with the world in `world/` and a `manifest.json`, so
//! it can also be opened by hand. Worlds can be many gigabytes large, so nothing here reads a whole file into memory.

use std::{
    collections::{BTreeMap, HashSet}, fs::File, io::{BufReader, BufWriter, Error, ErrorKind, Write}, path::{Path, PathBuf}, sync::Arc, time::{Duration, SystemTime}
};

use bridge::{instance::{InstanceID, InstanceStatus}, message::{SyncFailure, WorldBackup, WorldBackupReason, WorldBackupWorld, WorldBackups}, safe_path::SafePath};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::{backend::BackendState, fs::FolderChanges};

const MANIFEST: &str = "manifest.json";
const WORLD_PREFIX: &str = "world/";
/// The game keeps this file locked while it has the world open
const SESSION_LOCK: &str = "session.lock";

/// Backing up and restoring touch the same folders, so only one of them runs at a time
static WORLDS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Manual,
    BeforePlaying,
    BeforeVersionChange,
    BeforeRestore,
}

impl From<Reason> for WorldBackupReason {
    fn from(reason: Reason) -> Self {
        match reason {
            Reason::Manual => Self::Manual,
            Reason::BeforePlaying => Self::BeforePlaying,
            Reason::BeforeVersionChange => Self::BeforeVersionChange,
            Reason::BeforeRestore => Self::BeforeRestore,
        }
    }
}

impl From<WorldBackupReason> for Reason {
    fn from(reason: WorldBackupReason) -> Self {
        match reason {
            WorldBackupReason::Manual => Self::Manual,
            WorldBackupReason::BeforePlaying => Self::BeforePlaying,
            WorldBackupReason::BeforeVersionChange => Self::BeforeVersionChange,
            WorldBackupReason::BeforeRestore => Self::BeforeRestore,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    created_ms: u64,
    reason: Reason,
    title: String,
    minecraft_version: String,
    /// Of the paths, sizes and times of all files, to notice that nothing changed since
    fingerprint: String,
    world_size: u64,
    files: usize,
}

struct WorldFile {
    path: PathBuf,
    relative: String,
    size: u64,
    modified_ms: u64,
}

struct Stored {
    id: String,
    size: u64,
    manifest: Manifest,
}

/// The worlds of one instance, and the folder with their backups
struct WorldFiles {
    saves: PathBuf,
    backups: PathBuf,
    minecraft_version: String,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, message.into())
}

fn to_ms(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn collect(folder: &Path, prefix: &str, files: &mut Vec<WorldFile>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| invalid(format!("Unsupported file name {name:?}")))?;
        let relative = format!("{prefix}{name}");
        // A link leads out of the world, so what is behind it isn't part of it
        if file_type.is_dir() {
            collect(&entry.path(), &format!("{relative}/"), files)?;
        } else if file_type.is_file() && relative != SESSION_LOCK {
            let metadata = entry.metadata()?;
            files.push(WorldFile {
                path: entry.path(),
                relative,
                size: metadata.len(),
                modified_ms: metadata.modified().map(to_ms).unwrap_or(0),
            });
        }
    }
    Ok(())
}

fn fingerprint(files: &[WorldFile]) -> String {
    let mut hasher = Sha1::new();
    for file in files {
        hasher.update(format!("{}\0{}\0{}\n", file.relative, file.size, file.modified_ms));
    }
    hex::encode(hasher.finalize())
}

fn read_manifest(path: &Path) -> std::io::Result<Manifest> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
    let manifest = zip.by_name(MANIFEST)?;
    Ok(serde_json::from_reader(manifest)?)
}

/// Reading an entry to its end also compares its checksum
fn verify(path: &Path, expected_files: usize) -> std::io::Result<()> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
    let mut files = 0;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        files += usize::from(entry.name().starts_with(WORLD_PREFIX));
        std::io::copy(&mut entry, &mut std::io::sink())?;
    }
    if files != expected_files {
        return Err(invalid("The backup is incomplete"));
    }
    Ok(())
}

/// The automatic backups that aren't needed anymore: the newest five stay, and one per day for a week.
/// Backups are given newest first
fn outdated(backups: &[Stored], now_ms: u64) -> Vec<&str> {
    const DAY: u64 = 24 * 60 * 60 * 1000;
    let mut days = HashSet::new();
    backups.iter()
        .filter(|backup| matches!(backup.manifest.reason, Reason::BeforePlaying | Reason::BeforeRestore))
        .enumerate()
        .filter(|(index, backup)| {
            let created = backup.manifest.created_ms;
            let first_of_day = days.insert(created / DAY);
            let stays = *index < 5 || first_of_day && now_ms.saturating_sub(created) <= 7 * DAY;
            !stays
        })
        .map(|(_, backup)| backup.id.as_str())
        .collect()
}

impl WorldFiles {
    fn check_name(name: &str) -> std::io::Result<()> {
        if crate::fs::is_single_component_path_str(name) {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::InvalidInput, format!("Invalid name: {name}")))
        }
    }

    fn zip_path(&self, world: &str, id: &str) -> std::io::Result<PathBuf> {
        Self::check_name(world)?;
        Self::check_name(id)?;
        Ok(self.backups.join(world).join(format!("{id}.zip")))
    }

    /// The folder names of all worlds
    fn worlds(&self) -> std::io::Result<Vec<String>> {
        let entries = match std::fs::read_dir(&self.saves) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut worlds: Vec<_> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| self.saves.join(name).join("level.dat").is_file())
            .collect();
        worlds.sort();
        Ok(worlds)
    }

    fn title(&self, world: &str) -> String {
        SafePath::new(world)
            .and_then(|path| crate::instance::load_world_summary(&self.saves, path).ok())
            .map_or_else(|| world.to_owned(), |summary| summary.title.to_string())
    }

    /// The backups of a world, newest first, and how many can't be read
    fn stored(&self, world: &str) -> (Vec<Stored>, usize) {
        let mut stored = Vec::new();
        let mut unreadable = 0;
        let Ok(entries) = std::fs::read_dir(self.backups.join(world)) else {
            return (stored, unreadable);
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "zip") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else { continue };
            match read_manifest(&path) {
                Ok(manifest) => stored.push(Stored {
                    id: id.to_owned(),
                    size: entry.metadata().map(|metadata| metadata.len()).unwrap_or(0),
                    manifest,
                }),
                Err(error) => {
                    log::warn!("Unable to read the world backup {path:?}: {error}");
                    unreadable += 1;
                },
            }
        }
        stored.sort_by(|a, b| (b.manifest.created_ms, &b.id).cmp(&(a.manifest.created_ms, &a.id)));
        (stored, unreadable)
    }

    fn list(&self) -> WorldBackups {
        let existing = self.worlds().unwrap_or_default();
        let mut worlds: BTreeMap<String, bool> = existing.into_iter().map(|world| (world, true)).collect();
        for entry in std::fs::read_dir(&self.backups).into_iter().flatten().flatten() {
            if entry.path().is_dir() && let Ok(name) = entry.file_name().into_string() {
                worlds.entry(name).or_insert(false);
            }
        }

        let mut unreadable = 0;
        let worlds = worlds.into_iter().filter_map(|(folder, exists)| {
            let (stored, broken) = self.stored(&folder);
            unreadable += broken;
            if stored.is_empty() && !exists {
                return None;
            }
            let title = if exists { self.title(&folder) } else { stored[0].manifest.title.clone() };
            Some(WorldBackupWorld {
                folder: folder.into(),
                title: title.into(),
                exists,
                backups: stored.into_iter().map(|backup| WorldBackup {
                    id: backup.id.into(),
                    created: SystemTime::UNIX_EPOCH + Duration::from_millis(backup.manifest.created_ms),
                    reason: backup.manifest.reason.into(),
                    minecraft_version: backup.manifest.minecraft_version.into(),
                    size: backup.size,
                }).collect(),
            })
        }).collect();
        WorldBackups { folder: self.backups.as_path().into(), worlds, unreadable }
    }

    /// Returns whether a backup was made. Automatic ones are skipped if nothing changed since the last backup
    fn create(&self, world: &str, reason: Reason) -> std::io::Result<bool> {
        Self::check_name(world)?;
        let mut files = Vec::new();
        collect(&self.saves.join(world), "", &mut files)?;
        files.sort_by(|a, b| a.relative.cmp(&b.relative));
        let fingerprint = fingerprint(&files);

        if reason != Reason::Manual && self.stored(world).0.first().is_some_and(|backup| backup.manifest.fingerprint == fingerprint) {
            return Ok(false);
        }

        let folder = self.backups.join(world);
        std::fs::create_dir_all(&folder)?;
        let base = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        let mut id = base.clone();
        let mut number = 2;
        while folder.join(format!("{id}.zip")).exists() {
            id = format!("{base}_{number}");
            number += 1;
        }

        let manifest = Manifest {
            created_ms: to_ms(SystemTime::now()),
            reason,
            title: self.title(world),
            minecraft_version: self.minecraft_version.clone(),
            fingerprint,
            world_size: files.iter().map(|file| file.size).sum(),
            files: files.len(),
        };
        let temp = folder.join(format!("{id}.tmp"));
        let result = Self::write_zip(&temp, &files, &manifest)
            .and_then(|_| verify(&temp, files.len()))
            .and_then(|_| std::fs::rename(&temp, folder.join(format!("{id}.zip"))));
        if let Err(error) = result {
            _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        self.prune(world);
        Ok(true)
    }

    fn write_zip(temp: &Path, files: &[WorldFile], manifest: &Manifest) -> std::io::Result<()> {
        let mut zip = ZipWriter::new(BufWriter::new(File::create(temp)?));
        for file in files {
            // Region files are compressed already
            let is_compressed = matches!(file.path.extension().and_then(|extension| extension.to_str()), Some("mca" | "mcr" | "mcc" | "png" | "zip"));
            let method = if is_compressed { CompressionMethod::Stored } else { CompressionMethod::Deflated };
            let options = SimpleFileOptions::default().compression_method(method).large_file(file.size >= u32::MAX as u64);
            zip.start_file(format!("{WORLD_PREFIX}{}", file.relative), options)?;
            std::io::copy(&mut File::open(&file.path)?, &mut zip)?;
        }
        zip.start_file(MANIFEST, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
        zip.write_all(&serde_json::to_vec_pretty(manifest)?)?;
        let file = zip.finish()?.into_inner().map_err(|error| error.into_error())?;
        file.sync_all()
    }

    fn prune(&self, world: &str) {
        let (stored, _) = self.stored(world);
        for id in outdated(&stored, to_ms(SystemTime::now())) {
            if let Ok(path) = self.zip_path(world, id) && let Err(error) = std::fs::remove_file(&path) {
                log::warn!("Unable to remove the old world backup {path:?}: {error}");
            }
        }
    }

    /// Left behind if the launcher was closed during a backup or a restore
    fn remove_unfinished(&self) {
        for world in std::fs::read_dir(&self.backups).into_iter().flatten().flatten() {
            for entry in std::fs::read_dir(world.path()).into_iter().flatten().flatten() {
                if entry.path().extension().is_some_and(|extension| extension == "tmp") {
                    _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    fn extract(zip_path: &Path, to: &Path) -> std::io::Result<()> {
        let manifest = read_manifest(zip_path)?;
        let mut zip = ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
        let mut files = 0;
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index)?;
            let Some(relative) = entry.name().strip_prefix(WORLD_PREFIX) else { continue };
            let path = SafePath::new(relative).ok_or_else(|| invalid(format!("Invalid path in the backup: {relative}")))?.to_path(to);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut file = File::create(&path)?;
            std::io::copy(&mut entry, &mut file)?;
            files += 1;
        }
        if files != manifest.files || !to.join("level.dat").is_file() {
            return Err(invalid("The backup is incomplete"));
        }
        Ok(())
    }

    /// Restore a backup and return the folder of the world. The current world is only replaced once everything was
    /// unpacked, and is backed up before
    fn restore(&self, world: &str, id: &str, as_copy: bool) -> std::io::Result<String> {
        let zip_path = self.zip_path(world, id)?;
        std::fs::create_dir_all(&self.saves)?;
        // Links are resolved, a synced folder can be on another drive
        let saves = self.saves.canonicalize()?;
        let target_name = if as_copy { crate::fs::unique_name(&saves, world, true).into_owned() } else { world.to_owned() };
        let target = saves.join(&target_name);

        let unpacked = crate::fs::temp_sibling(&target);
        if let Err(error) = Self::extract(&zip_path, &unpacked) {
            _ = std::fs::remove_dir_all(&unpacked);
            return Err(error);
        }

        let result = (|| {
            if target.symlink_metadata().is_err() {
                return std::fs::rename(&unpacked, &target);
            }
            // The prune after this backup could remove the one that is being restored, but it was unpacked already
            self.create(world, Reason::BeforeRestore)?;
            let old = crate::fs::temp_sibling(&target);
            std::fs::rename(&target, &old)?;
            if let Err(error) = std::fs::rename(&unpacked, &target) {
                std::fs::rename(&old, &target)?;
                return Err(error);
            }
            // Its content is in the backup that was just made. A link is only removed itself
            let removed = if old.is_symlink() { std::fs::remove_dir(&old).or_else(|_| std::fs::remove_file(&old)) } else { std::fs::remove_dir_all(&old) };
            if let Err(error) = removed {
                log::warn!("Unable to remove the replaced world {old:?}: {error}");
            }
            Ok(())
        })();
        if result.is_err() {
            _ = std::fs::remove_dir_all(&unpacked);
        }
        result.map(|_| target_name)
    }
}

impl BackendState {
    fn world_files(&self, id: InstanceID) -> Result<WorldFiles, SyncFailure> {
        let mut state = self.instance_state.write();
        let instance = state.instances.get_mut(id).ok_or_else(|| SyncFailure::Other("The instance doesn't exist anymore".into()))?;
        let folder = instance.root_path.file_name().ok_or_else(|| SyncFailure::Other("The instance has no folder".into()))?;
        Ok(WorldFiles {
            saves: instance.saves_path.to_path_buf(),
            backups: self.directories.world_backups_dir.join(folder),
            minecraft_version: instance.configuration.get().minecraft_version.to_string(),
        })
    }

    /// The game writes to its worlds the whole time, so neither a copy nor a replacement would be complete
    fn check_worlds_unused(&self, id: InstanceID) -> Result<(), SyncFailure> {
        let state = self.instance_state.read();
        let real_saves = |path: &Path| path.canonicalize().ok();
        let saves = state.instances.get(id).and_then(|instance| real_saves(&instance.saves_path));
        for instance in state.instances.iter() {
            let uses_worlds = instance.id == id || saves.is_some() && real_saves(&instance.saves_path) == saves;
            if uses_worlds && !matches!(instance.status(), InstanceStatus::NotRunning) {
                return Err(SyncFailure::Running(instance.name.as_str().into()));
            }
        }
        Ok(())
    }

    async fn with_worlds<T: Send + 'static>(self: &Arc<Self>, id: InstanceID, run: impl FnOnce(&Self, &WorldFiles) -> Result<T, SyncFailure> + Send + 'static) -> Result<T, SyncFailure> {
        let backend = self.clone();
        tokio::task::spawn_blocking(move || {
            let _lock = WORLDS_LOCK.lock();
            run(&backend, &backend.world_files(id)?)
        }).await.unwrap_or_else(|error| {
            log::error!("Working on the worlds failed: {error}");
            Err(SyncFailure::Other("Internal error, see the log".into()))
        })
    }

    pub async fn world_backups(self: &Arc<Self>, id: InstanceID) -> Result<WorldBackups, SyncFailure> {
        self.with_worlds(id, |_, files| {
            files.remove_unfinished();
            Ok(files.list())
        }).await
    }

    /// Back up the given worlds, or all of them. Returns how many backups were made
    pub async fn create_world_backups(self: &Arc<Self>, id: InstanceID, world: Option<Arc<str>>, reason: WorldBackupReason) -> Result<usize, SyncFailure> {
        self.with_worlds(id, move |backend, files| {
            backend.check_worlds_unused(id)?;
            files.back_up(world.as_deref(), reason.into()).map_err(failure)
        }).await
    }

    /// Back up the worlds that changed since the last backup, if that is turned on. The launch goes on if it fails
    pub async fn back_up_worlds_before_playing(self: &Arc<Self>, id: InstanceID) {
        if !self.instance_state.write().instances.get_mut(id).is_some_and(|instance| instance.configuration.get().back_up_worlds) {
            return;
        }
        let result = self.with_worlds(id, |_, files| files.back_up(None, Reason::BeforePlaying).map_err(failure)).await;
        if let Err(SyncFailure::Other(error)) = result {
            self.send.send_error(format!("Unable to back up the worlds: {error}"));
        }
    }

    pub async fn restore_world_backup(self: &Arc<Self>, id: InstanceID, world: Arc<str>, backup: Arc<str>, as_copy: bool) -> Result<Arc<str>, SyncFailure> {
        self.with_worlds(id, move |backend, files| {
            backend.check_worlds_unused(id)?;
            Ok(files.restore(&world, &backup, as_copy).map_err(failure)?.into())
        }).await.inspect(|_| {
            if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                instance.mark_world_dirty(self, FolderChanges::all_dirty(), true);
            }
        })
    }

    pub async fn delete_world_backup(self: &Arc<Self>, id: InstanceID, world: Arc<str>, backup: Arc<str>) -> Result<(), SyncFailure> {
        self.with_worlds(id, move |_, files| {
            files.zip_path(&world, &backup).and_then(|path| crate::fs::move_to_trash(&path)).map_err(failure)
        }).await
    }

    /// The backups are found by the name of the instance's folder
    pub fn rename_world_backups(&self, from: &Path, to: &Path) {
        let (Some(from), Some(to)) = (from.file_name(), to.file_name()) else { return };
        let from = self.directories.world_backups_dir.join(from);
        let to = self.directories.world_backups_dir.join(to);
        if !from.exists() {
            return;
        }
        let _lock = WORLDS_LOCK.lock();
        if let Err(error) = merge_folders(&from, &to) {
            log::error!("Unable to move the world backups of a renamed instance: {error}");
            self.send.send_error(format!("Unable to move the world backups to the new name, they are still in {}: {error}", from.display()));
        }
    }
}

impl WorldFiles {
    fn back_up(&self, world: Option<&str>, reason: Reason) -> std::io::Result<usize> {
        let worlds = match world {
            Some(world) => vec![world.to_owned()],
            None => self.worlds()?,
        };
        let mut created = 0;
        for world in worlds {
            created += usize::from(self.create(&world, reason).map_err(|error| Error::new(error.kind(), format!("{world}: {error}")))?);
        }
        Ok(created)
    }
}

/// An older instance with the same name can have left backups there
fn merge_folders(from: &Path, to: &Path) -> std::io::Result<()> {
    if !to.exists() {
        return std::fs::rename(from, to);
    }
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            merge_folders(&entry.path(), &target)?;
        } else if !target.exists() {
            std::fs::rename(entry.path(), target)?;
        }
    }
    // Stays if there still is something in it
    _ = std::fs::remove_dir(from);
    Ok(())
}

fn failure(error: Error) -> SyncFailure {
    log::error!("Working on the worlds failed: {error}");
    SyncFailure::Other(error.to_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Test {
        dir: PathBuf,
        files: WorldFiles,
    }

    impl Test {
        fn new() -> Self {
            let dir = crate::fs::test_dir();
            let files = WorldFiles { saves: dir.join("saves"), backups: dir.join("backups"), minecraft_version: "1.21.5".into() };
            let test = Self { dir, files };
            test.write("My World/level.dat", "level");
            test.write("My World/region/r.0.0.mca", "chunks");
            test.write("My World/session.lock", "lock");
            test
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.files.saves.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.files.saves.join(path)).unwrap()
        }

        fn ids(&self) -> Vec<String> {
            self.files.stored("My World").0.into_iter().map(|backup| backup.id).collect()
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn restores_a_world_and_keeps_the_replaced_one() {
        let test = Test::new();
        assert_eq!(test.files.back_up(None, Reason::Manual).unwrap(), 1);
        let id = test.ids().remove(0);
        test.write("My World/region/r.0.0.mca", "broken");
        test.write("My World/region/r.1.0.mca", "newer");

        assert_eq!(test.files.restore("My World", &id, false).unwrap(), "My World");
        assert_eq!(test.read("My World/region/r.0.0.mca"), "chunks");
        assert!(!test.files.saves.join("My World/region/r.1.0.mca").exists());
        assert!(!test.files.saves.join("My World/session.lock").exists());
        assert_eq!(std::fs::read_dir(&test.files.saves).unwrap().count(), 1);

        let (stored, _) = test.files.stored("My World");
        assert_eq!(stored.len(), 2);
        let replaced = stored.iter().find(|backup| backup.manifest.reason == Reason::BeforeRestore).unwrap();
        test.files.restore("My World", &replaced.id, false).unwrap();
        assert_eq!(test.read("My World/region/r.1.0.mca"), "newer");
    }

    #[test]
    fn restores_a_copy_next_to_the_world() {
        let test = Test::new();
        test.files.create("My World", Reason::Manual).unwrap();
        test.write("My World/level.dat", "changed");
        let copy = test.files.restore("My World", &test.ids()[0], true).unwrap();
        assert_ne!(copy, "My World");
        assert_eq!(test.read(&format!("{copy}/level.dat")), "level");
        assert_eq!(test.read("My World/level.dat"), "changed");
    }

    #[test]
    fn restores_a_deleted_world() {
        let test = Test::new();
        test.files.create("My World", Reason::Manual).unwrap();
        std::fs::remove_dir_all(test.files.saves.join("My World")).unwrap();
        assert!(!test.files.list().worlds[0].exists);
        test.files.restore("My World", &test.ids()[0], false).unwrap();
        assert_eq!(test.read("My World/level.dat"), "level");
    }

    #[test]
    fn a_damaged_backup_changes_nothing() {
        let test = Test::new();
        test.files.create("My World", Reason::Manual).unwrap();
        let id = test.ids().remove(0);
        let path = test.files.zip_path("My World", &id).unwrap();
        let mut content = std::fs::read(&path).unwrap();
        // The region file is stored without compression, so it can be found
        let position = content.windows(6).position(|window| window == b"chunks").unwrap();
        content[position] = b'X';
        std::fs::write(&path, content).unwrap();

        assert!(test.files.restore("My World", &id, false).is_err());
        assert_eq!(test.read("My World/region/r.0.0.mca"), "chunks");
        assert_eq!(std::fs::read_dir(&test.files.saves).unwrap().count(), 1);
    }

    #[test]
    fn automatic_backups_are_only_made_after_a_change() {
        let test = Test::new();
        assert_eq!(test.files.back_up(None, Reason::BeforePlaying).unwrap(), 1);
        assert_eq!(test.files.back_up(None, Reason::BeforePlaying).unwrap(), 0);
        test.write("My World/level.dat", "changed!");
        assert_eq!(test.files.back_up(None, Reason::BeforePlaying).unwrap(), 1);
    }

    #[test]
    fn names_cant_lead_out_of_the_folders() {
        let test = Test::new();
        assert!(test.files.create("..", Reason::Manual).is_err());
        assert!(test.files.restore("My World", "../../x", false).is_err());
    }

    #[test]
    fn old_automatic_backups_are_thinned_out() {
        const HOUR: u64 = 60 * 60 * 1000;
        let now = 1000 * 24 * HOUR;
        let stored = |index: u64, reason| Stored {
            id: index.to_string(),
            size: 0,
            manifest: Manifest { created_ms: now - index * 6 * HOUR, reason, title: String::new(), minecraft_version: String::new(), fingerprint: String::new(), world_size: 0, files: 0 },
        };
        let automatic: Vec<_> = (0..60).map(|index| stored(index, Reason::BeforePlaying)).collect();
        let removed = outdated(&automatic, now);
        assert!((0..5).all(|index| !removed.contains(&index.to_string().as_str())));
        assert_eq!(automatic.len() - removed.len(), 5 + 6);
        let manual: Vec<_> = (0..60).map(|index| stored(index, Reason::Manual)).collect();
        assert!(outdated(&manual, now).is_empty());
    }

    #[test]
    fn backups_follow_a_renamed_instance() {
        let test = Test::new();
        test.files.create("My World", Reason::Manual).unwrap();
        let to = test.dir.join("renamed");
        std::fs::create_dir_all(to.join("My World")).unwrap();
        merge_folders(&test.files.backups, &to).unwrap();
        assert_eq!(std::fs::read_dir(to.join("My World")).unwrap().count(), 1);
        assert!(!test.files.backups.exists());
    }
}
