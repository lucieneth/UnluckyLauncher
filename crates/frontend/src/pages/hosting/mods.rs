//! The mods or plugins of a server. Looks and works like the content of an instance.

use std::{path::{Path, PathBuf}, sync::Arc, time::Duration};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Icon, IndexPath, Selectable, Sizable, WindowExt, button::{ButtonVariant, ButtonVariants}, 
    h_flex, input::{InputEvent, InputState}, list::{ListDelegate, ListState}, notification::NotificationType, skeleton::Skeleton,
    tooltip::Tooltip, v_flex,
};
use schema::hosting::{
    HostingError, HostingMethod, InstallModItem, InstallModsBody, JobStarted, JobStatus, ModHit, ModKind, ModList, ModPlan, ModSearch,
    ModSource, ServerMod, Software, SwitchModBody, UpdateModsBody,
};
use schema::unlucky_plugins::UnluckyPlugin;

use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox, Input, Switch};
use crate::{
    component::{
        card_row::{CardRow, card_list, row_delete_button},
        empty_state::EmptyState,
        error_alert::ErrorAlert,
        fluid_menu::{Align, FluidPopover, MenuRow, Placement, menu_rows},
    },
    entity::{DataEntities, hosting::{self, HostingNews, HostingView, Nothing, encode, json, show_error}},
    icon::UnluckyIcon,
    interface_config::HEADING_FONT,
    notifications::notify,
    pages::{
        hosting::{Tone, confirm, form_footer, format_time, notice, shared, software_line},
        instance::content_subpage::UpdateSummary,
        store_page::{ProjectCard, card_rows, loading_card},
    },
};

const SEARCH_DELAY: Duration = Duration::from_millis(300);
const FABRIC_API_PROJECT_ID: &str = "P7dR8mSH";
/// Page of the add menu
const PLUGINS_PAGE: usize = 1;
const DEFAULT_ICON: &str = "images/default_mod.png";

pub(super) fn remote_icon(url: Option<&Arc<str>>, size: Pixels) -> Img {
    let fallback = || gpui::img(ImageSource::Resource(Resource::Embedded(DEFAULT_ICON.into())));
    match url {
        Some(url) => gpui::img(SharedUri::from(url.to_string()))
            .with_loading(move || Skeleton::new().rounded_lg().size(size).into_any_element())
            .with_fallback(move || fallback().size(size).into_any_element()),
        None => fallback(),
    }
}

pub fn source_name(source: ModSource) -> &'static str {
    match source {
        ModSource::Modrinth => t::modrinth::name(),
        ModSource::Hangar => "Hangar",
        _ => t::instance::content::status::manual(),
    }
}

/// The catalogue, open in place of the list
struct Catalog {
    source: ModSource,
    search: Entity<InputState>,
    hits: Vec<ModHit>,
    total: u32,
    loading: bool,
    problem: Option<SharedString>,
    /// Only the answer to the newest question counts
    asked: usize,
    /// The project that is being planned or installed
    installing: Option<Arc<str>>,
    delay: Task<()>,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

pub struct ModsTab {
    data: DataEntities,
    id: Arc<str>,
    mods: Option<ModList>,
    problem: Option<SharedString>,
    checking: bool,
    uploading: Option<SharedString>,
    list: Entity<ListState<ModsDelegate>>,
    catalog: Option<Catalog>,
    _subscriptions: [Subscription; 2],
}

impl HostingView for ModsTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl ModsTab {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let delegate = ModsDelegate { page: cx.weak_entity(), all: Vec::new(), shown: Vec::new(), query: String::new(), busy: false, loaded: false };
        let list = cx.new(|cx| ListState::new(delegate, window, cx).selectable(false).searchable(true));
        let _subscriptions = [
            cx.observe_in(&data.hosting, window, |page, _, _, cx| page.refresh_rows(cx)),
            cx.subscribe_in(&data.hosting, window, |page, _, news, window, cx| {
                if let HostingNews::JobEnded(job) = news && job.server_id.as_ref() == Some(&page.id) {
                    if let Some(catalog) = &mut page.catalog && catalog.installing.take().is_some() && job.status == JobStatus::Done {
                        page.search(false, window, cx);
                    }
                    page.load(window, cx);
                }
            }),
        ];
        let page = Self { data: data.clone(), id, mods: None, problem: None, checking: false, uploading: None, list, catalog: None, _subscriptions };
        page.load(window, cx);
        page
    }

