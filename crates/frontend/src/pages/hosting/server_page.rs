//! One server: its state, the main buttons and a tab for everything the hosting can do with it

use std::{sync::Arc, time::Duration};

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Icon, Sizable, Theme, button::ButtonVariants, h_flex, v_flex};
use schema::hosting::{HostingRole, Server, ServerState, Software};

use crate::deck::pad::OnPress;
use crate::component::controls::Button;
use crate::{
    component::{card_row, depth, motion::{SlidingHighlight, TabSwitch}, section::lavender_button},
    entity::DataEntities,
    icon::UnluckyIcon,
    interface_config::HEADING_FONT,
    pages::{
        hosting::{
            Tone, actions::{self, Target}, backups::BackupsTab, console::ConsoleTab, files::FilesTab, format_duration, format_memory,
            has_plugins, job_progress, mods::ModsTab, notice, now_ms, players::PlayersTab, resources::ResourcesTab,
            schedules::SchedulesTab, server_tile, settings::SettingsTab, shared, software_line, state_label,
        },
        page::Page,
    },
    root, ui::PageType,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ServerTab {
    Console,
    Players,
    Resources,
    Mods,
    Files,
    Backups,
    Schedules,
    Settings,
}

impl ServerTab {
    fn icon(self) -> UnluckyIcon {
        match self {
            Self::Console => UnluckyIcon::SquareTerminal,
            Self::Players => UnluckyIcon::Users,
            Self::Resources => UnluckyIcon::ChartNoAxesCombined,
            Self::Mods => UnluckyIcon::Puzzle,
            Self::Files => UnluckyIcon::Folder,
            Self::Backups => UnluckyIcon::Archive,
            Self::Schedules => UnluckyIcon::Calendar,
            Self::Settings => UnluckyIcon::Settings,
        }
    }

    fn label(self, software: Software) -> &'static str {
        match self {
            Self::Console => t::hosting::tab::console(),
            Self::Players => t::hosting::tab::players(),
            Self::Resources => t::hosting::tab::resources(),
            Self::Mods if has_plugins(software) => t::hosting::tab::plugins(),
            Self::Mods => t::hosting::tab::mods(),
            Self::Files => t::hosting::tab::files(),
            Self::Backups => t::hosting::tab::backups(),
            Self::Schedules => t::hosting::tab::schedules(),
            Self::Settings => t::settings::title(),
        }
    }

    /// Whether this account can use the tab on this server
    fn is_available(self, server: &Server) -> bool {
        match self {
            Self::Console | Self::Players | Self::Resources => true,
            Self::Mods => server.role >= HostingRole::Manager && server.software != Software::Vanilla,
            _ => server.role >= HostingRole::Manager,
        }
    }
}

const TABS: [ServerTab; 7] = [
    ServerTab::Console, ServerTab::Players, ServerTab::Resources, ServerTab::Mods, ServerTab::Files, ServerTab::Backups, ServerTab::Schedules,
];

pub struct ServerPage {
    data: DataEntities,
    id: Arc<str>,
    tab: ServerTab,
    content: AnyView,
    highlight: SlidingHighlight,
    tab_switch: TabSwitch,
    _subscription: Subscription,
    _clock: Task<()>,
}

pub fn meta_chip(icon: UnluckyIcon, text: impl Into<SharedString>, theme: &Theme) -> Div {
    h_flex().flex_none().h(px(26.)).px_2p5().gap_1p5().rounded_full().text_sm()
        .bg(theme.background.opacity(0.55)).border_1().border_color(theme.foreground.opacity(0.12))
        .child(Icon::new(icon).small().text_color(theme.primary))
        .child(text.into())
}

