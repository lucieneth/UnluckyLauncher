//! Connection to Unlucky Hosting, the manager of Minecraft servers at home.
//! The launcher signs in with a name and a password like the website does, keeps the token in the keyring
//! and then uses the same API, with a live connection for the state of servers and the console.

use std::{net::{IpAddr, Ipv4Addr}, path::Path, sync::Arc, time::Duration};

use bridge::handle::FrontendHandle;
use bridge::message::{MessageToFrontend, SecretText};
use futures::StreamExt;
use parking_lot::{Mutex, RwLock};
use reqwest::{Method, StatusCode, header};
use schema::hosting::{
    ApiErrorBody, ClientMessage, DEFAULT_PORT, Health, HostingAccount, HostingConnection, HostingError, HostingEvent, HostingMethod, HostingState, LoginBody, Me, ServerMessage
};
use schema::unlucky_plugins::UnluckyPlugin;
use tokio::{io::AsyncWriteExt, sync::{mpsc, watch}};
use url::{Host, Url};

use crate::{BackendState, HttpClientProvider, install_content::ContentInstallError, metadata::items::UnluckyPluginReleasesMetadataItem, persistent::Persistent, websocket::{self, Incoming}};

const SESSION_COOKIE: &str = "uh_session";
/// The hosting pings every 30 seconds
const SILENCE_LIMIT: Duration = Duration::from_secs(75);
const CLOSED_SIGNED_OUT: u16 = 4401;
const CLOSED_RESTARTING: u16 = 1012;

pub struct Hosting {
    http: HttpClientProvider,
    send: FrontendHandle,
    saved: Mutex<Persistent<HostingAccount>>,
    session: RwLock<Option<Arc<Session>>>,
    state: Mutex<Option<HostingState>>,
    /// Only one of signing in, signing out and restoring at a time
    changing: tokio::sync::Mutex<()>,
}

struct Session {
    base: Url,
    token: String,
    watching: watch::Sender<Option<Arc<str>>>,
    live: Mutex<Option<tokio::task::AbortHandle>>,
}

impl Session {
    /// The live task holds the session, so it only ends when told to
    fn close(&self) {
        if let Some(live) = self.live.lock().take() {
            live.abort();
        }
    }
}

enum LiveEnd {
    SignedOut,
    Restarting,
    Lost(Arc<str>),
}

impl Hosting {
    pub fn new(http: HttpClientProvider, send: FrontendHandle, path: Arc<Path>) -> Self {
        Self {
            http,
            send,
            saved: Mutex::new(Persistent::load(path)),
            session: RwLock::new(None),
            state: Mutex::new(None),
            changing: tokio::sync::Mutex::new(()),
        }
    }

    fn set_state(&self, state: HostingState) {
        *self.state.lock() = Some(state.clone());
        self.send.send(MessageToFrontend::Hosting(HostingEvent::State(state)));
    }

    fn announce_signed_out(&self) {
        let (address, name) = {
            let mut saved = self.saved.lock();
            let saved = saved.get();
            (saved.address.clone(), saved.name.clone())
        };
        self.set_state(HostingState::SignedOut { address, name });
    }

    fn set_connection(&self, session: &Arc<Session>, connection: HostingConnection) {
        if !self.is_current(session) {
            return;
        }
        let (name, is_admin) = {
            let mut saved = self.saved.lock();
            let saved = saved.get();
            (saved.name.clone().unwrap_or_default(), saved.is_admin)
        };
        self.set_state(HostingState::SignedIn { address: shown_address(&session.base), name, is_admin, connection });
    }

    fn is_current(&self, session: &Arc<Session>) -> bool {
        self.session.read().as_ref().is_some_and(|current| Arc::ptr_eq(current, session))
    }

    fn current(&self) -> Result<Arc<Session>, HostingError> {
        self.session.read().clone().ok_or_else(signed_out)
    }

    fn request(&self, session: &Session, method: Method, path: &str) -> Result<reqwest::RequestBuilder, HostingError> {
        let url = api_url(&session.base, path)?;
        Ok(self.http.hosting().request(method, url).bearer_auth(&session.token))
    }
}

