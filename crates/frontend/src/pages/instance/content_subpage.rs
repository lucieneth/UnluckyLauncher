use std::{path::{Path, PathBuf}, sync::Arc};

use bridge::{
    handle::BackendHandle, install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget}, instance::{ContentFolder, ContentUpdateStatus, InstanceContentSummary, InstanceID}, safe_path::SafePath
};
use gpui::{prelude::*, *};
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Switch};
use crate::component::select::{Select, SelectEvent, SelectState};
use gpui_component::{
    ActiveTheme as _, Icon, IndexPath, Sizable, Theme, button::ButtonVariants, h_flex, input::SelectAll, list::ListState, notification::NotificationType, v_flex
};
use parking_lot::Mutex;
use rustc_hash::FxHashSet;
use schema::{content::{ContentInstallReason, ContentSource}, loader::Loader, unlucky_client::UnluckyMod};
use ustr::Ustr;

use crate::icon::UnluckyIcon;
use crate::{component::{card_row::card_list, fluid_menu::{Align, FluidPopover, MenuRow, Placement, menu_rows}, content_list::ContentListDelegate, named_dropdown::{NamedDropdown, NamedDropdownItem}}, entity::{DataEntities, instance::{ContentStates, InstanceEntry}}, interface_config::{InstanceContentSortKey, InterfaceConfig, PreferredAddContentSource}, pages::store_page::StoreKind, root, ui::PageType};

pub struct InstanceContentSubpage {
    content_type: ContentType,
    instance: InstanceID,
    instance_loader: Loader,
    instance_version: Ustr,
    instance_name: SharedString,
    backend_handle: BackendHandle,
    content_states: ContentStates,
    content_list: Entity<ListState<ContentListDelegate>>,
    updating: Arc<Mutex<FxHashSet<u64>>>,
    content: Entity<Option<Arc<[InstanceContentSummary]>>>,
    sort_dropdown: Entity<SelectState<NamedDropdown<InstanceContentSortKey>>>,

    update_summary: UpdateSummary,

    _add_from_file_task: Option<Task<()>>,
}

#[derive(Clone, Copy)]
pub enum ContentType {
    Mods,
    ResourcePacks,
    Shaders,
}

impl ContentType {
    fn content_folder(self) -> ContentFolder {
        match self {
            ContentType::Mods => ContentFolder::Mods,
            ContentType::ResourcePacks => ContentFolder::ResourcePacks,
            ContentType::Shaders => ContentFolder::Shaders,
        }
    }

    fn title(self) -> &'static str {
        match self {
            ContentType::Mods => t::instance::content::mods(),
            ContentType::ResourcePacks => t::instance::content::resourcepacks(),
            ContentType::Shaders => t::instance::content::shaders(),
        }
    }

    fn install_select(self) -> &'static str {
        match self {
            ContentType::Mods => t::instance::content::install::select_mods(),
            ContentType::ResourcePacks => t::instance::content::install::select_resourcepacks(),
            ContentType::Shaders => t::instance::content::install::select_shaders(),
        }
    }

    fn store_kind(self) -> StoreKind {
        match self {
            ContentType::Mods => StoreKind::Mod,
            ContentType::ResourcePacks => StoreKind::Resourcepack,
            ContentType::Shaders => StoreKind::Shader,
        }
    }

    fn valid_sort_modes(self) -> &'static [InstanceContentSortKey] {
        match self {
            ContentType::Mods => &[
                InstanceContentSortKey::Name,
                InstanceContentSortKey::ModId,
                InstanceContentSortKey::Filename,
                InstanceContentSortKey::ModifiedTime,
                InstanceContentSortKey::FileSize,
            ],
            ContentType::ResourcePacks | ContentType::Shaders => &[
                InstanceContentSortKey::Filename,
                InstanceContentSortKey::ModifiedTime,
                InstanceContentSortKey::FileSize,
            ],
        }
    }

    fn sort_key(self, config: &InterfaceConfig) -> InstanceContentSortKey {
        match self {
            ContentType::Mods => config.instance_mods_sort_key,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_key,
            ContentType::Shaders => config.instance_shaders_sort_key,
        }
    }

    fn sort_enabled_first(self, config: &InterfaceConfig) -> bool {
        match self {
            ContentType::Mods => config.instance_mods_sort_enabled_first,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_enabled_first,
            ContentType::Shaders => config.instance_shaders_sort_enabled_first,
        }
    }

    fn set_sort_key(self, config: &mut InterfaceConfig, value: InstanceContentSortKey) {
        match self {
            ContentType::Mods => config.instance_mods_sort_key = value,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_key = value,
            ContentType::Shaders => config.instance_shaders_sort_key = value,
        }
    }

    fn set_sort_enabled_first(self, config: &mut InterfaceConfig, value: bool) {
        match self {
            ContentType::Mods => config.instance_mods_sort_enabled_first = value,
            ContentType::ResourcePacks => config.instance_resourcepacks_sort_enabled_first = value,
            ContentType::Shaders => config.instance_shaders_sort_enabled_first = value,
        }
    }
}

