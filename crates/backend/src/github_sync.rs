//! Keeps an instance the same as the modpack in a GitHub repository. The owner publishes the instance to it, and everybody
//! else gets the changes before the game starts.

use std::{collections::{BTreeMap, HashMap, HashSet}, path::{Path, PathBuf}, sync::Arc, time::Duration};

use bridge::{
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget}, instance::{ContentFolder, ContentSummary, InstanceID, InstancePath}, message::{MessageToFrontend, SecretText},
    modal_action::{ModalAction, ProgressTrackerFinishType}, safe_path::SafePath, share::ShareRequest,
};
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use schema::{content::{ContentInstallReason, ContentSource}, github::{GithubRepo, PublishedPack}, instance::{GithubLink, is_mod_config}, loader::Loader, mrpack::UnluckyPackGithub};
use serde::{Deserialize, Serialize};

use crate::{
    BackendState, export::ExportError, fs::FolderChanges, github::{Github, GithubError, Head, Published, read_pack_files}, instance::InstanceContentDirectories,
    modpack_import::{UnpackSource, pack_requirements, plan_unpack, unpack_path, unpacked_content, write_unpacked}, share::PERSONAL_FILES,
};

const STATE_FILE_NAME: &str = "unlucky_github.json";
/// Files that were changed by the player and by an update are moved here
const BACKUP_FOLDER_NAME: &str = "github_backups";
/// The game shouldn't have to wait for GitHub
const CHECK_TIMEOUT: Duration = Duration::from_secs(6);
/// Packs that were looked at but not installed
const MAX_PREVIEW_AGE: Duration = Duration::from_secs(24 * 60 * 60);

impl From<ExportError> for GithubError {
    fn from(error: ExportError) -> Self {
        match error {
            ExportError::Cancelled => Self::Cancelled,
            ExportError::Other(error) => Self::Other(error),
        }
    }
}

/// What the pack contained when the instance was last the same as it
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncState {
    repo: GithubRepo,
    /// Not known for packs that were shared as a file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<Arc<str>>,
    files: Files,
    /// Only for the owner
    #[serde(default, skip_serializing_if = "Option::is_none")]
    published: Option<PublishedPack>,
}

/// The path in the game folder, without `.disabled`
type Files = BTreeMap<String, SyncedFile>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SyncedFile {
    sha1: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    disabled: bool,
    /// The id of a mod, which stays the same when the name of its file changes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<Arc<str>>,
}

impl SyncState {
    fn read(instance_root: &Path) -> Option<Self> {
        let path = instance_root.join(STATE_FILE_NAME);
        if !path.is_file() {
            return None;
        }
        crate::fs::read_json(&path).inspect_err(|error| log::warn!("Unable to read {path:?}: {error:?}")).ok()
    }

    fn write(&self, instance_root: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        crate::fs::write_safe(&instance_root.join(STATE_FILE_NAME), &bytes).map_err(|error| format!("Unable to save the state of the modpack: {error}"))
    }
}

pub(crate) fn last_published(instance_root: &Path) -> Option<PublishedPack> {
    SyncState::read(instance_root)?.published
}

fn published_pack(request: &ShareRequest) -> PublishedPack {
    let selection = &request.selection;
    let path = |path: &Arc<str>| path.strip_suffix(".disabled").map_or_else(|| path.clone(), Arc::from);
    PublishedPack {
        name: request.name.clone(),
        version: request.version.clone(),
        summary: request.summary.clone(),
        included: selection.content.iter().chain(&selection.bundled).chain(&selection.settings).map(path).collect(),
        skipped: selection.skipped.iter().map(path).collect(),
    }
}

fn key(path: &InstancePath) -> String {
    let path = match path {
        InstancePath::InDotMinecraft(path) => path.as_str().to_owned(),
        InstancePath::InContentFolder { folder, path } => format!("{}/{}", folder.folder_name(), path.as_str()),
    };
    path.strip_suffix(".disabled").map(str::to_owned).unwrap_or(path)
}