impl BackendState {
    /// Called when the page with servers opens. Uses the saved sign-in, or tells the page to show the form.
    pub async fn hosting_connect(self: &Arc<Self>) {
        let hosting = &self.hosting;
        let _changing = hosting.changing.lock().await;

        if hosting.session.read().is_some() {
            let state = hosting.state.lock().clone();
            if let Some(state) = state {
                hosting.set_state(state);
            }
            return;
        }

        let saved = hosting.saved.lock().get().clone();
        let base = saved.address.as_deref().and_then(|address| Url::parse(address).ok());
        if let (true, Some(base)) = (saved.signed_in, base)
            && let Some(secret_storage) = self.get_secret_storage(None).await
        {
            match secret_storage.read_hosting_token(base.as_str()).await {
                Ok(Some(token)) => {
                    self.hosting_start_session(base, token);
                    return;
                },
                Ok(None) => {},
                Err(error) => log::warn!("Unable to read the hosting token from the keyring: {error}"),
            }
        }
        hosting.announce_signed_out();
    }

    pub async fn hosting_sign_in(self: &Arc<Self>, address: &str, name: &str, password: SecretText) -> Result<(), HostingError> {
        let hosting = &self.hosting;
        let _changing = hosting.changing.lock().await;

        let base = find_hosting(&hosting.http.hosting(), address).await?;
        let response = hosting.http.hosting()
            .post(api_url(&base, "/login")?)
            .json(&LoginBody { name, password: password.reveal() })
            .send()
            .await
            .map_err(|error| network_error(&base, &error))?;
        let response = check(response).await?;
        let token = session_token(response.headers())
            .ok_or_else(|| HostingError::new(HostingError::NOT_HOSTING, "The hosting did not send a sign-in token."))?;
        let me: Me = response.json().await.map_err(|error| network_error(&base, &error))?;

        // The launcher keeps one sign-in, so don't leave the old one in the list of devices
        let previous = hosting.session.write().take();
        if let Some(previous) = previous {
            previous.close();
            self.hosting_forget_on_server(&previous).await;
            if previous.base != base {
                self.hosting_forget_token().await;
            }
        }

        let mut kept = false;
        if let Some(secret_storage) = self.get_secret_storage(None).await {
            match secret_storage.write_hosting_token(base.as_str(), &token).await {
                Ok(()) => kept = true,
                Err(error) => log::warn!("Unable to write the hosting token to the keyring: {error}"),
            }
        }
        if !kept {
            hosting.send.send_warning("Unable to save the sign-in to your hosting. You will have to sign in again after a restart.");
        }
        hosting.saved.lock().modify(|saved| {
            let address: Arc<str> = base.as_str().into();
            if saved.address.as_ref() != Some(&address) {
                saved.instances.clear();
                saved.server_mods.clear();
                saved.last_played = None;
            }
            saved.address = Some(address);
            saved.name = Some(me.name);
            saved.is_admin = me.is_admin;
            saved.signed_in = kept;
        });
        self.hosting_start_session(base, token);
        Ok(())
    }

    pub async fn hosting_sign_out(self: &Arc<Self>) {
        let _changing = self.hosting.changing.lock().await;
        let session = self.hosting.session.write().take();
        if let Some(session) = session {
            session.close();
            self.hosting_forget_on_server(&session).await;
        }
        self.hosting_forget_token().await;
        self.hosting.announce_signed_out();
    }

    async fn hosting_forget_on_server(&self, session: &Session) {
        let Ok(request) = self.hosting.request(session, Method::POST, "/logout") else { return };
        if let Err(error) = request.timeout(Duration::from_secs(5)).send().await {
            log::warn!("Unable to sign out on the hosting: {}", error.without_url());
        }
    }

    async fn hosting_forget_token(&self) {
        let address = {
            let mut saved = self.hosting.saved.lock();
            saved.modify(|saved| saved.signed_in = false);
            saved.get().address.clone()
        };
        if let Some(address) = address
            && let Some(secret_storage) = self.get_secret_storage(None).await
            && let Err(error) = secret_storage.delete_hosting_token(&address).await
        {
            log::warn!("Unable to delete the hosting token from the keyring: {error}");
        }
    }

    /// The hosting doesn't accept the token any more
    async fn hosting_session_ended(&self, session: &Arc<Session>) {
        {
            let mut current = self.hosting.session.write();
            if !current.as_ref().is_some_and(|current| Arc::ptr_eq(current, session)) {
                return;
            }
            // The live loop may be what is running this, so it must end by itself
            session.live.lock().take();
            *current = None;
        }
        self.hosting_forget_token().await;
        self.hosting.announce_signed_out();
    }

