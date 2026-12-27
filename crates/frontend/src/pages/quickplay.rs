use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox};
use crate::component::fluid_menu::{Align, FluidPopover, MenuRow, Placement, menu_rows};
use crate::component::motion::stagger_in;
use crate::component::section::{lavender_button, section_header};
use std::{ffi::OsString, time::Duration};

use bridge::{
    handle::BackendHandle,
    instance::{InstanceID, InstanceServerSummary, InstanceStatus, InstanceWorldSummary},
    message::{MessageToBackend, QuickPlayLaunch},
    meta::MetadataRequest,
    serial::AtomicOptionSerial,
};
use gpui::{prelude::*, *};
use crate::component::select::{Select, SelectEvent, SelectState};
use gpui_component::{
    ActiveTheme as _, Colorize, Disableable, Icon, Sizable, StyledExt, Theme,
    button::{ButtonCustomVariant, ButtonVariants},
    
    h_flex,
    hover_card::HoverCard,
    spinner::Spinner,
    v_flex,
};
use schema::{quickplay::QuickplayPreset, version_manifest::{MinecraftVersionManifest, MinecraftVersionType}};

use crate::{
    component::{instance_list::{render_instance_icon, render_play_button}, responsive_grid::ResponsiveGrid},
    entity::{
        DataEntities,
        instance::{InstanceAddedEvent, InstanceEntry, InstanceModifiedEvent, InstanceMovedToTopEvent, InstanceRemovedEvent},
        metadata::{AsMetadataResult, FrontendMetadata, FrontendMetadataResult, FrontendMetadataState},
    },
    icon::UnluckyIcon,
    interface_config::InterfaceConfig,
    pages::{instances_page::{InstancesSection, VersionList}, page::Page, store_page::StoreKind},
    png_render_cache, root, ui,
};

mod deck;

const WORLD_BATCH: usize = 4;
const SERVER_BATCH: usize = 5;

pub struct QuickplayPage {
    world_limit: usize,
    server_limit: usize,
    instances_section: Entity<InstancesSection>,
    data: DataEntities,
    backend_handle: BackendHandle,
    versions: Entity<FrontendMetadataState>,
    minecraft_version_dropdown: Entity<SelectState<VersionList>>,
    latest_version: Option<SharedString>,
    loaded_versions: bool,
    error_loading_versions: Option<SharedString>,
    /// Instance whose worlds and servers are currently observed.
    observed_instance: Option<InstanceID>,
    worlds_serial: AtomicOptionSerial,
    servers_serial: AtomicOptionSerial,
    _observed_instance_subscriptions: Vec<Subscription>,
    _instances_subscriptions: Vec<Subscription>,
    _versions_updated_subscription: Subscription,
}

impl QuickplayPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let versions = FrontendMetadata::request(&data.metadata, MetadataRequest::MinecraftVersionManifest, cx);

        let minecraft_version_dropdown =
            cx.new(|cx| {
                SelectState::new(VersionList::default(), None, window, cx).searchable(true)
            });

        cx.subscribe(&minecraft_version_dropdown, Self::on_minecraft_version_selected).detach();

        let _versions_updated_subscription = cx.observe_in(&versions, window, move |this, _, window, cx| {
            this.reload_version_dropdown(window, cx);
        });

        let instances = &data.instances;
        let _instances_subscriptions = vec![
            cx.subscribe(instances, |_, _, _: &InstanceAddedEvent, cx| cx.notify()),
            cx.subscribe(instances, |_, _, _: &InstanceRemovedEvent, cx| cx.notify()),
            cx.subscribe(instances, |_, _, _: &InstanceModifiedEvent, cx| cx.notify()),
            cx.subscribe(instances, |_, _, _: &InstanceMovedToTopEvent, cx| cx.notify()),
        ];

        let mut this = Self {
            world_limit: WORLD_BATCH,
            server_limit: SERVER_BATCH,
            instances_section: cx.new(|cx| InstancesSection::new(data, window, cx)),
            data: data.clone(),
            backend_handle: data.backend_handle.clone(),
            versions,
            minecraft_version_dropdown,
            latest_version: None,
            loaded_versions: false,
            error_loading_versions: None,
            observed_instance: None,
            worlds_serial: AtomicOptionSerial::default(),
            servers_serial: AtomicOptionSerial::default(),
            _observed_instance_subscriptions: Vec::new(),
            _instances_subscriptions,
            _versions_updated_subscription,
        };

        this.reload_version_dropdown(window, cx);

        this
    }

    /// Launch the instance shown in the hero, if it is idle.
    pub fn play_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launch_selected(None, window, cx);
    }

    fn launch_selected(&self, target: Option<(InstanceID, QuickPlayLaunch)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(instance) = self.selected_instance(&self.instances(cx), cx) else { return };
        let entry = instance.read(cx);
        // Never send a world or server from a stale card to a different instance.
        if target.as_ref().is_some_and(|(owner, _)| *owner != entry.id) {
            cx.notify();
            return;
        }
        if entry.status != InstanceStatus::NotRunning || entry.launch.is_some() {
            return;
        }
        root::start_instance(entry.id, entry.name.clone(), target.map(|(_, launch)| launch), &self.data, window, cx);
    }

    /// Real instances, i.e. everything except the hidden instance used by preset quickplay.
    fn instances(&self, cx: &App) -> Vec<Entity<InstanceEntry>> {
        self.data.instances.read(cx).entries.values()
            .filter(|entry| entry.read(cx).name != schema::quickplay::INSTANCE_NAME)
            .cloned()
            .collect()
    }

    pub fn has_instances(&self, cx: &App) -> bool {
        !self.instances(cx).is_empty()
    }

    /// The instance chosen in the hero selector, or the most recently played one.
    fn selected_instance(&self, instances: &[Entity<InstanceEntry>], cx: &App) -> Option<Entity<InstanceEntry>> {
        if let Some(name) = InterfaceConfig::get(cx).quickplay_instance.as_ref()
            && let Some(found) = instances.iter().find(|entry| &entry.read(cx).name == name)
        {
            return Some(found.clone());
        }
        instances.iter()
            .max_by_key(|entry| entry.read(cx).playtime.last_played_unix_ms.unwrap_or(i64::MIN))
            .cloned()
    }

    /// Observe the selected instance and its worlds and servers, and ask the backend to load them.
    fn observe_instance(&mut self, instance: &Entity<InstanceEntry>, cx: &mut Context<Self>) {
        let entry = instance.read(cx);
        let id = entry.id;

        if self.observed_instance != Some(id) {
            self.observed_instance = Some(id);
            self.world_limit = WORLD_BATCH;
            self.server_limit = SERVER_BATCH;
            self.worlds_serial = AtomicOptionSerial::default();
            self.servers_serial = AtomicOptionSerial::default();
            let worlds = entry.worlds.clone();
            let servers = entry.servers.clone();
            self._observed_instance_subscriptions = vec![
                cx.observe(instance, |_, _, cx| cx.notify()),
                cx.observe(&worlds, |_, _, cx| cx.notify()),
                cx.observe(&servers, |_, _, cx| cx.notify()),
            ];
        }

        let entry = instance.read(cx);
        entry.worlds_state.set_observed();
        if entry.worlds_state.should_load() {
            self.backend_handle.send_with_serial(MessageToBackend::RequestLoadWorlds { id }, &self.worlds_serial);
        }
        entry.servers_state.set_observed();
        if entry.servers_state.should_load() {
            self.backend_handle.send_with_serial(MessageToBackend::RequestLoadServers { id }, &self.servers_serial);
        }
    }
}

