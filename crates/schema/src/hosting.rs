//! The API of Unlucky Hosting, the manager of Minecraft servers that runs at home.
//! A mirror of its `src/shared/api.ts`. Unknown values never fail to load, so that a newer
//! hosting keeps working with an older launcher.

use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};

/// Port the hosting listens on unless it was changed
pub const DEFAULT_PORT: u16 = 30253;

/// Address and account the launcher was signed in with. The token is in the keyring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostingAccount {
    pub address: Option<Arc<str>>,
    pub name: Option<Arc<str>>,
    pub is_admin: bool,
    pub signed_in: bool,
    /// Which instance is used to play on which server
    pub instances: BTreeMap<Arc<str>, Arc<str>>,
    /// Mods that came to that instance from the server, by server. Only these may be turned off again.
    pub server_mods: BTreeMap<Arc<str>, Vec<Arc<str>>>,
    pub last_played: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostingError {
    /// Code from the API, or one of the constants below
    pub code: Arc<str>,
    pub message: Arc<str>,
}

impl HostingError {
    pub const NETWORK: &'static str = "network";
    pub const SIGNED_OUT: &'static str = "signed-out";
    /// Work on the hosting that failed
    pub const JOB: &'static str = "job";
    pub const NOT_HOSTING: &'static str = "not-hosting";
    pub const FILE: &'static str = "file";
    /// None of our plugins fits the Minecraft version of the server
    pub const NO_PLUGIN: &'static str = "no-plugin";

    pub fn new(code: &str, message: impl Into<Arc<str>>) -> Self {
        Self { code: code.into(), message: message.into() }
    }

    pub fn is(&self, code: &str) -> bool {
        &*self.code == code
    }
}

