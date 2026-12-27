//! Sends the mods and configs of an instance to a new or an existing server.

use std::{path::{Path, PathBuf}, sync::Arc, time::Duration};

use bridge::{handle::BackendHandle, instance::{ContentFolder, InstanceID}, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, Sizable, StyledExt, h_flex, notification::NotificationType, spinner::Spinner, v_flex,
};
use rustc_hash::{FxHashMap, FxHashSet};
use schema::{
    hosting::{
        CreateBackupBody, FileKind, HostingError, HostingMethod, HostingRole, JobStarted, ModList, ModSide, NewFileBody, NewServerBody, Server,
        ServerMod, ServerState, Software,
    },
    loader::Loader,
};
use serde::de::IgnoredAny;

use super::{
    Tone, actions::{self, Target}, job_progress, local_mods::{LocalMod, Origin, local_mods}, new_server::{NewServerForm, Preset, back_button, choice, install},
    notice, play::{fits, has_mods}, servers_page::open_server, shared,
};
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox};
use crate::{
    component::{empty_state::EmptyState, section::{lavender_button, panel, section_header}},
    entity::{DataEntities, hosting::{call, encode, json, upload, wait_for_job}, instance::InstanceEntry},
    icon::UnluckyIcon,
    notifications::notify,
    pages::page::Page,
    root, ui::PageType,
};

/// Folders inside of a config folder, more than this is no config
const MAX_DEPTH: usize = 12;
const STOP_SECONDS: usize = 180;

#[derive(Clone, PartialEq, Eq)]
enum Destination {
    New,
    Server(Arc<str>),
}

/// What the picked server already has instead of a mod
#[derive(Debug, Clone, PartialEq, Eq)]
enum OnServer {
    Nothing,
    SameFile,
    /// Files with another version of the mod
    Other(Vec<Arc<str>>),
}

struct ModRow {
    title: SharedString,
    file: Arc<str>,
    side: ModSide,
    /// None when Minecraft has not downloaded the file yet
    path: Option<PathBuf>,
    /// None until the user decides
    picked: Option<bool>,
    local: LocalMod,
    on_server: OnServer,
}

impl ModRow {
    fn is_picked(&self) -> bool {
        self.path.is_some() && self.picked.unwrap_or(self.on_server != OnServer::SameFile && matches!(self.side, ModSide::Server | ModSide::Both))
    }
}

struct ConfigRow {
    name: String,
    path: PathBuf,
    is_folder: bool,
    picked: bool,
}

struct Picked {
    id: InstanceID,
    title: SharedString,
    loader: Loader,
    version: Arc<str>,
    folder: Arc<Path>,
    /// None while they are being read and sorted
    mods: Option<Vec<ModRow>>,
    configs: Vec<ConfigRow>,
    _content: Subscription,
}

struct Progress {
    text: SharedString,
    job: Option<Arc<str>>,
}

pub struct SendPage {
    data: DataEntities,
    instance: Option<Picked>,
    destination: Option<Destination>,
    form: Option<Entity<NewServerForm>>,
    server_mods: Option<Vec<ServerMod>>,
    /// Changes with every new question, late answers are thrown away
    request: usize,
    progress: Option<Progress>,
    problem: Option<SharedString>,
    _hosting: Subscription,
    _form: Option<Subscription>,
}

/// Everything one sending needs, the page may be closed in the meantime.
struct Parcel {
    backend: BackendHandle,
    executor: BackgroundExecutor,
    destination: Result<Arc<str>, NewServerBody>,
    mods: Vec<(Arc<str>, PathBuf)>,
    replaced: Vec<Arc<str>>,
    configs: Vec<PathBuf>,
    instance: SharedString,
}

/// One mod can be in the folder and in a modpack too, the server would refuse both. The one in the folder wins.
fn without_twins(mods: Vec<LocalMod>) -> Vec<LocalMod> {
    let mut mods: Vec<LocalMod> = mods.into_iter().filter(|item| item.enabled && item.file.ends_with(".jar")).collect();
    mods.sort_by_key(|item| matches!(item.origin, Origin::Modpack { .. }));
    let (mut ids, mut files) = (FxHashSet::default(), FxHashSet::default());
    mods.retain(|item| {
        let new_file = files.insert(item.file.clone());
        item.mod_id.clone().is_none_or(|id| ids.insert(id)) && new_file
    });
    mods.sort_by_key(|item| item.title().to_lowercase());
    mods
}