/// What players type into Minecraft
pub(super) fn join_address(server: &Server, hosting: Option<&str>) -> Option<String> {
    if !server.player_address.is_empty() {
        return Some(server.player_address.to_string());
    }
    let hosting = hosting?;
    let host = hosting.split_once("://").map_or(hosting, |(_, rest)| rest);
    let host = host.split('/').next().unwrap_or(host);
    let host = match host.rsplit_once(':') {
        Some((name, port)) if port.parse::<u16>().is_ok() && (!name.contains(':') || name.ends_with(']')) => name,
        _ => host,
    };
    Some(match server.port? {
        25565 => host.to_string(),
        port => format!("{host}:{port}"),
    })
}

impl ServerPage {
    pub fn new(id: SharedString, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id: Arc<str> = Arc::from(id.as_ref());
        let _subscription = cx.observe_in(&data.hosting, window, |page: &mut Self, hosting, window, cx| {
            let hosting = hosting.read(cx);
            match hosting.server(&page.id) {
                Some(server) if !page.tab.is_available(server) => page.open(ServerTab::Console, window, cx),
                // Deleted, access taken away or signed out
                None if hosting.servers.is_some() || !matches!(hosting.state, Some(schema::hosting::HostingState::SignedIn { .. })) => {
                    window.defer(cx, |window, cx| root::switch_page(PageType::Servers, &[], window, cx));
                },
                _ => {},
            }
            cx.notify();
        });
        // The uptime moves even when nothing else does.
        let _clock = cx.spawn(async move |page, cx| loop {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            if page.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        });
        let content = cx.new(|cx| ConsoleTab::new(data, id.clone(), None, window, cx)).into();
        Self { data: data.clone(), id, tab: ServerTab::Console, content, highlight: SlidingHighlight::default(), tab_switch: TabSwitch::default(), _subscription, _clock }
    }

    fn open(&mut self, tab: ServerTab, window: &mut Window, cx: &mut Context<Self>) {
        let (data, id) = (&self.data, self.id.clone());
        self.content = match tab {
            ServerTab::Console => cx.new(|cx| ConsoleTab::new(data, id, None, window, cx)).into(),
            ServerTab::Players => cx.new(|cx| PlayersTab::new(data, id, window, cx)).into(),
            ServerTab::Resources => cx.new(|cx| ResourcesTab::new(data, id, window, cx)).into(),
            ServerTab::Mods => cx.new(|cx| ModsTab::new(data, id, window, cx)).into(),
            ServerTab::Files => cx.new(|cx| FilesTab::new(data, id, window, cx)).into(),
            ServerTab::Backups => cx.new(|cx| BackupsTab::new(data, id, window, cx)).into(),
            ServerTab::Schedules => cx.new(|cx| SchedulesTab::new(data, id, window, cx)).into(),
            ServerTab::Settings => cx.new(|cx| SettingsTab::new(data, id, window, cx)).into(),
        };
        self.tab = tab;
        cx.notify();
    }

