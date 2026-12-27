//! Who is playing, who may join and who may not

use std::{sync::Arc, time::Duration};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Sizable, Theme, WindowExt, button::ButtonVariants, h_flex, input::InputState, spinner::Spinner,
    v_flex,
};
use schema::hosting::{HostingMethod, PlayerAction, PlayerActionBody, PlayerEntry, Players, ServerState, WhitelistBody};

use crate::component::controls::{Button, Input, Switch};
use crate::{
    component::section::{panel, section_header},
    entity::{DataEntities, hosting::HostingView},
    icon::UnluckyIcon,
    pages::hosting::{form_footer, shared, tab_body},
};

const RELOAD: Duration = Duration::from_secs(15);

pub struct PlayersTab {
    data: DataEntities,
    id: Arc<str>,
    players: Option<Players>,
    problem: Option<SharedString>,
    working: bool,
    /// Reload when this changes
    seen: (Option<u32>, Option<ServerState>),
    add: Entity<InputState>,
    op: Entity<InputState>,
    ban: Entity<InputState>,
    _subscription: Subscription,
    _reload: Task<()>,
}

impl HostingView for PlayersTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

fn is_player_name(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_.*-".contains(&byte))
}

fn contains(entries: &[PlayerEntry], name: &str) -> bool {
    entries.iter().any(|entry| entry.name.eq_ignore_ascii_case(name))
}

