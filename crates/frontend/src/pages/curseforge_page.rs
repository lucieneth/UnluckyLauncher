use std::{ops::Range, sync::Arc, time::Duration};

use bridge::{install::{ContentDownload, ContentInstall, ContentInstallFile, InstallTarget}, instance::{ContentFolder, ContentUpdateStatus, InstanceContentID, InstanceID}, message::MessageToBackend, meta::MetadataRequest, modal_action::ModalAction};
use enumset::EnumSet;
use gpui::{prelude::*, *};
use gpui_component::{
    button::{ButtonVariant, ButtonVariants}, h_flex, notification::NotificationType, scroll::Scrollbar, skeleton::Skeleton
};
use rustc_hash::FxHashMap;
use schema::{content::{ContentInstallReason, ContentSource}, curseforge::{CurseforgeHit, CurseforgeModLoaderType, CurseforgeSearchRequest, CurseforgeSearchResult, CurseforgeSortField}, loader::Loader};
use strum::IntoEnumIterator;
use ustr::Ustr;

use crate::component::controls::Button;
use crate::{
    component::error_alert::ErrorAlert, entity::{
        DataEntities, instance::ContentStates, metadata::{AsMetadataResult, FrontendMetadata, FrontendMetadataResult}
    }, icon::UnluckyIcon, interface_config::InterfaceConfig, pages::store_page::{LOADING_CARDS, searched_loaders, ProjectCard, StoreKind, card_rows, category_badges, loader_badges, loading_card}, format_downloads
};

pub struct CurseforgeSearchPage {
    kind: StoreKind,
    data: DataEntities,
    hits: Vec<CurseforgeHit>,
    install_for: Option<InstanceID>,
    filter_version: Option<Ustr>,
    loading: Option<Subscription>,
    pending_reload: bool,
    pending_clear: bool,
    arrival: crate::component::motion::Arrival,
    total_hits: u64,
    _delayed_clear_task: Task<()>,
    _meta_reload_task: Task<()>,
    filter_loaders: EnumSet<Loader>,
    filter_category: Option<u32>,
    sort_field: CurseforgeSortField,
    can_install_latest: bool,
    specific_installed_content_by_project: enum_map::EnumMap<ContentFolder, FxHashMap<u32, Vec<InstalledContent>>>,
    all_installed_content_by_project: FxHashMap<u32, Vec<InstalledContent>>,
    last_search: Arc<str>,
    scroll_handle: UniformListScrollHandle,
    search_error: Option<SharedString>,
    image_cache: Entity<RetainAllImageCache>,
    content_states: Option<ContentStates>,
}

#[derive(Clone, Copy)]
pub struct InstalledContent {
    pub content_id: InstanceContentID,
    pub status: ContentUpdateStatus
}

pub fn get_primary_action(
    project_id: u32,
    can_install_latest: bool,
    installed_content_by_project: &FxHashMap<u32, Vec<InstalledContent>>,
    cx: &App,
) -> PrimaryAction {
    let install_latest = can_install_latest && InterfaceConfig::get(cx).content_install_latest;
    let installed = installed_content_by_project.get(&project_id);

    if let Some(installed) = installed && !installed.is_empty() {
        if !install_latest {
            return PrimaryAction::Reinstall;
        }

        let mut action = PrimaryAction::CheckForUpdates;
        for installed_content in installed {
            match installed_content.status {
                ContentUpdateStatus::Unknown => {},
                ContentUpdateStatus::AlreadyUpToDate => {
                    if !matches!(action, PrimaryAction::Update(..)) {
                        action = PrimaryAction::UpToDate;
                    }
                },
                ContentUpdateStatus::Curseforge => {
                    if let PrimaryAction::Update(vec) = &mut action {
                        vec.push(installed_content.content_id);
                    } else {
                        action = PrimaryAction::Update(vec![installed_content.content_id]);
                    }
                },
                _ => {
                    if action == PrimaryAction::CheckForUpdates {
                        action = PrimaryAction::ErrorCheckingForUpdates;
                    }
                }
            };
        }
        return action;
    }

    if install_latest {
        PrimaryAction::InstallLatest
    } else {
        PrimaryAction::Install
    }
}

