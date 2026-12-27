use std::{collections::BTreeSet, sync::Arc};

use bridge::{handle::BackendHandle, instance::{ContentFolder, InstanceID}, message::MessageToBackend, modal_action::ModalAction, port::{PortFile, PortPlan, PortRequest, PortStatus}};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Selectable, Sizable, WindowExt, alert::Alert, button::{ButtonGroup, ButtonVariants}, dialog::Dialog, h_flex, input::InputState, spinner::Spinner, v_flex,
};
use schema::{loader::Loader, version_manifest::{MinecraftVersionManifest, MinecraftVersionType}};
use ustr::Ustr;

use crate::component::controls::{Button, Checkbox, Input};
use crate::{
    component::{error_alert::ErrorAlert, pack_contents::{hint, row}, select::{Select, SelectState}},
    entity::{DataEntities, instance::InstanceEntry, metadata::{AsMetadataResult, FrontendMetadata, FrontendMetadataResult, FrontendMetadataState}},
    get_unique_instance_name, icon::UnluckyIcon, interface_config::InterfaceConfig, is_valid_instance_name, labelled, modals::generic,
    pages::{instance::backups_subpage::describe_failure, instances_page::VersionList},
};

const LOADERS: [Loader; 5] = [Loader::Vanilla, Loader::Fabric, Loader::Forge, Loader::NeoForge, Loader::Quilt];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    /// Files that work with the new version
    Available,
    Unavailable,
}

impl Section {
    fn of(file: &PortFile) -> Self {
        match file.status {
            PortStatus::Fits | PortStatus::Found { .. } => Self::Available,
            _ => Self::Unavailable,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Unavailable => "unavailable",
        }
    }
}

enum State {
    /// The version and mod loader are still being chosen
    Choosing,
    Loading,
    Failed(SharedString),
    Ready {
        plan: PortPlan,
        /// Whether each file of the plan is kept
        keep: Vec<bool>,
    },
}

struct PortInstanceModal {
    instance_id: InstanceID,
    instance_name: SharedString,
    instance_names: Vec<SharedString>,
    backend_handle: BackendHandle,
    versions: Entity<FrontendMetadataState>,
    error_loading_versions: Option<SharedString>,
    version_dropdown: Entity<SelectState<VersionList>>,
    name_input: Entity<InputState>,
    default_name: SharedString,
    loader: Loader,
    /// The version and mod loader that the state is for
    checked: Option<(SharedString, Loader)>,
    /// Cancelled when the dialog is closed or something else is chosen
    loading: ModalAction,
    state: State,
    expanded: BTreeSet<Section>,
    _subscriptions: [Subscription; 3],
}

impl Drop for PortInstanceModal {
    fn drop(&mut self) {
        self.loading.request_cancel.cancel();
    }
}

impl PortInstanceModal {
    fn new(instance: &Entity<InstanceEntry>, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instance_names = data.instances.read(cx).entries.iter().map(|(_, instance)| instance.read(cx).name.clone()).collect();
        let (instance_id, instance_name, current_version, loader) = {
            let instance = instance.read(cx);
            (instance.id, instance.name.clone(), instance.configuration.minecraft_version, instance.configuration.loader)
        };

        let version_dropdown = cx.new(|cx| SelectState::new(VersionList::default(), None, window, cx).searchable(true));
        let versions = FrontendMetadata::request(&data.metadata, bridge::meta::MetadataRequest::MinecraftVersionManifest, cx);
        let name_input = cx.new(|cx| InputState::new(window, cx));

        let subscriptions = [
            cx.observe_in(&versions, window, move |this, _, window, cx| this.show_versions(current_version, window, cx)),
            cx.observe_in(&version_dropdown, window, |this, _, window, cx| this.choice_changed(window, cx)),
            cx.observe(&name_input, |_, _, cx| cx.notify()),
        ];

        let mut this = Self {
            instance_id,
            instance_name,
            instance_names,
            backend_handle: data.backend_handle.clone(),
            versions,
            error_loading_versions: None,
            version_dropdown,
            name_input,
            default_name: SharedString::default(),
            loader,
            checked: None,
            loading: ModalAction::default(),
            state: State::Choosing,
            expanded: BTreeSet::from([Section::Unavailable]),
            _subscriptions: subscriptions,
        };
        this.show_versions(current_version, window, cx);
        this
    }

