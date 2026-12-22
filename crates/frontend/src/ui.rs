use std::{collections::VecDeque, sync::Arc};

use crate::component::{backdrop::{background_artwork, BackdropSource}, sidebar_avatar::SidebarAvatar, skin_sprite, motion};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Selectable, Sizable, button::Button, InteractiveElementExt, h_flex, scroll::ScrollableElement, tooltip::Tooltip, v_flex
};
use rustc_hash::FxHashMap;
use schema::unlucky_update::UpdatePrompt;
use serde::{Deserialize, Serialize};

use crate::{
    component::{generic_title_bar::TitleBarState, main_title_bar::MainTitleBar, menu::{MenuGroup, MenuGroupItem}, page_path::PagePath, side_panel::side_panel, shrinking_text::ShrinkingText}, entity::{
        DataEntities, account::AccountExt, instance::{InstanceEntries, InstanceModifiedEvent, InstanceRemovedEvent}
    }, icon::UnluckyIcon, interface_config::InterfaceConfig, pages::{curseforge_page::CurseforgeSearchPage, import::ImportPage, instance::instance_page::InstancePage, instances_page::InstancesPage, modrinth_page::ModrinthSearchPage, modrinth_project_page::ModrinthProjectPage, page::Page, quickplay::QuickplayPage, skins_page::SkinsPage, syncing_page::SyncingPage}, png_render_cache,
};

pub struct LauncherUI {
    data: DataEntities,
    page: LauncherPage,
    pub update: Option<UpdatePrompt>,
    /// When the sidebar started to open or close, and how wide it was.
    sidebar_transition: Option<(std::time::Instant, f32)>,
    avatar: Entity<SidebarAvatar>,
    page_history_backwards: VecDeque<(PageType, Arc<[PageType]>)>,
    page_history_forwards: Vec<(PageType, Arc<[PageType]>)>,
    previous_pages: FxHashMap<PageType, LauncherPage>,
    pending_page: Option<(PageType, Arc<[PageType]>)>,
    /// The picture behind the current page; shared between the two Mods providers.
    backdrop_source: BackdropSource,
    navigation_id: usize,
    account_panel: Option<Entity<crate::modals::accounts::Accounts>>,
    account_panel_open: bool,
    account_transition: Option<(std::time::Instant, f32)>,
    _instance_modified_subscription: Subscription,
    _instance_removed_subscription: Subscription,
}

/// The sidebar is either icons only or full, nothing in between.
pub const ICONIZED_SIDEBAR_WIDTH: f32 = 64.0;
pub const FULL_SIDEBAR_WIDTH: f32 = 225.0;

#[derive(Default, Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PageType {
    #[default]
    Quickplay,
    Instances,
    Skins,
    Modrinth {
        installing_for: Option<SharedString>,
    },
    Curseforge {
        installing_for: Option<SharedString>,
    },
    Import,
    Syncing,
    ModrinthProject {
        project_id: SharedString,
        project_title: SharedString,
        install_for: Option<SharedString>,
    },
    InstancePage {
        name: SharedString,
    },
}

impl PageType {
    pub fn title(&self, data: &DataEntities, cx: &App) -> SharedString {
        match self {
            PageType::Quickplay => t::quickplay::title().into(),
            PageType::Instances => t::instance::title().into(),
            PageType::Skins => t::sidebar::wardrobe().into(),
            PageType::Modrinth { installing_for } => {
                if installing_for.is_some() {
                    t::instance::content::install::from_modrinth().into()
                } else {
                    t::sidebar::mods().into()
                }
            },
            PageType::Curseforge { installing_for } => {
                if installing_for.is_some() {
                    t::instance::content::install::from_curseforge().into()
                } else {
                    t::sidebar::mods().into()
                }
            },
            PageType::Import => t::import::label().into(),
            PageType::Syncing => t::instance::sync::label().into(),
            PageType::ModrinthProject { project_title, .. } => project_title.clone(),
            PageType::InstancePage { name } => {
                InstanceEntries::find_title_by_name(&data.instances, name, cx)
                    .unwrap_or_else(|| name.clone())
            },
        }
    }
}

