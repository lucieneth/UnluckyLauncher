//! Backups of the settings that syncing touches, and the repair of what is wrong with them.
//!
//! Every backup is a zip in `sync_backups` with a `manifest.json`, so it can also be opened by hand. Inside, `shared/`
//! is what all instances share and `instances/<folder>/` is what belongs to one of them. Worlds, screenshots and
//! packs are left out, they would make each backup gigabytes large.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet}, io::{Error, ErrorKind, Read, Write}, path::{Path, PathBuf}, sync::Arc, time::{Duration, SystemTime}
};

use bridge::{instance::InstanceID, message::{
    SyncBackup, SyncBackupGroup, SyncBackupReason, SyncBackupScope, SyncBackups, SyncFailure, SyncFileFix, SyncIssue, SyncIssueKind,
    SyncRepairResult, SyncRestoreResult,
}, safe_path::SafePath};
use parking_lot::Mutex;
use schema::{backend_config::SyncTargets, instance::is_mod_config};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::{backend::BackendState, syncing::{self, linking}};

/// The settings right in the `.minecraft` folder
const ROOT_FILES: [&str; 6] = ["options.txt", "optionsof.txt", "optionsshaders.txt", "servers.dat", "command_history.txt", "hotbar.nbt"];
/// These are backed up even if they aren't synced
const SETTINGS_FOLDERS: [&str; 4] = ["config", "shaderpacks", "xaero", "journeymap"];
/// Anything larger isn't a setting
const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024;
const MANIFEST: &str = "manifest.json";

/// Backups, restoring and syncing replace the same files, so only one of them runs at a time
static FILES_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Manual,
    BeforeLaunch,
    BeforeChange,
    BeforeRestore,
    BeforeRepair,
}

impl From<Reason> for SyncBackupReason {
    fn from(reason: Reason) -> Self {
        match reason {
            Reason::Manual => Self::Manual,
            Reason::BeforeLaunch => Self::BeforeLaunch,
            Reason::BeforeChange => Self::BeforeChange,
            Reason::BeforeRestore => Self::BeforeRestore,
            Reason::BeforeRepair => Self::BeforeRepair,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    created_ms: u64,
    reason: Reason,
    /// The folder of the instance that was launched
    #[serde(default)]
    launched: Option<String>,
    /// Same for two backups with the same content
    fingerprint: String,
    /// Folder to name
    instances: BTreeMap<String, String>,
    /// The folders that an instance shared with the others at that time
    links: BTreeMap<String, BTreeSet<String>>,
    entries: Vec<Entry>,
    skipped: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    path: String,
    size: u64,
    sha1: String,
    modified_ms: u64,
    #[serde(default)]
    damaged: bool,
}

struct StoredBackup {
    id: String,
    size: u64,
    manifest: Manifest,
}

#[derive(Clone)]
pub struct SyncedInstance {
    pub folder: String,
    pub name: String,
    pub dot_minecraft: Arc<Path>,
    pub syncs: bool,
    /// Modpacks don't share the settings of mods
    pub is_modpack: bool,
}

impl SyncedInstance {
    fn syncs(&self, target: &str) -> bool {
        self.syncs && !(self.is_modpack && is_mod_config(target))
    }
}

pub struct SyncFiles {
    pub synced_dir: Arc<Path>,
    pub backups_dir: Arc<Path>,
    pub targets: SyncTargets,
    pub instances: Vec<SyncedInstance>,
}

#[derive(Default)]
struct Collected {
    files: BTreeMap<String, PathBuf>,
    links: BTreeMap<String, BTreeSet<String>>,
    skipped: Vec<String>,
}

/// Whether a file in a folder is a setting. `folder` is relative to the .minecraft folder
fn is_setting(folder: &str, file: &Path) -> bool {
    let extension = file.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
    match folder.split('/').next().unwrap_or_default() {
        "saves" | "screenshots" | "resourcepacks" | "downloads" | "flashback" | "schematics"
            | "Distant_Horizons_server_data" | ".voxy" | "voxy" | ".bobby" => false,
        // The options of a shader pack are in a text file next to it
        "shaderpacks" => extension == "txt",
        // Waypoints, but not the map itself
        "xaero" | "journeymap" => matches!(extension.as_str(), "txt" | "json" | "dat" | "cfg" | "properties"),
        _ => true,
    }
}

/// Whether a file was obviously destroyed, for example by a power loss while it was written
pub fn is_damaged(name: &str, content: &[u8]) -> bool {
    if content.iter().all(|byte| *byte == 0) {
        return true;
    }
    match name.rsplit('/').next().unwrap_or_default() {
        "options.txt" => !content.contains(&b':') || content.contains(&0),
        // Only the start and the end are checked, the launcher's own decoder is stricter than the game
        "servers.dat" | "hotbar.nbt" => !content.starts_with(&[0x1f, 0x8b]) && !(content.starts_with(&[0x0a]) && content.ends_with(&[0])),
        _ => false,
    }
}

fn is_damaged_file(name: &str, path: &Path) -> std::io::Result<bool> {
    // Most files are fine, which the first few bytes already show
    let needs_all = matches!(name.rsplit('/').next().unwrap_or_default(), "options.txt" | "servers.dat" | "hotbar.nbt");
    if !needs_all {
        let mut start = Vec::new();
        std::fs::File::open(path)?.take(256).read_to_end(&mut start)?;
        if start.iter().any(|byte| *byte != 0) {
            return Ok(false);
        }
    }
    Ok(is_damaged(name, &std::fs::read(path)?))
}

/// Junctions count as symlinks too
fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|metadata| metadata.file_type().is_symlink())
}

fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|metadata| metadata.is_dir())
}

fn has_content(path: &Path) -> bool {
    path.read_dir().is_ok_and(|mut read_dir| read_dir.next().is_some())
}

