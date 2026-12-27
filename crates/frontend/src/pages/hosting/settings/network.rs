//! The ports of a server and its address in Cloudflare.

use std::{sync::Arc, time::Duration};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, StyledExt, Disableable, Sizable, WindowExt, button::ButtonVariants, h_flex, input::{InputEvent, InputState},
    notification::NotificationType, v_flex,
};
use schema::hosting::{
    AddPortBody, DnsAddress, DnsState, HostingMethod, MainPortBody, PortOverview, PortPurpose, PortRow, PortStatus, ServerDns, ServerDnsBody,
    ServerState,
};

use super::{control, row};
use crate::component::controls::{Button, Input, Switch};
use crate::{
    component::{
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, section::{panel, section_header}, select::{Select, SelectEvent, SelectState},
    },
    entity::{DataEntities, hosting::{HostingView, call, json, show_error}},
    icon::UnluckyIcon,
    labelled,
    notifications::notify,
    pages::hosting::{Tone, confirm, form_footer, notice, shared},
};

const RELOAD: Duration = Duration::from_secs(10);

type Ports = Entity<SelectState<NamedDropdown<u16>>>;

pub(in crate::pages::hosting) fn purpose_name(purpose: PortPurpose) -> &'static str {
    match purpose {
        PortPurpose::Game => t::hosting::settings::port_game(),
        PortPurpose::Voice => t::hosting::settings::port_voice(),
        PortPurpose::Map => t::hosting::settings::port_map(),
        PortPurpose::Other => t::hosting::settings::port_other(),
    }
}

pub(in crate::pages::hosting) fn address_hint(address: DnsAddress) -> &'static str {
    match address {
        DnsAddress::Public => t::hosting::settings::public_hint(),
        DnsAddress::Private => t::hosting::settings::private_hint(),
        DnsAddress::Tailscale => t::hosting::settings::tailscale_hint(),
    }
}

/// The free ones, and the current one marked
pub(in crate::pages::hosting) fn port_items(overview: &PortOverview, own: Option<u16>) -> Vec<NamedDropdownItem<u16>> {
    let mut ports: Vec<u16> = overview.ports.iter().filter(|row| row.status == PortStatus::Free).map(|row| row.port).chain(own).collect();
    ports.sort_unstable();
    ports.dedup();
    ports.into_iter().map(|port| NamedDropdownItem {
        name: DropdownName::new(if Some(port) == own { t::hosting::settings::port_current(&port.to_string()) } else { port.to_string() }),
        item: port,
    }).collect()
}

struct AddPortForm {
    purpose: Entity<SelectState<NamedDropdown<PortPurpose>>>,
    label: Entity<InputState>,
    port: Ports,
}

impl AddPortForm {
    fn new(overview: &PortOverview, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let purposes = [PortPurpose::Voice, PortPurpose::Map, PortPurpose::Other].into_iter()
            .map(|purpose| NamedDropdownItem { name: DropdownName::new(purpose_name(purpose)), item: purpose }).collect();
        let ports = port_items(overview, None);
        let port = match ports.first().map(|first| first.item) {
            Some(first) => NamedDropdown::create_and_select(ports, first, window, cx),
            None => NamedDropdown::create(ports, window, cx),
        };
        Self {
            purpose: NamedDropdown::create_and_select(purposes, PortPurpose::Voice, window, cx),
            label: cx.new(|cx| InputState::new(window, cx).placeholder("BlueMap")),
            port,
        }
    }

    fn body(&self, cx: &App) -> AddPortBody {
        let purpose = self.purpose.read(cx).selected_value().copied().unwrap_or(PortPurpose::Other);
        let label = self.label.read(cx).value();
        let label = if label.trim().is_empty() { purpose_name(purpose).to_string() } else { label.trim().chars().take(60).collect() };
        AddPortBody { port: self.port.read(cx).selected_value().copied(), purpose, label: label.into() }
    }
}

impl Render for AddPortForm {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_3()
            .child(t::hosting::settings::add_port_text())
            .child(labelled(t::hosting::settings::used_for(), Select::new(&self.purpose)))
            .child(labelled(t::hosting::settings::port_label(), Input::new(&self.label)))
            .child(labelled(t::hosting::settings::port(), Select::new(&self.port)))
    }
}

pub struct NetworkSettings {
    data: DataEntities,
    id: Arc<str>,
    overview: Option<PortOverview>,
    main_port: Option<Ports>,
    /// What the list of ports was made from
    offered: Vec<u16>,
    dns: Option<ServerDns>,
    dns_enabled: bool,
    subdomain: Entity<InputState>,
    address: Entity<SelectState<NamedDropdown<DnsAddress>>>,
    saving: bool,
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
    _reload: Task<()>,
}