    fn hosting_start_session(self: &Arc<Self>, base: Url, token: String) {
        let session = Arc::new(Session { base, token, watching: watch::channel(None).0, live: Mutex::new(None) });
        *self.hosting.session.write() = Some(session.clone());
        self.hosting.set_connection(&session, HostingConnection::Connecting);

        let state = self.clone();
        let live = tokio::spawn({
            let session = session.clone();
            async move { state.hosting_stay_connected(&session).await }
        });
        *session.live.lock() = Some(live.abort_handle());
    }

    async fn hosting_stay_connected(self: &Arc<Self>, session: &Arc<Session>) {
        let mut failures = 0_usize;
        while self.hosting.is_current(session) {
            let mut was_live = false;
            match self.hosting_live(session, &mut was_live).await {
                LiveEnd::SignedOut => {
                    self.hosting_session_ended(session).await;
                    return;
                },
                LiveEnd::Restarting => {
                    failures = 0;
                    self.hosting.set_connection(session, HostingConnection::Lost("Unlucky Hosting is restarting.".into()));
                    tokio::time::sleep(Duration::from_secs(1)).await;
                },
                LiveEnd::Lost(message) => {
                    failures = if was_live { 0 } else { failures + 1 };
                    self.hosting.set_connection(session, HostingConnection::Lost(message));
                    tokio::time::sleep(Duration::from_secs([1, 2, 5, 10][failures.min(3)])).await;
                },
            }
        }
    }

