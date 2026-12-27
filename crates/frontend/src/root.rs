use std::{path::Path, sync::{Arc, atomic::AtomicBool}};

use parking_lot::Mutex;

use bridge::{
    handle::BackendHandle,
    install::ContentInstall,
    instance::{InstanceID, InstanceContentID},
    message::{MessageToBackend, QuickPlayLaunch},
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{Root, Theme, WindowExt, scroll::ScrollableElement, v_flex};
use rustc_hash::FxHashSet;
use schema::quickplay::QuickplayPreset;
use ustr::Ustr;

use crate::{Backwards, CloseWindow, Confirm, Dismiss, Forwards, MoveDown, MoveLeft, MoveRight, MoveUp, OpenPalette, OpenSettings, ToggleSidebar, deck::{pad::{self, Direction}, sidebar::arrow}, component::snow::Snow, entity::{DataEntities, instance::InstanceEntries}, game_output::{GameOutput, GameOutputRoot}, interface_config::{InterfaceConfig, LiveGameOutputDisplay}, modals, pages::instance::instance_page::InstanceSubpageType, ui::{LauncherUI, PageType}};

pub struct LauncherRootGlobal {
    pub root: Entity<LauncherRoot>,
}

impl Global for LauncherRootGlobal {}

pub struct LauncherRoot {
    pub ui: Entity<LauncherUI>,
    snow: Entity<Snow>,
    data: DataEntities,
    focus_handle: FocusHandle,
    /// Only in Deck mode
    gamepads: Option<Task<()>>,
}

impl LauncherRoot {
    pub fn new(
        data: &DataEntities,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let launcher_ui = cx.new(|cx| LauncherUI::new(data, window, cx));

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        Self {
            ui: launcher_ui,
            snow: cx.new(|cx| Snow::new(window, cx)),
            data: data.clone(),
            focus_handle,
            gamepads: None,
        }
    }
}

static RENDER_CUSTOM_TITLEBAR: AtomicBool = AtomicBool::new(true);

pub(crate) fn should_render_custom_titlebar() -> bool {
    RENDER_CUSTOM_TITLEBAR.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate)fn set_should_render_custom_titlebar(value: bool) {
    RENDER_CUSTOM_TITLEBAR.store(value, std::sync::atomic::Ordering::Relaxed);
}

impl Render for LauncherRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(message) = &*self.data.panic_messages.deadlock_message.read() {
            let purple = Hsla {
                h: 0.8333333333,
                s: 1.,
                l: 0.25,
                a: 1.,
            };
            return v_flex().size_full().text_color(gpui::white()).bg(purple).child(message.clone()).overflow_y_scrollbar().into_any_element();
        }
        if let Some(message) = &*self.data.panic_messages.panic_message.read() {
            return v_flex().size_full().text_color(gpui::white()).bg(gpui::blue()).child(message.clone()).overflow_y_scrollbar().into_any_element();
        }
        if self.data.backend_handle.is_closed() {
            return v_flex().size_full().text_color(gpui::white()).bg(gpui::red()).child(t::system::backend_shutdown()).into_any_element();
        }

        if !crate::deck::is_active(cx) {
            self.gamepads = None;
        } else if self.gamepads.is_none() {
            self.gamepads = crate::deck::sidebar::follow_gamepads(self.ui.clone(), self.focus_handle.clone(), window, cx);
        }

        Theme::global_mut(cx).sheet.margin_top = Pixels::ZERO;

        let sheet_layer = Root::render_sheet_layer(window, cx);
        let dialog_layer = Root::render_dialog_layer(window, cx);
        let notification_layer = Root::render_notification_layer(window, cx);

        // Dialogs and sheets can change what the page shows without notifying it, so it is not reused under them.
        let snow_moved = self.snow.update(cx, |snow, _| snow.take_moved());
        // A reused page would also drop out of what screen readers see.
        let ui = if snow_moved && !window.is_a11y_active() && !window.has_active_dialog(cx) && !window.has_active_sheet(cx) {
            self.ui.clone().cached(StyleRefinement::default().size_full()).into_any_element()
        } else {
            self.ui.clone().into_any_element()
        };

        let covered = window.has_active_dialog(cx) || window.has_active_sheet(cx);
        let snow = self.snow.clone();
        let backdrop = self.ui.update(cx, |ui, cx| ui.backdrop(snow, cx));

        v_flex()
            .size_full()
            .child(backdrop)
            .child(ui)
            .child(crate::component::window_area::keep_window_areas(window, cx))
            .when(covered, |this| this.child(pad::covering()))
            .children(sheet_layer)
            .when(window.has_active_dialog(cx), |this| this.child(pad::covering()))
            .children(dialog_layer)
            .children(notification_layer)
            .when(crate::deck::is_active(cx), |this| this.child(pad::ring()))
            .track_focus(&self.focus_handle)
            .key_context("LauncherRoot")
            .on_action(|_: &CloseWindow, window, _| {
                window.remove_window();
            })
            .on_action({
                let data = self.data.clone();
                move |_: &OpenPalette, window, cx| {
                    crate::component::palette::open(&data, window, cx);
                }
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &ToggleSidebar, _, cx| {
                    ui.update(cx, |ui, cx| ui.toggle_sidebar(cx));
                }
            })
            .on_action(|_: &Dismiss, window, cx| {
                crate::component::fluid_menu::dismiss_top(window, cx);
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &Confirm, window, cx| {
                    if crate::deck::sidebar::confirm(&ui, window, cx) {
                        return;
                    }
                    // Text fields and buttons only see Enter if it goes on from here.
                    if !window.has_active_dialog(cx) && !ui.update(cx, |ui, cx| ui.confirm(window, cx)) {
                        cx.propagate();
                    }
                }
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &MoveUp, window, cx| arrow(&ui, Direction::Up, window, cx)
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &MoveDown, window, cx| arrow(&ui, Direction::Down, window, cx)
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &MoveLeft, window, cx| arrow(&ui, Direction::Left, window, cx)
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &MoveRight, window, cx| arrow(&ui, Direction::Right, window, cx)
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &OpenSettings, window, cx| {
                    ui.update(cx, |ui, cx| ui.title_menu.open_settings(window, cx));
                }
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &Backwards, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_backwards(window, cx);
                    });
                }
            })
            .on_action({
                let ui = self.ui.clone();
                move |_: &Forwards, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_forwards(window, cx);
                    });
                }
            })
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), {
                let ui = self.ui.clone();
                move |_, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_backwards(window, cx);
                    });
                }
            })
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), {
                let ui = self.ui.clone();
                move |_, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.nav_forwards(window, cx);
                    });
                }
            })
            .into_any_element()
    }
}

