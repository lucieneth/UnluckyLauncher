//! Start, stop and restart with everything that can come up on the way.

use std::{cell::Cell, rc::Rc, sync::Arc};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Disableable, WindowExt, button::ButtonVariants, h_flex, v_flex};
use schema::hosting::{EulaBody, HostingMethod, Server, ServerState, StartBody};
use serde::de::IgnoredAny;

use crate::component::controls::{Button, Checkbox};
use crate::{entity::{DataEntities, hosting::{Nothing, call, json, show_error}}, icon::UnluckyIcon, pages::hosting::confirm};

const FORCE_STOP_AFTER_MS: i64 = 60_000;
pub(super) const EULA_URL: &str = "https://aka.ms/MinecraftEULA";

/// One server and the way to reach it
#[derive(Clone)]
pub struct Target {
    pub backend: BackendHandle,
    pub id: Arc<str>,
    pub is_admin: bool,
}

impl Target {
    pub fn new(data: &DataEntities, server: &Server, cx: &App) -> Self {
        Self { backend: data.backend_handle.clone(), id: server.id.clone(), is_admin: data.hosting.read(cx).is_admin() }
    }

    fn path(&self, rest: &str) -> String {
        format!("/servers/{}/{rest}", self.id)
    }
}

/// Stop, sleep or kill
pub fn send(target: &Target, action: &'static str, window: &mut Window, cx: &mut App) {
    let request = call::<IgnoredAny>(target.backend.clone(), HostingMethod::Post, target.path(action), json(&Nothing {}));
    window.spawn(cx, async move |cx| {
        if let Err(error) = request.await {
            _ = cx.update(|window, cx| show_error(&error, window, cx));
        }
    }).detach();
}

/// Start or restart. An admin can agree to the EULA or go over the memory limit.
pub fn begin(target: Target, action: &'static str, force: bool, window: &mut Window, cx: &mut App) {
    let request = call::<IgnoredAny>(target.backend.clone(), HostingMethod::Post, target.path(action), json(&StartBody { force }));
    window.spawn(cx, async move |cx| {
        let Err(error) = request.await else { return };
        _ = cx.update(|window, cx| match &*error.code {
            "memory" if target.is_admin => confirm(
                t::hosting::action::memory_title(),
                format!("{}\n\n{}", error.message, t::hosting::action::memory_text()),
                t::hosting::action::start_anyway(), false, window, cx,
                move |window, cx| begin(target.clone(), action, true, window, cx),
            ),
            "eula" if target.is_admin => ask_about_eula(target, action, window, cx),
            _ => show_error(&error, window, cx),
        });
    }).detach();
}

fn ask_about_eula(target: Target, action: &'static str, window: &mut Window, cx: &mut App) {
    let agreed = Rc::new(Cell::new(false));
    window.open_dialog(cx, move |dialog, _, cx| {
        let target = target.clone();
        dialog.title(t::hosting::action::eula_title())
            .overlay_closable(false)
            .child(v_flex().gap_3().text_sm()
                .child(div().text_color(cx.theme().muted_foreground).child(t::hosting::action::eula_text()))
                .child(Button::new("eula").link().label(EULA_URL).icon(UnluckyIcon::ExternalLink).on_click(|_, _, cx| cx.open_url(EULA_URL)))
                .child(Checkbox::new("agree").checked(agreed.get()).label(t::hosting::action::eula_agree()).on_click({
                    let agreed = agreed.clone();
                    move |checked: &bool, window, _| {
                        agreed.set(*checked);
                        window.refresh();
                    }
                })))
            .footer(h_flex().gap_2().w_full()
                .child(Button::new("cancel").flex_1().label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("accept").primary().flex_1().label(t::hosting::action::eula_accept()).disabled(!agreed.get())
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        let target = target.clone();
                        let request = call::<IgnoredAny>(target.backend.clone(), HostingMethod::Post, target.path("eula"), json(&EulaBody { accept: true }));
                        window.spawn(cx, async move |cx| {
                            let answer = request.await;
                            _ = cx.update(|window, cx| match answer {
                                Ok(_) => begin(target, action, false, window, cx),
                                Err(error) => show_error(&error, window, cx),
                            });
                        }).detach();
                    })))
    });
}

pub fn is_off(server: &Server) -> bool {
    matches!(server.process_state, ServerState::Stopped | ServerState::Crashed)
}

pub fn start_button(target: &Target, server: &Server) -> Option<Button> {
    if !is_off(server) {
        return None;
    }
    let sleeping = server.state == ServerState::Sleeping;
    let target = target.clone();
    Some(Button::new("start")
        .icon(if sleeping { UnluckyIcon::Sun } else { UnluckyIcon::Zap })
        .label(if sleeping { t::hosting::action::wake() } else { t::hosting::action::start() })
        .disabled(server.state == ServerState::Working)
        .on_click(move |_, window, cx| begin(target.clone(), "start", false, window, cx)))
}

pub fn restart_button(target: &Target, server: &Server) -> Option<Button> {
    if !matches!(server.process_state, ServerState::Running | ServerState::Starting) {
        return None;
    }
    let target = target.clone();
    Some(Button::new("restart")
        .icon(UnluckyIcon::RefreshCcw)
        .label(t::hosting::action::restart())
        .disabled(server.state == ServerState::Working || server.process_state != ServerState::Running)
        .on_click(move |_, window, cx| begin(target.clone(), "restart", false, window, cx)))
}

pub fn sleep_button(target: &Target, server: &Server) -> Option<Button> {
    let is_empty = server.players.as_ref().is_some_and(|players| players.online == 0);
    if server.process_state != ServerState::Running || server.sleep_after == 0 || !is_empty {
        return None;
    }
    let target = target.clone();
    Some(Button::new("sleep")
        .icon(UnluckyIcon::Moon)
        .label(t::hosting::action::sleep())
        .disabled(server.state == ServerState::Working)
        .on_click(move |_, window, cx| send(&target, "sleep", window, cx)))
}

pub fn stop_button(target: &Target, server: &Server) -> Option<Button> {
    if is_off(server) && server.state != ServerState::Sleeping {
        return None;
    }
    let target = target.clone();
    let stopping = server.process_state == ServerState::Stopping;
    let stuck = stopping && server.stopping_since.is_some_and(|since| super::now_ms() - since >= FORCE_STOP_AFTER_MS);
    if stuck {
        let name = server.name.clone();
        return Some(Button::new("kill").danger().icon(UnluckyIcon::Zap).label(t::hosting::action::force_stop())
            .on_click(move |_, window, cx| {
                let target = target.clone();
                confirm(t::hosting::action::force_title(&name), t::hosting::action::force_text(), t::hosting::action::force_stop(), true,
                    window, cx, move |window, cx| send(&target, "kill", window, cx));
            }));
    }
    Some(Button::new("stop")
        .icon(UnluckyIcon::Close)
        .label(if stopping { t::hosting::state::stopping() } else { t::hosting::action::stop() })
        .disabled(stopping || server.state == ServerState::Working)
        .on_click(move |_, window, cx| send(&target, "stop", window, cx)))
}