    async fn hosting_live(self: &Arc<Self>, session: &Arc<Session>, was_live: &mut bool) -> LiveEnd {
        let hosting = &self.hosting;
        let key = websocket::new_key();
        let request = match hosting.request(session, Method::GET, "/ws") {
            Ok(request) => request,
            Err(error) => return LiveEnd::Lost(error.message),
        };
        let response = request
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, &key)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => return LiveEnd::Lost(network_error(&session.base, &error).message),
        };
        if response.status() != StatusCode::SWITCHING_PROTOCOLS {
            return match check(response).await {
                Err(error) if error.is(HostingError::SIGNED_OUT) => LiveEnd::SignedOut,
                Err(error) => LiveEnd::Lost(error.message),
                Ok(_) => LiveEnd::Lost("The address does not allow a live connection.".into()),
            };
        }
        let accept = response.headers().get(header::SEC_WEBSOCKET_ACCEPT).and_then(|value| value.to_str().ok());
        if accept != Some(websocket::accept_for(&key).as_str()) {
            return LiveEnd::Lost("The address does not allow a live connection.".into());
        }
        let stream = match response.upgrade().await {
            Ok(stream) => stream,
            Err(error) => return LiveEnd::Lost(network_error(&session.base, &error).message),
        };

        *was_live = true;
        hosting.set_connection(session, HostingConnection::Live);
        self.hosting_refresh_me(session);

        let (read, write) = tokio::io::split(stream);
        let (pong, mut pongs) = mpsc::unbounded_channel::<Vec<u8>>();
        let mut watching = session.watching.subscribe();
        if watching.borrow().is_some() {
            watching.mark_changed();
        }

        let reading = async move {
            let mut reader = websocket::Reader::new(read);
            loop {
                match tokio::time::timeout(SILENCE_LIMIT, reader.next()).await {
                    Err(_) => return LiveEnd::Lost("The hosting stopped answering.".into()),
                    Ok(Err(error)) => {
                        log::debug!("Live connection to the hosting ended: {error}");
                        return LiveEnd::Lost("The connection to the hosting was lost.".into());
                    },
                    Ok(Ok(Incoming::Pong)) => {},
                    Ok(Ok(Incoming::Ping(payload))) => _ = pong.send(payload),
                    Ok(Ok(Incoming::Close(Some(CLOSED_SIGNED_OUT)))) => return LiveEnd::SignedOut,
                    Ok(Ok(Incoming::Close(Some(CLOSED_RESTARTING)))) => return LiveEnd::Restarting,
                    Ok(Ok(Incoming::Close(_))) => return LiveEnd::Lost("The hosting closed the connection.".into()),
                    Ok(Ok(Incoming::Message(message))) => match serde_json::from_slice::<ServerMessage>(&message) {
                        Ok(ServerMessage::Unknown) => {},
                        Ok(message) => hosting.send.send(MessageToFrontend::Hosting(HostingEvent::Message(message))),
                        Err(error) => log::warn!("Unable to read a message from the hosting: {error}"),
                    },
                }
            }
        };
        let writing = async move {
            let mut writer = websocket::Writer::new(write);
            loop {
                let sent = tokio::select! {
                    Some(payload) = pongs.recv() => writer.pong(&payload).await,
                    Ok(()) = watching.changed() => {
                        let message = match watching.borrow_and_update().clone() {
                            Some(server_id) => ClientMessage::WatchConsole { server_id },
                            None => ClientMessage::UnwatchConsole,
                        };
                        match serde_json::to_string(&message) {
                            Ok(text) => writer.text(&text).await,
                            Err(_) => Ok(()),
                        }
                    },
                    else => Ok(()),
                };
                if sent.is_err() {
                    return LiveEnd::Lost("The connection to the hosting was lost.".into());
                }
            }
        };
        tokio::select! {
            end = reading => end,
            end = writing => end,
        }
    }

    /// The rights of the account may have changed since the last time
    fn hosting_refresh_me(self: &Arc<Self>, session: &Arc<Session>) {
        let state = self.clone();
        let session = session.clone();
        tokio::spawn(async move {
            let Ok(bytes) = state.hosting_call(HostingMethod::Get, "/me", None).await else { return };
            let Ok(me) = serde_json::from_slice::<Me>(&bytes) else { return };
            let hosting = &state.hosting;
            if !hosting.is_current(&session) {
                return;
            }
            let changed = {
                let mut saved = hosting.saved.lock();
                let account = saved.get();
                let changed = account.is_admin != me.is_admin || account.name.as_ref() != Some(&me.name);
                if changed {
                    saved.modify(|saved| {
                        saved.is_admin = me.is_admin;
                        saved.name = Some(me.name);
                    });
                }
                changed
            };
            if changed {
                hosting.set_connection(&session, HostingConnection::Live);
            }
        });
    }

    pub fn hosting_watch_console(&self, server: Option<Arc<str>>) {
        if let Ok(session) = self.hosting.current() {
            session.watching.send_replace(server);
        }
    }

    pub fn hosting_account(&self) -> HostingAccount {
        self.hosting.saved.lock().get().clone()
    }

    pub fn hosting_remember_instance(&self, server: Arc<str>, instance: Option<Arc<str>>, played: bool, mods: Option<Vec<Arc<str>>>) {
        self.hosting.saved.lock().modify(|saved| {
            if played {
                saved.last_played = Some(server.clone());
            }
            // Another instance has other mods
            if saved.instances.get(&server) != instance.as_ref() {
                saved.server_mods.remove(&server);
            }
            if let Some(mods) = mods {
                saved.server_mods.insert(server.clone(), mods);
            }
            match instance {
                Some(instance) => _ = saved.instances.insert(server, instance),
                None => _ = saved.instances.remove(&server),
            }
        });
    }

    async fn hosting_send(&self, session: &Arc<Session>, request: reqwest::RequestBuilder) -> Result<reqwest::Response, HostingError> {
        let response = request.send().await.map_err(|error| network_error(&session.base, &error))?;
        let result = check(response).await;
        if result.as_ref().is_err_and(|error| error.is(HostingError::SIGNED_OUT)) {
            let live = session.live.lock().take();
            if let Some(live) = live {
                live.abort();
            }
            self.hosting_session_ended(session).await;
        }
        result
    }

    pub async fn hosting_call(&self, method: HostingMethod, path: &str, body: Option<String>) -> Result<Vec<u8>, HostingError> {
        let session = self.hosting.current()?;
        let mut request = self.hosting.request(&session, http_method(method), path)?;
        if let Some(body) = body {
            request = request.header(header::CONTENT_TYPE, "application/json").body(body);
        }
        let response = self.hosting_send(&session, request).await?;
        let bytes = response.bytes().await.map_err(|error| network_error(&session.base, &error))?;
        Ok(bytes.to_vec())
    }

    pub async fn hosting_upload(&self, method: HostingMethod, path: &str, file: &Path) -> Result<Vec<u8>, HostingError> {
        let session = self.hosting.current()?;
        let failed = |error: std::io::Error| HostingError::new(HostingError::FILE, format!("Could not read {}: {error}", file.display()));
        let source = tokio::fs::File::open(file).await.map_err(failed)?;
        let length = source.metadata().await.map_err(failed)?.len();
        self.hosting_send_file(&session, method, path, length, source.into()).await
    }

    async fn hosting_send_file(
        &self, session: &Arc<Session>, method: HostingMethod, path: &str, length: u64, content: reqwest::Body,
    ) -> Result<Vec<u8>, HostingError> {
        let request = self.hosting.request(session, http_method(method), path)?
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, length)
            .body(content);
        let response = self.hosting_send(session, request).await?;
        let bytes = response.bytes().await.map_err(|error| network_error(&session.base, &error))?;
        Ok(bytes.to_vec())
    }

    /// The hosting doesn't know our plugins, so the launcher downloads them and uploads them like any other file.
    pub async fn hosting_add_plugin(
        &self, server: &str, plugin: UnluckyPlugin, minecraft_version: &str, overwrite: bool,
    ) -> Result<(), HostingError> {
        let session = self.hosting.current()?;
        let failed = |error: ContentInstallError| {
            HostingError::new(HostingError::FILE, format!("Could not download Unlucky {}: {error}", plugin.name()))
        };
        let releases = self.meta.fetch(UnluckyPluginReleasesMetadataItem(plugin)).await.map_err(|error| failed(error.into()))?;
        let asset = plugin.jar_for(&releases, minecraft_version).ok_or_else(|| {
            HostingError::new(HostingError::NO_PLUGIN, format!("Unlucky {} has no version for Minecraft {minecraft_version}", plugin.name()))
        })?;
        let data = self.download_github_asset(asset, |_| {}).await.map_err(failed)?;
        let name: String = url::form_urlencoded::byte_serialize(asset.name.as_bytes()).collect();
        let path = format!("/servers/{server}/mods/upload?name={name}&overwrite={overwrite}");
        self.hosting_send_file(&session, HostingMethod::Post, &path, data.len() as u64, data.into()).await.map(drop)
    }

    pub async fn hosting_download(&self, path: &str, to: &Path) -> Result<(), HostingError> {
        let session = self.hosting.current()?;
        let request = self.hosting.request(&session, Method::GET, path)?;
        let response = self.hosting_send(&session, request).await?;

        let mut name = std::ffi::OsString::from(".");
        name.push(to.file_name().unwrap_or_default());
        name.push(format!(".{}.part", uuid::Uuid::new_v4().simple()));
        let partial = to.with_file_name(name);

        let result = write_body(&session.base, response, &partial, to).await;
        if result.is_err() {
            _ = tokio::fs::remove_file(&partial).await;
        }
        result
    }
}

