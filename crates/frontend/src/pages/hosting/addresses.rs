//! Cloudflare: names of the servers in the user's own domain. Only for admins.

use std::{sync::Arc, time::Duration};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt, WindowExt, button::ButtonVariants, h_flex, input::InputState,
    spinner::Spinner, v_flex,
};
use schema::hosting::{DnsAddress, DnsConnectBody, DnsDisconnectBody, DnsOptionsBody, DnsServer, DnsState, DnsStatus, DnsTokenBody, DnsZone, HostingError, HostingMethod};
use serde::Serialize;

use super::{Tone, admin_controls, ask, every, form_footer, notice, servers_page::open_server, settings::{control, network::address_hint, row}, shared, success};
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox, Input, Switch};
use crate::{
    component::{
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, section::{panel, section_header}, select::{Select, SelectEvent, SelectState},
    },
    entity::{DataEntities, hosting::{json, show_error}}, icon::UnluckyIcon, labelled, pages::page::Page, ui::PageType,
};

const RELOAD: Duration = Duration::from_secs(10);
const TOKENS_URL: &str = "https://dash.cloudflare.com/profile/api-tokens";

#[derive(Serialize)]
struct Empty {}

fn address_name(address: DnsAddress) -> &'static str {
    match address {
        DnsAddress::Public => t::hosting::settings::public(),
        DnsAddress::Private => t::hosting::settings::private(),
        DnsAddress::Tailscale => "Tailscale",
    }
}

type AddressSelect = Entity<SelectState<NamedDropdown<DnsAddress>>>;

/// The addresses as they are being typed. Reloading the page must not touch them.
struct Options {
    private_ip: Entity<InputState>,
    tailscale_ip: Entity<InputState>,
    default_address: AddressSelect,
    automatic: bool,
}

pub struct AddressesPage {
    data: DataEntities,
    status: Option<DnsStatus>,
    options: Option<Options>,
    connect: Option<Entity<ConnectForm>>,
    busy: bool,
    problem: Option<SharedString>,
    _reload: Task<()>,
}

