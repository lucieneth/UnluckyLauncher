use bridge::{
    handle::BackendHandle,
    instance::{ContentFolder, InstanceID, InstanceStatus},
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable, Theme, WindowExt, button::ButtonVariants, h_flex, v_flex
};
use serde::{Deserialize, Serialize};

use crate::deck::pad::OnPress;
use crate::component::controls::Button;
use crate::{
    component::{depth, motion::{SlidingHighlight, TabSwitch}, instance_list::render_instance_icon, section::lavender_button},
    entity::{DataEntities, instance::InstanceEntry}, game_output::GameOutputRoot, icon::UnluckyIcon, interface_config::InterfaceConfig, pages::{instance::{backups_subpage::InstanceBackupsSubpage, content_subpage::InstanceContentSubpage, logs_subpage::InstanceLogsSubpage, quickplay_subpage::InstanceQuickplaySubpage, settings_subpage::InstanceSettingsSubpage}, page::Page, quickplay::{render_launch_progress, render_running}}, root
};

use super::content_subpage::ContentType;

pub struct InstancePage {
    data: DataEntities,
    pub instance: Entity<InstanceEntry>,
    subpage: InstanceSubpage,
    tab_highlight: SlidingHighlight,
    tab_switch: TabSwitch,
    _instance_subscription: Subscription,
}

impl InstancePage {
    pub fn new(instance_id: InstanceID, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instance = data.instances.read(cx).entries.get(&instance_id).unwrap().clone();

        let instance_subpage = InterfaceConfig::get(cx).instance_subpage;
        let subpage = instance_subpage.create(&instance, data, data.backend_handle.clone(), window, cx);

        let subpage = subpage.unwrap_or_else(|| {
            InterfaceConfig::get_mut(cx).instance_subpage = InstanceSubpageType::Quickplay;
            InstanceSubpageType::Quickplay.create(&instance, data, data.backend_handle.clone(), window, cx).unwrap()
        });

        // The hero shows status, playtime and launch progress.
        let _instance_subscription = cx.observe(&instance, |_, _, cx| cx.notify());

        // The tabs show how much of each content there is.
        for content in instance.read(cx).content.values().cloned().collect::<Vec<_>>() {
            cx.observe(&content, |_, _, cx| cx.notify()).detach();
        }

        Self {
            tab_highlight: SlidingHighlight::default(),
            tab_switch: TabSwitch::default(),
            _instance_subscription,
            data: data.clone(),
            instance,
            subpage,
        }
    }
}

fn start_again_button(id: InstanceID, name: SharedString, data: DataEntities) -> Button {
    Button::new("start_again")
        .large()
        .size(px(40.))
        .icon(UnluckyIcon::Play)
        .tooltip(t::instance::already_running::start_anyway())
        .on_click(move |_, window, cx| {
            let name = name.clone();
            let data = data.clone();
            window.open_dialog(cx, move |dialog, _, _| {
                dialog.title(t::instance::already_running::title())
                    .overlay_closable(false)
                    .flex()
                    .line_height(rems(1.2))
                    .child(t::instance::already_running::body())
                    .child(div().h_2())
                    .child(t::instance::already_running::body2())
                    .footer(h_flex()
                        .gap_2()
                        .w_full()
                        .child(Button::new("cancel")
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx))
                            .flex_grow(1.0))
                        .child(Button::new("ok")
                            .primary()
                            .label(t::instance::already_running::start_anyway())
                            .on_click({
                                let name = name.clone();
                                let data = data.clone();
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    root::start_instance(id, name.clone(), None, &data, window, cx);
                                }
                            })))
            })
        })
}

