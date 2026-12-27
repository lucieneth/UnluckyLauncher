//! All servers of the hosting, or the form that signs in to it

use std::sync::Arc;

use bridge::message::MessageToBackend;
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Icon, Sizable, button::ButtonVariants, h_flex, spinner::Spinner, tooltip::Tooltip, v_flex, Theme};
use schema::hosting::{HostingConnection, HostingRole, HostingState, Server, ServerState};

use crate::deck::pad::OnPress;
use crate::component::controls::Button;
use crate::{
    component::{
        depth, empty_state::EmptyState, instance_list::banner_colors, motion::stagger_in, reorderable::SimpleDragPreview, responsive_grid::ResponsiveGrid,
        section::{lavender_button, panel, section_header},
    },
    entity::DataEntities,
    icon::UnluckyIcon,
    interface_config::{HEADING_FONT, InterfaceConfig},
    pages::{
        hosting::{Tone, actions::{self, Target}, has_plugins, job_progress, notice, server_tile, shared, sign_in::SignIn, software_line, state_pill},
        page::Page,
    },
    root, ui::PageType,
};

pub struct ServersPage {
    data: DataEntities,
    sign_in: Option<Entity<SignIn>>,
    dragged: Option<Arc<str>>,
    /// The card the pointer was over last while dragging
    drag_over: Option<Arc<str>>,
    _subscription: Subscription,
}

#[derive(Clone)]
struct ServerDrag {
    id: Arc<str>,
    name: SharedString,
}

/// Servers the way the user sorted them. New ones come after those.
fn in_order<'a>(servers: &'a [Server], order: &[Arc<str>]) -> Vec<&'a Server> {
    let mut servers: Vec<_> = servers.iter().collect();
    servers.sort_by_key(|server| order.iter().position(|id| *id == server.id).unwrap_or(usize::MAX));
    servers
}

fn move_to(order: &mut Vec<Arc<str>>, dragged: &Arc<str>, over: &Arc<str>) -> bool {
    let position = |wanted: &Arc<str>| order.iter().position(|id| id == wanted);
    let (Some(from), Some(to)) = (position(dragged), position(over)) else {
        return false;
    };
    let id = order.remove(from);
    order.insert(to, id);
    from != to
}

pub fn open_server(id: &Arc<str>, window: &mut Window, cx: &mut App) {
    root::switch_page(PageType::Server { id: shared(id) }, &[PageType::Servers], window, cx);
}

