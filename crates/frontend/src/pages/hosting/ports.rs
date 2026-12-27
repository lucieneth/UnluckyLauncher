//! All ports of the hosting: which are free and who uses the rest. Only for admins.

use std::{sync::Arc, time::Duration};

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Disableable, Sizable, StyledExt, button::ButtonVariants, h_flex, spinner::Spinner, v_flex};
use schema::hosting::{AddPortBody, BlockPortBody, HostingError, HostingMethod, MovePortBody, PortOverview, PortProtocol, PortPurpose, PortRow, PortStatus, UnreachablePort};
use serde::de::IgnoredAny;

use super::{Tone, admin_controls, ask, every, notice, servers_page::open_server, settings::network::purpose_name, shared, success};
use crate::component::controls::Button;
use crate::{
    component::section::{panel, section_header}, entity::{DataEntities, hosting::{json, show_error}}, icon::UnluckyIcon, 
    pages::page::Page, ui::PageType,
};

const RELOAD: Duration = Duration::from_secs(15);

pub struct PortsPage {
    data: DataEntities,
    overview: Option<PortOverview>,
    busy: bool,
    problem: Option<SharedString>,
    _reload: Task<()>,
}

impl PortsPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self { data: data.clone(), overview: None, busy: false, problem: None, _reload: every(RELOAD, window, cx, Self::load) };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ask(&self.data, HostingMethod::Get, "/ports", None, window, cx, |page: &mut Self, answer: Result<PortOverview, _>, _, _| match answer {
            Ok(overview) => {
                page.overview = Some(overview);
                page.problem = None;
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }

    fn change(&mut self, method: HostingMethod, path: String, body: Option<String>, done: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        ask(&self.data, method, path, body, window, cx, move |page: &mut Self, answer: Result<IgnoredAny, HostingError>, window, cx| {
            page.busy = false;
            match (answer, done) {
                (Ok(_), Some(done)) => success(window, cx, done),
                (Ok(_), None) => {},
                (Err(error), _) => show_error(&error, window, cx),
            }
            page.load(window, cx);
        });
    }

    fn register(&mut self, row: &PortRow, server: &Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        // The game port belongs to the settings of the server, an extra one can't be that
        let purpose = match row.purpose {
            None | Some(PortPurpose::Game) => PortPurpose::Other,
            Some(purpose) => purpose,
        };
        let label = row.label.clone().unwrap_or_else(|| purpose_name(purpose).into());
        let body = json(&AddPortBody { port: Some(row.port), purpose, label });
        let done = t::hosting::ports::registered(&row.port.to_string()).into();
        self.change(HostingMethod::Post, format!("/servers/{server}/ports"), body, Some(done), window, cx);
    }

    fn render_unreachable(&self, port: &UnreachablePort, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (server, from) = (port.server_id.clone(), port.port);
        let target = port.suggested_port.filter(|_| port.can_move);
        notice(Tone::Warning, shared(&port.message), cx.theme()).children(target.map(|to| {
            let name = to.to_string();
            Button::new(("move", from as u64)).small().disabled(self.busy).label(t::hosting::ports::move_to(&name))
                .on_click(cx.listener(move |page, _, window, cx| {
                    let done = t::hosting::ports::moved(&name).into();
                    page.change(HostingMethod::Post, format!("/servers/{server}/ports/move"), json(&MovePortBody { from, to }), Some(done), window, cx);
                }))
        }))
    }

    fn render_port(&self, row: &PortRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let port = row.port;
        let (status, color) = match row.status {
            PortStatus::Free => (t::hosting::ports::free(), theme.muted_foreground),
            PortStatus::InUse => (t::hosting::ports::in_use(), theme.success),
            PortStatus::Reserved => (t::hosting::ports::reserved(), theme.primary),
            PortStatus::Blocked => (t::hosting::ports::blocked(), theme.warning),
        };
        let use_name = row.label.as_ref().map(shared).or_else(|| row.purpose.map(|purpose| purpose_name(purpose).into()));
        let protocols = row.protocols.iter().map(|protocol| if *protocol == PortProtocol::Tcp { "TCP" } else { "UDP" }).collect::<Vec<_>>().join(" + ");
        let chip = |text: SharedString, color: Hsla| div().px_2().py_0p5().rounded_full().text_xs().font_medium().bg(color.opacity(0.15)).text_color(color).child(text);
        h_flex().w_full().flex_wrap().gap_3().py_2().min_h(px(46.)).border_t_1().border_color(theme.border.opacity(0.6))
            .child(div().w(px(64.)).font_family(theme.mono_font_family.clone()).child(port.to_string()))
            .child(div().w(px(120.)).child(h_flex().child(chip(status.into(), color))))
            .child(h_flex().flex_1().min_w_0().gap_2()
                .children(row.server_id.clone().map(|id| {
                    let name = row.server_name.as_ref().unwrap_or(&id);
                    Button::new(("server", port as u64)).link().small().label(shared(name)).on_click(move |_, window, cx| open_server(&id, window, cx))
                }))
                .children(use_name.map(|name| div().text_sm().text_color(theme.muted_foreground).child(name)))
                .when(!protocols.is_empty(), |line| line.child(chip(protocols.into(), theme.muted_foreground)))
                .when(row.unregistered, |line| line.child(chip(t::hosting::ports::unregistered().into(), theme.warning))))
            .children(row.server_id.clone().filter(|_| row.unregistered).map(|server| {
                let row = row.clone();
                Button::new(("register", port as u64)).small().disabled(self.busy).label(t::hosting::ports::register())
                    .on_click(cx.listener(move |page, _, window, cx| page.register(&row, &server, window, cx)))
            }))
            .when(matches!(row.status, PortStatus::Free | PortStatus::Blocked), |line| {
                let blocked = row.status == PortStatus::Free;
                let label = if blocked { t::hosting::ports::block() } else { t::hosting::ports::unblock() };
                line.child(Button::new(("block", port as u64)).small().disabled(self.busy).label(label).on_click(cx.listener(move |page, _, window, cx| {
                    page.change(HostingMethod::Put, format!("/ports/{port}"), json(&BlockPortBody { blocked }), None, window, cx);
                })))
            })
    }
}

impl Page for PortsPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        admin_controls(PageType::HostingPorts)
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for PortsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = v_flex().w_full().px_8().py_6().gap_6().children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, &theme)));
        let Some(overview) = self.overview.clone() else {
            return page.when(self.problem.is_none(), |page| page.child(Spinner::new()));
        };
        let unreachable: Vec<_> = overview.unreachable.iter().map(|port| self.render_unreachable(port, cx).into_any_element()).collect();
        let rows: Vec<_> = overview.ports.iter().map(|row| self.render_port(row, cx).into_any_element()).collect();
        let range = t::hosting::ports::range(&overview.min.to_string(), &overview.max.to_string());
        page.children(unreachable).child(panel(&theme).gap_3()
            .child(section_header(UnluckyIcon::Network, range, None, &theme))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::ports::hint()))
            .child(v_flex().w_full().children(rows)))
    }
}