/// `sent` has all mods of the instance, two of them can come from the same project and both belong there.
fn on_server(local: &LocalMod, sent: &FxHashSet<Arc<str>>, server: &[ServerMod]) -> OnServer {
    let others: Vec<Arc<str>> = server.iter()
        .filter(|item| !sent.contains(&item.file) && local.is_same_project(item)).map(|item| item.file.clone()).collect();
    if !others.is_empty() {
        OnServer::Other(others)
    } else if server.iter().any(|item| item.file == local.file) {
        OnServer::SameFile
    } else {
        OnServer::Nothing
    }
}

fn read_configs(folder: &Path) -> Vec<ConfigRow> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut configs: Vec<ConfigRow> = entries.flatten().filter_map(|entry| {
        let kind = entry.file_type().ok()?;
        (kind.is_dir() || kind.is_file()).then(|| ConfigRow {
            name: entry.file_name().to_string_lossy().into_owned(), path: entry.path(), is_folder: kind.is_dir(), picked: false,
        })
    }).collect();
    configs.sort_by_key(|config| (!config.is_folder, config.name.to_lowercase()));
    configs
}

/// Folders on the server to create, parents first, and the files with the folder each belongs to
type Tree = (Vec<(String, String)>, Vec<(String, PathBuf)>);

fn config_tree(configs: &[PathBuf]) -> std::io::Result<Tree> {
    fn add(path: &Path, parent: &str, depth: usize, tree: &mut Tree) -> std::io::Result<()> {
        // Links could lead anywhere on this computer
        let kind = std::fs::symlink_metadata(path)?.file_type();
        let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else { return Ok(()) };
        if kind.is_file() {
            tree.1.push((parent.to_string(), path.to_path_buf()));
        } else if kind.is_dir() && depth < MAX_DEPTH {
            tree.0.push((parent.to_string(), name.clone()));
            let inside = format!("{parent}/{name}");
            for entry in std::fs::read_dir(path)? {
                add(&entry?.path(), &inside, depth + 1, tree)?;
            }
        }
        Ok(())
    }
    let mut tree = (vec![(String::new(), "config".to_string())], Vec::new());
    for config in configs {
        add(config, "config", 0, &mut tree)?;
    }
    Ok(tree)
}

/// The first start of a new server made a world without the mods. Nobody has played there yet, so the mods get a fresh one.
async fn clear_world(backend: &BackendHandle, server: &str, executor: &BackgroundExecutor) -> Result<(), HostingError> {
    for second in 0..STOP_SECONDS {
        let state = call::<Server>(backend.clone(), HostingMethod::Get, format!("/servers/{server}"), None).await?.process_state;
        if !state.is_on() {
            let target = format!("/servers/{server}/files?path=world");
            return match call::<IgnoredAny>(backend.clone(), HostingMethod::Delete, target, None).await {
                Err(error) if !error.is("not-found") => Err(error),
                _ => Ok(()),
            };
        }
        if second == 0 && state != ServerState::Stopping {
            call::<IgnoredAny>(backend.clone(), HostingMethod::Post, format!("/servers/{server}/stop"), None).await?;
        }
        executor.timer(Duration::from_secs(1)).await;
    }
    Err(HostingError::new(HostingError::JOB, t::hosting::send::still_stopping()))
}

fn software_of(loader: Loader) -> Option<Software> {
    match loader {
        Loader::Fabric => Some(Software::Fabric),
        Loader::NeoForge => Some(Software::Neoforge),
        Loader::Forge => Some(Software::Forge),
        Loader::Quilt | Loader::Vanilla => None,
    }
}

fn can_send(entry: &InstanceEntry) -> bool {
    entry.name != schema::quickplay::INSTANCE_NAME && software_of(entry.configuration.loader).is_some()
}