    fn render_hero(&self, server: &Server, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hosting = self.data.hosting.read(cx);
        let address = join_address(server, hosting.address().as_deref());
        let icon = hosting.icon(&server.id);
        let icon = server_tile(&server.name, icon, px(72.), px(12.), cx);
        let target = Target::new(&self.data, server, cx);
        let theme = cx.theme();
        let is_up = matches!(server.process_state, ServerState::Running | ServerState::Starting | ServerState::Paused);
        let memory = match server.memory_used_mb.filter(|_| is_up) {
            Some(used) => t::hosting::memory_used(&format_memory(used), &format_memory(server.memory_mb as f64)),
            None => t::hosting::memory_limit(&format_memory(server.memory_mb as f64)),
        };
        let play_enabled = !matches!(server.state, ServerState::Working | ServerState::Stopping);
        let play_label = if actions::is_off(server) && server.state != ServerState::Sleeping { t::hosting::start_and_play() } else { t::instance::play() };
        let (data, id) = (self.data.clone(), self.id.clone());
        let play = lavender_button("play", play_enabled, move |_, window, cx| super::play::open(&data, &id, window, cx))
            .h(px(44.)).min_w(px(150.)).px_6().gap_2().rounded(theme.radius).font_weight(FontWeight::BOLD)
            .aria_label(play_label)
            .child(Icon::new(UnluckyIcon::Play).size_5())
            .child(play_label);

        h_flex().w_full().flex_none().px_6().pt_3().pb_5().gap_5().items_center()
            .child(div().flex_none().p_2().rounded(theme.radius_lg).bg(theme.background.opacity(0.5))
                .border_1().border_color(theme.foreground.opacity(0.16)).shadow(depth::shadows(0.5))
                .child(icon))
            .child(v_flex().flex_1().min_w_0().gap_2()
                .child(h_flex().gap_4().min_w_0()
                    .child(div().font_family(HEADING_FONT).font_weight(FontWeight::BOLD).text_size(rems(2.25)).line_height(rems(2.5)).truncate()
                        .child(shared(&server.name)))
                    .child(state_label(server.state, theme).flex_none()))
                .child(h_flex().gap_2().flex_wrap()
                    .child(meta_chip(UnluckyIcon::Layers, software_line(server), theme))
                    .children(address.map(|address| meta_chip(UnluckyIcon::Globe, address.clone(), theme)
                        .id("address").cursor_pointer()
                        .hover(|chip| chip.border_color(theme.primary.opacity(0.6)))
                        .child(Icon::new(UnluckyIcon::Copy).small().text_color(theme.muted_foreground))
                        .on_press(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                            crate::notifications::notify(window, gpui_component::notification::NotificationType::Success, t::hosting::address_copied(), cx);
                        })))
                    .children(server.players.as_ref().map(|players|
                        meta_chip(UnluckyIcon::Users, format!("{}/{}", players.online, players.max), theme)))
                    .children(server.started_at.filter(|_| is_up).map(|at|
                        meta_chip(UnluckyIcon::Clock, t::hosting::up_for(&format_duration(now_ms() - at)), theme)))
                    .child(meta_chip(UnluckyIcon::Cpu, memory, theme))))
            .child(h_flex().flex_none().gap_2()
                .child(depth::glow(play, theme.radius, cx))
                .children(actions::start_button(&target, server).map(|button| button.large().h(px(44.))))
                .children(actions::restart_button(&target, server).map(|button| button.large().h(px(44.))))
                .children(actions::sleep_button(&target, server).map(|button| button.large().h(px(44.))))
                .children(actions::stop_button(&target, server).map(|button| button.large().h(px(44.)))))
    }

    fn render_messages(&self, server: &Server, cx: &mut Context<Self>) -> Vec<Div> {
        let target = Target::new(&self.data, server, cx);
        let theme = cx.theme();
        let mut messages = Vec::new();
        if let Some(job) = &server.job {
            messages.push(crate::component::section::panel(theme).w_full().p_4().child(job_progress(job, theme)));
        }
        if let Some(note) = &server.note {
            let tone = if matches!(server.state, ServerState::Crashed | ServerState::Sleeping) { Tone::Bad } else { Tone::Warning };
            messages.push(notice(tone, shared(note), theme).when(server.state == ServerState::Crashed, |notice| {
                notice.child(Button::new("open_log").small().label(t::hosting::open_log())
                    .on_click(cx.listener(|page, _, window, cx| {
                        let (data, id) = (&page.data, page.id.clone());
                        page.content = cx.new(|cx| ConsoleTab::new(data, id, Some("latest.log".into()), window, cx)).into();
                        page.tab = ServerTab::Console;
                        cx.notify();
                    })))
            }));
        }
        if server.needs_restart {
            let can_restart = server.state == ServerState::Running;
            messages.push(notice(Tone::Info, t::hosting::needs_restart(), theme).when(can_restart, |notice| {
                notice.child(Button::new("restart_now").small().primary().label(t::hosting::restart_now())
                    .on_click(move |_, window, cx| actions::begin(target.clone(), "restart", false, window, cx)))
            }));
        }
        messages
    }

    fn render_tab(&self, tab: ServerTab, server: &Server, compact: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let selected = self.tab == tab;
        let updates = (tab == ServerTab::Mods && server.mod_updates > 0).then_some(server.mod_updates);
        h_flex().id(("server-tab", tab as usize)).relative().flex_none().h(px(34.)).px(px(if compact { 11. } else { 14. })).gap_2()
            .rounded(card_row::inner_radius(theme, px(4.))).text_sm().font_weight(FontWeight::SEMIBOLD).cursor_pointer()
            .map(|this| if selected {
                this.child(self.highlight.marker(tab as usize)).text_color(theme.foreground)
            } else {
                this.text_color(theme.muted_foreground).hover(|this| this.bg(theme.foreground.opacity(0.07)).text_color(theme.foreground))
            })
            .when(selected || !compact, |this| this.child(Icon::new(tab.icon()).small().when(selected, |icon| icon.text_color(theme.primary))))
            .child(tab.label(server.software))
            .children(updates.map(|updates| h_flex().justify_center().min_w(px(22.)).px_1p5().rounded_full().text_xs()
                .bg(theme.primary.opacity(0.2)).text_color(theme.primary).child(updates.to_string())))
            .on_press_tab("server", selected, cx.listener(move |page, _, window, cx| if page.tab != tab {
                page.open(tab, window, cx);
            }))
    }

    fn render_tabs(&self, server: &Server, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let compact = window.viewport_size().width < px(1240.);
        let tabs: Vec<_> = TABS.into_iter().filter(|tab| tab.is_available(server)).map(|tab| self.render_tab(tab, server, compact, cx)).collect();
        let settings = ServerTab::Settings.is_available(server).then(|| self.render_tab(ServerTab::Settings, server, compact, cx));
        let theme = cx.theme();
        let radius = card_row::inner_radius(theme, px(4.));
        let bar = || h_flex().relative().p_1().gap_1().rounded(theme.radius_lg).bg(theme.popover.opacity(0.75)).border_1().border_color(theme.border);
        h_flex().w_full().flex_none().px_6().gap_2().items_start().justify_between()
            .child(bar().child(self.highlight.layer(radius)).min_w_0().flex_wrap().children(tabs))
            .children(settings.map(|settings| bar().child(self.highlight.layer(radius)).flex_none().child(settings)))
    }
}