impl Page for QuickplayPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for QuickplayPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let instances = self.instances(cx);
        let selected = self.selected_instance(&instances, cx);

        let mut content = v_flex().w_full().px_8().pb_8().gap_8();

        let Some(selected) = selected else {
            return content.child(self.render_welcome(cx)).into_any_element();
        };
        {
            self.observe_instance(&selected, cx);
            let entry = selected.read(cx).clone();
            if crate::deck::is_active(cx) {
                return self.render_deck(&entry, &instances, window, cx);
            }

            content = content
                .child(stagger_in(div().child(self.render_hero(&entry, &instances, cx)), format!("hero-{}", entry.id.index), 0))
                .child(h_flex()
                    .w_full()
                    .items_start()
                    .gap_8()
                    .child(v_flex().flex_1().min_w_0().child(self.render_worlds(&entry, cx)))
                    .child(v_flex().flex_1().min_w_0().child(self.render_servers(&entry, cx))))
                .child(self.instances_section.clone());
        }

        content.into_any_element()
    }
}

impl QuickplayPage {
    /// First run: no instances yet. Walks the user through signing in, starting a game and importing.
    fn render_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let account = self.data.accounts.read(cx).selected_account.clone();
        let theme = cx.theme().clone();

        let hero = v_flex()
            .pt_16()
            .pb_4()
            .gap_3()
            .child(div()
                .text_size(px(40.))
                .line_height(px(48.))
                .font_weight(FontWeight::BOLD)
                .child(t::quickplay::welcome::title()))
            .child(div().text_lg().text_color(theme.muted_foreground).child(t::quickplay::welcome::subtitle()));

        let step = |number: usize, icon: UnluckyIcon, title: SharedString, description: SharedString, done: bool| {
            v_flex()
                .w_full()
                .p_5()
                .gap_4()
                .rounded(theme.radius_lg)
                .border_1()
                .border_color(if done { theme.primary.opacity(0.6) } else { theme.border })
                .bg(theme.background.opacity(0.72))
                .child(h_flex()
                    .gap_4()
                    .items_center()
                    .child(div()
                        .size_12()
                        .flex_shrink_0()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme.primary.opacity(if done { 0.9 } else { 0.18 }))
                        .text_color(if done { theme.primary_foreground } else { theme.primary })
                        .child(Icon::new(if done { UnluckyIcon::Check } else { icon }).size_5()))
                    .child(v_flex()
                        .gap_1()
                        .child(div().text_xs().text_color(theme.primary).font_semibold()
                            .child(t::quickplay::welcome::step(number)))
                        .child(div().font_family(crate::interface_config::HEADING_FONT).text_lg().font_weight(FontWeight::BOLD).child(title))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(description))))
        };

        // 1. Account
        let signed_in = account.as_ref().is_some_and(|account| !account.offline);
        let account_step = step(1, UnluckyIcon::User, t::quickplay::welcome::account::title().into(),
            match &account {
                Some(account) => t::quickplay::welcome::account::signed_in(&account.username).into(),
                None => t::quickplay::welcome::account::description().into(),
            }, signed_in)
            .when(!signed_in, |this| this.child(h_flex().child(Button::new("welcome-sign-in")
                .primary()
                .icon(UnluckyIcon::User)
                .label(t::quickplay::welcome::account::button())
                .on_click(cx.listener(|this, _, window, cx| {
                    root::start_new_account_login(&this.backend_handle, window, cx);
                })))));

        // 2. First game: presets for an instant start, or a full instance.
        let create = Button::new("welcome-create-instance")
            .outline()
            .icon(UnluckyIcon::Plus)
            .label(t::quickplay::welcome::play::create())
            .on_click(cx.listener(|this, _, window, cx| {
                crate::modals::create_instance::open_create_instance(this.data.metadata.clone(), this.data.instances.clone(),
                    this.backend_handle.clone(), window, cx);
            }));
        let play_step = step(2, UnluckyIcon::Play, t::quickplay::welcome::play::title().into(),
            t::quickplay::welcome::play::description().into(), false)
            .child(self.render_new_game_controls(cx))
            .child(h_flex().child(create));

        // 3. Import or browse
        let bring_step = step(3, UnluckyIcon::Download, t::quickplay::welcome::bring::title().into(),
            t::quickplay::welcome::bring::description().into(), false)
            .child(h_flex()
                .gap_2()
                .child(Button::new("welcome-import")
                    .outline()
                    .icon(UnluckyIcon::Download)
                    .label(t::quickplay::welcome::bring::import())
                    .on_click(|_, window, cx| root::switch_page(ui::PageType::Import, &[ui::PageType::Quickplay], window, cx)))
                .child(Button::new("welcome-browse")
                    .outline()
                    .icon(UnluckyIcon::Compass)
                    .label(t::quickplay::welcome::bring::browse())
                    .on_click(|_, window, cx| root::switch_page(ui::PageType::Store { kind: StoreKind::Modpack, installing_for: None }, &[ui::PageType::Modpacks], window, cx))));

        v_flex()
            .w_full()
            .max_w(px(820.))
            .gap_4()
            .child(stagger_in(hero, "welcome-hero", 0))
            .child(stagger_in(account_step, "welcome-step-1", 1))
            .child(stagger_in(play_step, "welcome-step-2", 2))
            .child(stagger_in(bring_step, "welcome-step-3", 3))
            .into_any_element()
    }
}