    fn load(&self, window: &Window, cx: &mut Context<Self>) {
        self.get::<ModList>("/mods", window, cx, |page, mods, _, cx| page.show(mods, cx));
    }

    fn show(&mut self, mods: Result<ModList, HostingError>, cx: &mut Context<Self>) {
        match mods {
            Ok(mods) => {
                self.mods = Some(mods);
                self.problem = None;
            },
            Err(error) => self.problem = Some(shared(&error.message)),
        }
        self.refresh_rows(cx);
    }

    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        let busy = self.is_busy(cx);
        let mods = self.mods.as_ref().map(|mods| mods.items.clone());
        self.list.update(cx, |list, cx| {
            let delegate = list.delegate_mut();
            delegate.busy = busy;
            if let Some(mods) = mods {
                delegate.loaded = true;
                delegate.all = mods;
                delegate.filter();
            }
            cx.notify();
        });
        cx.notify();
    }

    fn is_busy(&self, cx: &App) -> bool {
        self.uploading.is_some() || self.data.hosting.read(cx).server(&self.id).is_some_and(|server| server.job.is_some())
    }

    fn is_plugins(&self) -> bool {
        self.mods.as_ref().is_some_and(|mods| mods.kind == ModKind::Plugins)
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = true;
        cx.notify();
        self.ask::<ModList>(HostingMethod::Post, "/mods/check", json(&Nothing {}), window, cx, |page, mods, window, cx| {
            page.checking = false;
            match mods {
                Ok(mods) => page.show(Ok(mods), cx),
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    fn update(&mut self, files: Option<Vec<Arc<str>>>, window: &mut Window, cx: &mut Context<Self>) {
        self.change(HostingMethod::Post, "/mods/update", &UpdateModsBody { files }, window, cx, |_, _, _, _| {});
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change(HostingMethod::Post, "/mods/undo", &Nothing {}, window, cx, |page, _, window, cx| page.load(window, cx));
    }

    fn switch(&mut self, file: Arc<str>, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.change(HostingMethod::Patch, "/mods", &SwitchModBody { file, enabled }, window, cx, |page, _, window, cx| page.load(window, cx));
    }

    fn delete(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let path = format!("/mods?file={}", encode(file));
        self.ask::<serde::de::IgnoredAny>(HostingMethod::Delete, &path, None, window, cx, |page, answer, window, cx| {
            if let Err(error) = answer {
                show_error(&error, window, cx);
            }
            page.load(window, cx);
        });
    }

    fn ask_delete(&self, item: &ServerMod, window: &mut Window, cx: &mut Context<Self>) {
        let mut text = t::hosting::mods::delete_text(&item.file);
        if !self.is_plugins() {
            text = format!("{text} {}", t::hosting::mods::delete_world());
        }
        let (page, file) = (cx.entity(), item.file.clone());
        confirm(t::hosting::mods::delete_title(&item.name), text, t::instance::content::delete(), true, window, cx, move |window, cx| {
            page.update(cx, |page, cx| page.delete(&file, window, cx));
        });
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: true, prompt: Some(t::hosting::mods::upload().into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            _ = page.update_in(cx, |page, window, cx| page.upload(paths, false, window, cx));
        }).detach();
    }

    fn upload(&mut self, paths: Vec<PathBuf>, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        let is_jar = |path: &PathBuf| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("jar"));
        let paths: Vec<PathBuf> = paths.into_iter().filter(is_jar).collect();
        if paths.is_empty() {
            notify(window, NotificationType::Error, t::hosting::mods::only_jar(), cx);
            return;
        }
        if self.is_busy(cx) {
            return;
        }
        let (backend, server) = (self.backend(), self.id.clone());
        self.uploading = Some(SharedString::default());
        self.refresh_rows(cx);
        cx.spawn_in(window, async move |page, cx| {
            let (mut taken, mut done, mut problem) = (Vec::new(), 0, None);
            for path in paths {
                let name = file_name(&path);
                let shown = SharedString::from(name.clone());
                _ = page.update(cx, |page, cx| {
                    page.uploading = Some(shown);
                    cx.notify();
                });
                let target = format!("/servers/{server}/mods/upload?name={}&overwrite={overwrite}", encode(&name));
                match hosting::upload(backend.clone(), HostingMethod::Post, target, path.clone()).await {
                    Ok(()) => done += 1,
                    Err(error) if error.is("file-exists") => taken.push(path),
                    Err(error) => {
                        problem = Some(error);
                        break;
                    },
                }
            }
            _ = page.update_in(cx, |page, window, cx| {
                page.uploading = None;
                page.load(window, cx);
                if let Some(problem) = problem {
                    show_error(&problem, window, cx);
                }
                if done > 0 {
                    notify(window, NotificationType::Success, t::hosting::mods::uploaded(done), cx);
                }
                if !taken.is_empty() {
                    page.ask_replace(taken, window, cx);
                }
                page.refresh_rows(cx);
            });
        }).detach();
    }

    fn ask_replace(&self, taken: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let names = taken.iter().map(|path| file_name(path)).collect::<Vec<_>>().join(", ");
        let page = cx.entity();
        confirm(t::hosting::mods::replace_title(), t::hosting::mods::replace_text(&names), t::hosting::mods::replace(), false, window, cx, move |window, cx| {
            page.update(cx, |page, cx| page.upload(taken.clone(), true, window, cx));
        });
    }

    // Our own plugins

    /// The Minecraft version of the server, if our plugins can run there
    fn plugins_version(&self, cx: &App) -> Option<Arc<str>> {
        let server = self.data.hosting.read(cx).server(&self.id)?;
        (server.software == Software::Fabric).then(|| server.mc_version.clone()).flatten()
    }

    fn plugin_files(&self, plugin: UnluckyPlugin) -> Vec<Arc<str>> {
        self.mods.iter().flat_map(|mods| &mods.items).filter(|item| plugin.is_file(&item.file)).map(|item| item.file.clone()).collect()
    }

    fn ask_plugin(&mut self, plugin: UnluckyPlugin, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.plugin_files(plugin);
        if files.is_empty() {
            self.add_plugin(plugin, false, window, cx);
            return;
        }
        let page = cx.entity();
        confirm(t::hosting::mods::replace_title(), t::hosting::mods::replace_text(&files.join(", ")), t::hosting::mods::replace(), false, window, cx, move |window, cx| {
            page.update(cx, |page, cx| page.add_plugin(plugin, true, window, cx));
        });
    }

    fn add_plugin(&mut self, plugin: UnluckyPlugin, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(version) = self.plugins_version(cx) else { return };
        if self.is_busy(cx) {
            return;
        }
        // Two files of one plugin would keep the server from starting
        let name = plugin.file_name(&version);
        let mut old = self.plugin_files(plugin);
        old.retain(|file| file.strip_suffix(".disabled").unwrap_or(file) != name);
        if !replace {
            old.clear();
        }
        let (backend, server) = (self.backend(), self.id.clone());
        self.uploading = Some(plugin_name(plugin).into());
        self.refresh_rows(cx);
        cx.spawn_in(window, async move |page, cx| {
            let mut result = hosting::add_plugin(backend.clone(), server.clone(), plugin, version.clone(), replace).await;
            if result.is_ok() {
                for file in old {
                    let path = format!("/servers/{server}/mods?file={}", encode(&file));
                    if let Err(error) = hosting::call_raw(backend.clone(), HostingMethod::Delete, path, None).await {
                        result = Err(error);
                        break;
                    }
                }
            }
            _ = page.update_in(cx, |page, window, cx| {
                page.uploading = None;
                page.load(window, cx);
                match result {
                    Ok(()) => {
                        notify(window, NotificationType::Success, t::hosting::mods::plugin_added(&plugin_name(plugin)), cx);
                        if plugin.needs_fabric_api() {
                            page.add_fabric_api(window, cx);
                        }
                    },
                    Err(error) if error.is(HostingError::NO_PLUGIN) => {
                        notify(window, NotificationType::Error, t::hosting::mods::no_plugin_version(&plugin_name(plugin), &version), cx);
                    },
                    Err(error) => show_error(&error, window, cx),
                }
                page.refresh_rows(cx);
            });
        }).detach();
    }

    fn add_fabric_api(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_it = self.mods.iter().flat_map(|mods| &mods.items)
            .any(|item| item.project_id.as_deref() == Some(FABRIC_API_PROJECT_ID) || item.file.starts_with("fabric-api"));
        if has_it {
            return;
        }
        let path = format!("/mods/plan?source={}&projectId={FABRIC_API_PROJECT_ID}", source_key(ModSource::Modrinth));
        self.get::<ModPlan>(&path, window, cx, |page, plan, window, cx| match plan {
            Ok(plan) => page.install(ModSource::Modrinth, plan.install_items(), window, cx),
            Err(error) => show_error(&error, window, cx),
        });
    }

    // Adding from a catalogue

    fn open_catalog(&mut self, source: ModSource, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t::common::search()));
        let _subscription = cx.subscribe_in(&search, window, |page, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) && let Some(catalog) = &mut page.catalog {
                catalog.delay = cx.spawn_in(window, async move |page, cx| {
                    cx.background_executor().timer(SEARCH_DELAY).await;
                    _ = page.update_in(cx, |page, window, cx| page.search(false, window, cx));
                });
            }
        });
        search.update(cx, |search, cx| search.focus(window, cx));
        self.catalog = Some(Catalog {
            source, search, hits: Vec::new(), total: 0, loading: false, problem: None, asked: 0, installing: None, delay: Task::ready(()),
            scroll: ScrollHandle::new(), _subscription,
        });
        self.search(false, window, cx);
    }

    fn search(&mut self, more: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(catalog) = &mut self.catalog else { return };
        catalog.asked += 1;
        catalog.loading = true;
        let asked = catalog.asked;
        let offset = if more { catalog.hits.len() } else { 0 };
        let query = catalog.search.read(cx).value().trim().to_string();
        let path = format!("/mods/search?source={}&query={}&offset={offset}", source_key(catalog.source), encode(&query));
        cx.notify();
        self.get::<ModSearch>(&path, window, cx, move |page, found, _, _| {
            let Some(catalog) = page.catalog.as_mut().filter(|catalog| catalog.asked == asked) else { return };
            catalog.loading = false;
            catalog.problem = None;
            match found {
                Ok(found) => {
                    if !more {
                        catalog.hits.clear();
                        catalog.scroll.set_offset(Point::default());
                    }
                    catalog.total = found.total;
                    catalog.hits.extend(found.hits);
                },
                Err(error) => catalog.problem = Some(shared(&error.message)),
            }
        });
    }

    fn plan(&mut self, project: Arc<str>, title: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(catalog) = &mut self.catalog else { return };
        catalog.installing = Some(project.clone());
        cx.notify();
        let source = catalog.source;
        let path = format!("/mods/plan?source={}&projectId={}", source_key(source), encode(&project));
        self.get::<ModPlan>(&path, window, cx, move |page, plan, window, cx| match plan {
            Ok(plan) => {
                let simple = plan.missing.is_empty() && matches!(plan.items.as_slice(), [only] if &*only.channel == "release");
                if simple {
                    page.install(source, plan.install_items(), window, cx);
                } else {
                    page.set_installing(None);
                    page.ask_install(source, project, title, plan, window, cx);
                }
            },
            Err(error) => {
                page.set_installing(None);
                show_error(&error, window, cx);
            },
        });
    }

    fn set_installing(&mut self, project: Option<Arc<str>>) {
        if let Some(catalog) = &mut self.catalog {
            catalog.installing = project;
        }
    }

    fn install(&mut self, source: ModSource, items: Vec<InstallModItem>, window: &mut Window, cx: &mut Context<Self>) {
        self.set_installing(items.first().map(|item| item.project_id.clone()));
        cx.notify();
        self.ask::<JobStarted>(HostingMethod::Post, "/mods/install", json(&InstallModsBody { source, items }), window, cx, |page, answer, window, cx| {
            if let Err(error) = answer {
                page.set_installing(None);
                show_error(&error, window, cx);
            }
        });
    }

    /// The mod needs others, or it isn't finished
    fn ask_install(&self, source: ModSource, project: Arc<str>, title: Arc<str>, plan: ModPlan, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|_| InstallForm { skipped: Vec::new(), project, plan });
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, chosen) = (page.clone(), form.clone());
            dialog.title(t::hosting::mods::install_title(&title))
                .child(form.clone())
                .footer(form_footer(t::hosting::mods::install(), true, move |window, cx| {
                    let items = chosen.read(cx).items();
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| page.install(source, items, window, cx));
                }))
        });
    }

    fn render_catalog(&self, catalog: &Catalog, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let busy = self.is_busy(cx) || catalog.installing.is_some();
        let sources = self.mods.as_ref().map(|mods| mods.sources.clone()).unwrap_or_default();
        let works_with = self.data.hosting.read(cx).server(&self.id).map(|server| t::hosting::mods::works_with(&software_line(server)));

        let header = h_flex().gap_2().mb_4()
            .child(Button::new("catalog-back").ghost().icon(UnluckyIcon::ArrowLeft).tooltip(t::hosting::mods::back())
                .on_click(cx.listener(|page, _, _, cx| {
                    page.catalog = None;
                    cx.notify();
                })))
            .child(div().flex_1().min_w_0().child(Input::new(&catalog.search).prefix(Icon::new(UnluckyIcon::Search).small()).cleanable(true)))
            .when(sources.len() > 1, |this| this.children(sources.iter().map(|&source| Button::new(source_key(source))
                .label(source_name(source)).selected(source == catalog.source)
                .on_click(cx.listener(move |page, _, window, cx| {
                    if let Some(catalog) = &mut page.catalog {
                        catalog.source = source;
                        catalog.hits.clear();
                    }
                    page.search(false, window, cx);
                })))));

        let cards: Vec<Div> = if catalog.hits.is_empty() && catalog.loading {
            (0..8).map(|index| loading_card(index, cx)).collect()
        } else {
            catalog.hits.iter().enumerate().map(|(index, hit)| {
                let (project, title) = (hit.project_id.clone(), hit.title.clone());
                let working = catalog.installing.as_ref() == Some(&hit.project_id);
                let action = Button::new(("install", index))
                    .icon(if hit.installed { UnluckyIcon::Check } else { UnluckyIcon::Download })
                    .label(if hit.installed { t::hosting::mods::installed() } else { t::hosting::mods::install() })
                    .loading(working)
                    .when(!busy && !hit.installed, |button| button
                        .on_click(cx.listener(move |page, _, window, cx| page.plan(project.clone(), title.clone(), window, cx))));
                let page_url = hit.page_url.clone();
                div().pr_3().pt_3().child(ProjectCard {
                    index,
                    image: remote_icon(hit.icon_url.as_ref(), px(64.)),
                    name: shared(&hit.title),
                    author: t::instance::content::by(&hit.author).into(),
                    description: if hit.description.is_empty() { t::instance::content::no_description().into() } else { shared(&hit.description) },
                    downloads: crate::format_downloads(hit.downloads),
                    badges: Vec::new(),
                    action,
                    action_variant: if hit.installed { ButtonVariant::Secondary } else { ButtonVariant::Primary },
                    on_open: Some(Box::new(move |_, cx| cx.open_url(&page_url))),
                })
            }).collect()
        };
        let nothing = cards.is_empty() && catalog.problem.is_none();
        let more = catalog.hits.len() < catalog.total as usize && !catalog.hits.is_empty();

        v_flex().px_6().pt_5().size_full()
            .child(header)
            .children(works_with.map(|text| div().text_sm().text_color(theme.muted_foreground).child(text)))
            .child(div().id("server-catalog").flex_1().min_h_0().w_full().overflow_y_scroll().track_scroll(&catalog.scroll)
                .children(catalog.problem.clone().map(|problem| div().pt_3().child(ErrorAlert::new(t::hosting::mods::search_failed().into(), problem))))
                .when(nothing, |this| this.child(div().pt_12().flex().justify_center()
                    .child(EmptyState::new(UnluckyIcon::Search, t::hosting::mods::nothing_found()))))
                .children(card_rows(cards))
                .when(more, |this| this.child(h_flex().justify_center().py_4()
                    .child(Button::new("more").label(t::hosting::mods::more()).loading(catalog.loading)
                        .on_click(cx.listener(|page, _, window, cx| page.search(true, window, cx))))))
                .child(div().h_4()))
    }

}

