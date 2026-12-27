//! Who may use the hosting, and what they did there. Only for admins.

use std::sync::Arc;

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt, WindowExt, h_flex, input::InputState, spinner::Spinner,
    v_flex,
};
use schema::hosting::{AuditEntry, Grant, HostingError, HostingMethod, HostingRole, HostingState, Invite, Server, User, UserBody, UserStatus};
use serde::{Serialize, de::{DeserializeOwned, IgnoredAny}};

use super::{Tone, admin_controls, confirm, form_footer, format_time, notice, shared};
use crate::component::controls::{Button, Input, Switch};
use crate::{
    component::{
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, section::{panel, section_header}, select::{Select, SelectState},
    },
    entity::{DataEntities, hosting::{call, json, show_error}},
    icon::UnluckyIcon,
    labelled,
    pages::page::Page, ui::PageType,
};

const MAX_NAME: usize = 32;
/// How many entries the hosting sends at once
const HISTORY_PAGE: usize = 100;

fn role_name(role: Option<HostingRole>) -> &'static str {
    match role {
        None => t::hosting::users::no_access(),
        Some(HostingRole::Operator) => t::hosting::users::operator(),
        Some(HostingRole::Manager | HostingRole::Admin) => t::hosting::users::manager(),
    }
}

/// What an account can reach, in one line
fn access_text(user: &User, servers: &[Server]) -> String {
    if user.is_admin {
        return t::hosting::users::all_servers().to_string();
    }
    let access: Vec<String> = user.grants.iter().filter_map(|grant| {
        let server = servers.iter().find(|server| server.id == grant.server_id)?;
        Some(format!("{} ({})", server.name, role_name(Some(grant.role))))
    }).collect();
    if access.is_empty() { t::hosting::users::no_servers().to_string() } else { access.join(", ") }
}

fn invite_link(address: &str, token: &str) -> String {
    format!("{}/invite#{token}", address.trim_end_matches('/'))
}

pub struct UsersPage {
    data: DataEntities,
    users: Option<Vec<User>>,
    history: Vec<AuditEntry>,
    /// The last answer was a full page, so there may be more
    has_older: bool,
    busy: bool,
    problem: Option<SharedString>,
}

