use crate::component::section::{hero, hero_action, panel, section_header};
use std::{collections::HashSet, sync::Arc};

use bridge::{handle::BackendHandle, message::{MessageToBackend, SyncState}, safe_path::SafePath};
use gpui::{prelude::*, *};
use gpui_component::{
    button::Button, tooltip::Tooltip, switch::Switch, h_flex, input::{Input, InputState}, spinner::Spinner, v_flex, ActiveTheme as _, Disableable, Sizable
};
use once_cell::sync::Lazy;
use rustc_hash::FxHashSet;

use crate::{entity::DataEntities, icon::UnluckyIcon, pages::page::Page};

pub struct SyncingPage {
    backend_handle: BackendHandle,
    sync_state: Option<SyncState>,
    pending: FxHashSet<Arc<str>>,
    loading: FxHashSet<Arc<str>>,
    custom_input_state: Entity<InputState>,
    _get_sync_state_task: Task<()>,
}

impl SyncingPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            backend_handle: data.backend_handle.clone(),
            sync_state: None,
            pending: FxHashSet::default(),
            loading: FxHashSet::default(),
            custom_input_state: cx.new(|cx| InputState::new(window, cx)),
            _get_sync_state_task: Task::ready(()),
        };

        page.update_sync_state(cx);

        page
    }
}

impl SyncingPage {
    pub fn update_sync_state(&mut self, cx: &mut Context<Self>) {
        let (send, recv) = tokio::sync::oneshot::channel();
        self._get_sync_state_task = cx.spawn(async move |page, cx| {
            let Ok(result): Result<SyncState, _> = recv.await else {
                return;
            };
            let _ = page.update(cx, move |page, cx| {
                page.loading.retain(|loading| !page.pending.contains(loading));
                page.pending = FxHashSet::default();
                page.sync_state = Some(result);
                cx.notify();

                if !page.loading.is_empty() {
                    page.pending = page.loading.clone();
                    page.update_sync_state(cx);
                }
            });
        });

        self.backend_handle.send(MessageToBackend::GetSyncState {
            channel: send,
        });
    }

    pub fn create_entry(&self, sync_state: &SyncState, name: Arc<str>, is_file: bool, label: SharedString, warning: Hsla, info: Hsla, cx: &mut Context<Self>) -> Div {
        let synced_count;
        let cannot_sync_count;
        let enabled;
        if let Some(sync_target_state) = sync_state.targets.get(&name) && sync_target_state.is_file == is_file {
            synced_count = sync_target_state.sync_count;
            cannot_sync_count = sync_target_state.cannot_sync_count;
            enabled = sync_target_state.enabled;
        } else {
            synced_count = 0;
            cannot_sync_count = 0;
            enabled = false;
        }
        let disabled = !enabled && cannot_sync_count > 0;
        let is_loading = self.loading.contains(&name);

        let disable_tooltip = t::instance::sync::already_exists(cannot_sync_count, &name);
        let backend_handle = self.backend_handle.clone();
        let target_name = name.clone();
        let toggle = Switch::new(name.clone())
            .disabled(disabled)
            .checked(enabled)
            .when(disabled, |this| this.tooltip(disable_tooltip))
            .on_click(cx.listener(move |page, value, _, cx| {

            backend_handle.send(MessageToBackend::SetSyncing {
                target: target_name.clone(),
                is_file,
                value: *value,
            });

            page.loading.insert(target_name.clone());
            if page.pending.is_empty() {
                page.pending.insert(target_name.clone());
                page.update_sync_state(cx);
            }
        }));

        let row = h_flex()
            .w_full()
            .gap_3()
            .child(div().flex_1().min_w_0().child(label))
            .when(is_loading, |row| row.child(Spinner::new()))
            .child(div().flex_none().child(toggle));

        let mut entry = v_flex().w_full().gap_1().child(row);
        if !is_loading {
            if (enabled || synced_count > 0) && !is_file {
                entry = entry.child(div().text_sm().text_color(info)
                    .child(t::instance::sync::folders_count(synced_count, sync_state.total_count)));
            }
            if enabled && cannot_sync_count > 0 {
                let cannot_sync_tooltip = if let Some(sync_target_state) = sync_state.targets.get(&name) {
                    format!(
                        "{}\n{}",
                        t::instance::sync::unable_instances_tooltip(),
                        sync_target_state.cannot_sync_instances.join("\n")
                    )
                } else {
                    t::instance::sync::unable_instances_tooltip().to_string()
                };
                let warning_id = format!("cannot_sync_warning_{}", name);

                entry = entry.child(h_flex()
                    .id(warning_id)
                    .w_full()
                    .gap_1p5()
                    .text_sm()
                    .text_color(warning)
                    .child(UnluckyIcon::TriangleAlert)
                    .child(div().flex_1().min_w_0()
                        .child(t::instance::sync::unable_count(cannot_sync_count, sync_state.total_count)))
                    .tooltip(move |window, cx| Tooltip::new(cannot_sync_tooltip.clone()).build(window, cx)));
            }
        }

        entry
    }
}

impl Page for SyncingPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for SyncingPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(sync_state) = &self.sync_state else {
            let content = v_flex().w_full().p_4().gap_4()
                .child(t::instance::sync::description())
                .child(Spinner::new().with_size(gpui_component::Size::Large));

