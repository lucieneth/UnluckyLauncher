use std::{hash::{DefaultHasher, Hash, Hasher}, sync::{
    Arc, atomic::{AtomicUsize, Ordering}
}};

use bridge::{
    handle::BackendHandle, instance::{ContentSummary, ContentType, ContentUpdateStatus, InstanceContentID, InstanceContentSummary, InstanceID, ModpackFilePath, UNKNOWN_CONTENT_SUMMARY}, message::MessageToBackend, modal_action::ModalAction
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, IndexPath, Sizable, Theme, button::ButtonVariants, h_flex, list::{ListDelegate, ListState}, tooltip::Tooltip, v_flex
};
use parking_lot::Mutex;
use rustc_hash::FxHashSet;
use schema::{content::ContentSource, loader::Loader, text_component::FlatTextComponent};
use strum::IntoEnumIterator;
use ustr::Ustr;

use crate::component::controls::{Button, Switch};
use crate::{component::{card_row::{CardRow, inner_radius, row_delete_button}, error_alert::ErrorAlert}, entity::DataEntities, icon::UnluckyIcon, interface_config::{InstanceContentSortKey, InterfaceConfig}, png_render_cache};

/// Leaves 8px above and below inside a dense row.
const ICON_SIZE: Pixels = px(38.);

#[derive(Clone)]
struct ContentEntryChild {
    summary: Arc<ContentSummary>,
    parent_filename_hash: u64,
    parent: InstanceContentID,
    path: Arc<str>,
    filesize: u64,
    lowercase_search_keys: Arc<[Arc<str>]>,
    disabled_default: bool,
    enabled: bool,
    parent_enabled: bool,
    disabled_third_party_downloads: bool,
    is_missing: bool,
}