/// Play, launch progress or the running clock, depending on what the instance is doing.
fn launch_control(entry: &InstanceEntry, data: &DataEntities, cx: &App) -> AnyElement {
    let id = entry.id;
    if let Some(launch) = entry.launch.clone() {
        return render_launch_progress(launch, cx);
    }
    match entry.status {
        InstanceStatus::NotRunning => {
            let name = entry.name.clone();
            let data = data.clone();
            let radius = cx.theme().radius;
            let button = lavender_button("start_instance", true, move |_, window, cx| {
                root::start_instance(id, name.clone(), None, &data, window, cx);
            })
                .h(px(44.))
                .min_w(px(150.))
                .px_6()
                .gap_2()
                .rounded(radius)
                .font_weight(FontWeight::BOLD)
                .child(Icon::new(UnluckyIcon::Play).size_5())
                .child(SharedString::from(t::instance::play()));
            depth::glow(button, radius, cx).into_any_element()
        },
        InstanceStatus::Launching => {
            Button::new("launching").large().loading(true).label(t::instance::start::starting()).into_any_element()
        },
        InstanceStatus::Stopping => {
            let backend_handle = data.backend_handle.clone();
            Button::new("stopping")
                .large()
                .danger()
                .icon(UnluckyIcon::Loader)
                .label(t::instance::start::stopping())
                .on_click(move |_, _, _| backend_handle.send(MessageToBackend::KillInstance { id }))
                .into_any_element()
        },
        InstanceStatus::Running => h_flex()
            .gap_2()
            .child(render_running(entry, data, cx))
            .child(start_again_button(id, entry.name.clone(), data.clone()))
            .into_any_element(),
    }
}

fn meta_chip(icon: UnluckyIcon, text: impl Into<SharedString>, theme: &Theme) -> Div {
    h_flex()
        .flex_none()
        .h(px(26.))
        .px_2p5()
        .gap_1p5()
        .rounded_full()
        .text_sm()
        .bg(theme.background.opacity(0.55))
        .border_1()
        .border_color(theme.foreground.opacity(0.12))
        .child(Icon::new(icon).small().text_color(theme.primary))
        .child(text.into())
}

impl InstancePage {
    fn render_hero(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = self.instance.update(cx, |entry, cx| render_instance_icon(entry, 72, cx));
        let entry = self.instance.read(cx);
        let theme = cx.theme();
        let version = format!("{} {}",
            entry.configuration.loader.pretty_name(), entry.configuration.minecraft_version.as_str());
        let playtime = super::quickplay_subpage::format_playtime(entry.playtime.total_secs);
        let dot_minecraft = entry.dot_minecraft_folder.clone();

        h_flex()
            .w_full()
            .flex_none()
            .px_6()
            .pt_3()
            .pb_5()
            .gap_5()
            .items_center()
            .child(div()
                .flex_none()
                .p_2()
                .rounded(theme.radius_lg)
                .bg(theme.background.opacity(0.5))
                .border_1()
                .border_color(theme.foreground.opacity(0.16))
                .shadow(depth::shadows(0.5))
                .child(icon))
            .child(v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(div()
                    .font_family(crate::interface_config::HEADING_FONT)
                    .font_weight(FontWeight::BOLD)
                    .text_size(rems(2.25))
                    .line_height(rems(2.5))
                    .truncate()
                    .child(entry.name.clone()))
                .child(h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(meta_chip(UnluckyIcon::Layers, version, theme))
                    .child(meta_chip(UnluckyIcon::Clock, t::quickplay::played(playtime.as_ref()), theme))))
            .child(h_flex()
                .flex_none()
                .gap_2()
                .child(launch_control(entry, &self.data, cx))
                .child(Button::new("open_dot_minecraft")
                    .large()
                    .size(px(44.))
                    .icon(UnluckyIcon::FolderOpen)
                    .tooltip(t::instance::open_folder())
                    .on_click(move |_, window, cx| crate::open_folder(&dot_minecraft, window, cx))))
    }