struct InstallForm {
    skipped: Vec<Arc<str>>,
    project: Arc<str>,
    plan: ModPlan,
}

impl InstallForm {
    fn items(&self) -> Vec<InstallModItem> {
        self.plan.items.iter()
            .filter(|item| !self.skipped.contains(&item.project_id))
            .map(|item| InstallModItem { project_id: item.project_id.clone(), version_id: item.version_id.clone() })
            .collect()
    }
}

impl Render for InstallForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (main, others): (Vec<_>, Vec<_>) = self.plan.items.iter().partition(|item| item.project_id == self.project);
        v_flex().gap_3().text_sm()
            .children(main.first().map(|item| div().text_color(theme.muted_foreground).child(t::hosting::mods::version(&item.version))))
            .children(main.first().filter(|item| &*item.channel != "release")
                .map(|item| notice(Tone::Warning, t::hosting::mods::not_release(&item.channel), theme)))
            .when(!others.is_empty(), |this| this.child(div().child(t::hosting::mods::needs())))
            .children(others.into_iter().enumerate().map(|(index, item)| {
                let project = item.project_id.clone();
                Checkbox::new(("dependency", index)).checked(!self.skipped.contains(&project)).label(format!("{} {}", item.title, item.version))
                    .on_click(cx.listener(move |form, checked: &bool, _, cx| {
                        form.skipped.retain(|skipped| skipped != &project);
                        if !checked {
                            form.skipped.push(project.clone());
                        }
                        cx.notify();
                    }))
            }))
            .when(!self.plan.missing.is_empty(), |this| {
                let missing = self.plan.missing.iter().map(|name| name.to_string()).collect::<Vec<_>>().join(", ");
                this.child(notice(Tone::Warning, t::hosting::mods::missing(&missing), theme))
            })
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn plugin_name(plugin: UnluckyPlugin) -> String {
    format!("Unlucky {}", plugin.name())
}