pub fn start_new_account_login(
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::AddNewAccount {
        modal_action: modal_action.clone(),
    });

    let title = t::account::add::title();
    modals::generic::show_modal(window, cx, title.into(), t::account::add::error().into(), modal_action);
}

pub fn start_instance(
    id: InstanceID,
    name: SharedString,
    quick_play: Option<QuickPlayLaunch>,
    data: &DataEntities,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    // Remove any stale live game outputs
    if let Some(instance_entry) = data.instances.read(cx).entries.get(&id).cloned() {
        instance_entry.update(cx, |entry, _| {
            entry.live_game_output = None;
        });
    };

    let (sender, receiver) = tokio::sync::oneshot::channel();

    let live_game_output_display = InterfaceConfig::get(cx).live_game_output_display;
    let live_game_output = if live_game_output_display == LiveGameOutputDisplay::Hidden {
        None
    } else {
        Some(sender)
    };

    data.backend_handle.send(MessageToBackend::StartInstance {
        id,
        quick_play,
        live_game_output,
        modal_action: modal_action.clone(),
    });

    let title: SharedString = t::instance::start::title(&name).into();
    InstanceEntries::set_crash(&data.instances, id, None, cx);
    if matches!(InterfaceConfig::get(cx).main_page, PageType::Quickplay) {
        // Quickplay shows progress on the Play button. A modal only appears when the
        // launch needs the user (a sign-in link) or fails.
        InstanceEntries::set_launch(&data.instances, id, Some(modal_action.clone()), cx);
        watch_inline_launch(id, title, modal_action, data, window, cx);
    } else {
        modals::generic::show_modal(window, cx, title, t::instance::start::error().into(), modal_action);
    }

    let window_handle = window.window_handle();
    let data = data.clone();
    cx.spawn(async move |cx| {
        let Ok(receiver) = receiver.await else {
            return;
        };

        match live_game_output_display {
            LiveGameOutputDisplay::Hidden => {},
            LiveGameOutputDisplay::SeparateWindow => {
                let options = WindowOptions {
                    app_id: Some("UnluckyLauncher".into()),
                    window_min_size: Some(size(px(360.0), px(240.0))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(t::system::game_output().into()),
                        ..Default::default()
                    }),
                    window_decorations: Some(WindowDecorations::Server),
                    ..Default::default()
                };
                _ = cx.open_window(options, |window, cx| {
                    let game_output = cx.new(|cx| GameOutput::new(receiver, cx));
                    let game_output_root = cx.new(|cx| GameOutputRoot::new(game_output.clone(), window, cx));
                    window.activate_window();
                    cx.new(|cx| Root::new(game_output_root, window, cx))
                });
            },
            LiveGameOutputDisplay::TabOnInstancePage => {
                _ = cx.update_window(window_handle, |_, window, cx| {
                    let game_output = cx.new(|cx| GameOutput::new(receiver, cx));
                    let game_output_root = cx.new(|cx| GameOutputRoot::new(game_output.clone(), window, cx));

                    let Some(instance_entry) = data.instances.read(cx).entries.get(&id).cloned() else {
                        return;
                    };

                    instance_entry.update(cx, |entry, _| {
                        entry.live_game_output = Some(game_output_root);
                    });

                    let config = InterfaceConfig::get(cx);
                    if matches!(config.main_page, PageType::InstancePage { .. }) && config.instance_subpage != InstanceSubpageType::LiveGameOutput {
                        InterfaceConfig::get_mut(cx).instance_subpage = InstanceSubpageType::LiveGameOutput;
                    }
                });
            },
        }
    }).detach();
}