impl ServersPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        data.hosting.update(cx, |hosting, _| hosting.connect());
        let _subscription = cx.observe_in(&data.hosting, window, |page: &mut Self, _, window, cx| {
            page.update_sign_in(window, cx);
            cx.notify();
        });
        let mut page = Self { data: data.clone(), sign_in: None, dragged: None, drag_over: None, _subscription };
        page.update_sign_in(window, cx);
        page
    }

    fn update_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.data.hosting.read(cx).state.clone() {
            Some(HostingState::SignedOut { address, name }) => if self.sign_in.is_none() {
                let backend = self.data.backend_handle.clone();
                self.sign_in = Some(cx.new(|cx| SignIn::new(address, name, backend, window, cx)));
            },
            Some(HostingState::SignedIn { .. }) => self.sign_in = None,
            None => {},
        }
    }

    fn view_button(&self, server: &Server) -> Button {
        let id = server.id.clone();
        Button::new("view").label(t::hosting::view()).on_click(move |_, window, cx| open_server(&id, window, cx))
    }

    fn render_hero(&self, server: &Server, cx: &mut Context<Self>) -> AnyElement {
        let icon = server_tile(&server.name, self.data.hosting.read(cx).icon(&server.id), px(84.), px(14.), cx);
        let theme = cx.theme();
        let hint = match server.state {
            ServerState::Sleeping => t::hosting::sleeps_until_play().into(),
            _ => match &server.players {
                Some(players) => t::hosting::players_online(players.online as usize),
                None => super::state_name(server.state).to_string(),
            },
        };
        panel(theme).p_6()
            .child(h_flex().w_full().gap_5()
                .child(icon)
                .child(v_flex().flex_1().min_w_0().gap_1()
                    .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(theme.primary).child(t::hosting::last_played()))
                    .child(div().font_family(HEADING_FONT).font_weight(FontWeight::BOLD).text_size(rems(2.)).line_height(rems(2.3)).truncate().child(shared(&server.name)))
                    .child(h_flex().gap_3().text_sm().text_color(theme.muted_foreground)
                        .child(software_line(server))
                        .child(state_pill(server.state, theme))
                        .child(hint)))
                .child(h_flex().flex_none().gap_3()
                    .child(self.play_button(server, true, cx))
                    .child(self.view_button(server).large())))
            .into_any_element()
    }

    fn play_button(&self, server: &Server, large: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let enabled = !matches!(server.state, ServerState::Working | ServerState::Stopping);
        let data = self.data.clone();
        let id = server.id.clone();
        let is_off = actions::is_off(server) && server.state != ServerState::Sleeping;
        let label = if is_off { t::hosting::start_and_play() } else { t::instance::play() };
        let button = lavender_button("play", enabled, move |_, window, cx| super::play::open(&data, &id, window, cx))
            .gap_2().rounded(theme.radius).font_weight(FontWeight::BOLD)
            .aria_label(label)
            .child(Icon::new(UnluckyIcon::Play).small())
            .child(label);
        if large {
            depth::glow(button.h(px(44.)).min_w(px(150.)).px_6(), theme.radius, cx).into_any_element()
        } else {
            button.h(px(34.)).flex_1().px_3().text_sm().into_any_element()
        }
    }

    /// Moves the dragged server to the place of the one under the pointer.
    fn drag_over(&mut self, dragged: &Arc<str>, over: &Arc<str>, cx: &mut Context<Self>) {
        // The cards change places only with the next frame. Until then the pointer is still over
        // the same card, which would move them back.
        if self.drag_over.as_ref() == Some(over) {
            return;
        }
        self.drag_over = Some(over.clone());
        let hosting = self.data.hosting.read(cx);
        let (Some(address), Some(servers)) = (hosting.address(), &hosting.servers) else {
            return;
        };
        let saved = InterfaceConfig::get(cx).hosting_server_order.get(&address);
        let mut order: Vec<Arc<str>> = in_order(servers, saved.map_or(&[], Vec::as_slice))
            .into_iter().map(|server| server.id.clone()).collect();
        if move_to(&mut order, dragged, over) {
            InterfaceConfig::get_mut(cx).hosting_server_order.insert(address, order);
            cx.notify();
        }
    }

    /// One line under the state: what the server is doing, or what is wrong with it
    fn render_note(server: &Server, theme: &Theme) -> Option<AnyElement> {
        if let Some(job) = &server.job {
            return Some(job_progress(job, theme).into_any_element());
        }
        let problem = server.note.as_ref().filter(|_| matches!(server.state, ServerState::Crashed | ServerState::Sleeping));
        let (text, color) = match (problem, &server.backup_error) {
            (Some(note), _) => (shared(note), theme.danger),
            (None, Some(error)) => (shared(error), theme.warning),
            (None, None) => return None,
        };
        let full = text.clone();
        Some(h_flex().id("note").w_full().gap_1p5().text_sm().text_color(color)
            .child(Icon::new(UnluckyIcon::TriangleAlert).small().flex_none())
            .child(div().flex_1().min_w_0().truncate().child(text))
            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            .into_any_element())
    }

    fn render_card(&self, index: usize, server: &Server, can_sort: bool, cx: &mut Context<Self>) -> AnyElement {
        let icon = server_tile(&server.name, self.data.hosting.read(cx).icon(&server.id), px(52.), px(12.), cx);
        let play = self.play_button(server, false, cx);
        let target = Target::new(&self.data, server, cx);
        let is_dragged = self.drag_over.is_some() && cx.has_active_drag() && self.dragged.as_ref() == Some(&server.id);
        let theme = cx.theme();
        let (tint, _) = banner_colors(&server.name);
        let id = server.id.clone();
        let updates = server.mod_updates as usize;
        let updates_text = if has_plugins(server.software) { t::hosting::plugin_updates(updates) } else { t::hosting::mod_updates(updates) };
        let chip = || h_flex().h(px(24.)).px_2p5().gap_1p5().flex_none().rounded_full().text_xs()
            .bg(theme.muted_foreground.opacity(0.12)).text_color(theme.muted_foreground);

        let head = h_flex().id("open").relative().w_full().gap_3().p_4().cursor_pointer()
            .bg(linear_gradient(180., linear_color_stop(tint.opacity(0.5), 0.), linear_color_stop(tint.opacity(0.), 1.)))
            .rounded_t(theme.radius_lg)
            .on_press(move |_, window, cx| open_server(&id, window, cx))
            .child(icon)
            .child(v_flex().flex_1().min_w_0()
                .child(div().font_family(HEADING_FONT).font_weight(FontWeight::BOLD).text_lg().truncate().child(shared(&server.name)))
                .child(div().text_sm().text_color(theme.muted_foreground).truncate().child(software_line(server))))
            .when(can_sort, |head| {
                let drag = ServerDrag { id: server.id.clone(), name: shared(&server.name) };
                let page = cx.weak_entity();
                head.child(div().id("grip").flex().items_center().justify_center().size_8().flex_none().rounded(theme.radius)
                        .text_color(theme.muted_foreground)
                        .hover(|style| style.text_color(theme.foreground).bg(theme.foreground.opacity(0.08)))
                        .cursor_grab()
                        .child(UnluckyIcon::GripVertical)
                        .tooltip(|window, cx| Tooltip::new(t::hosting::drag_to_sort()).build(window, cx)))
                    .on_drag(drag, move |drag, _, _, cx| {
                        _ = page.update(cx, |page, _| {
                            page.dragged = Some(drag.id.clone());
                            page.drag_over = Some(drag.id.clone());
                        });
                        cx.new(|_| SimpleDragPreview { name: drag.name.clone() })
                    })
            });

        let card = v_flex().size_full().rounded(theme.radius_lg).overflow_hidden()
            .border_1().border_color(theme.border).bg(theme.popover)
            .child(depth::top_highlight(theme.radius_lg))
            .child(head)
            .child(v_flex().flex_1().w_full().px_4().pb_4().gap_3()
                .child(h_flex().w_full().gap_2().overflow_hidden()
                    .child(state_pill(server.state, theme))
                    .children(server.players.as_ref().map(|players| chip()
                        .child(Icon::new(UnluckyIcon::Users).xsmall())
                        .child(format!("{}/{}", players.online, players.max))))
                    .when(updates > 0, |row| row.child(chip().bg(theme.primary.opacity(0.14)).text_color(theme.primary)
                        .child(Icon::new(UnluckyIcon::Download).xsmall())
                        .child(updates_text))))
                .children(Self::render_note(server, theme))
                .child(div().flex_1())
                .child(h_flex().w_full().gap_2()
                    .child(play)
                    .children(actions::stop_button(&target, server).map(|button| button.small().h(px(34.))))
                    .child(self.view_button(server).outline().small().h(px(34.)))));

        let over = server.id.clone();
        let key = &server.id;
        stagger_in(div().size_full().child(depth::lift(SharedString::from(format!("hosting-server-{key}")), card)), format!("hosting-card-{key}"), index)
            .map(|card| div().size_full().when(is_dragged, |slot| slot.opacity(0.35)).child(card)
                .on_drag_move(cx.listener(move |page, event: &DragMoveEvent<ServerDrag>, window, cx| {
                    if cx.active_drag_cursor_style() != Some(CursorStyle::ClosedHand) {
                        cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
                    }
                    if event.bounds.contains(&event.event.position) {
                        let dragged = event.drag(cx).id.clone();
                        page.drag_over(&dragged, &over, cx);
                    }
                })))
            .into_any_element()
    }

    fn render_servers(&self, servers: &[Server], cx: &mut Context<Self>) -> Div {
        let hosting = self.data.hosting.read(cx);
        let is_admin = hosting.is_admin();
        let hosting_address = hosting.address();
        let can_send = is_admin || servers.iter().any(|server| server.role >= HostingRole::Manager);
        let last = hosting.account.as_ref().and_then(|account| account.last_played.clone())
            .and_then(|id| servers.iter().find(|server| server.id == id));
        let lost = match &hosting.state {
            Some(HostingState::SignedIn { connection: HostingConnection::Lost(problem), .. }) => Some(problem.clone()),
            _ => None,
        };
        let hero = last.map(|server| self.render_hero(server, cx));
        let order = hosting_address.and_then(|address| InterfaceConfig::get(cx).hosting_server_order.get(&address).cloned()).unwrap_or_default();
        // All cards are equally tall, so that sorting them doesn't move the rest of the page
        let height = if servers.iter().any(|server| Self::render_note(server, cx.theme()).is_some()) { px(222.) } else { px(186.) };
        let cards: Vec<_> = in_order(servers, &order).into_iter().enumerate()
            .map(|(index, server)| self.render_card(index, server, servers.len() > 1, cx)).collect();
        let theme = cx.theme();
        v_flex().w_full().px_8().py_6().gap_6()
            .children(lost.map(|problem| notice(Tone::Warning, t::hosting::lost(&problem), theme)))
            .children(hero)
            .child(v_flex().w_full().gap_3()
                .child(h_flex().w_full().gap_2().justify_between()
                    .child(section_header(UnluckyIcon::Server, t::hosting::your_servers(), Some(servers.len()), theme))
                    .child(h_flex().gap_2()
                        .when(can_send, |this| this.child(Button::new("send").ghost().icon(UnluckyIcon::ArrowUp).label(t::hosting::send::title())
                            .on_click(|_, window, cx| root::switch_page(PageType::SendInstance, &[PageType::Servers], window, cx))))
                        .when(is_admin, |this| this.child(Button::new("import").ghost().icon(UnluckyIcon::Download).label(t::hosting::import::button())
                            .on_click(|_, window, cx| root::switch_page(PageType::ImportServer, &[PageType::Servers], window, cx))))
                        .when(is_admin, |this| this.child(Button::new("new").primary().icon(UnluckyIcon::Plus).label(t::hosting::create::title())
                            .on_click(|_, window, cx| root::switch_page(PageType::NewServer, &[PageType::Servers], window, cx))))))
                .map(|section| if cards.is_empty() {
                    section.child(EmptyState::new(UnluckyIcon::Server, t::hosting::no_servers()).hint(t::hosting::no_servers_hint()))
                } else {
                    section.child(ResponsiveGrid::new(Size::new(AvailableSpace::Definite(px(320.)), AvailableSpace::Definite(height)))
                        .fill_columns().w_full().gap_4().children(cards))
                }))
    }
}

