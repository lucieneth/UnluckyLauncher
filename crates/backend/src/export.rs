use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    instance::InstanceID,
    message::{ExportFormat, ExportModrinthOptions, ExportOptions},
    modal_action::{ModalAction, ProgressTracker, ProgressTrackerFinishType}, safe_path::SafePath,
};
use once_cell::sync::Lazy;
use rustc_hash::FxHashSet;
use schema::{
    backend_config::SyncTargets,
    curseforge::{CurseforgeFingerprintRequest, CurseforgeFingerprintResponse},
    instance::InstanceConfiguration,
    loader::Loader,
    modification::{ModrinthEnv, ModrinthModpackFileDownload},
    modrinth::{
        ModrinthProjectsRequest, ModrinthSideRequirement, ModrinthVersionsFromHashesRequest,
        ModrinthVersionsFromHashesResponse,
    },
    mrpack::ModrinthIndexJson,
};
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::Sha512;
use ustr::Ustr;
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

use crate::{
    BackendState, metadata::{
        items::{CurseforgeFingerprintMetadataItem, FabricLoaderManifestMetadataItem, QuiltLoaderManifestMetadataItem, ForgeInstallerMavenMetadataItem, ModrinthProjectsMetadataItem, ModrinthVersionsFromHashesMetadataItem, NeoforgeInstallerMavenMetadataItem}, manager::MetaLoadError,
    },
};