async fn write_body(base: &Url, response: reqwest::Response, partial: &Path, to: &Path) -> Result<(), HostingError> {
    let failed = |error: std::io::Error| HostingError::new(HostingError::FILE, format!("Could not save {}: {error}", to.display()));
    let mut file = tokio::fs::File::create(partial).await.map_err(failed)?;
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|error| network_error(base, &error))?;
        file.write_all(&chunk).await.map_err(failed)?;
    }
    file.sync_all().await.map_err(failed)?;
    drop(file);
    tokio::fs::rename(partial, to).await.map_err(failed)
}

fn http_method(method: HostingMethod) -> Method {
    match method {
        HostingMethod::Get => Method::GET,
        HostingMethod::Post => Method::POST,
        HostingMethod::Put => Method::PUT,
        HostingMethod::Patch => Method::PATCH,
        HostingMethod::Delete => Method::DELETE,
    }
}

fn signed_out() -> HostingError {
    HostingError::new(HostingError::SIGNED_OUT, "You are signed out of your hosting. Sign in again.")
}

/// `path` starts with a slash and may have a query. It always stays on the address the user signed in to.
fn api_url(base: &Url, path: &str) -> Result<Url, HostingError> {
    let wrong = || HostingError::new(HostingError::NETWORK, "That is not a valid address.");
    let url = Url::parse(&format!("{}api/v1{path}", base.as_str())).map_err(|_| wrong())?;
    if url.origin() != base.origin() || !url.path().starts_with("/api/v1/") {
        return Err(wrong());
    }
    Ok(url)
}