fn to_ms(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn from_ms(ms: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(ms)
}

fn sha1_hex(content: &[u8]) -> String {
    hex::encode(Sha1::digest(content))
}

fn shared_path(relative: &str) -> String {
    format!("shared/{relative}")
}

fn instance_path(folder: &str, relative: &str) -> String {
    format!("instances/{folder}/{relative}")
}

/// Splits a path in a backup into what it belongs to and the path in there
fn split_path(path: &str) -> Option<(SyncBackupScope, &str)> {
    if let Some(relative) = path.strip_prefix("shared/") {
        return Some((SyncBackupScope::Shared, relative));
    }
    let (folder, relative) = path.strip_prefix("instances/")?.split_once('/')?;
    Some((SyncBackupScope::Instance(folder.into()), relative))
}

fn is_in_folder(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

impl SyncFiles {
    fn instance(&self, folder: &str) -> Option<&SyncedInstance> {
        self.instances.iter().find(|instance| instance.folder == folder)
    }

    fn settings_folders(&self) -> BTreeSet<&str> {
        SETTINGS_FOLDERS.into_iter().chain(self.targets.folders.iter().map(|folder| &**folder))
            .filter(|folder| SafePath::new(folder).is_some())
            .collect()
    }

    fn root_files(&self) -> BTreeSet<&str> {
        ROOT_FILES.into_iter().chain(self.targets.files.iter().map(|file| &**file))
            .filter(|file| SafePath::new(file).is_some())
            .collect()
    }

    /// Find everything that belongs in a backup. With `only`, of a single instance and the shared files
    fn collect(&self, only: Option<&str>) -> Collected {
        let mut collected = Collected::default();

        let fallback = self.synced_dir.join("fallback_options.txt");
        if fallback.is_file() {
            collected.files.insert(shared_path("fallback_options.txt"), fallback);
        }
        for folder in self.settings_folders() {
            collect_folder(folder, &self.synced_dir.join(folder), &shared_path(folder), &mut collected);
        }

        for instance in &self.instances {
            if only.is_some_and(|only| only != instance.folder) {
                continue;
            }
            for file in self.root_files() {
                let path = instance.dot_minecraft.join(file);
                if path.is_file() {
                    collected.files.insert(instance_path(&instance.folder, file), path);
                }
            }
            for folder in self.settings_folders() {
                let path = instance.dot_minecraft.join(folder);
                if linking::is_targeting(&self.synced_dir.join(folder), &path) {
                    collected.links.entry(instance.folder.clone()).or_default().insert(folder.to_owned());
                } else {
                    collect_folder(folder, &path, &instance_path(&instance.folder, folder), &mut collected);
                }
            }
        }

        collected
    }

    /// Back up the current files. Automatic backups are skipped if nothing changed since the last one.
    /// Returns whether there is a new backup
    fn create(&self, reason: Reason, only: Option<&str>) -> std::io::Result<bool> {
        std::fs::create_dir_all(&self.backups_dir)?;
        self.remove_unfinished();

        let mut collected = self.collect(only);
        let mut fingerprint = Sha1::new();
        let mut unreadable = Vec::new();
        for (path, source) in &collected.files {
            match std::fs::read(source) {
                Ok(content) => {
                    fingerprint.update(path.as_bytes());
                    fingerprint.update([0]);
                    fingerprint.update(Sha1::digest(&content));
                },
                // Syncing might replace this one, so there has to be a copy of it
                Err(error) if !path.starts_with("shared/") && self.root_files().iter().any(|file| path.ends_with(&format!("/{file}"))) => {
                    return Err(Error::new(error.kind(), format!("Unable to read {}: {error}", source.display())));
                },
                Err(error) => {
                    log::warn!("Leaving {source:?} out of the backup: {error}");
                    unreadable.push(path.clone());
                },
            }
        }
        for path in unreadable {
            collected.files.remove(&path);
            collected.skipped.push(path);
        }
        if collected.files.is_empty() {
            return Ok(false);
        }
        for (folder, links) in &collected.links {
            fingerprint.update(format!("{folder}:{links:?}").as_bytes());
        }
        let fingerprint = hex::encode(fingerprint.finalize());

        if reason != Reason::Manual {
            let (backups, _) = self.stored();
            let previous = backups.iter().find(|backup| backup.manifest.launched.as_deref() == only
                && (only.is_some() == (backup.manifest.reason == Reason::BeforeLaunch)));
            if previous.is_some_and(|previous| previous.manifest.fingerprint == fingerprint) {
                return Ok(false);
            }
        }

        let created = SystemTime::now();
        let base_id = chrono::DateTime::<chrono::Local>::from(created).format("%Y-%m-%d_%H-%M-%S").to_string();
        let mut id = base_id.clone();
        let mut number = 1;
        while self.zip_path(&id).exists() {
            number += 1;
            id = format!("{base_id}_{number}");
        }

        let temp = self.backups_dir.join(format!("{id}.tmp"));
        let result = self.write_zip(&temp, collected, fingerprint, to_ms(created), reason, only)
            .and_then(|()| verify_zip(&temp))
            .and_then(|()| std::fs::rename(&temp, self.zip_path(&id)));
        if result.is_err() {
            _ = std::fs::remove_file(&temp);
        }
        result.map(|()| true)
    }

    fn write_zip(&self, temp: &Path, collected: Collected, fingerprint: String, created_ms: u64, reason: Reason, only: Option<&str>) -> std::io::Result<()> {
        let mut zip = ZipWriter::new(std::fs::File::create(temp)?);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let mut entries = Vec::with_capacity(collected.files.len());
        for (path, source) in &collected.files {
            let content = std::fs::read(source)?;
            let modified = std::fs::metadata(source).and_then(|metadata| metadata.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            zip.start_file(path.as_str(), options)?;
            zip.write_all(&content)?;
            entries.push(Entry {
                path: path.clone(),
                size: content.len() as u64,
                sha1: sha1_hex(&content),
                modified_ms: to_ms(modified),
                damaged: is_damaged(path, &content),
            });
        }

        let instances = self.instances.iter()
            .filter(|instance| only.is_none_or(|only| only == instance.folder))
            .map(|instance| (instance.folder.clone(), instance.name.clone()))
            .collect();
        let manifest = Manifest {
            created_ms, reason, launched: only.map(str::to_owned), fingerprint, instances, links: collected.links, entries, skipped: collected.skipped,
        };
        zip.start_file(MANIFEST, options)?;
        zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
        zip.finish()?.sync_all()
    }

    fn zip_path(&self, id: &str) -> PathBuf {
        self.backups_dir.join(format!("{id}.zip"))
    }

    /// What a crash in the middle of a backup left behind
    fn remove_unfinished(&self) {
        let Ok(read_dir) = std::fs::read_dir(&self.backups_dir) else { return };
        for path in read_dir.flatten().map(|entry| entry.path()) {
            if path.extension().is_some_and(|extension| extension == "tmp") {
                _ = std::fs::remove_file(path);
            }
        }
    }

    /// All backups with the newest first, and how many can't be read
    fn stored(&self) -> (Vec<StoredBackup>, usize) {
        let mut backups = Vec::new();
        let mut unreadable = 0;
        let Ok(read_dir) = std::fs::read_dir(&self.backups_dir) else { return (backups, unreadable) };
        for path in read_dir.flatten().map(|entry| entry.path()) {
            if path.extension().is_none_or(|extension| extension != "zip") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else { continue };
            match open_zip(&path) {
                Ok((_, manifest)) => backups.push(StoredBackup {
                    id: id.to_owned(),
                    size: std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0),
                    manifest,
                }),
                Err(error) => {
                    log::warn!("Unable to read the backup {path:?}: {error}");
                    unreadable += 1;
                },
            }
        }
        backups.sort_by(|a, b| (b.manifest.created_ms, &b.id).cmp(&(a.manifest.created_ms, &a.id)));
        (backups, unreadable)
    }

    fn list(&self) -> SyncBackups {
        let (stored, unreadable) = self.stored();
        let backups = stored.into_iter().map(|backup| {
            let manifest = backup.manifest;
            let mut counts: BTreeMap<Option<String>, usize> = BTreeMap::new();
            for entry in &manifest.entries {
                match split_path(&entry.path) {
                    Some((SyncBackupScope::Shared, _)) => *counts.entry(None).or_default() += 1,
                    Some((SyncBackupScope::Instance(folder), _)) => *counts.entry(Some(folder.to_string())).or_default() += 1,
                    None => {},
                }
            }
            let groups = counts.into_iter().map(|(folder, file_count)| match folder {
                None => SyncBackupGroup { scope: SyncBackupScope::Shared, name: "".into(), file_count, exists: true },
                Some(folder) => {
                    let current = self.instance(&folder);
                    let name = current.map(|instance| &instance.name).or(manifest.instances.get(&folder)).unwrap_or(&folder);
                    SyncBackupGroup { name: name.as_str().into(), file_count, exists: current.is_some(), scope: SyncBackupScope::Instance(folder.as_str().into()) }
                },
            }).collect();
            SyncBackup {
                id: backup.id.into(),
                created: from_ms(manifest.created_ms),
                reason: manifest.reason.into(),
                instance: manifest.launched.map(|folder| manifest.instances.get(&folder).unwrap_or(&folder).as_str().into()),
                size: backup.size,
                groups,
                skipped: manifest.skipped.len(),
            }
        }).collect();
        SyncBackups { folder: self.backups_dir.clone(), backups, unreadable }
    }

    /// Remove automatic backups that are no longer needed. The ones made by hand always stay
    fn prune(&self) {
        let (backups, _) = self.stored();
        let ages = backups.iter()
            .filter(|backup| backup.manifest.reason != Reason::Manual)
            .map(|backup| (backup.id.as_str(), backup.manifest.launched.as_deref(), backup.manifest.created_ms))
            .collect::<Vec<_>>();
        for id in outdated(&ages, to_ms(SystemTime::now())) {
            if let Err(error) = std::fs::remove_file(self.zip_path(id)) {
                log::warn!("Unable to remove the old backup {id}: {error}");
            }
        }
    }

    /// Whether a file can be written without ending up somewhere else through a link
    fn is_own_path(base: &Path, relative: &str) -> bool {
        let mut path = base.to_path_buf();
        for component in relative.split('/') {
            path.push(component);
            if is_link(&path) {
                return false;
            }
        }
        true
    }

    /// The places that a file of a backup belongs to now
    fn destinations(&self, manifest: &Manifest, path: &str, scopes: &HashSet<SyncBackupScope>) -> Vec<PathBuf> {
        let Some((scope, relative)) = split_path(path) else { return Vec::new() };
        let Some(safe_relative) = SafePath::new(relative) else { return Vec::new() };
        let mut destinations = Vec::new();
        let mut add = |base: &Path| if Self::is_own_path(base, relative) {
            destinations.push(safe_relative.to_path(base));
        };

        if scopes.contains(&scope) {
            match &scope {
                SyncBackupScope::Shared => add(&self.synced_dir),
                SyncBackupScope::Instance(folder) => if let Some(instance) = self.instance(folder) {
                    add(&instance.dot_minecraft);
                },
            }
        }
        // An instance that shared a folder back then but has its own now gets its files too
        if scope == SyncBackupScope::Shared {
            for (folder, links) in &manifest.links {
                if scopes.contains(&SyncBackupScope::Instance(folder.as_str().into()))
                    && links.iter().any(|link| is_in_folder(relative, link))
                    && let Some(instance) = self.instance(folder)
                {
                    add(&instance.dot_minecraft);
                }
            }
        }
        destinations
    }

    /// Put files of a backup back. Files that aren't in the backup are left alone
    fn restore(&self, id: &str, scopes: &HashSet<SyncBackupScope>) -> std::io::Result<SyncRestoreResult> {
        if !crate::fs::is_single_component_path_str(id) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let path = self.zip_path(id);
        let (mut zip, manifest) = open_zip(&path)?;

        // Everything is read and checked before the first file is replaced
        let mut writes = Vec::new();
        let mut skipped = 0;
        for entry in &manifest.entries {
            let Some((scope, _)) = split_path(&entry.path) else { continue };
            let mut destinations = self.destinations(&manifest, &entry.path, scopes);
            if entry.damaged {
                destinations.retain(|destination| !destination.exists());
            }
            if destinations.is_empty() {
                skipped += usize::from(scopes.contains(&scope));
                continue;
            }
            writes.push((entry.modified_ms, read_entry(&mut zip, entry)?, destinations));
        }
        // Syncing takes the newest file, so the one that was the newest has to be written last
        writes.sort_by_key(|(modified, ..)| *modified);

        let mut restored = 0;
        for (_, content, destinations) in writes {
            for destination in destinations {
                match crate::fs::write_safe(&destination, &content) {
                    Ok(()) => restored += 1,
                    Err(error) => {
                        log::error!("Unable to restore {destination:?}: {error}");
                        skipped += 1;
                    },
                }
            }
        }
        Ok(SyncRestoreResult { restored, skipped })
    }

    /// Find what is wrong, without changing anything
    fn scan(&self) -> Vec<SyncIssue> {
        let (backups, _) = self.stored();
        let mut issues = Vec::new();

        for target in &self.targets.folders {
            let Some(path) = SafePath::new(target) else { continue };
            let shared = path.to_path(&self.synced_dir);
            // Only the options of shader packs are backed up, so an empty folder just means that there are no packs
            if has_content(&shared) || &**target == "shaderpacks" && shared.exists() {
                continue;
            }
            let backup = newest_with_folder(&backups, target).map(|backup| from_ms(backup.manifest.created_ms));
            let is_used = || self.instances.iter().any(|instance| linking::is_targeting(&shared, &path.to_path(&instance.dot_minecraft)));
            if backup.is_some() || !shared.exists() && is_used() {
                issues.push(SyncIssue { kind: SyncIssueKind::SharedFolderLost { backup }, target: target.clone(), instance: None });
            }
        }

        let folders = self.targets.folders.iter().chain(syncing::default_folders()).collect::<BTreeSet<_>>();
        for instance in &self.instances {
            for target in &folders {
                let Some(path) = SafePath::new(target) else { continue };
                let shared = path.to_path(&self.synced_dir);
                let own = path.to_path(&instance.dot_minecraft);
                let enabled = instance.syncs(target) && self.targets.folders.contains(*target);
                let kind = if is_link(&own) && !own.exists() && !(enabled && linking::is_targeting(&shared, &own)) {
                    SyncIssueKind::BrokenLink
                } else if enabled && is_real_dir(&own) && has_content(&own) {
                    SyncIssueKind::OwnFolder
                } else {
                    continue;
                };
                issues.push(SyncIssue { kind, target: (*target).clone(), instance: Some((instance.folder.as_str().into(), instance.name.as_str().into())) });
            }
        }

        for (path, source) in self.collect(None).files {
            match is_damaged_file(&path, &source) {
                Ok(true) => {},
                Ok(false) => continue,
                Err(error) => {
                    log::warn!("Unable to check {source:?}: {error}");
                    continue;
                },
            }
            let Some((scope, relative)) = split_path(&path) else { continue };
            let instance = match &scope {
                SyncBackupScope::Shared => None,
                SyncBackupScope::Instance(folder) => self.instance(folder),
            };
            let fix = if let Some((backup, _)) = newest_good_entry(&backups, &path) {
                SyncFileFix::Backup(from_ms(backup.manifest.created_ms))
            } else if let Some(other) = instance.and_then(|instance| self.newest_good_file(relative, instance)) {
                SyncFileFix::OtherInstance(other.name.as_str().into())
            } else if std::fs::metadata(&source).is_ok_and(|metadata| metadata.len() > 0) {
                SyncFileFix::SetAside
            } else {
                // Some files are simply empty
                continue;
            };
            issues.push(SyncIssue {
                kind: SyncIssueKind::DamagedFile { fix },
                target: relative.into(),
                instance: instance.map(|instance| (instance.folder.as_str().into(), instance.name.as_str().into())),
            });
        }

        issues
    }

    /// The other instance with the newest good version of a synced file
    fn newest_good_file(&self, file: &str, except: &SyncedInstance) -> Option<&SyncedInstance> {
        if !except.syncs(file) || !self.targets.files.contains(file) {
            return None;
        }
        self.instances.iter()
            .filter(|instance| instance.syncs(file) && instance.folder != except.folder)
            .filter_map(|instance| {
                let path = instance.dot_minecraft.join(file);
                let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
                is_damaged_file(file, &path).is_ok_and(|damaged| !damaged).then_some((modified, instance))
            })
            .max_by_key(|(modified, _)| *modified)
            .map(|(_, instance)| instance)
    }

    /// Fix the given issues that still exist. Nothing is deleted: files without a place are kept next to it
    fn repair(&self, issues: &[SyncIssue]) -> SyncRepairResult {
        let mut result = SyncRepairResult::default();
        for issue in self.scan() {
            let is_requested = issues.iter().any(|requested| requested.target == issue.target && requested.instance == issue.instance
                && std::mem::discriminant(&requested.kind) == std::mem::discriminant(&issue.kind));
            if !is_requested {
                continue;
            }
            match self.repair_issue(&issue, &mut result.kept) {
                Ok(()) => result.repaired += 1,
                Err(error) => {
                    log::error!("Unable to repair {issue:?}: {error}");
                    result.failed += 1;
                },
            }
        }
        result
    }

    fn repair_issue(&self, issue: &SyncIssue, kept: &mut Vec<Arc<Path>>) -> std::io::Result<()> {
        let target = SafePath::new(&issue.target).ok_or(ErrorKind::InvalidInput)?;
        let instance = match &issue.instance {
            Some((folder, _)) => Some(self.instance(folder).ok_or(ErrorKind::NotFound)?),
            None => None,
        };
        let shared = target.to_path(&self.synced_dir);
        let own = target.to_path(instance.map_or(&self.synced_dir, |instance| &instance.dot_minecraft));

        match &issue.kind {
            SyncIssueKind::SharedFolderLost { .. } => {
                std::fs::create_dir_all(&shared)?;
                let (backups, _) = self.stored();
                let Some(backup) = newest_with_folder(&backups, &issue.target) else { return Ok(()) };
                let (mut zip, manifest) = open_zip(&self.zip_path(&backup.id))?;
                for entry in &manifest.entries {
                    let Some((SyncBackupScope::Shared, relative)) = split_path(&entry.path) else { continue };
                    if is_in_folder(relative, &issue.target) && let Some(safe_relative) = SafePath::new(relative) {
                        crate::fs::write_safe(&safe_relative.to_path(&self.synced_dir), &read_entry(&mut zip, entry)?)?;
                    }
                }
                Ok(())
            },
            SyncIssueKind::BrokenLink => {
                linking::remove_link(&own)?;
                if instance.is_some_and(|instance| instance.syncs(&issue.target)) && self.targets.folders.contains(&issue.target) {
                    std::fs::create_dir_all(&shared)?;
                    linking::link_dir(&shared, &own)?;
                }
                Ok(())
            },
            SyncIssueKind::OwnFolder => {
                std::fs::create_dir_all(&shared)?;
                // Only settings are merged, mixing the files of two worlds would destroy both
                let merge_folders = target.as_str().split('/').next() == Some("config");
                move_missing(&own, &shared, merge_folders)?;
                if has_content(&own) {
                    let name = own.file_name().and_then(|name| name.to_str()).ok_or(ErrorKind::InvalidInput)?;
                    let parent = own.parent().ok_or(ErrorKind::InvalidInput)?;
                    let aside = parent.join(&*crate::fs::unique_name(parent, &format!("{name} (own)"), true));
                    std::fs::rename(&own, &aside)?;
                    kept.push(aside.into());
                } else {
                    std::fs::remove_dir(&own)?;
                }
                linking::link_dir(&shared, &own)
            },
            SyncIssueKind::DamagedFile { .. } => {
                let path = match &issue.instance {
                    Some((folder, _)) => instance_path(folder, &issue.target),
                    None => shared_path(&issue.target),
                };
                let (backups, _) = self.stored();
                if let Some((backup, entry)) = newest_good_entry(&backups, &path) {
                    let (mut zip, _) = open_zip(&self.zip_path(&backup.id))?;
                    return crate::fs::write_safe(&own, &read_entry(&mut zip, entry)?);
                }
                if let Some(other) = instance.and_then(|instance| self.newest_good_file(&issue.target, instance)) {
                    return crate::fs::fastcopy(&target.to_path(&other.dot_minecraft), &own, true, false);
                }
                let name = own.file_name().and_then(|name| name.to_str()).ok_or(ErrorKind::InvalidInput)?;
                let parent = own.parent().ok_or(ErrorKind::InvalidInput)?;
                std::fs::rename(&own, parent.join(&*crate::fs::unique_name(parent, &format!("{name}.damaged"), false)))
            },
        }
    }
}

fn collect_folder(folder: &str, path: &Path, prefix: &str, collected: &mut Collected) {
    if !is_real_dir(path) {
        return;
    }
    // The tiles of a map can be tens of thousands of files
    let entries = walkdir::WalkDir::new(path).into_iter().filter_entry(|entry| entry.file_name() != "world-map");
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                log::warn!("Unable to back up a part of {path:?}: {error}");
                collected.skipped.push(prefix.to_owned());
                continue;
            },
        };
        if !entry.file_type().is_file() || !is_setting(folder, entry.path()) {
            continue;
        }
        let Some(relative) = entry.path().strip_prefix(path).ok().and_then(SafePath::from_std_path) else {
            collected.skipped.push(format!("{prefix}/{}", entry.file_name().to_string_lossy()));
            continue;
        };
        let name = format!("{prefix}/{}", relative.as_str());
        if entry.metadata().is_ok_and(|metadata| metadata.len() > MAX_FILE_SIZE) {
            collected.skipped.push(name);
        } else {
            collected.files.insert(name, entry.into_path());
        }
    }
}