impl ContentEntryChild {
    pub fn compare_by(&self, other: &ContentEntryChild, key: InstanceContentSortKey) -> std::cmp::Ordering {
        match key {
            InstanceContentSortKey::Name => {
                let name_a = self.summary.name.as_deref().or(self.summary.id.as_deref()).unwrap_or(&*self.path);
                let name_b = other.summary.name.as_deref().or(other.summary.id.as_deref()).unwrap_or(&*other.path);
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::ModId => {
                let name_a = self.summary.id.as_deref().or(self.summary.name.as_deref()).unwrap_or(&*self.path);
                let name_b = other.summary.id.as_deref().or(other.summary.name.as_deref()).unwrap_or(&*other.path);
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::Filename => {
                let name_a = &*self.path;
                let name_b = &*other.path;
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::ModifiedTime => {
                std::cmp::Ordering::Equal
            },
            InstanceContentSortKey::FileSize => {
                self.filesize.cmp(&other.filesize).reverse()
            },
        }
    }
}

enum SummaryOrChild {
    Summary(InstanceContentSummary),
    Child(ContentEntryChild),
}

pub struct ContentListDelegate {
    id: InstanceID,
    for_loader: Loader,
    for_version: Ustr,
    backend_handle: BackendHandle,
    data: DataEntities,
    sort_key: InstanceContentSortKey,
    enabled_first: bool,
    loading: bool,
    content: Vec<InstanceContentSummary>,
    searched: Option<Vec<SummaryOrChild>>,
    children: Vec<Vec<ContentEntryChild>>,
    expanded: Arc<AtomicUsize>,
    confirming_delete: Arc<Mutex<FxHashSet<u64>>>,
    updating: Arc<Mutex<FxHashSet<u64>>>,
    last_query: SharedString,
    selected: FxHashSet<u64>,
    selected_range: FxHashSet<u64>,
    last_clicked_non_range: Option<u64>,
}

impl ContentListDelegate {
    pub fn new(
        id: InstanceID,
        data: &DataEntities,
        for_loader: Loader,
        for_version: Ustr,
        sort_key: InstanceContentSortKey,
        enabled_first: bool,
        updating: Arc<Mutex<FxHashSet<u64>>>,
    ) -> Self {
        Self {
            id,
            for_loader,
            for_version,
            backend_handle: data.backend_handle.clone(),
            data: data.clone(),
            sort_key,
            enabled_first,
            loading: true,
            content: Vec::new(),
            searched: None,
            children: Vec::new(),
            expanded: Arc::new(AtomicUsize::new(0)),
            confirming_delete: Default::default(),
            updating,
            last_query: SharedString::new_static(""),
            selected: FxHashSet::default(),
            selected_range: FxHashSet::default(),
            last_clicked_non_range: None,
        }
    }

    pub fn set_sort_options(&mut self, sort_key: InstanceContentSortKey, enabled_first: bool) {
        self.sort_key = sort_key;
        self.enabled_first = enabled_first;
    }

    pub fn render_summary(&self, summary: &InstanceContentSummary, selected: bool, expand_index: Option<usize>, wide: bool, cx: &mut Context<ListState<Self>>) -> CardRow {
        let icon = if let Some(png_icon) = summary.content_summary.png_icon.as_ref() {
            png_render_cache::render(png_icon.clone(), cx)
        } else {
            gpui::img(ImageSource::Resource(Resource::Embedded("images/default_mod.png".into())))
        };

        let description = create_description(summary.content_summary.name.clone(),
            summary.content_summary.version_str.clone(), summary.content_summary.authors.clone(),
            summary.content_summary.rich_description.clone(),
            !summary.enabled, summary.filename.clone(), wide, cx.theme());

        let id = self.id;
        let content_id = summary.id;
        let element_id = summary.filename_hash;

        let delete_button = if self.confirming_delete.lock().contains(&element_id) {
            Button::new(("delete", element_id)).danger().icon(UnluckyIcon::Check).tooltip(t::instance::content::delete_confirm()).on_click({
                let backend_handle = self.backend_handle.clone();
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let delegate = this.delegate();
                    if delegate.is_selected(element_id) {
                        let content_ids = delegate.content.iter().filter_map(|summary| {
                            delegate.is_selected(summary.filename_hash).then(|| summary.id)
                        }).collect();

                        backend_handle.send(MessageToBackend::DeleteContent { id, content_ids });
                    } else {
                        backend_handle.send(MessageToBackend::DeleteContent { id, content_ids: vec![content_id] });
                    }
                })
            })
        } else {
            let confirming_delete = self.confirming_delete.clone();
            let backend_handle = self.backend_handle.clone();
            row_delete_button(("delete", element_id), cx).tooltip(t::instance::content::delete()).on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let delegate = this.delegate();

                // If quick_delete_mods is enabled and shift clicking, delete instantly
                if InterfaceConfig::get(cx).quick_delete_mods && click.modifiers().shift {
                    if delegate.is_selected(element_id) {
                        let content_ids = delegate.content.iter().filter_map(|summary| {
                            delegate.is_selected(summary.filename_hash).then(|| summary.id)
                        }).collect();

                        backend_handle.send(MessageToBackend::DeleteContent { id, content_ids });
                    } else {
                        backend_handle.send(MessageToBackend::DeleteContent { id, content_ids: vec![content_id] });
                    }
                    return;
                }

                let mut confirming_delete = confirming_delete.lock();
                confirming_delete.clear();
                if delegate.is_selected(element_id) {
                    confirming_delete.extend(&delegate.selected);
                    confirming_delete.extend(&delegate.selected_range);
                } else {
                    confirming_delete.insert(element_id);
                }
            }))
        };

        let status = summary.update.status_if_matches(self.for_loader, self.for_version.as_str());
        let is_loading = self.updating.lock().contains(&element_id);
        let open_change_version = {
            let summary = summary.clone();
            let data = self.data.clone();
            let updating = self.updating.clone();
            let list = cx.entity();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                crate::modals::change_version::open(id, &summary, &data, updating.clone(), list.clone(), window, cx);
            }
        };
        let source_name = match summary.content_source {
            ContentSource::ModrinthProject { .. } | ContentSource::ModrinthUnknown => t::modrinth::name(),
            ContentSource::CurseforgeProject { .. } => t::curseforge::name(),
            _ => t::common::unknown(),
        };
        // There is no version list to open for these
        let is_manual = summary.content_source == ContentSource::Manual;
        let theme = cx.theme();
        let status_button = |icon: Icon, label: &'static str| Button::new(("update", element_id))
            .small()
            .icon(icon)
            .label(label)
            .loading(is_loading);
        let update_button = match status {
            ContentUpdateStatus::Unknown if is_manual => {
                status_button(Icon::new(UnluckyIcon::RefreshCcw).text_color(theme.muted_foreground), t::instance::content::status::unchecked())
                    .ghost()
                    .text_color(theme.muted_foreground)
                    .tooltip(t::instance::content::status::unchecked_hint())
            },
            ContentUpdateStatus::Unknown => {
                status_button(Icon::new(UnluckyIcon::RefreshCcw).text_color(theme.muted_foreground), t::instance::content::status::unchecked())
                    .ghost()
                    .text_color(theme.muted_foreground)
                    .tooltip(t::instance::content::change_version::button(source_name))
                    .on_click(open_change_version)
            },
            ContentUpdateStatus::ManualInstall => {
                status_button(Icon::new(UnluckyIcon::FileQuestionMark).text_color(theme.muted_foreground), t::instance::content::status::manual())
                    .ghost()
                    .text_color(theme.muted_foreground)
                    .tooltip(t::instance::content::change_version::installed_manually())
            },
            ContentUpdateStatus::ErrorNotFound => {
                status_button(Icon::new(UnluckyIcon::TriangleAlert).text_color(theme.warning), t::instance::content::status::not_found())
                    .ghost()
                    .tooltip(t::instance::content::change_version::no_compatible_versions())
                    .when(!is_manual, |this| this.on_click(open_change_version))
            },
            ContentUpdateStatus::ErrorInvalidHash => {
                status_button(Icon::new(UnluckyIcon::TriangleAlert).text_color(theme.danger), t::instance::content::status::failed())
                    .ghost()
                    .tooltip(t::instance::content::update::check::invalid_hash_error())
                    .on_click(open_change_version)
            },
            ContentUpdateStatus::AlreadyUpToDate => {
                status_button(Icon::new(UnluckyIcon::CircleCheck).text_color(theme.success), t::instance::content::status::up_to_date())
                    .ghost()
                    .tooltip(t::instance::content::change_version::up_to_date())
                    .when(!is_manual, |this| this.on_click(open_change_version))
            },
            ContentUpdateStatus::Modrinth | ContentUpdateStatus::Curseforge | ContentUpdateStatus::UnluckyClient => {
                let updating = self.updating.clone();
                let backend_handle = self.backend_handle.clone();
                status_button(Icon::new(UnluckyIcon::Download), t::instance::content::status::update())
                    .primary()
                    .tooltip(if is_manual {
                        t::instance::content::change_version::update_available_direct().to_string()
                    } else {
                        t::instance::content::change_version::update_available(source_name).to_string()
                    })
                    .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                        cx.stop_propagation();

                        if !is_manual && !click.modifiers().shift {
                            open_change_version(click, window, cx);
                            return;
                        }

                        let delegate = this.delegate_mut();
                        if delegate.is_selected(element_id) {
                            let mods = delegate.content.iter().filter_map(|summary| {
                                (delegate.is_selected(summary.filename_hash)
                                    && summary.update.can_update(delegate.for_loader, delegate.for_version.as_str()))
                                    .then_some((summary.id, summary.filename_hash))
                            });
                            crate::root::update_mods(id, mods, &updating, &backend_handle, window, cx);
                            delegate.selected.clear();
                            delegate.selected_range.clear();
                            delegate.last_clicked_non_range = None;
                        } else {
                            crate::root::update_single_mod(id, content_id, element_id, &updating, &backend_handle, window, cx);
                        }
                        cx.notify();
                    }))
            },
        };

        let unzip_button = if summary.content_summary.extra.modpack_files().is_some() {
            Some(Button::new(("unzip", element_id))
                .outline()
                .icon(UnluckyIcon::PackageOpen)
                .tooltip(t::instance::content::unzip::tooltip())
                .on_click({
                    let instance_id = self.id;
                    let content_id = summary.id;
                    let content_title = summary.filename.clone();
                    let backend_handle = self.backend_handle.clone();
                    move |_: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        crate::modals::unzip_modpack::open_unzip_modpack(instance_id, content_id, &content_title, backend_handle.clone(), window, cx);
                    }
                }))
        } else {
            None
        };

        let backend_handle = self.backend_handle.clone();

        let toggle_control = Switch::new(("toggle", element_id))
            .checked(summary.enabled)
            .disabled(!summary.can_toggle)
            .when(summary.can_toggle, |this| {
                this.on_click(cx.listener(move |this, checked, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();

                    let delegate = this.delegate();
                    if delegate.is_selected(element_id) {
                        let content_ids = delegate.content.iter().filter_map(|summary| {
                            if delegate.is_selected(summary.filename_hash) {
                                Some(summary.id)
                            } else {
                                None
                            }
                        }).collect();

                        backend_handle.send(MessageToBackend::SetContentEnabled {
                            id,
                            content_ids,
                            enabled: *checked,
                        });
                    } else {
                        backend_handle.send(MessageToBackend::SetContentEnabled {
                            id,
                            content_ids: vec![content_id],
                            enabled: *checked,
                        });
                    }
                }))
            })
            .px_2();

        let controls = if let Some(expand_index) = expand_index {
            let expand_icon = if self.expanded.load(Ordering::Relaxed) == expand_index {
                UnluckyIcon::ArrowDown
            } else {
                UnluckyIcon::ArrowRight
            };

            let expand_control = Button::new(("expand", element_id)).icon(expand_icon).compact().small().ghost().on_click({
                let expanded = self.expanded.clone();
                move |_, _, _| {
                    let value = expanded.load(Ordering::Relaxed);
                    if value == expand_index {
                        expanded.store(0, Ordering::Relaxed);
                    } else {
                        expanded.store(expand_index, Ordering::Relaxed);
                    }
                }
            });

            v_flex()
                .items_center()
                .gap_1()
                .child(toggle_control)
                .child(expand_control).into_any_element()
        } else {
            toggle_control.into_any_element()
        };

        let row = CardRow::new(("item", element_id))
            .dense()
            .child(controls)
            .child(icon.size(ICON_SIZE).min_w(ICON_SIZE).min_h(ICON_SIZE).rounded(inner_radius(cx.theme(), px(8.))).grayscale(!summary.enabled))
            .child(description.when(!summary.enabled, |this| this.opacity(0.55)))
            .children(unzip_button)
            .child(h_flex().flex_none().w(px(150.)).justify_start().child(update_button))
            .child(delete_button);

        gpui_component::Selectable::selected(row, selected).on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if click.standard_click() {
                let delegate = this.delegate_mut();
                delegate.confirming_delete.lock().clear();
                if click.modifiers().shift && let Some(from) = delegate.last_clicked_non_range {
                    delegate.selected_range.clear();

                    if let Some(searched) = &delegate.searched {
                        let from_index = searched.iter().position(|element| match element {
                            SummaryOrChild::Summary(summary) => summary.filename_hash == from,
                            SummaryOrChild::Child(_) => false,
                        });

                        let Some(from_index) = from_index else {
                            return;
                        };

                        let to_index = searched.iter().position(|element| match element {
                            SummaryOrChild::Summary(summary) => summary.filename_hash == element_id,
                            SummaryOrChild::Child(_) => false,
                        });

                        let Some(to_index) = to_index else {
                            return;
                        };

                        let min_index = from_index.min(to_index);
                        let max_index = from_index.max(to_index);

                        for add in searched[min_index..=max_index].iter() {
                            match add {
                                SummaryOrChild::Summary(summary) => {
                                    delegate.selected_range.insert(summary.filename_hash);
                                },
                                SummaryOrChild::Child(_) => {},
                            }
                        }
                    } else {
                        let from_index = delegate.content.iter().position(|element| element.filename_hash == from);

                        let Some(from_index) = from_index else {
                            return;
                        };

                        let to_index = delegate.content.iter().position(|element| element.filename_hash == element_id);

                        let Some(to_index) = to_index else {
                            return;
                        };

                        let min_index = from_index.min(to_index);
                        let max_index = from_index.max(to_index);

                        for add in delegate.content[min_index..=max_index].iter() {
                            delegate.selected_range.insert(add.filename_hash);
                        }
                    }
                } else if click.modifiers().secondary() || click.modifiers().shift {
                    // Cmd+Click (macos), Ctrl+Click (win/linux)

                    delegate.selected.extend(&delegate.selected_range);
                    delegate.selected_range.clear();

                    if delegate.selected.contains(&element_id) {
                        delegate.selected.remove(&element_id);
                    } else {
                        delegate.selected.insert(element_id);
                    }

                    delegate.last_clicked_non_range = Some(element_id);
                } else {
                    delegate.selected_range.clear();
                    delegate.selected.clear();
                    delegate.selected.insert(element_id);
                    delegate.last_clicked_non_range = Some(element_id);
                }
            }

        }))
    }

    fn render_child_entry(&self, child: &ContentEntryChild, wide: bool, cx: &mut App) -> CardRow {
        let summary = &child.summary;
        let icon = if let Some(png_icon) = summary.png_icon.as_ref() {
            png_render_cache::render(png_icon.clone(), cx)
        } else {
            gpui::img(ImageSource::Resource(Resource::Embedded("images/default_mod.png".into())))
        };

        let mut hasher = DefaultHasher::new();
        child.parent_filename_hash.hash(&mut hasher);
        child.path.hash(&mut hasher);
        let element_id = hasher.finish();

        let enabled = child.enabled;
        let visually_enabled = enabled && child.parent_enabled && !child.disabled_third_party_downloads;

        let description = create_description(summary.name.clone(),
            summary.version_str.clone(), summary.authors.clone(), summary.rich_description.clone(),
            !visually_enabled, child.path.clone(), wide, cx.theme());

        let mut row = CardRow::new(("item", element_id))
            .dense()
            .indent(px(28.))
            .child(
                Switch::new(("toggle", element_id))
                    .checked(enabled && !child.disabled_third_party_downloads)
                    .when_else(child.is_missing || child.disabled_third_party_downloads, |this| {
                        this.disabled(true)
                    }, |this| {
                        this.on_click({
                            let id = self.id;
                            let content_id = child.parent;
                            let child_id = child.summary.id.clone();
                            let child_name = child.summary.name.clone();
                            let path = child.path.clone();
                            let disabled_default = child.disabled_default;
                            let backend_handle = self.backend_handle.clone();
                            move |checked, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();

                                backend_handle.send(MessageToBackend::SetContentChildEnabled {
                                    id,
                                    content_id,
                                    child_id: child_id.clone(),
                                    child_name: child_name.clone(),
                                    child_filename: path.clone(),
                                    disabled_default,
                                    enabled: *checked,
                                });
                            }
                        })
                    })
                    .px_2()
            )
            .child(icon.size(ICON_SIZE).min_w(ICON_SIZE).min_h(ICON_SIZE).rounded(inner_radius(cx.theme(), px(8.))).grayscale(!visually_enabled))
            .child(description.when(!visually_enabled, |this| this.opacity(0.55)));

        if child.disabled_third_party_downloads {
            row = row.child(ErrorAlert::new(t::instance::content::blocked().into(), t::instance::content::install::no_third_party_downloads().into()).w(Length::Auto));
        } else if child.is_missing {
            row = row.child(Button::new("download").label(t::instance::content::download()).primary().on_click({
                let backend_handle = self.backend_handle.clone();
                let id = self.id;
                let content_id = child.parent;
                move |_, window, cx| {
                    let modal_action = ModalAction::default();

                    backend_handle.send(MessageToBackend::DownloadContentChildren {
                        id,
                        content_id,
                        modal_action: modal_action.clone()
                    });

                    crate::modals::generic::show_modal(window, cx, t::instance::content::downloading_children().into(),
                        t::instance::content::error_downloading_children().into(), modal_action);
                }
            }));
        }

        row
    }

    pub fn set_content(&mut self, new_content: &[InstanceContentSummary]) {
        let last_mods_len = self.content.len();

        struct Item {
            modification: InstanceContentSummary,
            children: Vec<ContentEntryChild>,
        }

        let mut items = Vec::with_capacity(new_content.len());

        for modification in new_content.iter() {
            let mut inner_children = Vec::new();

            let extra = &modification.content_summary.extra;
            let files = if let ContentType::ModrinthModpack { files, .. } = extra {
                Some(files)
            } else if let ContentType::CurseforgeModpack { unknown_files, files, .. } = &extra {
                for unknown_file in unknown_files.iter() {
                    let filename: Arc<str> = t::instance::content::file_id(unknown_file.file_id).into();

                    let lowercase_filename: Arc<str> = filename.to_ascii_lowercase().into();
                    let lowercase_search_keys = Arc::new([lowercase_filename]);

                    inner_children.push(ContentEntryChild {
                        summary: UNKNOWN_CONTENT_SUMMARY.clone(),
                        parent_filename_hash: modification.filename_hash,
                        parent: modification.id,
                        lowercase_search_keys,
                        path: filename,
                        filesize: 0,
                        disabled_default: false,
                        enabled: true,
                        parent_enabled: modification.enabled,
                        disabled_third_party_downloads: false,
                        is_missing: true,
                    });
                }

                Some(files)
            } else {
                None
            };

            if let Some(files) = files {
                for file in files.iter() {
                    if let ModpackFilePath::Path(path) = &file.path
                        && !path.starts_with("mods")
                        && !path.starts_with("resourcepacks")
                        && !path.starts_with("shaderpacks")
                    {
                        continue;
                    }

                    let summary = file.summary.clone();

                    let mut id = None;
                    let mut name = None;

                    if let Some(content_summary) = &summary {
                        id = content_summary.id.as_ref().map(|s| &**s);
                        name = content_summary.name.as_ref().map(|s| &**s);
                    }

                    let enabled = modification.disabled_children.is_enabled(file.default_disabled, id, name, file.path.as_str());

                    let is_missing = summary.is_none();
                    let summary = summary.unwrap_or(UNKNOWN_CONTENT_SUMMARY.clone());

                    let lowercase_filename: Arc<str> = file.path.as_str().to_ascii_lowercase().into();

                    let lowercase_search_keys = summary.id.clone().into_iter()
                        .chain(summary.name.clone().into_iter())
                        .chain(std::iter::once(lowercase_filename))
                        .collect();

                    let filesize = match &file.source {
                        bridge::instance::ModpackFileSource::DownloadUrl { size, .. } => *size as u64,
                        bridge::instance::ModpackFileSource::DownloadCurseforge { .. } => 0,
                        bridge::instance::ModpackFileSource::Builtin { bytes } => bytes.len() as u64,
                    };

                    inner_children.push(ContentEntryChild {
                        summary,
                        parent_filename_hash: modification.filename_hash,
                        parent: modification.id,
                        lowercase_search_keys,
                        path: file.path.as_str().into(),
                        filesize,
                        disabled_default: file.default_disabled,
                        enabled,
                        parent_enabled: modification.enabled,
                        disabled_third_party_downloads: file.disabled_third_party_downloads,
                        is_missing,
                    });
                }
            }

            items.push(Item {
                modification: modification.clone(),
                children: inner_children,
            });
        }

        let enabled_first = self.enabled_first;
        let sort_key = self.sort_key;

        items.sort_by(|a, b| {
            let ordering = a.children.len().cmp(&b.children.len()).reverse();
            if ordering != std::cmp::Ordering::Equal {
                return ordering;
            }

            if enabled_first && a.modification.enabled != b.modification.enabled {
                return b.modification.enabled.cmp(&a.modification.enabled);
            }

            let ordering = sort_key.compare(&a.modification, &b.modification);
            if ordering != std::cmp::Ordering::Equal {
                return ordering;
            }

            for key in InstanceContentSortKey::iter() {
                if key == sort_key {
                    continue;
                }

                let ordering = key.compare(&a.modification, &b.modification);
                if ordering != std::cmp::Ordering::Equal {
                    return ordering;
                }
            }

            return std::cmp::Ordering::Equal;
        });

        for item in &mut items {
            item.children.sort_by(|a, b| {
                if enabled_first && a.enabled != b.enabled {
                    return b.enabled.cmp(&a.enabled);
                }

                let ordering = a.compare_by(b, sort_key);
                if ordering != std::cmp::Ordering::Equal {
                    return ordering;
                }

                for key in InstanceContentSortKey::iter() {
                    if key == sort_key {
                        continue;
                    }

                    let ordering = a.compare_by(b, key);
                    if ordering != std::cmp::Ordering::Equal {
                        return ordering;
                    }
                }

                return std::cmp::Ordering::Equal;
            });
        }

        let mods: Vec<_> = items.iter().map(|i| i.modification.clone()).collect();
        let children: Vec<_> = items.into_iter().map(|i| i.children).collect();

        let mut updating = self.updating.lock();
        if !updating.is_empty() {
            let ids: FxHashSet<u64> = mods.iter().map(|summary| summary.filename_hash).collect();
            updating.retain(|id| ids.contains(&id));
        }
        drop(updating);

        self.loading = false;
        self.content = mods.clone();
        self.children = children;
        self.searched = None;
        self.confirming_delete.lock().clear();
        if last_mods_len != self.content.len() {
            self.expanded.store(0, Ordering::Release);
        }
        let _ = self.actual_perform_search(&self.last_query.clone());
    }

    fn actual_perform_search(&mut self, query: &str) {
        let query = query.trim_ascii();

        self.last_clicked_non_range = None;

        if query.is_empty() {
            self.last_query = SharedString::new_static("");
            self.searched = None;
            return;
        }

        self.last_query = SharedString::new(query);

        let query = query.to_lowercase();

        let mut searched = Vec::new();

        for (m, children) in self.content.iter().zip(self.children.iter()) {
            let mut parent_added = false;

            if m.lowercase_search_keys.iter().any(|f| f.contains(&query)) {
                parent_added = true;
                searched.push(SummaryOrChild::Summary(m.clone()));
            }

            for child in children {
                if child.lowercase_search_keys.iter().any(|f| f.contains(&query)) {
                    if !parent_added {
                        parent_added = true;
                        searched.push(SummaryOrChild::Summary(m.clone()));
                    }

                    searched.push(SummaryOrChild::Child(child.clone()));
                }
            }
        }

        self.searched = Some(searched);
    }

    fn is_selected(&self, element_id: u64) -> bool {
        self.selected.contains(&element_id) || self.selected_range.contains(&element_id)
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.selected_range.clear();
        self.last_clicked_non_range = None;
        self.confirming_delete.lock().clear();
    }

    pub fn select_all(&mut self) {
        self.clear_selection();

        if let Some(searched) = &self.searched {
            for element in searched {
                if let SummaryOrChild::Summary(summary) = element {
                    self.selected.insert(summary.filename_hash);
                }
            }
        } else {
            for summary in &self.content {
                self.selected.insert(summary.filename_hash);
            }
        }
    }
}

