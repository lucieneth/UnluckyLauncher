//! The signed-in account: where it is signed in, and its password. For everyone.

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Disableable, Sizable, StyledExt, h_flex, input::{InputEvent, InputState}, spinner::Spinner, v_flex};
use schema::hosting::{ChangePasswordBody, Device, HostingMethod};
use serde::de::IgnoredAny;

use super::{Tone, ask, format_time, new_server::back_button, notice, shared, success};
use crate::component::controls::{Button, Input};
use crate::{
    component::section::{panel, section_header}, entity::{DataEntities, hosting::{json, show_error}}, icon::UnluckyIcon, labelled, 
    pages::page::Page,
};

const MIN_PASSWORD: usize = 10;

/// Turns what a browser calls itself into something people read
fn device_name(device: &str) -> String {
    if device.contains("Unlucky") {
        return "Unlucky Launcher".to_string();
    }
    // Edge and Opera also call themselves Chrome, and Chrome also calls itself Safari
    let browser = [("Edg", "Edge"), ("OPR", "Opera"), ("Firefox", "Firefox"), ("Chrome", "Chrome"), ("Safari", "Safari")]
        .iter().find(|(mark, _)| device.contains(mark));
    let system = [("Android", "Android"), ("iPhone", "iOS"), ("iPad", "iOS"), ("Windows", "Windows"), ("Mac OS", "macOS"), ("Linux", "Linux")]
        .iter().find(|(mark, _)| device.contains(mark));
    match (browser, system) {
        (Some((_, browser)), Some((_, system))) => t::hosting::account::on_system(browser, system).to_string(),
        _ if device.trim().is_empty() => t::hosting::account::unknown_device().to_string(),
        _ => device.chars().take(60).collect(),
    }
}

pub struct AccountPage {
    data: DataEntities,
    devices: Option<Vec<Device>>,
    current: Entity<InputState>,
    password: Entity<InputState>,
    repeat: Entity<InputState>,
    busy: bool,
    problem: Option<SharedString>,
    password_problem: Option<SharedString>,
}

impl AccountPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let [current, password, repeat] = std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx).masked(true)));
        cx.subscribe_in(&repeat, window, |page, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                page.change_password(window, cx);
            }
        }).detach();
        let mut page = Self { data: data.clone(), devices: None, current, password, repeat, busy: false, problem: None, password_problem: None };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ask(&self.data, HostingMethod::Get, "/me/devices", None, window, cx, |page: &mut Self, answer: Result<Vec<Device>, _>, _, _| match answer {
            Ok(devices) => {
                page.devices = Some(devices);
                page.problem = None;
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }

    fn sign_out(&mut self, device: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        ask(&self.data, HostingMethod::Delete, format!("/me/devices/{device}"), None, window, cx, |page: &mut Self, answer: Result<IgnoredAny, _>, window, cx| {
            page.busy = false;
            match answer {
                Ok(_) => success(window, cx, t::hosting::account::signed_out()),
                Err(error) => show_error(&error, window, cx),
            }
            page.load(window, cx);
        });
    }

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let password = self.password.read(cx).value();
        self.password_problem = if password.chars().count() < MIN_PASSWORD {
            Some(t::hosting::account::too_short().into())
        } else if password != self.repeat.read(cx).value() {
            Some(t::hosting::account::different().into())
        } else {
            None
        };
        cx.notify();
        if self.password_problem.is_some() {
            return;
        }
        self.busy = true;
        let body = ChangePasswordBody { current: self.current.read(cx).value().as_ref().into(), password: password.as_ref().into() };
        ask(&self.data, HostingMethod::Post, "/me/password", json(&body), window, cx, |page: &mut Self, answer: Result<IgnoredAny, _>, window, cx| {
            page.busy = false;
            match answer {
                Ok(_) => {
                    for input in [&page.current, &page.password, &page.repeat] {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    success(window, cx, t::hosting::account::changed());
                    page.load(window, cx);
                },
                Err(error) => page.password_problem = Some(shared(&error.message)),
            }
        });
    }

    fn render_device(&self, device: &Device, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let id = device.id;
        h_flex().w_full().flex_wrap().gap_3().py_3().border_t_1().border_color(theme.border.opacity(0.6))
            .child(v_flex().flex_1().min_w_0()
                .child(div().font_medium().child(device_name(&device.device)))
                .child(div().text_sm().text_color(theme.muted_foreground)
                    .child(t::hosting::account::last_used(&format_time(device.last_seen_at).to_string(), &device.ip))))
            .child(if device.current {
                div().px_2().py_0p5().rounded_full().text_xs().font_medium().bg(theme.primary.opacity(0.15)).text_color(theme.primary)
                    .child(t::hosting::account::this_device()).into_any_element()
            } else {
                Button::new(("sign-out", id as u64)).small().disabled(self.busy).label(t::hosting::account::sign_out())
                    .on_click(cx.listener(move |page, _, window, cx| page.sign_out(id, window, cx))).into_any_element()
            })
    }
}

impl Page for AccountPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        back_button()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for AccountPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = |text: &'static str| div().text_sm().text_color(theme.muted_foreground).child(text);
        let rows: Option<Vec<_>> = self.devices.clone()
            .map(|devices| devices.iter().map(|device| self.render_device(device, cx).into_any_element()).collect());
        v_flex().w_full().max_w(px(900.)).px_8().py_6().gap_6()
            .children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, &theme)))
            .child(panel(&theme).gap_3()
                .child(section_header(UnluckyIcon::Globe, t::hosting::account::devices(), self.devices.as_ref().map(Vec::len), &theme))
                .child(muted(t::hosting::account::devices_hint()))
                .when(rows.is_none() && self.problem.is_none(), |panel| panel.child(Spinner::new()))
                .children(rows.map(|rows| v_flex().w_full().children(rows))))
            .child(panel(&theme).gap_3()
                .child(section_header(UnluckyIcon::CircleUser, t::hosting::account::password(), None, &theme))
                .child(v_flex().max_w(px(420.)).gap_4()
                    .child(labelled(t::hosting::account::current(), Input::new(&self.current)))
                    .child(v_flex().gap_1()
                        .child(labelled(t::hosting::account::new(), Input::new(&self.password)))
                        .child(muted(t::hosting::account::new_hint())))
                    .child(labelled(t::hosting::account::repeat(), Input::new(&self.repeat)))
                    .children(self.password_problem.clone().map(|problem| div().text_sm().text_color(theme.danger).child(problem)))
                    .child(h_flex().child(Button::new("change").label(t::hosting::account::change()).loading(self.busy)
                        .on_click(cx.listener(|page, _, window, cx| page.change_password(window, cx)))))))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::device_name;

    #[test]
    fn names_devices() {
        assert_eq!(device_name("UnluckyLauncher/1.0"), "Unlucky Launcher");
        let edge = device_name("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/140.0 Safari/537.36 Edg/140.0");
        assert!(edge.contains("Edge") && edge.contains("Windows"));
        assert_eq!(device_name("curl/8.1"), "curl/8.1");
    }
}
