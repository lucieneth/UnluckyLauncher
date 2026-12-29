//! Copies an instance to another version of Minecraft or another mod loader.
//!
//! The original is only read. If anything goes wrong, the unfinished copy is removed.

use std::{collections::BTreeSet, io::{Error, ErrorKind}, path::Path, sync::Arc};

use bridge::{
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{ContentFolder, InstanceContentSummary, InstanceID, InstancePath},
    message::SyncFailure,
    modal_action::{ModalAction, ProgressTrackerFinishType},
    port::{PortFile, PortPlan, PortRequest, PortStatus},
};
use schema::{
    content::{ContentInstallReason, ContentSource},
    curseforge::{CURSEFORGE_RELATION_TYPE_REQUIRED_DEPENDENCY, CurseforgeFile, CurseforgeGetModFilesRequest},
    instance::{InstanceConfiguration, UpdateChannel},
    loader::Loader,
    modrinth::{ModrinthLoader, ModrinthProjectVersion, ModrinthProjectVersionsRequest, ModrinthVersionStatus},
    unlucky_client::UnluckyMod,
};
use strum::IntoEnumIterator;
use tokio::sync::Semaphore;
use ustr::Ustr;

use crate::{
    BackendState,
    content_record::{ContentRecord, RecordedSource},
    fs::FolderChanges,
    instance::Instance,
    metadata::{items::{CurseforgeGetModFilesMetadataItem, ModrinthProjectVersionsMetadataItem, UnluckyModReleasesMetadataItem}, manager::MetaLoadError},
};

#[derive(Debug, Clone, Copy)]
struct Target {
    minecraft_version: Ustr,
    loader: Loader,
    channel: UpdateChannel,
}

impl BackendState {
    pub(crate) async fn plan_instance_port(
        self: &Arc<Self>,
        id: InstanceID,
        minecraft_version: Ustr,
        loader: Loader,
        modal_action: &ModalAction,
    ) -> Result<PortPlan, SyncFailure> {
        let (root, dot_minecraft, channel) = self.instance_to_port(id)?;

        let content = self.reconcile_content_record(id).await
            .ok_or_else(|| SyncFailure::Other("The instance's files couldn't be read".into()))?;

        let (shared_folders, shares_worlds) = tokio::task::spawn_blocking(move || {
            let shared_folders: Vec<_> = ContentFolder::iter()
                .filter(|folder| !is_inside(&dot_minecraft.join(folder.folder_name()), &root))
                .collect();
            (shared_folders, !is_inside(&dot_minecraft.join("saves"), &root))
        }).await.map_err(|error| SyncFailure::Other(error.to_string().into()))?;

        let content: Vec<_> = content.into_iter()
            .filter(|(summary, _)| !shared_folders.contains(&summary.content_folder))
            .collect();

        let tracker = modal_action.push_tracker("Looking for matching versions...".into());
        tracker.set_total(content.len());

        let target = Target { minecraft_version, loader, channel };
        let semaphore = Semaphore::new(8);
        let mut files = futures::future::join_all(content.iter().map(|(summary, record)| {
            let (semaphore, tracker) = (&semaphore, &tracker);
            async move {
                let _permit = semaphore.acquire().await;
                let status = if modal_action.has_requested_cancel() {
                    PortStatus::Failed
                } else {
                    self.port_status(summary, record, target).await
                };
                tracker.add_count(1);

                PortFile {
                    folder: summary.content_folder,
                    path: summary.relative_path.clone(),
                    name: summary.content_summary.name.clone().unwrap_or_else(|| summary.filename.clone()),
                    version: summary.content_summary.version_str.clone(),
                    enabled: summary.enabled,
                    is_dependency: record.reason == Some(ContentInstallReason::Dependency),
                    status,
                }
            }
        })).await;
        tracker.set_finished(ProgressTrackerFinishType::Fast);

        files.sort_by_cached_key(|file| (file.folder, file.name.to_lowercase()));
        Ok(PortPlan { files, shared_folders, shares_worlds })
    }