#[derive(thiserror::Error, Debug)]
pub(crate) enum ExportError {
    #[error("Cancelled")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

impl From<String> for ExportError {
    fn from(value: String) -> Self {
        Self::Other(value)
    }
}

impl From<&str> for ExportError {
    fn from(value: &str) -> Self {
        Self::Other(value.to_string())
    }
}

pub(crate) fn check_cancel(modal_action: &ModalAction) -> Result<(), ExportError> {
    if modal_action.has_requested_cancel() {
        Err(ExportError::Cancelled)
    } else {
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct ExportFile {
    pub abs: PathBuf,
    pub rel: SafePath,
    pub enabled: bool,
}

struct CollectedFiles {
    files: Vec<ExportFile>,
    /// Files with accounts or tokens, which never leave this computer
    secret: Vec<SafePath>,
}

pub(crate) struct ExportInstanceData {
    pub root_path: Arc<Path>,
    dot_minecraft_path: Arc<Path>,
    pub configuration: InstanceConfiguration,
    sync_targets: SyncTargets,
}

impl ExportInstanceData {
    pub fn load(backend: &BackendState, id: InstanceID) -> Option<Self> {
        let sync_targets = backend.config.lock().get().sync_targets.clone();
        let mut instance_state = backend.instance_state.write();
        let instance = instance_state.instances.get_mut(id)?;
        Some(Self {
            root_path: Arc::clone(&instance.root_path),
            dot_minecraft_path: Arc::clone(&instance.dot_minecraft_path),
            configuration: instance.configuration.get().clone(),
            sync_targets,
        })
    }

    /// The version without the Minecraft version, the way modpacks refer to it
    pub async fn determine_loader_version(&self, backend: &BackendState) -> Result<Option<Ustr>, String> {
        let loader = self.configuration.loader;
        let version = match loader {
            Loader::Fabric => backend.meta.fetch(FabricLoaderManifestMetadataItem).await.ok()
                .and_then(|manifest| self.configuration.determine_fabric_loader_version(&manifest)),
            Loader::Quilt => backend.meta.fetch(QuiltLoaderManifestMetadataItem).await.ok()
                .and_then(|manifest| self.configuration.determine_quilt_loader_version(&manifest)),
            Loader::Forge => backend.meta.fetch(ForgeInstallerMavenMetadataItem).await.ok()
                .and_then(|manifest| self.configuration.determine_forge_loader_version(&manifest)),
            Loader::NeoForge => backend.meta.fetch(NeoforgeInstallerMavenMetadataItem).await.ok()
                .and_then(|manifest| self.configuration.determine_neoforge_loader_version(&manifest)),
            Loader::Vanilla => return Ok(None),
        };
        // Without it, the pack would be installed as an unmodded instance
        let version = version.ok_or_else(|| format!("Unable to find out which version of {} the instance uses", loader.pretty_name()))?;
        Ok(Some(if loader == Loader::Forge {
            strip_minecraft_version(&version, &self.configuration.minecraft_version).into()
        } else {
            version
        }))
    }
}

/// Turns 1.20.1-47.2.0 and 1.7.10-10.13.4.1614-1.7.10 into 47.2.0 and 10.13.4.1614
fn strip_minecraft_version<'a>(forge_version: &'a str, minecraft_version: &str) -> &'a str {
    let Some(version) = forge_version.strip_prefix(minecraft_version).and_then(|rest| rest.strip_prefix('-')) else {
        return forge_version;
    };
    version.split_once('-').map_or(version, |(version, _)| version)
}

pub(crate) struct ModrinthResolvedFile {
    pub source: SafePath,
    pub sha1: String,
    pub sha512: String,
    pub url: String,
    pub size: u64,
    pub env: Option<ModrinthEnv>,
}

pub(crate) struct CurseforgeResolvedFile {
    pub rel_path: SafePath,
    pub project_id: u32,
    pub file_id: u32,
    pub sha1: String,
    pub size: u64,
    pub enabled: bool,
    pub is_mod: bool,
}

pub async fn export_instance(
    backend: Arc<BackendState>,
    id: InstanceID,
    format: ExportFormat,
    options: ExportOptions,
    output: PathBuf,
    modal_action: ModalAction,
) {
    let Some(instance) = ExportInstanceData::load(&backend, id) else {
        modal_action.set_finished_with_error("Unable to export instance, unknown id".into());
        return;
    };

    let result: Result<(), ExportError> = match format {
        ExportFormat::Zip => export_instance_zip(&backend, &instance, &options, &output, &modal_action).await,
        ExportFormat::Modrinth => export_modrinth_pack(&backend, &instance, &options, &output, &modal_action).await,
        ExportFormat::Curseforge => export_curseforge_pack(&backend, &instance, &options, &output, &modal_action).await,
    };

    if let Err(error) = result {
        match error {
            ExportError::Cancelled => modal_action.clear_trackers(),
            ExportError::Other(error) => modal_action.set_finished_with_error(error.into()),
        }
    }
    modal_action.set_finished();
}

async fn export_instance_zip(
    backend: &BackendState,
    instance: &ExportInstanceData,
    options: &ExportOptions,
    output: &Path,
    modal_action: &ModalAction,
) -> Result<(), ExportError> {
    check_cancel(modal_action)?;
    let collect_tracker = modal_action.push_tracker("Collecting files...".into());

    let CollectedFiles { files, secret } = collect_files(
        &instance.root_path,
        &instance.dot_minecraft_path,
        options,
        &instance.sync_targets,
        &backend.directories.synced_dir,
        modal_action,
    )?;
    collect_tracker.set_finished(ProgressTrackerFinishType::Normal);

    let write_tracker = modal_action.push_tracker("Writing zip".into());
    write_tracker.set_total(files.len());

    write_zip(output, &files, &[], &HashSet::new(), None, modal_action, &write_tracker)?;
    write_tracker.set_finished(ProgressTrackerFinishType::Normal);
    report_left_out(backend, &secret);
    Ok(())
}

async fn export_modrinth_pack(
    backend: &BackendState,
    instance: &ExportInstanceData,
    options: &ExportOptions,
    output: &Path,
    modal_action: &ModalAction,
) -> Result<(), ExportError> {
    check_cancel(modal_action)?;
    let collect_tracker = modal_action.push_tracker("Collecting files...".into());

    let CollectedFiles { files, secret } = collect_files(
        &instance.dot_minecraft_path,
        &instance.dot_minecraft_path,
        options,
        &instance.sync_targets,
        &backend.directories.synced_dir,
        modal_action,
    )?;
    collect_tracker.set_finished(ProgressTrackerFinishType::Normal);

    let hash_tracker = modal_action.push_tracker("Hashing mods".into());
    // Folders that shouldn't be included aren't collected in the first place
    let content = files.iter().filter(|file| is_content_file(&file.rel)).cloned().collect::<Vec<_>>();

    let resolved = resolve_modrinth_files(backend, &content, modal_action, &hash_tracker).await?;
    hash_tracker.set_finished(ProgressTrackerFinishType::Normal);

    let mut exclude = HashSet::new();
    for resolved_file in &resolved {
        exclude.insert(resolved_file.source.clone());
    }

    let loader_version = instance.determine_loader_version(backend).await?;
    let index_json = build_modrinth_index(&instance.configuration, loader_version, &options.modrinth, &resolved)?;
    let extra_files = vec![("modrinth.index.json".to_string(), index_json)];

    let write_tracker = modal_action.push_tracker("Writing zip".into());
    write_tracker.set_total(files.len());

    write_zip(output, &files, &extra_files, &exclude, Some(SafePath::new("overrides").unwrap()), modal_action, &write_tracker)?;
    write_tracker.set_finished(ProgressTrackerFinishType::Normal);
    report_left_out(backend, &secret);
    report_bundled(backend, &files, &exclude, "Modrinth");
    Ok(())
}

async fn export_curseforge_pack(
    backend: &BackendState,
    instance: &ExportInstanceData,
    options: &ExportOptions,
    output: &Path,
    modal_action: &ModalAction,
) -> Result<(), ExportError> {
    check_cancel(modal_action)?;
    let collect_tracker = modal_action.push_tracker("Collecting files...".into());

    let CollectedFiles { files, secret } = collect_files(
        &instance.dot_minecraft_path,
        &instance.dot_minecraft_path,
        options,
        &instance.sync_targets,
        &backend.directories.synced_dir,
        modal_action,
    )?;
    collect_tracker.set_finished(ProgressTrackerFinishType::Normal);

    let hash_tracker = modal_action.push_tracker("Hashing mods".into());
    // Folders that shouldn't be included aren't collected in the first place
    let content = files.iter().filter(|file| is_content_file(&file.rel)).cloned().collect::<Vec<_>>();

    let resolved = resolve_curseforge_files(backend, &content, modal_action, &hash_tracker).await?;
    hash_tracker.set_finished(ProgressTrackerFinishType::Normal);

    let mut exclude = HashSet::new();
    for resolved_file in &resolved {
        exclude.insert(resolved_file.rel_path.clone());
    }

    let loader_version = instance.determine_loader_version(backend).await?;
    let manifest_json = build_curseforge_manifest(instance, loader_version, options, &resolved)?;
    let modlist_html = build_curseforge_modlist(&resolved);
    let extra_files = vec![
        ("manifest.json".to_string(), manifest_json),
        // This is a legacy/optional artifact included by some exporters (e.g. PrismLauncher).
        ("modlist.html".to_string(), modlist_html),
    ];

    let write_tracker = modal_action.push_tracker("Writing zip".into());
    write_tracker.set_total(files.len());

    write_zip(output, &files, &extra_files, &exclude, Some(SafePath::new("overrides").unwrap()), modal_action, &write_tracker)?;
    write_tracker.set_finished(ProgressTrackerFinishType::Normal);
    report_left_out(backend, &secret);
    report_bundled(backend, &files, &exclude, "CurseForge");
    Ok(())
}

fn list_files<'a>(files: impl ExactSizeIterator<Item = &'a SafePath>) -> String {
    const SHOWN: usize = 5;
    let more = files.len().saturating_sub(SHOWN);
    let mut list = files.take(SHOWN).map(SafePath::as_str).collect::<Vec<_>>().join(", ");
    if more > 0 {
        list.push_str(&format!(" and {more} more"));
    }
    list
}