fn instance_path(key: &str, disabled: bool) -> Option<InstancePath> {
    let path = match key.split_once('/').and_then(|(folder, path)| Some((ContentFolder::from_folder_name(folder)?, path))) {
        Some((folder, path)) => InstancePath::InContentFolder { folder, path: SafePath::new(path)? },
        None => InstancePath::InDotMinecraft(SafePath::new(key)?),
    };
    Some(if disabled { path.with_added_extension("disabled") } else { path })
}

fn is_mod(key: &str) -> bool {
    key.starts_with("mods/")
}

fn files_in_pack(pack: &ContentSummary) -> Files {
    let files = pack.extra.modpack_files().map(|files| &**files).unwrap_or_default();
    let (overrides, downloads): (Vec<_>, Vec<_>) = files.iter()
        .partition(|file| matches!(file.source, bridge::instance::ModpackFileSource::Builtin { .. }));
    downloads.into_iter().chain(overrides).filter_map(|file| {
        let key = key(&unpack_path(file)?);
        let id = if is_mod(&key) { file.summary.as_ref().and_then(|summary| summary.id.clone()) } else { None };
        Some((key, SyncedFile { sha1: hex::encode(file.hash), disabled: file.default_disabled, id }))
    }).collect()
}

/// A file in the instance
#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskFile {
    sha1: String,
    disabled: bool,
    /// Never replaced or removed, either because it's about the player or because other instances use it too
    keep: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    /// Files with changes by the player, in the way of a file from the pack
    back_up: Vec<String>,
    remove: Vec<String>,
    /// Whether the file will be disabled
    write: BTreeMap<String, bool>,
    /// Files that only get enabled or disabled
    toggle: BTreeMap<String, bool>,
}

/// Decides what has to be done to get from `base`, which was installed last, to `new`.
///
/// Changes of the player are kept as long as the pack doesn't change the same file. `own_mods` are the mods that never
/// came from the pack, with their ids.
fn plan_update(base: &Files, new: &Files, disk: &HashMap<String, DiskFile>, own_mods: &BTreeMap<String, Arc<str>>, keeps_own: impl Fn(&str) -> bool) -> Plan {
    let mut plan = Plan::default();
    let base_by_id = base.iter().filter_map(|(key, file)| Some((file.id.clone()?, key))).collect::<HashMap<_, _>>();

    // Whether a file was enabled or disabled by the player since it was installed
    let choice = |key: &str| {
        let on_disk = disk.get(key)?.disabled;
        (on_disk != base.get(key)?.disabled).then_some(on_disk)
    };

    for (key, file) in new {
        let installed = base.get(key);
        let Some(on_disk) = disk.get(key) else {
            // The player may have deleted it, which is fine until there is another version
            if installed.is_none_or(|installed| installed.sha1 != file.sha1 && !keeps_own(key)) {
                let previous = file.id.as_ref().and_then(|id| base_by_id.get(id));
                let disabled = previous.and_then(|previous| choice(previous)).unwrap_or(file.disabled);
                plan.write.insert(key.clone(), disabled);
            }
            continue;
        };
        if on_disk.keep || keeps_own(key) {
            continue;
        }

        let disabled = choice(key).unwrap_or(if installed.is_some() { file.disabled } else { on_disk.disabled });
        if on_disk.sha1 == file.sha1 {
            if on_disk.disabled != disabled {
                plan.toggle.insert(key.clone(), disabled);
            }
        } else if installed.is_some_and(|installed| installed.sha1 == file.sha1) {
            // Only the player changed it
        } else {
            if installed.is_none_or(|installed| installed.sha1 != on_disk.sha1) {
                plan.back_up.push(key.clone());
            }
            plan.write.insert(key.clone(), disabled);
        }
    }

    let new_names = new.keys().map(|key| key.to_lowercase()).collect::<HashSet<_>>();
    for (key, file) in base {
        let same_file = if cfg!(target_os = "linux") { new.contains_key(key) } else { new_names.contains(&key.to_lowercase()) };
        if same_file {
            continue;
        }
        let Some(on_disk) = disk.get(key) else { continue };
        if on_disk.keep || keeps_own(key) {
            continue;
        }
        if on_disk.sha1 == file.sha1 {
            plan.remove.push(key.clone());
        } else if file.id.as_ref().is_some_and(|id| new.iter().any(|(key, file)| file.id.as_ref() == Some(id) && plan.write.contains_key(key))) {
            plan.back_up.push(key.clone());
        }
    }

    // The game doesn't start with two versions of the same mod
    let written = new.iter().filter(|(key, _)| plan.write.contains_key(*key)).filter_map(|(_, file)| file.id.as_ref()).collect::<HashSet<_>>();
    plan.back_up.extend(own_mods.iter().filter(|(_, id)| written.contains(id)).map(|(key, _)| key.clone()));
    plan
}