    /// The root folder, the .minecraft folder and the update channel of an instance, unless it can't be copied right now
    fn instance_to_port(&self, id: InstanceID) -> Result<(Arc<Path>, Arc<Path>, UpdateChannel), SyncFailure> {
        let mut state = self.instance_state.write();
        let instance = state.instances.get_mut(id)
            .ok_or_else(|| SyncFailure::Other("The instance doesn't exist anymore".into()))?;
        if !instance.processes.is_empty() || !instance.closing_processes.is_empty() || instance.frozen_mods_folder {
            return Err(SyncFailure::Running(instance.name.as_str().into()));
        }
        let channel = instance.configuration.get().update_channel;
        Ok((instance.root_path.clone(), instance.dot_minecraft_path.clone(), channel))
    }

    async fn port_status(&self, summary: &InstanceContentSummary, record: &ContentRecord, target: Target) -> PortStatus {
        let is_mod = summary.content_folder == ContentFolder::Mods;
        if is_mod && target.loader == Loader::Vanilla {
            return PortStatus::OnlyOtherLoader;
        }

        let result = match &record.source {
            RecordedSource::Local => {
                let Some(unlucky_mod) = summary.content_summary.id.as_deref().and_then(UnluckyMod::from_mod_id) else {
                    return PortStatus::UnknownSource;
                };
                self.unlucky_mod_status(summary, unlucky_mod, target).await
            },
            RecordedSource::Modrinth { project_id } => {
                self.meta.fetch(ModrinthProjectVersionsMetadataItem(ModrinthProjectVersionsRequest {
                    project_id: project_id.clone(),
                    game_versions: Some(Arc::new([target.minecraft_version.into()])),
                    loaders: None,
                })).await.map(|versions| modrinth_status(summary, project_id, &versions.0, target))
            },
            RecordedSource::Curseforge { project_id } => self.curseforge_status(summary, *project_id, target).await,
        };

        match result {
            Ok(status) => status,
            Err(MetaLoadError::NonOK(404)) => PortStatus::NoVersion,
            Err(error) => {
                log::warn!("Unable to find a version of {} for {}: {error:?}", summary.filename, target.minecraft_version);
                PortStatus::Failed
            },
        }
    }

    async fn unlucky_mod_status(&self, summary: &InstanceContentSummary, unlucky_mod: UnluckyMod, target: Target) -> Result<PortStatus, MetaLoadError> {
        if target.loader != Loader::Fabric {
            return Ok(PortStatus::OnlyOtherLoader);
        }
        let releases = self.meta.fetch(UnluckyModReleasesMetadataItem(unlucky_mod)).await?;
        let Some(asset) = releases.jar_for(&target.minecraft_version) else {
            return Ok(PortStatus::NoVersion);
        };
        if crate::content_record::enabled_filename(&summary.filename) == &*asset.name {
            return Ok(PortStatus::Fits);
        }
        Ok(found(summary, &asset.name, &asset.name, ContentDownload::UnluckyMod(unlucky_mod), ContentSource::Manual, [].into()))
    }

    async fn curseforge_status(&self, summary: &InstanceContentSummary, project_id: u32, target: Target) -> Result<PortStatus, MetaLoadError> {
        let is_mod = summary.content_folder == ContentFolder::Mods;
        let request = CurseforgeGetModFilesRequest {
            mod_id: project_id,
            game_version: Some(target.minecraft_version),
            mod_loader_type: None,
            release_types: None,
            page_size: Some(50),
        };
        let loaders: Vec<Option<u32>> = if is_mod {
            target.loader.curseforge_loaders().iter().map(|loader| Some(*loader as u32)).collect()
        } else {
            vec![None]
        };
        for mod_loader_type in loaders {
            let request = CurseforgeGetModFilesRequest { mod_loader_type, ..request.clone() };
            let files = self.meta.fetch(CurseforgeGetModFilesMetadataItem(&request)).await?;
            if let Some(status) = curseforge_status(summary, project_id, &files.data, target.channel) {
                return Ok(status);
            }
        }
        if is_mod {
            let any_loader = CurseforgeGetModFilesRequest { mod_loader_type: None, page_size: Some(1), ..request };
            if !self.meta.fetch(CurseforgeGetModFilesMetadataItem(&any_loader)).await?.data.is_empty() {
                return Ok(PortStatus::OnlyOtherLoader);
            }
        }
        Ok(PortStatus::NoVersion)
    }

