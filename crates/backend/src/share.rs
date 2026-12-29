//! Sharing an instance with other people as a small pack file.
//!
//! The pack says where to download each mod, and only contains the settings that the sharer has chosen. It's an ordinary
//! Modrinth modpack with one additional file for the mods from CurseForge, which that format can't refer to.

use std::{collections::{BTreeMap, BTreeSet, HashMap}, io::Read, path::{Path, PathBuf}, sync::Arc};

use bridge::{
    instance::{ContentFolder, InstanceID, ModpackFileSource}, message::ExportModrinthOptions,
    modal_action::{ModalAction, ProgressTrackerFinishType}, safe_path::SafePath,
    share::{LeftOutFile, LeftOutReason, PackPreview, SharePreview, ShareContent, ShareRequest, ShareSettings, ShareSource},
};
use rc_zip_sync::ReadZip;
use schema::{
    instance::InstanceConfiguration,
    modification::ModrinthEnv,
    modrinth::ModrinthSideRequirement,
    mrpack::{UNLUCKY_PACK_FILE_NAME, UNLUCKY_PACK_FORMAT_VERSION, UnluckyPackCurseforgeFile, UnluckyPackGithub, UnluckyPackJson},
    unlucky_client::UnluckyMod,
};
use sha2::{Digest, Sha256};
use ustr::Ustr;

use crate::{
    BackendState,
    export::{self, CurseforgeResolvedFile, ExportError, ExportFile, ExportInstanceData, ModrinthResolvedFile},
    instance::InstanceContentDirectories,
    metadata::items::UnluckyModReleasesMetadataItem,
    mod_metadata::ModMetadataManager,
    pack_filter,
};

/// Folders with settings that belong to the pack. Scripts of KubeJS and CraftTweaker decide how a pack plays.
const SETTINGS_FOLDERS: &[&str] = &["config", "defaultconfigs", "kubejs", "scripts"];

/// The player's own files, which are only shared when asked to
pub(crate) const PERSONAL_FILES: &[&str] = &["options.txt", "servers.dat"];

const MAX_ICON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 32;

struct FoundContent {
    file: ExportFile,
    bytes: u64,
    synced: bool,
}

struct FoundSettings {
    abs: PathBuf,
    rel: SafePath,
    bytes: u64,
}

impl FoundSettings {
    /// The content, without the parts that say something about the sharer
    fn read(&self) -> std::io::Result<Vec<u8>> {
        let content = std::fs::read(&self.abs)?;
        if self.rel.as_str() != "options.txt" {
            return Ok(content);
        }
        Ok(content.split_inclusive(|byte| *byte == b'\n').filter(|line| !line.starts_with(b"lastServer:")).flatten().copied().collect())
    }
}

#[derive(Default)]
struct Found {
    content: Vec<FoundContent>,
    settings: Vec<FoundSettings>,
    left_out: Vec<LeftOutFile>,
}

impl Found {
    fn leave_out(&mut self, path: &SafePath, reason: LeftOutReason) {
        self.left_out.push(LeftOutFile { path: path.as_str().into(), reason });
    }

    /// Go through everything in the instance that could be shared. Anything else, like worlds, isn't looked at.
    fn scan(directories: &InstanceContentDirectories, synced_dir: &Path, modal_action: &ModalAction) -> Result<Self, ExportError> {
        let mut found = Self::default();
        let synced_dir = synced_dir.canonicalize().ok();

        for (folder, path) in &directories.content_folders {
            let synced = synced_dir.as_ref().is_some_and(|synced| path.canonicalize().is_ok_and(|path| path.starts_with(synced)));
            found.scan_content_folder(folder, path, synced, modal_action)?;
        }
        for folder in SETTINGS_FOLDERS {
            let Some(rel) = SafePath::new(folder) else { continue };
            let path = rel.to_path(&directories.dot_minecraft);
            // The folder itself may be a link to what is shared between instances
            if path.is_dir() {
                found.scan_settings_folder(&path, &rel, 0, modal_action)?;
            }
        }
        for file in PERSONAL_FILES {
            let Some(rel) = SafePath::new(file) else { continue };
            let path = rel.to_path(&directories.dot_minecraft);
            if path.is_file() {
                found.add_settings(path, rel);
            }
        }

        found.content.sort_by(|a, b| a.file.rel.as_str().cmp(b.file.rel.as_str()));
        found.settings.sort_by(|a, b| a.rel.as_str().cmp(b.rel.as_str()));
        found.left_out.sort_by(|a, b| (a.reason, &a.path).cmp(&(b.reason, &b.path)));
        Ok(found)
    }