impl AddressesPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            data: data.clone(), status: None, options: None, connect: None, busy: false, problem: None, _reload: every(RELOAD, window, cx, Self::load),
        };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An answer from before a change would put the old state back
        if self.busy {
            return;
        }
        ask(&self.data, HostingMethod::Get, "/dns", None, window, cx, |page: &mut Self, answer: Result<DnsStatus, _>, window, cx| match answer {
            Ok(_) if page.busy => {},
            Ok(status) => page.show(status, window, cx),
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }

    fn show(&mut self, status: DnsStatus, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        if status.zone.is_none() {
            self.options = None;
            if self.connect.is_none() {
                self.connect = Some(self.connect_form(None, window, cx));
            }
        } else {
            self.connect = None;
            if self.options.is_none() {
                let ip = |ip: &Option<Arc<str>>, example: &'static str, window: &mut Window, cx: &mut Context<Self>| {
                    let value = ip.as_ref().map(shared).unwrap_or_default();
                    cx.new(|cx| InputState::new(window, cx).placeholder(example).default_value(value))
                };
                let addresses = [DnsAddress::Public, DnsAddress::Private, DnsAddress::Tailscale]
                    .map(|address| NamedDropdownItem { name: DropdownName::new(address_name(address)), item: address });
                let default_address = NamedDropdown::create_and_select(addresses.into(), status.default_address, window, cx);
                cx.subscribe(&default_address, |_, _, _: &SelectEvent<NamedDropdown<DnsAddress>>, cx| cx.notify()).detach();
                self.options = Some(Options {
                    private_ip: ip(&status.private_ip, "192.168.1.10", window, cx),
                    tailscale_ip: ip(&status.tailscale_ip, "100.101.102.103", window, cx),
                    default_address,
                    automatic: status.automatic,
                });
            }
        }
        self.status = Some(status);
        cx.notify();
    }

    /// `replaces` is the domain that stays when only the token changes
    fn connect_form(&self, replaces: Option<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) -> Entity<ConnectForm> {
        let data = self.data.clone();
        let form = cx.new(|cx| ConnectForm::new(data, replaces, window, cx));
        cx.subscribe_in(&form, window, |page, _, Connected(status): &Connected, window, cx| page.show(status.clone(), window, cx)).detach();
        form
    }

    fn send(&mut self, method: HostingMethod, path: &'static str, body: Option<String>, done: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        ask(&self.data, method, path, body, window, cx, move |page: &mut Self, answer: Result<DnsStatus, _>, window, cx| {
            page.busy = false;
            match answer {
                Ok(status) => {
                    page.show(status, window, cx);
                    if let Some(done) = done {
                        success(window, cx, done);
                    }
                },
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(options) = &self.options else { return };
        let ip = |input: &Entity<InputState>| Some(input.read(cx).value().trim().into()).filter(|ip: &Arc<str>| !ip.is_empty());
        let body = json(&DnsOptionsBody {
            private_ip: ip(&options.private_ip),
            tailscale_ip: ip(&options.tailscale_ip),
            default_address: options.default_address.read(cx).selected_value().copied().unwrap_or(DnsAddress::Public),
            automatic: options.automatic,
        });
        self.send(HostingMethod::Put, "/dns", body, Some(t::hosting::addresses::saved()), window, cx);
    }

    fn open_replace(&mut self, zone: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.connect_form(Some(zone), window, cx);
        window.open_dialog(cx, move |dialog, _, _| dialog.title(t::hosting::addresses::replace()).child(form.clone()));
    }

    fn open_disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|_| DisconnectForm { remove_records: true });
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, choice) = (page.clone(), form.clone());
            dialog.title(t::hosting::addresses::disconnect_title()).child(form.clone())
                .footer(form_footer(t::hosting::addresses::disconnect(), true, move |window, cx| {
                    let body = json(&DnsDisconnectBody { remove_records: choice.read(cx).remove_records });
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| {
                        page.send(HostingMethod::Post, "/dns/disconnect", body, Some(t::hosting::addresses::disconnected()), window, cx);
                    });
                }))
        });
    }

    fn render_server(&self, server: &DnsServer, main_problem: Option<&Arc<str>>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let dns = &server.dns;
        let (state, color) = match dns.state {
            DnsState::Off => (None, theme.muted_foreground),
            DnsState::Waiting => (Some(t::hosting::addresses::waiting()), theme.primary),
            DnsState::Ready => (Some(t::hosting::addresses::ready()), theme.success),
            DnsState::Failed => (Some(t::hosting::addresses::failed()), theme.danger),
        };
        let text = match (&dns.zone, dns.enabled) {
            (Some(zone), true) => {
                let ip = dns.ip.as_deref().unwrap_or("?");
                format!("{}.{zone} → {ip} ({})", dns.subdomain, address_name(dns.address))
            },
            _ => t::hosting::addresses::none().to_string(),
        };
        let id = server.id.clone();
        h_flex().id(SharedString::from(format!("dns-{id}"))).w_full().flex_wrap().gap_3().px_2().py_3().border_t_1().border_color(theme.border.opacity(0.6))
            .cursor_pointer().hover(|line| line.bg(theme.muted_foreground.opacity(0.08)))
            .on_press(move |_, window, cx| open_server(&id, window, cx))
            .child(v_flex().flex_1().min_w_0()
                .child(div().font_medium().child(shared(&server.name)))
                .child(div().text_sm().text_color(theme.muted_foreground).child(text))
                .children(dns.problem.as_ref().filter(|problem| Some(*problem) != main_problem)
                    .map(|problem| div().text_sm().text_color(theme.danger).child(shared(problem)))))
            .children(state.map(|state| div().px_2().py_0p5().rounded_full().text_xs().font_medium().bg(color.opacity(0.15)).text_color(color).child(state)))
    }

    fn render_options(&self, status: &DnsStatus, options: &Options, zone: &str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let default_address = options.default_address.read(cx).selected_value().copied().unwrap_or(status.default_address);
        let public_ip = status.public_ip.as_ref().map(shared).unwrap_or_else(|| t::hosting::addresses::unknown().into());
        panel(&theme).gap_3()
            .child(section_header(UnluckyIcon::Network, t::hosting::addresses::ips(), None, &theme))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::addresses::ips_hint()))
            .child(row(t::hosting::addresses::private_ip(), Some(t::hosting::addresses::private_hint().into()), control(Input::new(&options.private_ip)), &theme))
            .child(row(t::hosting::addresses::tailscale_ip(), Some(t::hosting::addresses::tailscale_hint().into()), control(Input::new(&options.tailscale_ip)), &theme))
            .child(row(t::hosting::addresses::public_ip(), Some(t::hosting::addresses::public_hint().into()),
                control(div().font_family(theme.mono_font_family.clone()).child(public_ip)), &theme))
            .child(row(t::hosting::addresses::automatic(), Some(t::hosting::addresses::automatic_hint(zone).into()),
                Switch::new("automatic").checked(options.automatic).on_click(cx.listener(|page, on: &bool, _, cx| {
                    if let Some(options) = &mut page.options {
                        options.automatic = *on;
                    }
                    cx.notify();
                })), &theme))
            .when(options.automatic, |panel| panel.child(row(t::hosting::addresses::default_address(), Some(address_hint(default_address).into()),
                control(Select::new(&options.default_address)), &theme)))
            .child(h_flex().child(Button::new("save").primary().label(t::hosting::addresses::save()).loading(self.busy)
                .on_click(cx.listener(|page, _, window, cx| page.save(window, cx)))))
    }
}