    pub(crate) async fn port_instance(self: &Arc<Self>, id: InstanceID, request: PortRequest, modal_action: ModalAction) {
        if let Err(error) = self.port_instance_inner(id, request, &modal_action).await
            && !modal_action.has_requested_cancel()
        {
            modal_action.set_finished_with_error(error);
        }
        modal_action.set_finished();
    }

    async fn port_instance_inner(self: &Arc<Self>, id: InstanceID, request: PortRequest, modal_action: &ModalAction) -> Result<(), Arc<str>> {
        let name = &*request.name;
        if !crate::fs::is_single_component_path_str(name)
            || !sanitize_filename::is_sanitized_with_options(name, sanitize_filename::OptionsForCheck { windows: true, ..Default::default() })
        {
            return Err(format!("The name can't be used for a folder: {name}").into());
        }
        if self.instance_state.read().instances.iter().any(|instance| instance.name == name) {
            return Err(format!("There already is an instance with the name {name}").into());
        }
        let (source, _, _) = self.instance_to_port(id).map_err(|failure| -> Arc<str> {
            match failure {
                SyncFailure::Running(name) => format!("{name} is running. Close the game first.").into(),
                SyncFailure::Other(error) => error,
            }
        })?;

        let dest = self.directories.instances_dir.join(name);
        std::fs::create_dir(&dest).map_err(|error| format!("Unable to create the instance folder: {error}"))?;

        let result = self.fill_ported_instance(&source, &dest, &request, modal_action).await;
        if result.is_err() {
            self.remove_unfinished_copy(&dest).await;
        }
        result
    }

    async fn fill_ported_instance(
        self: &Arc<Self>,
        source: &Arc<Path>,
        dest: &Path,
        request: &PortRequest,
        modal_action: &ModalAction,
    ) -> Result<(), Arc<str>> {
        {
            let (source, dest, request) = (source.clone(), dest.to_path_buf(), request.clone());
            let (library, modal_action) = (self.directories.content_library_dir.clone(), modal_action.clone());
            tokio::task::spawn_blocking(move || copy_files(&source, &dest, &library, &request, &modal_action)).await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
        }

        let new_id = self.load_instance_from_path(dest, true, false)
            .ok_or("The copy couldn't be loaded")?;
        if let Some(instance) = self.instance_state.write().instances.get_mut(new_id) {
            // The folder could've been noticed before its configuration was changed
            instance.configuration.modify(|configuration| retarget(configuration, request));
            for folder in ContentFolder::iter() {
                instance.mark_content_dirty(self, folder, FolderChanges::all_dirty(), false);
            }
        }

        let install = |files: Vec<ContentInstallFile>| ContentInstall {
            target: InstallTarget::Instance(new_id),
            loader: request.loader,
            minecraft_version: request.minecraft_version,
            files: files.into(),
        };

        let files: Vec<_> = request.files.iter()
            .filter(|(_, keep)| *keep)
            .filter_map(|(file, _)| match &file.status {
                PortStatus::Found { install, .. } => Some((**install).clone()),
                _ => None,
            })
            .collect();
        if !files.is_empty() {
            self.install_content(install(files), modal_action.clone()).await;
            if let Some(error) = modal_action.get_error_message() {
                return Err(error);
            }
        }
        if modal_action.has_requested_cancel() {
            return Err("Cancelled".into());
        }

        // The mods themselves are there now, so a missing library is no reason to throw the copy away
        let dependencies = self.missing_curseforge_dependencies(new_id, request).await;
        for project_id in dependencies {
            let separate = ModalAction::default();
            self.install_content(install(vec![ContentInstallFile {
                replace_old: None,
                path: ContentInstallPath::automatic(),
                download: ContentDownload::Curseforge { project_id, install_dependencies: true },
                content_source: ContentSource::CurseforgeProject { project_id },
                reason: ContentInstallReason::Dependency,
            }]), separate.clone()).await;
            if let Some(error) = separate.get_error_message() {
                self.send.send_error(format!("A mod that others need couldn't be installed in {}: {error}", request.name));
            }
        }
        Ok(())
    }