impl Parcel {
    /// Returns the server and whether everything arrived. `report` gets what is going on and the job to follow.
    async fn send(self, report: impl Fn(SharedString, Option<Arc<str>>), installed: impl FnOnce(&Arc<str>)) -> Result<Arc<str>, HostingError> {
        let backend = self.backend;
        let server = match self.destination {
            Ok(server) => {
                report(t::hosting::send::backing_up().into(), None);
                let note = t::hosting::send::backup_note(&self.instance).chars().take(200).collect::<String>();
                let started = call::<JobStarted>(
                    backend.clone(), HostingMethod::Post, format!("/servers/{server}/backups"), json(&CreateBackupBody { note: note.into() }),
                ).await?;
                if let Some(job) = started.job_id {
                    report(t::hosting::send::backing_up().into(), Some(job.clone()));
                    wait_for_job(backend.clone(), &job, self.executor.clone()).await?;
                }
                server
            },
            Err(body) => {
                report(t::hosting::create::installing().into(), None);
                let server = install(backend.clone(), body, self.executor.clone(), |started| {
                    report(t::hosting::create::installing().into(), Some(started.job_id.clone()));
                }).await?;
                installed(&server);
                report(t::hosting::send::clearing_world().into(), None);
                clear_world(&backend, &server, &self.executor).await?;
                server
            },
        };
        let configs = self.configs;
        let (folders, files) = self.executor.spawn(async move { config_tree(&configs) }).await
            .map_err(|error| HostingError::new(HostingError::FILE, error.to_string()))?;

        let count = self.mods.len();
        for (index, (name, path)) in self.mods.into_iter().enumerate() {
            report(t::hosting::send::sending_mod(index + 1, count, &name).into(), None);
            let target = format!("/servers/{server}/mods/upload?name={}&overwrite=true", encode(&name));
            upload(backend.clone(), HostingMethod::Post, target, path).await?;
        }
        // Only now, so a failed upload never leaves the server without the mod
        for file in self.replaced {
            let target = format!("/servers/{server}/mods?file={}", encode(&file));
            call::<IgnoredAny>(backend.clone(), HostingMethod::Delete, target, None).await?;
        }
        if !files.is_empty() {
            for (path, name) in folders {
                let body = NewFileBody { path: path.into(), name: name.into(), kind: FileKind::Folder };
                match call::<IgnoredAny>(backend.clone(), HostingMethod::Post, format!("/servers/{server}/files/new"), json(&body)).await {
                    Err(error) if !error.is("file-exists") => return Err(error),
                    _ => {},
                }
            }
            let count = files.len();
            for (index, (folder, path)) in files.into_iter().enumerate() {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                report(t::hosting::send::sending_config(index + 1, count, &name).into(), None);
                let target = format!("/servers/{server}/files/upload?path={}&name={}&overwrite=true", encode(&folder), encode(&name));
                upload(backend.clone(), HostingMethod::Post, target, path).await?;
            }
        }
        Ok(server)
    }
}