impl HostingView for NetworkSettings {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl NetworkSettings {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subdomain = cx.new(|cx| InputState::new(window, cx).placeholder("smp"));
        let address = NamedDropdown::create_and_select(vec![
            NamedDropdownItem { name: DropdownName::translated(t::hosting::settings::public), item: DnsAddress::Public },
            NamedDropdownItem { name: DropdownName::translated(t::hosting::settings::private), item: DnsAddress::Private },
            NamedDropdownItem { name: DropdownName::new("Tailscale"), item: DnsAddress::Tailscale },
        ], DnsAddress::Public, window, cx);
        let _subscriptions = vec![
            cx.observe(&data.hosting, |_, _, cx| cx.notify()),
            cx.subscribe(&subdomain, |_, _, event: &InputEvent, cx| if matches!(event, InputEvent::Change) { cx.notify() }),
            cx.subscribe(&address, |_, _, _: &SelectEvent<NamedDropdown<DnsAddress>>, cx| cx.notify()),
        ];
        let _reload = cx.spawn_in(window, async move |page, cx| {
            loop {
                cx.background_executor().timer(RELOAD).await;
                if page.update_in(cx, |page, window, cx| page.load(window, cx)).is_err() {
                    return;
                }
            }
        });
        let mut page = Self {
            data: data.clone(), id, overview: None, main_port: None, offered: Vec::new(), dns: None, dns_enabled: false, subdomain, address,
            saving: false, problem: None, _subscriptions, _reload,
        };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &Window, cx: &mut Context<Self>) {
        let request = call::<PortOverview>(self.backend(), HostingMethod::Get, "/ports".into(), None);
        cx.spawn_in(window, async move |page, cx| {
            let answer = request.await;
            _ = page.update_in(cx, |page, window, cx| {
                match answer {
                    Ok(overview) => {
                        page.problem = None;
                        page.show_ports(overview, window, cx);
                    },
                    Err(error) => page.problem = Some(shared(&error.message)),
                }
                cx.notify();
            });
        }).detach();
        self.get::<ServerDns>("/dns", window, cx, |page, answer, window, cx| if let Ok(dns) = answer {
            if page.dns.is_none() {
                page.fill_address(&dns, window, cx);
            }
            page.dns = Some(dns);
        });
    }

    fn own_port(&self, cx: &App) -> Option<u16> {
        self.data.hosting.read(cx).server(&self.id).and_then(|server| server.port)
    }

    fn show_ports(&mut self, overview: PortOverview, window: &mut Window, cx: &mut Context<Self>) {
        let own = self.own_port(cx);
        let items = port_items(&overview, own);
        let offered: Vec<u16> = items.iter().map(|item| item.item).collect();
        self.overview = Some(overview);
        let Some(select) = &self.main_port else {
            let select = match own {
                Some(own) => NamedDropdown::create_and_select(items, own, window, cx),
                None => NamedDropdown::create(items, window, cx),
            };
            self._subscriptions.push(cx.subscribe(&select, |_, _, _: &SelectEvent<NamedDropdown<u16>>, cx| cx.notify()));
            (self.main_port, self.offered) = (Some(select), offered);
            return;
        };
        if offered != self.offered {
            select.update(cx, |select, cx| {
                let selected = select.selected_value().copied().filter(|port| offered.contains(port)).or(own);
                select.set_items(NamedDropdown::new(items), window, cx);
                if let Some(selected) = selected {
                    select.set_selected_value(&selected, window, cx);
                }
            });
            self.offered = offered;
        }
    }

    fn fill_address(&mut self, dns: &ServerDns, window: &mut Window, cx: &mut Context<Self>) {
        self.dns_enabled = dns.enabled;
        self.subdomain.update(cx, |input, cx| input.set_value(dns.subdomain.to_string(), window, cx));
        self.address.update(cx, |select, cx| select.set_selected_value(&dns.address, window, cx));
    }

    fn save_main_port(&mut self, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = true;
        cx.notify();
        self.change(HostingMethod::Put, "/port", &MainPortBody { port }, window, cx, |page, ok, window, cx| {
            page.saving = false;
            if ok {
                let runs = page.data.hosting.read(cx).server(&page.id)
                    .is_some_and(|server| !matches!(server.process_state, ServerState::Stopped | ServerState::Crashed));
                let text = if runs { t::hosting::settings::saved_restart() } else { t::hosting::settings::saved() };
                notify(window, NotificationType::Success, text, cx);
                page.load(window, cx);
            }
        });
    }