fn source_key(source: ModSource) -> &'static str {
    match source {
        ModSource::Hangar => "hangar",
        ModSource::Manual => "manual",
        _ => "modrinth",
    }
}

impl Render for ModsTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(catalog) = &self.catalog {
            return self.render_catalog(catalog, cx).into_any_element();
        }
        let theme = cx.theme();
        let Some(mods) = &self.mods else {
            return v_flex().px_6().pt_5().size_full()
                .map(|this| match &self.problem {
                    Some(problem) => this.child(ErrorAlert::new(t::hosting::mods::load_failed().into(), problem.clone())),
                    None => this.child(crate::component::skeleton::rows(8, cx)),
                }).into_any_element();
        };
        let busy = self.is_busy(cx);
        let mut summary = UpdateSummary::default();
        for item in &mods.items {
            match item {
                item if item.update.is_some() => summary.updates += 1,
                item if item.source == ModSource::Manual => {},
                _ if mods.checked_at.is_none() => summary.unchecked += 1,
                _ => summary.up_to_date += 1,
            }
        }
        let source = mods.sources.first().copied();
        let this = cx.entity();
        let sources = mods.sources.clone();
        let has_plugins = self.plugins_version(cx).is_some();
        let present = UnluckyPlugin::ALL.map(|plugin| !self.plugin_files(plugin).is_empty());
        let menu = FluidPopover::new("server-add", Placement::new(Align::End),
            |menu, _, _| Button::new("server-add-more").primary().icon(UnluckyIcon::ChevronDown).on_click(menu.on_click()),
            move |menu, window, cx| {
                if has_plugins && menu.page() == PLUGINS_PAGE {
                    let mut rows = vec![MenuRow::submenu(t::hosting::mods::unlucky_plugins(), 0)];
                    rows.extend(UnluckyPlugin::ALL.into_iter().zip(present).map(|(plugin, present)| {
                        MenuRow::new(plugin_name(plugin), window.listener_for(&this, move |page: &mut Self, _: &ClickEvent, window, cx| page.ask_plugin(plugin, window, cx)))
                            .checked(present)
                    }));
                    return menu_rows(menu, rows, cx);
                }
                let mut rows: Vec<MenuRow> = sources.iter().map(|&source| {
                    let label = if source == ModSource::Modrinth { t::instance::content::install::from_modrinth() } else { source_name(source) };
                    MenuRow::new(label, window.listener_for(&this, move |page: &mut Self, _: &ClickEvent, window, cx| page.open_catalog(source, window, cx)))
                }).collect();
                rows.push(MenuRow::new(t::instance::content::install::from_file(),
                    window.listener_for(&this, |page: &mut Self, _: &ClickEvent, window, cx| page.pick_files(window, cx))));
                if has_plugins {
                    rows.push(MenuRow::submenu(t::hosting::mods::add_unlucky_plugins(), PLUGINS_PAGE));
                }
                menu_rows(menu, rows, cx)
            });

        let header = h_flex().gap_2().mb_4()
            .child(div().font_family(HEADING_FONT).font_weight(FontWeight::BOLD).text_lg()
                .child(if mods.kind == ModKind::Plugins { t::hosting::mods::plugins() } else { t::instance::content::mods() }))
            .child(div().w_1())
            .child(summary.render(window.viewport_size().width < px(1360.), theme))
            .child(div().flex_1())
            .child(Button::new("check").icon(UnluckyIcon::RefreshCcw).label(t::instance::content::status::check()).loading(self.checking)
                .tooltip(match mods.checked_at {
                    Some(at) => t::hosting::mods::checked(&format_time(at)),
                    None => t::hosting::mods::never_checked().to_string(),
                })
                .on_click(cx.listener(|page, _, window, cx| page.check(window, cx))))
            .when(summary.updates > 0, |this| this.child(Button::new("update-all").icon(UnluckyIcon::Download)
                .label(t::instance::content::status::update_all(summary.updates)).loading(busy)
                .on_click(cx.listener(|page, _, window, cx| page.update(None, window, cx)))))
            .child(h_flex().gap_1()
                .child(Button::new("server-add-main").primary().icon(UnluckyIcon::Plus).label(t::hosting::mods::add())
                    .on_click(cx.listener(move |page, _, window, cx| match source {
                        Some(source) => page.open_catalog(source, window, cx),
                        None => page.pick_files(window, cx),
                    })))
                .child(menu));

        let is_empty = mods.items.is_empty();
        let content = div().id("server-content-area").relative().flex_1().min_h_0().w_full().rounded(theme.radius_lg)
            .drag_over(|style, _: &ExternalPaths, _, cx| style.bg(cx.theme().accent))
            .on_drop(cx.listener(|page, paths: &ExternalPaths, window, cx| page.upload(paths.paths().to_vec(), false, window, cx)))
            .map(|this| if is_empty {
                this.flex().items_center().justify_center().child(EmptyState::new(UnluckyIcon::PackageOpen,
                    if mods.kind == ModKind::Plugins { t::hosting::mods::no_plugins() } else { t::empty::mods() })
                    .hint(t::hosting::mods::empty_hint())
                    .action(Button::new("empty-add").primary().label(t::hosting::mods::add()).on_click(cx.listener(move |page, _, window, cx| match source {
                        Some(source) => page.open_catalog(source, window, cx),
                        None => page.pick_files(window, cx),
                    }))))
            } else {
                this.child(card_list(&self.list, cx))
            });

        v_flex().px_6().pt_5().size_full()
            .child(header)
            .child(v_flex().gap_3().flex_none()
                .children(mods.problem.as_ref().map(|problem| notice(Tone::Warning, shared(problem), theme)))
                .children(mods.undo.as_ref().map(|undo| notice(Tone::Info, t::hosting::mods::updated(undo.count as usize, &format_time(undo.at)), theme)
                    .child(Button::new("undo").small().label(t::hosting::mods::undo()).loading(busy)
                        .on_click(cx.listener(|page, _, window, cx| page.undo(window, cx))))))
                .children(self.uploading.as_ref().map(|name| notice(Tone::Info, t::hosting::mods::uploading(name), theme))))
            .child(content)
            .into_any_element()
    }
}