impl QuickplayPage {
    fn render_hero(&self, entry: &InstanceEntry, instances: &[Entity<InstanceEntry>], cx: &mut Context<Self>) -> AnyElement {
        let in_deck = crate::deck::is_active(cx);
        let icon = render_instance_icon(entry, 20, cx);
        let loader_and_version = format!(
            "{} {}",
            entry.configuration.loader.pretty_name(),
            entry.configuration.minecraft_version.as_str(),
        );
        let playtime = crate::pages::instance::quickplay_subpage::format_playtime(entry.playtime.total_secs);
        let played = t::quickplay::played(playtime.as_ref());

        let names: Vec<SharedString> = instances.iter().map(|i| i.read(cx).name.clone()).collect();
        let selected_name = entry.name.clone();
        let page = cx.weak_entity();
        let instance_selector = FluidPopover::new(
            "quickplay-instance-menu",
            Placement::new(Align::Start).max_height(px(320.)),
            move |menu, _, cx| {
                // While it is open the menu draws the surface around the button.
                let shade = |opacity: f32| gpui::black().opacity(if menu.is_open() { 0. } else { opacity });
                Button::new("quickplay-instance-selector")
                    .map(|this| if in_deck { this.large().h(px(48.)) } else { this.small() })
                    .custom(ButtonCustomVariant::new(cx)
                        .color(shade(0.35))
                        .hover(shade(0.5))
                        .active(shade(0.6))
                        .foreground(if menu.is_open() { cx.theme().popover_foreground } else { gpui::white() }))
                    .child(h_flex().gap_2().child(icon).child(t::quickplay::instance()))
                    .dropdown_caret(true)
                    .on_click(menu.on_click())
            },
            move |menu, _, cx| {
                let rows = names.into_iter().map(|name| {
                    let page = page.clone();
                    let selected = name == selected_name;
                    MenuRow::new(name.clone(), move |_, _, cx| {
                        InterfaceConfig::get_mut(cx).quickplay_instance = Some(name.clone());
                        _ = page.update(cx, |_, cx| cx.notify());
                    }).checked(selected)
                });
                menu_rows(menu, rows.collect(), cx)
            },
        );

        let play_button = if let Some(launch) = entry.launch.clone() {
            render_launch_progress(launch, cx)
        } else if entry.status == InstanceStatus::Running || entry.status == InstanceStatus::Stopping {
            render_running(entry, &self.data, cx)
        } else if entry.status == InstanceStatus::NotRunning {
            let button = lavender_button("quickplay-hero-play", true, cx.listener(|page, _, window, cx| {
                page.play_selected(window, cx);
            }))
            .map(|this| if in_deck { this.h(deck::PLAY_HEIGHT).min_w(px(220.)).text_size(px(22.)) } else { this.h(px(40.)).min_w(px(150.)) })
            .px_5()
            .gap_2()
            .rounded(cx.theme().radius)
            .font_weight(FontWeight::BOLD)
            .child(Icon::new(UnluckyIcon::Play).size_5())
            .child(SharedString::from(t::instance::play()));
            crate::component::depth::glow(button, cx.theme().radius, cx).into_any_element()
        } else {
            render_play_button(entry, usize::MAX, self.data.clone()).large().min_w(px(150.)).into_any_element()
        };
        let settings_button = Button::new("quickplay-instance-settings")
            .large()
            .custom(ButtonCustomVariant::new(cx)
                .color(gpui::black().opacity(0.35))
                .hover(gpui::black().opacity(0.5))
                .active(gpui::black().opacity(0.6))
                .foreground(gpui::white()))
            .icon(UnluckyIcon::SlidersHorizontal)
            .map(|this| if in_deck { this.h(deck::PLAY_HEIGHT).px_5().label(t::deck::instance()) } else { this.tooltip(t::instance::view()) })
            .on_click({
                let name = entry.name.clone();
                move |_, window, cx| {
                    root::switch_page(ui::PageType::InstancePage { name: name.clone() },
                        &[ui::PageType::Quickplay], window, cx);
                }
            });

        // The artwork itself is drawn by the page frame behind the title bar.
        v_flex()
            .w_full()
            .map(|this| if in_deck { this.min_h(px(236.)).gap_2() } else { this.min_h(px(250.)).gap_3() })
            .justify_center()
            .items_start()
            .text_color(gpui::white())
            .child(instance_selector)
            .child(div()
                .font_family(crate::interface_config::HEADING_FONT)
                .font_weight(FontWeight::BOLD)
                .map(|this| if in_deck {
                    this.text_size(px(48.)).line_height(px(56.))
                } else {
                    this.text_size(rems(3.0)).line_height(rems(3.5))
                })
                .max_w_full()
                .truncate()
                .child(entry.name.clone()))
            .child(h_flex()
                .gap_5()
                .map(|this| if in_deck { this.text_size(px(18.)).line_height(px(27.)) } else { this.text_sm() })
                .text_color(gpui::white().opacity(0.85))
                .child(h_flex().gap_1p5()
                    .child(Icon::new(UnluckyIcon::Layers).small())
                    .child(loader_and_version))
                .child(h_flex().gap_1p5()
                    .child(Icon::new(UnluckyIcon::Clock).small())
                    .child(played)))
            .child(h_flex().map(|this| if in_deck { this.pt_1() } else { this.pt_3() }).gap_3().items_center().child(play_button).child(settings_button))
            .when_some(entry.crash.clone(), |this, crash| this.child(render_crash(entry, crash, &self.data, cx)))
            .into_any_element()
    }