impl UsersPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self { data: data.clone(), users: None, history: Vec::new(), has_older: false, busy: false, problem: None };
        page.load(window, cx);
        page
    }

    fn ask<T: DeserializeOwned + 'static>(
        &mut self, method: HostingMethod, path: String, body: Option<String>, window: &mut Window, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<T, HostingError>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let request = call::<T>(self.data.backend_handle.clone(), method, path, body);
        cx.spawn_in(window, async move |page, cx| {
            let answer = request.await;
            _ = page.update_in(cx, |page, window, cx| {
                then(page, answer, window, cx);
                cx.notify();
            });
        }).detach();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask::<Vec<User>>(HostingMethod::Get, "/users".into(), None, window, cx, |page, answer, _, _| match answer {
            Ok(users) => (page.users, page.problem) = (Some(users), None),
            Err(error) => page.problem = Some(shared(&error.message)),
        });
        self.load_history(None, window, cx);
    }

    fn load_history(&mut self, before: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        let path = before.map_or("/audit".to_string(), |before| format!("/audit?before={before}"));
        self.ask::<Vec<AuditEntry>>(HostingMethod::Get, path, None, window, cx, move |page, answer, window, cx| match answer {
            Ok(entries) => {
                page.has_older = entries.len() >= HISTORY_PAGE;
                if before.is_none() {
                    page.history = entries;
                } else {
                    page.history.extend(entries);
                }
            },
            Err(error) => show_error(&error, window, cx),
        });
    }

    /// Runs one change at a time and reads everything again after it.
    fn change<T: DeserializeOwned + 'static>(
        &mut self, method: HostingMethod, path: String, body: Option<String>, window: &mut Window, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        self.ask::<T>(method, path, body, window, cx, |page, answer, window, cx| {
            page.busy = false;
            match answer {
                Ok(answer) => then(page, answer, window, cx),
                Err(error) => show_error(&error, window, cx),
            }
            page.load(window, cx);
        });
    }

    fn own_name(&self, cx: &App) -> Option<(Arc<str>, Arc<str>)> {
        match &self.data.hosting.read(cx).state {
            Some(HostingState::SignedIn { address, name, .. }) => Some((address.clone(), name.clone())),
            _ => None,
        }
    }

    fn open_form(&mut self, user: Option<User>, is_self: bool, window: &mut Window, cx: &mut Context<Self>) {
        let servers = self.data.hosting.read(cx).servers.clone().unwrap_or_default();
        let title: SharedString = match &user {
            Some(user) => t::hosting::users::edit_title(&user.name).into(),
            None => t::hosting::users::invite().into(),
        };
        let action = if user.is_some() { t::hosting::files::save() } else { t::hosting::users::create_invite() };
        let id = user.as_ref().map(|user| user.id);
        let form = cx.new(|cx| UserForm::new(user.as_ref(), is_self, &servers, window, cx));
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, filled) = (page.clone(), form.clone());
            dialog.title(title.clone()).child(form.clone()).footer(form_footer(action, true, move |window, cx| {
                let Some(body) = filled.read(cx).body(cx) else {
                    filled.update(cx, |form, cx| {
                        form.name_wrong = true;
                        cx.notify();
                    });
                    return;
                };
                window.close_dialog(cx);
                page.update(cx, |page, cx| match id {
                    Some(id) => page.change::<User>(HostingMethod::Patch, format!("/users/{id}"), json(&body), window, cx, |_, _, _, _| {}),
                    None => page.change::<Invite>(HostingMethod::Post, "/users".into(), json(&body), window, cx, |page, invite, window, cx| {
                        page.show_invite(invite, window, cx);
                    }),
                });
            }))
        });
    }

    fn show_invite(&mut self, invite: Invite, window: &mut Window, cx: &mut Context<Self>) {
        let Some((address, _)) = self.own_name(cx) else { return };
        let link: SharedString = invite_link(&address, &invite.token).into();
        let title: SharedString = t::hosting::users::link_title(&invite.user.name).into();
        let text: SharedString = t::hosting::users::link_text(&invite.user.name, &format_time(invite.expires_at)).into();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let copied = link.clone();
            dialog.title(title.clone())
                .child(v_flex().gap_3()
                    .child(div().text_sm().text_color(theme.muted_foreground).child(text.clone()))
                    .child(div().p_3().rounded(theme.radius).bg(theme.muted).text_sm().font_family(theme.mono_font_family.clone()).child(link.clone())))
                .footer(form_footer(t::hosting::users::copy_link(), true, move |window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string()));
                    crate::notifications::notify(window, gpui_component::notification::NotificationType::Success, t::hosting::users::copied(), cx);
                }))
        });
    }

    fn new_link(&mut self, user: &User, window: &mut Window, cx: &mut Context<Self>) {
        let path = format!("/users/{}/invite", user.id);
        if user.status != UserStatus::Active {
            self.change::<Invite>(HostingMethod::Post, path, json(&Empty {}), window, cx, |page, invite, window, cx| page.show_invite(invite, window, cx));
            return;
        }
        let page = cx.entity();
        confirm(
            t::hosting::users::new_password_title(&user.name), t::hosting::users::new_password_text(&user.name), t::hosting::users::create_link(), false,
            window, cx, move |window, cx| {
                let path = path.clone();
                page.update(cx, |page, cx| page.change::<Invite>(HostingMethod::Post, path, json(&Empty {}), window, cx, |page, invite, window, cx| {
                    page.show_invite(invite, window, cx);
                }));
            },
        );
    }

    fn ask_delete(&mut self, user: &User, window: &mut Window, cx: &mut Context<Self>) {
        let path = format!("/users/{}", user.id);
        let page = cx.entity();
        confirm(
            t::hosting::users::delete_title(&user.name), t::hosting::users::delete_text(&user.name), t::hosting::users::delete_account(), true,
            window, cx, move |window, cx| {
                let path = path.clone();
                page.update(cx, |page, cx| page.change::<IgnoredAny>(HostingMethod::Delete, path, None, window, cx, |_, _, _, _| {}));
            },
        );
    }

    fn render_user(&self, user: &User, is_self: bool, servers: &[Server], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let chip = |text: &'static str, color: Hsla| {
            div().px_2().py_0p5().rounded_full().text_xs().font_medium().bg(color.opacity(0.15)).text_color(color).child(text)
        };
        let seen = user.last_seen_at.map_or_else(|| t::hosting::users::never_seen().to_string(), |at| t::hosting::users::last_seen(&format_time(at)));
        let id = user.id as usize;
        let (linked, edited, deleted) = (user.clone(), user.clone(), user.clone());
        h_flex().w_full().flex_wrap().gap_3().py_3().border_t_1().border_color(theme.border.opacity(0.6))
            .child(v_flex().flex_1().min_w(px(240.)).gap_0p5()
                .child(h_flex().gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(shared(&user.name)))
                    .when(user.is_admin, |this| this.child(chip(t::hosting::users::admin(), theme.primary)))
                    .when(is_self, |this| this.child(chip(t::hosting::users::you(), theme.muted_foreground)))
                    .when(user.status != UserStatus::Active, |this| this.child(chip(t::hosting::users::invited(), theme.warning))))
                .child(div().text_sm().text_color(theme.muted_foreground).child(access_text(user, servers)))
                .child(div().text_sm().text_color(theme.muted_foreground).child(seen)))
            .child(h_flex().gap_2()
                .when(!is_self, |this| this.child(Button::new(("link", id)).small().disabled(self.busy).label(t::hosting::users::new_link())
                    .on_click(cx.listener(move |page, _, window, cx| page.new_link(&linked, window, cx)))))
                .child(Button::new(("edit", id)).small().disabled(self.busy).label(t::hosting::users::edit())
                    .on_click(cx.listener(move |page, _, window, cx| page.open_form(Some(edited.clone()), is_self, window, cx))))
                .when(!is_self, |this| this.child(Button::new(("delete", id)).small().disabled(self.busy).label(t::instance::content::delete())
                    .on_click(cx.listener(move |page, _, window, cx| page.ask_delete(&deleted, window, cx))))))
    }

    fn render_history(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let oldest = self.history.last().map(|entry| entry.id);
        panel(theme).gap_3()
            .child(section_header(UnluckyIcon::Clock, t::hosting::users::history(), None, theme))
            .child(v_flex().w_full().children(self.history.iter().map(|entry| {
                h_flex().w_full().gap_3().py_2().text_sm().border_t_1().border_color(theme.border.opacity(0.6))
                    .child(div().w(px(150.)).flex_none().text_color(theme.muted_foreground).child(format_time(entry.at)))
                    .child(div().w(px(130.)).flex_none().truncate().font_medium().child(shared(&entry.user_name)))
                    .child(div().flex_1().min_w_0().child(shared(&entry.summary)))
                    .children(entry.server_name.as_ref().map(|name| div().flex_none().text_color(theme.muted_foreground).child(shared(name))))
            })))
            .when_some(oldest.filter(|_| self.has_older), |this, oldest| {
                this.child(h_flex().child(Button::new("older").small().label(t::hosting::users::older())
                    .on_click(cx.listener(move |page, _, window, cx| page.load_history(Some(oldest), window, cx)))))
            })
    }
}