fn report_left_out(backend: &BackendState, secret: &[SafePath]) {
    if !secret.is_empty() {
        backend.send.send_warning(format!("Left out of the export, because they may contain accounts or passwords: {}", list_files(secret.iter())));
    }
}

/// Copies of mods may only be passed on if their authors allow it
fn report_bundled(backend: &BackendState, files: &[ExportFile], linked: &HashSet<SafePath>, platform: &str) {
    let bundled = files.iter()
        .filter(|file| is_content_file(&file.rel) && !linked.contains(&file.rel))
        .map(|file| &file.rel)
        .collect::<Vec<_>>();
    if !bundled.is_empty() {
        backend.send.send_warning(format!(
            "Not found on {platform}, so the pack contains copies of them. Check that you may share them: {}",
            list_files(bundled.into_iter()),
        ));
    }
}

fn collect_files(
    root: &Path,
    dot_minecraft_path: &Path,
    options: &ExportOptions,
    sync_targets: &SyncTargets,
    synced_dir: &Path,
    modal_action: &ModalAction,
) -> Result<CollectedFiles, ExportError> {
    let mut files = Vec::new();
    let mut secret = Vec::new();
    let sync_target_paths = SyncTargetPaths::new(sync_targets);
    let walker = WalkDir::new(root).follow_links(true);

    for entry in walker.into_iter() {
        check_cancel(modal_action)?;
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_type().is_dir() {
            continue;
        }

        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let Some(rel) = SafePath::from_std_path(rel) else {
            continue;
        };
        if rel.as_ref().components().next().is_none() {
            continue;
        }

        let rel_to_dot_minecraft = entry
            .path()
            .strip_prefix(dot_minecraft_path)
            .ok()
            .and_then(SafePath::from_std_path);

        // The settings of the mods are part of the instance, no matter where they are stored
        let is_mod_config = rel_to_dot_minecraft.as_ref().is_some_and(|rel| schema::instance::is_mod_config(rel.as_str()));

        if !options.include_synced && !is_mod_config {
            if let Ok(real_path) = entry.path().canonicalize() {
                if real_path.starts_with(synced_dir) {
                    continue;
                }
            }
            if let Some(rel_to_dot_minecraft) = rel_to_dot_minecraft.as_ref() {
                if matches_sync_target(rel_to_dot_minecraft, &sync_target_paths) {
                    continue;
                }
            }
        }

        if is_export_junk(&rel) {
            continue;
        }

        if should_skip(&rel, rel_to_dot_minecraft.as_ref(), options) {
            continue;
        }

        if rel_to_dot_minecraft.as_ref().is_some_and(crate::pack_filter::is_secret_file) {
            secret.push(rel);
            continue;
        }

        let enabled = if let Some(filename) = rel.file_name() {
            !filename.ends_with(".disabled")
        } else {
            true
        };
        files.push(ExportFile {
            abs: entry.path().to_path_buf(),
            rel,
            enabled,
        });
    }

    Ok(CollectedFiles { files, secret })
}