impl CurseforgeSearchPage {
    pub fn new(kind: StoreKind, install_for: Option<InstanceID>, data: &DataEntities, cx: &mut Context<Self>) -> Self {
        let mut can_install_latest = false;
        let mut specific_installed_content_by_project: enum_map::EnumMap<ContentFolder, FxHashMap<u32, Vec<InstalledContent>>> = Default::default();
        let mut all_installed_content_by_project: FxHashMap<u32, Vec<InstalledContent>> = FxHashMap::default();
        let mut filter_version = None;

        let mut content_states = None;
        if let Some(install_for) = install_for {
            if let Some(entry) = data.instances.read(cx).entries.get(&install_for) {
                let instance = entry.read(cx);
                content_states = Some(instance.content_states.clone());
                let instance_content = instance.content.clone();
                let loader = instance.configuration.loader;
                let minecraft_version = instance.configuration.minecraft_version;
                can_install_latest = kind.can_install_latest() && loader != Loader::Vanilla;
                filter_version = Some(minecraft_version);

                for content_folder in ContentFolder::iter() {
                    let mut specific_installed_content: FxHashMap<u32, Vec<InstalledContent>> = FxHashMap::default();

                    if let Some(content) = instance_content[content_folder].read(cx) {
                        for summary in content.iter() {
                            let ContentSource::CurseforgeProject { project_id: project } = summary.content_source else {
                                continue;
                            };

                            let installed_content = InstalledContent {
                                content_id: summary.id,
                                status: summary.update.status_if_matches(loader, minecraft_version.as_str()),
                            };

                            let installed = all_installed_content_by_project.entry(project).or_default();
                            installed.push(installed_content);

                            let installed = specific_installed_content.entry(project).or_default();
                            installed.push(installed_content);
                        }
                    }

                    specific_installed_content_by_project[content_folder] = specific_installed_content;

                    let content = instance_content[content_folder].clone();
                    cx.observe(&content, move |page, entity, cx| {
                        let specific = &mut page.specific_installed_content_by_project[content_folder];

                        specific.clear();

                        if let Some(content) = entity.read(cx) {
                            for summary in content.iter() {
                                let ContentSource::CurseforgeProject { project_id: project } = summary.content_source else {
                                    continue;
                                };

                                let installed = specific.entry(project).or_default();
                                installed.push(InstalledContent {
                                    content_id: summary.id,
                                    status: summary.update.status_if_matches(loader, minecraft_version.as_str()),
                                })
                            }
                        }

                        page.all_installed_content_by_project.clear();
                        for content_folder in ContentFolder::iter() {
                            for (key, value) in &page.specific_installed_content_by_project[content_folder] {
                                let installed = page.all_installed_content_by_project.entry(*key).or_default();
                                installed.extend_from_slice(value.as_slice());
                            }
                        }
                    }).detach();
                }
            }
        }

        let mut page = Self {
            kind,
            data: data.clone(),
            hits: Vec::new(),
            install_for,
            filter_version,
            loading: None,
            pending_reload: false,
            pending_clear: false,
            arrival: Default::default(),
            total_hits: 1,
            sort_field: CurseforgeSortField::default(),
            _delayed_clear_task: Task::ready(()),
            _meta_reload_task: Task::ready(()),
            filter_loaders: Default::default(),
            filter_category: None,
            can_install_latest,
            specific_installed_content_by_project,
            all_installed_content_by_project,
            last_search: Arc::from(""),
            scroll_handle: UniformListScrollHandle::new(),
            search_error: None,
            image_cache: RetainAllImageCache::new(cx),
            content_states,
        };
        page.load_more(cx);
        page
    }

    pub(crate) fn set_search(&mut self, search: Arc<str>, cx: &mut Context<Self>) {
        if self.last_search == search {
            return;
        }
        self.last_search = search;
        self.reload(cx);
        cx.notify();
    }

    pub(crate) fn set_filter_loaders(&mut self, loaders: EnumSet<Loader>, cx: &mut Context<Self>) {
        if self.filter_loaders == loaders {
            return;
        }
        self.filter_loaders = loaders;
        self.reload(cx);
    }

    pub(crate) fn set_filter_category(&mut self, category: Option<u32>, cx: &mut Context<Self>) {
        if self.filter_category == category {
            return;
        }
        self.filter_category = category;
        self.reload(cx);
    }

    pub(crate) fn set_sort_field(&mut self, sort_field: CurseforgeSortField, cx: &mut Context<Self>) {
        if self.sort_field == sort_field {
            return;
        }
        self.sort_field = sort_field;
        self.reload(cx);
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            self.pending_reload = true;
            return;
        }