#[derive(Serialize)]
struct Empty {}

impl Page for UsersPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        admin_controls(PageType::HostingUsers)
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for UsersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let own = self.own_name(cx).map(|(_, name)| name);
        let servers = self.data.hosting.read(cx).servers.clone().unwrap_or_default();
        let page = v_flex().w_full().px_8().py_6().gap_6().children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, &theme)));
        let Some(users) = &self.users else {
            return page.when(self.problem.is_none(), |page| page.child(Spinner::new()));
        };
        let rows: Vec<_> = users.iter().map(|user| {
            let is_self = own.as_ref().is_some_and(|own| own.eq_ignore_ascii_case(&user.name));
            self.render_user(user, is_self, &servers, cx)
        }).collect();
        page.child(panel(&theme).gap_3()
                .child(h_flex().w_full().justify_between()
                    .child(section_header(UnluckyIcon::CircleUser, t::hosting::users::title(), Some(rows.len()), &theme))
                    .child(Button::new("invite").icon(UnluckyIcon::Plus).disabled(self.busy).label(t::hosting::users::invite())
                        .on_click(cx.listener(|page, _, window, cx| page.open_form(None, false, window, cx)))))
                .child(v_flex().w_full().children(rows)))
            .when(!self.history.is_empty(), |page| page.child(self.render_history(cx)))
    }
}