impl PlayersTab {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = |window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(t::hosting::players::name()))
        };
        let _subscription = cx.observe_in(&data.hosting, window, |page, _, window, cx| {
            let now = page.server_facts(cx);
            if page.seen != now {
                page.seen = now;
                page.load(window, cx);
            }
        });
        let _reload = cx.spawn_in(window, async move |page, cx| {
            loop {
                cx.background_executor().timer(RELOAD).await;
                if page.update_in(cx, |page, window, cx| page.load(window, cx)).is_err() {
                    return;
                }
            }
        });
        let mut page = Self {
            data: data.clone(), id, players: None, problem: None, working: false, seen: (None, None),
            add: name_input(window, cx), op: name_input(window, cx), ban: name_input(window, cx), _subscription, _reload,
        };
        page.seen = page.server_facts(cx);
        page.load(window, cx);
        page
    }

    fn server_facts(&self, cx: &App) -> (Option<u32>, Option<ServerState>) {
        let server = self.data.hosting.read(cx).server(&self.id);
        (server.and_then(|server| server.players.as_ref().map(|players| players.online)), server.map(|server| server.process_state))
    }

    fn load(&self, window: &Window, cx: &mut Context<Self>) {
        self.get::<Players>("/players", window, cx, |page, players, _, _| match players {
            Ok(players) => {
                page.players = Some(players);
                page.problem = None;
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }

    fn act(&mut self, action: PlayerAction, name: Arc<str>, reason: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        self.working = true;
        cx.notify();
        self.change(HostingMethod::Post, "/players", &PlayerActionBody { action, name, reason }, window, cx, |page, _, window, cx| {
            page.working = false;
            page.load(window, cx);
        });
    }

    fn act_from(&mut self, action: PlayerAction, input: Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        let name = input.read(cx).value().trim().to_string();
        if !is_player_name(&name) {
            crate::notifications::notify(window, gpui_component::notification::NotificationType::Error, t::hosting::players::bad_name(), cx);
            return;
        }
        if action == PlayerAction::Ban {
            self.ask_reason(action, name.into(), window, cx);
        } else {
            self.act(action, name.into(), "".into(), window, cx);
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Kick and ban have a reason the player sees
    fn ask_reason(&self, action: PlayerAction, name: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let reason = cx.new(|cx| InputState::new(window, cx));
        let page = cx.entity();
        let (title, text, button) = if action == PlayerAction::Kick {
            (t::hosting::players::kick_title(&name), t::hosting::players::kick_text(), t::hosting::players::kick())
        } else {
            (t::hosting::players::ban_title(&name), t::hosting::players::ban_text(), t::hosting::players::ban())
        };
        window.open_dialog(cx, move |dialog, _, cx| {
            let (page, name, reason_input) = (page.clone(), name.clone(), reason.clone());
            dialog.title(title.clone())
                .child(v_flex().gap_4()
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(text))
                    .child(crate::labelled(t::hosting::players::reason(), Input::new(&reason)))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t::hosting::players::reason_hint())))
                .footer(form_footer(button, true, move |window, cx| {
                    let reason: String = reason_input.read(cx).value().trim().chars().take(200).collect();
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| page.act(action, name.clone(), reason.into(), window, cx));
                }))
        });
    }

    fn action_button(&self, action: PlayerAction, name: &Arc<str>, label: &'static str, cx: &mut Context<Self>) -> Button {
        let id = SharedString::from(format!("{action:?}-{name}"));
        let name = name.clone();
        let button = Button::new(id).small().label(label).loading(self.working)
            .on_click(cx.listener(move |page, _, window, cx| match action {
                PlayerAction::Kick | PlayerAction::Ban => page.ask_reason(action, name.clone(), window, cx),
                _ => page.act(action, name.clone(), "".into(), window, cx),
            }));
        if action == PlayerAction::Ban { button.danger().outline() } else { button.ghost() }
    }

    fn row(name: &str, detail: Option<&Arc<str>>, theme: &Theme) -> Div {
        h_flex().w_full().min_h(px(46.)).gap_3().py_1p5().border_t_1().border_color(theme.border.opacity(0.6))
            .child(div().size(px(28.)).flex_none().rounded(theme.radius).bg(theme.primary.opacity(0.18)).text_color(theme.primary)
                .flex().items_center().justify_center().text_sm().font_weight(FontWeight::BOLD)
                .child(name.chars().next().unwrap_or('?').to_uppercase().to_string()))
            .child(v_flex().flex_1().min_w_0()
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name.to_string()))
                .children(detail.filter(|detail| !detail.is_empty())
                    .map(|detail| div().truncate().text_xs().text_color(theme.muted_foreground).child(shared(detail)))))
    }

    fn add_line(&self, input: &Entity<InputState>, action: PlayerAction, label: &'static str, cx: &mut Context<Self>) -> Div {
        let for_click = input.clone();
        h_flex().w_full().gap_2()
            .child(div().flex_1().min_w_0().child(Input::new(input)))
            .child(Button::new(label).label(label).loading(self.working)
                .on_click(cx.listener(move |page, _, window, cx| page.act_from(action, for_click.clone(), window, cx))))
    }

    fn empty(text: &'static str, theme: &Theme) -> Div {
        div().w_full().py_3().border_t_1().border_color(theme.border.opacity(0.6)).text_sm().text_color(theme.muted_foreground).child(text)
    }

    fn render_online(&self, players: &Players, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let running = self.data.hosting.read(cx).server(&self.id).is_some_and(|server| server.process_state.accepts_commands());
        let count = players.online_count.unwrap_or(0) as usize;
        let hidden = count.saturating_sub(players.online.len());
        panel(theme).w_full().p_5().gap_3()
            .child(section_header(UnluckyIcon::Users, t::hosting::players::online(), Some(count), theme))
            .when(count == 0 && players.online.is_empty(), |this| {
                this.child(Self::empty(if running { t::hosting::players::nobody_online() } else { t::hosting::players::not_running() }, theme))
            })
            .children(players.online.iter().map(|name| {
                let is_op = contains(&players.operators, name);
                Self::row(name, None, theme)
                    .when(is_op, |row| row.child(div().flex_none().px_2().rounded_full().text_xs().bg(theme.primary.opacity(0.2)).text_color(theme.primary).child("OP")))
                    .when(!contains(&players.whitelist, name), |row| {
                        row.child(self.action_button(PlayerAction::WhitelistAdd, name, t::hosting::players::to_whitelist(), cx))
                    })
                    .child(if is_op {
                        self.action_button(PlayerAction::Deop, name, t::hosting::players::remove_op(), cx)
                    } else {
                        self.action_button(PlayerAction::Op, name, t::hosting::players::make_op(), cx)
                    })
                    .child(self.action_button(PlayerAction::Kick, name, t::hosting::players::kick(), cx))
                    .child(self.action_button(PlayerAction::Ban, name, t::hosting::players::ban(), cx))
            }))
            .when(hidden > 0, |this| this.child(div().text_xs().text_color(theme.muted_foreground).child(t::hosting::players::hidden(hidden))))
    }

    fn render_lists(&self, players: &Players, theme: &Theme, cx: &mut Context<Self>) -> [Div; 3] {
        let whitelist = panel(theme).w_full().p_5().gap_3()
            .child(section_header(UnluckyIcon::CircleCheck, t::hosting::players::whitelist(), Some(players.whitelist.len()), theme))
            .child(Switch::new("whitelist").checked(players.whitelist_enabled).label(t::hosting::players::whitelist_only())
                .on_click(cx.listener(|page, enabled: &bool, window, cx| {
                    page.change(HostingMethod::Put, "/whitelist", &WhitelistBody { enabled: *enabled }, window, cx, |page, _, window, cx| page.load(window, cx));
                })))
            .child(self.add_line(&self.add, PlayerAction::WhitelistAdd, t::hosting::players::add_to_whitelist(), cx))
            .when(players.whitelist.is_empty(), |this| this.child(Self::empty(t::hosting::players::whitelist_empty(), theme)))
            .children(players.whitelist.iter().map(|entry| Self::row(&entry.name, entry.detail.as_ref(), theme)
                .child(self.action_button(PlayerAction::WhitelistRemove, &entry.name, t::hosting::remove(), cx))));
        let operators = panel(theme).w_full().p_5().gap_3()
            .child(section_header(UnluckyIcon::Star, t::hosting::players::operators(), Some(players.operators.len()), theme))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::players::operators_hint()))
            .child(self.add_line(&self.op, PlayerAction::Op, t::hosting::players::make_op(), cx))
            .when(players.operators.is_empty(), |this| this.child(Self::empty(t::hosting::players::operators_empty(), theme)))
            .children(players.operators.iter().map(|entry| Self::row(&entry.name, entry.detail.as_ref(), theme)
                .child(self.action_button(PlayerAction::Deop, &entry.name, t::hosting::players::remove_op(), cx))));
        let banned = panel(theme).w_full().p_5().gap_3()
            .child(section_header(UnluckyIcon::CircleX, t::hosting::players::banned(), Some(players.banned.len()), theme))
            .child(self.add_line(&self.ban, PlayerAction::Ban, t::hosting::players::ban(), cx))
            .when(players.banned.is_empty(), |this| this.child(Self::empty(t::hosting::players::banned_empty(), theme)))
            .children(players.banned.iter().map(|entry| Self::row(&entry.name, entry.detail.as_ref(), theme)
                .child(self.action_button(PlayerAction::Pardon, &entry.name, t::hosting::players::unban(), cx))));
        [whitelist, operators, banned]
    }
}

impl Render for PlayersTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(players) = self.players.clone() else {
            return tab_body("players").child(match &self.problem {
                Some(problem) => super::notice(super::Tone::Bad, problem.clone(), &theme).into_any_element(),
                None => h_flex().w_full().py_8().justify_center().child(Spinner::new()).into_any_element(),
            });
        };
        let online = self.render_online(&players, &theme, cx);
        let [whitelist, operators, banned] = self.render_lists(&players, &theme, cx);
        tab_body("players")
            .children(self.problem.clone().map(|problem| super::notice(super::Tone::Warning, problem, &theme)))
            .child(online)
            .child(whitelist)
            .child(h_flex().w_full().items_start().gap_4()
                .child(operators.flex_1().min_w_0())
                .child(banned.flex_1().min_w_0()))
    }
}