        self.pending_clear = true;
        self._delayed_clear_task = cx.spawn(async |page, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = page.update(cx, |page, cx| {
                if page.pending_clear {
                    page.pending_clear = false;
                    page.hits.clear();
                    page.total_hits = 1;
                    cx.notify();
                }
            });
        });

        self.load_more(cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        self.pending_reload = false;
        self.search_error = None;
        self._meta_reload_task = Task::ready(());

        let query = if self.last_search.is_empty() {
            None
        } else {
            Some(self.last_search.clone())
        };

        let config = InterfaceConfig::get(cx);
        let class_id = self.kind.curseforge_class_id();
        let filter_by_version = config.content_filter_version && self.kind.needs_matching_version();

        let offset = if self.pending_clear { 0 } else { self.hits.len() };

        let game_version = if let Some(filter_version) = self.filter_version && filter_by_version {
            Some(filter_version)
        } else {
            None
        };

        let mod_loader_types = if !self.filter_loaders.is_empty() && self.kind.has_loaders() {
            let mut string = "[\"".to_string();
            for (i, loader) in searched_loaders(self.kind, self.filter_loaders).iter().enumerate() {
                if i > 0 {
                    string.push_str("\",\"");
                }
                string.push_str(loader.pretty_name());
            }
            string.push_str("\"]");
            let string: Arc<str> = string.into();
            Some(string)
        } else {
            None
        };

        let category_ids = self.filter_category.map(|category| format!("[\"{category}\"]").into());

        let request = CurseforgeSearchRequest {
            search_filter: query,
            class_id: class_id as u32,
            category_ids,
            game_version,
            mod_loader_types,
            sort_field: self.sort_field as u32,
            index: offset as u32,
            page_size: 20
        };

        let data = FrontendMetadata::request(&self.data.metadata, MetadataRequest::CurseforgeSearch(request), cx);

        let result: FrontendMetadataResult<CurseforgeSearchResult> = data.read(cx).result();
        match result {
            FrontendMetadataResult::Loading => {
                let subscription = cx.observe(&data, |page, data, cx| {
                    let result: FrontendMetadataResult<CurseforgeSearchResult> = data.read(cx).result();
                    match result {
                        FrontendMetadataResult::Loading => {
                            return;
                        },
                        FrontendMetadataResult::Loaded(result) => {
                            if !page.pending_reload {
                                page.apply_search_data(result);
                            }
                            page.loading = None;
                            cx.notify();
                        },
                        FrontendMetadataResult::Error(error, alive) => {
                            page.search_error = Some(error);
                            page.loading = None;

                            if let Some(alive) = alive {
                                page._meta_reload_task = cx.spawn(async move |page, cx| {
                                    alive.await_notification().await;
                                    let _ = page.update(cx, |page, cx| {
                                        page.load_more(cx);
                                        cx.notify();
                                    });
                                });
                            }

                            cx.notify();
                        },
                    }
                    if page.pending_reload {
                        page.reload(cx);
                    }
                });
                self.loading = Some(subscription);
            },
            FrontendMetadataResult::Loaded(result) => {
                self.apply_search_data(result);
            },
            FrontendMetadataResult::Error(error, alive) => {
                self.search_error = Some(error);
                self.loading = None;

                if let Some(alive) = alive {
                    self._meta_reload_task = cx.spawn(async move |page, cx| {
                        alive.await_notification().await;
                        let _ = page.update(cx, |page, cx| {
                            page.load_more(cx);
                            cx.notify();
                        });
                    });
                }
            },
        }
    }

    fn apply_search_data(&mut self, search_result: &CurseforgeSearchResult) {
        if self.pending_clear {
            self.pending_clear = false;
            self.hits.clear();
            self.total_hits = 1;
            self._delayed_clear_task = Task::ready(());
        }

        if self.hits.is_empty() && self.loading.is_some() {
            self.arrival = crate::component::motion::Arrival::now();
        }

        self.hits.extend(search_result.data.iter().map(|hit| {
            let mut hit = hit.clone();
            hit.summary = hit.summary.replace("\n", " ").into();
            hit
        }));
        self.total_hits = search_result.pagination.total_count;
    }

    /// The results, and one more place while there is something to load or an error to show.
    /// Before the first results, enough places to fill the page.
    fn item_count(&self) -> usize {
        if self.hits.is_empty() && self.total_hits > 0 && self.search_error.is_none() {
            return LOADING_CARDS;
        }
        let can_load_more = self.total_hits > self.hits.len() as u64;
        self.hits.len() + if can_load_more || self.search_error.is_some() { 1 } else { 0 }
    }

    fn render_rows(&mut self, rows: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let items = rows.start * 2..(rows.end * 2).min(self.item_count());
        card_rows(self.render_items(items, window, cx))
    }

    fn render_items(&mut self, visible_range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let mut should_load_more = false;
        let items = visible_range
            .map(|index| {
                let Some(hit) = self.hits.get(index) else {
                    if let Some(search_error) = self.search_error.clone() {
                        return div()
                            .pr_3()
                            .pt_3()
                            .child(ErrorAlert::new(t::instance::content::requesting_from_error("Curseforge").into(), search_error));
                    } else {
                        should_load_more = true;
                        return loading_card(index, cx);
                    }
                };


                let image = if let Some(logo) = &hit.logo && !logo.thumbnail_url.is_empty() {
                    gpui::img(SharedUri::from(logo.thumbnail_url.clone()))
                        .with_loading(|| Skeleton::new().rounded_lg().size_16().into_any_element())
                        .with_fallback(|| gpui::img(ImageSource::Resource(Resource::Embedded("images/default_mod.png".into()))).size_16().into_any_element())
                } else {
                    gpui::img(ImageSource::Resource(Resource::Embedded(
                        "images/default_mod.png".into(),
                    )))
                };

                let author = if hit.authors.len() == 1 {
                    let author = &*hit.authors[0].name;
                    t::instance::content::by(author)
                } else if hit.authors.is_empty() {
                    t::instance::content::by("Unknown")
                } else {
                    let mut authors_string = String::new();
                    for (i, author) in hit.authors.iter().enumerate() {
                        if i > 0 {
                            authors_string.push_str(", ");
                        }
                        authors_string.push_str(&author.name);
                    }
                    t::instance::content::by(&authors_string)
                };

                let name = SharedString::new(hit.name.clone());
                let description = SharedString::new(hit.summary.clone());

                let author = SharedString::from(author);

                let primary_action = self.get_primary_action(hit.id, cx);

                let action_variant = primary_action.button_variant();
                let install_button = Button::new(("install", index))
                    .label(primary_action.text())
                    .icon(primary_action.icon())
                    .with_variant(action_variant)
                    .on_click({
                        let data = self.data.clone();
                        let hit = hit.clone();
                        let install_for = self.install_for.clone();

                        move |_, window, cx| {
                            cx.stop_propagation();

                            if hit.class_id.is_some() && hit.class_id != Some(0) {
                                match primary_action {
                                    PrimaryAction::Install | PrimaryAction::Reinstall => {
                                        crate::modals::curseforge_install::open(
                                            hit.clone(),
                                            install_for,
                                            &data,
                                            window,
                                            cx
                                        );
                                    },
                                    PrimaryAction::InstallLatest => {
                                        let Some(install_for) = install_for else {
                                            crate::notifications::notify(window, NotificationType::Error, t::instance::unable_to_find(), cx);
                                            return;
                                        };

                                        let Some(entry) = data.instances.read(cx).entries.get(&install_for) else {
                                            crate::notifications::notify(window, NotificationType::Error, t::instance::unable_to_find(), cx);
                                            return;
                                        };

                                        let instance = entry.read(cx);
                                        let loader = instance.configuration.loader;
                                        let minecraft_version = instance.configuration.minecraft_version;

                                        let content_install = ContentInstall {
                                            target: InstallTarget::Instance(instance.id),
                                            loader,
                                            minecraft_version,
                                            files: [
                                                ContentInstallFile {
                                                    replace_old: None,
                                                    path: bridge::install::ContentInstallPath::automatic(),
                                                    download: ContentDownload::Curseforge {
                                                        project_id: hit.id,
                                                        install_dependencies: true,
                                                    },
                                                    content_source: ContentSource::CurseforgeProject {
                                                        project_id: hit.id
                                                    },
                                                    reason: ContentInstallReason::Standalone,
                                                }
                                            ].into(),
                                        };

                                        crate::root::start_install(content_install, &data.backend_handle, window, cx);
                                    },
                                    PrimaryAction::CheckForUpdates => {
                                        let modal_action = ModalAction::default();
                                        data.backend_handle.send(MessageToBackend::UpdateCheck {
                                            instance: install_for.unwrap(),
                                            modal_action: modal_action.clone()
                                        });
                                        crate::modals::generic::show_notification(window, cx,
                                            t::instance::content::update::check::error().into(), modal_action);
                                    },
                                    PrimaryAction::ErrorCheckingForUpdates => {},
                                    PrimaryAction::UpToDate => {},
                                    PrimaryAction::Update(ref ids) => {
                                        let modal_action = ModalAction::default();
                                        data.backend_handle.send(MessageToBackend::UpdateContent {
                                            instance: install_for.unwrap(),
                                            content_ids: ids.clone(),
                                            modal_action: modal_action.clone(),
                                        });
                                        crate::modals::generic::show_notification(window, cx,
                                            t::instance::content::update::error().into(), modal_action);
                                    },
                                }
                            } else {
                                crate::notifications::notify(window, NotificationType::Error, t::instance::content::install::unknown_type(), cx);
                            }
                        }
                    });

                let versions = hit.latest_files_indexes.iter().map(|file| file.game_version.as_str());
                let badges = if self.kind.has_loaders() {
                    let loaders = hit.latest_files_indexes.iter()
                        .filter_map(|file| file.mod_loader)
                        .map(CurseforgeModLoaderType::from_u32);
                    loader_badges(loaders, versions)
                } else {
                    let categories = hit.categories.iter()
                        .filter(|category| !category.is_class)
                        .filter_map(|category| self.kind.curseforge_badge(category.id, &category.name));
                    category_badges(categories, versions)
                };

                div().child(ProjectCard {
                    index,
                    image,
                    name,
                    author,
                    description,
                    downloads: format_downloads(hit.download_count),
                    badges,
                    action: install_button,
                    action_variant,
                    on_open: None,
                })
            })
            .collect();

        if should_load_more {
            self.load_more(cx);
        }

        items
    }

    pub fn get_primary_action(&self, project_id: u32, cx: &App) -> PrimaryAction {
        // Datapacks live in worlds, so installed ones are not tracked
        if self.kind == StoreKind::Datapack {
            return PrimaryAction::Install;
        }
        get_primary_action(project_id, self.can_install_latest, &self.all_installed_content_by_project, cx)
    }
}