    fn scan_content_folder(&mut self, folder: ContentFolder, path: &Path, synced: bool, modal_action: &ModalAction) -> Result<(), ExportError> {
        let Some(base) = SafePath::new(folder.folder_name()) else { return Ok(()) };
        let entries = match std::fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("Unable to read {}: {error}", folder.folder_name()).into()),
        };

        for entry in entries {
            export::check_cancel(modal_action)?;
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name();
            let Some(rel) = name.to_str().and_then(SafePath::new).map(|name| base.join(&name)) else {
                continue;
            };
            // Mods and launchers keep their own data in hidden folders
            if export::is_export_junk(&rel) || rel.file_name().is_some_and(|name| name.starts_with('.')) {
                continue;
            }

            let abs = entry.path();
            let Ok(metadata) = std::fs::metadata(&abs) else {
                self.leave_out(&rel, LeftOutReason::Unreadable);
                continue;
            };

            if metadata.is_file() && export::is_content_file(&rel) {
                let enabled = rel.extension() != Some("disabled");
                self.content.push(FoundContent { file: ExportFile { abs, rel, enabled }, bytes: metadata.len(), synced });
            } else if metadata.is_file() && folder == ContentFolder::Shaders && rel.extension() == Some("txt") {
                // The settings of a shader are stored next to it
                self.add_settings(abs, rel);
            } else {
                self.leave_out(&rel, LeftOutReason::Unsupported);
            }
        }
        Ok(())
    }

    fn scan_settings_folder(&mut self, path: &Path, rel: &SafePath, depth: usize, modal_action: &ModalAction) -> Result<(), ExportError> {
        let Ok(entries) = std::fs::read_dir(path) else {
            self.leave_out(rel, LeftOutReason::Unreadable);
            return Ok(());
        };

        for entry in entries {
            export::check_cancel(modal_action)?;
            let entry = entry.map_err(|error| error.to_string())?;
            let Some(rel) = entry.file_name().to_str().and_then(SafePath::new).map(|name| rel.join(&name)) else {
                continue;
            };
            if export::is_export_junk(&rel) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                self.leave_out(&rel, LeftOutReason::Unreadable);
                continue;
            };

            if file_type.is_symlink() {
                // Leads to somewhere outside of the instance
                self.leave_out(&rel, LeftOutReason::Unsupported);
            } else if let Some(reason) = pack_filter::reason_to_leave_out(&rel) {
                self.leave_out(&rel, reason);
            } else if file_type.is_file() {
                self.add_settings(entry.path(), rel);
            } else if depth < MAX_DEPTH {
                self.scan_settings_folder(&entry.path(), &rel, depth + 1, modal_action)?;
            } else {
                self.leave_out(&rel, LeftOutReason::TooLarge);
            }
        }
        Ok(())
    }

    fn add_settings(&mut self, abs: PathBuf, rel: SafePath) {
        let Ok(metadata) = std::fs::metadata(&abs) else {
            self.leave_out(&rel, LeftOutReason::Unreadable);
            return;
        };
        if metadata.len() > pack_filter::MAX_SETTINGS_FILE_BYTES {
            self.leave_out(&rel, LeftOutReason::TooLarge);
            return;
        }

        let settings = FoundSettings { abs, rel, bytes: metadata.len() };
        match settings.read() {
            Ok(content) if pack_filter::contains_secret(&content) => self.leave_out(&settings.rel, LeftOutReason::Secret),
            Ok(_) => self.settings.push(settings),
            Err(_) => self.leave_out(&settings.rel, LeftOutReason::Unreadable),
        }
    }
}

