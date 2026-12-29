use std::{cell::Cell, path::Path, rc::Rc, sync::Arc};

use bridge::{
    handle::BackendHandle, instance::InstanceID, message::{EmbeddedOrRaw, MessageToBackend, WorldBackupReason}, meta::MetadataRequest, modal_action::ModalAction
};
use gpui::{prelude::*, *};
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox, Input, NumberInput, Switch, Textarea};
use crate::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, IndexPath, StyledExt, Theme, button::ButtonVariants, h_flex, input::{InputEvent, InputState, NumberInputEvent, TextareaState}, notification::NotificationType, scroll::ScrollableElement, skeleton::Skeleton, tooltip::Tooltip, v_flex
};
use schema::{fabric_loader_manifest::FabricLoaderManifest, forge::{ForgeMavenManifest, NeoforgeMavenManifest}, instance::{GithubLink, AUTO_LIBRARY_PATH_GLFW, AUTO_LIBRARY_PATH_OPENAL, InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration, InstanceSystemLibrariesConfiguration, InstanceWrapperCommandConfiguration, LwjglLibraryPath, UpdateChannel}, loader::Loader, quilt::QuiltLoaderManifest, version_manifest::MinecraftVersionManifest};
#[cfg(target_os = "linux")]
use schema::instance::InstanceLinuxWrapperConfiguration;
use strum::IntoEnumIterator;
use uuid::Uuid;

use crate::{
	component::{named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, path_label::PathLabel, section},
	entity::{DataEntities, account::{AccountEntries, AccountExt}, instance::InstanceEntry, metadata::{AsMetadataResult, FrontendMetadata, FrontendMetadataResult, FrontendMetadataState, TypelessFrontendMetadataResult}},
	icon::UnluckyIcon, interface_config::InterfaceConfig, notifications::notify, pages::{instance::backups_subpage::describe_failure, instances_page::VersionList, syncing_page::open_question}, png_render_cache,
};

#[derive(PartialEq, Eq)]
enum NewNameChangeState {
    NoChange,
    InvalidName,
    Pending,
}

pub struct InstanceSettingsSubpage {
    data: DataEntities,
    instance: Entity<InstanceEntry>,
    instance_id: InstanceID,
    new_name_input_state: Entity<InputState>,
    version_state: TypelessFrontendMetadataResult,
    version_select_state: Entity<SelectState<VersionList>>,
    account_items: Entity<SelectState<NamedDropdown<Uuid>>>,
    loader: Loader,
    loader_select_state: Entity<SelectState<Vec<&'static str>>>,
    loader_versions_state: TypelessFrontendMetadataResult,
    loader_version_select_state: Entity<SelectState<SearchableVec<&'static str>>>,
    loader_version_latest_string: &'static str,
    update_channel_select_state: Entity<SelectState<NamedDropdown<UpdateChannel>>>,
    disable_file_syncing: bool,
    sandbox_available: bool,
    sandbox: bool,
    is_modpack: bool,
    has_github_token: bool,

    memory_override_enabled: bool,
    memory_min_input_state: Entity<InputState>,
    memory_max_input_state: Entity<InputState>,
    wrapper_command_enabled: bool,
    wrapper_command_input_state: Entity<TextareaState>,
    jvm_flags_enabled: bool,
    jvm_flags_input_state: Entity<TextareaState>,
    jvm_binary_enabled: bool,
    jvm_binary_path: Option<PathLabel>,

    instance_root_label: PathLabel,

    override_glfw_enabled: bool,
    override_glfw_path: Option<PathLabel>,
    override_openal_enabled: bool,
    override_openal_path: Option<PathLabel>,

    #[cfg(target_os = "linux")]
    use_mangohud: bool,
    #[cfg(target_os = "linux")]
    use_gamemode: bool,
    #[cfg(target_os = "linux")]
    use_discrete_gpu: bool,
    #[cfg(target_os = "linux")]
    disable_gl_threaded_optimizations: bool,
    #[cfg(target_os = "linux")]
    mangohud_available: bool,
    #[cfg(target_os = "linux")]
    gamemode_available: bool,
    new_name_change_state: NewNameChangeState,
    icon: Option<EmbeddedOrRaw>,
    backend_handle: BackendHandle,
    _observe_minecraft_version_subscription: Option<Subscription>,
    _minecraft_version_retry_task: Task<()>,
    _observe_loader_version_subscription: Option<Subscription>,
    _loader_version_retry_task: Task<()>,
    _select_file_task: Task<()>,
}