type Zip = ZipArchive<std::io::BufReader<std::fs::File>>;

fn open_zip(path: &Path) -> std::io::Result<(Zip, Manifest)> {
    let mut zip = ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path)?))?;
    let manifest = serde_json::from_reader(std::io::BufReader::new(zip.by_name(MANIFEST)?))?;
    Ok((zip, manifest))
}

fn read_entry(zip: &mut Zip, entry: &Entry) -> std::io::Result<Vec<u8>> {
    let mut content = Vec::new();
    zip.by_name(&entry.path)?.read_to_end(&mut content)?;
    if sha1_hex(&content) != entry.sha1 {
        return Err(Error::new(ErrorKind::InvalidData, format!("{} is damaged in the backup", entry.path)));
    }
    Ok(content)
}

/// A backup only counts once everything in it can be read back
fn verify_zip(path: &Path) -> std::io::Result<()> {
    let (mut zip, manifest) = open_zip(path)?;
    for entry in &manifest.entries {
        read_entry(&mut zip, entry)?;
    }
    Ok(())
}

fn newest_with_folder<'a>(backups: &'a [StoredBackup], folder: &str) -> Option<&'a StoredBackup> {
    backups.iter().find(|backup| backup.manifest.entries.iter()
        .any(|entry| entry.path.strip_prefix("shared/").is_some_and(|relative| is_in_folder(relative, folder))))
}

