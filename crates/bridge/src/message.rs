use std::{
    collections::BTreeMap, ffi::OsString, path::{Path, PathBuf}, sync::{Arc, atomic::AtomicU8}, time::SystemTime
};

use schema::{
    backend_config::{BackendConfig, ProxyConfig}, github::GithubRepo, instance::{
        GithubLink, InstanceConfiguration, InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration,
        InstanceLinuxWrapperConfiguration, InstanceMemoryConfiguration, InstanceSystemLibrariesConfiguration, InstanceWrapperCommandConfiguration, UpdateChannel,
    }, hosting::{HostingAccount, HostingError, HostingEvent, HostingMethod, ModSide}, loader::Loader, minecraft_profile::{MinecraftProfileCape, SkinVariant}, unlucky_plugins::UnluckyPlugin, unlucky_update::{UpdateCheckResult, UpdatePrompt}, quickplay::QuickplayPreset, unique_bytes::UniqueBytes
};
use ustr::Ustr;
use uuid::Uuid;

use crate::{
    root_move::{RootMoveError, RootMovePlan},
    account::Account, game_output::GameOutputLogLevel, import::{ImportFromOtherLauncherJob, OtherLauncher}, install::ContentInstall, instance::{
        ContentFolder, InstanceContentID, InstanceContentSummary, InstanceID, InstancePlaytime, InstanceServerSummary, InstanceStatus, InstanceWorldSummary
    }, manual_download::{ManualCurseforgeDownloadRequest}, meta::{MetadataRequest, MetadataResult}, modal_action::ModalAction, notify_signal::KeepAliveNotifySignalHandle, port::{PortPlan, PortRequest}, share::{PackPreview, SharePreview, ShareRequest}, storage::{StorageCleanResult, StorageReport},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Zip,
    Modrinth,
    Curseforge,
}

#[derive(Debug, Clone)]
pub struct ExportModrinthOptions {
    pub name: Arc<str>,
    pub version: Arc<str>,
    pub summary: Option<Arc<str>>,
}

#[derive(Debug, Clone)]
pub struct ExportCurseforgeOptions {
    pub name: Arc<str>,
    pub version: Arc<str>,
    pub author: Option<Arc<str>>,
    pub recommended_ram: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub include_saves: bool,
    pub include_mods: bool,
    pub include_resourcepacks: bool,
    pub include_shaders: bool,
    pub include_configs: bool,
    pub include_screenshots: bool,
    pub include_backups: bool,
    pub include_logs: bool,
    pub include_cache: bool,
    pub include_synced: bool,
    pub modrinth: ExportModrinthOptions,
    pub curseforge: ExportCurseforgeOptions,
}