impl Page for AddressesPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        admin_controls(PageType::HostingAddresses)
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for AddressesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = |text: SharedString| div().text_sm().text_color(theme.muted_foreground).child(text);
        let page = v_flex().w_full().px_8().py_6().gap_6().children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, &theme)));
        let Some(status) = self.status.clone() else {
            return page.when(self.problem.is_none(), |page| page.child(Spinner::new()));
        };
        let Some(zone) = status.zone.clone() else {
            return page.child(panel(&theme).gap_3()
                .child(section_header(UnluckyIcon::Link, t::hosting::addresses::connect_title(), None, &theme))
                .child(muted(t::hosting::addresses::connect_hint().into()))
                .children(self.connect.clone()));
        };
        let servers: Vec<_> = status.servers.iter().map(|server| self.render_server(server, status.problem.as_ref(), cx).into_any_element()).collect();
        let options = self.options.as_ref().map(|options| self.render_options(&status, options, &zone, cx).into_any_element());
        let replaced = zone.clone();
        page.children(status.problem.as_ref().map(|problem| notice(Tone::Bad, shared(problem), &theme)))
            .child(panel(&theme).gap_3()
                .child(h_flex().w_full().justify_between()
                    .child(section_header(UnluckyIcon::Server, t::hosting::addresses::servers(), Some(servers.len()), &theme))
                    .child(Button::new("sync").small().disabled(self.busy).label(t::hosting::addresses::sync()).on_click(cx.listener(|page, _, window, cx| {
                        page.send(HostingMethod::Post, "/dns/sync", json(&Empty {}), None, window, cx);
                    }))))
                .child(muted(t::hosting::addresses::servers_hint().into()))
                .child(v_flex().w_full().children(servers)))
            .children(options)
            .child(panel(&theme).gap_3()
                .child(section_header(UnluckyIcon::Link, "Cloudflare", None, &theme))
                .child(muted(t::hosting::addresses::connected_to(&zone).into()))
                .child(h_flex().gap_3()
                    .child(Button::new("replace").disabled(self.busy).label(t::hosting::addresses::replace())
                        .on_click(cx.listener(move |page, _, window, cx| page.open_replace(replaced.clone(), window, cx))))
                    .child(Button::new("disconnect-dns").danger().outline().disabled(self.busy).label(t::hosting::addresses::disconnect())
                        .on_click(cx.listener(|page, _, window, cx| page.open_disconnect(window, cx))))))
    }
}

struct DisconnectForm {
    remove_records: bool,
}

impl Render for DisconnectForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = if self.remove_records { t::hosting::addresses::removed_hint() } else { t::hosting::addresses::kept_hint() };
        v_flex().gap_4()
            .child(t::hosting::addresses::disconnect_text())
            .child(v_flex().gap_1()
                .child(Checkbox::new("records").checked(self.remove_records).label(t::hosting::addresses::remove_records())
                    .on_click(cx.listener(|form, checked: &bool, _, cx| {
                        form.remove_records = *checked;
                        cx.notify();
                    })))
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(hint)))
    }
}

struct Connected(DnsStatus);

/// The token goes only to the hosting. The launcher does not keep it and never logs it.
struct ConnectForm {
    data: DataEntities,
    replaces: Option<Arc<str>>,
    token: Entity<InputState>,
    zones: Option<Entity<SelectState<NamedDropdown<Arc<str>>>>>,
    busy: bool,
    problem: Option<SharedString>,
}