struct SyncTargetPaths {
    files: Vec<SafePath>,
    folders: Vec<SafePath>,
}

impl SyncTargetPaths {
    fn new(sync_targets: &SyncTargets) -> Self {
        let mut files = Vec::new();
        let mut folders = Vec::new();

        for target in sync_targets.files.iter() {
            if let Some(path) = SafePath::new(target) {
                files.push(path);
            }
        }
        for target in sync_targets.folders.iter() {
            if let Some(path) = SafePath::new(target) {
                folders.push(path);
            }
        }

        Self { files, folders }
    }
}

fn matches_sync_target(rel_to_dot_minecraft: &SafePath, sync_targets: &SyncTargetPaths) -> bool {
    for folder in &sync_targets.folders {
        if rel_to_dot_minecraft == folder || rel_to_dot_minecraft.starts_with(folder) {
            return true;
        }
    }
    for file in &sync_targets.files {
        if rel_to_dot_minecraft == file {
            return true;
        }
    }
    false
}

static KNOWN_CACHE_FILES: Lazy<FxHashSet<&'static str>> = Lazy::new(|| {
    let mut set = FxHashSet::default();
    set.insert("usercache.json");
    set.insert("usernamecache.json");
    set.insert("realms_persistence.json");
    set
});

static IGNORED_FILES: Lazy<FxHashSet<&'static str>> = Lazy::new(|| {
    let mut set = FxHashSet::default();
    set.insert("config/sodium-fingerprint.json");
    set.insert("config/flashback/.flashback.json.backup");
    set.insert("config/axiom/.axiom.json.backup");
    set.insert("config/axiom/.license");
    set.insert("servers.dat_old");
    set
});

fn should_skip(rel: &SafePath, rel_to_dot_minecraft: Option<&SafePath>, options: &ExportOptions) -> bool {
    // Exclude log artifacts regardless of where they are in the instance.
    if !options.include_logs {
        if let Some(file_name) = rel.file_name() {
            if ends_with_ignore_ascii_case(file_name, ".log") || ends_with_ignore_ascii_case(file_name, ".log.gz") {
                return true;
            }
        }
    }

    if rel.starts_with(".fabric")
        || rel.starts_with(crate::mods_session::KEPT_NAME)
        || rel.starts_with("mods/.connector")
        || rel.starts_with("config/axiom/history")
        || IGNORED_FILES.contains(rel.as_str())
    {
        return true;
    }

    if !options.include_cache && KNOWN_CACHE_FILES.contains(rel.as_str()) {
        return true;
    }

    // The common include/exclude toggles are defined relative to the .minecraft folder.
    let rel = rel_to_dot_minecraft.unwrap_or(rel);
    let Some(first_component) = rel.as_ref().components().next() else {
        return true;
    };
    let relative_path::Component::Normal(name) = first_component else {
        return true;
    };

    match name {
        "logs" | "crash-reports" => !options.include_logs,
        ".cache" | "downloads" | ".fabric" => !options.include_cache,
        "saves" => !options.include_saves,
        "mods" => !options.include_mods,
        "resourcepacks" => !options.include_resourcepacks,
        "shaderpacks" => !options.include_shaders,
        "config" | "defaultconfigs" => !options.include_configs,
        "screenshots" => !options.include_screenshots,
        "backups" => !options.include_backups,
        _ => false,
    }
}

pub(crate) fn is_export_junk(rel: &SafePath) -> bool {
    let Some(file_name) = rel.file_name() else {
        return false;
    };

    // OS junk
    if file_name == ".DS_Store" || file_name.eq_ignore_ascii_case("thumbs.db") {
        return true;
    }

    // Launcher internal metadata/temp files.
    if file_name.starts_with(".unlucky.") {
        return true;
    }
    if file_name.starts_with(".") && file_name.ends_with(".aux.json") {
        return true;
    }

    false
}