fn scan_disk(directories: &InstanceContentDirectories, instance_root: &Path, keys: impl Iterator<Item = String>) -> Result<HashMap<String, DiskFile>, String> {
    let root = instance_root.canonicalize().map_err(|error| error.to_string())?;
    keys.collect::<Vec<_>>().into_par_iter().filter_map(|key| {
        for disabled in [false, true] {
            let path = directories.resolve(instance_path(&key, disabled)?);
            if !path.is_file() {
                continue;
            }
            let shared = path.parent().and_then(|parent| parent.canonicalize().ok()).is_none_or(|parent| !parent.starts_with(&root))
                || path.is_symlink();
            return Some(match crate::fs::get_sha1_hash(&path) {
                Ok(sha1) => Ok((key, DiskFile { sha1: hex::encode(sha1), disabled, keep: shared })),
                Err(error) => Err(format!("Unable to read {key}: {error}")),
            });
        }
        None
    }).collect()
}

/// Everything in the mods folder that isn't in one of the versions of the pack
fn find_own_mods(directories: &InstanceContentDirectories, known: &HashSet<String>) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(&directories.content_folders[ContentFolder::Mods]) else { return Vec::new() };
    entries.flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let key = format!("mods/{}", name.strip_suffix(".disabled").unwrap_or(&name));
        let is_new = key.ends_with(".jar") && !known.contains(&key.to_lowercase()) && entry.path().is_file();
        is_new.then(|| (key, entry.path()))
    }).collect()
}