/// The settings are chosen by the first two parts of their path, which mostly is one entry for each mod
fn settings_group(path: &SafePath) -> Arc<str> {
    let path = path.as_str();
    match path.match_indices('/').nth(1) {
        Some((end, _)) => path[..end].into(),
        None => path.into(),
    }
}

fn group_settings<'a>(files: impl Iterator<Item = (&'a SafePath, u64)>) -> Vec<ShareSettings> {
    let mut groups = BTreeMap::<Arc<str>, ShareSettings>::new();
    for (path, bytes) in files {
        let group = settings_group(path);
        let settings = groups.entry(group.clone()).or_insert_with(|| ShareSettings {
            personal: PERSONAL_FILES.contains(&&*group),
            path: group,
            files: 0,
            bytes: 0,
        });
        settings.files += 1;
        settings.bytes += bytes;
    }
    groups.into_values().collect()
}

/// Where each file can be downloaded
#[derive(Default)]
struct Resolved {
    modrinth: Vec<ModrinthResolvedFile>,
    curseforge: Vec<CurseforgeResolvedFile>,
    unlucky_mods: Vec<ModrinthResolvedFile>,
}

impl Resolved {
    fn sources(&self) -> HashMap<&str, ShareSource> {
        let modrinth = self.modrinth.iter().map(|file| (file.source.as_str(), ShareSource::Modrinth));
        let curseforge = self.curseforge.iter().map(|file| (file.rel_path.as_str(), ShareSource::Curseforge));
        let unlucky_mods = self.unlucky_mods.iter().map(|file| (file.source.as_str(), ShareSource::UnluckyMod));
        modrinth.chain(curseforge).chain(unlucky_mods).collect()
    }
}

async fn resolve(backend: &BackendState, files: Vec<ExportFile>, modal_action: &ModalAction) -> Result<Resolved, ExportError> {
    let mut remaining = files;
    let mut resolved = Resolved::default();

    let tracker = modal_action.push_tracker("Looking for the mods on Modrinth".into());
    resolved.modrinth = export::resolve_modrinth_files(backend, &remaining, modal_action, &tracker).await?;
    for file in &mut resolved.modrinth {
        // Launchers skip files that aren't needed on the client, but the sharer plays with them
        file.env = Some(ModrinthEnv { client: ModrinthSideRequirement::Required, server: file.env.map_or(ModrinthSideRequirement::Required, |env| env.server) });
    }
    let known = resolved.modrinth.iter().map(|file| file.source.clone()).collect::<BTreeSet<_>>();
    remaining.retain(|file| !known.contains(&file.rel));
    tracker.set_finished(ProgressTrackerFinishType::Normal);

    resolved.unlucky_mods = resolve_unlucky_mods(backend, &remaining, modal_action).await?;
    let known = resolved.unlucky_mods.iter().map(|file| file.source.clone()).collect::<BTreeSet<_>>();
    remaining.retain(|file| !known.contains(&file.rel));

    let tracker = modal_action.push_tracker("Looking for the mods on CurseForge".into());
    resolved.curseforge = export::resolve_curseforge_files(backend, &remaining, modal_action, &tracker).await?;
    tracker.set_finished(ProgressTrackerFinishType::Normal);

    Ok(resolved)
}