impl ListDelegate for ContentListDelegate {
    type Item = CardRow;

    fn items_count(&self, _section: usize, _cx: &App) -> usize {
        if let Some(searched) = &self.searched {
            return searched.len();
        }

        let expanded = self.expanded.load(Ordering::Relaxed);
        if expanded > 0 {
            self.content.len() + self.children[expanded - 1].len()
        } else {
            self.content.len()
        }
    }

    fn loading(&self, _cx: &App) -> bool {
        self.loading
    }

    fn render_loading(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div().w_full().pt_2().child(crate::component::skeleton::rows(8, cx))
    }

    fn render_item(&mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<Self::Item> {
        let wide = window.viewport_size().width >= px(1180.);
        let mut index = ix.row;

        if let Some(searched) = &self.searched {
            let item = searched.get(index)?;
            match item {
                SummaryOrChild::Summary(instance_mod_summary) => {
                    let selected = self.is_selected(instance_mod_summary.filename_hash);
                    return Some(self.render_summary(instance_mod_summary, selected, None, wide, cx));
                },
                SummaryOrChild::Child(mod_entry_child) => {
                    return Some(self.render_child_entry(mod_entry_child, wide, cx));
                },
            }
        }

        let expanded = self.expanded.load(Ordering::Relaxed);

        if expanded > 0 && index >= expanded {
            if let Some(child) = self.children[expanded - 1].get(index-expanded) {
                return Some(self.render_child_entry(child, wide, cx));
            }
            index -= self.children[expanded - 1].len();
        }

        let summary = self.content.get(index)?;
        let selected = self.is_selected(summary.filename_hash);

        let expand_index = if self.children[index].is_empty() {
            None
        } else {
            Some(index+1)
        };
        Some(self.render_summary(summary, selected, expand_index, wide, cx))

    }

    fn set_selected_index(&mut self, _ix: Option<IndexPath>, _window: &mut Window, _cx: &mut Context<ListState<Self>>) {
    }

    fn perform_search(&mut self, query: &str, _window: &mut Window, _cx: &mut Context<ListState<Self>>) -> Task<()> {
        self.actual_perform_search(query);
        Task::ready(())
    }
}

fn create_description(name: Option<Arc<str>>, version: Arc<str>, authors: Arc<str>, rich_description: Option<Arc<FlatTextComponent>>, grayscale: bool, filename: Arc<str>, wide: bool, theme: &Theme) -> Div {
    // Packs without metadata are named after their file, often with formatting codes in it.
    let title = name.as_deref().unwrap_or_else(|| filename.strip_suffix(".zip").unwrap_or(&filename));
    let title = div()
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .child(super::section_code_text(title, grayscale, theme));

    let secondary = if name.is_none() && authors.is_empty() && let Some(rich_description) = rich_description {
        // Packs like to centre their description over several lines, but a row has room for one.
        let full: SharedString = rich_description.content.lines()
            .map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n").into();
        (!full.is_empty()).then(|| div()
            .id("description")
            .truncate()
            .child(super::create_styled_line(&rich_description, grayscale))
            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            .into_any_element())
    } else {
        let mut details: Vec<&str> = Vec::new();
        if !authors.is_empty() {
            details.push(&authors);
        }
        if name.is_some() && !wide {
            details.push(&filename);
        }
        (!details.is_empty()).then(|| div().truncate().child(details.join("  \u{b7}  ")).into_any_element())
    };

    // Wide windows give the file name a column of its own, so names line up down the list.
    let filename_column = (wide && name.is_some()).then(|| div()
        .w(relative(0.42))
        .flex_none()
        .truncate()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(SharedString::from(filename.clone())));

    let text = v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .overflow_hidden()
        .child(h_flex()
            .gap_2()
            .child(title)
            .when(!version.is_empty(), |this| this.child(div()
                .flex_none()
                .max_w(px(180.))
                .truncate()
                .px_1p5()
                .rounded(theme.radius)
                .text_xs()
                .text_color(theme.muted_foreground)
                .bg(theme.foreground.opacity(0.07))
                .child(SharedString::from(version)))))
        .children(secondary.map(|secondary| div().text_sm().line_height(rems(1.1)).text_color(theme.muted_foreground).child(secondary)));

    h_flex().flex_1().min_w_0().gap_4().child(text).children(filename_column)
}