fn newest_good_entry<'a>(backups: &'a [StoredBackup], path: &str) -> Option<(&'a StoredBackup, &'a Entry)> {
    backups.iter().find_map(|backup| {
        let entry = backup.manifest.entries.iter().find(|entry| entry.path == path && !entry.damaged)?;
        Some((backup, entry))
    })
}

/// The automatic backups to remove. Given are the id, the launched instance and the time, with the newest first.
/// Of each instance the last 15 stay, one for each of the last 14 days and one for each of the last 8 weeks.
fn outdated<'a>(backups: &[(&'a str, Option<&str>, u64)], now_ms: u64) -> Vec<&'a str> {
    const DAY: u64 = 24 * 60 * 60 * 1000;
    let mut counts: BTreeMap<Option<&str>, usize> = BTreeMap::new();
    let mut days = HashSet::new();
    let mut weeks = HashSet::new();
    let mut outdated = Vec::new();
    for (id, instance, created) in backups {
        let count = counts.entry(*instance).or_default();
        *count += 1;
        let age = now_ms.saturating_sub(*created);
        // Not short-circuited, a backup that stays for one reason also stands for its day and its week
        let first_of_day = days.insert((*instance, created / DAY));
        let first_of_week = weeks.insert((*instance, created / (7 * DAY)));
        let stays = *count <= 15 || first_of_day && age <= 14 * DAY || first_of_week && age <= 56 * DAY;
        if !stays {
            outdated.push(*id);
        }
    }
    outdated
}