fn unused_folder(path: PathBuf) -> PathBuf {
    let mut unused = path.clone();
    let mut number = 1;
    while unused.exists() {
        number += 1;
        unused = path.with_file_name(format!("{} ({number})", path.file_name().unwrap_or_default().to_string_lossy()));
    }
    unused
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Applied {
    written: usize,
    removed: usize,
    backed_up: usize,
}

/// Everything can be done again if it stops in the middle, since the state is only saved at the end
fn apply_plan(
    plan: &Plan,
    directories: &InstanceContentDirectories,
    disk: &HashMap<String, DiskFile>,
    sources: &HashMap<String, UnpackSource>,
    backup: &Path,
) -> Result<Applied, String> {
    let find = |key: &str| {
        let disabled = match disk.get(key) {
            Some(file) => file.disabled,
            None => !directories.resolve(instance_path(key, false)?).is_file(),
        };
        Some(directories.resolve(instance_path(key, disabled)?))
    };

    for key in &plan.back_up {
        let failed = |error: std::io::Error| format!("Unable to back up {key}: {error}");
        let Some(from) = find(key) else { continue };
        let to = backup.join(key);
        std::fs::create_dir_all(to.parent().unwrap_or(backup)).map_err(failed)?;
        crate::fs::rename_with_fallback_across_devices(&from, &to).map_err(failed)?;
    }
    for key in &plan.remove {
        let Some(path) = find(key) else { continue };
        crate::fs::remove_file_if_exists(&path).map_err(|error| format!("Unable to remove {key}: {error}"))?;
    }
    for (key, disabled) in &plan.toggle {
        let (Some(from), Some(to)) = (find(key), instance_path(key, *disabled)) else { continue };
        std::fs::rename(from, directories.resolve(to)).map_err(|error| format!("Unable to rename {key}: {error}"))?;
    }
    plan.write.iter().collect::<Vec<_>>().into_par_iter().try_for_each(|(key, disabled)| {
        let (Some(source), Some(path)) = (sources.get(key), instance_path(key, *disabled)) else {
            return Err(format!("{key} is missing in the modpack"));
        };
        write_unpacked(directories, &path, source).map_err(|error| format!("Unable to write {key}: {error}"))?;
        // Otherwise it would be there twice
        if let Some(file) = disk.get(key) && file.disabled != *disabled && let Some(old) = instance_path(key, file.disabled) {
            crate::fs::remove_file_if_exists(&directories.resolve(old)).map_err(|error| format!("Unable to replace {key}: {error}"))?;
        }
        Ok(())
    })?;

    Ok(Applied { written: plan.write.len(), removed: plan.remove.len(), backed_up: plan.back_up.len() })
}

/// The link and state for an instance that was just created from a pack
pub(crate) fn link_from_pack(pack: &Path) -> Option<UnluckyPackGithub> {
    crate::share::read_unlucky_pack(pack).inspect_err(|error| log::warn!("Unable to find out where {pack:?} is from: {error}")).ok()??.github
}

pub(crate) fn remember_installed(instance_root: &Path, github: &UnluckyPackGithub, pack: &ContentSummary) -> Result<(), String> {
    SyncState { repo: github.repo.clone(), commit: github.commit.clone(), files: files_in_pack(pack), published: None }.write(instance_root)
}

struct TempFolder(PathBuf);

impl Drop for TempFolder {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An instance that is about to be changed
struct Linked {
    link: GithubLink,
    root: Arc<Path>,
}

impl BackendState {
    async fn github(&self, token: Option<String>) -> Github {
        let token = match token {
            Some(token) => Some(token),
            None => self.stored_github_token().await,
        };
        // Private repositories are downloaded from another address, which doesn't get the token
        Github::new(self.http_client_provider.redirecting(), token)
    }

    pub(crate) async fn stored_github_token(&self) -> Option<String> {
        let storage = self.get_secret_storage(None).await?;
        storage.read_github_token().await.inspect_err(|error| log::warn!("Unable to read the GitHub token: {error}")).ok()?
    }

    pub(crate) async fn forget_github_token(&self) {
        let Some(storage) = self.get_secret_storage(None).await else { return };
        if let Err(error) = storage.delete_github_token().await {
            self.send.send_error(format!("Unable to remove the GitHub token: {error}"));
        }
    }

    fn github_temp_folder(&self) -> PathBuf {
        self.directories.temp_dir.join("github")
    }

    /// Download the pack to look at it. It's installed like any other file afterwards.
    pub(crate) async fn download_github_pack(&self, repo: &GithubRepo, modal_action: &ModalAction) -> Result<PathBuf, GithubError> {
        let previews = self.github_temp_folder().join("previews");
        for old in std::fs::read_dir(&previews).into_iter().flatten().flatten() {
            let age = old.metadata().and_then(|metadata| metadata.modified()).ok().and_then(|modified| modified.elapsed().ok());
            if age.is_some_and(|age| age > MAX_PREVIEW_AGE) {
                _ = std::fs::remove_file(old.path());
            }
        }

        let github = self.github(None).await;
        let head = github.head(repo).await?;
        let output = previews.join(format!("{}.mrpack", uuid::Uuid::new_v4()));
        let tracker = modal_action.push_tracker(format!("Downloading {repo}").into());
        let result = github.download(repo, &head, &output, &tracker).await;
        tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
        if result.is_err() {
            _ = std::fs::remove_file(&output);
        }
        result.map(|()| output)
    }

    fn linked_instance(&self, id: InstanceID) -> Result<Linked, GithubError> {
        let mut state = self.instance_state.write();
        let instance = state.instances.get_mut(id).ok_or("The instance doesn't exist anymore")?;
        if !instance.processes.is_empty() || !instance.closing_processes.is_empty() || instance.frozen_mods_folder {
            return Err(format!("{} is running. Close the game first", instance.name).into());
        }
        let link = instance.configuration.get().github.clone().ok_or("The instance isn't connected to GitHub")?;
        Ok(Linked { link, root: instance.root_path.clone() })
    }

    /// Install changes before the game starts. The game also starts without them, for example if there is no internet.
    pub(crate) async fn update_from_github_before_launch(self: &Arc<Self>, id: InstanceID, modal_action: &ModalAction) {
        // Another update of the instance could still be running, even if automatic updates are off
        let _guard = self.github_lock.lock().await;
        let Ok(Linked { link, root }) = self.linked_instance(id) else { return };
        if !link.auto_update {
            return;
        }
        // Without it the pack was never completely installed, or it's from another repository. That needs a decision by the user.
        let Some(state) = SyncState::read(&root).filter(|state| state.repo.is_same(&link.repo)) else { return };

        let tracker = modal_action.push_tracker("Checking for modpack updates".into());
        let github = self.github(None).await;
        let head = match tokio::time::timeout(CHECK_TIMEOUT, github.head(&link.repo)).await {
            Ok(Ok(head)) => head,
            Ok(Err(error)) => {
                log::warn!("Unable to check {} for updates: {error}", link.repo);
                tracker.set_finished(ProgressTrackerFinishType::Error);
                return;
            },
            Err(_) => {
                log::warn!("Checking {} for updates took too long", link.repo);
                tracker.set_finished(ProgressTrackerFinishType::Error);
                return;
            },
        };
        tracker.set_finished(ProgressTrackerFinishType::Normal);
        if state.commit.as_deref() == Some(&*head.commit) {
            return;
        }

        if let Err(error) = self.install_github_update(id, &github, &link.repo, &head, &root, modal_action).await
            && !matches!(error, GithubError::Cancelled)
        {
            self.send.send_warning(format!("The modpack couldn't be updated, so the game starts with the installed version. {error}"));
        }
    }

    pub(crate) async fn update_from_github(self: &Arc<Self>, id: InstanceID, modal_action: &ModalAction) -> Result<(), GithubError> {
        let _guard = self.github_lock.lock().await;
        if self.instance_state.read().instances.get(id).is_some_and(|instance| instance.launch_keepalive.as_ref().is_some_and(|launch| launch.is_alive())) {
            return Err("The instance is starting. Close the game first".into());
        }
        let Linked { link, root } = self.linked_instance(id)?;
        let github = self.github(None).await;
        let head = github.head(&link.repo).await?;

        let state = SyncState::read(&root).filter(|state| state.repo.is_same(&link.repo));
        if state.is_some_and(|state| state.commit.as_deref() == Some(&*head.commit)) {
            self.send.send_success("The modpack is up to date");
            return Ok(());
        }
        self.install_github_update(id, &github, &link.repo, &head, &root, modal_action).await
    }

    async fn install_github_update(
        self: &Arc<Self>,
        id: InstanceID,
        github: &Github,
        repo: &GithubRepo,
        head: &Head,
        root: &Arc<Path>,
        modal_action: &ModalAction,
    ) -> Result<(), GithubError> {
        let temp = TempFolder(self.github_temp_folder().join(uuid::Uuid::new_v4().to_string()));
        let file = temp.0.join("pack.mrpack");
        let tracker = modal_action.push_tracker(format!("Downloading {repo}").into());
        let download = tokio::select! {
            result = github.download(repo, head, &file, &tracker) => result,
            _ = modal_action.request_cancel.cancelled() => Err(GithubError::Cancelled),
        };
        tracker.set_finished(ProgressTrackerFinishType::from_err(download.is_err()));
        download?;

        // Read before downloading any mods, a newer format could need something else
        let checked = file.clone();
        tokio::task::spawn_blocking(move || crate::share::read_unlucky_pack(&checked)).await.map_err(|error| error.to_string())??;

        let install = ContentInstall {
            target: InstallTarget::Library,
            loader: Loader::Vanilla,
            minecraft_version: Default::default(),
            files: Arc::from([]),
        };
        let install_file = ContentInstallFile {
            replace_old: None,
            path: ContentInstallPath::automatic(),
            download: ContentDownload::File { path: file },
            content_source: ContentSource::Manual,
            reason: ContentInstallReason::Standalone,
        };
        let pack = tokio::select! {
            result = self.install_into_content_library(&install, modal_action, &install_file, None, false) =>
                result.map_err(|error| error.to_string())?.mod_summary,
            _ = modal_action.request_cancel.cancelled() => return Err(GithubError::Cancelled),
        };
        let requirements = pack_requirements(&pack).map_err(|error| error.to_string())?;

        let library = self.directories.content_library_dir.clone();
        let unpack = {
            let pack = pack.clone();
            tokio::task::spawn_blocking(move || plan_unpack(&pack.extra, &library)).await.map_err(|error| error.to_string())?
        };
        if !unpack.missing.is_empty() {
            return Err(format!("{} file(s) of the modpack couldn't be downloaded: {}", unpack.missing.len(),
                unpack.missing.iter().take(5).map(String::as_str).collect::<Vec<_>>().join(", ")).into());
        }
        if modal_action.has_requested_cancel() {
            return Err(GithubError::Cancelled);
        }

        let new = files_in_pack(&pack);
        if new.keys().any(|key| is_mod_config(key)) {
            self.stop_sharing_mod_configs(id).await;
        }
        let loader_version = self.preferred_loader_version(&requirements).await;

        let directories = {
            let state = self.instance_state.read();
            state.instances.get(id).ok_or("The instance doesn't exist anymore")?.get_active_content_directories()
        };
        let tracker = modal_action.push_tracker("Updating the modpack".into());
        let backup = unused_folder(root.join(BACKUP_FOLDER_NAME).join(chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()));
        let result = {
            let (backend, root, directories, backup) = (self.clone(), root.clone(), directories.clone(), backup.clone());
            let state = SyncState { repo: repo.clone(), commit: Some(head.commit.as_str().into()), files: new, published: last_published(&root) };
            let sources = unpack.files.into_iter().map(|(path, source)| (key(&path), source)).collect::<HashMap<_, _>>();
            tokio::task::spawn_blocking(move || backend.apply_github_update(&root, &directories, state, &sources, &backup)).await
                .map_err(|error| error.to_string())
        };
        tracker.set_finished(ProgressTrackerFinishType::from_err(!matches!(result, Ok(Ok(_)))));

        let applied = {
            let mut state = self.instance_state.write();
            let instance = state.instances.get_mut(id).ok_or("The instance doesn't exist anymore")?;
            // Some files could have been changed even if it failed
            for folder in [ContentFolder::Mods, ContentFolder::ResourcePacks, ContentFolder::Shaders] {
                instance.mark_content_dirty(self, folder, FolderChanges::all_dirty(), true);
            }
            let (applied, written) = result??;
            instance.configuration.modify(|configuration| {
                configuration.minecraft_version = requirements.minecraft_version;
                configuration.loader = requirements.loader;
                configuration.preferred_loader_version = loader_version;
            });
            self.send.send(instance.create_modify_message());
            (applied, written)
        };
        let (applied, written) = applied;

        let records = unpacked_content(&pack.extra, &directories).into_iter().filter(|file| {
            file.path.file_name().and_then(|name| name.to_str())
                .is_some_and(|name| written.contains(name.strip_suffix(".disabled").unwrap_or(name)))
        }).collect();
        self.record_installed_files(root.clone(), records, requirements.loader, requirements.minecraft_version).await;

        self.report_failed_files("from the modpack aren't mods, resource packs or shaders and were skipped", &unpack.skipped);
        self.send.send_success(format!("The modpack was updated: {} file(s) changed, {} removed", applied.written, applied.removed));
        if applied.backed_up > 0 {
            self.send.send_warning(format!("The update replaced {} file(s) that you had changed. Your versions are in {}", applied.backed_up, backup.display()));
        }
        self.send.send(MessageToFrontend::Refresh);
        Ok(())
    }

    /// Also returns the names of the files that were written
    fn apply_github_update(
        &self,
        root: &Path,
        directories: &InstanceContentDirectories,
        state: SyncState,
        sources: &HashMap<String, UnpackSource>,
        backup: &Path,
    ) -> Result<(Applied, HashSet<String>), String> {
        let base = SyncState::read(root).map(|state| state.files).unwrap_or_default();
        let known = base.keys().chain(state.files.keys()).cloned().collect::<HashSet<_>>();
        let known_names = known.iter().map(|key| key.to_lowercase()).collect::<HashSet<_>>();
        let own_mods = find_own_mods(directories, &known_names).into_iter()
            .filter_map(|(key, path)| Some((key, crate::mod_metadata::ModMetadataManager::get_path(&self.mod_metadata_manager, &path).id.clone()?)))
            .collect();
        let disk = scan_disk(directories, root, known.into_iter())?;

        let plan = plan_update(&base, &state.files, &disk, &own_mods, |key| PERSONAL_FILES.contains(&key) || crate::share::keeps_own_file(self, key));
        log::info!("Updating {root:?} from {}: {plan:?}", state.repo);
        let applied = apply_plan(&plan, directories, &disk, sources, backup)?;
        state.write(root)?;
        let written = plan.write.keys().map(|key| key.rsplit('/').next().unwrap_or(key).to_owned()).collect();
        Ok((applied, written))
    }

    pub(crate) async fn publish_to_github(
        self: &Arc<Self>,
        id: InstanceID,
        repo: &GithubRepo,
        token: Option<SecretText>,
        request: &ShareRequest,
        modal_action: &ModalAction,
    ) -> Result<Published, GithubError> {
        let _guard = self.github_lock.lock().await;
        let root = self.instance_state.read().instances.get(id).ok_or("The instance doesn't exist anymore")?.root_path.clone();

        let new_token = token.map(|token| token.reveal().trim().to_owned()).filter(|token| !token.is_empty());
        let token = match new_token.clone() {
            Some(token) => token,
            None => self.stored_github_token().await.ok_or("Enter a GitHub token first")?,
        };
        let github = self.github(Some(token)).await;
        let branch = github.writable_branch(repo).await?;
        if let Some(token) = new_token {
            let storage = self.get_secret_storage(None).await.ok_or("The token can't be stored on this computer")?;
            storage.write_github_token(&token).await.map_err(|error| format!("Unable to store the token: {error}"))?;
        }

        let temp = TempFolder(self.github_temp_folder().join(uuid::Uuid::new_v4().to_string()));
        let file = temp.0.join("pack.mrpack");
        crate::share::write_pack(self, id, request, &file, modal_action).await?;
        let (files, pack) = {
            let (manager, repo, file) = (self.mod_metadata_manager.clone(), repo.clone(), file.clone());
            tokio::task::spawn_blocking(move || Ok::<_, GithubError>((read_pack_files(&file, &repo)?, manager.get_path(&file)))).await
                .map_err(|error| error.to_string())??
        };

        let known = SyncState::read(&root).filter(|state| state.repo.is_same(repo)).and_then(|state| state.commit);
        let message = if request.version.trim().is_empty() { "Update the modpack".to_owned() } else { format!("Version {}", request.version.trim()) };
        let published = github.publish(repo, &branch, &files, known.as_deref(), &message, modal_action).await?;

        SyncState { repo: repo.clone(), commit: Some(published.commit.as_str().into()), files: files_in_pack(&pack), published: Some(published_pack(request)) }.write(&root)?;
        if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
            instance.configuration.modify(|configuration| {
                // This is where the changes are made, so they shouldn't be replaced without asking
                let auto_update = configuration.github.as_ref().is_some_and(|link| link.auto_update && link.repo.is_same(repo));
                configuration.github = Some(GithubLink { repo: repo.clone(), auto_update });
            });
            self.send.send(instance.create_modify_message());
        }
        Ok(published)
    }
}

#[cfg(test)]
#[path = "github_sync_tests.rs"]
mod tests;
