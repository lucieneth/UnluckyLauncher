//! Joining a server: pick an instance, match its mods with the server, wake the server and start Minecraft.

use std::{path::PathBuf, sync::Arc};

use bridge::{
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{ContentFolder, InstanceID, InstancePath, InstanceStatus},
    message::{EmbeddedOrRaw, MessageToBackend, QuickPlayLaunch},
    modal_action::ModalAction,
    safe_path::SafePath,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable, StyledExt, WindowExt, button::ButtonVariants, h_flex, notification::NotificationType,
    scroll::ScrollableElement, spinner::Spinner, v_flex,
};
use schema::{
    content::{ContentInstallReason, ContentSource},
    hosting::{HostingMethod, HostingRole, ModList, ModSource, Server, ServerMod, ServerState, Software, StartBody},
    loader::Loader,
};
use serde::de::IgnoredAny;

use crate::deck::pad::OnPress;
use crate::component::controls::Button;
use crate::{
    component::error_alert::ErrorAlert,
    entity::{DataEntities, hosting::{call, download, encode, json}, instance::{InstanceAddedEvent, InstanceEntry}},
    icon::UnluckyIcon,
    notifications::notify,
    pages::hosting::{actions::{self, Target}, has_plugins, local_mods::{LocalMod, Origin, local_mods}, mods::remote_icon, server_page::join_address, shared, software_line},
    root,
};

pub(super) fn loader_of(software: Software) -> Loader {
    match software {
        Software::Fabric => Loader::Fabric,
        Software::Forge => Loader::Forge,
        Software::Neoforge => Loader::NeoForge,
        _ => Loader::Vanilla,
    }
}

/// Plugins stay on the server, only mods have to be on both sides.
pub(super) fn has_mods(server: &Server) -> bool {
    !has_plugins(server.software) && loader_of(server.software) != Loader::Vanilla
}

/// Which instances can join this server
pub(super) fn fits(entry: &InstanceEntry, server: &Server) -> bool {
    entry.name != schema::quickplay::INSTANCE_NAME
        && server.mc_version.as_ref().is_none_or(|version| entry.configuration.minecraft_version.as_str() == &**version)
        && (!has_mods(server) || entry.configuration.loader == loader_of(server.software))
}

/// Numbers are positions in the lists that were compared
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Update { server: usize, local: usize },
    Add { server: usize },
    TurnOn { local: usize },
    TurnOff { local: usize },
}

/// `from_server` are the files this launcher added because of the server. An instance that is new gets
/// everything that can run in the game, the user's own instance only what the server can't do without.
fn compare(server: &[ServerMod], local: &[LocalMod], from_server: &[Arc<str>], is_new: bool) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut known = vec![false; local.len()];
    for (index, item) in server.iter().enumerate().filter(|(_, item)| item.enabled) {
        let matching: Vec<usize> = (0..local.len()).filter(|at| local[*at].file == item.file || local[*at].is_same_project(item)).collect();
        for at in &matching {
            known[*at] = true;
        }
        let side = item.side.as_deref().unwrap_or_default();
        if side.starts_with("server_only") || side == "dedicated_server_only" {
            continue;
        }
        let is_optional = !is_new && side.starts_with("client_or_server");
        let is_same = |at: &&usize| local[**at].file == item.file || item.version.as_ref() == Some(&local[**at].version);
        if matching.iter().any(|at| local[*at].enabled && is_same(&at)) {
            continue;
        }
        if let Some(at) = matching.iter().find(|at| local[**at].enabled) {
            changes.push(Change::Update { server: index, local: *at });
        } else if is_optional {
            continue;
        } else if let Some(at) = matching.iter().find(is_same) {
            changes.push(Change::TurnOn { local: *at });
        } else if let Some(at) = matching.first() {
            changes.push(Change::Update { server: index, local: *at });
        } else {
            changes.push(Change::Add { server: index });
        }
    }
    for (at, item) in local.iter().enumerate() {
        if item.enabled && !known[at] && from_server.contains(&item.file) {
            changes.push(Change::TurnOff { local: at });
        }
    }
    changes
}