    fn save_address(&mut self, body: ServerDnsBody, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = true;
        cx.notify();
        self.ask::<ServerDns>(HostingMethod::Put, "/dns", json(&body), window, cx, |page, answer, window, cx| {
            page.saving = false;
            match answer {
                Ok(dns) => {
                    match dns.state {
                        DnsState::Ready => notify(window, NotificationType::Success, t::hosting::settings::address_ready(), cx),
                        DnsState::Off => notify(window, NotificationType::Success, t::hosting::settings::saved(), cx),
                        DnsState::Waiting | DnsState::Failed => {},
                    }
                    page.fill_address(&dns, window, cx);
                    page.dns = Some(dns);
                },
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    fn add_port(&mut self, body: &AddPortBody, window: &mut Window, cx: &mut Context<Self>) {
        self.change(HostingMethod::Post, "/ports", body, window, cx, |page, ok, window, cx| if ok {
            notify(window, NotificationType::Success, t::hosting::settings::saved(), cx);
            page.load(window, cx);
        });
    }

    fn ask_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(overview) = &self.overview else { return };
        let form = cx.new(|cx| AddPortForm::new(overview, window, cx));
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (page, filled) = (page.clone(), form.clone());
            let ready = form.read(cx).port.read(cx).selected_value().is_some();
            dialog.title(t::hosting::settings::add_port()).child(form.clone())
                .footer(form_footer(t::hosting::settings::add_port(), ready, move |window, cx| {
                    let body = filled.read(cx).body(cx);
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| page.add_port(&body, window, cx));
                }))
        });
    }

    fn ask_remove(&mut self, port: u16, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity();
        confirm(
            t::hosting::settings::remove_port(&port.to_string()), t::hosting::settings::remove_port_text(label), t::hosting::settings::remove(),
            true, window, cx, move |window, cx| page.update(cx, |page, cx| {
                page.ask::<serde::de::IgnoredAny>(HostingMethod::Delete, &format!("/ports/{port}"), None, window, cx, |page, answer, window, cx| {
                    if let Err(error) = answer {
                        show_error(&error, window, cx);
                    }
                    page.load(window, cx);
                });
            }),
        );
    }

    fn render_main_port(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let own = self.own_port(cx);
        let changed = self.main_port.as_ref().and_then(|select| select.read(cx).selected_value().copied()).filter(|port| Some(*port) != own);
        let has_address = self.dns.as_ref().is_some_and(|dns| dns.enabled);
        panel(theme)
            .child(section_header(UnluckyIcon::Network, t::hosting::settings::main_port(), None, theme))
            .children(self.main_port.as_ref().map(|select| {
                row(t::hosting::settings::port(), Some(t::hosting::settings::main_port_hint().into()), control(Select::new(select)), theme)
            }))
            .when_some(changed, |this, port| this
                .child(notice(Tone::Warning, if has_address {
                    t::hosting::settings::port_warning_dns()
                } else {
                    t::hosting::settings::port_warning()
                }, theme))
                .child(Button::new("change-port").primary().self_start().label(t::hosting::settings::change_port()).disabled(self.saving)
                    .on_click(cx.listener(move |page, _, window, cx| page.save_main_port(port, window, cx)))))
    }

    fn render_address(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let panel = panel(theme).child(section_header(UnluckyIcon::Globe, t::hosting::settings::address_title(), None, theme));
        let Some(dns) = &self.dns else { return panel };
        let Some(zone) = &dns.zone else {
            return panel.child(div().text_color(theme.muted_foreground).child(t::hosting::settings::no_cloudflare()));
        };
        let body = ServerDnsBody {
            enabled: self.dns_enabled,
            subdomain: self.subdomain.read(cx).value().trim().into(),
            address: self.address.read(cx).selected_value().copied().unwrap_or(dns.address),
        };
        let is_same = body.enabled == dns.enabled && (!body.enabled || (body.subdomain == dns.subdomain && body.address == dns.address));
        let state = match dns.state {
            DnsState::Off => None,
            DnsState::Waiting => Some((t::hosting::settings::dns_waiting(), theme.warning)),
            DnsState::Ready => Some((t::hosting::settings::dns_ready(), theme.success)),
            DnsState::Failed => Some((t::hosting::settings::dns_failed(), theme.danger)),
        };
        let full_name = if body.subdomain.is_empty() { zone.to_string() } else { format!("{}.{zone}", body.subdomain) };
        let hint = address_hint(body.address);
        panel
            .child(row(
                t::hosting::settings::keep_address(), Some(t::hosting::settings::keep_address_hint().into()),
                Switch::new("dns").checked(self.dns_enabled).on_click(cx.listener(|page, on: &bool, _, cx| {
                    page.dns_enabled = *on;
                    cx.notify();
                })), theme,
            ))
            .when(self.dns_enabled, |this| this
                .child(row(t::hosting::settings::name(), Some(full_name.into()), control(Input::new(&self.subdomain)), theme))
                .child(row(t::hosting::settings::ip_address(), Some(hint.into()), control(Select::new(&self.address)), theme)))
            .children(dns.problem.as_ref().map(|problem| notice(Tone::Bad, shared(problem), theme)))
            .child(h_flex().gap_3()
                .child(Button::new("save-address").primary().label(t::hosting::settings::save_address()).loading(self.saving)
                    .disabled(is_same || self.saving)
                    .on_click(cx.listener(move |page, _, window, cx| page.save_address(body.clone(), window, cx))))
                .children(state.map(|(name, color)| div().text_sm().font_medium().text_color(color).child(match &dns.ip {
                    Some(ip) => format!("{name}, {ip}"),
                    None => name.to_string(),
                }))))
    }