    async fn missing_curseforge_dependencies(self: &Arc<Self>, id: InstanceID, request: &PortRequest) -> BTreeSet<u32> {
        let mut needed: BTreeSet<u32> = request.files.iter()
            .filter(|(file, keep)| *keep && file.enabled)
            .filter_map(|(file, _)| match &file.status {
                PortStatus::Found { dependencies, .. } => Some(dependencies.iter().copied()),
                _ => None,
            })
            .flatten()
            .collect();
        if needed.is_empty() {
            return needed;
        }
        for content in Instance::load_content(self.clone(), id, ContentFolder::Mods).await.iter().flat_map(|content| content.iter()) {
            if let ContentSource::CurseforgeProject { project_id } = content.content_source {
                needed.remove(&project_id);
            }
        }
        needed
    }

    async fn remove_unfinished_copy(&self, dest: &Path) {
        let id = self.instance_state.read().instances.iter().find(|instance| *instance.root_path == *dest).map(|instance| instance.id);
        if let Some(id) = id {
            self.remove_instance(id);
        }
        // Links to shared folders are removed, but not what is in them
        let dest = dest.to_path_buf();
        let result = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&dest)).await;
        if let Ok(Err(error)) = result {
            self.send.send_error(format!("The unfinished copy couldn't be removed: {error}"));
        }
    }
}

fn retarget(configuration: &mut InstanceConfiguration, request: &PortRequest) {
    configuration.minecraft_version = request.minecraft_version;
    configuration.loader = request.loader;
    configuration.preferred_loader_version = None;
    // An update would undo the change
    configuration.github = None;
}

fn copy_files(source: &Path, dest: &Path, library: &Path, request: &PortRequest, modal_action: &ModalAction) -> std::io::Result<()> {
    let tracker = modal_action.push_tracker("Copying instance files...".into());
    let result = crate::duplicate::duplicate_with_content_library(source, dest, library, &|current, total| {
        tracker.set_count(current as usize);
        tracker.set_total(total as usize);
    }, &|| {
        if modal_action.has_requested_cancel() {
            Err(Error::new(ErrorKind::Interrupted, "Cancelled"))
        } else {
            Ok(())
        }
    });
    tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
    result?;

    let info = dest.join("info_v1.json");
    let mut configuration: InstanceConfiguration = serde_json::from_slice(&std::fs::read(&info)?)?;
    retarget(&mut configuration, request);
    crate::fs::write_safe(&info, &serde_json::to_vec(&configuration)?)?;

    for (file, _) in request.files.iter().filter(|(_, keep)| !keep) {
        remove_from_copy(dest, file)?;
    }
    Ok(())
}

/// Remove a file from the copy. Never touches a folder that is shared with other instances.
fn remove_from_copy(dest: &Path, file: &PortFile) -> std::io::Result<()> {
    let path = file.path.to_path(&dest.join(".minecraft").join(file.folder.folder_name()));
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    // Only the folder is resolved, because removing a link doesn't remove what it points to
    if !parent.exists() {
        return Ok(());
    }
    if !is_inside(parent, dest) {
        return Err(Error::other(format!("{} is shared with other instances", file.folder.folder_name())));
    }
    crate::fs::remove_file_if_exists(&path)
}

/// Whether a path leads to somewhere in the folder once its links are followed. True if it doesn't exist.
fn is_inside(path: &Path, folder: &Path) -> bool {
    // A broken link leads somewhere else, even though its target can't be resolved
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return true;
    };
    match (path.canonicalize(), folder.canonicalize()) {
        (Ok(path), Ok(folder)) => path.starts_with(folder),
        _ => !metadata.is_symlink(),
    }
}