impl SendPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _hosting = cx.observe_in(&data.hosting, window, |page, _, window, cx| page.follow_servers(window, cx));
        Self {
            data: data.clone(), instance: None, destination: None, form: None, server_mods: None, request: 0,
            progress: None, problem: None, _hosting, _form: None,
        }
    }

    fn pick_instance(&mut self, id: InstanceID, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.data.instances.read(cx).entries.get(&id).map(|entry| entry.read(cx)) else { return };
        let content = entry.content[ContentFolder::Mods].clone();
        let states = entry.content_states.clone();
        let folder = entry.dot_minecraft_folder.clone();
        let picked = Picked {
            id,
            title: entry.title.clone(),
            loader: entry.configuration.loader,
            version: entry.configuration.minecraft_version.as_str().into(),
            folder: folder.clone(),
            mods: None,
            configs: Vec::new(),
            _content: cx.observe_in(&content, window, |page, _, window, cx| page.sort_mods(window, cx)),
        };
        self.instance = Some(picked);
        self.problem = None;
        states.observe(ContentFolder::Mods);
        self.sort_mods(window, cx);
        let read = cx.background_spawn(async move { read_configs(&folder.join("config")) });
        cx.spawn(async move |page, cx| {
            let configs = read.await;
            _ = page.update(cx, |page, cx| {
                if let Some(instance) = page.instance.as_mut().filter(|instance| instance.id == id) {
                    instance.configs = configs;
                    cx.notify();
                }
            });
        }).detach();
        let first = if self.data.hosting.read(cx).is_admin() {
            Some(Destination::New)
        } else {
            self.targets(cx).first().map(|server| Destination::Server(server.id.clone()))
        };
        if let Some(first) = first {
            self.pick_destination(first, window, cx);
        }
        cx.notify();
    }

    /// The servers this instance can be sent to
    fn targets(&self, cx: &App) -> Vec<Server> {
        let hosting = self.data.hosting.read(cx);
        let entry = self.instance.as_ref().and_then(|instance| self.data.instances.read(cx).entries.get(&instance.id));
        let (Some(entry), Some(servers)) = (entry, &hosting.servers) else { return Vec::new() };
        let entry = entry.read(cx);
        servers.iter().filter(|server| server.role >= HostingRole::Manager && has_mods(server) && fits(entry, server)).cloned().collect()
    }

    fn follow_servers(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // A server that is gone can't stay picked
        if let Some(Destination::Server(id)) = &self.destination && self.progress.is_none() && self.data.hosting.read(cx).server(id).is_none() {
            self.destination = None;
            self.server_mods = None;
        }
        cx.notify();
    }

    fn pick_destination(&mut self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        let Some(instance) = &self.instance else { return };
        self.request += 1;
        self.problem = None;
        self.server_mods = None;
        match &destination {
            Destination::New => {
                let Some(software) = software_of(instance.loader) else { return };
                let preset = Preset { software, mc_version: instance.version.clone(), name: instance.title.clone() };
                let form = cx.new(|cx| NewServerForm::new(self.data.backend_handle.clone(), Some(preset), window, cx));
                self._form = Some(cx.observe(&form, |_, _, cx| cx.notify()));
                self.form = Some(form);
                self.server_mods = Some(Vec::new());
            },
            Destination::Server(id) => {
                (self.form, self._form) = (None, None);
                let this_request = self.request;
                let request = call::<ModList>(self.data.backend_handle.clone(), HostingMethod::Get, format!("/servers/{id}/mods"), None);
                cx.spawn(async move |page, cx| {
                    let answer = request.await;
                    _ = page.update(cx, |page, cx| {
                        if page.request != this_request {
                            return;
                        }
                        match answer {
                            Ok(list) => page.server_mods = Some(list.items),
                            Err(error) => page.problem = Some(shared(&error.message)),
                        }
                        page.compare();
                        cx.notify();
                    });
                }).detach();
            },
        }
        self.destination = Some(destination);
        self.compare();
        cx.notify();
    }

    fn compare(&mut self) {
        let server = self.server_mods.as_deref().unwrap_or_default();
        let Some(mods) = self.instance.as_mut().and_then(|instance| instance.mods.as_mut()) else { return };
        let sent = mods.iter().map(|row| row.file.clone()).collect();
        for row in mods {
            row.on_server = on_server(&row.local, &sent, server);
        }
    }

    /// The backend finds the files and tells which side each mod is for.
    fn sort_mods(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(instance) = &self.instance else { return };
        // What is being sent must not change under the user's hands
        if self.progress.is_some() {
            return;
        }
        let id = instance.id;
        let folder = instance.folder.clone();
        let Some(mods) = self.data.instances.read(cx).entries.get(&id)
            .and_then(|entry| entry.read(cx).content[ContentFolder::Mods].read(cx).as_deref().map(local_mods)) else { return };
        let mods = without_twins(mods);
        let (channel, receive) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::HostingSortMods { files: mods.iter().map(|item| item.source(&folder)).collect(), channel });
        cx.spawn(async move |page, cx| {
            let Ok(sorted) = receive.await else { return };
            _ = page.update(cx, |page, cx| {
                let Some(instance) = page.instance.as_mut().filter(|instance| instance.id == id) else { return };
                let picked: FxHashMap<Arc<str>, bool> = instance.mods.iter().flatten()
                    .filter_map(|row| Some((row.file.clone(), row.picked?))).collect();
                instance.mods = Some(mods.into_iter().zip(sorted).map(|(local, (path, side))| ModRow {
                    title: local.title(), file: local.file.clone(), side, path, picked: picked.get(&local.file).copied(), local, on_server: OnServer::Nothing,
                }).collect());
                page.compare();
                cx.notify();
            });
        }).detach();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(instance), Some(destination), None) = (&self.instance, &self.destination, &self.progress) else { return };
        let destination = match destination {
            Destination::Server(id) => Ok(id.clone()),
            Destination::New => match self.form.as_ref().and_then(|form| form.read(cx).body(cx)) {
                Some(body) => Err(body),
                None => return,
            },
        };
        let picked = || instance.mods.iter().flatten().filter(|row| row.is_picked());
        let parcel = Parcel {
            backend: self.data.backend_handle.clone(),
            executor: cx.background_executor().clone(),
            destination,
            mods: picked().filter_map(|row| Some((row.file.clone(), row.path.clone()?))).collect(),
            replaced: picked().filter_map(|row| match &row.on_server {
                OnServer::Other(files) => Some(files.clone()),
                _ => None,
            }).flatten().collect(),
            configs: instance.configs.iter().filter(|config| config.picked).map(|config| config.path.clone()).collect(),
            instance: instance.title.clone(),
        };
        let is_new = parcel.destination.is_err();
        let title = instance.title.clone();
        let data = self.data.clone();
        self.progress = Some(Progress { text: t::hosting::create::preparing().into(), job: None });
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |page, cx| {
            let report = {
                let (page, cx) = (page.clone(), cx.clone());
                move |text, job| {
                    _ = page.update(&mut cx.clone(), |page, cx| {
                        page.progress = Some(Progress { text, job });
                        cx.notify();
                    });
                }
            };
            let installed = {
                let (page, mut cx) = (page.clone(), cx.clone());
                move |id: &Arc<str>| {
                    // Another try continues with the server that is there now
                    _ = page.update_in(&mut cx, |page, window, cx| page.pick_destination(Destination::Server(id.clone()), window, cx));
                }
            };
            let answer = parcel.send(report, installed).await;
            _ = cx.update(|window, cx| {
                match &answer {
                    Ok(id) => {
                        notify(window, NotificationType::Success, t::hosting::send::done(&title), cx);
                        let server = data.hosting.read(cx).server(id).cloned();
                        if let Some(server) = server.filter(|server| is_new || server.process_state.accepts_commands()) {
                            actions::begin(Target::new(&data, &server, cx), "restart", false, window, cx);
                        }
                    },
                    Err(error) => notify(window, NotificationType::Error, error.message.to_string(), cx),
                }
                // The page may be closed by now
                _ = page.update(cx, |page, cx| {
                    page.progress = None;
                    match answer {
                        Ok(id) => cx.defer_in(window, move |_, window, cx| open_server(&id, window, cx)),
                        Err(error) => {
                            // Some of it may have arrived already
                            if let Some(destination @ Destination::Server(_)) = page.destination.clone() {
                                page.pick_destination(destination, window, cx);
                            }
                            page.problem = Some(shared(&error.message));
                        },
                    }
                    cx.notify();
                });
            });
        }).detach();
    }

    fn render_instances(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut entries: Vec<_> = self.data.instances.read(cx).entries.values().map(|entry| entry.read(cx)).filter(|entry| can_send(entry)).collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.playtime.last_played_unix_ms));
        let theme = cx.theme();
        let rows: Vec<_> = entries.into_iter().map(|entry| {
            let id = entry.id;
            h_flex().id(entry.name.clone()).w_full().gap_3().px_3().py_2p5().rounded(theme.radius).border_1().border_color(theme.border).cursor_pointer()
                .hover(|row| row.bg(theme.accent).border_color(theme.primary))
                .role(Role::Button)
                .child(Icon::new(UnluckyIcon::Box).text_color(theme.primary))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(entry.title.clone()))
                    .child(div().text_xs().text_color(theme.muted_foreground)
                        .child(format!("{} {}", entry.configuration.loader.pretty_name(), entry.configuration.minecraft_version))))
                .child(Icon::new(UnluckyIcon::ChevronRight).small().text_color(theme.muted_foreground))
                .on_press(cx.listener(move |page, _, window, cx| page.pick_instance(id, window, cx)))
        }).collect();
        if rows.is_empty() {
            return EmptyState::new(UnluckyIcon::Box, t::hosting::send::no_instances()).hint(t::hosting::send::no_instances_hint()).into_any_element();
        }
        panel(theme).gap_3()
            .child(section_header(UnluckyIcon::Box, t::hosting::send::which(), Some(rows.len()), theme))
            .child(v_flex().w_full().gap_2().children(rows))
            .into_any_element()
    }

    fn render_targets(&self, cx: &mut Context<Self>) -> AnyElement {
        let targets = self.targets(cx);
        let is_admin = self.data.hosting.read(cx).is_admin();
        let theme = cx.theme().clone();
        if targets.is_empty() && !is_admin {
            return notice(Tone::Warning, t::hosting::send::no_target(), &theme).into_any_element();
        }
        let mut cards = Vec::new();
        if is_admin {
            cards.push(choice("new", t::hosting::create::title().into(), t::hosting::send::new_hint().into(), self.destination == Some(Destination::New),
                cx.listener(|page, _, window, cx| page.pick_destination(Destination::New, window, cx)), &theme));
        }
        for server in targets {
            let destination = Destination::Server(server.id.clone());
            let selected = self.destination.as_ref() == Some(&destination);
            cards.push(choice(shared(&server.id), t::hosting::send::update(&server.name).into(), t::hosting::send::update_hint().into(), selected,
                cx.listener(move |page, _, window, cx| if page.destination.as_ref() != Some(&destination) {
                    page.pick_destination(destination.clone(), window, cx);
                }), &theme).min_w(px(260.)));
        }
        h_flex().w_full().flex_wrap().gap_3().items_stretch().children(cards).into_any_element()
    }

    fn render_mods(&self, title: &'static str, hint: &'static str, sides: &[ModSide], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let rows: Vec<_> = self.instance.iter().filter_map(|instance| instance.mods.as_ref()).flatten().enumerate()
            .filter(|(_, row)| sides.contains(&row.side)).map(|(index, row)| {
                let label = match (&row.path, &row.on_server, row.side) {
                    (None, ..) => t::hosting::send::not_downloaded(),
                    (_, OnServer::SameFile, _) => t::hosting::send::already_there(),
                    (_, OnServer::Other(_), _) => t::hosting::send::replaces(),
                    (.., ModSide::Server) => t::hosting::send::side_server(),
                    (.., ModSide::Both) => t::hosting::send::side_both(),
                    (.., ModSide::Client) => t::hosting::send::side_client(),
                    (.., ModSide::Unknown) => t::hosting::send::side_unknown(),
                };
                h_flex().w_full().gap_2().justify_between()
                    .child(div().flex_1().min_w_0().overflow_hidden().child(Checkbox::new(("mod", index)).label(row.title.clone())
                        .checked(row.is_picked()).disabled(row.path.is_none())
                        .on_click(cx.listener(move |page, checked: &bool, _, cx| {
                            if let Some(row) = page.instance.as_mut().and_then(|instance| instance.mods.as_mut()?.get_mut(index)) {
                                row.picked = Some(*checked);
                                cx.notify();
                            }
                        }))))
                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(label))
            }).collect();
        panel(&theme).flex_1().min_w(px(260.)).gap_3()
            .child(v_flex()
                .child(h_flex().gap_2().child(div().font_medium().child(title)).child(div().text_sm().text_color(theme.muted_foreground).child(rows.len().to_string())))
                .child(div().text_sm().text_color(theme.muted_foreground).child(hint)))
            .child(v_flex().w_full().gap_2().children(rows))
    }

    fn render_configs(&self, instance: &Picked, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        panel(&theme).gap_3()
            .child(v_flex()
                .child(div().font_medium().child(t::hosting::send::configs()))
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::send::configs_hint())))
            .child(v_flex().w_full().gap_2().children(instance.configs.iter().enumerate().map(|(index, config)| {
                h_flex().w_full().gap_2().justify_between()
                    .child(Checkbox::new(("config", index)).label(format!("config/{}", config.name)).checked(config.picked)
                        .on_click(cx.listener(move |page, checked: &bool, _, cx| {
                            if let Some(config) = page.instance.as_mut().and_then(|instance| instance.configs.get_mut(index)) {
                                config.picked = *checked;
                                cx.notify();
                            }
                        })))
                    .child(div().text_xs().text_color(theme.muted_foreground)
                        .child(if config.is_folder { t::hosting::send::folder() } else { t::hosting::send::file() }))
            })))
    }

    fn render_footer(&self, instance: &Picked, cx: &mut Context<Self>) -> Div {
        let mods = instance.mods.iter().flatten().filter(|row| row.is_picked()).count();
        let configs = instance.configs.iter().filter(|config| config.picked).count();
        let server = match &self.destination {
            Some(Destination::Server(id)) => self.data.hosting.read(cx).server(id),
            _ => None,
        };
        let mut summary = t::hosting::send::summary(mods, configs);
        if self.destination == Some(Destination::New) {
            summary = format!("{summary} {}", t::hosting::send::fresh_world());
        }
        if let Some(server) = server.filter(|server| server.process_state.accepts_commands()) {
            summary = format!("{summary} {}", t::hosting::send::restarts(&server.name));
            if let Some(players) = server.players.filter(|players| players.online > 0) {
                summary = format!("{summary} {}", t::hosting::send::players(players.online as usize));
            }
        }
        let is_new = self.destination == Some(Destination::New);
        let ready = instance.mods.is_some() && self.server_mods.is_some() && match &self.destination {
            Some(Destination::New) => self.form.as_ref().is_some_and(|form| form.read(cx).body(cx).is_some()),
            Some(Destination::Server(_)) => mods + configs > 0,
            None => false,
        };
        let theme = cx.theme();
        let (muted, radius) = (theme.muted_foreground, theme.radius);
        let label = if is_new { t::hosting::send::install_and_send() } else { t::hosting::send::back_up_and_send() };
        h_flex().w_full().gap_3()
            .child(div().flex_1().min_w_0().text_sm().text_color(muted).child(summary))
            .child(Button::new("cancel").h(px(44.)).label(t::common::cancel()).on_click(|_, window, cx| root::switch_page(PageType::Servers, &[], window, cx)))
            .child(lavender_button("send", ready, cx.listener(|page, _, window, cx| page.start(window, cx)))
                .h(px(44.)).min_w(px(150.)).px_6().gap_2().rounded(radius).font_weight(FontWeight::BOLD)
                .child(Icon::new(UnluckyIcon::ArrowUp).small())
                .aria_label(label)
                .child(label))
    }
}

