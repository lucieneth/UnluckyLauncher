//! Remembers where every file in an instance came from, and which version of it was installed.
//!
//! The record is only information about files, it never decides what the instance contains. Files that were added or
//! removed outside of the launcher are picked up by [`BackendState::reconcile_content_record`].

use std::{collections::BTreeMap, io::Read, path::{Path, PathBuf}, sync::Arc};

use bridge::instance::{ContentFolder, InstanceContentSummary, InstanceID};
use rustc_hash::FxHashSet;
use schema::{content::{ContentInstallReason, ContentSource}, loader::Loader, modrinth::ModrinthVersionsFromHashesRequest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use strum::IntoEnumIterator;
use ustr::Ustr;

use crate::{BackendState, instance::Instance, metadata::items::ModrinthVersionsFromHashesMetadataItem, persistent::Persistent};

pub(crate) const FILE_NAME: &str = "unlucky_content.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "platform", rename_all = "snake_case")]
pub(crate) enum RecordedSource {
    Modrinth { project_id: Arc<str> },
    Curseforge { project_id: u32 },
    /// Nobody knows where the file came from, usually because it was added by hand
    #[serde(other)]
    Local,
}

impl From<&ContentSource> for RecordedSource {
    fn from(source: &ContentSource) -> Self {
        match source {
            ContentSource::ModrinthProject { project_id } => Self::Modrinth { project_id: project_id.clone() },
            ContentSource::CurseforgeProject { project_id } => Self::Curseforge { project_id: *project_id },
            ContentSource::Manual | ContentSource::ModrinthUnknown => Self::Local,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ContentRecord {
    /// The name of the file while it's enabled
    pub filename: String,
    #[serde(flatten)]
    pub source: RecordedSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<Arc<str>>,
    pub sha512: String,
    pub size: u64,
    /// Unknown for files that weren't installed by the launcher
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ContentInstallReason>,
    pub loader: Loader,
    pub minecraft_version: String,
    pub installed_at_unix_ms: i64,
}

/// The records of an instance by the hex encoded sha1 of the file
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct ContentRecords {
    #[serde(default)]
    pub files: BTreeMap<String, ContentRecord>,
}

impl ContentRecords {
    /// Add the record of a file that was just installed, possibly in place of the file with the name `replaced`
    pub fn installed(&mut self, sha1: &[u8; 20], replaced: Option<&str>, mut record: ContentRecord) {
        let sha1 = hex::encode(sha1);
        let replaced = replaced.map(enabled_filename).and_then(|replaced| {
            self.files.iter().find(|(_, record)| record.filename == replaced).map(|(sha1, _)| sha1.clone())
        });
        let previous = match replaced {
            Some(replaced) => self.files.remove(&replaced),
            None => self.files.get(&sha1).cloned(),
        };
        // An update doesn't change why the file is there. Neither does another mod that also needs it.
        if let Some(previous) = previous
            && let Some(reason) = previous.reason
            && matches!(record.reason, Some(ContentInstallReason::Update | ContentInstallReason::Dependency))
        {
            record.reason = Some(reason);
        }
        self.files.insert(sha1, record);
    }
}

/// Disabling a file adds an extension, which shouldn't make it a different file
pub(crate) fn enabled_filename(filename: &str) -> &str {
    filename.strip_suffix(".disabled").unwrap_or(filename)
}

pub(crate) fn load(instance_root: &Path) -> Persistent<ContentRecords> {
    Persistent::load(instance_root.join(FILE_NAME).into())
}

pub(crate) fn now_unix_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn sha512_and_size(path: &Path) -> std::io::Result<(String, u64)> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha512::new();
    let mut buffer = vec![0; 1 << 16];
    let mut size = 0;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok((hex::encode(hasher.finalize()), size));
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
}

/// Modrinth and CurseForge both put the id of the version in their download urls
pub(crate) fn version_id_from_url(url: &str) -> Option<Arc<str>> {
    if let Some(remainder) = url.strip_prefix("https://cdn.modrinth.com/data/") {
        let mut parts = remainder.split('/');
        parts.next()?;
        return (parts.next()? == "versions").then(|| parts.next()).flatten().map(Arc::from);
    }

    let host_and_path = url.strip_prefix("https://")?;
    let (host, path) = host_and_path.split_once('/')?;
    if !host.ends_with(".forgecdn.net") {
        return None;
    }
    // The file 4567123 is at files/4567/123
    let mut parts = path.strip_prefix("files/")?.split('/');
    let thousands: u32 = parts.next()?.parse().ok()?;
    let rest: u32 = parts.next()?.parse().ok()?;
    let id = thousands.checked_mul(1000)?.checked_add(rest)?;
    Some(id.to_string().into())
}

pub(crate) struct InstalledFile {
    pub sha1: [u8; 20],
    /// The name of the file that this one was installed in place of
    pub replaced: Option<String>,
    pub path: PathBuf,
    pub version_id: Option<Arc<str>>,
    pub reason: ContentInstallReason,
}

impl BackendState {
    pub(crate) async fn record_installed_files(&self, instance_root: Arc<Path>, files: Vec<InstalledFile>, loader: Loader, minecraft_version: Ustr) {
        if files.is_empty() {
            return;
        }

        let sources: Vec<RecordedSource> = {
            let sources = self.mod_metadata_manager.read_content_sources();
            files.iter().map(|file| RecordedSource::from(&sources.get(&file.sha1))).collect()
        };

        let result = tokio::task::spawn_blocking(move || {
            let installed_at_unix_ms = now_unix_ms();
            let records: Vec<_> = files.into_iter().zip(sources).filter_map(|(file, source)| {
                let (sha512, size) = match sha512_and_size(&file.path) {
                    Ok(result) => result,
                    Err(err) => {
                        log::warn!("Unable to read {:?} to record its version: {err}", file.path);
                        return None;
                    },
                };
                let filename = file.path.file_name()?.to_string_lossy();
                Some((file.sha1, file.replaced, ContentRecord {
                    filename: enabled_filename(&filename).to_string(),
                    source,
                    version_id: file.version_id,
                    sha512,
                    size,
                    reason: Some(file.reason),
                    loader,
                    minecraft_version: minecraft_version.to_string(),
                    installed_at_unix_ms,
                }))
            }).collect();

            load(&instance_root).modify(|content| {
                for (sha1, replaced, record) in records {
                    content.installed(&sha1, replaced.as_deref(), record);
                }
            });
        }).await;
        if let Err(err) = result {
            log::error!("Unable to record installed files: {err}");
        }
    }

    /// Bring the record of an instance up to date with its files, and look up the files without a known source.
    ///
    /// Returns the content of the instance together with its records.
    pub(crate) async fn reconcile_content_record(self: &Arc<Self>, id: InstanceID) -> Option<Vec<(InstanceContentSummary, ContentRecord)>> {
        let folders = ContentFolder::iter().map(|folder| Instance::load_content(self.clone(), id, folder));
        let content: Vec<InstanceContentSummary> = futures::future::join_all(folders).await.into_iter()
            .flatten()
            .flat_map(|content| content.to_vec())
            .collect();

        let (root, directories, loader, minecraft_version) = {
            let mut state = self.instance_state.write();
            let instance = state.instances.get_mut(id)?;
            let configuration = instance.configuration.get();
            let (loader, minecraft_version) = (configuration.loader, configuration.minecraft_version);
            (instance.root_path.clone(), instance.get_active_content_directories(), loader, minecraft_version)
        };

        let known = {
            let root = root.clone();
            tokio::task::spawn_blocking(move || load(&root).get().files.clone()).await.ok()?
        };

        let mut records: BTreeMap<String, ContentRecord> = BTreeMap::new();
        let mut to_hash = Vec::new();
        for summary in &content {
            let sha1 = hex::encode(summary.content_summary.hash);
            if let Some(record) = known.get(&sha1) {
                records.insert(sha1, record.clone());
            } else {
                to_hash.push((sha1, enabled_filename(&summary.filename).to_string(), directories.resolve(summary.instance_path()).to_path_buf()));
            }
        }

        let hashed = tokio::task::spawn_blocking(move || {
            to_hash.into_iter().filter_map(|(sha1, filename, path)| {
                match sha512_and_size(&path) {
                    Ok((sha512, size)) => Some((sha1, filename, sha512, size)),
                    Err(err) => {
                        log::warn!("Unable to read {path:?} to record its version: {err}");
                        None
                    },
                }
            }).collect::<Vec<_>>()
        }).await.ok()?;
        for (sha1, filename, sha512, size) in hashed {
            records.insert(sha1, ContentRecord {
                filename,
                source: RecordedSource::Local,
                version_id: None,
                sha512,
                size,
                reason: None,
                loader,
                minecraft_version: minecraft_version.to_string(),
                installed_at_unix_ms: now_unix_ms(),
            });
        }

        // The source could've been found out after the file was recorded
        for summary in &content {
            if let Some(record) = records.get_mut(&hex::encode(summary.content_summary.hash))
                && record.source == RecordedSource::Local
            {
                let source = self.mod_metadata_manager.read_content_sources().get(&summary.content_summary.hash);
                record.source = RecordedSource::from(&source);
            }
        }

        self.look_up_unknown_versions(&mut records).await;

        let saved = records.clone();
        tokio::task::spawn_blocking(move || {
            let mut file = load(&root);
            if file.get().files != saved {
                file.modify(|file| file.files = saved);
            }
        }).await.ok()?;

        Some(content.into_iter().filter_map(|summary| {
            let record = records.get(&hex::encode(summary.content_summary.hash))?.clone();
            Some((summary, record))
        }).collect())
    }

    async fn look_up_unknown_versions(&self, records: &mut BTreeMap<String, ContentRecord>) {
        let hashes: FxHashSet<Arc<str>> = records.iter()
            .filter(|(_, record)| match record.source {
                RecordedSource::Local => true,
                RecordedSource::Modrinth { .. } => record.version_id.is_none(),
                RecordedSource::Curseforge { .. } => false,
            })
            .map(|(sha1, _)| Arc::from(sha1.as_str()))
            .collect();
        if hashes.is_empty() {
            return;
        }

        let mut hashes: Vec<_> = hashes.into_iter().collect();
        hashes.sort();
        let request = ModrinthVersionsFromHashesRequest {
            hashes: hashes.into(),
            algorithm: "sha1".into(),
        };
        let versions = match self.meta.fetch(ModrinthVersionsFromHashesMetadataItem(&request)).await {
            Ok(versions) => versions,
            Err(err) => {
                // They stay local, and are looked up again next time
                log::warn!("Unable to look up content on Modrinth: {err}");
                return;
            },
        };

        for (sha1, version) in versions.0.iter() {
            if let Some(version) = version && let Some(record) = records.get_mut(&**sha1) {
                if let RecordedSource::Modrinth { project_id } = &record.source && *project_id != version.project_id {
                    continue;
                }
                record.source = RecordedSource::Modrinth { project_id: version.project_id.clone() };
                record.version_id = Some(version.id.clone());

                let mut hash = [0; 20];
                if hex::decode_to_slice(&**sha1, &mut hash).is_ok() {
                    self.mod_metadata_manager.set_content_source(hash, ContentSource::ModrinthProject {
                        project_id: version.project_id.clone(),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(reason: ContentInstallReason, version: &str) -> ContentRecord {
        ContentRecord {
            filename: format!("mod-{version}.jar"),
            source: RecordedSource::Modrinth { project_id: "P7dR8mSH".into() },
            version_id: Some(version.into()),
            sha512: "00".into(),
            size: 5,
            reason: Some(reason),
            loader: Loader::Fabric,
            minecraft_version: "1.21.1".into(),
            installed_at_unix_ms: 1,
        }
    }

    #[test]
    fn finds_version_ids_in_urls() {
        let id = |url| version_id_from_url(url).map(|id| id.to_string());
        assert_eq!(id("https://cdn.modrinth.com/data/P7dR8mSH/versions/abcd1234/fabric-api.jar").as_deref(), Some("abcd1234"));
        assert_eq!(id("https://edge.forgecdn.net/files/4567/23/mod.jar").as_deref(), Some("4567023"));
        assert_eq!(id("https://mediafilez.forgecdn.net/files/4567/123/mod.jar").as_deref(), Some("4567123"));
        assert_eq!(id("https://cdn.modrinth.com/data/P7dR8mSH/icon.png"), None);
        assert_eq!(id("https://example.com/files/4567/123/mod.jar"), None);
        assert_eq!(id("https://edge.forgecdn.net/files/4294967/999999999/mod.jar"), None);
    }

    #[test]
    fn updates_keep_the_reason_of_the_replaced_file() {
        let mut records = ContentRecords::default();
        records.installed(&[1; 20], None, record(ContentInstallReason::Dependency, "a"));
        records.installed(&[2; 20], Some("mod-a.jar.disabled"), record(ContentInstallReason::Update, "b"));

        assert_eq!(records.files.len(), 1);
        let new = &records.files[&hex::encode([2; 20])];
        assert_eq!(new.reason, Some(ContentInstallReason::Dependency));
        assert_eq!(new.version_id.as_deref(), Some("b"));
    }

    #[test]
    fn installing_a_dependency_yourself_makes_it_explicit() {
        let mut records = ContentRecords::default();
        records.installed(&[1; 20], None, record(ContentInstallReason::Dependency, "a"));
        records.installed(&[1; 20], None, record(ContentInstallReason::Standalone, "a"));
        assert_eq!(records.files[&hex::encode([1; 20])].reason, Some(ContentInstallReason::Standalone));

        records.installed(&[1; 20], None, record(ContentInstallReason::Dependency, "a"));
        assert_eq!(records.files[&hex::encode([1; 20])].reason, Some(ContentInstallReason::Standalone));
    }

    #[test]
    fn survives_being_saved() {
        let mut records = ContentRecords::default();
        records.installed(&[1; 20], None, record(ContentInstallReason::Modpack, "a"));
        let mut local = record(ContentInstallReason::Standalone, "b");
        local.source = RecordedSource::Local;
        local.version_id = None;
        records.installed(&[2; 20], None, local);

        let json = serde_json::to_string(&records).unwrap();
        let loaded: ContentRecords = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.files, records.files);
    }
}