impl InstanceContentSubpage {
    pub fn new(
        instance: &Entity<InstanceEntry>,
        content_type: ContentType,
        data: &DataEntities,
        backend_handle: BackendHandle,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let instance = instance.read(cx);
        let instance_loader = instance.configuration.loader;
        let instance_version = instance.configuration.minecraft_version;
        let instance_id = instance.id;
        let instance_name = instance.name.clone();
        let content_states = instance.content_states.clone();

        let content_folder = content_type.content_folder();
        let content = instance.content[content_folder].clone();

        let config = InterfaceConfig::get(cx);
        let mut sort_key = content_type.sort_key(config);
        let enabled_first = content_type.sort_enabled_first(config);

        let valid_sort_modes = content_type.valid_sort_modes();
        if !valid_sort_modes.contains(&sort_key) {
            sort_key = valid_sort_modes[0];
        }

        let updating = Arc::new(Mutex::new(FxHashSet::default()));
        let mut content_list_delegate = ContentListDelegate::new(instance_id, data, instance_loader, instance_version, sort_key, enabled_first, updating.clone());

        let update_summary = if let Some(new_content) = content.read(cx) {
            content_list_delegate.set_content(new_content);
            UpdateSummary::new(instance_loader, instance_version, new_content)
        } else {
            UpdateSummary::default()
        };

        let sort_dropdown = cx.new(|cx| {
            let items = valid_sort_modes.iter().map(|key| {
                NamedDropdownItem { name: key.name(), item: *key }
            }).collect::<Vec<_>>();

            let row = items.iter().position(|v| v.item == sort_key).unwrap_or(0);
            SelectState::new(NamedDropdown::new(items), Some(IndexPath::new(row)), window, cx)
        });

        let content_list = cx.new(move |cx| {
            ListState::new(content_list_delegate, window, cx).selectable(false).searchable(true)
        });

        cx.observe(&content, |page, content, cx| {
            if let Some(new_content) = content.read(cx) {
                page.update_summary = UpdateSummary::new(page.instance_loader, page.instance_version, new_content);
            }

            page.content_list.update(cx, |list, cx| {
                if let Some(new_content) = content.read(cx) {
                    list.delegate_mut().set_content(new_content);
                }
                cx.notify();
            });

            cx.notify();
        }).detach();

        cx.subscribe(&sort_dropdown, |this, _, event: &SelectEvent<NamedDropdown<InstanceContentSortKey>>, cx| {
            let SelectEvent::Confirm(Some(sort_key)) = event else {
                return;
            };

            let sort_key = *sort_key;
            let config = InterfaceConfig::get_mut(cx);

            if this.content_type.sort_key(config) == sort_key {
                return;
            }

            let enabled_first = this.content_type.sort_enabled_first(config);
            this.content_type.set_sort_key(config, sort_key);

            let content = this.content.read(cx).clone();
            let content_list = this.content_list.clone();
            cx.update_entity(&content_list, |list, cx| {
                list.delegate_mut().set_sort_options(sort_key, enabled_first);
                if let Some(content) = &content {
                    list.delegate_mut().set_content(content);
                }
                cx.notify();
            });
            cx.notify();
        }).detach();

        Self {
            content_type,
            instance: instance_id,
            instance_loader,
            instance_version,
            instance_name,
            backend_handle,
            content_states,
            content_list,
            updating,
            content,
            sort_dropdown,
            update_summary,
            _add_from_file_task: None,
        }
    }