enum Stage {
    Pick,
    Compare,
    Differ(Vec<Change>),
    Update(ModalAction),
    Wake,
    Failed { message: SharedString, can_skip: bool },
}

/// What the first step says once it is over
#[derive(Clone, Copy, PartialEq)]
enum Matched {
    Yes,
    HiddenByRole,
    Skipped,
}

struct Join {
    data: DataEntities,
    server: Arc<str>,
    name: Arc<str>,
    address: String,
    stage: Stage,
    instance: Option<InstanceID>,
    /// Name of the instance that is being created
    creating: Option<SharedString>,
    /// Created for this server just now, so there is nothing to ask about
    is_new: bool,
    server_mods: Option<Vec<ServerMod>>,
    matched: Matched,
    was_sleeping: bool,
    start_sent: bool,
    seen_starting: bool,
    launched: bool,
    _instances: Subscription,
    _hosting: Subscription,
    _content: Option<Subscription>,
}

pub fn open(data: &DataEntities, id: &Arc<str>, window: &mut Window, cx: &mut App) {
    let hosting = data.hosting.read(cx);
    let Some(server) = hosting.server(id).cloned() else { return };
    let Some(address) = join_address(&server, hosting.address().as_deref()) else {
        notify(window, NotificationType::Error, t::hosting::join::no_address(), cx);
        return;
    };
    let remembered = hosting.account.as_ref().and_then(|account| account.instances.get(id).cloned());
    let instance = remembered.and_then(|name| {
        data.instances.read(cx).entries.values().map(|entry| entry.read(cx))
            .find(|entry| *entry.name == *name && fits(entry, &server))
            .map(|entry| entry.id)
    });

    let join = cx.new(|cx: &mut Context<Join>| Join {
        _instances: cx.subscribe_in(&data.instances, window, |join: &mut Join, _, _: &InstanceAddedEvent, window, cx| join.find_created(window, cx)),
        _hosting: cx.observe_in(&data.hosting, window, |join: &mut Join, _, window, cx| join.follow_server(window, cx)),
        _content: None,
        data: data.clone(),
        server: id.clone(),
        name: server.name.clone(),
        address,
        stage: Stage::Pick,
        instance: None,
        creating: None,
        is_new: false,
        server_mods: None,
        matched: Matched::Yes,
        was_sleeping: server.state == ServerState::Sleeping,
        start_sent: false,
        seen_starting: false,
        launched: false,
    });
    if let Some(instance) = instance {
        join.update(cx, |join, cx| join.use_instance(instance, window, cx));
    }
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog.title(join.read(cx).title()).overlay_closable(false).child(join.clone())
    });
}

impl Join {
    fn title(&self) -> SharedString {
        match &self.stage {
            Stage::Pick => t::hosting::join::pick_title(&self.name).into(),
            Stage::Differ(_) => t::hosting::join::differ_title(&self.name).into(),
            Stage::Failed { .. } => t::hosting::join::failed().into(),
            _ => t::hosting::join::title(&self.name).into(),
        }
    }