/// Our own mods are only published on GitHub, where modpacks may also link to
async fn resolve_unlucky_mods(backend: &BackendState, files: &[ExportFile], modal_action: &ModalAction) -> Result<Vec<ModrinthResolvedFile>, ExportError> {
    let mut resolved = Vec::new();
    for file in files {
        let summary = backend.mod_metadata_manager.get_path(&file.abs);
        let Some(unlucky_mod) = summary.id.as_deref().and_then(UnluckyMod::from_mod_id) else {
            continue;
        };

        let releases = backend.meta.fetch(UnluckyModReleasesMetadataItem(unlucky_mod)).await
            .map_err(|error| format!("Unable to load the releases of {}: {error}", unlucky_mod.name()))?;
        let bytes = std::fs::read(&file.abs).map_err(|error| error.to_string())?;
        let sha256 = hex::encode(Sha256::digest(&bytes));
        let asset = releases.0.iter().filter(|release| !release.draft).flat_map(|release| &release.assets)
            .find(|asset| asset.sha256().is_some_and(|digest| digest.eq_ignore_ascii_case(&sha256)));
        // Builds that were never released have to be shared as a copy
        let Some(asset) = asset else { continue };

        let (sha1, sha512, size) = export::compute_hashes(&file.abs, modal_action, &mut vec![0; 128 * 1024])?;
        resolved.push(ModrinthResolvedFile {
            source: file.rel.clone(),
            sha1,
            sha512,
            url: asset.browser_download_url.to_string(),
            size,
            env: Some(ModrinthEnv { client: ModrinthSideRequirement::Required, server: ModrinthSideRequirement::Unsupported }),
        });
    }
    Ok(resolved)
}

fn display_name(manager: &Arc<ModMetadataManager>, file: &ExportFile) -> Arc<str> {
    manager.get_path(&file.abs).name.clone().unwrap_or_else(|| file_name(&file.rel))
}

fn file_name(path: &SafePath) -> Arc<str> {
    let name = path.file_name().unwrap_or(path.as_str());
    name.strip_suffix(".disabled").unwrap_or(name).into()
}

struct Loaded {
    instance: ExportInstanceData,
    loader_version: Option<Ustr>,
    found: Found,
}

async fn load(backend: &Arc<BackendState>, id: InstanceID, modal_action: &ModalAction) -> Result<Loaded, ExportError> {
    let instance = ExportInstanceData::load(backend, id).ok_or("Unable to find the instance")?;
    let loader_version = instance.determine_loader_version(backend).await?;
    let directories = backend.instance_state.write().instances.get_mut(id)
        .map(|instance| instance.get_active_content_directories())
        .ok_or("Unable to find the instance")?;

    let found = {
        let synced_dir = backend.directories.synced_dir.clone();
        let modal_action = modal_action.clone();
        tokio::task::spawn_blocking(move || Found::scan(&directories, &synced_dir, &modal_action)).await
            .map_err(|error| error.to_string())??
    };
    Ok(Loaded { instance, loader_version, found })
}

/// Find out what an instance contains and what of it can be shared
pub async fn preview(backend: &Arc<BackendState>, id: InstanceID, modal_action: &ModalAction) -> Result<SharePreview, ExportError> {
    let Loaded { instance, loader_version, mut found } = load(backend, id, modal_action).await?;

    // Modpacks that weren't unpacked only consist of a single file
    let manager = backend.mod_metadata_manager.clone();
    let (packs, content): (Vec<_>, Vec<_>) = found.content.drain(..)
        .partition(|content| manager.get_path(&content.file.abs).extra.modpack_files().is_some());
    for pack in packs {
        found.leave_out(&pack.file.rel, LeftOutReason::Unsupported);
    }

    let resolved = resolve(backend, content.iter().map(|content| content.file.clone()).collect(), modal_action).await?;
    let sources = resolved.sources();
    let root = backend.instance_state.read().instances.get(id).map(|instance| instance.root_path.clone());

    Ok(SharePreview {
        minecraft_version: instance.configuration.minecraft_version,
        loader: instance.configuration.loader,
        loader_version,
        content: content.iter().map(|content| ShareContent {
            path: content.file.rel.as_str().into(),
            name: display_name(&manager, &content.file),
            enabled: content.file.enabled,
            bytes: content.bytes,
            source: sources.get(content.file.rel.as_str()).cloned().unwrap_or(ShareSource::Unknown),
            synced: content.synced,
        }).collect(),
        settings: group_settings(found.settings.iter().map(|file| (&file.rel, file.bytes))),
        left_out: found.left_out,
        published: root.and_then(|root| crate::github_sync::last_published(&root)),
    })
}