fn found(
    summary: &InstanceContentSummary,
    filename: &str,
    version: &Arc<str>,
    download: ContentDownload,
    content_source: ContentSource,
    dependencies: Arc<[u32]>,
) -> PortStatus {
    let Some(mut path) = summary.relative_path.with_file_name(filename) else {
        return PortStatus::Failed;
    };
    if !summary.enabled {
        path = path.with_added_extension("disabled");
    }
    PortStatus::Found {
        version: version.clone(),
        install: Box::new(ContentInstallFile {
            replace_old: Some(InstancePath::InContentFolder {
                folder: summary.content_folder,
                path: summary.relative_path.clone(),
            }),
            path: ContentInstallPath::InContentFolder { folder: Some(summary.content_folder), path: Some(path) },
            download,
            content_source,
            reason: ContentInstallReason::Update,
        }),
        dependencies,
    }
}

/// The newest version of the best release type. The versions must already be for the right version of Minecraft.
fn best_modrinth_version<'a>(versions: &'a [ModrinthProjectVersion], loaders: Option<&[ModrinthLoader]>, channel: UpdateChannel) -> Option<&'a ModrinthProjectVersion> {
    channel.modrinth_version_types_with_fallback().iter().find_map(|types| {
        versions.iter()
            .filter(|version| !version.files.is_empty())
            .filter(|version| !matches!(version.status, Some(ModrinthVersionStatus::Draft | ModrinthVersionStatus::Scheduled)))
            .filter(|version| version.version_type.is_some_and(|version_type| types.contains(&version_type)))
            .filter(|version| loaders.is_none_or(|loaders| version.loaders.as_ref().is_some_and(|supported| supported.iter().any(|loader| loaders.contains(loader)))))
            // They are ISO 8601, so they sort by time
            .max_by(|a, b| a.date_published.cmp(&b.date_published))
    })
}

fn modrinth_status(summary: &InstanceContentSummary, project_id: &Arc<str>, versions: &[ModrinthProjectVersion], target: Target) -> PortStatus {
    let loaders = (summary.content_folder == ContentFolder::Mods).then(|| target.loader.modrinth_loaders());
    let Some(version) = best_modrinth_version(versions, loaders, target.channel) else {
        return if versions.is_empty() || loaders.is_none() { PortStatus::NoVersion } else { PortStatus::OnlyOtherLoader };
    };
    // The installed file might be one of several in the version
    let installed = hex::encode(summary.content_summary.hash);
    if version.files.iter().any(|file| file.hashes.sha1.eq_ignore_ascii_case(&installed)) {
        return PortStatus::Fits;
    }
    let Some(file) = version.files.iter().find(|file| file.primary).or(version.files.first()) else {
        return PortStatus::NoVersion;
    };
    let version_name = version.version_number.as_ref().or(version.name.as_ref()).unwrap_or(&file.filename);
    found(summary, &file.filename, version_name, ContentDownload::Modrinth {
        project_id: project_id.clone(),
        version_id: Some(version.id.clone()),
        install_dependencies: summary.enabled,
    }, ContentSource::ModrinthProject { project_id: project_id.clone() }, [].into())
}

/// None if there is no file. The files must already be for the right version of Minecraft and mod loader.
fn curseforge_status(summary: &InstanceContentSummary, project_id: u32, files: &[CurseforgeFile], channel: UpdateChannel) -> Option<PortStatus> {
    let file = channel.curseforge_release_types_with_fallback().iter().find_map(|types| {
        files.iter()
            .filter(|file| types.iter().any(|release_type| *release_type as u32 == file.release_type))
            .max_by_key(|file| file.id)
    })?;

    let mut sha1 = [0; 20];
    let has_sha1 = file.hashes.iter()
        .find(|hash| hash.algo == 1)
        .is_some_and(|hash| hex::decode_to_slice(&*hash.value, &mut sha1).is_ok());
    if has_sha1 && sha1 == summary.content_summary.hash {
        return Some(PortStatus::Fits);
    }
    let Some(url) = file.download_url.clone() else {
        return Some(PortStatus::Blocked);
    };
    if !has_sha1 {
        return Some(PortStatus::Failed);
    }
    let dependencies = file.dependencies.iter()
        .filter(|dependency| dependency.relation_type == CURSEFORGE_RELATION_TYPE_REQUIRED_DEPENDENCY)
        .map(|dependency| dependency.mod_id)
        .collect();
    Some(found(summary, &file.file_name, &file.file_name, ContentDownload::Url { url, sha1, size: file.file_length as usize },
        ContentSource::CurseforgeProject { project_id }, dependencies))
}