    fn entry<'a>(&self, cx: &'a App) -> Option<&'a InstanceEntry> {
        Some(self.data.instances.read(cx).entries.get(&self.instance?)?.read(cx))
    }

    fn fail(&mut self, message: impl Into<SharedString>, can_skip: bool, cx: &mut Context<Self>) {
        self.stage = Stage::Failed { message: message.into(), can_skip };
        cx.notify();
    }

    fn remember(&self, played: bool, mods: Option<Vec<Arc<str>>>, cx: &mut Context<Self>) {
        let Some(name) = self.entry(cx).map(|entry| entry.name.clone()) else { return };
        self.data.backend_handle.send(MessageToBackend::HostingRememberInstance {
            server: self.server.clone(),
            instance: Some(name.as_ref().into()),
            played,
            mods,
        });
        self.data.hosting.update(cx, |hosting, cx| hosting.load_account(cx));
    }

    fn create_instance(&mut self, cx: &mut Context<Self>) {
        let hosting = self.data.hosting.read(cx);
        let Some(server) = hosting.server(&self.server) else { return self.fail(t::hosting::join::server_gone(), false, cx) };
        let Some(version) = server.mc_version.as_ref() else { return };
        let clean = |character: char| if character.is_control() || "<>:\"/\\|?*".contains(character) { ' ' } else { character };
        let name: String = self.name.chars().map(clean).collect();
        let name = name.trim().trim_end_matches('.');
        let name = if crate::is_valid_instance_name(name) { name } else { "Server" };
        let taken: Vec<SharedString> = self.data.instances.read(cx).entries.values().map(|entry| entry.read(cx).name.clone()).collect();
        let taken: Vec<&str> = taken.iter().map(|name| name.as_ref()).collect();
        let name = crate::get_unique_instance_name(name, &taken);
        self.data.backend_handle.send(MessageToBackend::CreateInstance {
            name: name.as_str().into(),
            version: (&**version).into(),
            loader: loader_of(server.software),
            icon: hosting.icon(&self.server).map(EmbeddedOrRaw::Raw),
            is_modpack: false,
        });
        self.creating = Some(name.into());
        self.is_new = true;
        self.stage = Stage::Compare;
        cx.notify();
    }

    fn find_created(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = &self.creating else { return };
        if let Some(id) = crate::entity::instance::InstanceEntries::find_id_by_name(&self.data.instances, name, cx) {
            self.creating = None;
            self.use_instance(id, window, cx);
        }
    }

    fn use_instance(&mut self, id: InstanceID, window: &mut Window, cx: &mut Context<Self>) {
        self.instance = Some(id);
        self.stage = Stage::Compare;
        cx.notify();
        let Some(entry) = self.entry(cx) else { return self.fail(t::hosting::join::instance_gone(), false, cx) };
        if entry.status != InstanceStatus::NotRunning {
            return self.fail(t::hosting::join::instance_busy(), false, cx);
        }
        let states = entry.content_states.clone();
        let content = entry.content[ContentFolder::Mods].clone();
        self.remember(false, None, cx);

        let Some(server) = self.data.hosting.read(cx).server(&self.server) else {
            return self.fail(t::hosting::join::server_gone(), false, cx);
        };
        if !has_mods(server) {
            return self.wake(Matched::Yes, window, cx);
        }
        if server.role < HostingRole::Manager {
            return self.wake(Matched::HiddenByRole, window, cx);
        }
        states.observe(ContentFolder::Mods);
        self._content = Some(cx.observe_in(&content, window, |join, _, window, cx| join.compare_mods(window, cx)));
        let request = call::<ModList>(self.data.backend_handle.clone(), HostingMethod::Get, format!("/servers/{}/mods", self.server), None);
        cx.spawn_in(window, async move |join, cx| {
            let answer = request.await;
            _ = join.update_in(cx, |join, window, cx| match answer {
                Ok(list) => {
                    join.server_mods = Some(list.items);
                    join.compare_mods(window, cx);
                },
                Err(error) => join.fail(shared(&error.message), true, cx),
            });
        }).detach();
    }

    /// Runs once both lists are here
    fn compare_mods(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Compare) {
            return;
        }
        let Some(server_mods) = &self.server_mods else { return };
        let Some(local) = self.local_mods(cx) else { return };
        let changes = compare(server_mods, &local, &self.server_mods(cx), self.is_new);
        if changes.is_empty() {
            self.wake(Matched::Yes, window, cx);
        } else if self.is_new {
            self.apply(changes, window, cx);
        } else {
            self.stage = Stage::Differ(changes);
            cx.notify();
        }
    }

    fn local_mods(&self, cx: &App) -> Option<Vec<LocalMod>> {
        self.entry(cx)?.content[ContentFolder::Mods].read(cx).as_deref().map(local_mods)
    }

    fn server_mods(&self, cx: &App) -> Vec<Arc<str>> {
        self.data.hosting.read(cx).account.as_ref()
            .and_then(|account| account.server_mods.get(&self.server).cloned())
            .unwrap_or_default()
    }

    fn apply(&mut self, changes: Vec<Change>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(id), Some(content), Some(server_mods)) = (self.instance, self.local_mods(cx), self.server_mods.clone()) else { return };
        let Some(entry) = self.entry(cx) else { return self.fail(t::hosting::join::instance_gone(), false, cx) };
        let (loader, minecraft_version) = (entry.configuration.loader, entry.configuration.minecraft_version);

        let mut from_server = self.server_mods(cx);
        let mut switches = Vec::new();
        let mut wanted = Vec::new();
        for change in changes {
            match change {
                Change::Add { server } => wanted.push((server_mods[server].clone(), None)),
                Change::Update { server, local } => wanted.push((server_mods[server].clone(), Some(content[local].clone()))),
                Change::TurnOn { local } => switches.push(content[local].set_enabled(id, true)),
                Change::TurnOff { local } => switches.push(content[local].set_enabled(id, false)),
            }
        }
        for (item, old) in &wanted {
            // An update of the user's own mod is still the user's own mod
            let replaced = old.as_ref().map(|old| old.file.clone());
            if replaced.as_ref().is_none_or(|file| from_server.contains(file)) {
                from_server.retain(|file| Some(file) != replaced.as_ref() && *file != item.file);
                from_server.push(item.file.clone());
            }
        }

        let modal_action = ModalAction::default();
        self.stage = Stage::Update(modal_action.clone());
        cx.notify();
        let backend = self.data.backend_handle.clone();
        let server = self.server.clone();
        cx.spawn_in(window, async move |join, cx| {
            let folder = std::env::temp_dir().join(format!("unlucky-launcher-{}", uuid::Uuid::new_v4()));
            let mut files = Vec::new();
            // A mod inside of a modpack can't be replaced, it is turned off once the new one is here
            let mut replaced = Vec::new();
            for (item, old) in wanted {
                let (download, content_source) = match (&item.project_id, &item.version_id) {
                    (Some(project_id), Some(version_id)) if item.source == ModSource::Modrinth => (
                        ContentDownload::Modrinth { project_id: project_id.clone(), version_id: Some(version_id.clone()), install_dependencies: true },
                        ContentSource::ModrinthProject { project_id: project_id.clone() },
                    ),
                    // No catalogue has it, only the server does
                    _ => match fetch_from_server(&backend, &server, &item.file, &folder).await {
                        Ok(path) => (ContentDownload::File { path }, ContentSource::Manual),
                        Err(message) => {
                            _ = std::fs::remove_dir_all(&folder);
                            _ = join.update(cx, |join, cx| join.fail(message, true, cx));
                            return;
                        },
                    },
                };
                files.push(ContentInstallFile {
                    reason: if old.is_some() { ContentInstallReason::Update } else { ContentInstallReason::Standalone },
                    replace_old: old.and_then(|old| match &old.origin {
                        Origin::Folder { path, .. } => Some(InstancePath::InContentFolder { folder: ContentFolder::Mods, path: path.clone() }),
                        Origin::Modpack { .. } => {
                            replaced.push(old.set_enabled(id, false));
                            None
                        },
                    }),
                    path: match SafePath::new(&item.file) {
                        Some(path) if matches!(download, ContentDownload::File { .. }) => {
                            ContentInstallPath::InContentFolder { folder: Some(ContentFolder::Mods), path: Some(path) }
                        },
                        _ => ContentInstallPath::automatic(),
                    },
                    download,
                    content_source,
                });
            }
            // The dialog was closed while files were downloading
            if join.upgrade().is_none() {
                _ = std::fs::remove_dir_all(&folder);
                return;
            }
            for switch in switches {
                backend.send(switch);
            }
            if !files.is_empty() {
                backend.send(MessageToBackend::InstallContent {
                    content: ContentInstall { target: InstallTarget::Instance(id), loader, minecraft_version, files: files.into() },
                    modal_action: modal_action.clone(),
                });
                let notified = modal_action.get_notify();
                while modal_action.get_finished_at().is_none() && modal_action.get_error_message().is_none() {
                    let timeout = cx.background_executor().timer(std::time::Duration::from_millis(200));
                    futures::future::select(Box::pin(notified.notified()), Box::pin(timeout)).await;
                    if join.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }
            _ = std::fs::remove_dir_all(&folder);
            if modal_action.get_error_message().is_none() {
                for switch in replaced {
                    backend.send(switch);
                }
            }
            _ = join.update_in(cx, |join, window, cx| {
                if let Some(error) = modal_action.get_error_message() {
                    return join.fail(shared(&error), true, cx);
                }
                join.remember(false, Some(from_server), cx);
                join.wake(Matched::Yes, window, cx);
            });
        }).detach();
    }

    fn wake(&mut self, matched: Matched, window: &mut Window, cx: &mut Context<Self>) {
        self.matched = matched;
        self.stage = Stage::Wake;
        cx.notify();
        self.follow_server(window, cx);
    }

    /// Called whenever something on the hosting changes
    fn follow_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Wake) || self.launched {
            return;
        }
        let Some(server) = self.data.hosting.read(cx).server(&self.server).cloned() else {
            return self.fail(t::hosting::join::server_gone(), false, cx);
        };
        cx.notify();
        match server.process_state {
            ServerState::Running | ServerState::Paused => self.launch(window, cx),
            ServerState::Starting => self.seen_starting = true,
            ServerState::Stopped | ServerState::Crashed if self.seen_starting => {
                let message = server.note.as_ref().map_or_else(|| t::hosting::join::did_not_start().into(), shared);
                self.fail(message, false, cx);
            },
            ServerState::Stopped | ServerState::Crashed if !self.start_sent && server.state != ServerState::Working => {
                self.start_sent = true;
                let target = Target::new(&self.data, &server, cx);
                let request = call::<IgnoredAny>(
                    target.backend.clone(), HostingMethod::Post, format!("/servers/{}/start", self.server), json(&StartBody { force: false }),
                );
                cx.spawn_in(window, async move |join, cx| {
                    let Err(error) = request.await else { return };
                    _ = join.update_in(cx, |join, window, cx| match &*error.code {
                        // Asks the admin and starts the server; this dialog keeps waiting for it
                        "eula" | "memory" if target.is_admin => {
                            window.defer(cx, move |window, cx| actions::begin(target, "start", false, window, cx));
                        },
                        _ => join.fail(shared(&error.message), false, cx),
                    });
                }).detach();
            },
            _ => {},
        }
    }

    fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(cx) else { return self.fail(t::hosting::join::instance_gone(), false, cx) };
        if entry.status != InstanceStatus::NotRunning || entry.launch.is_some() {
            return self.fail(t::hosting::join::instance_busy(), false, cx);
        }
        let (id, name) = (entry.id, entry.name.clone());
        self.launched = true;
        self.remember(true, None, cx);
        let data = self.data.clone();
        let quick_play = QuickPlayLaunch::Multiplayer(self.address.clone().into());
        window.defer(cx, move |window, cx| {
            window.close_dialog(cx);
            root::start_instance(id, name, Some(quick_play), &data, window, cx);
        });
    }

    fn cancel_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("cancel").flex_1().label(t::common::cancel()).on_click(cx.listener(|join, _, window, cx| {
            if let Stage::Update(modal_action) = &join.stage {
                modal_action.request_cancel.cancel();
            }
            window.close_dialog(cx);
        }))
    }

    fn skip_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("skip").flex_1().label(t::hosting::join::without())
            .on_click(cx.listener(|join, _, window, cx| join.wake(Matched::Skipped, window, cx)))
    }

    fn render_pick(&self, cx: &mut Context<Self>) -> Div {
        let Some(server) = self.data.hosting.read(cx).server(&self.server).cloned() else { return div() };
        let mut fitting: Vec<_> = self.data.instances.read(cx).entries.values().map(|entry| entry.read(cx))
            .filter(|entry| fits(entry, &server))
            .map(|entry| (entry.playtime.last_played_unix_ms, entry.id, entry.name.clone(), format!(
                "{} {}", entry.configuration.loader.pretty_name(), entry.configuration.minecraft_version,
            )))
            .collect();
        fitting.sort_by_key(|entry| std::cmp::Reverse(entry.0));

        let theme = cx.theme();
        let row = |key: ElementId, icon: UnluckyIcon, title: SharedString, detail: SharedString| {
            h_flex().id(key).w_full().gap_3().px_3().py_2p5().rounded(theme.radius).border_1().border_color(theme.border)
                .cursor_pointer().hover(|this| this.bg(theme.accent).border_color(theme.primary))
                .child(Icon::new(icon).text_color(theme.primary))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(title))
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(detail)))
        };
        let is_empty = fitting.is_empty();
        let instances = fitting.into_iter().map(|(_, id, name, detail)| {
            row(ElementId::Name(format!("pick-{}", name).into()), UnluckyIcon::Play, name, detail.into())
                .on_press(cx.listener(move |join, _, window, cx| join.use_instance(id, window, cx)))
        }).collect::<Vec<_>>();
        let create = server.mc_version.is_some().then(|| {
            row("create".into(), UnluckyIcon::Plus, t::hosting::join::create().into(), t::hosting::join::create_hint().into())
                .on_press(cx.listener(|join, _, _, cx| join.create_instance(cx)))
        });
        let text = if is_empty { t::hosting::join::pick_none(&software_line(&server)) } else { t::hosting::join::pick_text().to_string() };
        v_flex().gap_4()
            .child(div().text_sm().text_color(theme.muted_foreground).child(text))
            .child(v_flex().max_h(px(320.)).overflow_y_scrollbar().child(v_flex().gap_2().children(create).children(instances)))
            .child(h_flex().w_full().child(self.cancel_button(cx)))
    }

    fn render_differ(&self, changes: &[Change], cx: &mut Context<Self>) -> Div {
        let (Some(server_mods), Some(content)) = (&self.server_mods, self.local_mods(cx)) else { return div() };
        let theme = cx.theme();
        let local_name = |at: usize| content.get(at).map_or_else(SharedString::default, LocalMod::title);
        let rows = changes.iter().map(|change| {
            let (name, icon, detail, action, color): (SharedString, Option<&Arc<str>>, SharedString, &'static str, Hsla) = match change {
                Change::Update { server, local } => {
                    let item = &server_mods[*server];
                    let old = content.get(*local).map(|item| item.version.clone());
                    let detail = match (old, &item.version) {
                        (Some(old), Some(new)) if !old.is_empty() && old != *new => format!("{old} → {new}").into(),
                        _ => t::hosting::join::older().into(),
                    };
                    (shared(&item.name), item.icon_url.as_ref(), detail, t::hosting::join::update(), theme.primary)
                },
                Change::Add { server } => {
                    let item = &server_mods[*server];
                    (shared(&item.name), item.icon_url.as_ref(), t::hosting::join::new_on_server().into(), t::hosting::join::add(), theme.success)
                },
                Change::TurnOn { local } => {
                    (local_name(*local), None, t::hosting::join::turned_off().into(), t::hosting::join::turn_on(), theme.success)
                },
                Change::TurnOff { local } => {
                    (local_name(*local), None, t::hosting::join::gone().into(), t::hosting::join::turn_off(), theme.warning)
                },
            };
            h_flex().w_full().gap_3().py_2()
                .child(remote_icon(icon, px(32.)).size(px(32.)).flex_none().rounded(px(8.)))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(name))
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(detail)))
                .child(div().flex_none().text_sm().font_medium().text_color(color).child(action))
        }).collect::<Vec<_>>();
        v_flex().gap_4()
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::join::differ_text()))
            .child(v_flex().max_h(px(340.)).overflow_y_scrollbar().child(v_flex().children(rows)))
            .child(h_flex().w_full().justify_between().gap_2()
                .child(div().text_xs().text_color(theme.muted_foreground).child(t::hosting::join::own_mods()))
                .child(Button::new("other").link().small().label(t::hosting::join::other()).on_click(cx.listener(|join, _, _, cx| {
                    join.stage = Stage::Pick;
                    cx.notify();
                }))))
            .child(h_flex().w_full().gap_2()
                .child(self.cancel_button(cx))
                .child(self.skip_button(cx))
                .child(Button::new("update").primary().flex_1().label(t::hosting::join::update_and_play())
                    .on_click(cx.listener(|join, _, window, cx| {
                        if let Stage::Differ(changes) = &join.stage {
                            let changes = changes.clone();
                            join.apply(changes, window, cx);
                        }
                    }))))
    }

    fn render_steps(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        // None is a step that is still ahead, false one that is running
        let step = |state: Option<bool>, title: &'static str, hint: Option<&'static str>| {
            h_flex().gap_3().min_h(px(36.))
                .child(div().size_5().flex_none().flex().items_center().justify_center().child(match state {
                    Some(true) => Icon::new(UnluckyIcon::Check).text_color(theme.success).into_any_element(),
                    Some(false) => Spinner::new().small().into_any_element(),
                    None => div().size_2().rounded_full().bg(theme.border).into_any_element(),
                }))
                .child(v_flex()
                    .child(div().text_sm().when(state.is_none(), |this| this.text_color(muted)).child(title))
                    .children(hint.map(|hint| div().text_xs().text_color(muted).child(hint))))
        };

        let waking = matches!(self.stage, Stage::Wake);
        let first = match &self.stage {
            Stage::Update(_) => step(Some(false), t::hosting::join::updating(), None),
            Stage::Wake => match self.matched {
                Matched::Yes => step(Some(true), t::hosting::join::matches(), None),
                Matched::HiddenByRole => step(Some(true), t::hosting::join::not_compared(), Some(t::hosting::join::not_compared_role())),
                Matched::Skipped => step(Some(true), t::hosting::join::not_compared(), Some(t::hosting::join::not_compared_skipped())),
            },
            _ if self.creating.is_some() => step(Some(false), t::hosting::join::creating(), None),
            _ => step(Some(false), t::hosting::join::comparing(), None),
        };
        let second = if self.launched {
            step(Some(true), t::hosting::join::running(), None)
        } else {
            let (title, hint) = if self.was_sleeping {
                (t::hosting::join::waking(), t::hosting::join::waking_hint())
            } else {
                (t::hosting::join::starting(), t::hosting::join::starting_hint())
            };
            step(waking.then_some(false), title, waking.then_some(hint))
        };
        let progress = match &self.stage {
            Stage::Update(modal_action) => {
                let (trackers, animates) = crate::modals::generic::render_progress_trackers(modal_action, 0.);
                if animates {
                    window.request_animation_frame();
                }
                trackers
            },
            _ => Vec::new(),
        };
        v_flex().gap_4()
            .child(div().text_sm().text_color(muted).child(t::hosting::join::text()))
            .child(v_flex().gap_1()
                .child(first)
                .children((!progress.is_empty()).then(|| v_flex().pl_8().max_h(px(160.)).overflow_y_scrollbar().children(progress)))
                .child(second)
                .child(step(self.launched.then_some(false), t::hosting::join::game(), None)))
            .child(h_flex().w_full().child(self.cancel_button(cx)))
    }
}

