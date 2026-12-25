//! What the launcher knows about the user's Unlucky Hosting, and how pages ask it for more.

use std::{path::PathBuf, sync::Arc};

use bridge::{handle::BackendHandle, message::MessageToBackend};
use gpui::{prelude::*, *};
use rustc_hash::FxHashMap;
use schema::unlucky_plugins::UnluckyPlugin;
use schema::hosting::{
    ConsoleLine, HostingAccount, HostingConnection, HostingError, HostingEvent, HostingMethod, HostingState, Job, JobStatus, Server, ServerMessage,
};
use schema::unique_bytes::UniqueBytes;
use serde::{Serialize, de::DeserializeOwned};

/// The console keeps this many last lines
const MAX_CONSOLE_LINES: usize = 5000;

/// A text that was not saved when its tab was closed
pub struct FileDraft {
    pub path: Arc<str>,
    pub version: Arc<str>,
    pub saved: SharedString,
    pub text: SharedString,
}

pub struct HostingEntity {
    backend: BackendHandle,
    asked: bool,
    /// None until the backend says whether there is a saved sign-in
    pub state: Option<HostingState>,
    /// None until the hosting sends them
    pub servers: Option<Vec<Server>>,
    jobs: FxHashMap<Arc<str>, Job>,
    watched: Option<Arc<str>>,
    watch_token: usize,
    /// Commands sent to each server, for the arrow keys
    pub commands: FxHashMap<Arc<str>, Vec<String>>,
    /// Unsaved files by server
    pub drafts: FxHashMap<Arc<str>, FileDraft>,
    pub console: Vec<ConsoleLine>,
    /// Goes up when lines were replaced, not only added
    pub console_revision: usize,
    /// Which instance plays on which server, and where the user played last
    pub account: Option<HostingAccount>,
    /// Icons by server, with the version they belong to
    icons: FxHashMap<Arc<str>, (Arc<str>, Option<UniqueBytes>)>,
}

pub enum HostingNews {
    JobEnded(Job),
    Console,
    Problem(Arc<str>),
}

impl EventEmitter<HostingNews> for HostingEntity {}

impl HostingEntity {
    pub fn new(backend: BackendHandle) -> Self {
        Self {
            backend,
            asked: false,
            state: None,
            servers: None,
            jobs: FxHashMap::default(),
            drafts: FxHashMap::default(),
            watched: None,
            watch_token: 0,
            commands: FxHashMap::default(),
            console: Vec::new(),
            console_revision: 0,
            account: None,
            icons: FxHashMap::default(),
        }
    }

