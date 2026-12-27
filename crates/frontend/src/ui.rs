use std::{collections::VecDeque, sync::Arc};

use crate::deck::pad::OnPress;
use crate::component::controls::Button;
use crate::component::{backdrop::{self, background_artwork, background_crossfade, BackdropSource}, fluid_menu::{self, Align, FluidMenu, Placement}, sidebar_avatar::SidebarAvatar, skin_sprite, motion};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Selectable, InteractiveElementExt, h_flex, scroll::ScrollableElement, tooltip::Tooltip, v_flex
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::{
    deck, component::{generic_title_bar::TitleBarState, main_title_bar::MainTitleBar, menu::{MenuGroup, MenuGroupItem}, page_path::PagePath, side_panel::side_panel, shrinking_text::ShrinkingText}, entity::{
        DataEntities, account::AccountExt, instance::{InstanceEntries, InstanceModifiedEvent, InstanceRemovedEvent}
    }, icon::UnluckyIcon, interface_config::InterfaceConfig, pages::{bedrock_page::BedrockPage, hosting::{account::AccountPage, addresses::AddressesPage, application::ApplicationPage, import::ImportServerPage, new_server::NewServerPage, ports::PortsPage, send::SendPage, server_page::ServerPage, servers_page::ServersPage, users::UsersPage}, import::ImportPage, instance::instance_page::InstancePage, modpacks_page::ModpacksPage, modrinth_project_page::ModrinthProjectPage, page::Page, quickplay::QuickplayPage, skin_editor_page::SkinEditorPage, skins_page::SkinsPage, spinoffs_page::SpinOffsPage, store_page::{StoreGroup, StoreKind, StorePage}, syncing_page::SyncingPage}, png_render_cache,
};

/// The page that was open before, while it makes place for the current one
struct LeavingPage {
    page: LauncherPage,
    backdrop_source: BackdropSource,
    navigation_id: usize,
    switch: motion::Switch,
}

pub struct LauncherUI {
    data: DataEntities,
    page: LauncherPage,
    /// When the sidebar started to open or close, and how wide it was.
    sidebar_transition: Option<(std::time::Instant, f32)>,
    pub(crate) avatar: Entity<SidebarAvatar>,
    page_history_backwards: VecDeque<(PageType, Arc<[PageType]>)>,
    page_history_forwards: Vec<(PageType, Arc<[PageType]>)>,
    previous_pages: FxHashMap<PageType, LauncherPage>,
    pending_page: Option<(PageType, Arc<[PageType]>)>,
    /// The picture behind the current page; shared between the two Mods providers.
    backdrop_source: BackdropSource,
    /// Already loaded, for the next page
    next_backdrop: BackdropSource,
    navigation_id: usize,
    leaving: Option<LeavingPage>,
    pub(crate) title_menu: crate::component::title_menu::TitleMenu,
    account_panel: Option<Entity<crate::modals::accounts::Accounts>>,
    pub(crate) account_menu: FluidMenu,
    /// Where the controller is in the sidebar of Deck mode. Unknown until it is used.
    pub(crate) deck_cursor: Option<usize>,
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
    /// The Java page, which also manages the instances
    Quickplay,
    Bedrock,
    /// Dungeons, Legends and the other Minecraft games
    SpinOffs,
    /// The servers of the user's Unlucky Hosting
    Servers,
    Server {
        id: SharedString,
    },
    NewServer,
    /// Mods of an instance go to a server
    SendInstance,
    HostingUsers,
    HostingPorts,
    HostingAddresses,
    HostingApplication,
    HostingAccount,
    ImportServer,
    Skins,
    /// Browse Modrinth and CurseForge
    Store {
        kind: StoreKind,
        installing_for: Option<SharedString>,
    },
    /// The instances marked as modpacks
    Modpacks,
    Import,
    Syncing,
    SkinEditor,
    ModrinthProject {
        project_id: SharedString,
        project_title: SharedString,
        install_for: Option<SharedString>,
        /// Modrinth lists datapacks as mods, so the project itself does not tell which one was opened
        #[serde(default)]
        datapack: bool,
    },
    InstancePage {
        name: SharedString,
    },
}