    fn render_tab(
        &self, tab: InstanceSubpageType, icon: UnluckyIcon, label: impl Into<SharedString>,
        count: Option<Option<usize>>, compact: bool, cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let selected = self.subpage.page_type() == tab;
        h_flex()
            .id(("instance-tab", tab as usize))
            .relative()
            .flex_none()
            .h(px(34.))
            .px(px(if compact { 11. } else { 14. }))
            .gap_2()
            .rounded(crate::component::card_row::inner_radius(theme, px(4.)))
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|this| if selected {
                this.child(self.tab_highlight.marker(tab as usize)).text_color(theme.foreground)
            } else {
                this.text_color(theme.muted_foreground)
                    .hover(|this| this.bg(theme.foreground.opacity(0.07)).text_color(theme.foreground))
            })
            .when(selected || !compact, |this| {
                this.child(Icon::new(icon).small().when(selected, |icon| icon.text_color(theme.primary)))
            })
            .child(label.into())
            // The badge has its place before the number is known, so the tabs never shift.
            .when_some(count, |this, count| this.child(h_flex()
                .justify_center()
                .min_w(px(28.))
                .px_1p5()
                .rounded_full()
                .text_xs()
                .bg(theme.foreground.opacity(0.1))
                .when_some(count, |this, count| this.child(count.to_string()))
                .when(count.is_none(), |this| this.child("\u{2013}"))))
            .on_press_tab("instance", selected, cx.listener(move |_, _, _, cx| {
                InterfaceConfig::get_mut(cx).instance_subpage = tab;
                cx.notify();
            }))
    }

    fn render_tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entry = self.instance.read(cx);
        let show_shaders = entry.configuration.show_shader_tab || matches!(self.subpage, InstanceSubpage::Shaders(_));
        let show_live_output = entry.live_game_output.is_some();
        let count = |folder: ContentFolder| entry.content[folder].read(cx).as_ref().map(|content| content.len());
        let mods = count(ContentFolder::Mods);
        let resource_packs = count(ContentFolder::ResourcePacks);
        let shaders = count(ContentFolder::Shaders);

        // Icons of the other tabs give way first, so the switcher stays on one line.
        let compact = window.viewport_size().width < px(1060.);
        let mut tabs = vec![
            self.render_tab(InstanceSubpageType::Quickplay, UnluckyIcon::Rocket, t::instance::quickplay(), None, compact, cx),
            self.render_tab(InstanceSubpageType::Mods, UnluckyIcon::Puzzle, t::instance::content::mods(), Some(mods), compact, cx),
            self.render_tab(InstanceSubpageType::ResourcePacks, UnluckyIcon::Palette, t::instance::content::resourcepacks(), Some(resource_packs), compact, cx),
        ];
        if show_shaders {
            tabs.push(self.render_tab(InstanceSubpageType::Shaders, UnluckyIcon::Sun, t::instance::content::shaders(), Some(shaders), compact, cx));
        }
        tabs.push(self.render_tab(InstanceSubpageType::Backups, UnluckyIcon::Archive, t::instance::backups_tab(), None, compact, cx));
        tabs.push(self.render_tab(InstanceSubpageType::Logs, UnluckyIcon::Scroll, t::instance::logs::title(), None, compact, cx));
        if show_live_output {
            tabs.push(self.render_tab(InstanceSubpageType::LiveGameOutput, UnluckyIcon::SquareTerminal, t::instance::live_game_output(), None, compact, cx));
        }
        let settings = self.render_tab(InstanceSubpageType::Settings, UnluckyIcon::Settings, t::settings::title(), None, compact, cx);

        let theme = cx.theme();
        let radius = crate::component::card_row::inner_radius(theme, px(4.));
        let bar = || h_flex()
            .relative()
            .p_1()
            .gap_1()
            .rounded(theme.radius_lg)
            .bg(theme.popover.opacity(0.75))
            .border_1()
            .border_color(theme.border)
            .child(self.tab_highlight.layer(radius));
        h_flex()
            .w_full()
            .flex_none()
            .px_6()
            .gap_2()
            .items_start()
            .justify_between()
            .child(bar().min_w_0().flex_wrap().children(tabs))
            .child(bar().flex_none().child(settings))
    }
}

impl Page for InstancePage {
    // Everything lives in the hero, so the title bar only shows where you are.
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for InstancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let instance_subpage = InterfaceConfig::get(cx).instance_subpage;
        if instance_subpage != self.subpage.page_type() {
            let subpage = instance_subpage.create(&self.instance, &self.data, self.data.backend_handle.clone(), window, cx);

            self.subpage = subpage.unwrap_or_else(|| {
                InterfaceConfig::get_mut(cx).instance_subpage = InstanceSubpageType::Quickplay;
                InstanceSubpageType::Quickplay.create(&self.instance, &self.data, self.data.backend_handle.clone(), window, cx).unwrap()
            });
        }

        self.instance.read(cx).content_states.observe_all();

        // Update live game output
        if let InstanceSubpage::LiveGameOutput(current_output) = &self.subpage
            && let Some(desired_output) = &self.instance.read(cx).live_game_output
            && current_output != desired_output
        {
            self.subpage = InstanceSubpage::LiveGameOutput(desired_output.clone());
        }