impl Page for ServersPage {
    fn controls(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let Some(HostingState::SignedIn { address, name, .. }) = &self.data.hosting.read(cx).state else {
            return div().into_any_element();
        };
        let backend = self.data.backend_handle.clone();
        h_flex().gap_2().text_sm()
            .child(h_flex().id("account").role(Role::Button).aria_label(t::hosting::account::title())
                .h(px(30.)).pl_2().pr_3().gap_2().rounded_full().cursor_pointer()
                .border_1().border_color(theme.border).bg(theme.popover)
                .hover(|style| style.border_color(theme.primary))
                .child(Icon::new(UnluckyIcon::CircleUser).small().text_color(theme.primary))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(shared(name)))
                .child(div().text_color(theme.muted_foreground).child(shared(address)))
                .tooltip(|window, cx| Tooltip::new(t::hosting::account::title()).build(window, cx))
                .on_press(|_, window, cx| root::switch_page(PageType::HostingAccount, &[PageType::Servers], window, cx)))
            .when(self.data.hosting.read(cx).is_admin(), |this| this.child(Button::new("manage").small().ghost().icon(UnluckyIcon::Settings2).label(t::hosting::manage::button())
                .on_click(|_, window, cx| root::switch_page(PageType::HostingUsers, &[PageType::Servers], window, cx))))
            .child(Button::new("disconnect").small().ghost().label(t::hosting::disconnect())
                .on_click(move |_, _, _| backend.send(MessageToBackend::HostingSignOut)))
            .into_any_element()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        self.sign_in.is_none()
    }
}