impl InstanceSettingsSubpage {
    pub fn new(
        instance: &Entity<InstanceEntry>,
        data: &DataEntities,
        backend_handle: BackendHandle,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let entry = instance.read(cx);
        let instance_id = entry.id;
        let instance_name = entry.name.clone();
        let loader = entry.configuration.loader;
        let loader_version_latest_string = t::common::latest();
        let preferred_loader_version = entry.configuration.preferred_loader_version.map(|s| s.as_str()).unwrap_or(loader_version_latest_string);
        let update_channel = entry.configuration.update_channel;
        let account = entry.configuration.preferred_account;
        let disable_file_syncing = entry.configuration.disable_file_syncing;
        let sandbox = entry.configuration.sandbox;
        let is_modpack = entry.configuration.is_modpack;

        let sandbox_available = if cfg!(target_os = "linux") {
            command::is_command_available("bwrap") && command::is_command_available("xdg-dbus-proxy")
        } else {
            true
        };

        let memory = entry.configuration.memory.unwrap_or_default();
        let wrapper_command = entry.configuration.wrapper_command.clone().unwrap_or_default();
        let jvm_flags = entry.configuration.jvm_flags.clone().unwrap_or_default();
        let jvm_binary = entry.configuration.jvm_binary.clone().unwrap_or_default();
        #[cfg(target_os = "linux")]
        let linux_wrapper = entry.configuration.linux_wrapper.unwrap_or_default();
        let system_libraries = entry.configuration.system_libraries.clone().unwrap_or_default();

        let instance_root_label = PathLabel::new(entry.root_path.clone(), true);

        let icon = if let Some(raw) = entry.icon.clone() {
            Some(EmbeddedOrRaw::Raw(raw))
        } else if let Some(embedded) = entry.configuration.instance_fallback_icon {
            Some(EmbeddedOrRaw::Embedded(embedded.as_str().into()))
        } else {
            None
        };

        let glfw_path = system_libraries.glfw.get_or_auto(&*AUTO_LIBRARY_PATH_GLFW);
        let openal_path = system_libraries.openal.get_or_auto(&*AUTO_LIBRARY_PATH_OPENAL);

        let new_name_input_state = cx.new(|cx| {
            InputState::new(window, cx).default_value(instance_name)
        });
        cx.subscribe(&new_name_input_state, Self::on_new_name_input).detach();

        let version_select_state = cx.new(|cx| SelectState::new(VersionList::default(), None, window, cx).searchable(true));
        cx.subscribe_in(&version_select_state, window, Self::on_minecraft_version_selected).detach();

        let hide_usernames = InterfaceConfig::get(cx).hide_usernames;

        let account_items = cx.new(|cx| {
            let accounts = &data.accounts.read(cx).accounts;
            let mut account_items = Vec::with_capacity(accounts.len());
            let mut selected = None;
            for (index, loop_account) in accounts.iter().enumerate() {
                account_items.push(NamedDropdownItem {
                    name: DropdownName::new(loop_account.username(hide_usernames)),
                    item: loop_account.uuid,
                });
                if let Some(preferred_account) = account && loop_account.uuid == preferred_account {
                    selected = Some(IndexPath::new(index));
                }
           	}

            SelectState::new(NamedDropdown::new(account_items), selected, window, cx).searchable(true)
        });
        cx.observe_in(&data.accounts, window, |page, accounts, window, cx| {
            page.update_account_list(accounts, window, cx);
        }).detach();
        cx.subscribe(&account_items, Self::on_account_selected).detach();

        let loader_select_state = cx.new(|cx| {
            let loaders = Loader::iter()
                .map(|l| l.pretty_name())
                .collect();
            let mut state = SelectState::new(loaders, None, window, cx);
            state.set_selected_value(&loader.pretty_name(), window, cx);
            state
        });
        cx.subscribe_in(&loader_select_state, window, Self::on_loader_selected).detach();

        cx.observe_in(instance, window, |page, instance, window, cx| {
            let entry = instance.read(cx);
            page.instance_root_label = PathLabel::new(entry.root_path.clone(), true);
            page.icon = if let Some(raw) = entry.icon.clone() {
                Some(EmbeddedOrRaw::Raw(raw))
            } else if let Some(embedded) = entry.configuration.instance_fallback_icon {
                Some(EmbeddedOrRaw::Embedded(embedded.as_str().into()))
            } else {
                None
            };
            if page.loader_version_select_state.read(cx).selected_index(cx).is_none() {
                let version = entry.configuration.preferred_loader_version.map(|s| s.as_str()).unwrap_or(loader_version_latest_string);
                page.loader_version_select_state.update(cx, |select_state, cx| {
                    select_state.set_selected_value(&version, window, cx);
                });
            }
        }).detach();

        let loader_version_select_state = cx.new(|cx| {
            let mut select_state = SelectState::new(SearchableVec::new(vec![]), None, window, cx).searchable(true);
            select_state.set_selected_value(&preferred_loader_version, window, cx);
            select_state
        });
        cx.subscribe(&loader_version_select_state, Self::on_loader_version_selected).detach();

        let update_channel_items = vec![
            NamedDropdownItem { name: DropdownName::translated(t::instance::update_channel::release), item: UpdateChannel::Release },
            NamedDropdownItem { name: DropdownName::translated(t::instance::update_channel::beta), item: UpdateChannel::Beta },
            NamedDropdownItem { name: DropdownName::translated(t::instance::update_channel::alpha), item: UpdateChannel::Alpha },
        ];
        let update_channel_select_state = NamedDropdown::create_and_select(update_channel_items, update_channel, window, cx);
        cx.subscribe(&update_channel_select_state, Self::on_update_channel_selected).detach();

        let memory_min_input_state = cx.new(|cx| {
            InputState::new(window, cx).default_value(memory.min.to_string())
        });
        cx.subscribe_in(&memory_min_input_state, window, Self::on_memory_step).detach();
        cx.subscribe(&memory_min_input_state, Self::on_memory_changed).detach();
        let memory_max_input_state = cx.new(|cx| {
            InputState::new(window, cx).default_value(memory.max.to_string())
        });
        cx.subscribe_in(&memory_max_input_state, window, Self::on_memory_step).detach();
        cx.subscribe(&memory_max_input_state, Self::on_memory_changed).detach();

        let wrapper_command_input_state = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(1, 8).default_value(wrapper_command.flags)
        });
        cx.subscribe(&wrapper_command_input_state, Self::on_wrapper_command_changed).detach();

        let jvm_flags_input_state = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(1, 8).default_value(jvm_flags.flags)
        });
        cx.subscribe(&jvm_flags_input_state, Self::on_jvm_flags_changed).detach();

        let mut page = Self {
            data: data.clone(),
            instance: instance.clone(),
            instance_id,
            new_name_input_state,
            version_state: TypelessFrontendMetadataResult::Loading,
            version_select_state,
            account_items,
            loader,
            loader_select_state,
            loader_version_select_state,
            loader_version_latest_string,
            update_channel_select_state,
            disable_file_syncing,
            sandbox_available,
            sandbox,
            is_modpack,
            has_github_token: false,
            memory_override_enabled: memory.enabled,
            memory_min_input_state,
            memory_max_input_state,
            wrapper_command_enabled: wrapper_command.enabled,
            wrapper_command_input_state,
            jvm_flags_enabled: jvm_flags.enabled,
            jvm_flags_input_state,
            jvm_binary_enabled: jvm_binary.enabled,
            jvm_binary_path: jvm_binary.path.clone().map(|path| PathLabel::new(path, false)),
            override_glfw_enabled: system_libraries.override_glfw,
            override_glfw_path: glfw_path.map(|path| PathLabel::new(path, false)),
            override_openal_enabled: system_libraries.override_openal,
            override_openal_path: openal_path.map(|path| PathLabel::new(path, false)),
            instance_root_label,
            #[cfg(target_os = "linux")]
            use_mangohud: linux_wrapper.use_mangohud,
            #[cfg(target_os = "linux")]
            use_gamemode: linux_wrapper.use_gamemode,
            #[cfg(target_os = "linux")]
            use_discrete_gpu: linux_wrapper.use_discrete_gpu,
            #[cfg(target_os = "linux")]
            disable_gl_threaded_optimizations: linux_wrapper.disable_gl_threaded_optimizations,
            #[cfg(target_os = "linux")]
            mangohud_available: command::is_command_available("mangohud"),
            #[cfg(target_os = "linux")]
            gamemode_available: command::is_command_available("gamemoderun"),
            new_name_change_state: NewNameChangeState::NoChange,
            icon,
            backend_handle,
            loader_versions_state: TypelessFrontendMetadataResult::Loading,
            _observe_minecraft_version_subscription: None,
            _minecraft_version_retry_task: Task::ready(()),
            _observe_loader_version_subscription: None,
            _loader_version_retry_task: Task::ready(()),
            _select_file_task: Task::ready(()),
        };
        page.update_minecraft_versions(window, cx);
        page.update_loader_versions(window, cx);

        let (channel, receiver) = tokio::sync::oneshot::channel();
        page.backend_handle.send(MessageToBackend::HasGithubToken { channel });
        cx.spawn(async move |page, cx| {
            let has_github_token = receiver.await.unwrap_or(false);
            _ = page.update(cx, |page, cx| {
                page.has_github_token = has_github_token;
                cx.notify();
            });
        }).detach();
        page
    }
}

impl InstanceSettingsSubpage {
    fn update_minecraft_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let minecraft_versions = FrontendMetadata::request(&self.data.metadata, MetadataRequest::MinecraftVersionManifest, cx);