/// Everything in the pack except for the bundled mods
fn assemble(
    configuration: &InstanceConfiguration,
    loader_version: Option<Ustr>,
    request: &ShareRequest,
    settings: &[FoundSettings],
    resolved: Resolved,
    icon: Option<Vec<u8>>,
) -> Result<Vec<(String, Vec<u8>)>, ExportError> {
    let selection = &request.selection;
    let mut extra_files = Vec::new();
    let options = ExportModrinthOptions { name: request.name.clone(), version: request.version.clone(), summary: request.summary.clone() };
    let mut downloads = resolved.modrinth;
    downloads.extend(resolved.unlucky_mods);
    extra_files.push(("modrinth.index.json".to_owned(), export::build_modrinth_index(configuration, loader_version, &options, &downloads)?));

    let pack = UnluckyPackJson {
        format_version: UNLUCKY_PACK_FORMAT_VERSION,
        curseforge: resolved.curseforge.iter().map(|file| UnluckyPackCurseforgeFile {
            path: file.rel_path.as_str().into(),
            project_id: file.project_id,
            file_id: file.file_id,
            sha1: file.sha1.as_str().into(),
            size: file.size,
        }).collect(),
        missing: selection.missing.iter().cloned().collect(),
        github: configuration.github.as_ref().map(|link| UnluckyPackGithub { repo: link.repo.clone(), commit: None }),
    };
    extra_files.push((UNLUCKY_PACK_FILE_NAME.to_owned(), serde_json::to_vec_pretty(&pack).map_err(|error| error.to_string())?));

    extra_files.extend(icon.map(|icon| ("icon.png".to_owned(), icon)));

    for file in settings {
        if selection.settings.contains(&settings_group(&file.rel)) {
            let content = file.read().map_err(|error| format!("Unable to read {}: {error}", file.rel.as_str()))?;
            // It could have been changed since it was found
            if !pack_filter::contains_secret(&content) {
                extra_files.push((format!("overrides/{}", file.rel.as_str()), content));
            }
        }
    }
    Ok(extra_files)
}

/// Write the pack with everything that was selected. The instance is looked through again, so files that can't be shared
/// don't get into the pack, no matter what the selection says.
pub async fn write_pack(backend: &Arc<BackendState>, id: InstanceID, request: &ShareRequest, output: &Path, modal_action: &ModalAction) -> Result<(), ExportError> {
    let Loaded { instance, loader_version, found } = load(backend, id, modal_action).await?;
    let selection = &request.selection;

    let (linked, others): (Vec<_>, Vec<_>) = found.content.into_iter().map(|content| content.file)
        .partition(|file| selection.content.contains(file.rel.as_str()));
    let linked_count = linked.len();
    let mut bundled = others.iter().filter(|file| selection.bundled.contains(file.rel.as_str())).cloned().collect::<Vec<_>>();

    let resolved = resolve(backend, linked.clone(), modal_action).await?;
    let sources = resolved.sources();
    if let Some(file) = linked.iter().find(|file| !sources.contains_key(file.rel.as_str())) {
        return Err(format!("{} can't be downloaded anymore. Open the share window again", file.rel.as_str()).into());
    }
    if linked_count < selection.content.len() || bundled.len() < selection.bundled.len() {
        return Err("The mods were changed in the meantime. Open the share window again".into());
    }

    let icon = instance.root_path.join("icon.png");
    let has_icon = std::fs::metadata(&icon).is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_ICON_BYTES);
    let icon = has_icon.then(|| std::fs::read(&icon).ok()).flatten();
    let extra_files = assemble(&instance.configuration, loader_version, request, &found.settings, resolved, icon)?;

    bundled.sort_by(|a, b| a.rel.as_str().cmp(b.rel.as_str()));
    let tracker = modal_action.push_tracker("Writing the pack".into());
    tracker.set_total(bundled.len());
    let output = output.to_path_buf();
    let modal_action = modal_action.clone();
    tokio::task::spawn_blocking(move || {
        export::write_zip(&output, &bundled, &extra_files, &Default::default(), SafePath::new("overrides"), &modal_action, &tracker)?;
        tracker.set_finished(ProgressTrackerFinishType::Normal);
        Ok(())
    }).await.map_err(|error| error.to_string())?
}