impl Page for ServerPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for ServerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(server) = self.data.hosting.read(cx).server(&self.id).cloned() else {
            return div().into_any_element();
        };
        let hero = self.render_hero(&server, cx);
        let messages = self.render_messages(&server, cx);
        let tabs = self.render_tabs(&server, window, cx);
        let position = TABS.iter().position(|tab| *tab == self.tab).unwrap_or(TABS.len());
        let content = self.tab_switch.render(self.content.clone(), position, window, cx);
        v_flex().size_full()
            .child(hero)
            .when(!messages.is_empty(), |page| page.child(v_flex().w_full().flex_none().px_6().pb_4().gap_2().children(messages)))
            .child(tabs)
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn address_for_players() {
        let mut server: Server = serde_json::from_str(r#"{"id":"a","name":"A","software":"fabric","mcVersion":"1.21.1","loaderVersion":null,"role":"admin",
            "state":"stopped","processState":"stopped","note":null,"startedAt":null,"players":null,"memoryMb":1024,"memoryUsedMb":null,"port":25566,
            "playerAddress":"","iconVersion":null,"needsRestart":false,"sleepAfter":0,"modUpdates":0,"backupError":null,"job":null}"#).unwrap();
        assert_eq!(join_address(&server, Some("http://10.0.0.5:30253")).as_deref(), Some("10.0.0.5:25566"));
        assert_eq!(join_address(&server, Some("https://host.example/")).as_deref(), Some("host.example:25566"));
        server.port = Some(25565);
        assert_eq!(join_address(&server, Some("[fd00::1]:30253")).as_deref(), Some("[fd00::1]"));
        server.player_address = "mc.example".into();
        assert_eq!(join_address(&server, None).as_deref(), Some("mc.example"));
    }
}