impl EventEmitter<Connected> for ConnectForm {}

impl ConnectForm {
    fn new(data: DataEntities, replaces: Option<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let token = cx.new(|cx| InputState::new(window, cx).masked(true));
        cx.subscribe(&token, |form, _, event: &gpui_component::input::InputEvent, cx| {
            // The domains belong to the token that was there before
            if matches!(event, gpui_component::input::InputEvent::Change) {
                form.zones = None;
                form.problem = None;
                cx.notify();
            }
        }).detach();
        Self { data, replaces, token, zones: None, busy: false, problem: None }
    }

    fn token(&self, cx: &App) -> Arc<str> {
        self.token.read(cx).value().trim().into()
    }

    fn find_zones(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.token(cx);
        if !(20..=300).contains(&token.len()) || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            self.problem = Some(t::hosting::addresses::token_wrong().into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.problem = None;
        cx.notify();
        ask(&self.data, HostingMethod::Post, "/dns/zones", json(&DnsTokenBody { token }), window, cx, |form: &mut Self, answer: Result<Vec<DnsZone>, _>, window, cx| {
            form.busy = false;
            let zones = match answer {
                Ok(zones) => zones,
                Err(error) => {
                    form.problem = Some(shared(&error.message));
                    return;
                },
            };
            if let Some(zone) = form.replaces.clone() {
                match zones.iter().find(|candidate| candidate.name == zone) {
                    Some(found) => form.connect(found.id.clone(), window, cx),
                    None => form.problem = Some(t::hosting::addresses::not_seen(&zone).into()),
                }
                return;
            }
            let Some(first) = zones.first().map(|zone| zone.id.clone()) else {
                form.problem = Some(t::hosting::addresses::no_domain().into());
                return;
            };
            let items = zones.iter().map(|zone| NamedDropdownItem { name: DropdownName::new(shared(&zone.name)), item: zone.id.clone() }).collect();
            form.zones = Some(NamedDropdown::create_and_select(items, first, window, cx));
        });
    }

    fn connect(&mut self, zone_id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.problem = None;
        cx.notify();
        let body = json(&DnsConnectBody { token: self.token(cx), zone_id });
        ask(&self.data, HostingMethod::Post, "/dns/connect", body, window, cx, |form: &mut Self, answer: Result<DnsStatus, HostingError>, window, cx| {
            form.busy = false;
            match answer {
                Ok(status) => {
                    form.token.update(cx, |token, cx| token.set_value("", window, cx));
                    if form.replaces.is_some() {
                        window.close_dialog(cx);
                        success(window, cx, t::hosting::addresses::replaced());
                    } else {
                        success(window, cx, t::hosting::addresses::connected());
                    }
                    cx.emit(Connected(status));
                },
                Err(error) => form.problem = Some(shared(&error.message)),
            }
        });
    }
}

impl Render for ConnectForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let action = match (&self.replaces, &self.zones) {
            (Some(_), _) => t::hosting::addresses::replace(),
            (None, Some(_)) => t::hosting::addresses::connect(),
            (None, None) => t::hosting::addresses::next(),
        };
        v_flex().max_w(px(620.)).gap_4()
            .child(v_flex().gap_1()
                .child(h_flex().flex_wrap().gap_2().child(t::hosting::addresses::step_open())
                    .child(Button::new("cloudflare").link().small().icon(UnluckyIcon::ExternalLink).label(t::hosting::addresses::open_cloudflare())
                        .on_click(|_, _, cx| cx.open_url(TOKENS_URL))))
                .child(t::hosting::addresses::step_permissions())
                .child(t::hosting::addresses::step_zone()))
            .child(v_flex().gap_1()
                .child(labelled(t::hosting::addresses::token(), Input::new(&self.token)))
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::addresses::token_hint())))
            .children(self.zones.as_ref().map(|zones| labelled(t::hosting::addresses::domain(), Select::new(zones))))
            .children(self.problem.clone().map(|problem| div().text_sm().text_color(theme.danger).child(problem)))
            .child(h_flex().child(Button::new("connect").primary().label(action).loading(self.busy).on_click(cx.listener(|form, _, window, cx| {
                match form.zones.as_ref().and_then(|zones| zones.read(cx).selected_value().cloned()) {
                    Some(zone) => form.connect(zone, window, cx),
                    None => form.find_zones(window, cx),
                }
            }))))
    }
}