/// Files that all instances have in common, if there are some already. A pack must not replace those.
pub(crate) fn keeps_own_file(backend: &BackendState, path: &str) -> bool {
    if !backend.config.lock().get().sync_targets.files.contains(path) {
        return false;
    }
    let Some(path) = SafePath::new(path) else { return false };
    backend.instance_state.write().instances.iter_mut()
        .any(|instance| instance.configuration.get().syncs(path.as_str()) && path.to_path(&instance.dot_minecraft_path).is_file())
}

pub(crate) fn read_unlucky_pack(file: &Path) -> Result<Option<UnluckyPackJson>, String> {
    let file = std::fs::File::open(file).map_err(|error| error.to_string())?;
    let archive = file.read_zip().map_err(|error| error.to_string())?;
    let Some(entry) = archive.by_name(UNLUCKY_PACK_FILE_NAME) else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    entry.reader().take(16 * 1024 * 1024).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    let pack = serde_json::from_slice::<UnluckyPackJson>(&bytes).map_err(|error| error.to_string())?;
    if pack.format_version > UNLUCKY_PACK_FORMAT_VERSION {
        return Err("The pack was made with a newer version of Unlucky Launcher. Update the launcher to install it".into());
    }
    Ok(Some(pack))
}

fn website(url: &str) -> Arc<str> {
    let host = url.split_once("://").map_or(url, |(_, rest)| rest);
    host.split(['/', '?', '#']).next().unwrap_or(host).rsplit('@').next().unwrap_or(host).into()
}