    fn install_paths(&self, paths: &[PathBuf], window: &mut Window, cx: &mut App) {
        let content_install = ContentInstall {
            target: InstallTarget::Instance(self.instance),
            loader: self.instance_loader,
            minecraft_version: self.instance_version,
            files: paths.into_iter().filter_map(|path| {
                Some(ContentInstallFile {
                    replace_old: None,
                    path: ContentInstallPath::InContentFolder {
                        folder: Some(self.content_type.content_folder()),
                        path: Some(SafePath::from_std_path(Path::new(path.file_name()?))?)
                    },
                    download: ContentDownload::File { path: path.clone() },
                    content_source: ContentSource::Manual,
                    reason: ContentInstallReason::Standalone,
                })
            }).collect(),
        };
        crate::root::start_install(content_install, &self.backend_handle, window, cx);
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct UpdateSummary {
    pub(crate) unchecked: usize,
    pub(crate) updates: usize,
    pub(crate) up_to_date: usize,
    pub(crate) problems: usize,
}

impl UpdateSummary {
    fn new(loader: Loader, version: Ustr, content: &[InstanceContentSummary]) -> Self {
        let mut summary = Self::default();
        for content in content {
            match content.update.status_if_matches(loader, version.as_str()) {
                ContentUpdateStatus::Unknown => summary.unchecked += 1,
                ContentUpdateStatus::Modrinth | ContentUpdateStatus::Curseforge | ContentUpdateStatus::UnluckyMod => summary.updates += 1,
                ContentUpdateStatus::AlreadyUpToDate => summary.up_to_date += 1,
                ContentUpdateStatus::ErrorNotFound | ContentUpdateStatus::ErrorInvalidHash => summary.problems += 1,
                ContentUpdateStatus::ManualInstall => {},
            }
        }
        summary
    }

    pub(crate) fn render(self, compact: bool, theme: &Theme) -> impl IntoElement + use<> {
        let part = |icon, color: Hsla, count: usize, text: String| h_flex()
            .gap_1p5()
            .flex_none()
            .child(Icon::new(icon).small().text_color(color))
            .child(if compact { count.to_string() } else { text });
        h_flex()
            .gap_4()
            .text_sm()
            .text_color(theme.muted_foreground)
            .when(self.up_to_date > 0, |this| this.child(
                part(UnluckyIcon::CircleCheck, theme.success, self.up_to_date, t::instance::content::status::count_up_to_date(self.up_to_date).to_string())))
            .when(self.unchecked > 0, |this| this.child(
                part(UnluckyIcon::RefreshCcw, theme.muted_foreground, self.unchecked, t::instance::content::status::count_unchecked(self.unchecked).to_string())))
            .when(self.problems > 0, |this| this.child(
                part(UnluckyIcon::TriangleAlert, theme.warning, self.problems, t::instance::content::status::count_problems(self.problems).to_string())))
    }
}

impl Render for InstanceContentSubpage {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        let (source, sort_enabled_first) = {
            let config = InterfaceConfig::get(cx);
            (config.preferred_add_content_source, self.content_type.sort_enabled_first(config))
        };

        self.content_states.observe(self.content_type.content_folder());

        let is_mods = matches!(self.content_type, ContentType::Mods);

        let self_entity = cx.entity();
        let header = h_flex()
            .gap_2()
            .mb_4()
            .child(div().font_family(crate::interface_config::HEADING_FONT).font_weight(FontWeight::BOLD).text_lg().child(self.content_type.title()))
            .child(div().w_1())
            .child(self.update_summary.render(window.viewport_size().width < px(1360.), cx.theme()))
            .child(div().flex_1())
            .child(Button::new("update_check").label(t::instance::content::status::check()).icon(UnluckyIcon::RefreshCcw).on_click({
                let backend_handle = self.backend_handle.clone();
                let instance_id = self.instance;
                move |_, window, cx| {
                    crate::root::start_update_check(instance_id, &backend_handle, window, cx);
                }
            }))
            .when(self.update_summary.updates > 0, |this| {
                this.child(Button::new("update_all")
                    .label(t::instance::content::status::update_all(self.update_summary.updates))
                    .icon(UnluckyIcon::Download)
                    .on_click({
                        cx.listener(move |page, _, window, cx| {
                            if let Some(content) = page.content.read(cx).clone() {
                                let mods = content.iter().filter_map(|summary| {
                                    summary.update.can_update(page.instance_loader, page.instance_version.as_str())
                                        .then_some((summary.id, summary.filename_hash))
                                });
                                crate::root::update_mods(page.instance, mods, &page.updating, &page.backend_handle, window, cx);
                                page.content_list.update(cx, |_, cx| cx.notify());
                            }
                        })
                    }))
            })
            .child(h_flex()
                .gap_1()
                .child(match source {
                    PreferredAddContentSource::Modrinth => {
                        Button::new("addmr")
                            .label(t::instance::content::install::from_modrinth())
                            .on_click(cx.listener(InstanceContentSubpage::add_from_modrinth))
                    },
                    PreferredAddContentSource::CurseForge => {
                        Button::new("addcf")
                            .label(t::instance::content::install::from_curseforge())
                            .on_click(cx.listener(InstanceContentSubpage::add_from_curseforge))
                    },
                    PreferredAddContentSource::File => {
                        Button::new("addfile")
                            .label(t::instance::content::install::from_file())
                            .on_click(cx.listener(InstanceContentSubpage::add_from_file))
                    },
                }.primary())
                .child(FluidPopover::new("addcontent", Placement::new(Align::End),
                    |menu, _, _| Button::new("addcontent-more").primary().icon(UnluckyIcon::ChevronDown).on_click(menu.on_click()),
                    move |menu, window, cx| {
                        let mut rows = vec![
                            MenuRow::new(t::instance::content::install::from_modrinth(),
                                window.listener_for(&self_entity, InstanceContentSubpage::add_from_modrinth)),
                            MenuRow::new(t::instance::content::install::from_curseforge(),
                                window.listener_for(&self_entity, InstanceContentSubpage::add_from_curseforge)),
                            MenuRow::new(t::instance::content::install::from_file(),
                                window.listener_for(&self_entity, InstanceContentSubpage::add_from_file)),
                        ];
                        if is_mods {
                            rows.push(MenuRow::new(t::instance::content::install::unlucky_client(),
                                window.listener_for(&self_entity, InstanceContentSubpage::add_unlucky_client)));
                            rows.push(MenuRow::new(t::instance::content::install::unlucky_performance(),
                                window.listener_for(&self_entity, InstanceContentSubpage::add_unlucky_performance)));
                        }
                        menu_rows(menu, rows, cx)
                    })));

        let filter_bar_controls = h_flex()
            .cursor_default()
            .block_mouse_except_scroll()
            .gap_3()
            .items_center()
            .child(div().child(Select::new(&self.sort_dropdown).small().title_prefix(t::instance::content::sort_prefix())))
            .child(h_flex().gap_1()
                .child(div().text_sm().child(t::instance::content::enabled_first()))
                .child(Switch::new("enabled_first")
                    .checked(sort_enabled_first)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        let config = InterfaceConfig::get_mut(cx);
                        let enabled_first = *checked;

                        if this.content_type.sort_enabled_first(config) == enabled_first {
                            return;
                        }

                        let sort_key = this.content_type.sort_key(config);
                        this.content_type.set_sort_enabled_first(config, enabled_first);

                        let content = this.content.read(cx).clone();
                        let content_list = this.content_list.clone();
                        cx.update_entity(&content_list, |list, cx| {
                            list.delegate_mut().set_sort_options(sort_key, enabled_first);
                            if let Some(content) = &content {
                                list.delegate_mut().set_content(content);
                            }
                            cx.notify();
                        });
                        cx.notify();
                    }))
                )
            )
            .absolute()
            .top(px(4.0))
            .right_0();

        let theme = cx.theme();
        v_flex().px_6().pt_5().size_full()
            .child(header)
            .child(div()
                .id("content-list-area")
                .relative()
                .drag_over(|style, _: &ExternalPaths, _, cx| {
                    style.bg(cx.theme().accent)
                })
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.install_paths(paths.paths(), window, cx);
                }))
                .flex_1()
                .min_h_0()
                .w_full()
                .rounded(theme.radius_lg)
                .map(|this| {
                    if self.content.read(cx).as_ref().is_some_and(|content| content.is_empty()) {
                        let (icon, title, hint) = match self.content_type {
                            ContentType::Mods => (UnluckyIcon::PackageOpen, t::empty::mods(), t::empty::mods_hint()),
                            ContentType::ResourcePacks => (UnluckyIcon::FolderOpen, t::empty::resourcepacks(), t::empty::content_hint()),
                            ContentType::Shaders => (UnluckyIcon::FolderOpen, t::empty::shaders(), t::empty::content_hint()),
                        };
                        this.child(div().size_full().flex().items_center().justify_center().p_6().child(
                            crate::component::empty_state::EmptyState::new(icon, title)
                                .hint(hint)
                                .action(Button::new("empty-browse-modrinth")
                                    .icon(UnluckyIcon::Compass)
                                    .label(t::empty::browse_modrinth())
                                    .primary()
                                    .on_click(cx.listener(InstanceContentSubpage::add_from_modrinth))),
                        ))
                    } else {
                        this.child(card_list(&self.content_list, cx))
                            .child(filter_bar_controls)
                    }
                })
                .on_press({
                    let content_list = self.content_list.clone();
                    move |_, _, cx| {
                        cx.update_entity(&content_list, |list, cx| {
                            list.delegate_mut().clear_selection();
                            cx.notify();
                        })
                    }
                })
                .key_context("Input")
                .on_action({
                    let content_list = self.content_list.clone();
                    move |_: &SelectAll, _, cx| {
                        cx.update_entity(&content_list, |list, cx| {
                            list.delegate_mut().select_all();
                            cx.notify();
                        })
                    }
                }),
        )
    }

}