fn watch_inline_launch(id: InstanceID, title: SharedString, modal_action: ModalAction, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let notify = modal_action.get_notify();
    let instances = data.instances.clone();
    window.spawn(cx, async move |cx| {
        loop {
            let needs_modal = modal_action.get_visit_url().is_some() || modal_action.get_error_message().is_some();
            let finished = modal_action.get_finished_at().is_some();
            if needs_modal || finished {
                let modal_action = modal_action.clone();
                let title = title.clone();
                let instances = instances.clone();
                _ = cx.update(move |window, cx| {
                    InstanceEntries::set_launch(&instances, id, None, cx);
                    if needs_modal {
                        modals::generic::show_modal(window, cx, title, t::instance::start::error().into(), modal_action);
                    }
                });
                return;
            }
            // Wake on progress, and at least a few times a second so the bar stays smooth.
            let timeout = cx.background_executor().timer(std::time::Duration::from_millis(250));
            futures::future::select(Box::pin(notify.notified()), Box::pin(timeout)).await;
            _ = cx.update(|window, _| window.refresh());
        }
    }).detach();
}

pub fn start_quickplay(
    preset: QuickplayPreset,
    minecraft_version: Ustr,
    quick_play: Option<QuickPlayLaunch>,
    backend_handle: BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    let (sender, receiver) = tokio::sync::oneshot::channel();

    let live_game_output_display = InterfaceConfig::get(cx).live_game_output_display;
    let live_game_output = if live_game_output_display == LiveGameOutputDisplay::Hidden {
        None
    } else {
        Some(sender)
    };

    backend_handle.send(MessageToBackend::StartQuickplayInstance {
        preset,
        minecraft_version,
        quick_play,
        live_game_output,
        modal_action: modal_action.clone(),
    });

    let title: SharedString = "Starting Minecraft".into();
    modals::generic::show_modal(window, cx, title, t::instance::start::error().into(), modal_action);

    cx.spawn(async move |cx| {
        let Ok(receiver) = receiver.await else {
            return;
        };

        let options = WindowOptions {
            app_id: Some("UnluckyLauncher".into()),
            window_min_size: Some(size(px(360.0), px(240.0))),
            titlebar: Some(TitlebarOptions {
                title: Some(t::system::game_output().into()),
                ..Default::default()
            }),
            window_decorations: Some(WindowDecorations::Server),
            ..Default::default()
        };
        _ = cx.open_window(options, |window, cx| {
            let game_output = cx.new(|cx| GameOutput::new(receiver, cx));
            let game_output_root = cx.new(|cx| GameOutputRoot::new(game_output.clone(), window, cx));
            window.activate_window();
            cx.new(|cx| Root::new(game_output_root, window, cx))
        });
    }).detach();
}