    /// Nothing connects to the hosting until the user opens a page that needs it.
    pub fn connect(&mut self) {
        if !self.asked {
            self.asked = true;
            self.backend.send(MessageToBackend::HostingConnect);
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(&self.state, Some(HostingState::SignedIn { connection: HostingConnection::Live, .. }))
    }

    pub fn is_admin(&self) -> bool {
        matches!(&self.state, Some(HostingState::SignedIn { is_admin: true, .. }))
    }

    pub fn address(&self) -> Option<Arc<str>> {
        match &self.state {
            Some(HostingState::SignedIn { address, .. }) => Some(address.clone()),
            _ => None,
        }
    }

    pub fn server(&self, id: &str) -> Option<&Server> {
        self.servers.as_ref()?.iter().find(|server| &*server.id == id)
    }

    pub fn icon(&self, id: &str) -> Option<UniqueBytes> {
        self.icons.get(id)?.1.clone()
    }

    pub fn load_account(&self, cx: &mut Context<Self>) {
        let (channel, receive) = tokio::sync::oneshot::channel();
        self.backend.send(MessageToBackend::HostingGetAccount { channel });
        cx.spawn(async move |hosting, cx| {
            if let Ok(account) = receive.await {
                _ = hosting.update(cx, |hosting, cx| {
                    hosting.account = Some(account);
                    cx.notify();
                });
            }
        }).detach();
    }

    fn load_icons(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<_> = self.servers.iter().flatten()
            .filter_map(|server| Some((server.id.clone(), server.icon_version.clone()?)))
            .filter(|(id, version)| self.icons.get(id).is_none_or(|(known, _)| known != version))
            .collect();
        for (id, version) in wanted {
            self.icons.insert(id.clone(), (version.clone(), self.icon(&id)));
            let request = call_raw(self.backend.clone(), HostingMethod::Get, format!("/servers/{id}/icon?v={}", encode(&version)), None);
            cx.spawn(async move |hosting, cx| {
                let Ok(icon) = request.await else { return };
                _ = hosting.update(cx, |hosting, cx| {
                    hosting.icons.insert(id, (version, Some(UniqueBytes::from(icon))));
                    cx.notify();
                });
            }).detach();
        }
        let servers = self.servers.as_deref().unwrap_or_default();
        self.icons.retain(|id, _| servers.iter().any(|server| server.id == *id && server.icon_version.is_some()));
    }

    /// Work that doesn't belong to a server, or to one that was just deleted
    pub fn job(&self, id: &str) -> Option<&Job> {
        self.jobs.get(id)
    }

    /// Returns a token for [`Self::unwatch_console`], so a page that closes late doesn't stop the one after it.
    pub fn watch_console(&mut self, server: Arc<str>, cx: &mut Context<Self>) -> usize {
        self.watch_token += 1;
        if self.watched.as_ref() != Some(&server) {
            self.set_watched(Some(server), cx);
        }
        self.watch_token
    }

    pub fn unwatch_console(&mut self, token: usize, cx: &mut Context<Self>) {
        if self.watch_token == token && self.watched.is_some() {
            self.set_watched(None, cx);
        }
    }

    fn set_watched(&mut self, server: Option<Arc<str>>, cx: &mut Context<Self>) {
        self.watched = server.clone();
        self.console.clear();
        self.console_revision += 1;
        self.backend.send(MessageToBackend::HostingWatchConsole { server });
        cx.notify();
    }

    pub fn apply(&mut self, event: HostingEvent, cx: &mut Context<Self>) {
        match event {
            HostingEvent::State(state) => {
                let same_hosting = match (&self.state, &state) {
                    (Some(HostingState::SignedIn { address: old, .. }), HostingState::SignedIn { address: new, .. }) => old == new,
                    _ => false,
                };
                if !same_hosting {
                    self.servers = None;
                    self.jobs.clear();
                    self.console.clear();
                    self.console_revision += 1;
                    self.watched = None;
                    self.account = None;
                    self.icons.clear();
                }
                self.state = Some(state);
                if !same_hosting {
                    self.load_account(cx);
                }
            },
            HostingEvent::Message(ServerMessage::Servers { servers }) => {
                self.servers = Some(servers);
                self.load_icons(cx);
            },
            HostingEvent::Message(ServerMessage::Job { job }) => {
                let was_running = self.jobs.get(&job.id).is_none_or(|old| old.status == JobStatus::Running);
                self.jobs.insert(job.id.clone(), job.clone());
                if was_running && job.status != JobStatus::Running {
                    cx.emit(HostingNews::JobEnded(job));
                }
            },
            HostingEvent::Message(ServerMessage::ConsoleStart { server_id, lines }) => {
                if self.watched.as_ref() == Some(&server_id) {
                    self.console = lines;
                    self.console_revision += 1;
                    cx.emit(HostingNews::Console);
                }
            },
            HostingEvent::Message(ServerMessage::Console { server_id, lines }) => {
                if self.watched.as_ref() == Some(&server_id) {
                    self.console.extend(lines);
                    if self.console.len() > MAX_CONSOLE_LINES + 500 {
                        self.console.drain(..self.console.len() - MAX_CONSOLE_LINES);
                        self.console_revision += 1;
                    }
                    cx.emit(HostingNews::Console);
                }
            },
            HostingEvent::Message(ServerMessage::Error { message, .. }) => cx.emit(HostingNews::Problem(message)),
            HostingEvent::Message(ServerMessage::Unknown) => return,
        }
        cx.notify();
    }
}

fn no_answer() -> HostingError {
    HostingError::new(HostingError::NETWORK, t::hosting::error::unfinished())
}

/// The hosting and the backend explain problems in English. The common ones have a translation,
/// the rest is shown as it came.
pub fn translated(error: HostingError) -> HostingError {
    use t::hosting::error as text;

    const ONLY_ENCRYPTED: &str = " Only HTTPS was tried, because this address is not on your network.";
    let (message, only_encrypted) = match error.message.strip_suffix(ONLY_ENCRYPTED) {
        Some(message) => (message, true),
        None => (&*error.message, false),
    };
    let named = |start: &str, end: &str| message.strip_prefix(start).and_then(|rest| rest.strip_suffix(end));
    let known: Option<String> = match message {
        "You are signed out of your hosting. Sign in again." | "Sign in to continue." => Some(text::signed_out().into()),
        "Write the address of your hosting." => Some(text::no_address().into()),
        "The name or password is not right." => Some(text::wrong_login().into()),
        "Mojang did not answer. Try again, or add the player while the server is running." => Some(text::mojang().into()),
        "That file is too big." => Some(text::too_big().into()),
        "Something went wrong on the server. The container log has the details." => Some(text::internal().into()),
        "The backup disk is full." => Some(text::backup_disk_full().into()),
        "The backup folder is missing or this application may not write to it." => Some(text::backup_folder().into()),
        "That server does not exist." => Some(text::server_gone().into()),
        "That file does not exist any more." => Some(text::file_gone().into()),
        "That folder does not exist any more." => Some(text::folder_gone().into()),
        "That schedule no longer exists." => Some(text::schedule_gone().into()),
        "That account no longer exists." => Some(text::account_gone().into()),
        "That backup no longer exists." => Some(text::backup_gone().into()),
        "That name cannot be used." => Some(text::bad_name().into()),
        "The machine does not have that much memory." => Some(text::memory().into()),
        _ if message.starts_with("That is not a valid address.") => Some(text::bad_address().into()),
        _ => None,
    };
    let known = known
        .or_else(|| {
            named("Could not reach ", ". Check that the hosting is running and that you are on the same network.")
                .or_else(|| named("", " does not answer. Check that the hosting is running and that you are on the same network."))
                .map(text::unreachable)
        })
        .or_else(|| {
            let (address, cause) = message.strip_prefix("The connection to ")?.split_once(" failed: ")?;
            Some(text::connection(address, cause))
        })
        .or_else(|| named("Something else than Unlucky Hosting runs on ", ".").map(text::other_app))
        .or_else(|| named("The address redirects to ", ". Use that one instead.").map(text::redirects))
        .or_else(|| named("The hosting answered with an error (", ").").map(text::status))
        .or_else(|| {
            let minutes = message.strip_prefix("Too many attempts. Try again in ")?.split(' ').next()?;
            Some(text::too_many_attempts(minutes.parse().ok()?))
        })
        .or_else(|| named("There is no Minecraft account named ", ".").map(text::no_player))
        .or_else(|| {
            named("", " is not answering right now. Installed files keep working. Try again in a minute.")
                .map(text::source_down)
        })
        .or_else(|| named("There is already a file named ", ".").map(text::exists))
        .or_else(|| named("Another server is already called ", ".").map(text::name_taken));
    let Some(known) = known else { return error };
    let message = if only_encrypted { format!("{known} {}", text::only_encrypted()) } else { known };
    HostingError { message: message.into(), code: error.code }
}

fn parse<T: DeserializeOwned>(answer: Vec<u8>) -> Result<T, HostingError> {
    let answer = if answer.is_empty() { b"null".as_slice() } else { &answer };
    serde_json::from_slice(answer).map_err(|error| {
        log::warn!("Unexpected answer from the hosting: {error}");
        HostingError::new(HostingError::NOT_HOSTING, t::hosting::error::not_understood())
    })
}

pub async fn call_raw(
    backend: BackendHandle, method: HostingMethod, path: String, body: Option<String>,
) -> Result<Vec<u8>, HostingError> {
    let (channel, receive) = tokio::sync::oneshot::channel();
    backend.send(MessageToBackend::HostingCall { method, path: path.into(), body, channel });
    receive.await.unwrap_or_else(|_| Err(no_answer())).map_err(translated)
}

pub async fn call<T: DeserializeOwned>(
    backend: BackendHandle, method: HostingMethod, path: String, body: Option<String>,
) -> Result<T, HostingError> {
    parse(call_raw(backend, method, path, body).await?)
}

pub async fn upload(
    backend: BackendHandle, method: HostingMethod, path: String, file: PathBuf,
) -> Result<(), HostingError> {
    let (channel, receive) = tokio::sync::oneshot::channel();
    backend.send(MessageToBackend::HostingUpload { method, path: path.into(), file, channel });
    receive.await.unwrap_or_else(|_| Err(no_answer())).map_err(translated).map(drop)
}

pub async fn add_plugin(
    backend: BackendHandle, server: Arc<str>, plugin: UnluckyPlugin, minecraft_version: Arc<str>, overwrite: bool,
) -> Result<(), HostingError> {
    let (channel, receive) = tokio::sync::oneshot::channel();
    backend.send(MessageToBackend::HostingAddPlugin { server, plugin, minecraft_version, overwrite, channel });
    receive.await.unwrap_or_else(|_| Err(no_answer())).map_err(translated)
}

pub async fn download(backend: BackendHandle, path: String, to: PathBuf) -> Result<(), HostingError> {
    let (channel, receive) = tokio::sync::oneshot::channel();
    backend.send(MessageToBackend::HostingDownload { path: path.into(), to, channel });
    receive.await.unwrap_or_else(|_| Err(no_answer())).map_err(translated)
}

/// Waits until the work on the hosting ends. A short loss of the connection doesn't matter, the hosting works on.
pub async fn wait_for_job(backend: BackendHandle, id: &str, executor: BackgroundExecutor) -> Result<(), HostingError> {
    let mut failures = 0;
    loop {
        match call::<Job>(backend.clone(), HostingMethod::Get, format!("/jobs/{id}"), None).await {
            Ok(job) => match job.status {
                JobStatus::Running => failures = 0,
                JobStatus::Done => return Ok(()),
                JobStatus::Failed => {
                    let message = job.error.or(job.message).unwrap_or(job.title);
                    return Err(translated(HostingError::new(HostingError::JOB, message.to_string())));
                },
            },
            Err(error) if error.is(HostingError::NETWORK) && failures < 30 => failures += 1,
            Err(error) => return Err(error),
        }
        executor.timer(std::time::Duration::from_secs(1)).await;
    }
}

/// `&str` for a query or a part of a path
pub fn encode(text: &str) -> String {
    urlencoding::encode(text).into_owned()
}

/// A page that shows one server
pub trait HostingView: Sized + 'static {
    fn backend(&self) -> BackendHandle;
    fn server_id(&self) -> &Arc<str>;