impl InstanceContentSubpage {
    fn add_from_modrinth(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, InstanceContentSubpage>) {
        self.open_store(PreferredAddContentSource::Modrinth, window, cx);
    }

    fn add_from_curseforge(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, InstanceContentSubpage>) {
        self.open_store(PreferredAddContentSource::CurseForge, window, cx);
    }

    fn open_store(&self, source: PreferredAddContentSource, window: &mut Window, cx: &mut Context<Self>) {
        let config = InterfaceConfig::get_mut(cx);
        config.store_source_curseforge = source == PreferredAddContentSource::CurseForge;
        config.preferred_add_content_source = source;

        let path = &[PageType::Quickplay, PageType::InstancePage { name: self.instance_name.clone() }];
        let page = PageType::Store {
            kind: self.content_type.store_kind(),
            installing_for: Some(self.instance_name.clone()),
        };
        root::switch_page(page, path, window, cx);
    }

    fn add_unlucky_client(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, InstanceContentSubpage>) {
        self.add_unlucky_mod(UnluckyMod::Client, window, cx);
    }

    /// The backend refuses if the instance has Unlucky Client, and says why
    fn add_unlucky_performance(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, InstanceContentSubpage>) {
        self.add_unlucky_mod(UnluckyMod::Performance, window, cx);
    }