    fn render_port(&self, port: &PortRow, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let number = port.port;
        let purpose = port.purpose.unwrap_or(PortPurpose::Other);
        let label: Arc<str> = port.label.clone().unwrap_or_else(|| purpose_name(purpose).into());
        let detail = if port.unregistered {
            Some(t::hosting::settings::unregistered())
        } else {
            Some(purpose_name(purpose)).filter(|name| *name != &*label)
        };
        let button = if port.unregistered {
            let purpose = if purpose == PortPurpose::Game { PortPurpose::Other } else { purpose };
            let body = AddPortBody { port: Some(number), purpose, label };
            Button::new(("register", usize::from(number))).outline().small().icon(UnluckyIcon::Plus).label(t::hosting::settings::register())
                .on_click(cx.listener(move |page, _, window, cx| page.add_port(&body, window, cx)))
        } else {
            let label = label.clone();
            Button::new(("remove", usize::from(number))).ghost().small().icon(UnluckyIcon::Trash2).tooltip(t::hosting::settings::remove())
                .on_click(cx.listener(move |page, _, window, cx| page.ask_remove(number, &label, window, cx)))
        };
        let name = port.label.clone().unwrap_or_else(|| purpose_name(purpose).into());
        h_flex().w_full().min_h(px(46.)).gap_3().py_1p5().border_t_1().border_color(theme.border.opacity(0.6))
            .child(div().w(px(64.)).flex_none().font_family(theme.mono_font_family.clone()).child(number.to_string()))
            .child(h_flex().flex_1().min_w_0().gap_2()
                .child(shared(&name))
                .children(detail.map(|detail| div().text_sm().text_color(theme.muted_foreground).child(detail))))
            .child(button)
    }
}

impl Render for NetworkSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let own = self.own_port(cx);
        let ports = self.overview.as_ref().map(|overview| overview.ports.iter()
            .filter(|port| port.server_id.as_ref() == Some(&self.id) && Some(port.port) != own && port.purpose != Some(PortPurpose::Game))
            .map(|port| self.render_port(port, cx)).collect::<Vec<_>>());
        let main_port = self.render_main_port(cx);
        let address = self.render_address(cx);
        let theme = cx.theme();
        let unreachable = self.overview.iter().flat_map(|overview| &overview.unreachable).filter(|port| port.server_id == self.id)
            .map(|port| notice(Tone::Warning, shared(&port.message), theme)).collect::<Vec<_>>();
        v_flex().w_full().gap_4()
            .children(self.problem.as_ref().map(|problem| notice(Tone::Bad, problem.clone(), theme)))
            .child(main_port)
            .child(address)
            .child(panel(theme)
                .child(h_flex().w_full().justify_between()
                    .child(section_header(UnluckyIcon::Link, t::hosting::settings::other_ports(), None, theme))
                    .child(Button::new("add-port").outline().icon(UnluckyIcon::Plus).label(t::hosting::settings::add_port())
                        .disabled(self.overview.is_none()).on_click(cx.listener(|page, _, window, cx| page.ask_add(window, cx)))))
                .children(unreachable)
                .map(|this| match ports {
                    Some(ports) if ports.is_empty() => {
                        this.child(div().text_color(theme.muted_foreground).child(t::hosting::settings::no_ports()))
                    },
                    ports => this.children(ports.into_iter().flatten()),
                }))
    }
}