fn ends_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    if haystack.len() < needle.len() {
        return false;
    }
    let start = haystack.len() - needle.len();
    haystack.as_bytes()[start..].eq_ignore_ascii_case(needle.as_bytes())
}

pub(crate) fn is_content_file(path: &SafePath) -> bool {
    is_mod_file(path) || is_resourcepack_file(path) || is_shaderpack_file(path)
}

/// Find the files that can be downloaded from Modrinth
pub(crate) async fn resolve_modrinth_files(
    backend: &BackendState,
    files: &[ExportFile],
    modal_action: &ModalAction,
    tracker: &ProgressTracker,
) -> Result<Vec<ModrinthResolvedFile>, ExportError> {
    if files.is_empty() {
        return Ok(Vec::new());
    }

    tracker.set_total(files.len());

    let mut buf = vec![0_u8; 128 * 1024];

    struct CandidateInfo {
        source: SafePath,
        sha512: Arc<str>,
    }

    let mut candidate_infos: Vec<CandidateInfo> = Vec::with_capacity(files.len());
    let mut hashes: Vec<Arc<str>> = Vec::with_capacity(files.len());
    for file in files {
        check_cancel(modal_action)?;
        tracker.add_count(1);

        let (_sha1_hex, sha512_hex, _size) = compute_hashes(&file.abs, modal_action, &mut buf)?;

        let sha512: Arc<str> = sha512_hex.into();
        hashes.push(Arc::clone(&sha512));

        candidate_infos.push(CandidateInfo {
            source: file.rel.clone(),
            sha512,
        });
    }

    let request = ModrinthVersionsFromHashesRequest {
        hashes: hashes.into(),
        algorithm: "sha512".into(),
    };

    let response: Arc<ModrinthVersionsFromHashesResponse> = backend
        .meta
        .fetch(ModrinthVersionsFromHashesMetadataItem(&request))
        .await
        .map_err(|e| format!("Error resolving Modrinth versions: {}", e))?;

    let mut versions_by_hash: HashMap<&str, &schema::modrinth::ModrinthProjectVersion> = HashMap::new();
    for (hash, version) in response.0.iter() {
        if let Some(version) = version.as_ref() {
            versions_by_hash.insert(hash.as_ref(), version);
        }
    }

    // Collect project ids for env side-support lookup.
    let mut project_ids = HashSet::<Arc<str>>::new();
    for info in &candidate_infos {
        if let Some(version) = versions_by_hash.get(info.sha512.as_ref()) {
            project_ids.insert(Arc::clone(&version.project_id));
        }
    }

    let projects_map: HashMap<Arc<str>, schema::modrinth::ModrinthProjectResult> = if project_ids.is_empty() {
        HashMap::new()
    } else {
        let ids_vec: Vec<Arc<str>> = project_ids.into_iter().collect();
        let req = ModrinthProjectsRequest { ids: ids_vec.into() };
        let projects: Arc<schema::modrinth::ModrinthProjectsResponse> = backend
            .meta
            .fetch(ModrinthProjectsMetadataItem(&req))
            .await
            .map_err(|e| format!("Error resolving Modrinth projects: {}", e))?;

        projects
            .0
            .iter()
            .cloned()
            .map(|p| (Arc::clone(&p.id), p))
            .collect()
    };

    let mut resolved = Vec::new();
    for info in candidate_infos {
        check_cancel(modal_action)?;

        let Some(version) = versions_by_hash.get(info.sha512.as_ref()) else {
            continue;
        };

        // Match the exact file for this sha512.
        let Some(file_entry) = version
            .files
            .iter()
            .find(|f| f.hashes.sha512.as_deref() == Some(info.sha512.as_ref()))
        else {
            continue;
        };

        let mut env: Option<ModrinthEnv> = None;
        if let Some(project) = projects_map.get(version.project_id.as_ref()) {
            let client = project.client_side.unwrap_or(ModrinthSideRequirement::Required);
            let server = project.server_side.unwrap_or(ModrinthSideRequirement::Required);

            env = Some(ModrinthEnv { client, server });
        }

        resolved.push(ModrinthResolvedFile {
            source: info.source,
            sha1: file_entry.hashes.sha1.as_ref().to_string(),
            sha512: info.sha512.as_ref().to_string(),
            url: file_entry.url.as_ref().to_string(),
            size: file_entry.size as u64,
            env,
        });
    }

    Ok(resolved)
}

const CURSEFORGE_SHA1: u32 = 1;