    fn list_button(
        id: &'static str,
        count: Option<usize>,
        batch: usize,
        visible: usize,
        set_limit: fn(&mut Self, usize),
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let total = count?;
        if total <= batch {
            return None;
        }
        let expanded = visible >= total;
        Some(Button::new(id)
            .w_full()
            .outline()
            .icon(if expanded { UnluckyIcon::ChevronUp } else { UnluckyIcon::ChevronDown })
            .label(if expanded { t::quickplay::show_less() } else { t::quickplay::show_more() })
            .on_click(cx.listener(move |page, _, _, cx| {
                set_limit(page, if expanded { batch } else { visible + batch });
                cx.notify();
            })))
    }

    fn render_worlds(&self, entry: &InstanceEntry, cx: &mut Context<Self>) -> AnyElement {
        let worlds = entry.worlds.read(cx).clone();
        let count = worlds.as_ref().map(|w| w.len());
        let header = section_header(UnluckyIcon::Globe, t::instance::worlds(), count, cx.theme());

        let body = match worlds {
            None => loading(cx.theme()),
            Some(worlds) if worlds.is_empty() => crate::component::empty_state::EmptyState::new(UnluckyIcon::Globe, t::quickplay::no_worlds())
                .hint(t::empty::worlds_hint()).compact().into_any_element(),
            Some(worlds) => {
                let mut worlds: Vec<_> = worlds.iter().collect();
                worlds.sort_by_key(|world| std::cmp::Reverse(world.last_played));
                let can_launch = entry.status == InstanceStatus::NotRunning && entry.launch.is_none();
                let cards: Vec<AnyElement> = worlds.into_iter().take(self.world_limit).enumerate()
                    .map(|(index, world)| stagger_in(div().child(self.render_world_card(entry, world, index, can_launch, None, cx)),
                        format!("world-{}-{index}", entry.id.index), index % WORLD_BATCH).into_any_element())
                    .collect();
                ResponsiveGrid::new(Size::new(AvailableSpace::Definite(px(220.)), AvailableSpace::MinContent))
                    .w_full()
                    .gap_4()
                    .children(cards)
                    .into_any_element()
            },
        };

        v_flex().w_full().gap_3().child(header).child(body)
            .children(Self::list_button("quickplay-worlds-more", count, WORLD_BATCH, self.world_limit,
                |page, limit| page.world_limit = limit, cx))
            .into_any_element()
    }