        v_flex()
            .size_full()
            .child(self.render_hero(cx))
            .child(self.render_tabs(window, cx))
            .child(self.tab_switch.render(self.subpage.clone().into_view(), self.subpage.page_type().position(), window, cx))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceSubpageType {
    #[default]
    Quickplay,
    Logs,
    Mods,
    ResourcePacks,
    Shaders,
    Backups,
    Settings,
    LiveGameOutput,
}

impl InstanceSubpageType {
    /// The place of the tab in its row
    fn position(self) -> usize {
        match self {
            Self::Quickplay => 0,
            Self::Mods => 1,
            Self::ResourcePacks => 2,
            Self::Shaders => 3,
            Self::Backups => 4,
            Self::Logs => 5,
            Self::LiveGameOutput => 6,
            Self::Settings => 7,
        }
    }

    pub fn create(
        self,
        instance: &Entity<InstanceEntry>,
        data: &DataEntities,
        backend_handle: BackendHandle,
        window: &mut gpui::Window,
        cx: &mut App
    ) -> Option<InstanceSubpage> {
        Some(match self {
            InstanceSubpageType::Quickplay => InstanceSubpage::Quickplay(cx.new(|cx| {
                InstanceQuickplaySubpage::new(instance, data, window, cx)
            })),
            InstanceSubpageType::Logs => InstanceSubpage::Logs(cx.new(|cx| {
                InstanceLogsSubpage::new(instance, backend_handle, window, cx)
            })),
            InstanceSubpageType::Mods => InstanceSubpage::Mods(cx.new(|cx| {
                InstanceContentSubpage::new(instance, ContentType::Mods, data, backend_handle, window, cx)
            })),
            InstanceSubpageType::ResourcePacks => InstanceSubpage::ResourcePacks(cx.new(|cx| {
                InstanceContentSubpage::new(instance, ContentType::ResourcePacks, data, backend_handle, window, cx)
            })),
            InstanceSubpageType::Shaders => InstanceSubpage::Shaders(cx.new(|cx| {
                InstanceContentSubpage::new(instance, ContentType::Shaders, data, backend_handle, window, cx)
            })),
            InstanceSubpageType::Backups => InstanceSubpage::Backups(cx.new(|cx| {
                InstanceBackupsSubpage::new(instance, backend_handle, window, cx)
            })),
            InstanceSubpageType::Settings => InstanceSubpage::Settings(cx.new(|cx| {
                InstanceSettingsSubpage::new(instance, data, backend_handle, window, cx)
            })),
            InstanceSubpageType::LiveGameOutput => {
                if let Some(game_output) = instance.read(cx).live_game_output.clone() {
                    InstanceSubpage::LiveGameOutput(game_output)
                } else {
                    return None;
                }
            },
        })
    }
}

#[derive(Clone)]
pub enum InstanceSubpage {
    Quickplay(Entity<InstanceQuickplaySubpage>),
    Logs(Entity<InstanceLogsSubpage>),
    Mods(Entity<InstanceContentSubpage>),
    ResourcePacks(Entity<InstanceContentSubpage>),
    Shaders(Entity<InstanceContentSubpage>),
    Backups(Entity<InstanceBackupsSubpage>),
    Settings(Entity<InstanceSettingsSubpage>),
    LiveGameOutput(Entity<GameOutputRoot>),
}

impl InstanceSubpage {
    pub fn page_type(&self) -> InstanceSubpageType {
        match self {
            InstanceSubpage::Quickplay(_) => InstanceSubpageType::Quickplay,
            InstanceSubpage::Logs(_) => InstanceSubpageType::Logs,
            InstanceSubpage::Mods(_) => InstanceSubpageType::Mods,
            InstanceSubpage::ResourcePacks(_) => InstanceSubpageType::ResourcePacks,
            InstanceSubpage::Shaders(_) => InstanceSubpageType::Shaders,
            InstanceSubpage::Backups(_) => InstanceSubpageType::Backups,
            InstanceSubpage::Settings(_) => InstanceSubpageType::Settings,
            InstanceSubpage::LiveGameOutput(_) => InstanceSubpageType::LiveGameOutput,
        }
    }

    pub fn into_view(self) -> AnyView {
        match self {
            Self::Quickplay(entity) => entity.into(),
            Self::Logs(entity) => entity.into(),
            Self::Mods(entity) => entity.into(),
            Self::ResourcePacks(entity) => entity.into(),
            Self::Shaders(entity) => entity.into(),
            Self::Backups(entity) => entity.into(),
            Self::Settings(entity) => entity.into(),
            Self::LiveGameOutput(entity) => entity.into(),
        }
    }
}