/// Find the files that can be downloaded from CurseForge
pub(crate) async fn resolve_curseforge_files(
    backend: &BackendState,
    files: &[ExportFile],
    modal_action: &ModalAction,
    tracker: &ProgressTracker,
) -> Result<Vec<CurseforgeResolvedFile>, ExportError> {
    tracker.set_total(files.len());

    let mut files_by_fingerprint: HashMap<u32, Vec<&ExportFile>> = HashMap::new();
    for file in files {
        check_cancel(modal_action)?;
        tracker.add_count(1);
        files_by_fingerprint.entry(compute_fingerprint(&file.abs)?).or_default().push(file);
    }

    let fingerprints = files_by_fingerprint.keys().copied().collect::<Vec<_>>();
    if fingerprints.is_empty() {
        return Ok(Vec::new());
    }

    let request = CurseforgeFingerprintRequest { fingerprints };
    let response: Arc<CurseforgeFingerprintResponse> = backend
        .meta
        .fetch(CurseforgeFingerprintMetadataItem(&request))
        .await
        .map_err(|e| match e {
            MetaLoadError::NonOK(code) => format!("CurseForge API error: {code}"),
            _ => format!("CurseForge API error: {}", e),
        })?;

    let mut resolved = Vec::new();
    let mut buffer = vec![0_u8; 128 * 1024];
    for match_item in response.data.exact_matches.iter() {
        check_cancel(modal_action)?;
        // The same file can match more than once
        let Some(files) = files_by_fingerprint.remove(&match_item.file.file_fingerprint) else {
            continue;
        };
        for file in files {
            // Among millions of files, some have the same fingerprint by accident
            let (sha1, _, size) = compute_hashes(&file.abs, modal_action, &mut buffer)?;
            let expected = match_item.file.hashes.iter().find(|hash| hash.algo == CURSEFORGE_SHA1);
            if expected.is_some_and(|expected| !expected.value.eq_ignore_ascii_case(&sha1)) {
                continue;
            }
            resolved.push(CurseforgeResolvedFile {
                rel_path: file.rel.clone(),
                project_id: match_item.file.mod_id,
                file_id: match_item.file.id,
                sha1,
                size,
                enabled: file.enabled,
                is_mod: is_mod_file(&file.rel),
            });
        }
    }

    Ok(resolved)
}

pub(crate) fn build_modrinth_index(
    config: &InstanceConfiguration,
    loader_version: Option<Ustr>,
    options: &ExportModrinthOptions,
    resolved: &[ModrinthResolvedFile],
) -> Result<Vec<u8>, String> {
    let mut dependencies = indexmap::IndexMap::new();
    dependencies.insert("minecraft".into(), config.minecraft_version.as_str().into());
    if let Some(loader_version) = loader_version {
        match config.loader {
            Loader::Fabric => { dependencies.insert("fabric-loader".into(), loader_version.as_str().into()); },
            Loader::Quilt => { dependencies.insert("quilt-loader".into(), loader_version.as_str().into()); },
            Loader::Forge => { dependencies.insert("forge".into(), loader_version.as_str().into()); },
            Loader::NeoForge => { dependencies.insert("neoforge".into(), loader_version.as_str().into()); },
            _ => {}
        }
    }

    let summary = options.summary.as_ref().and_then(|s| {
        if s.is_empty() { None } else { Some(Arc::<str>::clone(s)) }
    });

    let files_out: Vec<ModrinthModpackFileDownload> = resolved
        .iter()
        .map(|file| ModrinthModpackFileDownload {
            path: file.source.as_str().into(),
            hashes: schema::modrinth::ModrinthHashes {
                sha1: file.sha1.as_str().into(),
                sha512: Some(file.sha512.as_str().into()),
            },
            env: file.env,
            downloads: Arc::from([file.url.as_str().into()]),
            file_size: file.size as usize,
        })
        .collect();

    let index = ModrinthIndexJson {
        format_version: 1,
        game: "minecraft".into(),
        version_id: Arc::<str>::clone(&options.version),
        name: Arc::<str>::clone(&options.name),
        summary,
        files: files_out.into(),
        dependencies,
        authors: None,
        author: None,
    };

    serde_json::to_vec(&index).map_err(|e| e.to_string())
}