/// Move everything that `to` doesn't have yet
fn move_missing(from: &Path, to: &Path, merge_folders: bool) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let (source, target) = { let entry = entry?; (entry.path(), to.join(entry.file_name())) };
        if target.symlink_metadata().is_err() {
            crate::fs::rename_with_fallback_across_devices(&source, &target)?;
        } else if merge_folders && is_real_dir(&source) && is_real_dir(&target) {
            move_missing(&source, &target, true)?;
            if !has_content(&source) {
                std::fs::remove_dir(&source)?;
            }
        }
    }
    Ok(())
}

impl BackendState {
    fn sync_files(&self) -> SyncFiles {
        let targets = self.config.lock().get().sync_targets.clone();
        let mut state = self.instance_state.write();
        let instances = state.instances.iter_mut().filter_map(|instance| Some(SyncedInstance {
            folder: instance.root_path.file_name()?.to_str()?.to_owned(),
            name: instance.name.as_str().to_owned(),
            dot_minecraft: instance.dot_minecraft_path.clone(),
            syncs: !instance.configuration.get().disable_file_syncing,
            is_modpack: instance.configuration.get().is_modpack,
        })).collect();
        SyncFiles {
            synced_dir: self.directories.synced_dir.clone(),
            backups_dir: self.directories.sync_backups_dir.clone(),
            targets,
            instances,
        }
    }

    /// The game writes its settings when it closes, which would undo whatever is replaced now
    fn check_none_running(&self) -> Result<(), SyncFailure> {
        let mut state = self.instance_state.write();
        for instance in state.instances.iter_mut() {
            if !instance.processes.is_empty() || !instance.closing_processes.is_empty()
                || instance.launch_keepalive.as_ref().is_some_and(|keepalive| keepalive.is_alive())
            {
                return Err(SyncFailure::Running(instance.name.as_str().into()));
            }
        }
        Ok(())
    }