#[derive(Clone)]
pub enum LauncherPage {
    Quickplay(Entity<QuickplayPage>),
    Instances(Entity<InstancesPage>),
    Skins(Entity<SkinsPage>),
    Modrinth(Entity<ModrinthSearchPage>),
    Curseforge(Entity<CurseforgeSearchPage>),
    Import(Entity<ImportPage>),
    Syncing(Entity<SyncingPage>),
    ModrinthProject(Entity<ModrinthProjectPage>),
    InstancePage(Entity<InstancePage>),
}

impl LauncherPage {
    fn render(self, ui: &LauncherUI, window: &mut Window, cx: &mut Context<LauncherUI>) -> impl IntoElement {
        fn process(entity: Entity<impl Page>, window: &mut Window, cx: &mut App) -> (bool, AnyElement, AnyElement) {
            entity.update(cx, |page, cx| {
                (page.scrollable(cx), page.controls(window, cx).into_any_element(), page.render(window, cx).into_any_element())
            })
        }

        let backdrop = match &self {
            LauncherPage::Quickplay(_) | LauncherPage::Modrinth(_) | LauncherPage::Curseforge(_)
            | LauncherPage::Import(_) | LauncherPage::Syncing(_) => {
                Some(background_artwork(&ui.backdrop_source, cx).into_any_element())
            },
            LauncherPage::InstancePage(page) => {
                let instance = page.read(cx).instance.clone();
                Some(crate::component::backdrop::instance_artwork(&instance, cx))
            },
            _ => None,
        };
        let has_backdrop = backdrop.is_some();
        let (scrollable, controls, page) = match self {
            LauncherPage::Quickplay(entity) => process(entity, window, cx),
            LauncherPage::Instances(entity) => process(entity, window, cx),
            LauncherPage::Skins(entity) => process(entity, window, cx),
            LauncherPage::Modrinth(entity) => process(entity, window, cx),
            LauncherPage::Curseforge(entity) => process(entity, window, cx),
            LauncherPage::Import(entity) => process(entity, window, cx),
            LauncherPage::Syncing(entity) => process(entity, window, cx),
            LauncherPage::ModrinthProject(entity) => process(entity, window, cx),
            LauncherPage::InstancePage(entity) => process(entity, window, cx),
        };

        let config = InterfaceConfig::get(cx);
        let page_path = PagePath::new(ui.data.clone(), config.main_page.clone(), config.page_path.clone());
        let controls = match &config.main_page {
            PageType::Modrinth { installing_for } | PageType::Curseforge { installing_for } => {
                let curseforge = matches!(config.main_page, PageType::Curseforge { .. });
                let path = config.page_path.clone();
                let target = installing_for.clone();
                h_flex().gap_1().children([
                    (false, t::modrinth::name()), (true, t::curseforge::name())
                ].into_iter().map(|(is_cf, label)| {
                    let path = path.clone();
                    let installing_for = target.clone();
                    Button::new(label).small().label(label).selected(curseforge == is_cf)
                        .on_click(cx.listener(move |ui, _, window, cx| {
                            if curseforge == is_cf { return; }
                            let installing_for = installing_for.clone();
                            let page = if is_cf { PageType::Curseforge { installing_for } }
                                else { PageType::Modrinth { installing_for } };
                            InterfaceConfig::get_mut(cx).mods_source_curseforge = is_cf;
                            ui.switch_page(page, &path, window, cx);
                        }))
                })).into_any_element()
            }
            _ => controls,
        };
        let title_bar = MainTitleBar {
            sidebar_collapsed: InterfaceConfig::get(cx).sidebar_collapsed(),
            page_path,
            controls,
            update: ui.update.clone(),
            send: ui.data.backend_handle.clone(),
            borderless: has_backdrop,
        };

        let content = if scrollable {
            div().flex_1().min_h_0().overflow_hidden().child(
                v_flex().size_full().overflow_y_scrollbar().child(page),
            ).into_any_element()
        } else {
            page
        };

        v_flex().relative().size_full().overflow_hidden()
            .children(backdrop)
            .child(title_bar)
            .child(motion::page(("page", ui.navigation_id), content))
    }
}

impl LauncherUI {
    fn account_progress(&self) -> f32 {
        let target = if self.account_panel_open { 1. } else { 0. };
        let Some((started, from)) = self.account_transition else { return target };
        let t = motion::progress(started, motion::PANEL, false);
        from + (target - from) * motion::ease_out(t)
    }