fn build_curseforge_manifest(
    instance: &ExportInstanceData,
    loader_version: Option<Ustr>,
    options: &ExportOptions,
    resolved: &[CurseforgeResolvedFile],
) -> Result<Vec<u8>, String> {
    let config = &instance.configuration;

    let mut obj = serde_json::Map::new();
    obj.insert("manifestType".into(), serde_json::Value::from("minecraftModpack"));
    obj.insert("manifestVersion".into(), serde_json::Value::from(1));
    obj.insert("name".into(), serde_json::Value::from(options.curseforge.name.as_ref()));
    obj.insert("version".into(), serde_json::Value::from(options.curseforge.version.as_ref()));
    if let Some(author) = options.curseforge.author.as_ref() {
        if !author.is_empty() {
            obj.insert("author".into(), serde_json::Value::from(author.as_ref()));
        }
    }
    obj.insert("overrides".into(), serde_json::Value::from("overrides"));

    let mut minecraft = serde_json::Map::new();
    minecraft.insert("version".into(), serde_json::Value::from(config.minecraft_version.as_str()));

    let mut mod_loaders = Vec::new();
    if let Some(loader_version) = loader_version {
        let loader_id = match config.loader {
            Loader::Fabric => format!("fabric-{}", loader_version),
            Loader::Quilt => format!("quilt-{}", loader_version),
            Loader::Forge => format!("forge-{}", loader_version),
            Loader::NeoForge => {
                if config.minecraft_version.as_str() == "1.20.1" {
                    format!("neoforge-1.20.1-{}", loader_version)
                } else {
                    format!("neoforge-{}", loader_version)
                }
            }
            _ => String::new(),
        };
        if !loader_id.is_empty() {
            mod_loaders.push(serde_json::json!({ "id": loader_id, "primary": true }));
        }
    }
    minecraft.insert("modLoaders".into(), serde_json::Value::Array(mod_loaders));

    if let Some(ram) = options.curseforge.recommended_ram {
        minecraft.insert("recommendedRam".into(), serde_json::Value::from(ram));
    }
    obj.insert("minecraft".into(), serde_json::Value::Object(minecraft));

    let mut files_out = Vec::new();
    for file in resolved {
        files_out.push(serde_json::json!({
            "projectID": file.project_id,
            "fileID": file.file_id,
            "required": file.enabled,
        }));
    }
    obj.insert("files".into(), serde_json::Value::Array(files_out));

    serde_json::to_vec(&serde_json::Value::Object(obj)).map_err(|e| e.to_string())
}

fn build_curseforge_modlist(resolved: &[CurseforgeResolvedFile]) -> Vec<u8> {
    let mut items = String::new();
    for file in resolved.iter().filter(|f| f.is_mod) {
        items.push_str(&format!(
            "<li><a href=\"https://www.curseforge.com/minecraft/mc-mods/{}\">{}</a></li>\n",
            file.project_id, file.project_id
        ));
    }
    let html = format!("<ul>{}</ul>", items);
    html.into_bytes()
}