impl PageType {
    fn store_kind(&self) -> Option<StoreKind> {
        match self {
            PageType::Store { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    pub(crate) fn in_wardrobe(&self) -> bool {
        matches!(self, PageType::Skins | PageType::SkinEditor)
    }

    pub fn title(&self, data: &DataEntities, cx: &App) -> SharedString {
        match self {
            PageType::Quickplay => t::java::title().into(),
            PageType::Bedrock => t::bedrock::title().into(),
            PageType::SpinOffs => t::spinoffs::title().into(),
            PageType::Servers => t::sidebar::servers().into(),
            PageType::Server { id } => data.hosting.read(cx).server(id).map_or_else(|| t::sidebar::servers().into(), |server| SharedString::new(server.name.clone())),
            PageType::NewServer => t::hosting::create::title().into(),
            PageType::SendInstance => t::hosting::send::title().into(),
            PageType::HostingUsers => t::hosting::users::title().into(),
            PageType::HostingPorts => t::hosting::ports::title().into(),
            PageType::HostingAddresses => t::hosting::addresses::title().into(),
            PageType::HostingApplication => t::hosting::application::title().into(),
            PageType::HostingAccount => t::hosting::account::title().into(),
            PageType::ImportServer => t::hosting::import::title().into(),
            PageType::Skins => t::sidebar::wardrobe().into(),
            PageType::Store { kind, .. } => kind.group().map_or(kind.title(), StoreGroup::title).into(),
            PageType::Modpacks => t::sidebar::modded().into(),
            PageType::Import => t::import::label().into(),
            PageType::Syncing => t::instance::sync::label().into(),
            PageType::SkinEditor => t::skin_editor::title().into(),
            PageType::ModrinthProject { project_title, .. } => project_title.clone(),
            PageType::InstancePage { name } => {
                InstanceEntries::find_title_by_name(&data.instances, name, cx)
                    .unwrap_or_else(|| name.clone())
            },
        }
    }
}

/// A titled part of the sidebar's menu.
pub(crate) struct PageGroup {
    pub title: &'static str,
    pub pages: Vec<PageEntry>,
}

pub(crate) struct PageEntry {
    pub show: bool,
    pub title: &'static str,
    pub icon: UnluckyIcon,
    pub page: PageType,
    pub active: bool,
}

#[derive(Clone)]
pub enum LauncherPage {
    Quickplay(Entity<QuickplayPage>),
    Bedrock(Entity<BedrockPage>),
    SpinOffs(Entity<SpinOffsPage>),
    Servers(Entity<ServersPage>),
    Server(Entity<ServerPage>),
    NewServer(Entity<NewServerPage>),
    SendInstance(Entity<SendPage>),
    HostingUsers(Entity<UsersPage>),
    HostingPorts(Entity<PortsPage>),
    HostingAddresses(Entity<AddressesPage>),
    HostingApplication(Entity<ApplicationPage>),
    HostingAccount(Entity<AccountPage>),
    ImportServer(Entity<ImportServerPage>),
    Skins(Entity<SkinsPage>),
    Modpacks(Entity<ModpacksPage>),
    Store(Entity<StorePage>),
    Import(Entity<ImportPage>),
    Syncing(Entity<SyncingPage>),
    SkinEditor(Entity<SkinEditorPage>),
    ModrinthProject(Entity<ModrinthProjectPage>),
    InstancePage(Entity<InstancePage>),
}

impl LauncherPage {
    fn has_backdrop(&self) -> bool {
        matches!(self, LauncherPage::Quickplay(_) | LauncherPage::Store(_) | LauncherPage::Import(_) | LauncherPage::Syncing(_) | LauncherPage::Bedrock(_) | LauncherPage::SpinOffs(_)
            | LauncherPage::InstancePage(_) | LauncherPage::Servers(_) | LauncherPage::Server(_)
            | LauncherPage::NewServer(_) | LauncherPage::SendInstance(_) | LauncherPage::HostingUsers(_)
            | LauncherPage::HostingPorts(_) | LauncherPage::HostingAddresses(_) | LauncherPage::HostingApplication(_) | LauncherPage::HostingAccount(_)
            | LauncherPage::ImportServer(_))
    }

    /// The controls for the title bar, and the page itself.
    fn render_parts(self, navigation_id: usize, window: &mut Window, cx: &mut App) -> (AnyElement, AnyElement) {
        fn process(entity: Entity<impl Page>, window: &mut Window, cx: &mut App) -> (bool, AnyElement, AnyElement) {
            entity.update(cx, |page, cx| {
                (page.scrollable(cx), page.controls(window, cx).into_any_element(), page.render(window, cx).into_any_element())
            })
        }

        let (scrollable, controls, page) = match self {
            LauncherPage::Quickplay(entity) => process(entity, window, cx),
            LauncherPage::Bedrock(entity) => process(entity, window, cx),
            LauncherPage::SpinOffs(entity) => process(entity, window, cx),
            LauncherPage::Servers(entity) => process(entity, window, cx),
            LauncherPage::Server(entity) => process(entity, window, cx),
            LauncherPage::NewServer(entity) => process(entity, window, cx),
            LauncherPage::SendInstance(entity) => process(entity, window, cx),
            LauncherPage::HostingUsers(entity) => process(entity, window, cx),
            LauncherPage::HostingPorts(entity) => process(entity, window, cx),
            LauncherPage::HostingAddresses(entity) => process(entity, window, cx),
            LauncherPage::HostingApplication(entity) => process(entity, window, cx),
            LauncherPage::HostingAccount(entity) => process(entity, window, cx),
            LauncherPage::ImportServer(entity) => process(entity, window, cx),
            LauncherPage::Skins(entity) => process(entity, window, cx),
            LauncherPage::Modpacks(entity) => process(entity, window, cx),
            LauncherPage::Store(entity) => process(entity, window, cx),
            LauncherPage::Import(entity) => process(entity, window, cx),
            LauncherPage::Syncing(entity) => process(entity, window, cx),
            LauncherPage::SkinEditor(entity) => process(entity, window, cx),
            LauncherPage::ModrinthProject(entity) => process(entity, window, cx),
            LauncherPage::InstancePage(entity) => process(entity, window, cx),
        };

        let content = if scrollable {
            div().flex_1().min_h_0().overflow_hidden().child(
                v_flex().size_full().overflow_y_scrollbar().child(page),
            ).into_any_element()
        } else {
            page
        };
        // The same id while it is open and while it leaves, so it keeps its scroll position.
        (controls, v_flex().id(("page", navigation_id)).size_full().child(content).into_any_element())
    }

    fn render(self, ui: &LauncherUI, window: &mut Window, cx: &mut Context<LauncherUI>) -> impl IntoElement {
        let has_backdrop = self.has_backdrop();
        let (controls, content) = self.render_parts(ui.navigation_id, window, cx);
        let leaving = ui.leaving.as_ref().filter(|leaving| !leaving.switch.has_left())
            .map(|leaving| leaving.page.clone().render_parts(leaving.navigation_id, window, cx).1);

        let config = InterfaceConfig::get(cx);
        let page_path = PagePath::new(ui.data.clone(), config.main_page.clone(), config.page_path.clone());
        let title_bar = MainTitleBar {
            sidebar_collapsed: InterfaceConfig::get(cx).sidebar_collapsed(),
            page_path,
            controls,
            data: ui.data.clone(),
            menu: ui.title_menu.clone(),
            borderless: has_backdrop,
        };

        v_flex().relative().size_full().overflow_hidden()
            .child(title_bar)
            .child(motion::Switch::render(ui.leaving.as_ref().map(|leaving| leaving.switch), content, leaving))
    }
}

impl LauncherUI {
    /// What lies behind the page, next to the sidebar. The window draws it, so that the snow can fall
    /// between the picture and the page without the page being drawn again.
    pub fn backdrop(&self, front: impl IntoElement, cx: &mut App) -> Div {
        fn artwork(page: &LauncherPage, source: &BackdropSource, cx: &mut App) -> Option<AnyElement> {
            match page {
                LauncherPage::InstancePage(page) => {
                    let instance = page.read(cx).instance.clone();
                    Some(backdrop::instance_artwork(&instance, cx))
                },
                page => page.has_backdrop().then(|| background_artwork(source, cx).into_any_element()),
            }
        }
        let shared = |page: &LauncherPage| page.has_backdrop() && !matches!(page, LauncherPage::InstancePage(_));
        let fade = |artwork: Option<AnyElement>, opacity: f32| artwork
            .map(|artwork| div().absolute().inset_0().opacity(opacity).child(artwork).into_any_element());

        // The taller picture fades and the other one lies still behind it, so the background never dips.
        let artwork: Vec<AnyElement> = match &self.leaving {
            None => artwork(&self.page, &self.backdrop_source, cx).into_iter().collect(),
            Some(leaving) => {
                let t = leaving.switch.backdrop();
                if shared(&leaving.page) && shared(&self.page) {
                    vec![background_crossfade(&leaving.backdrop_source, &self.backdrop_source, t, cx).into_any_element()]
                } else {
                    let old = artwork(&leaving.page, &leaving.backdrop_source, cx);
                    let new = artwork(&self.page, &self.backdrop_source, cx);
                    if shared(&self.page) || old.is_none() {
                        old.into_iter().chain(fade(new, t)).collect()
                    } else {
                        new.into_iter().chain(fade(old, 1. - t)).collect()
                    }
                }
            },
        };
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .left(px(self.sidebar_width(cx)))
            .overflow_hidden()
            .children(artwork)
            .child(front)
    }

    /// The menu of the sidebar.
    pub(crate) fn page_groups(&self, cx: &App) -> [PageGroup; 3] {
        let config = InterfaceConfig::get(cx);
        let page_type = &config.main_page;
        // Some pages belong to the list that they were opened from
        let opened_from = |page: PageType| config.page_path.contains(&page);
        let is_import = *page_type == PageType::Import;
        let java_active = *page_type == PageType::Quickplay || is_import && opened_from(PageType::Quickplay);
        // A project is part of the store that it was opened from
        let open_store = page_type.store_kind().or_else(|| match page_type {
            PageType::ModrinthProject { .. } => config.page_path.iter().rev().find_map(PageType::store_kind),
            _ => None,
        });
        let modpacks_active = *page_type == PageType::Modpacks
            || is_import && opened_from(PageType::Modpacks)
            || open_store == Some(StoreKind::Modpack);
        let entry = |title, icon, page, active| PageEntry { show: true, title, icon, page, active };
        [
            PageGroup { title: t::sidebar::game(), pages: vec![
                entry(t::java::title(), UnluckyIcon::Box, PageType::Quickplay, java_active),
                entry(t::sidebar::modded(), UnluckyIcon::Archive, PageType::Modpacks, modpacks_active),
                PageEntry { show: cfg!(windows), ..entry(t::bedrock::title(), UnluckyIcon::Mountain, PageType::Bedrock, *page_type == PageType::Bedrock) },
                PageEntry { show: cfg!(windows), ..entry(t::spinoffs::title(), UnluckyIcon::Swords, PageType::SpinOffs, *page_type == PageType::SpinOffs) },
            ] },
            PageGroup { title: t::sidebar::content(), pages: StoreGroup::ALL.into_iter().map(|group| {
                let page = PageType::Store { kind: group.last_kind(cx), installing_for: None };
                entry(group.title(), group.icon(), page, open_store.and_then(StoreKind::group) == Some(group))
            }).collect() },
            PageGroup { title: t::sidebar::manage(), pages: vec![
                entry(t::sidebar::servers(), UnluckyIcon::Server, PageType::Servers, matches!(page_type, PageType::Servers | PageType::Server { .. } | PageType::NewServer | PageType::SendInstance | PageType::HostingUsers
                    | PageType::HostingPorts | PageType::HostingAddresses | PageType::HostingApplication | PageType::HostingAccount | PageType::ImportServer)),
                entry(t::instance::sync::label(), UnluckyIcon::RefreshCcw, PageType::Syncing, *page_type == PageType::Syncing),
            ] },
        ]
    }

    /// Whether `confirm` would launch something.
    pub(crate) fn can_play(&self, cx: &App) -> bool {
        matches!(&self.page, LauncherPage::Quickplay(page) if page.read(cx).has_instances(cx))
    }

    fn sidebar_width(&self, cx: &App) -> f32 {
        if deck::is_active(cx) { return deck::SIDEBAR_WIDTH; }
        let target = if InterfaceConfig::get(cx).sidebar_collapsed() { ICONIZED_SIDEBAR_WIDTH } else { FULL_SIDEBAR_WIDTH };
        let Some((started, from)) = self.sidebar_transition else { return target };
        let t = motion::progress(started, motion::SWAP, false);
        if t >= 1. { target } else { from + (target - from) * motion::smooth(t) }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        if deck::is_active(cx) { return; }
        self.sidebar_transition = Some((std::time::Instant::now(), self.sidebar_width(cx)));
        let config = InterfaceConfig::get_mut(cx);
        config.sidebar_width = if config.sidebar_collapsed() { FULL_SIDEBAR_WIDTH } else { ICONIZED_SIDEBAR_WIDTH };
        cx.notify();
    }

    /// Enter with nothing focused: on the Java page, launch the instance in the hero.
    /// Whether the page had a use for Enter.
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.account_menu.is_open() {
            return true;
        }
        // Enter belongs to the menu that is open, and must not start the game behind it.
        if fluid_menu::any_open(window) {
            return false;
        }
        let LauncherPage::Quickplay(page) = &self.page else {
            return false;
        };
        page.update(cx, |page, cx| page.play_selected(window, cx));
        true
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
                    this.switch_page(PageType::Quickplay, &[], window, cx);
                }
                cx.notify();
            });