impl std::fmt::Display for HostingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HostingError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostingConnection {
    Connecting,
    Live,
    /// Not reachable right now, the launcher keeps trying
    Lost(Arc<str>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostingState {
    SignedOut {
        /// Prefilled in the form
        address: Option<Arc<str>>,
        name: Option<Arc<str>>,
    },
    SignedIn {
        address: Arc<str>,
        name: Arc<str>,
        is_admin: bool,
        connection: HostingConnection,
    },
}

#[derive(Debug, Clone)]
pub enum HostingEvent {
    State(HostingState),
    Message(ServerMessage),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostingMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiErrorBody {
    pub error: ApiErrorDetail,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiErrorDetail {
    pub code: Arc<str>,
    pub message: Arc<str>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub status: Arc<str>,
    pub version: Arc<str>,
    pub protocol: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoginBody<'a> {
    pub name: &'a str,
    pub password: &'a str,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    pub name: Arc<str>,
    pub is_admin: bool,
}

macro_rules! api_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name {
            $($(#[$variant_meta])* $variant),*
        }
    };
}

api_enum!(Software {
    Vanilla, Paper, Purpur, Fabric, Neoforge, Forge,
    #[serde(other)] Unknown,
});

impl Software {
    pub fn name(self) -> &'static str {
        match self {
            Software::Vanilla => "Vanilla",
            Software::Paper => "Paper",
            Software::Purpur => "Purpur",
            Software::Fabric => "Fabric",
            Software::Neoforge => "NeoForge",
            Software::Forge => "Forge",
            Software::Unknown => "Minecraft",
        }
    }
}

/// Ordered from the fewest to the most rights, by the numbers
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostingRole {
    Admin = 2,
    Manager = 1,
    #[serde(other)]
    Operator = 0,
}

api_enum!(ServerState {
    Stopped, Starting, Running, Paused, Sleeping, Stopping, Crashed, Working,
    #[serde(other)] Unknown,
});

impl ServerState {
    /// The server has a process, so it reads commands and most changes need a restart
    pub fn is_on(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Paused | Self::Stopping)
    }

    pub fn accepts_commands(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Paused)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct PlayerCount {
    pub online: u32,
    pub max: u32,
}

api_enum!(JobStatus { Running, Done, #[serde(other)] Failed });

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: Arc<str>,
    pub server_id: Option<Arc<str>>,
    pub kind: Arc<str>,
    pub title: Arc<str>,
    pub status: JobStatus,
    #[serde(default)]
    pub message: Option<Arc<str>>,
    pub progress: Option<f32>,
    pub error: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStarted {
    #[serde(default)]
    pub job_id: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub software: Software,
    pub mc_version: Option<Arc<str>>,
    pub loader_version: Option<Arc<str>>,
    pub role: HostingRole,
    pub state: ServerState,
    /// What the process does, whatever the hosting is doing with the server
    pub process_state: ServerState,
    #[serde(default)]
    pub stopping_since: Option<i64>,
    #[serde(default)]
    pub note: Option<Arc<str>>,
    pub started_at: Option<i64>,
    pub players: Option<PlayerCount>,
    pub memory_mb: u32,
    pub memory_used_mb: Option<f64>,
    pub port: Option<u16>,
    #[serde(default)]
    pub player_address: Arc<str>,
    #[serde(default, deserialize_with = "number_or_text")]
    pub icon_version: Option<Arc<str>>,
    #[serde(default)]
    pub needs_restart: bool,
    #[serde(default)]
    pub sleep_after: u32,
    #[serde(default)]
    pub mod_updates: u32,
    #[serde(default)]
    pub backup_error: Option<Arc<str>>,
    #[serde(default)]
    pub job: Option<Job>,
}

fn number_or_text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Arc<str>>, D::Error> {
    Ok(match Option::<serde_json::Value>::deserialize(deserializer)? {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(text)) => Some(text.into()),
        Some(other) => Some(other.to_string().into()),
    })
}

api_enum!(LineStream { Out, Err, In, #[serde(other)] App });

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConsoleLine {
    pub seq: u64,
    pub at: i64,
    pub stream: LineStream,
    pub text: Arc<str>,
}

/// What the hosting sends over the live connection
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum ServerMessage {
    Servers { servers: Vec<Server> },
    Job { job: Job },
    /// Replaces everything shown so far
    ConsoleStart { server_id: Arc<str>, lines: Vec<ConsoleLine> },
    Console { server_id: Arc<str>, lines: Vec<ConsoleLine> },
    Error { code: Arc<str>, message: Arc<str> },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum ClientMessage {
    WatchConsole { server_id: Arc<str> },
    UnwatchConsole,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogFile {
    pub name: Arc<str>,
    pub size: u64,
    pub modified_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogContent {
    pub name: Arc<str>,
    pub content: Arc<str>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSample {
    pub at: i64,
    pub cpu_percent: Option<f64>,
    pub resident_mb: Option<f64>,
    pub threads: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerResources {
    pub samples: Vec<ResourceSample>,
    pub folder_bytes: Option<u64>,
    pub measured_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlayerEntry {
    pub name: Arc<str>,
    pub uuid: Option<Arc<str>>,
    pub detail: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Players {
    pub online: Vec<Arc<str>>,
    pub online_count: Option<u32>,
    pub whitelist_enabled: bool,
    pub whitelist: Vec<PlayerEntry>,
    pub operators: Vec<PlayerEntry>,
    pub banned: Vec<PlayerEntry>,
}

api_enum!(PlayerAction { Kick, Ban, Pardon, Op, Deop, WhitelistAdd, WhitelistRemove });

#[derive(Debug, Clone, Serialize)]
pub struct PlayerActionBody {
    pub action: PlayerAction,
    pub name: Arc<str>,
    pub reason: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WhitelistBody {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandBody {
    pub command: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartBody {
    pub force: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EulaBody {
    pub accept: bool,
}

// Settings

api_enum!(PortPurpose { Game, Voice, Map, #[serde(other)] Other });
api_enum!(WhoCanWake { Known, Anyone, #[serde(other)] Nobody });
api_enum!(DnsAddress { Public, Private, #[serde(other)] Tailscale });
api_enum!(DnsState { Off, Waiting, Ready, #[serde(other)] Failed });

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerPort {
    pub port: u16,
    pub purpose: PortPurpose,
    pub label: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPerformance {
    pub memory_mb: u32,
    pub max_memory_mb: u32,
    pub java: u8,
    pub recommended_java: Option<u8>,
    pub jvm_args: Arc<str>,
    pub sleep_after: u32,
    pub sleep_wake: WhoCanWake,
    pub sleep_problem: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSettings {
    pub name: Arc<str>,
    pub player_address: Arc<str>,
    pub properties: BTreeMap<Arc<str>, Arc<str>>,
    pub pending_restart: Vec<Arc<str>>,
    pub performance: ServerPerformance,
    pub ports: Vec<ServerPort>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneralBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub player_address: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub properties: Option<BTreeMap<Arc<str>, Arc<str>>>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub java: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jvm_args: Option<Arc<str>>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sleep_after: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sleep_wake: Option<WhoCanWake>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MainPortBody {
    pub port: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct AddPortBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub purpose: PortPurpose,
    pub label: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteServerBody {
    pub confirm_name: Arc<str>,
}

api_enum!(PortStatus { Free, InUse, Reserved, #[serde(other)] Blocked });

api_enum!(PortProtocol { Tcp, #[serde(other)] Udp });

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortRow {
    pub port: u16,
    pub status: PortStatus,
    pub server_id: Option<Arc<str>>,
    #[serde(default)]
    pub server_name: Option<Arc<str>>,
    pub purpose: Option<PortPurpose>,
    pub label: Option<Arc<str>>,
    #[serde(default)]
    pub protocols: Vec<PortProtocol>,
    /// A server opened this port on its own and it is not written down yet
    pub unregistered: bool,
}

/// A server listens on a port that players can't reach
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreachablePort {
    pub port: u16,
    pub server_id: Arc<str>,
    pub message: Arc<str>,
    /// A free port that players can reach
    #[serde(default)]
    pub suggested_port: Option<u16>,
    /// The hosting knows which setting to change
    #[serde(default)]
    pub can_move: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PortOverview {
    #[serde(default)]
    pub min: u16,
    #[serde(default)]
    pub max: u16,
    pub ports: Vec<PortRow>,
    pub unreachable: Vec<UnreachablePort>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerDns {
    /// None while Cloudflare is not connected
    pub zone: Option<Arc<str>>,
    pub enabled: bool,
    pub subdomain: Arc<str>,
    pub address: DnsAddress,
    pub ip: Option<Arc<str>>,
    pub state: DnsState,
    pub problem: Option<Arc<str>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerDnsBody {
    pub enabled: bool,
    pub subdomain: Arc<str>,
    pub address: DnsAddress,
}

// Files

api_enum!(FileKind { File, Folder, #[serde(other)] Link });

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: Arc<str>,
    pub kind: FileKind,
    pub size: u64,
    pub modified_at: i64,
    pub editable: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FileList {
    pub path: Arc<str>,
    pub entries: Vec<FileEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FileContent {
    pub path: Arc<str>,
    pub content: Arc<str>,
    pub version: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveFileBody {
    pub path: Arc<str>,
    pub content: Arc<str>,
    /// The version that was opened, or None to overwrite whatever is there
    pub version: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SavedFile {
    pub version: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NewFileBody {
    pub path: Arc<str>,
    pub name: Arc<str>,
    pub kind: FileKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct RenameFileBody {
    pub path: Arc<str>,
    pub name: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MoveFilesBody {
    pub paths: Vec<Arc<str>>,
    pub to: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZipFilesBody {
    pub paths: Vec<Arc<str>>,
    pub folder: Arc<str>,
    pub name: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnpackFileBody {
    pub path: Arc<str>,
    pub folder: Option<Arc<str>>,
    pub overwrite: bool,
}

// Backups

api_enum!(BackupReason { Schedule, BeforeRestore, BeforeDelete, #[serde(other)] Manual });
api_enum!(RestoreScope { Server, World });

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    pub id: Arc<str>,
    pub created_at: i64,
    pub reason: BackupReason,
    pub note: Arc<str>,
    pub added_bytes: u64,
    pub total_bytes: u64,
    pub mc_version: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupStorage {
    pub repository_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub measured_at: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupOverview {
    pub storage: BackupStorage,
    /// How many automatic backups stay. `Some(None)` is 7 daily and 4 weekly ones, `None` an older hosting without the setting.
    #[serde(default, deserialize_with = "present")]
    pub keep: Option<Option<u32>>,
    pub last_success_at: Option<i64>,
    pub last_checked_at: Option<i64>,
    pub unchanged: bool,
    pub error: Option<Arc<str>>,
    pub backups: Vec<Backup>,
}

/// Tells a field that is null from one that is missing
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupLimitBody {
    pub keep: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateBackupBody {
    pub note: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreBody {
    pub scope: RestoreScope,
}

// Schedules

api_enum!(ScheduleAction { Restart, Start, Stop, Backup, Command, #[serde(other)] CheckUpdates });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Repeat {
    Daily { time: Arc<str> },
    /// 1 is Monday, 7 is Sunday
    Weekly { time: Arc<str>, days: Vec<u8> },
    Hours { every: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleBody {
    pub action: ScheduleAction,
    pub command: Arc<str>,
    pub repeat: Repeat,
    pub warn_minutes: Vec<u32>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: u64,
    pub action: ScheduleAction,
    pub command: Arc<str>,
    pub repeat: Repeat,
    pub warn_minutes: Vec<u32>,
    pub enabled: bool,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    pub last_result: Option<Arc<str>>,
    pub last_ok: Option<bool>,
}

// Mods and plugins

api_enum!(ModSource { Modrinth, Hangar, #[serde(other)] Manual });
api_enum!(ModKind { Mods, #[serde(other)] Plugins });

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMod {
    /// Name in the mods or plugins folder
    pub file: Arc<str>,
    pub enabled: bool,
    pub name: Arc<str>,
    pub version: Option<Arc<str>>,
    pub source: ModSource,
    pub project_id: Option<Arc<str>>,
    pub version_id: Option<Arc<str>>,
    pub side: Option<Arc<str>>,
    pub icon_url: Option<Arc<str>>,
    pub page_url: Option<Arc<str>>,
    /// The newer version, if there is one
    pub update: Option<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ModUndo {
    pub at: i64,
    pub count: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModList {
    pub kind: ModKind,
    pub sources: Vec<ModSource>,
    pub items: Vec<ServerMod>,
    pub checked_at: Option<i64>,
    pub undo: Option<ModUndo>,
    pub problem: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModHit {
    pub project_id: Arc<str>,
    pub title: Arc<str>,
    pub author: Arc<str>,
    pub description: Arc<str>,
    pub downloads: u64,
    pub icon_url: Option<Arc<str>>,
    pub page_url: Arc<str>,
    pub installed: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModSearch {
    pub total: u32,
    pub hits: Vec<ModHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModPlanItem {
    pub project_id: Arc<str>,
    pub version_id: Arc<str>,
    pub title: Arc<str>,
    pub icon_url: Option<Arc<str>>,
    pub version: Arc<str>,
    pub channel: Arc<str>,
}

/// The first item is the one that was asked for, the rest is what it needs
#[derive(Debug, Clone, Deserialize)]
pub struct ModPlan {
    pub items: Vec<ModPlanItem>,
    pub missing: Vec<Arc<str>>,
}

impl ModPlan {
    pub fn install_items(&self) -> Vec<InstallModItem> {
        self.items.iter().map(|item| InstallModItem { project_id: item.project_id.clone(), version_id: item.version_id.clone() }).collect()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallModItem {
    pub project_id: Arc<str>,
    pub version_id: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallModsBody {
    pub source: ModSource,
    pub items: Vec<InstallModItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwitchModBody {
    pub file: Arc<str>,
    pub enabled: bool,
}

/// None updates everything
#[derive(Debug, Clone, Serialize)]
pub struct UpdateModsBody {
    pub files: Option<Vec<Arc<str>>>,
}

/// Where a mod belongs. Found out by the launcher, the hosting does not know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModSide {
    Server,
    Both,
    Client,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameVersion {
    pub mc_version: Arc<str>,
    /// False when the software only has test builds for this version
    pub stable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewServerDefaults {
    pub memory_mb: u32,
    /// None when no port is free
    pub port: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewServerBody {
    pub software: Software,
    pub mc_version: Arc<str>,
    pub name: Arc<str>,
    pub memory_mb: u32,
    pub port: u16,
    pub accept_eula: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewServerStarted {
    pub server_id: Arc<str>,
    pub job_id: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub version: Arc<str>,
    pub memory_total_mb: u32,
    pub memory_available_mb: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub server_id: Arc<str>,
    pub role: HostingRole,
}

api_enum!(UserStatus { Active, #[serde(other)] Invited });

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: i64,
    pub name: Arc<str>,
    pub is_admin: bool,
    pub status: UserStatus,
    pub last_seen_at: Option<i64>,
    pub grants: Vec<Grant>,
}

/// For a new account and for changing one
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserBody {
    pub name: Arc<str>,
    pub is_admin: bool,
    pub grants: Vec<Grant>,
}

/// Who did what
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub id: i64,
    pub at: i64,
    pub user_name: Arc<str>,
    pub server_name: Option<Arc<str>>,
    pub summary: Arc<str>,
}

/// The token is part of the link and is shown only once. It must never reach a log.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    pub user: User,
    pub token: Arc<str>,
    pub expires_at: i64,
}

// My account

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: i64,
    /// What the program that signed in calls itself
    pub device: Arc<str>,
    pub ip: Arc<str>,
    pub last_seen_at: i64,
    pub current: bool,
}

/// Holds passwords, so it must never reach a log.
#[derive(Clone, Serialize)]
pub struct ChangePasswordBody {
    pub current: Arc<str>,
    pub password: Arc<str>,
}

// Ports of the whole hosting

#[derive(Debug, Clone, Serialize)]
pub struct BlockPortBody {
    pub blocked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MovePortBody {
    pub from: u16,
    pub to: u16,
}

// Cloudflare

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DnsServer {
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub dns: ServerDns,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsStatus {
    /// None while Cloudflare is not connected
    pub zone: Option<Arc<str>>,
    pub public_ip: Option<Arc<str>>,
    pub private_ip: Option<Arc<str>>,
    pub tailscale_ip: Option<Arc<str>>,
    pub default_address: DnsAddress,
    /// New servers get an address by themselves
    pub automatic: bool,
    pub problem: Option<Arc<str>>,
    pub servers: Vec<DnsServer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DnsZone {
    pub id: Arc<str>,
    pub name: Arc<str>,
}

/// Holds the API token, so it must never reach a log.
#[derive(Clone, Serialize)]
pub struct DnsTokenBody {
    pub token: Arc<str>,
}

/// Holds the API token, so it must never reach a log.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsConnectBody {
    pub token: Arc<str>,
    pub zone_id: Arc<str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsOptionsBody {
    pub private_ip: Option<Arc<str>>,
    pub tailscale_ip: Option<Arc<str>>,
    pub default_address: DnsAddress,
    pub automatic: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsDisconnectBody {
    pub remove_records: bool,
}

// Import of a server that was copied to the hosting

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ImportFolder {
    pub folder: Arc<str>,
    pub problem: Option<Arc<str>>,
}

api_enum!(MemorySource { File, #[serde(other)] Default });

/// What the hosting read from the files in the folder
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Detection {
    pub folder: Arc<str>,
    pub name: Arc<str>,
    pub software: Software,
    pub mc_version: Option<Arc<str>>,
    pub loader_version: Option<Arc<str>>,
    pub java: u8,
    pub memory_mb: u32,
    pub memory_source: MemorySource,
    pub jvm_args: Arc<str>,
    /// Possible files to start when it is not certain which one is right
    pub jars: Vec<Arc<str>>,
    pub jar: Option<Arc<str>>,
    pub port: u16,
    pub port_note: Option<Arc<str>>,
    pub eula_accepted: bool,
    pub warnings: Vec<Arc<str>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBody {
    pub folder: Arc<str>,
    pub name: Arc<str>,
    pub mc_version: Option<Arc<str>>,
    pub java: u8,
    pub memory_mb: u32,
    pub jvm_args: Arc<str>,
    pub jar: Option<Arc<str>>,
    pub port: u16,
    pub player_address: Arc<str>,
    pub accept_eula: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub server_id: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedServerBackup {
    pub server_id: Arc<str>,
    pub server_name: Arc<str>,
    pub backup: Backup,
    /// A folder with the same name is there, so nothing can be restored over it
    pub folder_exists: bool,
}

// Updates of the hosting itself

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Change {
    pub sha: Arc<str>,
    pub summary: Arc<str>,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub supported: bool,
    pub current: Option<Arc<str>>,
    pub available: Option<Arc<str>>,
    pub changes: Vec<Change>,
    pub checked_at: Option<i64>,
    pub error: Option<Arc<str>>,
    /// Part of the last update waits for a restart of the container
    pub supervisor_outdated: bool,
    pub job: Option<Job>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_from_a_newer_hosting_still_load() {
        let message = r#"{"type":"servers","servers":[{"id":"smp","name":"SMP","software":"folia","mcVersion":null,
            "loaderVersion":null,"role":"manager","state":"dreaming","processState":"stopped","note":null,"startedAt":null,
            "stoppingSince":null,"players":null,"memoryMb":4096,"memoryUsedMb":null,"port":25565,"playerAddress":"",
            "iconVersion":null,"needsRestart":false,"sleepAfter":10,"modUpdates":2,"backupError":null,"job":null,"added":1}]}"#;
        let ServerMessage::Servers { servers } = serde_json::from_str(message).unwrap() else { panic!() };
        assert_eq!(servers[0].software, Software::Unknown);
        assert_eq!(servers[0].state, ServerState::Unknown);
        assert_eq!(servers[0].role, HostingRole::Manager);
        assert!(HostingRole::Operator < HostingRole::Manager && HostingRole::Manager < HostingRole::Admin);
        assert!(matches!(serde_json::from_str(r#"{"type":"news","x":1}"#).unwrap(), ServerMessage::Unknown));
    }

    #[test]
    fn an_older_hosting_has_no_backup_limit() {
        let keep = |field: &str| {
            let text = format!(r#"{{"storage":{{"repositoryBytes":null,"freeBytes":null,"measuredAt":null}},{field}
                "lastSuccessAt":null,"lastCheckedAt":null,"unchanged":false,"error":null,"backups":[]}}"#);
            serde_json::from_str::<BackupOverview>(&text).unwrap().keep
        };
        assert_eq!(keep(""), None);
        assert_eq!(keep(r#""keep":null,"#), Some(None));
        assert_eq!(keep(r#""keep":5,"#), Some(Some(5)));
        assert_eq!(serde_json::to_string(&BackupLimitBody { keep: None }).unwrap(), r#"{"keep":null}"#);
    }

    #[test]
    fn bodies_use_the_names_the_api_expects() {
        let watch = serde_json::to_string(&ClientMessage::WatchConsole { server_id: "smp".into() }).unwrap();
        assert_eq!(watch, r#"{"type":"watch-console","serverId":"smp"}"#);
        let action = serde_json::to_string(&PlayerAction::WhitelistAdd).unwrap();
        assert_eq!(action, r#""whitelist-add""#);
        let repeat = serde_json::to_string(&Repeat::Hours { every: 6 }).unwrap();
        assert_eq!(repeat, r#"{"kind":"hours","every":6}"#);
    }
}