#[derive(PartialEq, Eq)]
pub enum PrimaryAction {
    Install,
    Reinstall,
    InstallLatest,
    CheckForUpdates,
    ErrorCheckingForUpdates,
    UpToDate,
    Update(Vec<InstanceContentID>),
}

impl PrimaryAction {
    pub fn text(&self) -> SharedString {
        match self {
            PrimaryAction::Install => t::instance::content::install::label(),
            PrimaryAction::Reinstall => t::instance::content::install::reinstall(),
            PrimaryAction::InstallLatest => t::instance::content::install::latest(),
            PrimaryAction::CheckForUpdates => t::instance::content::update::check::label(true),
            PrimaryAction::ErrorCheckingForUpdates => t::common::error(),
            PrimaryAction::UpToDate => t::instance::content::update::check::up_to_date(),
            PrimaryAction::Update(..) => t::instance::content::update::label(),
        }.into()
    }

    pub fn icon(&self) -> UnluckyIcon {
        match self {
            PrimaryAction::Install => UnluckyIcon::Download,
            PrimaryAction::Reinstall => UnluckyIcon::Download,
            PrimaryAction::InstallLatest => UnluckyIcon::Download,
            PrimaryAction::CheckForUpdates => UnluckyIcon::RefreshCcw,
            PrimaryAction::ErrorCheckingForUpdates => UnluckyIcon::TriangleAlert,
            PrimaryAction::UpToDate => UnluckyIcon::Check,
            PrimaryAction::Update(..) => UnluckyIcon::Download,
        }
    }