pub struct ModsDelegate {
    page: WeakEntity<ModsTab>,
    all: Vec<ServerMod>,
    /// Indexes into `all`
    shown: Vec<usize>,
    query: String,
    busy: bool,
    loaded: bool,
}

impl ModsDelegate {
    fn filter(&mut self) {
        let query = &self.query;
        self.shown = (0..self.all.len())
            .filter(|&index| {
                let item = &self.all[index];
                query.is_empty() || item.name.to_lowercase().contains(query) || item.file.to_lowercase().contains(query)
            })
            .collect();
    }
}

impl ListDelegate for ModsDelegate {
    type Item = CardRow;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn loading(&self, _: &App) -> bool {
        !self.loaded
    }

    fn set_selected_index(&mut self, _: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {}

    fn perform_search(&mut self, query: &str, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Task<()> {
        self.query = query.trim().to_lowercase();
        self.filter();
        cx.notify();
        Task::ready(())
    }

    fn render_item(&mut self, ix: IndexPath, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<Self::Item> {
        let index = *self.shown.get(ix.row)?;
        let item = self.all[index].clone();
        let theme = cx.theme();
        let (muted, busy) = (theme.muted_foreground, self.busy);
        let on_page = |run: fn(&mut ModsTab, &ServerMod, &mut Window, &mut Context<ModsTab>)| {
            let (page, item) = (self.page.clone(), item.clone());
            move |window: &mut Window, cx: &mut App| {
                _ = page.update(cx, |page, cx| run(page, &item, window, cx));
            }
        };

        let toggle = on_page(|page, item, window, cx| page.switch(item.file.clone(), !item.enabled, window, cx));
        let update = on_page(|page, item, window, cx| page.update(Some(vec![item.file.clone()]), window, cx));
        let delete = on_page(|page, item, window, cx| page.ask_delete(item, window, cx));

        let status = |icon: UnluckyIcon, color: Hsla, label: &'static str| Button::new(("status", index)).small().ghost()
            .icon(Icon::new(icon).text_color(color)).label(label);
        let status = if let Some(version) = &item.update {
            Button::new(("update", index)).small().primary().icon(UnluckyIcon::Download).label(t::instance::content::status::update())
                .tooltip(t::hosting::mods::update_to(version)).loading(busy).on_click(move |_, window, cx| update(window, cx))
        } else if item.source == ModSource::Manual {
            status(UnluckyIcon::FileQuestionMark, muted, t::instance::content::status::manual()).tooltip(t::hosting::mods::manual_hint())
        } else if self.page.upgrade().is_some_and(|page| page.read(cx).mods.as_ref().is_some_and(|mods| mods.checked_at.is_none())) {
            status(UnluckyIcon::RefreshCcw, muted, t::instance::content::status::unchecked())
        } else {
            status(UnluckyIcon::CircleCheck, theme.success, t::instance::content::status::up_to_date())
        };

        let page_url = item.page_url.clone();
        let title = h_flex().gap_2().min_w_0()
            .child(div().id(("title", index)).min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(shared(&item.name))
                .when_some(page_url, |this, url| this.cursor_pointer().hover(|style| style.underline()).on_press(move |_, _, cx| cx.open_url(&url))))
            .children(item.version.as_ref().map(|version| div().flex_none().max_w(px(180.)).truncate().px_1p5().rounded(theme.radius)
                .text_xs().text_color(muted).bg(theme.foreground.opacity(0.07)).child(shared(version))))
            .when(item.side.as_deref() == Some("client_only"), |this| this.child(div().id(("client", index)).flex_none()
                .child(Icon::new(UnluckyIcon::TriangleAlert).small().text_color(theme.warning))
                .tooltip(|window, cx| Tooltip::new(t::hosting::mods::client_only()).build(window, cx))));
        let detail = format!("{} · {}", source_name(item.source), item.file);

        Some(CardRow::new(("server-mod", index)).dense()
            .child(div().px_2().child(Switch::new(("toggle", index)).checked(item.enabled).on_click(move |_, window, cx| toggle(window, cx))))
            .child(remote_icon(item.icon_url.as_ref(), px(36.)).size(px(36.)).flex_none().rounded(px(8.)).grayscale(!item.enabled))
            .child(v_flex().flex_1().min_w_0().when(!item.enabled, |this| this.opacity(0.55))
                .child(title)
                .child(div().text_sm().text_color(muted).truncate().child(detail)))
            .child(h_flex().flex_none().w(px(150.)).justify_start().child(status))
            .child(row_delete_button(("delete", index), cx).on_click(move |_, window, cx| delete(window, cx))))
    }
}