    fn sidebar_width(&self, cx: &App) -> f32 {
        let target = if InterfaceConfig::get(cx).sidebar_collapsed() { ICONIZED_SIDEBAR_WIDTH } else { FULL_SIDEBAR_WIDTH };
        let Some((started, from)) = self.sidebar_transition else { return target };
        let t = motion::progress(started, motion::SWAP, false);
        if t >= 1. { target } else { from + (target - from) * motion::smooth(t) }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_transition = Some((std::time::Instant::now(), self.sidebar_width(cx)));
        let config = InterfaceConfig::get_mut(cx);
        config.sidebar_width = if config.sidebar_collapsed() { FULL_SIDEBAR_WIDTH } else { ICONIZED_SIDEBAR_WIDTH };
        cx.notify();
    }

    /// Esc: close the account panel.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.account_panel_open {
            self.set_accounts_open(false);
            cx.notify();
        }
    }

    /// Enter with nothing focused: on Quickplay, launch the instance in the hero.
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.account_panel_open {
            return;
        }
        if let LauncherPage::Quickplay(page) = &self.page {
            page.update(cx, |page, cx| page.play_selected(window, cx));
        }
    }

    fn set_accounts_open(&mut self, open: bool) {
        if self.account_panel_open != open {
            self.account_transition = Some((std::time::Instant::now(), self.account_progress()));
            self.account_panel_open = open;
        }
    }

    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _instance_modified_subscription =
            cx.subscribe_in::<_, InstanceModifiedEvent>(&data.instances, window, |this, _, event, window, cx| {
                if let LauncherPage::InstancePage(page) = &this.page
                    && page.read(cx).instance.read(cx).id == event.instance.id
                {
                    let page_path = InterfaceConfig::get_mut(cx).page_path.clone();
                    this.switch_page(PageType::InstancePage { name: event.instance.name.clone() }, &*page_path, window, cx);
                }
                cx.notify();
            });
        let _instance_removed_subscription =
            cx.subscribe_in::<_, InstanceRemovedEvent>(&data.instances, window, |this, _, event, window, cx| {
                if let LauncherPage::InstancePage(page) = &this.page
                    && page.read(cx).instance.read(cx).id == event.id
                {
                    this.switch_page(PageType::Instances, &[], window, cx);
                }
                cx.notify();
            });
        let config = InterfaceConfig::get(cx);

        // The launcher always opens on Quickplay (or Instances when Quickplay is hidden).
        let main_page = if config.show_quickplay_page { PageType::Quickplay } else { PageType::Instances };
        let original_page_path: Arc<[PageType]> = [].into();
        {
            let config = InterfaceConfig::get_mut(cx);
            config.main_page = main_page.clone();
            config.page_path = [].into();
        }

        let mut pending_page = None;

        let page = match Self::create_page(&data, main_page.clone(), window, cx) {
            Ok(page) => page,
            Err(page_type) => {
                pending_page = Some((main_page, original_page_path));

                let config = InterfaceConfig::get_mut(cx);
                config.main_page = page_type.clone();
                config.page_path = [].into();
                Self::create_page(&data, page_type, window, cx).unwrap()
            },
        };

        let avatar = cx.new(|cx| SidebarAvatar::new(data.clone(), cx));
        // The account button shows its figure even when the sidebar is collapsed.
        cx.observe(&avatar, |_, _, cx| cx.notify()).detach();

        Self {
            data: data.clone(),
            page,
            update: None,
            sidebar_transition: None,
            avatar,
            page_history_backwards: VecDeque::with_capacity(32),
            page_history_forwards: Vec::new(),
            previous_pages: FxHashMap::default(),
            pending_page,
            navigation_id: 0,
            backdrop_source: BackdropSource::random(None, cx),
            account_panel: None,
            account_panel_open: false,
            account_transition: None,
            _instance_modified_subscription,
            _instance_removed_subscription,
        }
    }

    fn create_page(data: &DataEntities, page: PageType, window: &mut Window, cx: &mut Context<Self>) -> Result<LauncherPage, PageType> {
        match page {
            PageType::Quickplay => {
                Ok(LauncherPage::Quickplay(cx.new(|cx| QuickplayPage::new(data, window, cx))))
            },
            PageType::Instances => {
                Ok(LauncherPage::Instances(cx.new(|cx| InstancesPage::new(data, window, cx))))
            },
            PageType::Skins => {
                Ok(LauncherPage::Skins(cx.new(|cx| SkinsPage::new(data, window, cx))))
            },
            PageType::Modrinth { installing_for } => {
                let installing_for = installing_for.as_ref().map(|name| InstanceEntries::find_id_by_name(&data.instances, name, cx));

                if let Some(None) = installing_for {
                    return Err(PageType::Modrinth { installing_for: None })
                }

                let page = cx.new(|cx| {
                    ModrinthSearchPage::new(installing_for.flatten(), data, window, cx)
                });
                Ok(LauncherPage::Modrinth(page))
            },
            PageType::Curseforge { installing_for } => {
                let installing_for = installing_for.as_ref().map(|name| InstanceEntries::find_id_by_name(&data.instances, name, cx));

                if let Some(None) = installing_for {
                    return Err(PageType::Curseforge { installing_for: None })
                }

                let page = cx.new(|cx| {
                    CurseforgeSearchPage::new(installing_for.flatten(), data, window, cx)
                });
                Ok(LauncherPage::Curseforge(page))
            },
            PageType::Import => {
                Ok(LauncherPage::Import(cx.new(|cx| ImportPage::new(data, window, cx))))
            },
            PageType::Syncing => {
                Ok(LauncherPage::Syncing(cx.new(|cx| SyncingPage::new(data, window, cx))))
            },
            PageType::ModrinthProject { project_id, install_for, project_title } => {
                let install_for_id = install_for.as_ref().map(|name| InstanceEntries::find_id_by_name(&data.instances, name, cx));

                if let Some(None) = install_for_id {
                    return Err(PageType::ModrinthProject { project_id, install_for: None, project_title })
                }

                let project_id = project_id.clone();
                let page = cx.new(|cx| {
                    ModrinthProjectPage::new(project_id, install_for_id.flatten(), data, window, cx,)
                });
                Ok(LauncherPage::ModrinthProject(page))
            },
            PageType::InstancePage { ref name } => {
                let Some(id) = InstanceEntries::find_id_by_name(&data.instances, name, cx) else {
                    return Err(PageType::Instances);
                };

                Ok(LauncherPage::InstancePage(cx.new(|cx| {
                    InstancePage::new(id, data, window, cx)
                })))
            },
        }
    }

    pub fn switch_page(&mut self, page: PageType, page_path: &[PageType], window: &mut Window, cx: &mut Context<Self>) {
        let page_path: Arc<[PageType]> = page_path.into();

        let config = InterfaceConfig::get(cx);
        if config.main_page == page {
            return;
        }

        self.page_history_forwards.clear();
        if self.page_history_backwards.len() >= 32 {
            self.page_history_backwards.pop_back();
        }
        self.page_history_backwards.push_front((config.main_page.clone(), config.page_path.clone()));

        self.switch_page_without_history(page, page_path, window, cx);
    }

    fn switch_page_without_history(&mut self, page: PageType, page_path: Arc<[PageType]>, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_page = None;
        self.navigation_id = self.navigation_id.wrapping_add(1);
        self.set_accounts_open(false);

        // The two providers share the same Mods view and background.
        let is_mods = |page: &PageType| matches!(page, PageType::Modrinth { .. } | PageType::Curseforge { .. });
        if !(is_mods(&page) && is_mods(&InterfaceConfig::get(cx).main_page)) {
            self.backdrop_source = BackdropSource::random(Some(&self.backdrop_source), cx);
        }

        let config = InterfaceConfig::get_mut(cx);
        let previous_page_type = std::mem::replace(&mut config.main_page, page.clone());
        config.main_page = page.clone();
        config.page_path = page_path.clone();

        if let Some(previous_page) = self.previous_pages.remove(&page) {
            self.page = previous_page;
            self.previous_pages.retain(|k, _| page_path.contains(k));
            cx.notify();
            return;
        }

        match Self::create_page(&self.data, page, window, cx) {
            Ok(page) => {
                let previous_page = std::mem::replace(&mut self.page, page);
                if page_path.contains(&previous_page_type) {
                    self.previous_pages.insert(previous_page_type, previous_page);
                }
                self.previous_pages.retain(|k, _| page_path.contains(k));
            },
            Err(fallback) => {
                let config = InterfaceConfig::get_mut(cx);
                config.main_page = fallback.clone();
                config.page_path = [].into();
                self.previous_pages.clear();
                self.page = Self::create_page(&self.data, fallback, window, cx).unwrap();
            },
        }

        cx.notify();
    }

    pub fn nav_backwards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((page, page_path)) = self.page_history_backwards.pop_front() else {
            return;
        };

        let config = InterfaceConfig::get(cx);
        self.page_history_forwards.push((config.main_page.clone(), config.page_path.clone()));

        self.switch_page_without_history(page, page_path, window, cx);
    }

    pub fn nav_forwards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((page, page_path)) = self.page_history_forwards.pop() else {
            return;
        };

        let config = InterfaceConfig::get(cx);
        self.page_history_backwards.push_front((config.main_page.clone(), config.page_path.clone()));

        self.switch_page_without_history(page, page_path, window, cx);
    }
}