/// Find out what a pack contains, before anything of it is installed
pub fn read_pack(manager: &Arc<ModMetadataManager>, file: &Path, keeps_own: impl Fn(&str) -> bool) -> Result<PackPreview, String> {
    std::fs::File::open(file).map_err(|error| format!("Unable to open the file: {error}"))?;
    let summary = manager.get_path(file);
    let requirements = crate::modpack_import::pack_requirements(&summary).map_err(|error| error.to_string())?;
    let unlucky_pack = read_unlucky_pack(file)?;
    let curseforge_sizes = unlucky_pack.iter().flat_map(|pack| pack.curseforge.iter())
        .map(|file| (file.file_id, file.size)).collect::<HashMap<_, _>>();

    let mut content = Vec::new();
    let mut settings = Vec::new();
    let mut kept = Vec::new();
    let mut unnamed_content = match &summary.extra {
        bridge::instance::ContentType::CurseforgeModpack { unknown_files, .. } => unknown_files.len(),
        _ => 0,
    };

    for file in summary.extra.modpack_files().into_iter().flat_map(|files| files.iter()) {
        let path = SafePath::new(file.path.as_str());
        let (source, bytes) = match &file.source {
            ModpackFileSource::DownloadUrl { url, size } => {
                let source = match &*website(url) {
                    "cdn.modrinth.com" => ShareSource::Modrinth,
                    "github.com" if UnluckyMod::ALL.iter().any(|unlucky_mod| unlucky_mod.is_download(url)) => ShareSource::UnluckyMod,
                    website => ShareSource::Website(website.into()),
                };
                (source, *size as u64)
            },
            ModpackFileSource::DownloadCurseforge { file_id } => {
                let size = curseforge_sizes.get(file_id).copied().or_else(|| file.summary.as_ref().and_then(|summary| summary.filesize));
                (ShareSource::Curseforge, size.unwrap_or(0))
            },
            ModpackFileSource::Builtin { bytes } => {
                let is_content = path.as_ref().is_some_and(export::is_content_file) || file.path.as_str().ends_with(".jar");
                if !is_content {
                    if keeps_own(file.path.as_str()) {
                        kept.push(file.path.as_str().into());
                    } else if let Some(path) = path {
                        settings.push((path, bytes.len() as u64));
                    }
                    continue;
                }
                (ShareSource::Bundled, bytes.len() as u64)
            },
        };

        let name = file.summary.as_ref().and_then(|summary| summary.name.clone())
            .or_else(|| path.as_ref().map(file_name));
        let Some(name) = name else {
            unnamed_content += 1;
            continue;
        };
        content.push(ShareContent { path: file.path.as_str().into(), name, enabled: !file.default_disabled, bytes, source, synced: false });
    }

    content.sort_by_cached_key(|content| content.name.to_lowercase());
    Ok(PackPreview {
        name: summary.name.clone(),
        version: summary.version_str.clone(),
        minecraft_version: requirements.minecraft_version,
        loader: requirements.loader,
        loader_version: requirements.loader_version,
        content,
        unnamed_content,
        settings: group_settings(settings.iter().map(|(path, bytes)| (path, *bytes))),
        kept,
        github: unlucky_pack.as_ref().and_then(|pack| Some(pack.github.as_ref()?.repo.clone())),
        missing: unlucky_pack.map(|pack| pack.missing).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use bridge::share::ShareSelection;
    use schema::loader::Loader;

    use super::*;

    fn instance(dir: &Path, files: &[(&str, &[u8])]) -> InstanceContentDirectories {
        let dot_minecraft = dir.join(".minecraft");
        for (path, content) in files {
            let path = dot_minecraft.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        InstanceContentDirectories {
            content_folders: enum_map::EnumMap::from_fn(|folder: ContentFolder| dot_minecraft.join(folder.folder_name()).into()),
            dot_minecraft: dot_minecraft.into(),
        }
    }

    fn paths(set: &[&str]) -> BTreeSet<Arc<str>> {
        set.iter().map(|path| (*path).into()).collect()
    }

    #[test]
    fn finds_what_can_be_shared() {
        let dir = crate::fs::test_dir();
        let directories = instance(&dir, &[
            ("mods/sodium.jar", b"sodium"),
            ("mods/zoom.jar.disabled", b"zoom"),
            ("mods/.connector/cache.jar", b"cache"),
            ("mods/readme.md", b"text"),
            ("shaderpacks/bsl.zip", b"bsl"),
            ("shaderpacks/bsl.zip.txt", b"SHADOWS=true"),
            ("config/sodium-options.json", b"{}"),
            ("config/litematica/schematics.json", b"{}"),
            ("config/unlucky/alts.json", b"[]"),
            ("options.txt", b"fov:0.5
lastServer:play.example.com
"),
            ("saves/World/level.dat", b"world"),
            ("logs/latest.log", b"log"),
        ]);

        let found = Found::scan(&directories, &dir.join("synced"), &ModalAction::default()).unwrap();

        let content = found.content.iter().map(|content| (content.file.rel.as_str(), content.file.enabled)).collect::<Vec<_>>();
        assert_eq!(content, [("mods/sodium.jar", true), ("mods/zoom.jar.disabled", false), ("shaderpacks/bsl.zip", true)]);
        let settings = found.settings.iter().map(|file| file.rel.as_str()).collect::<Vec<_>>();
        assert_eq!(settings, ["config/litematica/schematics.json", "config/sodium-options.json", "options.txt", "shaderpacks/bsl.zip.txt"]);
        let left_out = found.left_out.iter().map(|file| (&*file.path, file.reason)).collect::<Vec<_>>();
        assert_eq!(left_out, [("config/unlucky/alts.json", LeftOutReason::Secret), ("mods/readme.md", LeftOutReason::Unsupported)]);

        let options = found.settings.iter().find(|file| file.rel.as_str() == "options.txt").unwrap();
        assert_eq!(options.read().unwrap(), b"fov:0.5
");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn groups_settings_by_mod() {
        let files = ["config/a.json", "config/b/one.json", "config/b/deep/two.json", "options.txt"].map(|path| SafePath::new(path).unwrap());
        let groups = group_settings(files.iter().map(|path| (path, 10)));
        let groups = groups.iter().map(|group| (&*group.path, group.files, group.bytes, group.personal)).collect::<Vec<_>>();
        assert_eq!(groups, [("config/a.json", 1, 10, false), ("config/b", 2, 20, false), ("options.txt", 1, 10, true)]);
    }

    #[test]
    fn finds_the_website_of_a_download() {
        assert_eq!(&*website("https://cdn.modrinth.com/data/a.jar"), "cdn.modrinth.com");
        assert_eq!(&*website("https://cdn.modrinth.com@example.com/a.jar"), "example.com");
    }

    #[test]
    fn a_written_pack_can_be_read_again() {
        let dir = crate::fs::test_dir();
        let directories = instance(&dir, &[
            ("mods/own.jar", b"own"),
            ("config/sodium-options.json", b"{}"),
            ("config/unwanted.json", b"{}"),
            ("options.txt", b"fov:0.5"),
        ]);
        let modal_action = ModalAction::default();
        let found = Found::scan(&directories, &dir.join("synced"), &modal_action).unwrap();
        let resolved = Resolved {
            modrinth: vec![ModrinthResolvedFile {
                source: SafePath::new("mods/sodium.jar").unwrap(),
                sha1: "11".repeat(20),
                sha512: "22".repeat(64),
                url: "https://cdn.modrinth.com/data/AANobbMI/sodium.jar".into(),
                size: 100,
                env: None,
            }],
            curseforge: vec![CurseforgeResolvedFile {
                rel_path: SafePath::new("mods/jei.jar.disabled").unwrap(),
                project_id: 1,
                file_id: 2,
                sha1: "33".repeat(20),
                size: 200,
                enabled: false,
                is_mod: true,
            }],
            unlucky_mods: Vec::new(),
        };
        let request = ShareRequest {
            name: "Test Pack".into(),
            version: "1.2".into(),
            summary: None,
            selection: ShareSelection {
                bundled: paths(&["mods/own.jar"]),
                settings: paths(&["config/sodium-options.json", "options.txt"]),
                missing: paths(&["private.jar"]),
                ..Default::default()
            },
        };
        let configuration = InstanceConfiguration::new("1.20.4".into(), Loader::Fabric);
        let extra_files = assemble(&configuration, Some("0.16.0".into()), &request, &found.settings, resolved, None).unwrap();
        let output = dir.join("pack.mrpack");
        let bundled = found.content.into_iter().map(|content| content.file).collect::<Vec<_>>();
        let tracker = modal_action.push_tracker("".into());
        export::write_zip(&output, &bundled, &extra_files, &Default::default(), SafePath::new("overrides"), &modal_action, &tracker).unwrap();

        let manager = Arc::new(ModMetadataManager::load(dir.join("meta").into(), dir.join("library").into()));
        let pack = read_pack(&manager, &output, |path| path == "options.txt").unwrap();

        assert_eq!(pack.name.as_deref(), Some("Test Pack"));
        assert_eq!((pack.minecraft_version.as_str(), pack.loader, pack.loader_version.as_deref()), ("1.20.4", Loader::Fabric, Some("0.16.0")));
        let mut content = pack.content.iter().map(|content| (&*content.path, content.enabled, content.bytes, content.source.clone())).collect::<Vec<_>>();
        content.sort_by_key(|content| content.0);
        assert_eq!(content, [
            ("mods/jei.jar", false, 200, ShareSource::Curseforge),
            ("mods/own.jar", true, 3, ShareSource::Bundled),
            ("mods/sodium.jar", true, 100, ShareSource::Modrinth),
        ]);
        assert_eq!(pack.settings.iter().map(|settings| &*settings.path).collect::<Vec<_>>(), ["config/sodium-options.json"]);
        assert_eq!(pack.kept, ["options.txt".into()]);
        assert_eq!(pack.missing, ["private.jar".into()]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