pub enum MessageToBackend {
    RequestMetadata {
        request: MetadataRequest,
        force_reload: bool,
    },
    CreateInstance {
        name: Ustr,
        version: Ustr,
        loader: Loader,
        icon: Option<EmbeddedOrRaw>,
        is_modpack: bool,
    },
    DeleteInstance {
        id: InstanceID,
    },
    DuplicateInstance {
        id: InstanceID,
        name: Ustr,
        modal_action: ModalAction,
    },
    ExportInstance {
        id: InstanceID,
        format: ExportFormat,
        options: ExportOptions,
        output: PathBuf,
        modal_action: ModalAction,
    },
    RenameInstance {
        id: InstanceID,
        name: Ustr,
    },
    SetInstanceMinecraftVersion {
        id: InstanceID,
        version: Ustr
    },
    SetInstanceLoader {
        id: InstanceID,
        loader: Loader
    },
    SetInstanceUpdateChannel {
        id: InstanceID,
        update_channel: UpdateChannel,
    },
    SetInstancePreferredAccount {
    	id: InstanceID,
     	account: Option<Uuid>,
    },
    SetInstancePreferredLoaderVersion {
        id: InstanceID,
        loader_version: Option<&'static str>
    },
    SetInstanceDisableFileSyncing {
        id: InstanceID,
        disable_file_syncing: bool,
    },
    SetInstanceBackUpWorlds {
        id: InstanceID,
        back_up_worlds: bool,
    },
    SetInstanceSandboxing {
        id: InstanceID,
        sandbox: bool,
    },
    SetInstanceIsModpack {
        id: InstanceID,
        is_modpack: bool,
    },
    SetInstanceMemory {
        id: InstanceID,
        memory: InstanceMemoryConfiguration,
    },
    SetInstanceWrapperCommand {
        id: InstanceID,
        wrapper_command: InstanceWrapperCommandConfiguration,
    },
    SetInstanceJvmFlags {
        id: InstanceID,
        jvm_flags: InstanceJvmFlagsConfiguration,
    },
    SetInstanceJvmBinary {
        id: InstanceID,
        jvm_binary: InstanceJvmBinaryConfiguration,
    },
    SetInstanceLinuxWrapper {
        id: InstanceID,
        linux_wrapper: InstanceLinuxWrapperConfiguration,
    },
    SetInstanceSystemLibraries {
        id: InstanceID,
        system_libraries: InstanceSystemLibrariesConfiguration,
    },
    SetInstanceIcon {
        id: InstanceID,
        icon: Option<EmbeddedOrRaw>,
    },
    KillInstance {
        id: InstanceID,
    },
    StartInstanceByName {
        name: String,
        quick_play: Option<QuickPlayLaunch>
    },
    StartInstance {
        id: InstanceID,
        quick_play: Option<QuickPlayLaunch>,
        live_game_output: Option<tokio::sync::oneshot::Sender<tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>>>,
        modal_action: ModalAction,
    },
    StartQuickplayInstance {
        preset: QuickplayPreset,
        minecraft_version: Ustr,
        quick_play: Option<QuickPlayLaunch>,
        live_game_output: Option<tokio::sync::oneshot::Sender<tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>>>,
        modal_action: ModalAction,
    },
    RequestLoadWorlds {
        id: InstanceID,
    },
    RequestLoadServers {
        id: InstanceID,
    },
    ReorderServers {
        id: InstanceID,
        from_index: usize,
        to_index: usize,
    },
    RequestLoadContentFolder {
        id: InstanceID,
        content_folder: ContentFolder,
    },
    SetContentEnabled {
        id: InstanceID,
        content_ids: Vec<InstanceContentID>,
        enabled: bool,
    },
    SetContentChildEnabled {
        id: InstanceID,
        content_id: InstanceContentID,
        child_id: Option<Arc<str>>,
        child_name: Option<Arc<str>>,
        child_filename: Arc<str>,
        disabled_default: bool,
        enabled: bool,
    },
    DownloadContentChildren {
        id: InstanceID,
        content_id: InstanceContentID,
        modal_action: ModalAction,
    },
    DeleteContent {
        id: InstanceID,
        content_ids: Vec<InstanceContentID>,
    },
    InstallContent {
        content: ContentInstall,
        modal_action: ModalAction,
    },
    CreateInstanceFromFile {
        file: PathBuf,
        modal_action: ModalAction,
    },
    /// Find out what of an instance can be shared
    PreviewShare {
        id: InstanceID,
        channel: tokio::sync::oneshot::Sender<Result<SharePreview, Arc<str>>>,
        modal_action: ModalAction,
    },
    /// Write a pack file with the selected parts of an instance
    ShareInstance {
        id: InstanceID,
        request: ShareRequest,
        output: PathBuf,
        modal_action: ModalAction,
    },
    /// Download the modpack in a GitHub repository, to look at before it's installed like any other pack file
    DownloadGithubPack {
        repo: GithubRepo,
        channel: tokio::sync::oneshot::Sender<Result<PathBuf, Arc<str>>>,
        modal_action: ModalAction,
    },
    /// Change where updates of an instance come from. Nothing is installed until it's updated.
    SetInstanceGithub {
        id: InstanceID,
        github: Option<GithubLink>,
    },
    UpdateFromGithub {
        id: InstanceID,
        modal_action: ModalAction,
    },
    PublishToGithub {
        id: InstanceID,
        repo: GithubRepo,
        /// Replaces the stored token once GitHub has accepted it
        token: Option<SecretText>,
        request: ShareRequest,
        modal_action: ModalAction,
    },
    HasGithubToken {
        channel: tokio::sync::oneshot::Sender<bool>,
    },
    ForgetGithubToken,
    /// Find out what a modpack file contains without installing it
    PreviewPack {
        file: PathBuf,
        channel: tokio::sync::oneshot::Sender<Result<PackPreview, Arc<str>>>,
    },
    DownloadAllMetadata,
    UpdateCheck {
        instance: InstanceID,
        modal_action: ModalAction
    },
    UpdateContent {
        instance: InstanceID,
        content_ids: Vec<InstanceContentID>,
        modal_action: ModalAction,
    },
    UnzipModpack {
        id: InstanceID,
        content_id: InstanceContentID,
        modal_action: ModalAction,
    },
    Sleep5s,
    ReadLog {
        path: Arc<Path>,
        send: tokio::sync::mpsc::Sender<Arc<str>>
    },
    GetLogFiles {
        instance: InstanceID,
        channel: tokio::sync::oneshot::Sender<LogFiles>,
    },
    GetImportFromOtherLauncherJob {
        channel: tokio::sync::oneshot::Sender<Option<ImportFromOtherLauncherJob>>,
        launcher: OtherLauncher,
        path: Arc<Path>,
    },
    GetSyncState {
        channel: tokio::sync::oneshot::Sender<SyncState>,
    },
    GetBackendConfiguration {
        channel: tokio::sync::oneshot::Sender<BackendConfig>,
    },
    SetLaunchDefaults {
        memory: Option<InstanceMemoryConfiguration>,
        jvm_flags: Option<InstanceJvmFlagsConfiguration>,
        jvm_binary: Option<InstanceJvmBinaryConfiguration>,
    },
    SetSyncing {
        target: Arc<str>,
        is_file: bool,
        value: bool,
        /// Dropped once the change was made or has failed
        done: tokio::sync::oneshot::Sender<()>,
    },
    /// Find out which content is available for another version, without changing anything
    PlanInstancePort {
        id: InstanceID,
        minecraft_version: Ustr,
        loader: Loader,
        channel: tokio::sync::oneshot::Sender<Result<PortPlan, SyncFailure>>,
        modal_action: ModalAction,
    },
    /// Copy the instance and bring the copy to another version. The original isn't changed.
    PortInstance {
        id: InstanceID,
        request: PortRequest,
        modal_action: ModalAction,
    },
    GetWorldBackups {
        id: InstanceID,
        channel: tokio::sync::oneshot::Sender<Result<WorldBackups, SyncFailure>>,
    },
    CreateWorldBackups {
        id: InstanceID,
        /// The folder of one world, or all of them
        world: Option<Arc<str>>,
        reason: WorldBackupReason,
        /// How many backups were made
        channel: tokio::sync::oneshot::Sender<Result<usize, SyncFailure>>,
    },
    RestoreWorldBackup {
        id: InstanceID,
        world: Arc<str>,
        backup: Arc<str>,
        /// Restore it next to the current world instead of replacing it
        as_copy: bool,
        /// The folder of the restored world
        channel: tokio::sync::oneshot::Sender<Result<Arc<str>, SyncFailure>>,
    },
    DeleteWorldBackup {
        id: InstanceID,
        world: Arc<str>,
        backup: Arc<str>,
        channel: tokio::sync::oneshot::Sender<Result<(), SyncFailure>>,
    },
    GetSyncBackups {
        channel: tokio::sync::oneshot::Sender<SyncBackups>,
    },
    CreateSyncBackup {
        channel: tokio::sync::oneshot::Sender<Result<(), SyncFailure>>,
    },
    RestoreSyncBackup {
        id: Arc<str>,
        scopes: Vec<SyncBackupScope>,
        channel: tokio::sync::oneshot::Sender<Result<SyncRestoreResult, SyncFailure>>,
    },
    DeleteSyncBackup {
        id: Arc<str>,
        channel: tokio::sync::oneshot::Sender<Result<(), SyncFailure>>,
    },
    /// Measure the folders of the launcher and look for files that nothing uses, without changing anything
    ScanStorage {
        channel: tokio::sync::oneshot::Sender<Result<StorageReport, SyncFailure>>,
    },
    /// Remove files from the content library, if they are still unused
    CleanStorage {
        files: Vec<Arc<str>>,
        channel: tokio::sync::oneshot::Sender<Result<StorageCleanResult, SyncFailure>>,
    },
    /// Look for problems in the synced files, without changing anything
    ScanSync {
        channel: tokio::sync::oneshot::Sender<Vec<SyncIssue>>,
    },
    RepairSync {
        issues: Vec<SyncIssue>,
        channel: tokio::sync::oneshot::Sender<Result<SyncRepairResult, SyncFailure>>,
    },
    CleanupOldLogFiles {
        instance: InstanceID,
    },
    UploadLogFile {
        path: Arc<Path>,
        modal_action: ModalAction,
    },
    AddNewAccount {
        modal_action: ModalAction,
    },
    AddOfflineAccount {
        name: Arc<str>,
        uuid: Uuid
    },
    SelectAccount {
        uuid: Uuid,
    },
    DeleteAccount {
        uuid: Uuid,
    },
    ReorderAccounts {
        from_index: usize,
        delta: isize,
    },
    SetProxyConfiguration {
        config: ProxyConfig,
    },
    SetProxyPassword {
        password: String,
    },
    CreateInstanceShortcut {
        id: InstanceID,
        path: PathBuf
    },
    RelocateInstance {
        id: InstanceID,
        path: PathBuf
    },
    CheckForUpdates {
        channel: tokio::sync::oneshot::Sender<UpdateCheckResult>,
    },
    InstallUpdate {
        update: UpdatePrompt,
        modal_action: ModalAction,
    },
    ImportFromOtherLauncher {
        launcher: OtherLauncher,
        import_job: ImportFromOtherLauncherJob,
        modal_action: ModalAction,
    },
    GetAccountSkin {
        account: Uuid,
        result: tokio::sync::oneshot::Sender<AccountSkinResult>
    },
    SetAccountSkin {
        account: Uuid,
        skin: UniqueBytes,
        variant: SkinVariant,
    },
    GetAccountCapes {
        account: Uuid,
        result: tokio::sync::oneshot::Sender<AccountCapesResult>,
    },
    SetAccountCape {
        account: Uuid,
        cape: Option<Uuid>,
    },
    RequestSkinLibrary,
    RemoveFromSkinLibrary {
        skin: UniqueBytes,
    },
    AddToSkinLibrary {
        source: UrlOrFile,
    },
    CopyPlayerSkin {
        username: Arc<str>,
    },
    Login {
        account: Uuid,
        modal_action: ModalAction,
    },
    Quit,
    MoveInstanceToGroup {
        instance_id: InstanceID,
        group: Arc<str>
    },
    /// Check if the launcher's root folder can be moved to the folder the user picked
    PrepareRootMove {
        path: std::path::PathBuf,
        channel: tokio::sync::oneshot::Sender<Result<RootMovePlan, RootMoveError>>,
    },
    /// Write the move down. It happens after a restart, so the frontend has to quit if this worked
    RequestRootMove {
        plan: RootMovePlan,
        channel: tokio::sync::oneshot::Sender<Result<(), RootMoveError>>,
    },
    /// Use the saved sign-in to Unlucky Hosting. The answer comes as `MessageToFrontend::Hosting`
    HostingConnect,
    HostingSignIn {
        address: Arc<str>,
        name: Arc<str>,
        password: SecretText,
        channel: tokio::sync::oneshot::Sender<Result<(), HostingError>>,
    },
    HostingSignOut,
    HostingCall {
        method: HostingMethod,
        /// After `/api/v1`, with the query
        path: Arc<str>,
        /// JSON
        body: Option<String>,
        channel: tokio::sync::oneshot::Sender<Result<Vec<u8>, HostingError>>,
    },
    HostingUpload {
        method: HostingMethod,
        path: Arc<str>,
        file: PathBuf,
        channel: tokio::sync::oneshot::Sender<Result<Vec<u8>, HostingError>>,
    },
    HostingDownload {
        path: Arc<str>,
        to: PathBuf,
        channel: tokio::sync::oneshot::Sender<Result<(), HostingError>>,
    },
    /// Download one of our plugins from GitHub and put it on a server
    HostingAddPlugin {
        server: Arc<str>,
        plugin: UnluckyPlugin,
        minecraft_version: Arc<str>,
        overwrite: bool,
        channel: tokio::sync::oneshot::Sender<Result<(), HostingError>>,
    },
    /// The hosting sends the console of one server at a time
    HostingWatchConsole {
        server: Option<Arc<str>>,
    },
    HostingGetAccount {
        channel: tokio::sync::oneshot::Sender<HostingAccount>,
    },
    /// Remember which instance is used to play on a server
    HostingRememberInstance {
        server: Arc<str>,
        instance: Option<Arc<str>>,
        played: bool,
        /// Files that came from the server. None keeps what is saved.
        mods: Option<Vec<Arc<str>>>,
    },
    /// Which of these mods belong on a server. One answer for every file, in the same order.
    /// No path means that the file isn't on this computer yet.
    HostingSortMods {
        files: Vec<HostingModFile>,
        channel: tokio::sync::oneshot::Sender<Vec<(Option<PathBuf>, ModSide)>>,
    },
}