    /// With a height it is a card of Deck mode, which is pressed as a whole.
    fn render_world_card(&self, entry: &InstanceEntry, world: &InstanceWorldSummary, index: usize, can_launch: bool, deck_height: Option<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let image = match world.png_icon.as_ref() {
            Some(png) => png_render_cache::render(png.clone(), cx),
            None => gpui::img(ImageSource::Resource(Resource::Embedded("images/default_world.png".into()))),
        };

        let mut details = Vec::new();
        if let Some(mode) = game_mode_name(world) {
            details.push(mode);
        }
        if let Some(when) = relative_day(world.last_played) {
            details.push(when);
        }

        let id = entry.id;
        let target = QuickPlayLaunch::Singleplayer(OsString::from(world.relative_path.file_name().unwrap_or_default()));
        let launch = cx.listener(move |page, _: &ClickEvent, window, cx| {
            page.launch_selected(Some((id, target.clone())), window, cx);
        });
        let (play, launch) = play_or_card(("quickplay-world-play", index), can_launch, deck_height, launch);

        let theme = cx.theme();
        let card_id = ElementId::NamedInteger("quickplay-world".into(), index as u64);
        let card = div()
            .w_full()
            .h(deck_height.unwrap_or(px(150.)))
            .rounded(theme.radius_lg)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(gpui::black().opacity(0.3))
            .child(image.absolute().inset_0().size_full().rounded(theme.radius_lg).object_fit(ObjectFit::Cover))
            .child(div().absolute().inset_0().rounded(theme.radius_lg).bg(linear_gradient(180.,
                linear_color_stop(gpui::black().opacity(0.0), 0.35),
                linear_color_stop(gpui::black().opacity(0.85), 1.))))
            .child(h_flex()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .p_3()
                .gap_2()
                .items_end()
                .child(v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(gpui::white())
                        .truncate()
                        .child(crate::component::section_code_text(&world.title, false, theme)))
                    .child(div()
                        .map(|this| if deck_height.is_some() { this.text_base() } else { this.text_xs() })
                        .text_color(gpui::white().opacity(0.75))
                        .truncate()
                        .child(details.join(" · "))))
                .children(play))
            .child(crate::component::depth::top_highlight(theme.radius_lg));
        let card = crate::component::depth::lift(card_id, card);
        match launch {
            Some(launch) => deck::pressable(("deck-world", index), card, can_launch, launch),
            None => card.into_any_element(),
        }
    }

    fn render_servers(&self, entry: &InstanceEntry, cx: &mut Context<Self>) -> AnyElement {
        let servers = entry.servers.read(cx).clone();
        let count = servers.as_ref().map(|s| s.len());
        let header = section_header(UnluckyIcon::Server, t::instance::servers(), count, cx.theme());

        let body = match servers {
            None => loading(cx.theme()),
            Some(servers) if servers.is_empty() => crate::component::empty_state::EmptyState::new(UnluckyIcon::Server, t::quickplay::no_servers())
                .hint(t::empty::servers_hint()).compact().into_any_element(),
            Some(servers) => {
                let can_launch = entry.status == InstanceStatus::NotRunning && entry.launch.is_none();
                let rows: Vec<AnyElement> = servers.iter().take(self.server_limit).enumerate()
                    .map(|(index, server)| stagger_in(div().child(self.render_server_row(entry, server, index, can_launch, None, cx)),
                        format!("server-{}-{index}", entry.id.index), index % SERVER_BATCH).into_any_element())
                    .collect();
                v_flex().w_full().gap_2().children(rows).into_any_element()
            },
        };

        v_flex().w_full().gap_3().child(header).child(body)
            .children(Self::list_button("quickplay-servers-more", count, SERVER_BATCH, self.server_limit,
                |page, limit| page.server_limit = limit, cx))
            .into_any_element()
    }

    /// With a height it is a row of Deck mode, which is pressed as a whole.
    fn render_server_row(&self, entry: &InstanceEntry, server: &InstanceServerSummary, index: usize, can_launch: bool, deck_height: Option<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let hide_address = InterfaceConfig::get(cx).hide_server_addresses;
        let icon = match server.png_icon.as_ref() {
            Some(png) => png_render_cache::render(png.clone(), cx),
            None => gpui::img(ImageSource::Resource(Resource::Embedded("images/default_world.png".into()))),
        };

        let id = entry.id;
        let target = QuickPlayLaunch::Multiplayer(OsString::from(server.ip.to_string()));
        let launch = cx.listener(move |page, _: &ClickEvent, window, cx| {
            page.launch_selected(Some((id, target.clone())), window, cx);
        });
        let (play, launch) = play_or_card(("quickplay-server-play", index), can_launch, deck_height, launch);

        // servers.dat entries may have a blank name; fall back to the address
        let has_name = !server.name.trim().is_empty();
        let display_name: SharedString = if has_name {
            SharedString::from(server.name.clone())
        } else if hide_address {
            t::common::unknown().into()
        } else {
            SharedString::from(server.ip.clone())
        };

        let theme = cx.theme();
        // Second line: the server's MOTD (first line only), otherwise its address.
        let motd = server.status.as_ref().map(|status| single_line(&status.description))
            .filter(|motd| !motd.content.trim().is_empty());
        let subtitle: Option<AnyElement> = match motd {
            Some(motd) => Some(crate::component::create_styled_text(&motd, false).into_any_element()),
            None if has_name && !hide_address => Some(SharedString::from(server.ip.clone()).into_any_element()),
            None => None,
        };

        let players = server.status.as_ref().and_then(|status| status.players.as_ref())
            .map(|players| format!("{} / {}", players.online, players.max));
        let ping = server.ping.map(|ping| {
            let millis = ping.as_millis();
            (format!("{} ms", millis), ping_color(millis, theme))
        });
        let status_text: Option<SharedString> = if server.status.is_none() {
            Some(if server.pinging {
                t::instance::quickplay::pinging().into()
            } else {
                t::instance::quickplay::unable_to_get_status().into()
            })
        } else {
            None
        };

        let card_id = ElementId::NamedInteger("quickplay-server".into(), index as u64);
        let row = h_flex()
            .w_full()
            .px_3()
            .map(|this| match deck_height { Some(height) => this.h(height), None => this.py_2p5() })
            .gap_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .child(icon.size(px(44.)).min_w(px(44.)).rounded(theme.radius))
            .child(v_flex()
                .flex_1()
                .min_w_0()
                .when(deck_height.is_none(), |this| this.gap_0p5())
                .child(div().font_weight(FontWeight::BOLD).truncate()
                    .when(deck_height.is_some(), |this| this.text_size(px(19.)).line_height(px(24.)))
                    .child(display_name))
                .when_some(subtitle, |this, subtitle| this.child(div()
                    .map(|this| if deck_height.is_some() { this.text_size(px(16.)).line_height(px(21.)) } else { this.text_xs() })
                    .text_color(theme.muted_foreground)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(subtitle))))
            .when_some(status_text, |this, text| this.child(div()
                .map(|this| if deck_height.is_some() { this.text_sm() } else { this.text_xs() })
                .text_color(theme.muted_foreground)
                .child(text)))
            .when_some(players, |this, players| this.child(h_flex()
                .gap_1p5()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(Icon::new(UnluckyIcon::Users).small())
                .child(players)))
            .when_some(ping, |this, (text, color)| this.child(h_flex()
                .min_w(px(64.))
                .gap_1p5()
                .justify_end()
                .text_sm()
                .text_color(color)
                .child(Icon::new(UnluckyIcon::Signal).small())
                .child(text)))
            .children(play);
        let row = crate::component::depth::lift_row(card_id, row, theme.secondary.opacity(0.5), theme.secondary.opacity(0.85));
        match launch {
            Some(launch) => deck::pressable(("deck-server", index), row, can_launch, launch),
            None => row.into_any_element(),
        }
    }

    /// Presets are only available on the welcome screen, before the first instance exists.
    fn render_new_game_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let version_dropdown = Select::new(&self.minecraft_version_dropdown)
            .title_prefix(format!("{}: ", t::instance::mc_version()))
            .search_placeholder(t::common::search());
        let show_snapshots_button = Checkbox::new("show_snapshots")
            .checked(InterfaceConfig::get(cx).show_snapshots_in_create_instance)
            .label(t::instance::show_snapshots())
            .on_click(cx.listener(move |this, show, window, cx| {
                InterfaceConfig::get_mut(cx).show_snapshots_in_create_instance = *show;
                this.reload_version_dropdown(window, cx);
            }));
        let play = Button::new("quickplay-new-game-play")
            .primary()
            .large()
            .icon(UnluckyIcon::Play)
            .label(t::instance::play())
            .disabled(!self.loaded_versions)
            .on_click(cx.listener(|this, _, window, cx| {
                if !this.instances(cx).is_empty() {
                    cx.notify();
                    return;
                }
                let Some(minecraft_version) = this.minecraft_version_dropdown.read(cx).selected_value() else {
                    return;
                };
                crate::root::start_quickplay(InterfaceConfig::get(cx).quickplay_preset, minecraft_version.as_str().into(),
                    None, this.backend_handle.clone(), window, cx);
            }));

        let theme = cx.theme();
        v_flex()
            .gap_4()
            .child(h_flex()
                .gap_3()
                .flex_wrap()
                .child(Preset(QuickplayPreset::Vanilla))
                .child(Preset(QuickplayPreset::Performance))
                .child(Preset(QuickplayPreset::Expanded)))
            .child(h_flex()
                .gap_4()
                .flex_wrap()
                .items_center()
                .child(v_flex().gap_2().child(div().min_w(px(260.)).child(version_dropdown)).child(show_snapshots_button))
                .child(play))
            .when_some(self.error_loading_versions.clone(), |this, error| this.child(div()
                .text_sm()
                .text_color(theme.danger)
                .child(error)))
            .into_any_element()
    }
}