async fn fetch_from_server(
    backend: &bridge::handle::BackendHandle, server: &str, file: &Arc<str>, folder: &std::path::Path,
) -> Result<PathBuf, SharedString> {
    // The name comes from another computer
    if !crate::is_valid_instance_name(file) {
        return Err(t::hosting::join::bad_file(file).into());
    }
    std::fs::create_dir_all(folder).map_err(|error| SharedString::from(error.to_string()))?;
    let path = folder.join(&**file);
    download(backend.clone(), format!("/servers/{server}/files/download?path={}", encode(&format!("mods/{file}"))), path.clone())
        .await.map_err(|error| shared(&error.message))?;
    Ok(path)
}

impl Render for Join {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.stage {
            Stage::Pick => self.render_pick(cx),
            Stage::Differ(changes) => self.render_differ(changes, cx),
            Stage::Failed { message, can_skip } => {
                let can_skip = *can_skip && self.instance.is_some();
                v_flex().gap_4()
                    .child(ErrorAlert::new(t::hosting::join::failed().into(), message.clone()))
                    .child(h_flex().w_full().gap_2()
                        .child(self.cancel_button(cx))
                        .children(can_skip.then(|| self.skip_button(cx))))
            },
            _ => self.render_steps(window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use bridge::{instance::InstanceContentID, message::HostingModFile};

    use super::*;

    fn on_server(file: &str, project: Option<&str>, version: &str, side: &str) -> ServerMod {
        serde_json::from_value(serde_json::json!({
            "file": file, "enabled": true, "name": file.split('-').next(), "version": version, "source": if project.is_some() { "modrinth" } else { "manual" },
            "projectId": project, "versionId": null, "side": side, "iconUrl": null, "pageUrl": null, "update": null,
        })).unwrap()
    }

    fn here(file: &str, project: Option<&str>, version: &str, enabled: bool) -> LocalMod {
        LocalMod {
            file: file.into(),
            mod_id: None,
            project_id: project.map(Into::into),
            name: file.split('-').next().map(Into::into),
            version: version.into(),
            enabled,
            origin: Origin::Modpack { id: InstanceContentID::dangling(), path: file.into(), disabled_default: false, file: HostingModFile::Path(file.into()) },
        }
    }

    #[test]
    fn compares_mods() {
        let server = [
            on_server("same-1.jar", Some("a"), "1", "client_and_server"),
            on_server("newer-2.jar", Some("b"), "2", "client_and_server"),
            on_server("missing-1.jar", None, "1", "unknown"),
            on_server("backend-1.jar", Some("c"), "1", "server_only"),
            on_server("faster-1.jar", Some("d"), "1", "client_or_server"),
            on_server("sleeping-1.jar", Some("e"), "1", "client_and_server"),
        ];
        let local = [
            here("same-1.jar", Some("a"), "1", true),
            here("newer-1.jar", Some("b"), "1", true),
            here("sleeping-1.jar", Some("e"), "1", false),
            here("mine-1.jar", Some("f"), "1", true),
            here("gone-1.jar", Some("g"), "1", true),
        ];
        assert_eq!(compare(&server, &local, &["gone-1.jar".into(), "same-1.jar".into()], false), vec![
            Change::Update { server: 1, local: 1 },
            Change::Add { server: 2 },
            Change::TurnOn { local: 2 },
            Change::TurnOff { local: 4 },
        ]);
        assert_eq!(compare(&server, &[], &[], true), [0, 1, 2, 4, 5].map(|server| Change::Add { server }));
    }
}