/// Which sidebar layout to show at this width (true for the icons), and how visible it is.
fn sidebar_fade(width: f32) -> (bool, f32) {
    /// How far open the sidebar is when the layouts swap.
    const SWAP_AT: f32 = 0.35;
    let open = ((width - ICONIZED_SIDEBAR_WIDTH) / (FULL_SIDEBAR_WIDTH - ICONIZED_SIDEBAR_WIDTH)).clamp(0., 1.);
    if open < SWAP_AT {
        (true, 1. - open / SWAP_AT)
    } else {
        (false, (open - SWAP_AT) / (1. - SWAP_AT))
    }
}

impl Render for LauncherUI {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(pending_page) = self.pending_page.clone() {
            if let Ok(page) = Self::create_page(&self.data, pending_page.0.clone(), window, cx) {
                self.pending_page = None;
                self.previous_pages.clear();
                self.page_history_forwards.clear();
                self.page_history_backwards.clear();

                let config = InterfaceConfig::get_mut(cx);
                config.main_page = pending_page.0.clone();
                config.page_path = pending_page.1.clone();

                self.page = page;
            }
        }

        let (page_type, show_skins, iconized_sidebar, show_sidebar_icons, show_quickplay_page) = {
            let config = InterfaceConfig::get(cx);
            (config.main_page.clone(), !config.hide_skins, config.sidebar_collapsed(), config.show_sidebar_icons, config.show_quickplay_page)
        };
        if cx.reduce_motion() { self.sidebar_transition = None; }
        let sidebar_width = self.sidebar_width(cx);
        let sidebar_target = if iconized_sidebar { ICONIZED_SIDEBAR_WIDTH } else { FULL_SIDEBAR_WIDTH };
        if sidebar_width == sidebar_target {
            self.sidebar_transition = None;
        } else {
            window.request_animation_frame();
        }
        // While it slides, one layout fades out and the other fades in, and they swap while neither is visible.
        let (iconized_sidebar, sidebar_opacity) = sidebar_fade(sidebar_width);
        let sidebar_layout_width = if iconized_sidebar { ICONIZED_SIDEBAR_WIDTH } else { FULL_SIDEBAR_WIDTH };