        self._observe_minecraft_version_subscription = Some(cx.observe_in(&minecraft_versions, window, |page,minecraft_versions, window, cx| {
            page.process_minecraft_version_metadata(minecraft_versions, window, cx);
            cx.notify();
        }));
        self.process_minecraft_version_metadata(minecraft_versions, window, cx);
    }

    fn process_minecraft_version_metadata(&mut self, minecraft_versions: Entity<FrontendMetadataState>, window: &mut Window, cx: &mut Context<Self>) {
        self._minecraft_version_retry_task = Task::ready(());

        let result: FrontendMetadataResult<MinecraftVersionManifest> = minecraft_versions.read(cx).result();
        let versions = match &result {
            FrontendMetadataResult::Loading => {
                Vec::new()
            },
            FrontendMetadataResult::Error(_, alive) => {
                if let Some(alive) = alive.clone() {
                    self._minecraft_version_retry_task = cx.spawn_in(window, async move |page, cx| {
                        alive.await_notification().await;
                        _ = page.update_in(cx, |page, window, cx| {
                            page.update_minecraft_versions(window, cx);
                            cx.notify();
                        });
                    });
                }
                Vec::new()
            },
            FrontendMetadataResult::Loaded(manifest) => {
                manifest.versions.iter().map(|v| SharedString::from(v.id.as_str())).collect()
            },
        };
        self.version_state = result.as_typeless();

        let current_version = self.instance.read(cx).configuration.minecraft_version;

        self.version_select_state.update(cx, |dropdown, cx| {
            let mut to_select = None;

            if let Some(last_selected) = dropdown.selected_value().cloned()
                && versions.contains(&last_selected)
            {
                to_select = Some(last_selected);
            }

            if to_select.is_none()
                && versions.contains(&SharedString::new_static(current_version.as_str()))
            {
                to_select = Some(SharedString::new_static(current_version.as_str()));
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

    fn update_loader_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._observe_loader_version_subscription = None;
        self.loader_versions_state = TypelessFrontendMetadataResult::Loaded;
        self._loader_version_retry_task = Task::ready(());

        let latest_str = self.loader_version_latest_string;
        let loader_versions = match self.loader {
            Loader::Vanilla => {
                vec![""]
            },
            Loader::Fabric => {
                self.update_loader_versions_for_loader(MetadataRequest::FabricLoaderManifest, move |manifest: &FabricLoaderManifest| {
                    std::iter::once(latest_str)
                        .chain(manifest.0.iter().map(|s| s.version.as_str()))
                        .collect()
                }, window, cx)
            },
            Loader::Quilt => {
                self.update_loader_versions_for_loader(MetadataRequest::QuiltLoaderManifest, move |manifest: &QuiltLoaderManifest| {
                    std::iter::once(latest_str)
                        .chain(manifest.0.iter().map(|s| s.version.as_str()))
                        .collect()
                }, window, cx)
            },
            Loader::Forge => {
                self.update_loader_versions_for_loader(MetadataRequest::ForgeMavenManifest, move |manifest: &ForgeMavenManifest| {
                    std::iter::once(latest_str)
                        .chain(manifest.0.iter().map(|s| s.as_str()))
                        .collect()
                }, window, cx)
            },
            Loader::NeoForge => {
                self.update_loader_versions_for_loader(MetadataRequest::NeoforgeMavenManifest, move |manifest: &NeoforgeMavenManifest| {
                    std::iter::once(latest_str)
                        .chain(manifest.0.iter().map(|s| s.as_str()))
                        .collect()
                }, window, cx)
            },
        };

        let preferred_loader_version = self.instance.read(cx).configuration.preferred_loader_version
            .map(|s| s.as_str())
            .unwrap_or(latest_str);
        self.loader_version_select_state.update(cx, move |select_state, cx| {
            select_state.set_items(SearchableVec::new(loader_versions), window, cx);
            select_state.set_selected_value(&preferred_loader_version, window, cx);
        });
    }

    fn update_loader_versions_for_loader<T>(
        &mut self,
        request: MetadataRequest,
        items_fn: impl Fn(&T) -> Vec<&'static str> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>
    ) -> Vec<&'static str>
    where
        FrontendMetadataState: AsMetadataResult<T>,
    {
        let request = FrontendMetadata::request(&self.data.metadata, request, cx);

        let result: FrontendMetadataResult<T> = request.read(cx).result();
        let items = match &result {
            FrontendMetadataResult::Loading => vec![],
            FrontendMetadataResult::Loaded(manifest) => (items_fn)(&manifest),
            FrontendMetadataResult::Error(_, alive) => {
                if let Some(alive) = alive.clone() {
                    self._loader_version_retry_task = cx.spawn_in(window, async move |page, cx| {
                        alive.await_notification().await;
                        _ = page.update_in(cx, |page, window, cx| {
                            page.update_loader_versions(window, cx);
                            cx.notify();
                        });
                    });
                }
                vec![]
            },
        };
        self.loader_versions_state = result.as_typeless();
        self._observe_loader_version_subscription = Some(cx.observe_in(&request, window, move |page, _, window, cx| {
            page.update_loader_versions(window, cx);
        }));
        items
    }

    fn update_account_list(&mut self, accounts: Entity<AccountEntries>, window: &mut Window, cx: &mut Context<Self>) {
        let hide_usernames = InterfaceConfig::get(cx).hide_usernames;

        let list = accounts.read(cx).accounts
            .iter().map(|account| NamedDropdownItem {
                name: DropdownName::new(account.username(hide_usernames)),
                item: account.uuid,
            }).collect::<Vec<NamedDropdownItem<Uuid>>>();

        self.account_items.update(cx, move |items, cx| {
            items.set_items(NamedDropdown::new(list), window, cx);
        })
    }

    pub fn on_new_name_input(
        &mut self,
        state: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::Change = event {
            let new_name = state.read(cx).value();
            if new_name.is_empty() {
                self.new_name_change_state = NewNameChangeState::NoChange;
                return;
            }

            let instance = self.instance.read(cx);
            if instance.name == new_name {
                self.new_name_change_state = NewNameChangeState::NoChange;
                return;
            }

            if !crate::is_valid_instance_name(new_name.as_str()) {
                self.new_name_change_state = NewNameChangeState::InvalidName;
                return;
            }

            self.new_name_change_state = NewNameChangeState::Pending;
        }
    }

    pub fn on_minecraft_version_selected(
        &mut self,
        state: &Entity<SelectState<VersionList>>,
        event: &SelectEvent<VersionList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;

        let Some(value) = value else {
            return;
        };

        let current = SharedString::new_static(self.instance.read(cx).configuration.minecraft_version.as_str());
        if *value == current {
            return;
        }
        // The versions are listed newest first
        let is_older = match FrontendMetadata::request(&self.data.metadata, MetadataRequest::MinecraftVersionManifest, cx).read(cx).result() {
            FrontendMetadataResult::Loaded(manifest) => Self::is_older_version(manifest, value, &current),
            _ => false,
        };
        // Shows the old version until the change was accepted
        state.update(cx, |select, cx| select.set_selected_value(&current, window, cx));
        self.confirm_version_change(value.clone(), current, is_older, window, cx);
    }

    fn is_older_version(manifest: &MinecraftVersionManifest, version: &str, than: &str) -> bool {
        let position = |id: &str| manifest.versions.iter().position(|version| version.id.as_str() == id);
        position(version) > position(than)
    }

    fn confirm_version_change(&mut self, version: SharedString, current: SharedString, is_older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity();
        let back_up = Rc::new(Cell::new(true));
        let has_mods = self.instance.read(cx).configuration.loader != Loader::Vanilla;
        open_question(
            t::instance::change_version::title(&version).into(), t::instance::change_version::accept().into(), is_older, || true,
            {
                let back_up = back_up.clone();
                move |_, cx| {
                    let theme = cx.theme();
                    let worlds = if is_older { t::instance::change_version::older(&current) } else { t::instance::change_version::newer(&current) };
                    v_flex().gap_3().text_sm()
                        .child(div().when(is_older, |this| this.text_color(theme.warning)).child(worlds))
                        .when(has_mods, |this| this.child(t::instance::change_version::mods(&current)))
                        .child(Checkbox::new("back-up").label(t::instance::change_version::back_up()).checked(back_up.get()).on_click({
                            let back_up = back_up.clone();
                            move |checked, window, _| {
                                back_up.set(*checked);
                                window.refresh();
                            }
                        }))
                        .into_any_element()
                }
            },
            move |window, cx| page.update(cx, |page, cx| page.change_version(version.clone(), back_up.get(), window, cx)),
            window, cx,
        );
    }

    /// The version stays as it is if the worlds couldn't be backed up
    fn change_version(&mut self, version: SharedString, back_up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.instance_id;
        let backend_handle = self.backend_handle.clone();
        cx.spawn_in(window, async move |page, cx| {
            if back_up {
                let (channel, receive) = tokio::sync::oneshot::channel();
                backend_handle.send(MessageToBackend::CreateWorldBackups { id, world: None, reason: WorldBackupReason::BeforeVersionChange, channel });
                let failure = match receive.await {
                    Ok(Ok(_)) => None,
                    Ok(Err(failure)) => Some(describe_failure(Some(failure))),
                    Err(_) => Some(describe_failure(None)),
                };
                if let Some(failure) = failure {
                    _ = cx.update(|window, cx| notify(window, NotificationType::Error, t::instance::change_version::not_changed(&failure), cx));
                    return;
                }
            }
            // Sent even if the page was closed during the backup, the change was accepted already
            backend_handle.send(MessageToBackend::SetInstanceMinecraftVersion { id, version: version.as_str().into() });
            _ = cx.update(|window, cx| notify(window, NotificationType::Success, t::instance::change_version::changed(&version), cx));
            _ = page.update_in(cx, |page, window, cx| {
                page.version_select_state.update(cx, |select, cx| select.set_selected_value(&version, window, cx));
            });
        }).detach();
    }

    pub fn on_account_selected(
    	&mut self,
     	_state: Entity<SelectState<NamedDropdown<Uuid>>>,
     	event: &SelectEvent<NamedDropdown<Uuid>>,
       	_cx: &mut Context<Self>,
    ) {
	   	let SelectEvent::Confirm(value) = event;

		self.backend_handle.send(MessageToBackend::SetInstancePreferredAccount {
			id: self.instance_id,
			account: value.clone(),
		});
    }

    pub fn on_update_channel_selected(
        &mut self,
        _state: Entity<SelectState<NamedDropdown<UpdateChannel>>>,
        event: &SelectEvent<NamedDropdown<UpdateChannel>>,
        _cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;

        let Some(update_channel) = value else {
            return;
        };

        self.backend_handle.send(MessageToBackend::SetInstanceUpdateChannel {
            id: self.instance_id,
            update_channel: *update_channel,
        });
    }

    pub fn on_loader_selected(
        &mut self,
        _state: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;
        let Some(value) = value else {
            return;
        };

        let Some(loader) = Loader::from_name(value) else {
            return;
        };

        if self.loader != loader {
            self.loader = loader;
            self.backend_handle.send(MessageToBackend::SetInstanceLoader {
                id: self.instance_id,
                loader: self.loader,
            });
            self.update_loader_versions(window, cx);
            cx.notify();
        }
    }

    pub fn on_loader_version_selected(
        &mut self,
        _state: Entity<SelectState<SearchableVec<&'static str>>>,
        event: &SelectEvent<SearchableVec<&'static str>>,
        _cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;

        let value = if value == &Some(self.loader_version_latest_string) {
            None
        } else {
            value.clone()
        };

        self.backend_handle.send(MessageToBackend::SetInstancePreferredLoaderVersion {
            id: self.instance_id,
            loader_version: value,
        });
    }

    pub fn on_memory_step(
        &mut self,
        state: &Entity<InputState>,
        event: &NumberInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            NumberInputEvent::Step(step_action) => match step_action {
                gpui_component::input::StepAction::Decrement => {
                    if let Ok(mut value) = state.read(cx).value().parse::<u32>() {
                        value = value.saturating_div(256).saturating_sub(1).saturating_mul(256).max(128);
                        state.update(cx, |input, cx| {
                            input.set_value(value.to_string(), window, cx);
                        })
                    }
                },
                gpui_component::input::StepAction::Increment => {
                    if let Ok(mut value) = state.read(cx).value().parse::<u32>() {
                        value = value.saturating_div(256).saturating_add(1).saturating_mul(256).max(128);
                        state.update(cx, |input, cx| {
                            input.set_value(value.to_string(), window, cx);
                        })
                    }
                },
            },
        }
    }

    pub fn on_memory_changed(
        &mut self,
        _: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::Change = event {
            self.backend_handle.send(MessageToBackend::SetInstanceMemory {
                id: self.instance_id,
                memory: self.get_memory_configuration(cx)
            });
        }
    }

    fn get_memory_configuration(&self, cx: &App) -> InstanceMemoryConfiguration {
        let min = self.memory_min_input_state.read(cx).value().parse::<u32>().unwrap_or(0);
        let max = self.memory_max_input_state.read(cx).value().parse::<u32>().unwrap_or(0);

        InstanceMemoryConfiguration {
            enabled: self.memory_override_enabled,
            min,
            max
        }
    }

    pub fn on_wrapper_command_changed(
        &mut self,
        _: Entity<TextareaState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::Change = event {
            self.backend_handle.send(MessageToBackend::SetInstanceWrapperCommand {
                id: self.instance_id,
                wrapper_command: self.get_wrapper_command_configuration(cx)
            });
        }
    }

    fn get_wrapper_command_configuration(&self, cx: &App) -> InstanceWrapperCommandConfiguration {
        let flags = self.wrapper_command_input_state.read(cx).value();

        InstanceWrapperCommandConfiguration {
            enabled: self.wrapper_command_enabled,
            flags: flags.into(),
        }
    }

    pub fn on_jvm_flags_changed(
        &mut self,
        _: Entity<TextareaState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::Change = event {
            self.backend_handle.send(MessageToBackend::SetInstanceJvmFlags {
                id: self.instance_id,
                jvm_flags: self.get_jvm_flags_configuration(cx)
            });
        }
    }

    fn get_jvm_flags_configuration(&self, cx: &App) -> InstanceJvmFlagsConfiguration {
        let flags = self.jvm_flags_input_state.read(cx).value();

        InstanceJvmFlagsConfiguration {
            enabled: self.jvm_flags_enabled,
            flags: flags.into(),
        }
    }

    fn get_jvm_binary_configuration(&self) -> InstanceJvmBinaryConfiguration {
        InstanceJvmBinaryConfiguration {
            enabled: self.jvm_binary_enabled,
            path: self.jvm_binary_path.as_ref().map(PathLabel::path),
        }
    }

    fn get_system_libraries_configuration(&self) -> InstanceSystemLibrariesConfiguration {
        InstanceSystemLibrariesConfiguration {
            override_glfw: self.override_glfw_enabled,
            glfw: Self::create_lwjgl_library_path(&self.override_glfw_path.as_ref().map(PathLabel::path), &*AUTO_LIBRARY_PATH_GLFW),
            override_openal: self.override_openal_enabled,
            openal: Self::create_lwjgl_library_path(&self.override_openal_path.as_ref().map(PathLabel::path), &*AUTO_LIBRARY_PATH_OPENAL),
        }
    }

    fn create_lwjgl_library_path(path: &Option<Arc<Path>>, auto: &Option<Arc<Path>>) -> LwjglLibraryPath {
        if let Some(path) = path {
            if let Some(auto) = auto && path == auto {
                LwjglLibraryPath::AutoPreferred(path.clone())
            } else {
                LwjglLibraryPath::Explicit(path.clone())
            }
        } else {
            LwjglLibraryPath::Auto
        }
    }

    #[cfg(target_os = "linux")]
    fn get_linux_wrapper_configuration(&self) -> InstanceLinuxWrapperConfiguration {
        InstanceLinuxWrapperConfiguration {
            use_mangohud: self.use_mangohud,
            use_gamemode: self.use_gamemode,
            use_discrete_gpu: self.use_discrete_gpu,
            disable_gl_threaded_optimizations: self.disable_gl_threaded_optimizations
        }
    }

    pub fn select_file(&mut self, message: &'static str, handle: impl FnOnce(&mut Self, Option<Arc<Path>>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(message.into())
        });

        let this_entity = cx.entity();
        self._select_file_task = window.spawn(cx, async move |cx| {
            let Ok(result) = receiver.await else {
                return;
            };
            _ = cx.update_window_entity(&this_entity, move |this, window, cx| {
                match result {
                    Ok(Some(paths)) => {
                        (handle)(this, paths.first().map(|v| v.as_path().into()));
                        cx.notify();
                    },
                    Ok(None) => {},
                    Err(error) => {
                        let error = format!("{}", error);
                        crate::notifications::notify(window, NotificationType::Error, error, cx);
                    },
                }
            });
        });
    }
}