    fn add_unlucky_mod(&self, unlucky_mod: UnluckyMod, window: &mut Window, cx: &mut Context<Self>) {
        let content_install = ContentInstall {
            target: InstallTarget::Instance(self.instance),
            // Installing into a vanilla instance switches it to this loader
            loader: if self.instance_loader == Loader::Vanilla { Loader::Fabric } else { self.instance_loader },
            minecraft_version: self.instance_version,
            files: [ContentInstallFile {
                replace_old: None,
                path: ContentInstallPath::InContentFolder { folder: Some(ContentFolder::Mods), path: None },
                download: ContentDownload::UnluckyMod(unlucky_mod),
                content_source: ContentSource::Manual,
                reason: ContentInstallReason::Standalone,
            }].into(),
        };
        crate::root::start_install(content_install, &self.backend_handle, window, cx);
    }

    fn add_from_file(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<'_, InstanceContentSubpage>) {
        let config = InterfaceConfig::get_mut(cx);
        config.preferred_add_content_source = PreferredAddContentSource::File;

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(self.content_type.install_select().into())
        });

        let entity = cx.entity();
        let add_from_file_task = window.spawn(cx, async move |cx| {
            let Ok(result) = receiver.await else {
                return;
            };
            _ = cx.update_window_entity(&entity, move |this, window, cx| {
                match result {
                    Ok(Some(paths)) => {
                        this.install_paths(&paths, window, cx);
                    },
                    Ok(None) => {},
                    Err(error) => {
                        let error = format!("{}", error);
                        crate::notifications::notify(window, NotificationType::Error, error, cx);
                    },
                }
            });
        });
        self._add_from_file_task = Some(add_from_file_task);
    }
}