/// Where a mod of an instance lies
#[derive(Debug, Clone)]
pub enum HostingModFile {
    Path(PathBuf),
    /// Downloaded for a modpack
    Library { hash: [u8; 20], extension: Option<Arc<str>> },
    /// Packed inside of a modpack
    Bytes { hash: [u8; 20], extension: Option<Arc<str>>, bytes: Arc<[u8]> },
}

/// Text that never gets into a log
pub struct SecretText(String);

impl SecretText {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Debug)]
pub enum MessageToFrontend {
    Hosting(HostingEvent),
    InstanceAdded {
        id: InstanceID,
        name: Ustr,
        icon: Option<UniqueBytes>,
        root_path: Arc<Path>,
        dot_minecraft_folder: Arc<Path>,
        configuration: InstanceConfiguration,
        playtime: InstancePlaytime,
        worlds_state: BridgeDataLoadState,
        servers_state: BridgeDataLoadState,
        content_states: enum_map::EnumMap<ContentFolder, BridgeDataLoadState>,
    },
    InstanceRemoved {
        id: InstanceID,
    },
    InstanceModified {
        id: InstanceID,
        name: Ustr,
        icon: Option<UniqueBytes>,
        root_path: Arc<Path>,
        dot_minecraft_folder: Arc<Path>,
        configuration: InstanceConfiguration,
        playtime: InstancePlaytime,
        status: InstanceStatus,
    },
    InstancePlaytimeUpdated {
        id: InstanceID,
        playtime: InstancePlaytime,
    },
    /// The game exited on its own with a failure exit code.
    InstanceCrashed {
        id: InstanceID,
        exit_code: Option<i32>,
        /// Short human readable cause taken from the newest crash report, if any.
        reason: Option<Arc<str>>,
        crash_report: Option<Arc<Path>>,
    },
    InstanceWorldsUpdated {
        id: InstanceID,
        worlds: Arc<[InstanceWorldSummary]>,
    },
    InstanceServersUpdated {
        id: InstanceID,
        servers: Arc<[InstanceServerSummary]>,
    },
    InstanceContentUpdated {
        id: InstanceID,
        content_folder: ContentFolder,
        content: Arc<[InstanceContentSummary]>,
    },
    AddNotification {
        notification_type: BridgeNotificationType,
        message: Arc<str>,
    },
    AccountsUpdated {
        accounts: Arc<[Account]>,
        selected_account: Option<Uuid>,
        owns_minecraft: bool,
    },
    Refresh,
    Quit,
    CloseModal,
    MoveInstanceToTop {
        id: InstanceID,
    },
    MetadataResult {
        request: MetadataRequest,
        result: Result<MetadataResult, Arc<str>>,
        keep_alive_handle: Option<KeepAliveNotifySignalHandle>,
    },
    SkinLibraryUpdated {
        skin_library: SkinLibrary,
    },
    UpdateAvailable {
        update: UpdatePrompt,
        /// The user asked for the check, so show the update right away
        open_prompt: bool,
    },
    /// The new version is downloaded, it replaces this one once the launcher quits
    UpdateInstalled {
        /// Creating this file before quitting starts the new version afterwards. None where that is not supported.
        restart_marker: Option<Arc<Path>>,
    },
    OpenOrFocusMainWindow,
    ManualCurseforgeDownloadsRequired {
        request: ManualCurseforgeDownloadRequest,
    },
}