    /// Ask about this server. `path` comes after `/servers/<id>`.
    fn ask<T: DeserializeOwned + 'static>(
        &self, method: HostingMethod, path: &str, body: Option<String>, window: &Window, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<T, HostingError>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let path = format!("/servers/{}{path}", self.server_id());
        let request = call::<T>(self.backend(), method, path, body);
        cx.spawn_in(window, async move |page, cx| {
            let answer = request.await;
            _ = page.update_in(cx, |page, window, cx| {
                then(page, answer, window, cx);
                cx.notify();
            });
        }).detach();
    }

    fn get<T: DeserializeOwned + 'static>(
        &self, path: &str, window: &Window, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<T, HostingError>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.ask(HostingMethod::Get, path, None, window, cx, then);
    }

    /// Change something and show the error if it didn't work.
    fn change(
        &self, method: HostingMethod, path: &str, body: &impl Serialize, window: &Window, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.ask::<serde::de::IgnoredAny>(method, path, json(body), window, cx, move |page, answer, window, cx| {
            if let Err(error) = &answer {
                show_error(error, window, cx);
            }
            then(page, answer.is_ok(), window, cx);
        });
    }
}

pub fn json(body: &impl Serialize) -> Option<String> {
    serde_json::to_string(body).ok()
}

/// A body for requests that have nothing to say
#[derive(Serialize)]
pub struct Nothing {}

pub fn show_error(error: &HostingError, window: &mut Window, cx: &mut App) {
    crate::notifications::notify(window, gpui_component::notification::NotificationType::Error, error.message.to_string(), cx);
}