#[cfg(test)]
mod tests {
    use bridge::safe_path::SafePath;

    use super::*;

    fn version(id: &str, kind: &str, loader: &str, date: &str) -> ModrinthProjectVersion {
        serde_json::from_value(serde_json::json!({
            "id": id, "project_id": "project", "version_type": kind, "loaders": [loader], "date_published": date, "status": "listed",
            "files": [{
                "hashes": { "sha1": "00", "sha512": "00" }, "url": "https://example.com/a.jar", "filename": "a.jar", "primary": true, "size": 1,
            }],
        })).unwrap()
    }

    fn pick(versions: &[ModrinthProjectVersion], loader: Option<Loader>, channel: UpdateChannel) -> Option<&str> {
        best_modrinth_version(versions, loader.map(Loader::modrinth_loaders), channel).map(|version| &*version.id)
    }

    #[test]
    fn prefers_newest_release_over_newer_beta() {
        let versions = [
            version("beta", "beta", "fabric", "2026-03-01T00:00:00Z"),
            version("old", "release", "fabric", "2026-01-01T00:00:00Z"),
            version("new", "release", "fabric", "2026-02-01T00:00:00Z"),
        ];
        assert_eq!(pick(&versions, Some(Loader::Fabric), UpdateChannel::Release), Some("new"));
        assert_eq!(pick(&versions, Some(Loader::Fabric), UpdateChannel::Beta), Some("beta"));
        assert_eq!(pick(&versions[..1], Some(Loader::Fabric), UpdateChannel::Release), Some("beta"));
    }

    #[test]
    fn ignores_other_loaders_only_for_mods() {
        let versions = [version("forge", "release", "forge", "2026-01-01T00:00:00Z")];
        assert_eq!(pick(&versions, Some(Loader::Fabric), UpdateChannel::Alpha), None);
        assert_eq!(pick(&versions, None, UpdateChannel::Alpha), Some("forge"));
    }

    #[test]
    fn quilt_takes_fabric_versions() {
        let versions = [version("fabric", "release", "fabric", "2026-01-01T00:00:00Z"), version("forge", "release", "forge", "2026-02-01T00:00:00Z")];
        assert_eq!(pick(&versions, Some(Loader::Quilt), UpdateChannel::Release), Some("fabric"));
        let versions = [version("quilt", "release", "quilt", "2026-01-01T00:00:00Z")];
        assert_eq!(pick(&versions, Some(Loader::Fabric), UpdateChannel::Release), None);
    }

    fn left_out(path: &str) -> PortFile {
        PortFile {
            folder: ContentFolder::Mods,
            path: SafePath::new(path).unwrap(),
            name: "a".into(),
            version: "1".into(),
            enabled: true,
            is_dependency: false,
            status: PortStatus::NoVersion,
        }
    }

    #[test]
    fn removes_files_only_from_the_copy() {
        let dir = crate::fs::test_dir();
        let mods = dir.join("copy/.minecraft/mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("a.jar"), "a").unwrap();
        std::fs::write(mods.join("b.jar"), "b").unwrap();

        remove_from_copy(&dir.join("copy"), &left_out("a.jar")).unwrap();
        remove_from_copy(&dir.join("copy"), &left_out("missing.jar")).unwrap();
        assert!(!mods.join("a.jar").exists());
        assert!(mods.join("b.jar").exists());
    }

    #[cfg(windows)]
    #[test]
    fn keeps_files_in_shared_folders() {
        let dir = crate::fs::test_dir();
        let shared = dir.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("a.jar"), "a").unwrap();
        std::fs::create_dir_all(dir.join("copy/.minecraft")).unwrap();
        junction::create(&shared, dir.join("copy/.minecraft/mods")).unwrap();

        assert!(remove_from_copy(&dir.join("copy"), &left_out("a.jar")).is_err());
        assert!(shared.join("a.jar").exists());
    }
}