    /// Run something that works on the synced files, without blocking anything else
    async fn with_sync_files<T: Send + 'static>(self: &Arc<Self>, run: impl FnOnce(&Self, &SyncFiles) -> T + Send + 'static) -> Option<T> {
        let backend = self.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _lock = FILES_LOCK.lock();
            run(&backend, &backend.sync_files())
        }).await;
        result.inspect_err(|error| log::error!("Working on the synced files failed: {error}")).ok()
    }

    /// Link and copy the synced files to an instance. If there is no backup, no file is replaced
    pub async fn back_up_and_sync_instance(self: &Arc<Self>, id: InstanceID) {
        self.with_sync_files(move |backend, files| {
            let folder = backend.instance_state.write().instances.get_mut(id)
                .and_then(|instance| Some(instance.root_path.file_name()?.to_str()?.to_owned()));
            let Some(folder) = folder else { return };

            let backup = files.create(Reason::BeforeLaunch, Some(&folder));
            if let Err(error) = &backup {
                log::error!("Unable to back up the settings: {error}");
                backend.send.send_error(format!("Unable to back up the settings, so the files weren't synced: {error}"));
            }
            for error in backend.apply_syncing_to_instance(id, backup.is_ok()) {
                log::error!("{error}");
                backend.send.send_error(error);
            }
            if backup.is_ok_and(|is_new| is_new) {
                files.prune();
            }
        }).await;
    }

    pub async fn set_syncing(self: &Arc<Self>, target: Arc<str>, is_file: bool, value: bool) {
        self.with_sync_files(move |backend, files| {
            if let Err(error) = files.create(Reason::BeforeChange, None) {
                backend.send.send_error(format!("Unable to back up the settings, so nothing was changed: {error}"));
                return;
            }
            let result = if value {
                syncing::enable_all(&target, is_file, &mut backend.instance_state.write(), &backend.directories)
            } else {
                syncing::disable_all(&target, is_file, &backend.directories).map(|()| true)
            };
            match result {
                Ok(true) => {},
                Ok(false) => {
                    backend.send.send_error("Unable to enable syncing");
                    return;
                },
                Err(error) => {
                    backend.send.send_error(format!("Error while changing syncing: {error}"));
                    return;
                },
            }
            backend.config.lock().modify(|config| {
                let (set, other_set) = if is_file {
                    (&mut config.sync_targets.files, &mut config.sync_targets.folders)
                } else {
                    (&mut config.sync_targets.folders, &mut config.sync_targets.files)
                };
                other_set.remove(&target);
                if value {
                    set.insert(target);
                } else {
                    set.remove(&target);
                }
            });
            files.prune();
        }).await;
    }

    pub async fn sync_backups(self: &Arc<Self>) -> Option<SyncBackups> {
        self.with_sync_files(|_, files| files.list()).await
    }

    pub async fn create_sync_backup(self: &Arc<Self>) -> Result<(), SyncFailure> {
        self.with_sync_files(|_, files| files.create(Reason::Manual, None).map(|_| ()).map_err(failure)).await.unwrap_or_else(|| Err(panicked()))
    }

    pub async fn delete_sync_backup(self: &Arc<Self>, id: Arc<str>) -> Result<(), SyncFailure> {
        self.with_sync_files(move |_, files| {
            if !crate::fs::is_single_component_path_str(&id) {
                return Err(failure(ErrorKind::InvalidInput.into()));
            }
            crate::fs::move_to_trash(&files.zip_path(&id)).map_err(failure)
        }).await.unwrap_or_else(|| Err(panicked()))
    }

    pub async fn restore_sync_backup(self: &Arc<Self>, id: Arc<str>, scopes: Vec<SyncBackupScope>) -> Result<SyncRestoreResult, SyncFailure> {
        self.with_sync_files(move |backend, files| {
            backend.check_none_running()?;
            files.create(Reason::BeforeRestore, None).map_err(failure)?;
            let result = files.restore(&id, &scopes.into_iter().collect()).map_err(failure);
            files.prune();
            result
        }).await.unwrap_or_else(|| Err(panicked()))
    }

    pub async fn scan_sync(self: &Arc<Self>) -> Vec<SyncIssue> {
        self.with_sync_files(|_, files| files.scan()).await.unwrap_or_default()
    }

    pub async fn repair_sync(self: &Arc<Self>, issues: Vec<SyncIssue>) -> Result<SyncRepairResult, SyncFailure> {
        self.with_sync_files(move |backend, files| {
            backend.check_none_running()?;
            files.create(Reason::BeforeRepair, None).map_err(failure)?;
            let result = files.repair(&issues);
            files.prune();
            Ok(result)
        }).await.unwrap_or_else(|| Err(panicked()))
    }
}

fn failure(error: Error) -> SyncFailure {
    log::error!("Working on the synced files failed: {error}");
    SyncFailure::Other(error.to_string().into())
}