impl Render for ServersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(sign_in) = &self.sign_in {
            return sign_in.clone().into_any_element();
        }
        let hosting = self.data.hosting.read(cx);
        if let Some(servers) = hosting.servers.clone() {
            return self.render_servers(&servers, cx).into_any_element();
        }
        let lost = match &hosting.state {
            Some(HostingState::SignedIn { connection: HostingConnection::Lost(problem), .. }) => Some(problem.clone()),
            _ => None,
        };
        let theme = cx.theme();
        v_flex().w_full().px_8().py_6().gap_4()
            .map(|page| match lost {
                Some(problem) => page.child(notice(Tone::Warning, t::hosting::lost(&problem), theme)),
                None => page.child(h_flex().gap_3().text_color(theme.muted_foreground).child(Spinner::new()).child(t::hosting::sign_in::connecting())),
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn moves_servers_both_ways() {
        let ids = |text: &str| text.split(' ').map(Arc::from).collect::<Vec<Arc<str>>>();
        let mut order = ids("a b c d");
        assert!(move_to(&mut order, &"a".into(), &"c".into()));
        assert_eq!(order, ids("b c a d"));
        assert!(move_to(&mut order, &"d".into(), &"b".into()));
        assert_eq!(order, ids("d b c a"));
        assert!(!move_to(&mut order, &"d".into(), &"gone".into()));
        assert_eq!(order, ids("d b c a"));
    }
}