#[derive(Debug, Default)]
pub struct LogFiles {
    pub paths: Vec<Arc<Path>>,
    pub total_gzipped_size: usize,
}

#[derive(Debug)]
pub struct SyncTargetState {
    pub enabled: bool,
    pub is_file: bool,
    pub sync_count: usize,
    pub cannot_sync_count: usize,
    pub cannot_sync_instances: Vec<Arc<str>>,
    /// How many instances could sync it. Modpacks keep their own mod settings and aren't counted for those
    pub total_count: usize,
}

#[derive(Debug)]
pub struct SyncState {
    pub sync_folder: Arc<Path>,
    pub targets: BTreeMap<Arc<str>, SyncTargetState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldBackupReason {
    Manual,
    BeforePlaying,
    BeforeVersionChange,
    BeforeRestore,
}

#[derive(Clone, Debug)]
pub struct WorldBackup {
    pub id: Arc<str>,
    pub created: SystemTime,
    pub reason: WorldBackupReason,
    pub minecraft_version: Arc<str>,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct WorldBackupWorld {
    pub folder: Arc<str>,
    pub title: Arc<str>,
    /// Whether the world is still there
    pub exists: bool,
    /// Newest first
    pub backups: Vec<WorldBackup>,
}

#[derive(Clone, Debug)]
pub struct WorldBackups {
    pub folder: Arc<Path>,
    pub worlds: Vec<WorldBackupWorld>,
    /// Backups that are there, but are damaged
    pub unreadable: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncBackupReason {
    Manual,
    BeforeLaunch,
    BeforeChange,
    BeforeRestore,
    BeforeRepair,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SyncBackupScope {
    /// The files that all instances share
    Shared,
    /// The own files of an instance, by the name of its folder
    Instance(Arc<str>),
}

#[derive(Clone, Debug)]
pub struct SyncBackupGroup {
    pub scope: SyncBackupScope,
    /// The name of the instance, empty for the shared files
    pub name: Arc<str>,
    pub file_count: usize,
    /// Whether there is still a place to restore this to
    pub exists: bool,
}

#[derive(Clone, Debug)]
pub struct SyncBackup {
    pub id: Arc<str>,
    pub created: SystemTime,
    pub reason: SyncBackupReason,
    /// The instance that was launched, if that was the reason
    pub instance: Option<Arc<str>>,
    pub size: u64,
    pub groups: Vec<SyncBackupGroup>,
    /// Files that were too large or couldn't be read
    pub skipped: usize,
}

#[derive(Clone, Debug)]
pub struct SyncBackups {
    pub folder: Arc<Path>,
    /// Newest first
    pub backups: Vec<SyncBackup>,
    /// Backups that are there, but are damaged
    pub unreadable: usize,
}

#[derive(Clone, Debug)]
pub enum SyncFailure {
    /// This instance is running, so its files can't be replaced
    Running(Arc<str>),
    Other(Arc<str>),
}

#[derive(Clone, Debug)]
pub struct SyncRestoreResult {
    pub restored: usize,
    /// Files that couldn't be restored, or have no place to go anymore
    pub skipped: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncIssueKind {
    /// The shared folder is missing or empty, though it used to have something in it
    SharedFolderLost { backup: Option<SystemTime> },
    /// The folder of an instance is a link to a place that doesn't exist
    BrokenLink,
    /// The instance has its own folder, so it isn't synced
    OwnFolder,
    DamagedFile { fix: SyncFileFix },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncFileFix {
    Backup(SystemTime),
    OtherInstance(Arc<str>),
    /// There is no good copy, so it is renamed and the game creates a new one
    SetAside,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncIssue {
    pub kind: SyncIssueKind,
    /// What is affected, relative to the .minecraft folder
    pub target: Arc<str>,
    /// The folder and the name of the instance, none for the shared files
    pub instance: Option<(Arc<str>, Arc<str>)>,
}

#[derive(Clone, Debug, Default)]
pub struct SyncRepairResult {
    pub repaired: usize,
    pub failed: usize,
    /// Folders with the files that an instance had in addition to the shared ones
    pub kept: Vec<Arc<Path>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeNotificationType {
    Success,
    Info,
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct BridgeDataLoadState(Arc<AtomicU8>);

impl Default for BridgeDataLoadState {
    fn default() -> Self {
        Self(Arc::new(AtomicU8::new(BridgeDataLoadState::UNLOADED)))
    }
}

impl BridgeDataLoadState {
    const LOADING: u8 = 1;
    const OBSERVED: u8 = 2;
    const DIRTY: u8 = 4;
    const UNLOADED: u8 = !Self::LOADING;

    pub fn should_load(&self) -> bool {
        // Must be observed and dirty, but not loading
        let value = self.0.load(std::sync::atomic::Ordering::Acquire);
        (value == Self::OBSERVED | Self::DIRTY) || (value == Self::UNLOADED)
    }

    pub fn is_not_unloaded(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) != Self::UNLOADED
    }

    pub fn set_observed(&self) {
        self.0.fetch_or(Self::OBSERVED, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn set_dirty(&self) {
        self.0.fetch_or(Self::DIRTY, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn load_started(&self) {
        self.0.store(Self::LOADING, std::sync::atomic::Ordering::Release);
    }

    pub fn load_finished(&self) {
        self.0.fetch_and(!Self::LOADING, std::sync::atomic::Ordering::AcqRel);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickPlayLaunch {
    Singleplayer(OsString),
    Multiplayer(OsString),
    Realms(OsString),
}

#[derive(Debug, Clone)]
pub enum EmbeddedOrRaw {
    Embedded(Arc<str>),
    Raw(UniqueBytes),
}

#[derive(Debug, Clone)]
pub enum AccountSkinResult {
    Success {
        skin: Option<UniqueBytes>,
        variant: SkinVariant,
    },
    NeedsLogin,
    UnableToLoadSkin,
}

#[derive(Debug, Clone)]
pub enum AccountCapesResult {
    Success {
        capes: Vec<MinecraftProfileCape>,
    },
    NeedsLogin,
}

#[derive(Clone, Debug)]
pub struct SkinLibrary {
    pub state: BridgeDataLoadState,
    pub skins: Arc<[UniqueBytes]>,
    pub folder: Arc<Path>
}

pub enum UrlOrFile {
    Url {
        url: Arc<str>,
    },
    File {
        path: PathBuf,
    },
    /// `saved` is dropped without an answer when it fails, the error is shown by the backend
    Bytes {
        bytes: UniqueBytes,
        filename: String,
        saved: tokio::sync::oneshot::Sender<()>,
    }
}

pub struct GameOutputMsg {
    pub time: i64,
    pub level: GameOutputLogLevel,
    pub text: Arc<[Arc<str>]>,
}