    pub fn button_variant(&self) -> ButtonVariant {
        match self {
            PrimaryAction::Install => ButtonVariant::Primary,
            PrimaryAction::Reinstall => ButtonVariant::Primary,
            PrimaryAction::InstallLatest => ButtonVariant::Primary,
            PrimaryAction::CheckForUpdates => ButtonVariant::Warning,
            PrimaryAction::ErrorCheckingForUpdates => ButtonVariant::Danger,
            PrimaryAction::UpToDate => ButtonVariant::Secondary,
            PrimaryAction::Update(..) => ButtonVariant::Primary,
        }
    }
}

impl Render for CurseforgeSearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll_handle = self.scroll_handle.clone();
        let item_count = self.item_count();

        if let Some(content_states) = &self.content_states {
            content_states.observe_all();
        }

        let list = h_flex()
            .image_cache(self.image_cache.clone())
            .size_full()
            .overflow_y_hidden()
            .child(
                uniform_list("uniform-list", item_count.div_ceil(2), cx.processor(Self::render_rows))
                .size_full()
                .track_scroll(&scroll_handle),
            )
            .child(
                div()
                    .w_3()
                    .h_full()
                    .py_3()
                    .child(Scrollbar::vertical(&scroll_handle)),
            );

        let no_results = self.total_hits == 0 && self.hits.is_empty() && self.search_error.is_none();

        self.arrival.render(div().size_full(), window, cx).map(|this| {
            if no_results {
                this.pr_3().pt_3().child(
                    crate::component::empty_state::EmptyState::new(UnluckyIcon::Search, t::common::no_results())
                        .hint(t::empty::search_hint()),
                )
            } else {
                this.child(list)
            }
        })
    }
}