fn shown_address(base: &Url) -> Arc<str> {
    let host = base.host_str().unwrap_or_default();
    match base.port() {
        Some(port) => format!("{host}:{port}").into(),
        None => host.into(),
    }
}

fn session_token(headers: &header::HeaderMap) -> Option<String> {
    headers.get_all(header::SET_COOKIE).iter().find_map(|cookie| {
        let (name, value) = cookie.to_str().ok()?.split(';').next()?.split_once('=')?;
        (name.trim() == SESSION_COOKIE && !value.is_empty()).then(|| value.trim().to_owned())
    })
}

async fn check(response: reqwest::Response) -> Result<reqwest::Response, HostingError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status.is_redirection() {
        let to = response.headers().get(header::LOCATION).and_then(|to| to.to_str().ok()).unwrap_or("another address");
        return Err(HostingError::new(HostingError::NOT_HOSTING, format!("The address redirects to {to}. Use that one instead.")));
    }
    let signing_in = response.url().path().ends_with("/login");
    let body = response.bytes().await.unwrap_or_default();
    let error = serde_json::from_slice::<ApiErrorBody>(&body).ok().map(|body| body.error);
    if status == StatusCode::UNAUTHORIZED && !signing_in {
        return Err(signed_out());
    }
    Err(match error {
        Some(error) => HostingError { code: error.code, message: error.message },
        None => HostingError::new(HostingError::NETWORK, format!("The hosting answered with an error ({status}).")),
    })
}

fn network_error(base: &Url, error: &reqwest::Error) -> HostingError {
    let address = shown_address(base);
    let message = if error.is_connect() || error.is_timeout() {
        format!("Could not reach {address}. Check that the hosting is running and that you are on the same network.")
    } else {
        let mut cause: &dyn std::error::Error = error;
        while let Some(source) = cause.source() {
            cause = source;
        }
        format!("The connection to {address} failed: {cause}")
    };
    HostingError::new(HostingError::NETWORK, message)
}

/// Finds the hosting before the password is sent anywhere
async fn find_hosting(client: &reqwest::Client, address: &str) -> Result<Url, HostingError> {
    let candidates = candidates(address)?;
    let mut problem = None;
    for base in &candidates.urls {
        match tokio::time::timeout(Duration::from_secs(8), ask_health(client, base)).await {
            Ok(Ok(())) => return Ok(base.clone()),
            // An address that answered says more than one that didn't
            Ok(Err(error)) if error.is(HostingError::NOT_HOSTING) => problem = Some(error),
            Ok(Err(error)) => _ = problem.get_or_insert(error),
            Err(_) => _ = problem.get_or_insert_with(|| HostingError::new(HostingError::NETWORK, format!(
                "{} does not answer. Check that the hosting is running and that you are on the same network.", shown_address(base)))),
        }
    }
    let mut problem = problem.unwrap_or_else(|| HostingError::new(HostingError::NETWORK, "Write the address of your hosting."));
    if candidates.only_encrypted {
        problem.message = format!("{} Only HTTPS was tried, because this address is not on your network.", problem.message).into();
    }
    Err(problem)
}

async fn ask_health(client: &reqwest::Client, base: &Url) -> Result<(), HostingError> {
    let other = || HostingError::new(HostingError::NOT_HOSTING, format!("Something else than Unlucky Hosting runs on {}.", shown_address(base)));
    let response = client.get(api_url(base, "/health")?).send().await.map_err(|error| network_error(base, &error))?;
    if !response.status().is_success() && !response.status().is_redirection() {
        return Err(other());
    }
    let health: Health = check(response).await?.json().await.map_err(|_| other())?;
    log::info!("Found Unlucky Hosting {} (protocol {}, {})", health.version, health.protocol, health.status);
    Ok(())
}

struct Candidates {
    urls: Vec<Url>,
    /// Plain HTTP was left out, so that the password doesn't go through the internet unprotected
    only_encrypted: bool,
}