struct UserForm {
    name: Entity<InputState>,
    is_admin: bool,
    is_self: bool,
    access: Vec<(Arc<str>, SharedString, Entity<SelectState<NamedDropdown<Option<HostingRole>>>>)>,
    name_wrong: bool,
    _subscriptions: Vec<Subscription>,
}

impl UserForm {
    fn new(user: Option<&User>, is_self: bool, servers: &[Server], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let access: Vec<_> = servers.iter().map(|server| {
            let role = user.and_then(|user| user.grants.iter().find(|grant| grant.server_id == server.id)).map(|grant| grant.role);
            let roles = [None, Some(HostingRole::Operator), Some(HostingRole::Manager)].into_iter()
                .map(|role| NamedDropdownItem { name: DropdownName::new(role_name(role)), item: role }).collect();
            (server.id.clone(), shared(&server.name), NamedDropdown::create_and_select(roles, role, window, cx))
        }).collect();
        let _subscriptions = access.iter().map(|(_, _, select)| cx.observe(select, |_, _, cx| cx.notify())).collect();
        let name = user.map(|user| user.name.to_string()).unwrap_or_default();
        Self {
            name: cx.new(|cx| InputState::new(window, cx).default_value(name)),
            is_admin: user.is_some_and(|user| user.is_admin), is_self, access, name_wrong: false, _subscriptions,
        }
    }

    fn role(select: &Entity<SelectState<NamedDropdown<Option<HostingRole>>>>, cx: &App) -> Option<HostingRole> {
        select.read(cx).selected_value().and_then(|role| *role)
    }

    fn body(&self, cx: &App) -> Option<UserBody> {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return None;
        }
        let grants = if self.is_admin {
            Vec::new()
        } else {
            self.access.iter().filter_map(|(id, _, select)| Some(Grant { server_id: id.clone(), role: Self::role(select, cx)? })).collect()
        };
        Some(UserBody { name: name.into(), is_admin: self.is_admin, grants })
    }
}

impl Render for UserForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = |text: &'static str| div().text_sm().text_color(theme.muted_foreground).child(text);
        let has_manager = self.access.iter().any(|(_, _, select)| Self::role(select, cx) == Some(HostingRole::Manager));
        v_flex().gap_4()
            .child(v_flex().gap_1()
                .child(labelled(t::hosting::users::name(), Input::new(&self.name)))
                .child(if self.name_wrong { div().text_sm().text_color(theme.danger).child(t::hosting::users::name_wrong()) } else { muted(t::hosting::users::name_hint()) }))
            .child(h_flex().gap_3()
                .child(Switch::new("admin").checked(self.is_admin).disabled(self.is_self).on_click(cx.listener(|form, on: &bool, _, cx| {
                    form.is_admin = *on;
                    cx.notify();
                })))
                .child(v_flex().child(t::hosting::users::admin()).child(muted(t::hosting::users::admin_hint()))))
            .when(!self.is_admin, |this| this.child(v_flex().gap_2()
                .child(div().font_medium().child(t::hosting::users::access()))
                .children(self.access.iter().map(|(_, name, select)| h_flex().gap_3().justify_between()
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(div().w(px(170.)).flex_none().child(Select::new(select)))))
                .child(muted(t::hosting::users::access_hint()))
                .when(has_manager, |this| this.child(notice(Tone::Warning, t::hosting::users::manager_warning(), &theme)))))
    }
}