            return content;
        };

        let sync_folder = sync_state.sync_folder.clone();

        let warning = cx.theme().red;
        let info = cx.theme().muted_foreground;
        let open = hero_action("open", UnluckyIcon::FolderOpen, t::instance::sync::open_folder(), cx.theme(),
            move |_, window, cx| crate::open_folder(&sync_folder, window, cx));
        let column = || v_flex().w(px(380.)).flex_grow(1.).gap_4();
        let files = column()
            .child(section_header(UnluckyIcon::File, t::instance::sync::files(), None, cx.theme()))
            .child(panel(cx.theme()).gap_4()
                .child(self.create_entry(sync_state, "options.txt".into(), true,  t::instance::sync::targets::options().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "servers.dat".into(), true, t::instance::sync::targets::servers().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "command_history.txt".into(), true, t::instance::sync::targets::commands().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "hotbar.nbt".into(), true, t::instance::sync::targets::hotbars().into(), warning, info, cx))
            )
            .child(section_header(UnluckyIcon::Folder, t::instance::sync::folders(), None, cx.theme()))
            .child(panel(cx.theme()).gap_4()
                .child(self.create_entry(sync_state, "saves".into(), false, t::instance::sync::targets::saves().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "config".into(), false, t::instance::sync::targets::config().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "screenshots".into(), false, t::instance::sync::targets::screenshots().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "resourcepacks".into(), false, t::instance::sync::targets::resourcepacks().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "downloads".into(), false, t::instance::sync::targets::downloads().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "shaderpacks".into(), false, t::instance::sync::targets::shaderpacks().into(), warning, info, cx))
            );
        let mods = column()
            .child(section_header(UnluckyIcon::Box, t::instance::sync::mods(), None, cx.theme()))
            .child(panel(cx.theme()).gap_4()
                .child(self.create_entry(sync_state, "flashback".into(), false, t::instance::sync::targets::flashback().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "Distant_Horizons_server_data".into(), false, t::instance::sync::targets::dh().into(), warning, info, cx))
                .child(self.create_entry(sync_state, ".voxy".into(), false, t::instance::sync::targets::voxy().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "xaero".into(), false, t::instance::sync::targets::xaero().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "journeymap".into(), false, t::instance::sync::targets::journeymap().into(), warning, info, cx))
                .child(self.create_entry(sync_state, ".bobby".into(), false, t::instance::sync::targets::bobby().into(), warning, info, cx))
                .child(self.create_entry(sync_state, "schematics".into(), false, t::instance::sync::targets::litematic().into(), warning, info, cx))
            )
            .child(section_header(UnluckyIcon::Plus, t::instance::sync::custom(), None, cx.theme()))
            .child(panel(cx.theme()).gap_4()
                .children(sync_state.targets.iter().filter_map(|(name, state)| {
                    if !state.enabled || NAMED_SYNC_TARGETS.contains(&**name) {
                        return None;
                    }
                    let label = if state.is_file {
                        t::instance::sync::sync_name_file(&name)
                    } else {
                        t::instance::sync::sync_name_folder(&name)
                    };
                    Some(self.create_entry(sync_state, name.clone(), state.is_file, label.into(), warning, info, cx))
                }))
                .child(h_flex()
                    .w_full()
                    .gap_2()
                    .flex_wrap()
                    .child(Input::new(&self.custom_input_state).max_w_128())
                    .child(Button::new("custom_file").icon(UnluckyIcon::File).label(t::instance::sync::sync_file()).on_click(cx.listener(|page, _, window, cx| {
                        let input = page.custom_input_state.read(cx).value();
                        let input = input.as_str().trim_ascii();
                        if SafePath::new(input).is_some() {
                            let name: Arc<str> = input.into();
                            page.backend_handle.send(MessageToBackend::SetSyncing {
                                target: name.clone(),
                                is_file: true,
                                value: true,
                            });

                            page.loading.insert(name.clone());
                            if page.pending.is_empty() {
                                page.pending.insert(name.clone());
                                page.update_sync_state(cx);
                            }

                            page.custom_input_state.update(cx, |state, cx| state.set_value("", window, cx));
                        }
                    })))
                    .child(Button::new("custom_folder").icon(UnluckyIcon::Folder).label(t::instance::sync::sync_folder()).on_click(cx.listener(|page, _, window, cx| {
                        let input = page.custom_input_state.read(cx).value();
                        let input = input.as_str().trim_ascii();
                        if SafePath::new(input).is_some() {
                            let name: Arc<str> = input.into();
                            page.backend_handle.send(MessageToBackend::SetSyncing {
                                target: name.clone(),
                                is_file: false,
                                value: true,
                            });

                            page.loading.insert(name.clone());
                            if page.pending.is_empty() {
                                page.pending.insert(name.clone());
                                page.update_sync_state(cx);
                            }

                            page.custom_input_state.update(cx, |state, cx| state.set_value("", window, cx));
                        }
                    }))))
            );

        v_flex().w_full().px_8().pb_8().gap_6()
            .child(hero(t::instance::sync::heading(), t::instance::sync::description()).child(open))
            .child(h_flex().w_full().items_start().flex_wrap().gap_8().child(files).child(mods))
    }
}

static NAMED_SYNC_TARGETS: Lazy<HashSet<&'static str>> = Lazy::new(|| {
    HashSet::from([
        "options.txt",
        "servers.dat",
        "command_history.txt",
        "hotbar.nbt",
        "saves",
        "config",
        "screenshots",
        "resourcepacks",
        "downloads",
        "shaderpacks",
        "flashback",
        "Distant_Horizons_server_data",
        ".voxy",
        "xaero",
        "journeymap",
        ".bobby",
        "schematics"
    ])
});