        let mods_page = if InterfaceConfig::get(cx).mods_source_curseforge {
            PageType::Curseforge { installing_for: None }
        } else {
            PageType::Modrinth { installing_for: None }
        };
        let mods_active = matches!(page_type, PageType::Modrinth { .. } | PageType::Curseforge { .. } | PageType::ModrinthProject { .. });
        // (show, title, icon, target page, active, work in progress)
        let page_groups: [(&'static str, Vec<(bool, &'static str, UnluckyIcon, PageType, bool, bool)>); 3] = [
            (t::sidebar::game(), vec![
                (show_quickplay_page, t::quickplay::title(), UnluckyIcon::Rocket, PageType::Quickplay, page_type == PageType::Quickplay, false),
                (true, t::instance::title(), UnluckyIcon::Box, PageType::Instances, page_type == PageType::Instances, false),
            ]),
            (t::sidebar::discover(), vec![
                (true, t::sidebar::mods(), UnluckyIcon::Compass, mods_page, mods_active, false),
                (true, t::sidebar::modpacks(), UnluckyIcon::Box, PageType::Quickplay, false, true),
            ]),
            (t::sidebar::tools(), vec![
                (true, t::import::label(), UnluckyIcon::Download, PageType::Import, page_type == PageType::Import, false),
                (true, t::sidebar::sync(), UnluckyIcon::RefreshCcw, PageType::Syncing, page_type == PageType::Syncing, false),
            ]),
        ];

        let sidebar_pages = if !iconized_sidebar {
            let mut groups: heapless::Vec<MenuGroup, 4> = heapless::Vec::new();

            for (group_name, group_entries) in &page_groups {
                let mut group = MenuGroup::new(*group_name);
                for (show, title, icon, page, active, wip) in group_entries {
                    if !*show {
                        continue;
                    }
                    let page = page.clone();
                    let mut item = MenuGroupItem::new(*title)
                        .when(show_sidebar_icons, |this| this.icon(icon.clone()))
                        .active(*active);
                    if *wip {
                        item = item.badge(t::sidebar::wip());
                    } else {
                        item = item.on_click(cx.listener(move |launcher, _, window, cx| {
                            launcher.switch_page(page.clone(), &[], window, cx);
                        }));
                    }
                    group = group.child(item);
                }
                let _ = groups.push(group);
            }

            v_flex()
                .flex_1()
                .min_h_0()
                .px_3()
                .gap_y_3()
                .children(groups)
                .when(show_skins, |view| view.child(
                    v_flex().flex_1().min_h(px(100.)).items_center().justify_center()
                        .child(self.avatar.clone())
                ))
                .overflow_y_scrollbar()
                .into_any_element()
        } else {
            let mut groups = Vec::new();

            for (_group_name, group_entries) in &page_groups {
                let mut group = v_flex()
                    .items_center().min_w_full().max_w_full().w_full()
                    .min_h_0()
                    .gap_y_0p5();
                for (show, title, icon, page, active, wip) in group_entries {
                    if !*show || *wip {
                        continue;
                    }
                    let active = *active;
                    let title = *title;
                    let page = page.clone();
                    group = group.child(div()
                        .id(title)
                        .p_2()
                        .rounded(cx.theme().radius)
                        .when_else(active, |this| {
                            this.bg(cx.theme().sidebar_accent)
                                .text_color(cx.theme().sidebar_accent_foreground)
                        }, |this| {
                            this.hover(|this| {
                                this.bg(cx.theme().sidebar_accent)
                                    .text_color(cx.theme().sidebar_accent_foreground)
                            })
                        })
                        .child(icon.clone())
                        .tooltip(move |window, cx| {
                            Tooltip::new(title).build(window, cx)
                        })
                        .on_click(cx.listener(move |launcher, _, window, cx| {
                            launcher.switch_page(page.clone(), &[], window, cx);
                        })));
                }
                groups.push(group.into_any_element());
            }

            v_flex()
                .items_center().min_w_full().max_w_full().w_full()
                .min_h_0()
                .flex_1()
                .pt_1()
                .px_2()
                .gap_y_3()
                .children(groups)
                .overflow_y_scrollbar()
                .into_any_element()
        };


        let wardrobe = Button::new("wardrobe")
            .selected(page_type == PageType::Skins)
            .when_else(iconized_sidebar,
                |button| button.icon(UnluckyIcon::FaceSlightlySmiling).tooltip(t::sidebar::wardrobe()),
                |button| button.w_full().label(t::sidebar::wardrobe()))
            .on_click(cx.listener(|ui, _, window, cx| ui.switch_page(PageType::Skins, &[], window, cx)));

        // A whole number of device pixels per texel keeps the figure sharp on every display.
        let texel = (window.scale_factor() * if iconized_sidebar { 1. } else { 1.5 }).round().max(1.);
        let figure_size = size(
            px(skin_sprite::WIDTH as f32 * texel / window.scale_factor()),
            px(skin_sprite::HEIGHT as f32 * texel / window.scale_factor()),
        );
        let figure = show_skins.then(|| self.avatar.update(cx, |avatar, cx| avatar.sprite(texel as u32, cx))).flatten();

        let accounts = self.data.accounts.read(cx);
        let account_count = accounts.accounts.len();
        let (account_head, account_name) = if let Some(account) = &accounts.selected_account {
            let account_name = account.username(InterfaceConfig::get(cx).hide_usernames);
            let hide_skins = InterfaceConfig::get(cx).hide_skins;

            let head = if hide_skins {
                gpui::img(ImageSource::Resource(Resource::Embedded("images/hidden_head.png".into())))
            } else if let Some(head) = &account.head {
                let resize = png_render_cache::ImageTransformation::Resize { width: 32, height: 32 };
                png_render_cache::render_with_transform(head.clone(), resize, cx)
            } else {
                gpui::img(ImageSource::Resource(Resource::Embedded("images/default_head.png".into())))
            };
            (head, account_name)
        } else {
            (
                gpui::img(ImageSource::Resource(Resource::Embedded("images/default_head.png".into()))),
                t::account::none().into(),
            )
        };

        let account_button = h_flex()
            .id("account-button")
            .w_full()
            .p_2()
            .max_w_full()
            .gap_2()
            .when_else(iconized_sidebar, |this| this.justify_center(), |this| this.justify_start())
            .text_size(rems(0.9375))
            .line_height(rems(1.0))
            .rounded(cx.theme().radius_lg)
            .when(!iconized_sidebar, |this| {
                this.bg(cx.theme().secondary.opacity(0.6))
                    .border_1()
                    .border_color(cx.theme().border)
            })
            .hover(|this| {
                this.bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground)
            })
            .child(match figure {
                Some(figure) => gpui::img(figure).flex_none().w(figure_size.width).h(figure_size.height).into_any_element(),
                None => h_flex().flex_none().min_w(figure_size.width).h(figure_size.height).justify_center()
                    .child(account_head.size_8().flex_none().rounded(cx.theme().radius))
                    .into_any_element(),
            })
            .when(!iconized_sidebar, |this| this.child(v_flex()
                .min_w_0()
                .gap_0p5()
                .child(ShrinkingText::new(account_name))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t::account::title()))))
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_accounts_open(true);
                cx.notify();
            }));

        if cx.reduce_motion() { self.account_transition = None; }
        let progress = self.account_progress();
        if progress != if self.account_panel_open { 1. } else { 0. } {
            window.request_animation_frame();
        } else {
            self.account_transition = None;
        }
        let account_panel = (self.account_panel_open || progress > 0.).then(|| {
            use crate::modals::accounts::{PANEL_PADDING, PANEL_WIDTH, new_accounts_view, panel_height};

            let accounts = self.account_panel.get_or_insert_with(|| {
                let view = new_accounts_view(&self.data, cx);
                cx.subscribe(&view, |this, _, _: &DismissEvent, cx| {
                    this.set_accounts_open(false);
                    cx.notify();
                }).detach();
                view
            }).clone();

            // Reveal the full-size list from its lower left without reflowing rows during animation.
            let rem = window.rem_size();
            let start_width = px(sidebar_width) - rem * 1.5;
            let start_height = rem * 3.25;
            let width = px(PANEL_WIDTH).max(rem * 16.5);
            let height = panel_height(account_count, window);
            let theme = cx.theme();
            let panel = div()
                .id("account-panel")
                .occlude()
                .relative()
                .w(start_width + (width - start_width) * progress)
                .h(start_height + (height - start_height) * progress)
                .overflow_hidden()
                .rounded(theme.radius_lg)
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .shadow_xl()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.set_accounts_open(false);
                    cx.notify();
                }))
                .child(div().absolute().bottom_0().left_0()
                    .w(width - px(2.)).h(height - px(2.))
                    .p(px(PANEL_PADDING))
                    .opacity(progress)
                    .child(accounts));
            div().absolute().bottom_0().left_0().child(deferred(anchored()
                .anchor(Anchor::BottomLeft)
                .snap_to_window_with_margin(px(8.))
                .child(panel)).with_priority(1))
        });

        let settings_button = div()
            .id("settings-button")
            .p_2()
            .rounded(cx.theme().radius)
            .hover(|this| {
                this.bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground)
            })
            .child(UnluckyIcon::Settings)
            .on_click({
                let data = self.data.clone();
                move |_, window, cx| {
                    crate::settings::open_settings_window(window, &data, cx);
                }
            });
        let discord_invite = option_env!("DISCORD_INVITE").unwrap_or("");
        let discord_button = div()
            .id("discord-button")
            .p_2()
            .rounded(cx.theme().radius)
            .hover(|this| {
                this.bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground)
            })
            .child(UnluckyIcon::Discord)
            .tooltip(move |window, cx| {
                Tooltip::new(t::system::join_discord()).build(window, cx)
            })
            .on_click({
                move |_, _, cx| {
                    cx.open_url(discord_invite);
                }
            });

        let header_drag_state = window.use_keyed_state("sidebar-header-drag-state", cx, |_, _| TitleBarState::default());
        let header = h_flex()
            .id("sidebar-header")
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down_out(window.listener_for(&header_drag_state, |state, _, _, _| {
                state.should_move = false;
            }))
            .when(cfg!(target_os = "linux"), |this| {
                this.on_double_click(|_, window, _| window.zoom_window())
            })
            .when(cfg!(target_os = "macos"), |this| {
                this.on_double_click(|_, window, _| window.titlebar_double_click())
            })
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(&header_drag_state, |state, _, _, _| {
                    state.should_move = true;
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                window.listener_for(&header_drag_state, |state, _, _, _| {
                    state.should_move = false;
                }),
            )
            .on_mouse_move(window.listener_for(&header_drag_state, |state, _, window, _| {
                if state.should_move {
                    state.should_move = false;
                    window.start_window_move();
                }
            }))
            .when_else(cfg!(target_os = "macos"), |this| this.pt(px(41.0)), |this| this.pt(px(14.0)))
            .px_4()
            .pb_4()
            .gap_3()
            .w_full()
            .when_else(iconized_sidebar, |this| this.justify_center(), |this| this.justify_start())
            .when_else(iconized_sidebar,
                |this| this.child(gpui::img(ImageSource::Resource(Resource::Embedded("images/logo_icon.png".into())))
                    .size_9()
                    .object_fit(ObjectFit::Contain)),
                |this| this.child(gpui::img(ImageSource::Resource(Resource::Embedded("images/logo.webp".into())))
                    .w(px(168.))
                    .h(px(60.))
                    .object_fit(ObjectFit::Contain)));
        let footer_buttons = h_flex()
            .when(iconized_sidebar, |this| this.flex_col())
            .when_else(iconized_sidebar, |this| this.justify_center(), |this| this.justify_end())
            .w_full()
            .when(iconized_sidebar, |this| this.child(settings_button))
            .when(!discord_invite.is_empty(), |this| this.child(discord_button));
        let settings_item = (!iconized_sidebar).then(|| {
            let data = self.data.clone();
            MenuGroupItem::new(t::settings::title())
                .when(show_sidebar_icons, |this| this.icon(UnluckyIcon::Settings))
                .on_click(move |_, window, cx| {
                    crate::settings::open_settings_window(window, &data, cx);
                })
        });
        let footer = v_flex()
            .pb_3()
            .pt_2()
            .px_3()
            .gap_1()
            .items_center()
            .min_w_full().max_w_full().w_full()
            .border_t_1()
            .border_color(cx.theme().sidebar_border)
            .children(settings_item.map(|item| div().w_full().child(item)))
            .child(footer_buttons)
            .child(div().relative().w_full().child(account_button).children(account_panel));
        let sidebar = v_flex()
            .size_full()
            .min_size_full()
            .max_size_full()
            .text_color(cx.theme().sidebar_foreground)
            .child(v_flex()
                .size_full()
                .opacity(sidebar_opacity)
                .child(header)
                .child(sidebar_pages)
                .when(show_skins, |view| view.child(h_flex().justify_center().px_3().py_2().child(wardrobe)))
                .child(footer));

        let page = self.page.clone().render(self, window, cx).into_any_element();
        side_panel(px(sidebar_width), px(sidebar_layout_width), sidebar, page, cx)
    }
}