/// The Play button of a card, or in Deck mode what pressing the card does.
fn play_or_card<F: Fn(&ClickEvent, &mut Window, &mut App) + 'static>(
    id: impl Into<ElementId>, can_launch: bool, deck_height: Option<Pixels>, launch: F,
) -> (Option<Stateful<Div>>, Option<F>) {
    if deck_height.is_some() {
        return (None, Some(launch));
    }
    let button = lavender_button(id, can_launch, launch).size_8().rounded_full().child(Icon::new(UnluckyIcon::Play).size_4());
    (Some(button), None)
}

/// The first non-empty line of a MOTD, trimmed, keeping its colour runs.
fn single_line(text: &schema::text_component::FlatTextComponent) -> schema::text_component::FlatTextComponent {
    // MOTDs are centred with leading spaces for the in-game list; drop them here.
    let first_line = text.content.split('\n').find(|line| !line.trim().is_empty()).unwrap_or("");
    let line_start = first_line.as_ptr() as usize - text.content.as_ptr() as usize;
    let start = line_start + (first_line.len() - first_line.trim_start().len());
    let end = line_start + first_line.trim_end().len();
    schema::text_component::FlatTextComponent {
        content: text.content[start..end].to_string(),
        runs: text.runs.iter()
            .filter(|run| run.range.start < end && run.range.end > start)
            .map(|run| {
                let mut run = run.clone();
                run.range = (run.range.start.max(start) - start)..(run.range.end.min(end) - start);
                run
            })
            .collect(),
    }
}

pub(crate) fn loading(theme: &Theme) -> AnyElement {
    h_flex()
        .w_full()
        .h_24()
        .justify_center()
        .child(Spinner::new().color(theme.muted_foreground).with_size(px(28.0)))
        .into_any_element()
}

pub(crate) fn ping_color(millis: u128, theme: &Theme) -> Hsla {
    if millis < 25 {
        theme.success
    } else if millis < 175 {
        theme.warning.mix_oklab(theme.success, (millis - 25) as f32 / 150.0)
    } else if millis < 575 {
        theme.danger.mix_oklab(theme.warning, (millis - 175) as f32 / 400.0)
    } else {
        theme.danger
    }
}

fn game_mode_name(world: &InstanceWorldSummary) -> Option<String> {
    if world.hardcore {
        return Some(t::quickplay::game_mode::hardcore().to_string());
    }
    let name = match world.game_mode? {
        0 => t::quickplay::game_mode::survival(),
        1 => t::quickplay::game_mode::creative(),
        2 => t::quickplay::game_mode::adventure(),
        3 => t::quickplay::game_mode::spectator(),
        _ => return None,
    };
    Some(name.to_string())
}

/// "Today", "Yesterday", "N days ago" or a date, based on the local calendar day.
pub(crate) fn relative_day(last_played_ms: i64) -> Option<String> {
    use chrono::{Local, TimeZone};
    if last_played_ms <= 0 {
        return None;
    }
    let played = Local.timestamp_millis_opt(last_played_ms).single()?;
    let days = (Local::now().date_naive() - played.date_naive()).num_days();
    Some(match days {
        ..=0 => t::quickplay::today().to_string(),
        1 => t::quickplay::yesterday().to_string(),
        2..=30 => t::quickplay::days_ago(days as usize).to_string(),
        _ => played.format("%d.%m.%Y").to_string(),
    })
}