pub(crate) fn write_zip(
    output: &Path,
    files: &[ExportFile],
    extra_files: &[(String, Vec<u8>)],
    exclude: &HashSet<SafePath>,
    prefix: Option<SafePath>,
    modal_action: &ModalAction,
    tracker: &ProgressTracker,
) -> Result<(), ExportError> {
    let temp_path = temp_output_path(output);
    if let Some(parent) = temp_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let temp_file = File::create(&temp_path).map_err(|e| e.to_string())?;
    let result: Result<(), ExportError> = (|| {
        let mut zip = ZipWriter::new(temp_file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        for (name, data) in extra_files {
            check_cancel(modal_action)?;
            zip.start_file(name, options).map_err(|e| e.to_string())?;
            zip.write_all(data).map_err(|e| e.to_string())?;
        }

        let mut buffer = vec![0_u8; 1024 * 128];
        for file in files {
            check_cancel(modal_action)?;
            if exclude.contains(&file.rel) {
                continue;
            }
            let mut rel = file.rel.clone();
            if let Some(prefix) = &prefix {
                rel = prefix.join(&rel);
            }

            let mut input = File::open(&file.abs).map_err(|e| e.to_string())?;
            zip.start_file(rel.as_str(), options).map_err(|e| e.to_string())?;
            loop {
                check_cancel(modal_action)?;
                let read = input.read(&mut buffer).map_err(|e| e.to_string())?;
                if read == 0 {
                    break;
                }
                zip.write_all(&buffer[..read]).map_err(|e| e.to_string())?;
            }
            tracker.add_count(1);
        }

        check_cancel(modal_action)?;
        zip.finish().map_err(|e| e.to_string())?;
        check_cancel(modal_action)?;
        fs::rename(&temp_path, output).map_err(|e| e.to_string())?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }

    result
}

fn temp_output_path(output: &Path) -> PathBuf {
    let mut temp = output.to_path_buf();
    temp.add_extension("new");
    temp
}

pub(crate) fn compute_hashes(path: &Path, modal_action: &ModalAction, buffer: &mut [u8]) -> Result<(String, String, u64), ExportError> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut sha1 = Sha1::new();
    let mut sha512 = Sha512::new();
    let mut size = 0_u64;
    loop {
        check_cancel(modal_action)?;
        let read = file.read(buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        size += read as u64;
        sha1.update(&buffer[..read]);
        sha512.update(&buffer[..read]);
    }
    let sha1_hex = hex::encode(sha1.finalize());
    let sha512_hex = hex::encode(sha512.finalize());
    Ok((sha1_hex, sha512_hex, size))
}

/// CurseForge identifies files by the MurmurHash2 of everything that isn't whitespace
fn compute_fingerprint(path: &Path) -> Result<u32, String> {
    let mut data = fs::read(path).map_err(|e| e.to_string())?;
    data.retain(|byte| !matches!(byte, b'\t' | b'\n' | b'\r' | b' '));
    Ok(murmur2_32(&data, 1))
}

fn murmur2_32(data: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1_e995;
    const R: u32 = 24;

    let len = data.len() as u32;
    let mut h = seed ^ len;

    let mut i = 0;
    while i + 4 <= data.len() {
        let mut k = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);

        h = h.wrapping_mul(M);
        h ^= k;

        i += 4;
    }

    match data.len() & 3 {
        3 => {
            h ^= (data[i + 2] as u32) << 16;
            h ^= (data[i + 1] as u32) << 8;
            h ^= data[i] as u32;
            h = h.wrapping_mul(M);
        }
        2 => {
            h ^= (data[i + 1] as u32) << 8;
            h ^= data[i] as u32;
            h = h.wrapping_mul(M);
        }
        1 => {
            h ^= data[i] as u32;
            h = h.wrapping_mul(M);
        }
        _ => {}
    }

    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;

    h
}

pub(crate) fn is_mod_file(path: &SafePath) -> bool {
    if !path.starts_with("mods") {
        return false;
    }

    let Some(filename) = path.file_name() else {
        return false;
    };

    filename.ends_with(".jar")
        || filename.ends_with(".jar.disabled")
        || filename.ends_with(".zip")
        || filename.ends_with(".zip.disabled")
        || filename.ends_with(".litemod")
        || filename.ends_with(".litemod.disabled")
}

pub(crate) fn is_resourcepack_file(path: &SafePath) -> bool {
    if !path.starts_with("resourcepacks") {
        return false;
    }

    let Some(filename) = path.file_name() else {
        return false;
    };

    filename.ends_with(".zip") || filename.ends_with(".zip.disabled")
}

pub(crate) fn is_shaderpack_file(path: &SafePath) -> bool {
    if !path.starts_with("shaderpacks") {
        return false;
    }

    let Some(filename) = path.file_name() else {
        return false;
    };

    filename.ends_with(".zip") || filename.ends_with(".zip.disabled")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_like_curseforge() {
        // Values of the reference implementation of MurmurHash2 with seed 1
        assert_eq!(murmur2_32(b"", 1), 1540447798);
        assert_eq!(murmur2_32(b"abcdefg", 1), 184182053);

        let dir = crate::fs::test_dir();
        let path = dir.join("a.jar");
        fs::write(&path, b"a b\tc\r\nd e f g").unwrap();
        assert_eq!(compute_fingerprint(&path).unwrap(), 184182053);
    }

    #[test]
    fn strips_minecraft_from_forge_versions() {
        assert_eq!(strip_minecraft_version("1.20.1-47.2.0", "1.20.1"), "47.2.0");
        assert_eq!(strip_minecraft_version("1.7.10-10.13.4.1614-1.7.10", "1.7.10"), "10.13.4.1614");
        assert_eq!(strip_minecraft_version("47.2.0", "1.20.1"), "47.2.0");
    }

    #[test]
    fn collects_synced_settings_but_no_accounts() {
        let dir = crate::fs::test_dir();
        for file in ["config/sodium.json", "config/unlucky/alts.json", "options.txt", "xaero/map.txt", "mods/a.jar"] {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let sync_targets = SyncTargets {
            files: ["options.txt".into()].into(),
            folders: ["config".into(), "xaero".into()].into(),
        };
        let modrinth = ExportModrinthOptions { name: "".into(), version: "".into(), summary: None };
        let curseforge = bridge::message::ExportCurseforgeOptions { name: "".into(), version: "".into(), author: None, recommended_ram: None };
        let options = ExportOptions {
            include_saves: true, include_mods: true, include_resourcepacks: true, include_shaders: true, include_configs: true,
            include_screenshots: true, include_backups: true, include_logs: false, include_cache: false, include_synced: false,
            modrinth, curseforge,
        };

        let collected = collect_files(&dir, &dir, &options, &sync_targets, &dir.join("synced"), &ModalAction::default()).unwrap();
        let mut files = collected.files.iter().map(|file| file.rel.as_str()).collect::<Vec<_>>();
        files.sort();
        assert_eq!(files, ["config/sodium.json", "mods/a.jar"]);
        assert_eq!(collected.secret, [SafePath::new("config/unlucky/alts.json").unwrap()]);
    }
}