/// A settings row: title and muted description on the left, control on the right.
/// Rows draw their own top divider, so they can be stacked directly under a section header.
fn setting_row(title: impl Into<SharedString>, description: Option<&'static str>, control: impl IntoElement, theme: &Theme) -> Div {
    h_flex()
        .w_full()
        .gap_6()
        .items_center()
        .justify_between()
        .pt_3()
        .border_t_1()
        .border_color(theme.border.opacity(0.6))
        .child(v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(div().font_medium().child(title.into()))
            .when_some(description, |this, description| {
                this.child(div().text_sm().text_color(theme.muted_foreground).child(description))
            }))
        .child(div().flex_none().child(control))
}

/// A [`setting_row`] with a switch, whose details only appear while the switch is on.
fn setting_toggle(title: &'static str, description: &'static str, switch: Switch, details: Option<AnyElement>, theme: &Theme) -> Div {
    v_flex()
        .w_full()
        .gap_3()
        .child(setting_row(title, Some(description), switch, theme))
        .children(details)
}

fn setting_control(control: impl IntoElement) -> Div {
    div().w(px(280.)).child(control)
}

fn setting_error(message: String, theme: &Theme) -> Div {
    div().w(px(280.)).text_sm().text_color(theme.danger).child(message)
}

impl InstanceSettingsSubpage {
    fn render_identity(&mut self, cx: &mut Context<Self>) -> Div {
        const ICON_SIZE: Pixels = px(64.);

        let radius = cx.theme().radius;
        let icon = match self.icon.clone() {
            Some(EmbeddedOrRaw::Embedded(path)) => Icon::default().path(path).size(ICON_SIZE).into_any_element(),
            Some(EmbeddedOrRaw::Raw(data)) => {
                let transform = png_render_cache::ImageTransformation::Resize { width: 64, height: 64 };
                png_render_cache::render_with_transform(data, transform, cx).rounded(radius).size(ICON_SIZE).into_any_element()
            },
            None => Icon::new(UnluckyIcon::Box).size_8().into_any_element(),
        };

        let theme = cx.theme();
        let select_icon = cx.listener(|_, _: &ClickEvent, window, cx| {
            let entity = cx.entity();
            crate::modals::select_icon::open_select_icon(Box::new(move |icon, cx| {
                cx.update_entity(&entity, |this, cx| {
                    this.icon = Some(icon.clone());
                    this.backend_handle.send(MessageToBackend::SetInstanceIcon {
                        id: this.instance_id,
                        icon: Some(icon),
                    });
                    cx.notify();
                });
            }), window, cx);
        });

        section::panel(theme).child(h_flex()
            .w_full()
            .gap_4()
            .items_center()
            .child(div()
                .id("icon")
                .group("instance-icon")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(ICON_SIZE)
                .overflow_hidden()
                .rounded(radius)
                .bg(theme.secondary)
                .cursor_pointer()
                .tooltip(|window, cx| Tooltip::new(t::instance::settings_page::change_icon()).build(window, cx))
                .on_press(select_icon)
                .child(icon)
                .child(div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius)
                    .bg(black().opacity(0.6))
                    .text_color(white())
                    .opacity(0.)
                    .group_hover("instance-icon", |this| this.opacity(1.))
                    .child(Icon::new(UnluckyIcon::Image).size_6())))
            .child(v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::instance::instance_name()))
                .child(h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.new_name_input_state)))
                    .when(self.new_name_change_state == NewNameChangeState::Pending, |this| {
                        this.child(Button::new("setname").primary().icon(UnluckyIcon::Check).label(t::instance::settings_page::save_name()).on_click({
                            let instance = self.instance.clone();
                            let backend_handle = self.backend_handle.clone();
                            let new_name = self.new_name_input_state.read(cx).value();
                            move |_, _, cx| {
                                backend_handle.send(MessageToBackend::RenameInstance {
                                    id: instance.read(cx).id,
                                    name: new_name.as_str().into(),
                                });
                            }
                        }))
                    }))
                .when(self.new_name_change_state == NewNameChangeState::InvalidName, |this| {
                    this.child(div().text_sm().text_color(theme.danger).child(t::instance::invalid_name()))
                })))
    }

    fn render_game(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let skeleton = || Skeleton::new().w_full().h_8().rounded(theme.radius);

        let version = match self.version_state {
            TypelessFrontendMetadataResult::Loading => setting_control(skeleton()),
            TypelessFrontendMetadataResult::Loaded => setting_control(
                Select::new(&self.version_select_state).search_placeholder(t::common::search()).w_full()
            ),
            TypelessFrontendMetadataResult::Error(ref error, ..) => {
                setting_error(format!("{}: {}", t::instance::versions_loading::error(), error), theme)
            },
        };

        let loader_name = match self.loader {
            Loader::Fabric => Some(t::modrinth::category::fabric()),
            Loader::Forge => Some(t::modrinth::category::forge()),
            Loader::NeoForge => Some(t::modrinth::category::neoforge()),
            Loader::Quilt => Some(t::modrinth::category::quilt()),
            Loader::Vanilla => None,
        };
        let loader_version = loader_name.map(|name| {
            let control = match self.loader_versions_state {
                TypelessFrontendMetadataResult::Loading => setting_control(skeleton()),
                TypelessFrontendMetadataResult::Loaded => setting_control(
                    Select::new(&self.loader_version_select_state).search_placeholder(t::common::search()).w_full()
                ),
                TypelessFrontendMetadataResult::Error(ref error, ..) => {
                    setting_error(format!("{}: {}", t::instance::versions_loading::possible_loader_error(), error), theme)
                },
            };
            setting_row(t::instance::loader_version(name), None, control, theme)
        });

        section::panel(theme)
            .child(section::section_header(UnluckyIcon::Box, t::instance::settings_page::game(), None, theme))
            .child(setting_row(t::instance::game_version(), Some(t::instance::settings_page::game_version_desc()), version, theme))
            .child(setting_row(
                t::instance::modloader(),
                Some(t::instance::settings_page::modloader_desc()),
                setting_control(Select::new(&self.loader_select_state).search_placeholder(t::common::search()).w_full()),
                theme,
            ))
            .children(loader_version)
            .child(setting_row(
                t::instance::update_channel::label(),
                Some(t::instance::settings_page::update_channel_desc()),
                setting_control(Select::new(&self.update_channel_select_state).w_full()),
                theme,
            ))
    }

    fn render_performance(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();

        let memory_field = |label: &'static str, state: &Entity<InputState>| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().text_sm().text_color(theme.muted_foreground).child(label))
                .child(NumberInput::new(state).suffix(t::common::size::mib()))
        };
        let memory_details = self.memory_override_enabled.then(|| h_flex()
            .w_full()
            .gap_3()
            .child(memory_field(t::instance::settings_page::memory_min(), &self.memory_min_input_state))
            .child(memory_field(t::instance::settings_page::memory_max(), &self.memory_max_input_state))
            .into_any_element());

        section::panel(theme)
            .child(section::section_header(UnluckyIcon::Cpu, t::instance::settings_page::performance(), None, theme))
            .child(setting_toggle(
                t::instance::settings_page::memory(),
                t::instance::settings_page::memory_desc(),
                Switch::new("memory").checked(self.memory_override_enabled).on_click(cx.listener(|page, value, _, cx| {
                    if page.memory_override_enabled != *value {
                        page.memory_override_enabled = *value;
                        page.backend_handle.send(MessageToBackend::SetInstanceMemory {
                            id: page.instance_id,
                            memory: page.get_memory_configuration(cx)
                        });
                        cx.notify();
                    }
                })),
                memory_details,
                theme,
            ))
            .child(setting_toggle(
                t::instance::settings_page::jvm_flags(),
                t::instance::settings_page::jvm_flags_desc(),
                Switch::new("jvm_flags").checked(self.jvm_flags_enabled).on_click(cx.listener(|page, value, _, cx| {
                    if page.jvm_flags_enabled != *value {
                        page.jvm_flags_enabled = *value;
                        page.backend_handle.send(MessageToBackend::SetInstanceJvmFlags {
                            id: page.instance_id,
                            jvm_flags: page.get_jvm_flags_configuration(cx)
                        });
                        cx.notify();
                    }
                })),
                self.jvm_flags_enabled.then(|| Textarea::new(&self.jvm_flags_input_state).into_any_element()),
                theme,
            ))
            .child(setting_toggle(
                t::instance::settings_page::jvm_binary(),
                t::instance::settings_page::jvm_binary_desc(),
                Switch::new("jvm_binary").checked(self.jvm_binary_enabled).on_click(cx.listener(|page, value, _, cx| {
                    if page.jvm_binary_enabled != *value {
                        page.jvm_binary_enabled = *value;
                        page.backend_handle.send(MessageToBackend::SetInstanceJvmBinary {
                            id: page.instance_id,
                            jvm_binary: page.get_jvm_binary_configuration()
                        });
                        cx.notify();
                    }
                })),
                self.jvm_binary_enabled.then(|| h_flex().w_full().child(PathLabel::button_opt(&self.jvm_binary_path, "select_jvm_binary")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.select_file(t::instance::select_jvm_binary(), |this, path| {
                            this.jvm_binary_path = path.map(|path| PathLabel::new(path, false));
                            this.backend_handle.send(MessageToBackend::SetInstanceJvmBinary {
                                id: this.instance_id,
                                jvm_binary: this.get_jvm_binary_configuration()
                            });
                        }, window, cx);
                    }))).into_any_element()),
                theme,
            ))
    }

    fn render_behaviour(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        // Only offer the sandbox where the platform can support it; elsewhere the row could never be enabled.
        let show_sandbox = cfg!(target_os = "linux") || self.sandbox_available || self.sandbox;

        section::panel(theme)
            .child(section::section_header(UnluckyIcon::SlidersHorizontal, t::instance::settings_page::behaviour(), None, theme))
            .child(setting_row(
                t::instance::settings_page::account(),
                Some(t::instance::settings_page::account_desc()),
                setting_control(Select::new(&self.account_items)
                    .placeholder(t::instance::settings_page::account_default())
                    .search_placeholder(t::common::search())
                    .cleanable(true)
                    .w_full()),
                theme,
            ))
            .child(setting_toggle(
                t::instance::settings_page::modpack(),
                t::instance::settings_page::modpack_desc(),
                Switch::new("is-modpack").checked(self.is_modpack).on_click(cx.listener(|page, value: &bool, _, cx| {
                    page.is_modpack = *value;
                    page.backend_handle.send(MessageToBackend::SetInstanceIsModpack {
                        id: page.instance_id,
                        is_modpack: page.is_modpack,
                    });
                    cx.notify();
                })),
                None,
                theme,
            ))
            .child(setting_toggle(
                t::instance::settings_page::sync(),
                t::instance::settings_page::sync_desc(),
                Switch::new("syncing").checked(!self.disable_file_syncing).on_click(cx.listener(|page, value: &bool, _, cx| {
                    page.disable_file_syncing = !*value;
                    page.backend_handle.send(MessageToBackend::SetInstanceDisableFileSyncing {
                        id: page.instance_id,
                        disable_file_syncing: page.disable_file_syncing
                    });
                    cx.notify();
                })),
                None,
                theme,
            ))
            .when(show_sandbox, |this| this.child(setting_toggle(
                t::instance::security::sandbox(),
                if self.sandbox_available {
                    t::instance::security::sandbox::tooltip()
                } else {
                    t::instance::security::sandbox::not_available()
                },
                Switch::new("sandbox")
                    .disabled(!self.sandbox && !self.sandbox_available)
                    .checked(self.sandbox)
                    .on_click(cx.listener(|page, value, _, cx| {
                        page.sandbox = *value;
                        page.backend_handle.send(MessageToBackend::SetInstanceSandboxing {
                            id: page.instance_id,
                            sandbox: *value
                        });
                        cx.notify();
                    })),
                None,
                theme,
            )))
    }

    fn render_advanced(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();

        let panel = section::panel(theme)
            .child(section::section_header(UnluckyIcon::SquareTerminal, t::instance::settings_page::advanced(), None, theme))
            .child(setting_toggle(
                t::instance::glfw_lib(),
                t::instance::settings_page::glfw_desc(),
                Switch::new("system_glfw").checked(self.override_glfw_enabled).on_click(cx.listener(|page, value, _, cx| {
                    if page.override_glfw_enabled != *value {
                        page.override_glfw_enabled = *value;
                        page.send_system_libraries();
                        cx.notify();
                    }
                })),
                self.override_glfw_enabled.then(|| h_flex().w_full().child(PathLabel::button_opt(&self.override_glfw_path, "select_glfw")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.select_file(t::instance::select_glfw_lib(), |this, path| {
                            this.override_glfw_path = path.map(|path| PathLabel::new(path, false));
                            this.send_system_libraries();
                        }, window, cx);
                    }))).into_any_element()),
                theme,
            ))
            .child(setting_toggle(
                t::instance::openal_lib(),
                t::instance::settings_page::openal_desc(),
                Switch::new("system_openal").checked(self.override_openal_enabled).on_click(cx.listener(|page, value, _, cx| {
                    if page.override_openal_enabled != *value {
                        page.override_openal_enabled = *value;
                        page.send_system_libraries();
                        cx.notify();
                    }
                })),
                self.override_openal_enabled.then(|| h_flex().w_full().child(PathLabel::button_opt(&self.override_openal_path, "select_openal")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.select_file(t::instance::select_openal_lib(), |this, path| {
                            this.override_openal_path = path.map(|path| PathLabel::new(path, false));
                            this.send_system_libraries();
                        }, window, cx);
                    }))).into_any_element()),
                theme,
            ))
            .child(setting_toggle(
                t::instance::settings_page::wrapper(),
                t::instance::settings_page::wrapper_desc(),
                Switch::new("wrapper_command").checked(self.wrapper_command_enabled).on_click(cx.listener(|page, value, _, cx| {
                    if page.wrapper_command_enabled != *value {
                        page.wrapper_command_enabled = *value;
                        page.backend_handle.send(MessageToBackend::SetInstanceWrapperCommand {
                            id: page.instance_id,
                            wrapper_command: page.get_wrapper_command_configuration(cx)
                        });
                        cx.notify();
                    }
                })),
                self.wrapper_command_enabled.then(|| Textarea::new(&self.wrapper_command_input_state).into_any_element()),
                theme,
            ));

        #[cfg(target_os = "linux")]
        let panel = panel
            .child(self.linux_toggle("use_mangohud", t::instance::linux::use_mangohud(), self.mangohud_available, self.use_mangohud, |page| &mut page.use_mangohud, cx))
            .child(self.linux_toggle("use_gamemode", t::instance::linux::use_gamemode(), self.gamemode_available, self.use_gamemode, |page| &mut page.use_gamemode, cx))
            .child(self.linux_toggle("use_discrete_gpu", t::instance::linux::use_discrete_gpu(), true, self.use_discrete_gpu, |page| &mut page.use_discrete_gpu, cx))
            .child(self.linux_toggle("disable_gl_threaded_optimizations", t::instance::linux::disable_gl_threaded_optimizations(), true, self.disable_gl_threaded_optimizations, |page| &mut page.disable_gl_threaded_optimizations, cx));

        panel
    }

    #[cfg(target_os = "linux")]
    fn linux_toggle(&self, id: &'static str, title: &'static str, available: bool, value: bool, field: fn(&mut Self) -> &mut bool, cx: &Context<Self>) -> Div {
        setting_row(title, None, Switch::new(id)
            .checked(value && available)
            .disabled(!available)
            .on_click(cx.listener(move |page, value, _, cx| {
                if *field(page) != *value {
                    *field(page) = *value;
                    page.backend_handle.send(MessageToBackend::SetInstanceLinuxWrapper {
                        id: page.instance_id,
                        linux_wrapper: page.get_linux_wrapper_configuration()
                    });
                    cx.notify();
                }
            })), cx.theme())
    }

    fn send_system_libraries(&self) {
        self.backend_handle.send(MessageToBackend::SetInstanceSystemLibraries {
            id: self.instance_id,
            system_libraries: self.get_system_libraries_configuration()
        });
    }

    fn render_manage(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();

        let relocate = Button::new("relocate").icon(UnluckyIcon::Folder).label(t::instance::settings_page::relocate()).on_click({
            let instance = self.instance.clone();
            let backend_handle = self.backend_handle.clone();
            move |_: &ClickEvent, _, cx| {
                let id = instance.read(cx).id;
                let receiver = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(t::instance::select_empty_directory().into()),
                });
                let backend_handle = backend_handle.clone();
                cx.spawn(async move |_| {
                    let Ok(Ok(Some(mut paths))) = receiver.await else {
                        return;
                    };
                    if paths.is_empty() {
                        return;
                    }
                    backend_handle.send(MessageToBackend::RelocateInstance { id, path: paths.swap_remove(0) });
                }).detach();
            }
        });

        let shortcut = Button::new("shortcut").label(t::instance::settings_page::create()).icon(UnluckyIcon::ExternalLink).on_click({
            let instance = self.instance.clone();
            let backend_handle = self.backend_handle.clone();
            move |_: &ClickEvent, _, cx| {
                let user_dirs = directories::UserDirs::new();
                let directory = user_dirs.as_ref()
                    .and_then(directories::UserDirs::desktop_dir).unwrap_or(Path::new("."));
                let instance = instance.read(cx);
                let id = instance.id;
                let name = instance.name.clone();

                #[cfg(target_os = "linux")]
                let suggested_name = format!("{name}.desktop");
                #[cfg(target_os = "windows")]
                let suggested_name = format!("{name}.lnk");
                #[cfg(target_os = "macos")]
                let suggested_name = format!("{name}.app");

                let receiver = cx.prompt_for_new_path(directory, Some(&suggested_name));
                let backend_handle = backend_handle.clone();
                cx.spawn(async move |_| {
                    let Ok(Ok(Some(path))) = receiver.await else {
                        return;
                    };
                    backend_handle.send(MessageToBackend::CreateInstanceShortcut { id, path });
                }).detach();
            }
        });

        let duplicate = Button::new("duplicate").label(t::instance::duplicate::action()).icon(UnluckyIcon::Copy).on_click({
            let instance = self.instance.clone();
            let instances = self.data.instances.clone();
            let backend_handle = self.backend_handle.clone();
            move |_: &ClickEvent, window, cx| {
                let instance = instance.read(cx);
                crate::modals::duplicate_instance::open_duplicate_instance(instance.id, instance.name.clone(), instances.clone(), backend_handle.clone(), window, cx);
            }
        });

        let port = Button::new("port").label(t::instance::port::action()).icon(UnluckyIcon::Copy).on_click({
            let instance = self.instance.clone();
            let data = self.data.clone();
            move |_: &ClickEvent, window, cx| crate::modals::port_instance::open_port_instance(&instance, &data, window, cx)
        });

        let share = Button::new("share").label(t::share::action()).icon(UnluckyIcon::Link).on_click({
            let instance = self.instance.clone();
            let backend_handle = self.backend_handle.clone();
            move |_: &ClickEvent, window, cx| {
                let instance = instance.read(cx);
                crate::modals::share_instance::open_share_instance(instance.id, instance.name.clone(), backend_handle.clone(), window, cx);
            }
        });

        let export = Button::new("export").label(t::instance::export::action()).icon(UnluckyIcon::Archive).on_click({
            let instance = self.instance.clone();
            let backend_handle = self.backend_handle.clone();
            move |_: &ClickEvent, window, cx| {
                let instance = instance.read(cx);
                crate::modals::export_instance::open_export_instance(instance.id, instance.name.clone(), backend_handle.clone(), window, cx);
            }
        });

        section::panel(theme)
            .child(section::section_header(UnluckyIcon::HardDrive, t::instance::settings_page::manage(), None, theme))
            .child(v_flex()
                .w_full()
                .gap_1()
                .child(setting_row(t::instance::settings_page::folder(), Some(t::instance::settings_page::folder_desc()), relocate, theme))
                .child(div().w_full().text_sm().text_color(theme.muted_foreground).child(self.instance_root_label.clone())))
            .child(setting_row(t::instance::settings_page::shortcut(), Some(t::instance::settings_page::shortcut_desc()), shortcut, theme))
            .child(setting_row(t::instance::settings_page::duplicate(), Some(t::instance::settings_page::duplicate_desc()), duplicate, theme))
            .child(setting_row(t::instance::port::title(), Some(t::instance::port::row_desc()), port, theme))
            .child(setting_row(t::share::title(), Some(t::share::description()), share, theme))
            .child(setting_row(t::instance::settings_page::export(), Some(t::instance::settings_page::export_desc()), export, theme))
    }

    /// Where the modpack is published to, or where its updates come from
    fn render_github(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let link = self.instance.read(cx).configuration.github.clone();
        let is_linked = link.is_some();

        let publish = Button::new("github-publish").label(t::github::publish::action()).icon(UnluckyIcon::Github).on_click({
            let instance = self.instance.clone();
            let backend_handle = self.backend_handle.clone();
            move |_: &ClickEvent, window, cx| {
                let instance = instance.read(cx);
                let (id, name) = (instance.id, instance.name.clone());
                let repo = instance.configuration.github.as_ref().map(|link| link.repo.clone());
                crate::modals::share_instance::open_publish_to_github(id, name, repo.as_ref(), backend_handle.clone(), window, cx);
            }
        });

        section::panel(theme)
            .child(section::section_header(UnluckyIcon::Github, t::github::name(), None, theme))
            .when_some(link, |this, link| {
                let url = link.repo.url();
                let open = Button::new("github-open").label(t::github::open()).icon(UnluckyIcon::ExternalLink).on_click(move |_, _, cx| cx.open_url(&url));
                let update = Button::new("github-update").label(t::github::update::action()).icon(UnluckyIcon::RefreshCcw).on_click(cx.listener(|page, _, window, cx| {
                    let modal_action = ModalAction::default();
                    page.backend_handle.send(MessageToBackend::UpdateFromGithub { id: page.instance_id, modal_action: modal_action.clone() });
                    crate::modals::generic::show_modal(window, cx, t::github::update::progress().into(), t::github::update::error().into(), modal_action);
                }));
                let auto_update = Switch::new("github-auto-update").checked(link.auto_update).on_click(cx.listener({
                    let repo = link.repo.clone();
                    move |page, value: &bool, _, _| {
                        page.backend_handle.send(MessageToBackend::SetInstanceGithub {
                            id: page.instance_id,
                            github: Some(GithubLink { repo: repo.clone(), auto_update: *value }),
                        });
                    }
                }));
                this.child(setting_row(link.repo.to_string(), Some(t::github::linked()), open, theme))
                    .child(setting_toggle(t::github::auto_update(), t::github::auto_update::hint(), auto_update, None, theme))
                    .child(setting_row(t::github::update(), Some(t::github::update::hint()), update, theme))
            })
            .child(setting_row(t::github::publish::title(), Some(t::github::publish::description()), publish, theme))
            .when(is_linked, |this| {
                let disconnect = Button::new("github-disconnect").label(t::github::disconnect::action()).on_click(cx.listener(|page, _, _, _| {
                    page.backend_handle.send(MessageToBackend::SetInstanceGithub { id: page.instance_id, github: None });
                }));
                this.child(setting_row(t::github::disconnect(), Some(t::github::disconnect::hint()), disconnect, theme))
            })
            .when(self.has_github_token, |this| {
                let forget = Button::new("github-forget-token").label(t::github::token::forget()).on_click(cx.listener(|page, _, _, cx| {
                    page.backend_handle.send(MessageToBackend::ForgetGithubToken);
                    page.has_github_token = false;
                    cx.notify();
                }));
                this.child(setting_row(t::github::token(), Some(t::github::token::forget::hint()), forget, theme))
            })
    }

    fn render_danger(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();

        let delete = Button::new("delete").label(t::instance::settings_page::delete()).icon(UnluckyIcon::Trash2).danger().on_click({
            let instance = self.instance.clone();
            let backend_handle = self.backend_handle.clone();
            move |click: &ClickEvent, window, cx| {
                let instance = instance.read(cx);
                let id = instance.id;
                let name = instance.name.clone();

                if InterfaceConfig::get(cx).quick_delete_instance && click.modifiers().shift {
                    backend_handle.send(MessageToBackend::DeleteInstance { id });
                } else {
                    crate::modals::delete_instance::open_delete_instance(id, name, backend_handle.clone(), window, cx);
                }
            }
        });

        section::panel(theme)
            .border_color(theme.danger.opacity(0.45))
            .child(h_flex()
                .w_full()
                .gap_6()
                .child(v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(div().font_medium().child(t::instance::delete()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::instance::settings_page::delete_desc())))
                .child(div().flex_none().child(delete)))
    }
}

impl Render for InstanceSettingsSubpage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let identity = self.render_identity(cx);

        div()
            .size_full()
            .overflow_y_scrollbar()
            .child(v_flex()
                .w_full()
                .max_w(px(960.))
                .mx_auto()
                .p_4()
                .gap_4()
                .child(identity)
                .child(self.render_game(cx))
                .child(self.render_performance(cx))
                .child(self.render_behaviour(cx))
                .child(self.render_advanced(cx))
                .child(self.render_github(cx))
                .child(self.render_manage(cx))
                .child(self.render_danger(cx)))
    }
}