impl QuickplayPage {
    pub fn reload_version_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.update_entity(&self.minecraft_version_dropdown, |dropdown, cx| {
            let result: FrontendMetadataResult<MinecraftVersionManifest> = self.versions.read(cx).result();
            let (versions, latest) = match result {
                FrontendMetadataResult::Loading => {
                    self.loaded_versions = false;
                    self.error_loading_versions = None;
                    (Vec::new(), None)
                },
                FrontendMetadataResult::Error(error, _) => {
                    self.loaded_versions = false;
                    self.error_loading_versions = Some(error);
                    (Vec::new(), None)
                },
                FrontendMetadataResult::Loaded(manifest) => {
                    self.loaded_versions = true;
                    self.error_loading_versions = None;

                    let show_snapshots = InterfaceConfig::get(cx).show_snapshots_in_create_instance;
                    let versions: Vec<SharedString> = if show_snapshots {
                        manifest.versions.iter().map(|v| SharedString::from(v.id.as_str())).collect()
                    } else {
                        manifest
                            .versions
                            .iter()
                            .filter(|v| !matches!(v.r#type, MinecraftVersionType::Snapshot))
                            .map(|v| SharedString::from(v.id.as_str()))
                            .collect()
                    };

                    (versions, Some(SharedString::from(manifest.latest.release.as_str())))
                },
            };

            let mut to_select = None;

            if let Some(desired_version) = InterfaceConfig::get(cx).quickplay_minecraft_version.clone()
                && versions.contains(&desired_version)
            {
                to_select = Some(desired_version);
            }

            if let Some(last_selected) = dropdown.selected_value().cloned()
                && versions.contains(&last_selected)
            {
                to_select = Some(last_selected);
            }

            self.latest_version = latest.or(versions.first().cloned());

            if to_select.is_none()
                && let Some(latest) = self.latest_version.clone()
                && versions.contains(&latest)
            {
                to_select = Some(latest);
            }

            dropdown.set_items(
                VersionList {
                    versions: versions.clone(),
                    matched_versions: versions,
                },
                window,
                cx,
            );

            if let Some(to_select) = to_select {
                dropdown.set_selected_value(&to_select, window, cx);
            }

            cx.notify();
        });
    }

    pub fn on_minecraft_version_selected(
        &mut self,
        _state: Entity<SelectState<VersionList>>,
        event: &SelectEvent<VersionList>,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value): &SelectEvent<VersionList> = event;

        let Some(value) = value else {
            return;
        };

        if self.latest_version.as_ref() == Some(value) {
            InterfaceConfig::get_mut(cx).quickplay_minecraft_version = None;
        } else {
            InterfaceConfig::get_mut(cx).quickplay_minecraft_version = Some(value.clone());
        }
    }
}

#[derive(IntoElement)]
struct Preset(QuickplayPreset);

impl RenderOnce for Preset {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = match self.0 {
            QuickplayPreset::Vanilla => "vanilla",
            QuickplayPreset::Performance => "performance",
            QuickplayPreset::Expanded => "expanded",
        };
        let icon = match self.0 {
            QuickplayPreset::Vanilla => UnluckyIcon::Box,
            QuickplayPreset::Performance => UnluckyIcon::Rocket,
            QuickplayPreset::Expanded => UnluckyIcon::Galaxy,
        };
        let title = match self.0 {
            QuickplayPreset::Vanilla => "Vanilla",
            QuickplayPreset::Performance => "Performance",
            QuickplayPreset::Expanded => "Expanded",
        };
        let description = match self.0 {
            QuickplayPreset::Vanilla => "The base game with no extra mods",
            QuickplayPreset::Performance => "Performance only mods with no gameplay impact",
            QuickplayPreset::Expanded => "Expanded mod list with extra functionality",
        };
        let selected = InterfaceConfig::get(cx).quickplay_preset == self.0;
        let theme = cx.theme();

        h_flex().id(id).h_16().w_56().px_4().gap_3()
            .border_1()
            .rounded(theme.radius_lg)
            .when_else(selected, |this| {
                this.border_color(theme.primary)
                    .bg(theme.primary.opacity(0.15))
                    .text_color(theme.primary)
            }, |this| {
                this.border_color(theme.border)
                    .hover(|style| style.bg(theme.input.mix_oklab(theme.transparent, 0.5)))
            })
            .items_center()
            .on_press({
                let preset = self.0;
                move |_, _, cx| {
                    InterfaceConfig::get_mut(cx).quickplay_preset = preset;
                }
            })
            .child(Icon::new(icon).size_6())
            .child(div().flex_1().font_semibold().child(title))
            .child(HoverCard::new((SharedString::new_static(id), 1))
                .text_sm()
                .open_delay(Duration::default())
                .close_delay(Duration::default())
                .trigger(Icon::new(UnluckyIcon::Info).size_4())
                .child(description))
    }
}


/// The current step of a launch, its bar and a cancel button. The id tells apart the places that show the same launch.
fn launch_progress_parts(launch: &bridge::modal_action::ModalAction, id: &str) -> (SharedString, Div, Button) {
    let (title, amount) = launch.write_trackers(|trackers| {
        trackers.iter().rev()
            .find(|t| t.get_finished_at().is_none())
            .or(trackers.last())
            .map(|t| (SharedString::from(t.get_title()), t.get_float()))
    }).unwrap_or_else(|| (t::quickplay::launch::preparing().into(), None));

    let bar = match amount {
        Some(amount) => div()
            .h_full()
            .w(relative(amount.clamp(0.02, 1.0)))
            .rounded_full()
            .bg(rgb(0xc4b5fd))
            .into_any_element(),
        // Unknown length: a short segment sweeps across.
        None => div()
            .absolute()
            .h_full()
            .w(relative(0.3))
            .rounded_full()
            .bg(rgb(0xc4b5fd))
            .with_animation(SharedString::from(format!("launch-indeterminate-{id}")), Animation::new(Duration::from_millis(1400)).repeat()
                .with_easing(ease_in_out), |this, t| this.left(relative(-0.3 + 1.3 * t)))
            .into_any_element(),
    };
    let bar = div().relative().overflow_hidden().h(px(4.)).w_full().rounded_full().bg(gpui::white().opacity(0.15)).child(bar);

    let launch = launch.clone();
    let cancel = Button::new(SharedString::from(format!("cancel-launch-{id}")))
        .ghost()
        .icon(UnluckyIcon::Close)
        .tooltip(t::quickplay::launch::cancel())
        .on_click(move |_, _, _| launch.request_cancel.cancel());

    (title, bar, cancel)
}