        // The launcher always opens on the Java page.
        let main_page = PageType::Quickplay;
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

        let backdrop_source = BackdropSource::random(None, cx);
        let next_backdrop = BackdropSource::random(Some(&backdrop_source), cx);
        backdrop::preload(&next_backdrop, cx);

        let avatar = cx.new(|cx| SidebarAvatar::new(data.clone(), cx));
        // The account button shows its figure even when the sidebar is collapsed.
        cx.observe(&avatar, |_, _, cx| cx.notify()).detach();

        Self {
            data: data.clone(),
            page,
            sidebar_transition: None,
            avatar,
            page_history_backwards: VecDeque::with_capacity(32),
            page_history_forwards: Vec::new(),
            previous_pages: FxHashMap::default(),
            pending_page,
            navigation_id: 0,
            backdrop_source,
            next_backdrop,
            leaving: None,
            title_menu: Default::default(),
            account_panel: None,
            account_menu: FluidMenu::default(),
            deck_cursor: None,
            _instance_modified_subscription,
            _instance_removed_subscription,
        }
    }

    fn create_page(data: &DataEntities, page: PageType, window: &mut Window, cx: &mut Context<Self>) -> Result<LauncherPage, PageType> {
        match page {
            PageType::Quickplay => {
                Ok(LauncherPage::Quickplay(cx.new(|cx| QuickplayPage::new(data, window, cx))))
            },
            PageType::Bedrock => {
                Ok(LauncherPage::Bedrock(cx.new(|cx| BedrockPage::new(data, window, cx))))
            },
            PageType::SpinOffs => {
                Ok(LauncherPage::SpinOffs(cx.new(|cx| SpinOffsPage::new(data, window, cx))))
            },
            PageType::Servers => {
                Ok(LauncherPage::Servers(cx.new(|cx| ServersPage::new(data, window, cx))))
            },
            PageType::Server { ref id } => {
                if data.hosting.read(cx).server(id).is_none() {
                    return Err(PageType::Servers);
                }
                let id = id.clone();
                Ok(LauncherPage::Server(cx.new(|cx| ServerPage::new(id, data, window, cx))))
            },
            PageType::NewServer => {
                if !data.hosting.read(cx).is_admin() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::NewServer(cx.new(|cx| NewServerPage::new(data, window, cx))))
            },
            PageType::SendInstance => {
                if data.hosting.read(cx).servers.is_none() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::SendInstance(cx.new(|cx| SendPage::new(data, window, cx))))
            },
            PageType::HostingPorts => {
                if !data.hosting.read(cx).is_admin() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::HostingPorts(cx.new(|cx| PortsPage::new(data, window, cx))))
            },
            PageType::HostingAddresses => {
                if !data.hosting.read(cx).is_admin() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::HostingAddresses(cx.new(|cx| AddressesPage::new(data, window, cx))))
            },
            PageType::HostingApplication => {
                if !data.hosting.read(cx).is_admin() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::HostingApplication(cx.new(|cx| ApplicationPage::new(data, window, cx))))
            },
            PageType::ImportServer => {
                if !data.hosting.read(cx).is_admin() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::ImportServer(cx.new(|cx| ImportServerPage::new(data, window, cx))))
            },
            PageType::HostingAccount => {
                if data.hosting.read(cx).servers.is_none() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::HostingAccount(cx.new(|cx| AccountPage::new(data, window, cx))))
            },
            PageType::HostingUsers => {
                if !data.hosting.read(cx).is_admin() {
                    return Err(PageType::Servers);
                }
                Ok(LauncherPage::HostingUsers(cx.new(|cx| UsersPage::new(data, window, cx))))
            },
            PageType::Skins => {
                Ok(LauncherPage::Skins(cx.new(|cx| SkinsPage::new(data, window, cx))))
            },
            PageType::Store { kind, installing_for } => {
                let install_for = installing_for.as_ref().map(|name| InstanceEntries::find_id_by_name(&data.instances, name, cx));

                if let Some(None) = install_for {
                    return Err(PageType::Store { kind, installing_for: None })
                }

                let page = cx.new(|cx| StorePage::new(kind, install_for.flatten(), data, window, cx));
                Ok(LauncherPage::Store(page))
            },
            PageType::Modpacks => {
                Ok(LauncherPage::Modpacks(cx.new(|cx| ModpacksPage::new(data, window, cx))))
            },
            PageType::Import => {
                Ok(LauncherPage::Import(cx.new(|cx| ImportPage::new(data, window, cx))))
            },
            PageType::Syncing => {
                Ok(LauncherPage::Syncing(cx.new(|cx| SyncingPage::new(data, window, cx))))
            },
            PageType::SkinEditor => {
                Ok(LauncherPage::SkinEditor(cx.new(|cx| SkinEditorPage::new(data, window, cx))))
            },
            PageType::ModrinthProject { project_id, install_for, project_title, datapack } => {
                let install_for_id = install_for.as_ref().map(|name| InstanceEntries::find_id_by_name(&data.instances, name, cx));

                if let Some(None) = install_for_id {
                    return Err(PageType::ModrinthProject { project_id, install_for: None, project_title, datapack })
                }

                let project_id = project_id.clone();
                let page = cx.new(|cx| {
                    ModrinthProjectPage::new(project_id, install_for_id.flatten(), datapack, data, window, cx)
                });
                Ok(LauncherPage::ModrinthProject(page))
            },
            PageType::InstancePage { ref name } => {
                let Some(id) = InstanceEntries::find_id_by_name(&data.instances, name, cx) else {
                    return Err(PageType::Quickplay);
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
        if let PageType::Store { kind, .. } = &page {
            kind.remember(cx);
        }
        if self.switch_store_tab(&page, &page_path, window, cx) {
            return;
        }
        let last_navigation_id = self.navigation_id;
        self.navigation_id = self.navigation_id.wrapping_add(1);
        self.account_menu.close(window, cx);

        // Settings and the folder can have changed since the next picture was picked.
        if !self.next_backdrop.is_current(cx) {
            self.next_backdrop = BackdropSource::random(Some(&self.backdrop_source), cx);
        }
        let last_backdrop = std::mem::replace(&mut self.backdrop_source, self.next_backdrop.clone());
        self.next_backdrop = BackdropSource::random(Some(&self.backdrop_source), cx);
        backdrop::preload(&self.next_backdrop, cx);

        // Deeper pages come from the right, going back comes from the left, and other pages rise.
        let from = match page_path.len().cmp(&InterfaceConfig::get(cx).page_path.len()) {
            std::cmp::Ordering::Greater => point(28., 0.),
            std::cmp::Ordering::Less => point(-28., 0.),
            std::cmp::Ordering::Equal => point(0., 20.),
        };
        self.leaving = (!cx.reduce_motion()).then(|| LeavingPage {
            page: self.page.clone(),
            backdrop_source: last_backdrop,
            navigation_id: last_navigation_id,
            switch: motion::Switch::new(from),
        });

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

    /// Another tab of the open store page keeps the page, with its search and the picture behind it.
    fn switch_store_tab(&mut self, page: &PageType, page_path: &Arc<[PageType]>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let PageType::Store { kind, installing_for } = page else { return false };
        let LauncherPage::Store(store) = &self.page else { return false };
        let same_page = matches!(&InterfaceConfig::get(cx).main_page, PageType::Store { kind: open, installing_for: open_for }
            if kind.group().is_some() && open.group() == kind.group() && open_for == installing_for);
        if !same_page {
            return false;
        }

        store.update(cx, |store, cx| store.set_kind(*kind, window, cx));
        self.account_menu.close(window, cx);
        self.previous_pages.retain(|k, _| page_path.contains(k));
        let config = InterfaceConfig::get_mut(cx);
        config.main_page = page.clone();
        config.page_path = page_path.clone();
        cx.notify();
        true
    }

    pub fn can_go_back(&self) -> bool {
        !self.page_history_backwards.is_empty()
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
        deck::pad::clear(window);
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

        let (page_type, show_skins, iconized_sidebar, show_sidebar_icons) = {
            let config = InterfaceConfig::get(cx);
            (config.main_page.clone(), !config.hide_skins, config.sidebar_collapsed(), config.show_sidebar_icons)
        };
        if cx.reduce_motion() { self.sidebar_transition = None; }
        if self.leaving.as_ref().is_some_and(|leaving| leaving.switch.is_done()) {
            self.leaving = None;
        }
        if self.leaving.is_some() {
            window.request_animation_frame();
        }
        let sidebar_width = self.sidebar_width(cx);
        let sidebar_target = if deck::is_active(cx) { deck::SIDEBAR_WIDTH } else if iconized_sidebar { ICONIZED_SIDEBAR_WIDTH } else { FULL_SIDEBAR_WIDTH };
        if sidebar_width == sidebar_target {
            self.sidebar_transition = None;
        } else {
            window.request_animation_frame();
        }
        // While it slides, one layout fades out and the other fades in, and they swap while neither is visible.
        let (iconized_sidebar, sidebar_opacity) = sidebar_fade(sidebar_width);
        let sidebar_layout_width = if deck::is_active(cx) { deck::SIDEBAR_WIDTH } else if iconized_sidebar { ICONIZED_SIDEBAR_WIDTH } else { FULL_SIDEBAR_WIDTH };

        let deck = deck::is_active(cx);
        let page_groups = self.page_groups(cx);

        // A whole number of device pixels per texel keeps the figure sharp on every display.
        let texel = (window.scale_factor() * if iconized_sidebar { 1. } else { 1.5 }).round().max(1.);
        let figure_size = size(
            px(skin_sprite::WIDTH as f32 * texel / window.scale_factor()),
            px(skin_sprite::HEIGHT as f32 * texel / window.scale_factor()),
        );
        let figure = (show_skins && !deck).then(|| self.avatar.update(cx, |avatar, cx| avatar.sprite(texel as u32, cx))).flatten();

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
            .when(deck, |this| this.h_full().px_3().gap_3().text_size(px(18.)).line_height(px(22.)))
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
                None => h_flex().flex_none().min_w(figure_size.width).when(!deck, |this| this.h(figure_size.height)).justify_center()
                    .child(account_head.size(px(if deck { 40. } else { 32. })).flex_none().rounded(cx.theme().radius))
                    .into_any_element(),
            })
            .when(!iconized_sidebar, |this| this.child(v_flex()
                .min_w_0()
                .gap_0p5()
                .child(ShrinkingText::new(account_name))
                .child(div().text_xs().when(deck, |this| this.text_size(px(16.)).line_height(px(18.))).text_color(cx.theme().muted_foreground).child(t::account::title()))))
            .when(deck && self.deck_account_focused(window, cx), |this| this.relative().child(deck::sidebar::ring(cx)))
            .on_press(self.account_menu.on_click());

        if self.account_menu.is_open() && self.account_panel.is_none() {
            let view = crate::modals::accounts::new_accounts_view(&self.data, cx);
            cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, window, cx| this.account_menu.close(window, cx)).detach();
            self.account_panel = Some(view);
        }
        let account_layer = {
            use crate::modals::accounts::{PANEL_PADDING, PANEL_WIDTH, panel_height};

            let width = px(PANEL_WIDTH).max(window.rem_size() * 16.5);
            let height = panel_height(account_count, window);
            let accounts = self.account_panel.clone();
            self.account_menu.layer(Placement::new(Align::Start).width(width).upwards(), window, cx, move |_, _, _| {
                div().w(width).h(height).p(px(PANEL_PADDING)).children(accounts).into_any_element()
            })
        };

        let header_drag_state = window.use_keyed_state("sidebar-header-drag-state", cx, |_, _| TitleBarState::default());
        let header = h_flex()
            .id("sidebar-header")
            .child(crate::component::window_area::window_area(WindowControlArea::Drag))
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
            .map(|this| if deck { this.h_full() } else { this.pt(px(if cfg!(target_os = "macos") { 41. } else { 14. })).pb_4() })
            .px_4()
            .gap_3()
            .w_full()
            .justify_center()
            .when_else(iconized_sidebar,
                |this| this.child(gpui::img(ImageSource::Resource(Resource::Embedded("images/logo_icon.png".into())))
                    .size_9()
                    .object_fit(ObjectFit::Contain)),
                |this| this.child(gpui::img(ImageSource::Resource(Resource::Embedded("images/logo.webp".into())))
                    .w(px(168.))
                    .h(px(60.))
                    .object_fit(ObjectFit::Contain)));
        let account = div().relative().w_full()
            .child(self.account_menu.tab())
            .child(self.account_menu.trigger(0, account_button).w_full().when(deck, |this| this.h_full()))
            .when(deck, |this| this.h_full())
            .children(account_layer);

        if deck {
            let menu = self.deck_menu(&page_groups, window, cx);
            let sidebar = div()
                .size_full()
                .text_color(cx.theme().sidebar_foreground)
                .child(deck::sidebar::column(header, menu, account))
                // It has a cursor of its own, which the page must not lead into
                .child(deck::pad::covering());
            let hints = self.deck_hints(window, cx);
            let page = self.page.clone().render(self, window, cx).into_any_element();
            let content = v_flex().size_full().child(div().flex_1().min_h_0().child(page)).child(hints);
            let width = px(deck::SIDEBAR_WIDTH);
            return div().size_full()
                // The pointer has taken over
                .capture_any_mouse_down(cx.listener(|ui, _, _, cx| {
                    if deck::pad::is_clicking() {
                        return;
                    }
                    if ui.deck_cursor.take().is_some() || deck::pad::has_focus() {
                        deck::pad::forget();
                        cx.notify();
                    }
                }))
                .child(side_panel(width, width, sidebar, content, cx))
                .into_any_element();
        }

        // The names of the tabs, for the pages that have them
        let tab_names = |page: &PageType| page.store_kind().and_then(StoreKind::group).map(|group| group.kinds().map(StoreKind::title).join(", "));

        let sidebar_pages = if !iconized_sidebar {
            let mut groups: heapless::Vec<MenuGroup, 4> = heapless::Vec::new();

            for PageGroup { title, pages } in &page_groups {
                let mut group = MenuGroup::new(*title);
                for PageEntry { title, icon, page, active, .. } in pages.iter().filter(|entry| entry.show) {
                    let tab_names = tab_names(page);
                    let page = page.clone();
                    let item = MenuGroupItem::new(*title)
                        .when(show_sidebar_icons, |this| this.icon(icon.clone()))
                        .when_some(tab_names, |this, names| this.tooltip(names))
                        .active(*active)
                        .on_click(cx.listener(move |launcher, _, window, cx| {
                            launcher.switch_page(page.clone(), &[], window, cx);
                        }));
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
                    // Out of the layout, so that the character shrinks instead of making the menu scroll
                    div().relative().flex_1().min_h(px(100.)).child(
                        v_flex().absolute().inset_0().items_center().justify_center()
                            .child(self.avatar.clone()))
                ))
                .overflow_y_scrollbar()
                .into_any_element()
        } else {
            let mut groups = Vec::new();

            for PageGroup { pages, .. } in &page_groups {
                let mut group = v_flex()
                    .items_center().min_w_full().max_w_full().w_full()
                    .min_h_0()
                    .gap_y_0p5();
                for PageEntry { title, icon, page, active, .. } in pages.iter().filter(|entry| entry.show) {
                    let active = *active;
                    let title = *title;
                    let tooltip = SharedString::from(match tab_names(page) {
                        Some(names) => format!("{title}: {names}"),
                        None => title.to_owned(),
                    });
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
                            Tooltip::new(tooltip.clone()).build(window, cx)
                        })
                        .on_press(cx.listener(move |launcher, _, window, cx| {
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
            .selected(page_type.in_wardrobe())
            .when_else(iconized_sidebar,
                |button| button.icon(UnluckyIcon::Shirt).tooltip(t::sidebar::wardrobe()),
                |button| button.w_full().label(t::sidebar::wardrobe()))
            .on_click(cx.listener(|ui, _, window, cx| ui.switch_page(PageType::Skins, &[], window, cx)));

        let footer = v_flex()
            .pb_3()
            .pt_2()
            .px_3()
            .gap_1()
            .items_center()
            .min_w_full().max_w_full().w_full()
            .border_t_1()
            .border_color(cx.theme().sidebar_border)
            .child(account);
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
        side_panel(px(sidebar_width), px(sidebar_layout_width), sidebar, page, cx).into_any_element()
    }
}