impl Page for SendPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        back_button()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for SendPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = v_flex().w_full().px_8().py_6().gap_6()
            .children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, &theme)));
        let Some(instance) = &self.instance else {
            return page.child(self.render_instances(cx));
        };
        let heading = h_flex().gap_2()
            .child(div().text_color(theme.muted_foreground).child(t::hosting::send::instance()))
            .child(div().font_medium().child(instance.title.clone()))
            .child(div().text_color(theme.muted_foreground).child(format!("· {} {}", instance.loader.pretty_name(), instance.version)))
            .when(self.progress.is_none(), |this| this.child(Button::new("other").small().label(t::hosting::send::other())
                .on_click(cx.listener(|page, _, _, cx| {
                    (page.instance, page.destination, page.form, page._form, page.problem) = (None, None, None, None, None);
                    cx.notify();
                }))));
        let page = page.child(heading);
        if let Some(progress) = &self.progress {
            let job = progress.job.as_ref().and_then(|id| self.data.hosting.read(cx).job(id));
            return page.child(panel(&theme).p_6().gap_4()
                .child(section_header(UnluckyIcon::ArrowUp, t::hosting::send::sending(), None, &theme))
                .child(match job {
                    Some(job) => job_progress(job, &theme).into_any_element(),
                    None => h_flex().gap_2().child(Spinner::new().small()).child(progress.text.clone()).into_any_element(),
                })
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::send::can_leave())));
        }
        let mods = if instance.mods.is_none() {
            h_flex().gap_2().child(Spinner::new().small()).child(t::hosting::send::sorting()).into_any_element()
        } else {
            h_flex().w_full().flex_wrap().gap_4().items_start()
                .child(self.render_mods(t::hosting::send::for_server(), t::hosting::send::for_server_hint(), &[ModSide::Server, ModSide::Both], cx))
                .child(self.render_mods(t::hosting::send::not_sure(), t::hosting::send::not_sure_hint(), &[ModSide::Unknown], cx))
                .child(self.render_mods(t::hosting::send::for_players(), t::hosting::send::for_players_hint(), &[ModSide::Client], cx))
                .into_any_element()
        };
        page.child(self.render_targets(cx))
            .children(self.form.clone())
            .child(mods)
            .when(!instance.configs.is_empty(), |page| page.child(self.render_configs(instance, cx)))
            .child(self.render_footer(instance, cx))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn sends_config_folders_with_parents_first() {
        let root = std::env::temp_dir().join(format!("unlucky-send-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("waystones/deep")).unwrap();
        std::fs::write(root.join("waystones/deep/a.toml"), "a").unwrap();
        std::fs::write(root.join("lithium.properties"), "b").unwrap();
        let tree = config_tree(&[root.join("waystones"), root.join("lithium.properties")]);
        std::fs::remove_dir_all(&root).unwrap();
        let (folders, files) = tree.unwrap();
        let folders: Vec<_> = folders.iter().map(|(parent, name)| format!("{parent}/{name}")).collect();
        assert_eq!(folders, ["/config", "config/waystones", "config/waystones/deep"]);
        let files: Vec<_> = files.iter().map(|(folder, path)| format!("{folder}/{}", path.file_name().unwrap().to_string_lossy())).collect();
        assert_eq!(files, ["config/waystones/deep/a.toml", "config/lithium.properties"]);
    }
}