/// The Play button while a launch is in progress: current step, a bar and a cancel button.
pub(crate) fn render_launch_progress(launch: bridge::modal_action::ModalAction, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (title, bar, cancel) = launch_progress_parts(&launch, "hero");

    h_flex()
        .h(px(40.))
        .w(px(260.))
        .pl_4()
        .pr_1()
        .gap_3()
        .rounded(theme.radius)
        .bg(gpui::black().opacity(0.45))
        .border_1()
        .border_color(Hsla::from(rgb(0xc4b5fd)).opacity(0.4))
        .child(v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
            .child(bar))
        .child(cancel.small())
        .into_any_element()
}

/// The same progress in the space of the small Play button of an instance card or row.
pub(crate) fn render_compact_launch_progress(launch: &bridge::modal_action::ModalAction, instance: InstanceID) -> Div {
    let (title, bar, cancel) = launch_progress_parts(launch, &format!("instance-{}", instance.index));

    h_flex()
        .h_6()
        .min_w_0()
        .gap_1()
        .child(v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(div().text_xs().line_height(px(14.)).truncate().child(title))
            .child(bar))
        .child(cancel.xsmall())
}

fn format_session(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

/// Shown instead of Play while the game runs: a live session clock and a stop button.
pub(crate) fn render_running(entry: &InstanceEntry, data: &DataEntities, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let stopping = entry.status == InstanceStatus::Stopping;
    let id = entry.id;
    let pulse = div()
        .size(px(8.))
        .rounded_full()
        .bg(rgb(0x4ade80))
        .with_animation("running-pulse", Animation::new(Duration::from_millis(1600)).repeat()
            .with_easing(pulsating_between(0.45, 1.0)), |this, t| this.opacity(t));
    let label: SharedString = if stopping {
        t::quickplay::running::stopping().into()
    } else {
        t::quickplay::running::playing(&format_session(entry.playtime.current_session_secs)).into()
    };
    h_flex()
        .h(px(40.))
        .pl_4()
        .pr_1()
        .gap_3()
        .rounded(theme.radius)
        .bg(gpui::black().opacity(0.45))
        .border_1()
        .border_color(Hsla::from(rgb(0x4ade80)).opacity(0.35))
        .child(pulse)
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).font_features(FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))).child(label))
        .child(Button::new("quickplay-stop")
            .small()
            .danger()
            .icon(UnluckyIcon::CircleX)
            .label(t::quickplay::running::stop())
            .disabled(stopping)
            .on_click({
                let backend_handle = data.backend_handle.clone();
                move |_, _, _| backend_handle.send(MessageToBackend::KillInstance { id })
            }))
        .into_any_element()
}

fn render_crash(entry: &InstanceEntry, crash: crate::entity::instance::InstanceCrash, data: &DataEntities, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let id = entry.id;
    let name = entry.name.clone();
    let detail: SharedString = match (&crash.reason, crash.exit_code) {
        (Some(reason), _) => reason.clone(),
        (None, Some(code)) => format!("{} · {}", t::quickplay::crash::exit_code(code), t::quickplay::crash::unknown()).into(),
        (None, None) => t::quickplay::crash::unknown().into(),
    };
    let report = crash.crash_report.clone();
    let instances = data.instances.clone();
    v_flex()
        .mt_3()
        .max_w(px(560.))
        .p_4()
        .gap_2()
        .rounded(theme.radius_lg)
        .bg(Hsla::from(rgb(0x2a0f1a)).opacity(0.85))
        .border_1()
        .border_color(theme.danger.opacity(0.5))
        .child(h_flex().gap_2().items_center()
            .child(Icon::new(UnluckyIcon::TriangleAlert).text_color(theme.danger))
            .child(div().font_weight(FontWeight::BOLD).child(SharedString::from(t::quickplay::crash::title()))))
        .child(div().text_sm().text_color(gpui::white().opacity(0.8)).line_clamp(3).child(detail))
        .child(h_flex().gap_2().pt_1()
            .child(Button::new("crash-view-log").small().outline().icon(UnluckyIcon::Scroll)
                .label(t::quickplay::crash::view_log())
                .on_click(move |_, window, cx| {
                    InterfaceConfig::get_mut(cx).instance_subpage = crate::pages::instance::instance_page::InstanceSubpageType::Logs;
                    root::switch_page(ui::PageType::InstancePage { name: name.clone() }, &[ui::PageType::Quickplay], window, cx);
                }))
            .when_some(report, |this, report| this.child(Button::new("crash-open-report").small().ghost()
                .icon(UnluckyIcon::File)
                .label(t::quickplay::crash::open_report())
                .on_click(move |_, _, cx| cx.open_with_system(&report))))
            .child(Button::new("crash-dismiss").small().ghost()
                .label(t::quickplay::crash::dismiss())
                .on_click(move |_, _, cx| {
                    crate::entity::instance::InstanceEntries::set_crash(&instances, id, None, cx);
                })))
        .into_any_element()
}