fn candidates(address: &str) -> Result<Candidates, HostingError> {
    let invalid = || HostingError::new(HostingError::NETWORK, "That is not a valid address. Use something like 192.168.1.10:30253.");
    let address = address.trim();
    if address.is_empty() {
        return Err(HostingError::new(HostingError::NETWORK, "Write the address of your hosting."));
    }

    let chosen_scheme = address.contains("://");
    let parsed = if chosen_scheme { Url::parse(address) } else { Url::parse(&format!("http://{address}")) }.map_err(|_| invalid())?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(invalid());
    }
    let host = parsed.host().ok_or_else(invalid)?;
    let build = |scheme: &str, port: Option<u16>| {
        let port = port.map(|port| format!(":{port}")).unwrap_or_default();
        Url::parse(&format!("{scheme}://{host}{port}/")).map_err(|_| invalid())
    };

    let port = parsed.port();
    let near = is_near(&host);
    let urls = match (chosen_scheme, port) {
        (true, Some(port)) => vec![build(parsed.scheme(), Some(port))?],
        (true, None) => vec![build(parsed.scheme(), None)?, build(parsed.scheme(), Some(DEFAULT_PORT))?],
        (false, Some(port)) if near => vec![build("http", Some(port))?, build("https", Some(port))?],
        (false, None) if near => vec![build("http", Some(DEFAULT_PORT))?, build("https", None)?, build("http", None)?],
        (false, Some(port)) => vec![build("https", Some(port))?],
        (false, None) => vec![build("https", None)?, build("https", Some(DEFAULT_PORT))?],
    };
    Ok(Candidates { urls, only_encrypted: !chosen_scheme && !near })
}

/// On this computer, in the home network or in Tailscale, where the hosting speaks plain HTTP
fn is_near(host: &Host<&str>) -> bool {
    match host {
        Host::Ipv4(ip) => is_near_ipv4(*ip),
        Host::Ipv6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => is_near_ipv4(ip),
            None => IpAddr::V6(*ip).is_loopback() || (ip.segments()[0] & 0xFE00) == 0xFC00 || (ip.segments()[0] & 0xFFC0) == 0xFE80,
        },
        Host::Domain(domain) => {
            let domain = domain.trim_end_matches('.').to_ascii_lowercase();
            !domain.contains('.') || [".local", ".lan", ".home.arpa", ".internal", ".localhost", ".ts.net"].iter().any(|end| domain.ends_with(end))
        },
    }
}

fn is_near_ipv4(ip: Ipv4Addr) -> bool {
    // 100.64.0.0/10 is what Tailscale uses
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || (ip.octets()[0] == 100 && (ip.octets()[1] & 0xC0) == 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tried(address: &str) -> Vec<String> {
        candidates(address).unwrap().urls.iter().map(|url| url.to_string()).collect()
    }

    #[test]
    fn home_addresses_use_the_port_of_the_hosting() {
        assert_eq!(tried(" 192.168.1.10 ")[0], "http://192.168.1.10:30253/");
        assert_eq!(tried("nas:8080")[0], "http://nas:8080/");
        assert_eq!(tried("100.100.1.2:30253/login")[0], "http://100.100.1.2:30253/");
        assert_eq!(tried("http://example.com:5000"), ["http://example.com:5000/"]);
    }

    #[test]
    fn the_password_is_not_sent_unprotected_to_the_internet() {
        for address in ["hosting.example.com", "8.8.8.8", "100.200.1.1:30253", "hosting.example.com:30253"] {
            let candidates = candidates(address).unwrap();
            assert!(candidates.only_encrypted);
            assert!(candidates.urls.iter().all(|url| url.scheme() == "https"), "{address}");
        }
        assert!(candidates("ftp://nas").is_err());
        assert!(candidates("http://me:secret@nas").is_err());
    }

    #[test]
    fn requests_never_leave_the_hosting() {
        let base = Url::parse("http://nas:30253/").unwrap();
        assert_eq!(api_url(&base, "/servers?x=1").unwrap().as_str(), "http://nas:30253/api/v1/servers?x=1");
        assert!(api_url(&base, "/../../other").is_err());
    }

    #[test]
    fn finds_the_token_among_cookies() {
        let mut headers = header::HeaderMap::new();
        headers.append(header::SET_COOKIE, "other=1; Path=/".parse().unwrap());
        headers.append(header::SET_COOKIE, "uh_session=abc-123; Path=/; HttpOnly".parse().unwrap());
        assert_eq!(session_token(&headers).as_deref(), Some("abc-123"));
    }
}