fn panicked() -> SyncFailure {
    SyncFailure::Other("Internal error, see the log".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVERS: &[u8] = b"\x0a\0\0\x09\0\x07servers\x0a\0\0\0\0\0";

    struct Setup {
        dir: PathBuf,
        files: SyncFiles,
    }

    impl Setup {
        fn new(files: &[&str], folders: &[&str]) -> Self {
            let dir = crate::fs::test_dir();
            let instances = ["a", "b"].map(|name| {
                let dot_minecraft: Arc<Path> = dir.join("instances").join(name).join(".minecraft").into();
                std::fs::create_dir_all(&dot_minecraft).unwrap();
                SyncedInstance { folder: name.to_owned(), name: name.to_uppercase(), dot_minecraft, syncs: true, is_modpack: false }
            }).into();
            let synced_dir: Arc<Path> = dir.join("synced").into();
            std::fs::create_dir_all(&synced_dir).unwrap();
            let targets = SyncTargets {
                files: files.iter().map(|file| Arc::from(*file)).collect(),
                folders: folders.iter().map(|folder| Arc::from(*folder)).collect(),
            };
            Self { files: SyncFiles { synced_dir, backups_dir: dir.join("sync_backups").into(), targets, instances }, dir }
        }

        fn write(&self, path: &str, content: impl AsRef<[u8]>) {
            let path = self.dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.dir.join(path)).unwrap()
        }

        fn link(&self, instance: &str, folder: &str) {
            let shared = self.files.synced_dir.join(folder);
            std::fs::create_dir_all(&shared).unwrap();
            linking::link_dir(&shared, &self.dir.join("instances").join(instance).join(".minecraft").join(folder)).unwrap();
        }

        fn repair_all(&self) -> SyncRepairResult {
            self.files.repair(&self.files.scan())
        }

        fn all_scopes() -> HashSet<SyncBackupScope> {
            [SyncBackupScope::Shared, SyncBackupScope::Instance("a".into()), SyncBackupScope::Instance("b".into())].into()
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn backs_up_settings_and_restores_them() {
        let setup = Setup::new(&["options.txt"], &["config"]);
        setup.link("a", "config");
        setup.write("synced/config/mod.toml", "shared");
        setup.write("instances/a/.minecraft/options.txt", "fov:1\n");
        setup.write("instances/b/.minecraft/config/own.toml", "own");
        setup.write("instances/b/.minecraft/saves/world/level.dat", "world");
        setup.write("instances/b/.minecraft/shaderpacks/pack.zip", "zip");
        setup.write("instances/b/.minecraft/shaderpacks/pack.zip.txt", "SHADOWS=on");
        assert!(setup.files.create(Reason::Manual, None).unwrap());

        let list = setup.files.list();
        assert_eq!((list.backups.len(), list.unreadable), (1, 0));
        let groups = list.backups[0].groups.iter().map(|group| (&*group.name, group.file_count)).collect::<Vec<_>>();
        assert_eq!(groups, [("", 1), ("A", 1), ("B", 2)]);

        setup.write("synced/config/mod.toml", "broken");
        setup.write("synced/config/new.toml", "new");
        std::fs::remove_file(setup.dir.join("instances/a/.minecraft/options.txt")).unwrap();
        setup.write("instances/b/.minecraft/config/own.toml", "");
        let result = setup.files.restore(&list.backups[0].id, &Setup::all_scopes()).unwrap();
        assert_eq!((result.restored, result.skipped), (4, 0));
        assert_eq!(setup.read("synced/config/mod.toml"), "shared");
        assert_eq!(setup.read("synced/config/new.toml"), "new");
        assert_eq!(setup.read("instances/a/.minecraft/options.txt"), "fov:1\n");
        assert_eq!(setup.read("instances/b/.minecraft/config/own.toml"), "own");
    }

    #[test]
    fn restores_only_what_was_chosen() {
        let setup = Setup::new(&[], &[]);
        setup.write("instances/a/.minecraft/options.txt", "fov:1\n");
        setup.write("instances/b/.minecraft/options.txt", "fov:1\n");
        setup.files.create(Reason::Manual, None).unwrap();
        setup.write("instances/a/.minecraft/options.txt", "fov:2\n");
        setup.write("instances/b/.minecraft/options.txt", "fov:2\n");

        let id = setup.files.list().backups[0].id.clone();
        setup.files.restore(&id, &[SyncBackupScope::Instance("a".into())].into()).unwrap();
        assert_eq!(setup.read("instances/a/.minecraft/options.txt"), "fov:1\n");
        assert_eq!(setup.read("instances/b/.minecraft/options.txt"), "fov:2\n");
        assert!(setup.files.restore("../a", &Setup::all_scopes()).is_err());
    }

    #[test]
    fn an_instance_that_no_longer_shares_a_folder_gets_its_files_back() {
        let setup = Setup::new(&[], &["config"]);
        setup.link("a", "config");
        setup.write("synced/config/mod.toml", "shared");
        setup.files.create(Reason::BeforeChange, None).unwrap();
        linking::remove_link(&setup.dir.join("instances/a/.minecraft/config")).unwrap();

        let id = setup.files.list().backups[0].id.clone();
        setup.files.restore(&id, &[SyncBackupScope::Instance("a".into())].into()).unwrap();
        assert_eq!(setup.read("instances/a/.minecraft/config/mod.toml"), "shared");
    }

    #[test]
    fn a_damaged_backup_changes_nothing() {
        let setup = Setup::new(&[], &[]);
        setup.write("instances/a/.minecraft/options.txt", "fov:1\n");
        setup.files.create(Reason::Manual, None).unwrap();
        let id = setup.files.list().backups[0].id.clone();
        let zip = setup.files.zip_path(&id);
        let mut content = std::fs::read(&zip).unwrap();
        let data = 30 + "instances/a/options.txt".len();
        content[data + 1] ^= 0xff;
        std::fs::write(&zip, content).unwrap();
        setup.write("instances/a/.minecraft/options.txt", "fov:2\n");

        assert!(setup.files.restore(&id, &Setup::all_scopes()).is_err());
        assert_eq!(setup.read("instances/a/.minecraft/options.txt"), "fov:2\n");
        std::fs::write(&zip, "not a zip").unwrap();
        assert_eq!(setup.files.list().unreadable, 1);
    }

    #[test]
    fn automatic_backups_are_only_made_after_a_change() {
        let setup = Setup::new(&[], &[]);
        assert!(!setup.files.create(Reason::BeforeLaunch, Some("a")).unwrap());
        setup.write("instances/a/.minecraft/options.txt", "fov:1\n");
        assert!(setup.files.create(Reason::BeforeLaunch, Some("a")).unwrap());
        assert!(!setup.files.create(Reason::BeforeLaunch, Some("a")).unwrap());
        setup.write("instances/b/.minecraft/options.txt", "fov:1\n");
        assert!(!setup.files.create(Reason::BeforeLaunch, Some("a")).unwrap());
        setup.write("instances/a/.minecraft/options.txt", "fov:2\n");
        assert!(setup.files.create(Reason::BeforeLaunch, Some("a")).unwrap());
        assert!(setup.files.create(Reason::Manual, None).unwrap());
        assert!(setup.files.create(Reason::Manual, None).unwrap());
        assert_eq!(setup.files.list().backups.len(), 4);
    }

    #[test]
    fn old_backups_are_thinned_out() {
        const HOUR: u64 = 60 * 60 * 1000;
        let now = 20_000 * 24 * HOUR;
        // One every hour for 100 days
        let ids = (0..2400).map(|hour| hour.to_string()).collect::<Vec<_>>();
        let backups = ids.iter().enumerate().map(|(hour, id)| (id.as_str(), Some("a"), now - hour as u64 * HOUR)).collect::<Vec<_>>();
        let removed = outdated(&backups, now).into_iter().collect::<HashSet<_>>();
        let kept = backups.iter().filter(|(id, ..)| !removed.contains(id)).count();
        assert!((15..=45).contains(&kept), "{kept}");
        assert!((0..15).all(|hour| !removed.contains(ids[hour].as_str())));
        // Another instance has its own backups
        assert!(outdated(&[("x", Some("b"), 0)], now).is_empty());
    }

    #[test]
    fn damaged_files_are_recognized() {
        assert!(is_damaged("options.txt", b""));
        assert!(is_damaged("options.txt", &[0; 100]));
        assert!(is_damaged("options.txt", b"fov"));
        assert!(!is_damaged("options.txt", b"fov:1"));
        assert!(!is_damaged("servers.dat", SERVERS));
        assert!(is_damaged("servers.dat", &SERVERS[..SERVERS.len() - 6]) || is_damaged("servers.dat", b"\x0a\0\0\x09\0\x07ser"));
        assert!(is_damaged("servers.dat", b"text"));
        assert!(!is_damaged("config/mod.toml", b"a"));
    }

    #[test]
    fn repairs_a_damaged_file_from_a_backup() {
        let setup = Setup::new(&["servers.dat"], &[]);
        setup.write("instances/a/.minecraft/servers.dat", SERVERS);
        setup.files.create(Reason::Manual, None).unwrap();
        setup.write("instances/a/.minecraft/servers.dat", [0; 40]);
        // The newest backup has the damaged file
        setup.files.create(Reason::Manual, None).unwrap();

        assert!(matches!(setup.files.scan()[..], [SyncIssue { kind: SyncIssueKind::DamagedFile { fix: SyncFileFix::Backup(_) }, .. }]));
        assert_eq!(setup.repair_all().repaired, 1);
        assert_eq!(std::fs::read(setup.dir.join("instances/a/.minecraft/servers.dat")).unwrap(), SERVERS);
        assert!(setup.files.scan().is_empty());
    }

    #[test]
    fn repairs_a_damaged_file_without_a_backup() {
        let setup = Setup::new(&["servers.dat"], &[]);
        setup.write("instances/a/.minecraft/servers.dat", [0; 40]);
        setup.write("instances/b/.minecraft/servers.dat", SERVERS);
        assert_eq!(setup.repair_all().repaired, 1);
        assert_eq!(std::fs::read(setup.dir.join("instances/a/.minecraft/servers.dat")).unwrap(), SERVERS);

        // This one isn't synced, so there is nothing to take instead
        setup.write("instances/a/.minecraft/options.txt", [0; 40]);
        assert_eq!(setup.repair_all().repaired, 1);
        assert!(!setup.dir.join("instances/a/.minecraft/options.txt").exists());
        assert!(setup.dir.join("instances/a/.minecraft/options.txt.damaged").exists());
    }

    #[test]
    fn repairs_a_lost_shared_folder() {
        let setup = Setup::new(&[], &["config"]);
        setup.link("a", "config");
        setup.write("synced/config/sub/mod.toml", "shared");
        setup.files.create(Reason::BeforeLaunch, Some("a")).unwrap();
        std::fs::remove_dir_all(setup.dir.join("synced/config")).unwrap();

        let issues = setup.files.scan();
        assert!(matches!(issues[..], [SyncIssue { kind: SyncIssueKind::SharedFolderLost { backup: Some(_) }, .. }]), "{issues:?}");
        assert_eq!(setup.repair_all().repaired, 1);
        assert_eq!(setup.read("instances/a/.minecraft/config/sub/mod.toml"), "shared");
        assert!(setup.files.scan().is_empty());
    }

    #[test]
    fn repairs_a_broken_link() {
        let setup = Setup::new(&[], &["saves"]);
        let elsewhere = setup.dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        linking::link_dir(&elsewhere, &setup.dir.join("instances/a/.minecraft/saves")).unwrap();
        linking::link_dir(&elsewhere, &setup.dir.join("instances/a/.minecraft/xaero")).unwrap();
        assert!(setup.files.scan().is_empty());
        std::fs::remove_dir(&elsewhere).unwrap();

        assert_eq!(setup.repair_all().repaired, 2);
        assert!(linking::is_targeting(&setup.files.synced_dir.join("saves"), &setup.dir.join("instances/a/.minecraft/saves")));
        assert!(setup.dir.join("instances/a/.minecraft/xaero").symlink_metadata().is_err());
    }

    #[test]
    fn joins_an_own_folder_without_losing_anything() {
        let setup = Setup::new(&[], &["config", "saves"]);
        setup.write("synced/config/both.toml", "shared");
        setup.write("synced/config/sub/shared.toml", "shared");
        setup.write("instances/a/.minecraft/config/both.toml", "own");
        setup.write("instances/a/.minecraft/config/sub/own.toml", "own");
        setup.write("synced/saves/World/level.dat", "shared");
        setup.write("instances/a/.minecraft/saves/World/region.dat", "own");
        setup.write("instances/a/.minecraft/saves/Other/level.dat", "own");

        let result = setup.repair_all();
        assert_eq!((result.repaired, result.failed, result.kept.len()), (2, 0, 2));
        assert_eq!(setup.read("instances/a/.minecraft/config/both.toml"), "shared");
        assert_eq!(setup.read("instances/a/.minecraft/config/sub/own.toml"), "own");
        assert_eq!(setup.read("instances/a/.minecraft/config (own)/both.toml"), "own");
        assert_eq!(setup.read("synced/saves/Other/level.dat"), "own");
        assert_eq!(setup.read("instances/a/.minecraft/saves (own)/World/region.dat"), "own");
        assert!(!setup.dir.join("synced/saves/World/region.dat").exists());
        assert!(setup.files.scan().is_empty());
    }
    #[test]
    fn modpacks_keep_their_own_mod_settings() {
        let mut setup = Setup::new(&[], &["config", "saves"]);
        setup.files.instances[0].is_modpack = true;
        setup.write("synced/config/mod.toml", "shared");
        setup.write("instances/a/.minecraft/config/mod.toml", "pack");
        setup.write("instances/a/.minecraft/saves/World/level.dat", "own");

        let result = setup.repair_all();
        // Only the worlds are shared
        assert_eq!((result.repaired, result.failed), (1, 0));
        assert_eq!(setup.read("instances/a/.minecraft/config/mod.toml"), "pack");
        assert_eq!(setup.read("synced/config/mod.toml"), "shared");
        assert_eq!(setup.read("synced/saves/World/level.dat"), "own");
        assert!(setup.files.scan().is_empty());
    }
}