pub fn start_install(
    content_install: ContentInstall,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::InstallContent {
        content: content_install.clone(),
        modal_action: modal_action.clone(),
    });

    modals::generic::show_notification(window, cx, t::instance::content::install::error().into(), modal_action);
}

pub fn change_mod_version(
    content_install: ContentInstall,
    hash: u64,
    updating: &Arc<Mutex<FxHashSet<u64>>>,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    updating.lock().insert(hash);
    modal_action.add_finish_effect({
        let updating = updating.clone();
        move || {
            updating.lock().remove(&hash);
        }
    });

    backend_handle.send(MessageToBackend::InstallContent {
        content: content_install.clone(),
        modal_action: modal_action.clone(),
    });

    modals::generic::show_notification(window, cx, t::instance::content::install::error().into(), modal_action);
}

pub fn start_update_check(
    instance: InstanceID,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::UpdateCheck {
        instance,
        modal_action: modal_action.clone(),
    });

    let title: SharedString = t::instance::content::update::check::title().into();
    modals::generic::show_modal(window, cx, title, t::instance::content::update::check::error().into(), modal_action);
}

pub fn update_mods(
    instance: InstanceID,
    mods: impl IntoIterator<Item = (InstanceContentID, u64)>,
    updating: &Arc<Mutex<FxHashSet<u64>>>,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let mods: Vec<(InstanceContentID, u64)> = mods.into_iter().collect();
    if mods.is_empty() {
        return;
    }

    let modal_action = ModalAction::default();
    let filename_hashes: Vec<u64> = mods.iter().map(|(_, filename_hash)| *filename_hash).collect();
    let content_ids: Vec<InstanceContentID> = mods.into_iter().map(|(content_id, _)| content_id).collect();

    {
        let mut updating = updating.lock();
        for filename_hash in &filename_hashes {
            updating.insert(*filename_hash);
        }
    }
    modal_action.add_finish_effect({
        let updating = updating.clone();
        move || {
            let mut updating = updating.lock();
            for filename_hash in filename_hashes {
                updating.remove(&filename_hash);
            }
        }
    });

    backend_handle.send(MessageToBackend::UpdateContent {
        instance,
        content_ids,
        modal_action: modal_action.clone(),
    });

    modals::generic::show_notification(window, cx, t::instance::content::update::download::error().into(), modal_action);
}

pub fn update_single_mod(
    instance: InstanceID,
    mod_id: InstanceContentID,
    filename_hash: u64,
    updating: &Arc<Mutex<FxHashSet<u64>>>,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    update_mods(instance, [(mod_id, filename_hash)], updating, backend_handle, window, cx);
}

pub fn upload_log_file(
    path: Arc<Path>,
    backend_handle: &BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let modal_action = ModalAction::default();

    backend_handle.send(MessageToBackend::UploadLogFile {
        path,
        modal_action: modal_action.clone(),
    });

    let title: SharedString = t::instance::logs::upload::title().into();
    modals::generic::show_modal(window, cx, title, t::instance::logs::upload::error().into(), modal_action);
}

pub fn switch_page(
    page: PageType,
    breadcrumbs: &[PageType],
    window: &mut Window,
    cx: &mut App,
) {
    cx.update_global::<LauncherRootGlobal, ()>(|global, cx| {
        global.root.update(cx, |launcher_root, cx| {
            launcher_root.ui.update(cx, |ui, cx| {
                ui.switch_page(page, breadcrumbs, window, cx);
            });
        });
    });
}

pub fn open_storage(window: &mut Window, cx: &mut App) {
    let ui = cx.global::<LauncherRootGlobal>().root.read(cx).ui.clone();
    ui.update(cx, |ui, cx| ui.title_menu.open_storage(window, cx));
}

pub fn open_settings(window: &mut Window, cx: &mut App) {
    let ui = cx.global::<LauncherRootGlobal>().root.read(cx).ui.clone();
    ui.update(cx, |ui, cx| ui.title_menu.open_settings(window, cx));
}