    fn show_versions(&mut self, current_version: Ustr, window: &mut Window, cx: &mut Context<Self>) {
        let result: FrontendMetadataResult<MinecraftVersionManifest> = self.versions.read(cx).result();
        let (versions, latest) = match result {
            FrontendMetadataResult::Loading => return,
            FrontendMetadataResult::Error(error, _) => {
                self.error_loading_versions = Some(error);
                cx.notify();
                return;
            },
            FrontendMetadataResult::Loaded(manifest) => {
                let show_snapshots = InterfaceConfig::get(cx).show_snapshots_in_create_instance;
                let versions = manifest.versions.iter()
                    .filter(|version| show_snapshots || version.id == current_version || !matches!(version.r#type, MinecraftVersionType::Snapshot))
                    .map(|version| SharedString::from(version.id.as_str()))
                    .collect::<Vec<_>>();
                (versions, SharedString::from(manifest.latest.release.as_str()))
            },
        };
        self.error_loading_versions = None;
        self.version_dropdown.update(cx, |dropdown, cx| {
            let selected = dropdown.selected_value().cloned().filter(|selected| versions.contains(selected)).unwrap_or(latest);
            dropdown.set_items(VersionList { versions: versions.clone(), matched_versions: versions }, window, cx);
            dropdown.set_selected_value(&selected, window, cx);
            cx.notify();
        });
        self.choice_changed(window, cx);
    }

    fn version(&self, cx: &App) -> Option<SharedString> {
        self.version_dropdown.read(cx).selected_value().cloned()
    }

    fn choice_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(version) = self.version(cx) else { return };

        let names = self.instance_names.iter().map(|name| name.as_str()).collect::<Vec<_>>();
        let default_name = SharedString::from(get_unique_instance_name(&format!("{} {version}", self.instance_name), &names));
        if default_name != self.default_name {
            self.default_name = default_name.clone();
            self.name_input.update(cx, |input, cx| input.set_placeholder(default_name, window, cx));
        }

        // What was found is only right for the version that was checked
        if self.checked.as_ref().is_some_and(|checked| *checked != (version, self.loader)) {
            self.loading.request_cancel.cancel();
            self.checked = None;
            self.state = State::Choosing;
        }
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.version(cx) else { return };
        let checked = Some((version.clone(), self.loader));
        self.checked = checked.clone();
        self.state = State::Loading;
        self.loading = ModalAction::default();

        let (channel, receiver) = tokio::sync::oneshot::channel();
        self.backend_handle.send(MessageToBackend::PlanInstancePort {
            id: self.instance_id,
            minecraft_version: version.as_str().into(),
            loader: self.loader,
            channel,
            modal_action: self.loading.clone(),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            _ = this.update(cx, |this, cx| {
                if this.checked != checked {
                    return;
                }
                this.state = match result {
                    Ok(Ok(plan)) => State::Ready { keep: plan.files.iter().map(PortFile::keep_by_default).collect(), plan },
                    Ok(Err(failure)) => State::Failed(describe_failure(Some(failure)).into()),
                    Err(_) => State::Failed(describe_failure(None).into()),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn name(&self, cx: &App) -> SharedString {
        let name = self.name_input.read(cx).value();
        if name.is_empty() { self.default_name.clone() } else { name }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let State::Ready { plan, keep } = &self.state else { return };
        let Some((version, loader)) = self.checked.clone() else { return };
        let request = PortRequest {
            name: self.name(cx).as_str().into(),
            minecraft_version: version.as_str().into(),
            loader,
            files: plan.files.iter().cloned().zip(keep.iter().copied()).collect(),
        };
        let (id, backend_handle) = (self.instance_id, self.backend_handle.clone());
        let modal_action = ModalAction::default();

        window.close_dialog(cx);
        generic::show_modal(window, cx, t::instance::port::progress().into(), t::instance::port::error().into(), modal_action.clone());
        backend_handle.send(MessageToBackend::PortInstance { id, request, modal_action });
    }

    fn render_section(&self, section: Section, title: &'static str, note: &'static str, cx: &mut Context<Self>) -> Option<Div> {
        let State::Ready { plan, keep } = &self.state else { return None };
        let files = plan.files.iter().enumerate().filter(|(_, file)| Section::of(file) == section).collect::<Vec<_>>();
        if files.is_empty() {
            return None;
        }
        let count = files.iter().filter(|(index, _)| keep[*index]).count();
        let indices = files.iter().map(|(index, _)| *index).collect::<Vec<_>>();
        let is_expanded = self.expanded.contains(&section);

        let header = h_flex()
            .w_full()
            .justify_between()
            .child(Checkbox::new(section.id())
                .checked(count == files.len())
                .label(format!("{title} ({count}/{})", files.len()))
                .on_click(cx.listener(move |this, value: &bool, _, cx| {
                    if let State::Ready { keep, .. } = &mut this.state {
                        for index in &indices {
                            keep[*index] = *value;
                        }
                    }
                    cx.notify();
                })))
            .child(Button::new(SharedString::from(format!("toggle-{}", section.id())))
                .ghost()
                .small()
                .label(if is_expanded { t::share::hide() } else { t::share::show() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.expanded.remove(&section) {
                        this.expanded.insert(section);
                    }
                    cx.notify();
                })));

        let mut rows = v_flex().w_full().gap_1().pl_6();
        if is_expanded {
            for (index, file) in files {
                let checkbox = Checkbox::new(("port-file", index))
                    .checked(keep[index])
                    .label(SharedString::from(&file.name))
                    .on_click(cx.listener(move |this, value: &bool, _, cx| {
                        if let State::Ready { keep, .. } = &mut this.state {
                            keep[index] = *value;
                        }
                        cx.notify();
                    }));
                rows = rows.child(row(checkbox, describe_file(file), cx));
            }
        }
        Some(v_flex().w_full().gap_1().child(header).child(hint(note, cx).pl_6()).child(rows))
    }

    fn render_plan(&self, plan: &PortPlan, cx: &mut Context<Self>) -> Div {
        let shared = plan.shared_folders.iter().map(|folder| describe_folder(*folder)).collect::<Vec<_>>().join(", ");
        v_flex()
            .w_full()
            .gap_3()
            .when(plan.shares_worlds, |this| {
                this.child(Alert::warning("shares-worlds", t::instance::port::shares_worlds()).icon(UnluckyIcon::TriangleAlert))
            })
            .when(!shared.is_empty(), |this| this.child(hint(t::instance::port::shared_folders(&shared), cx)))
            .when(plan.files.is_empty(), |this| this.child(hint(t::instance::port::no_files(), cx)))
            .children(self.render_section(Section::Unavailable, t::instance::port::unavailable(), t::instance::port::unavailable_hint(), cx))
            .children(self.render_section(Section::Available, t::instance::port::available(), t::instance::port::available_hint(), cx))
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let name = self.name(cx);
        let name_invalid = !is_valid_instance_name(&name) || self.instance_names.contains(&name);
        let has_version = self.version(cx).is_some();

        let loader_buttons = ButtonGroup::new("loader")
            .outline()
            .children(LOADERS.map(|loader| Button::new(loader.pretty_name()).label(loader.pretty_name()).selected(self.loader == loader).into_inner()))
            .on_click(cx.listener(|this, selected: &Vec<usize>, window, cx| {
                if let Some(loader) = selected.first().and_then(|index| LOADERS.get(*index)) {
                    this.loader = *loader;
                    this.choice_changed(window, cx);
                }
            }));

        let contents = match &self.state {
            State::Choosing => hint(t::instance::port::description(), cx).into_any_element(),
            State::Loading => h_flex().gap_2().child(Spinner::new()).child(t::instance::port::checking()).into_any_element(),
            State::Failed(error) => ErrorAlert::new(t::instance::port::error_checking().into(), error.clone()).into_any_element(),
            State::Ready { plan, .. } => self.render_plan(plan, cx).into_any_element(),
        };

        let body = v_flex()
            .w_full()
            .gap_3()
            .children(self.error_loading_versions.clone().map(|error| ErrorAlert::new(t::instance::versions_loading::error().into(), error)))
            .child(labelled(t::instance::name(), Input::new(&self.name_input).when(name_invalid, |this| this.border_color(cx.theme().danger))))
            .child(labelled(t::instance::version(), Select::new(&self.version_dropdown)
                .disabled(!has_version)
                .placeholder(t::instance::versions_loading::game_versions())
                .search_placeholder(t::common::search())))
            .child(labelled(t::instance::modloader(), loader_buttons))
            .child(contents);

        let confirm = if matches!(self.state, State::Ready { .. }) {
            Button::new("create").label(t::instance::port::create()).disabled(name_invalid)
                .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))
        } else {
            Button::new("check").label(t::instance::port::check()).disabled(!has_version || matches!(self.state, State::Loading))
                .on_click(cx.listener(|this, _, _, cx| this.check(cx)))
        };

        dialog
            .w(px(760.))
            .overlay_closable(false)
            .title(t::instance::port::title())
            .child(div().id("port-scroll").max_h(px(520.)).overflow_y_scroll().child(body))
            .footer(h_flex()
                .gap_2()
                .child(Button::new("cancel").label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(confirm.primary()))
    }
}

fn describe_folder(folder: ContentFolder) -> &'static str {
    match folder {
        ContentFolder::Mods => t::instance::content::mods(),
        ContentFolder::ResourcePacks => t::instance::content::resourcepacks(),
        ContentFolder::Shaders => t::instance::content::shaders(),
    }
}

fn describe_file(file: &PortFile) -> SharedString {
    let mut details = Vec::<Arc<str>>::new();
    if file.folder != ContentFolder::Mods {
        details.push(describe_folder(file.folder).into());
    }
    if file.is_dependency {
        details.push(t::instance::port::dependency().into());
    }
    if !file.enabled {
        details.push(t::share::disabled().into());
    }
    details.push(match &file.status {
        PortStatus::Fits => t::instance::port::status::fits().into(),
        PortStatus::Found { version, .. } => format!("{} → {version}", file.version).into(),
        PortStatus::OnlyOtherLoader => t::instance::port::status::other_loader().into(),
        PortStatus::NoVersion => t::instance::port::status::no_version().into(),
        PortStatus::Blocked => t::instance::port::status::blocked().into(),
        PortStatus::UnknownSource => t::instance::port::status::unknown().into(),
        PortStatus::Failed => t::instance::port::status::failed().into(),
    });
    details.join(" · ").into()
}

pub fn open_port_instance(instance: &Entity<InstanceEntry>, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| PortInstanceModal::new(instance, data, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| state.update(cx, |state, cx| state.render(dialog, cx)));
}
