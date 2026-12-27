//! What a server does by itself, and when.

use std::{sync::Arc, time::Duration};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Selectable, Sizable, WindowExt, button::ButtonVariants, h_flex, input::InputState,
    spinner::Spinner, v_flex,
};
use schema::hosting::{HostingMethod, Repeat, Schedule, ScheduleAction, ScheduleBody, Software};

use crate::component::controls::{Button, Input, Switch};
use crate::{
    component::{
        empty_state::EmptyState, error_alert::ErrorAlert, named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem},
        section::{panel, section_header},
    },
    entity::{DataEntities, hosting::{HostingView, show_error}},
    icon::UnluckyIcon,
    component::select::{Select, SelectState}, labelled,
    pages::hosting::{Tone, confirm, form_footer, format_time, notice, shared, tab_body},
};

const RELOAD: Duration = Duration::from_secs(30);

fn action_name(action: ScheduleAction) -> &'static str {
    match action {
        ScheduleAction::Restart => t::hosting::schedules::restart(),
        ScheduleAction::Start => t::hosting::schedules::start(),
        ScheduleAction::Stop => t::hosting::schedules::stop(),
        ScheduleAction::Backup => t::hosting::schedules::backup(),
        ScheduleAction::Command => t::hosting::schedules::command(),
        ScheduleAction::CheckUpdates => t::hosting::schedules::check_updates(),
    }
}

/// 1 is Monday
fn day_name(day: u8) -> &'static str {
    match day {
        1 => t::hosting::schedules::mon(),
        2 => t::hosting::schedules::tue(),
        3 => t::hosting::schedules::wed(),
        4 => t::hosting::schedules::thu(),
        5 => t::hosting::schedules::fri(),
        6 => t::hosting::schedules::sat(),
        _ => t::hosting::schedules::sun(),
    }
}

/// The hosting reports in English. Anything it says beyond these, such as an error, is shown as it came.
fn result_text(result: &str) -> &str {
    match result {
        "Skipped: the application was not running." => t::hosting::schedules::result_missed(),
        "Skipped: the server was off." => t::hosting::schedules::result_off(),
        "Skipped: the server was sleeping." => t::hosting::schedules::result_asleep(),
        "Restarted." => t::hosting::schedules::result_restarted(),
        "It was already running." => t::hosting::schedules::result_was_running(),
        "Started." => t::hosting::schedules::result_started(),
        "It was already off." => t::hosting::schedules::result_was_off(),
        "Stopped." => t::hosting::schedules::result_stopped(),
        "Sent." => t::hosting::schedules::result_sent(),
        other => other,
    }
}

fn repeat_text(repeat: &Repeat) -> String {
    match repeat {
        Repeat::Daily { time } => t::hosting::schedules::every_day_at(time),
        Repeat::Weekly { time, days } => {
            t::hosting::schedules::days_at(&days.iter().map(|day| day_name(*day)).collect::<Vec<_>>().join(", "), time)
        },
        Repeat::Hours { every: 1 } => t::hosting::schedules::every_hour().to_string(),
        Repeat::Hours { every } => t::hosting::schedules::every_hours(*every as usize),
    }
}

fn warns(action: ScheduleAction) -> bool {
    matches!(action, ScheduleAction::Restart | ScheduleAction::Stop)
}

fn warning_text(minutes: &[u32]) -> String {
    if minutes.is_empty() {
        return t::hosting::schedules::no_warning().to_string();
    }
    let mut sorted = minutes.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    t::hosting::schedules::warned(&sorted.iter().map(u32::to_string).collect::<Vec<_>>().join(", "))
}

/// "5:00" and "05:00" are both fine to write
fn parse_time(text: &str) -> Option<Arc<str>> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let is_number = |part: &str| (1..=2).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit());
    if !is_number(hours) || !is_number(minutes) || minutes.len() != 2 {
        return None;
    }
    let (hours, minutes): (u32, u32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then(|| format!("{hours:02}:{minutes:02}").into())
}

/// Minutes before, split by commas or spaces
fn parse_warnings(text: &str) -> Option<Vec<u32>> {
    let minutes = text.split([',', ' ']).filter(|part| !part.is_empty())
        .map(|part| part.parse().ok().filter(|minutes| (1..=60).contains(minutes)))
        .collect::<Option<Vec<u32>>>()?;
    (minutes.len() <= 5).then_some(minutes)
}

pub struct SchedulesTab {
    data: DataEntities,
    id: Arc<str>,
    schedules: Option<Vec<Schedule>>,
    problem: Option<SharedString>,
    _subscription: Subscription,
    _reload: Task<()>,
}

impl HostingView for SchedulesTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl SchedulesTab {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&data.hosting, |_, _, cx| cx.notify());
        let _reload = cx.spawn_in(window, async move |page, cx| {
            loop {
                cx.background_executor().timer(RELOAD).await;
                if page.update_in(cx, |page, window, cx| page.load(window, cx)).is_err() {
                    return;
                }
            }
        });
        let mut page = Self { data: data.clone(), id, schedules: None, problem: None, _subscription, _reload };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.get::<Vec<Schedule>>("/schedules", window, cx, |page, answer, _, _| match answer {
            Ok(schedules) => {
                page.schedules = Some(schedules);
                page.problem = None;
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }

    fn save(&mut self, id: Option<u64>, body: &ScheduleBody, window: &mut Window, cx: &mut Context<Self>) {
        let (method, path) = match id {
            Some(id) => (HostingMethod::Put, format!("/schedules/{id}")),
            None => (HostingMethod::Post, "/schedules".to_string()),
        };
        self.change(method, &path, body, window, cx, |page, _, window, cx| page.load(window, cx));
    }

    fn open_form(&mut self, schedule: Option<&Schedule>, window: &mut Window, cx: &mut Context<Self>) {
        let software = self.data.hosting.read(cx).server(&self.id).map(|server| server.software);
        let form = cx.new(|cx| ScheduleForm::new(schedule, software, window, cx));
        let title = if schedule.is_some() { t::hosting::schedules::edit() } else { t::hosting::schedules::new() };
        let id = schedule.map(|schedule| schedule.id);
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, filled) = (page.clone(), form.clone());
            dialog.title(title).child(form.clone()).footer(form_footer(t::hosting::files::save(), true, move |window, cx| {
                match filled.read(cx).body(cx) {
                    Ok(body) => {
                        window.close_dialog(cx);
                        page.update(cx, |page, cx| page.save(id, &body, window, cx));
                    },
                    Err(problem) => filled.update(cx, |form, cx| {
                        form.problem = Some(problem);
                        cx.notify();
                    }),
                }
            }))
        });
    }

    fn ask_delete(&mut self, schedule: &Schedule, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("{}, {}", action_name(schedule.action), repeat_text(&schedule.repeat));
        let path = format!("/schedules/{}", schedule.id);
        let page = cx.entity();
        confirm(t::hosting::schedules::delete_title(), text, t::instance::content::delete(), true, window, cx, move |window, cx| {
            page.update(cx, |page, cx| {
                page.ask::<serde::de::IgnoredAny>(HostingMethod::Delete, &path, None, window, cx, |page, answer, window, cx| {
                    if let Err(error) = answer {
                        show_error(&error, window, cx);
                    }
                    page.load(window, cx);
                });
            });
        });
    }

    fn render_row(&self, index: usize, schedule: &Schedule, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = |text: String| div().text_sm().text_color(theme.muted_foreground).child(text);
        let next = schedule.next_run_at.filter(|_| schedule.enabled).map_or_else(|| t::hosting::schedules::off().to_string(), format_time);
        let (switched, edited, deleted) = (schedule.clone(), schedule.clone(), schedule.clone());
        h_flex().w_full().gap_4().py_3().border_t_1().border_color(theme.border.opacity(0.6))
            .child(v_flex().flex_1().min_w_0().gap_0p5()
                .child(h_flex().flex_wrap().gap_x_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(action_name(schedule.action)))
                    .child(repeat_text(&schedule.repeat)))
                .when(schedule.action == ScheduleAction::Command, |this| {
                    this.child(div().text_sm().font_family(theme.mono_font_family.clone()).child(shared(&schedule.command)))
                })
                .when(warns(schedule.action), |this| this.child(muted(warning_text(&schedule.warn_minutes))))
                .child(muted(t::hosting::schedules::next(&next)))
                .children(schedule.last_run_at.map(|at| {
                    let result = schedule.last_result.as_ref().map(|result| format!(", {}", result_text(result))).unwrap_or_default();
                    muted(format!("{}{result}", t::hosting::schedules::last(&format_time(at))))
                        .when(schedule.last_ok == Some(false), |this| this.text_color(theme.danger))
                })))
            .child(Switch::new(("enabled", index)).checked(schedule.enabled).on_click(cx.listener(move |page, enabled: &bool, window, cx| {
                let Schedule { id, action, command, repeat, warn_minutes, .. } = switched.clone();
                page.save(Some(id), &ScheduleBody { action, command, repeat, warn_minutes, enabled: *enabled }, window, cx);
            })))
            .child(Button::new(("edit", index)).ghost().small().icon(UnluckyIcon::Settings2).tooltip(t::hosting::schedules::edit())
                .on_click(cx.listener(move |page, _, window, cx| page.open_form(Some(&edited), window, cx))))
            .child(Button::new(("delete", index)).ghost().small().icon(UnluckyIcon::Trash2).tooltip(t::instance::content::delete())
                .on_click(cx.listener(move |page, _, window, cx| page.ask_delete(&deleted, window, cx))))
    }
}

impl Render for SchedulesTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let body = tab_body("schedules");
        let Some(schedules) = &self.schedules else {
            return match &self.problem {
                Some(problem) => body.child(ErrorAlert::new(t::hosting::schedules::load_failed().into(), problem.clone())),
                None => body.child(h_flex().w_full().py_8().justify_center().child(Spinner::new())),
            };
        };
        body
            .children(self.problem.as_ref().map(|problem| notice(Tone::Bad, problem.clone(), theme)))
            .child(panel(theme).gap_3()
                .child(h_flex().gap_3().justify_between()
                    .child(section_header(UnluckyIcon::Calendar, t::hosting::tab::schedules(), Some(schedules.len()), theme))
                    .child(Button::new("new-schedule").primary().icon(UnluckyIcon::Plus).label(t::hosting::schedules::new())
                        .on_click(cx.listener(|page, _, window, cx| page.open_form(None, window, cx)))))
                .map(|this| if schedules.is_empty() {
                    this.child(EmptyState::new(UnluckyIcon::Calendar, t::hosting::schedules::empty()).hint(t::hosting::schedules::empty_hint()).compact())
                } else {
                    this.child(v_flex().children(schedules.iter().enumerate().map(|(index, schedule)| self.render_row(index, schedule, cx))))
                }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Daily,
    Weekly,
    Hours,
}

struct ScheduleForm {
    action: Entity<SelectState<NamedDropdown<ScheduleAction>>>,
    kind: Entity<SelectState<NamedDropdown<Kind>>>,
    command: Entity<InputState>,
    time: Entity<InputState>,
    every: Entity<InputState>,
    warnings: Entity<InputState>,
    days: Vec<u8>,
    enabled: bool,
    problem: Option<&'static str>,
    _subscriptions: [Subscription; 2],
}

impl ScheduleForm {
    fn new(schedule: Option<&Schedule>, software: Option<Software>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let has_add_ons = software.is_some_and(|software| software != Software::Vanilla);
        let actions = [
            ScheduleAction::Restart, ScheduleAction::Start, ScheduleAction::Stop, ScheduleAction::Backup, ScheduleAction::Command,
            ScheduleAction::CheckUpdates,
        ].into_iter()
            .filter(|action| *action != ScheduleAction::CheckUpdates || has_add_ons)
            .map(|action| NamedDropdownItem { name: DropdownName::new(action_name(action)), item: action })
            .collect();
        let kinds = [
            (Kind::Daily, t::hosting::schedules::daily()), (Kind::Weekly, t::hosting::schedules::weekly()), (Kind::Hours, t::hosting::schedules::hours()),
        ].into_iter().map(|(item, name)| NamedDropdownItem { name: DropdownName::new(name), item }).collect();
        let repeat = schedule.map(|schedule| &schedule.repeat);
        let (kind, time, days, every) = match repeat {
            None => (Kind::Daily, "05:00", vec![1], 6),
            Some(Repeat::Daily { time }) => (Kind::Daily, &**time, vec![1], 6),
            Some(Repeat::Weekly { time, days }) => (Kind::Weekly, &**time, days.clone(), 6),
            Some(Repeat::Hours { every }) => (Kind::Hours, "05:00", vec![1], *every),
        };
        let warnings = schedule.map_or("5, 1".to_string(), |schedule| {
            schedule.warn_minutes.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
        });
        let command = schedule.map(|schedule| schedule.command.to_string()).unwrap_or_default();
        let time = time.to_string();
        let action = NamedDropdown::create_and_select(actions, schedule.map_or(ScheduleAction::Restart, |schedule| schedule.action), window, cx);
        let kind = NamedDropdown::create_and_select(kinds, kind, window, cx);
        let _subscriptions = [cx.observe(&action, |_, _, cx| cx.notify()), cx.observe(&kind, |_, _, cx| cx.notify())];
        Self {
            action, kind,
            command: cx.new(|cx| InputState::new(window, cx).placeholder("say Hello").default_value(command)),
            time: cx.new(|cx| InputState::new(window, cx).placeholder("05:00").default_value(time)),
            every: cx.new(|cx| InputState::new(window, cx).placeholder("6").default_value(every.to_string())),
            warnings: cx.new(|cx| InputState::new(window, cx).placeholder("5, 1").default_value(warnings)),
            days, enabled: schedule.is_none_or(|schedule| schedule.enabled), problem: None, _subscriptions,
        }
    }

    fn chosen(&self, cx: &App) -> (ScheduleAction, Kind) {
        (
            self.action.read(cx).selected_value().map_or(ScheduleAction::Restart, |action| *action),
            self.kind.read(cx).selected_value().map_or(Kind::Daily, |kind| *kind),
        )
    }

    fn body(&self, cx: &App) -> Result<ScheduleBody, &'static str> {
        let (action, kind) = self.chosen(cx);
        let command = if action == ScheduleAction::Command {
            let command = self.command.read(cx).value();
            let command = command.trim().trim_start_matches('/');
            if command.is_empty() {
                return Err(t::hosting::schedules::need_command());
            }
            command.into()
        } else {
            "".into()
        };
        let time = || parse_time(&self.time.read(cx).value()).ok_or(t::hosting::schedules::need_time());
        let repeat = match kind {
            Kind::Daily => Repeat::Daily { time: time()? },
            Kind::Weekly if self.days.is_empty() => return Err(t::hosting::schedules::need_day()),
            Kind::Weekly => {
                let mut days = self.days.clone();
                days.sort_unstable();
                Repeat::Weekly { time: time()?, days }
            },
            Kind::Hours => Repeat::Hours {
                every: self.every.read(cx).value().trim().parse().ok().filter(|every| (1..=168).contains(every))
                    .ok_or(t::hosting::schedules::need_hours())?,
            },
        };
        let warn_minutes = if warns(action) {
            parse_warnings(&self.warnings.read(cx).value()).ok_or(t::hosting::schedules::need_warnings())?
        } else {
            Vec::new()
        };
        Ok(ScheduleBody { action, command, repeat, warn_minutes, enabled: self.enabled })
    }
}

impl Render for ScheduleForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (action, kind) = self.chosen(cx);
        let theme = cx.theme();
        v_flex().gap_4()
            .child(labelled(t::hosting::schedules::what(), Select::new(&self.action)))
            .when(action == ScheduleAction::Command, |this| this.child(labelled(t::hosting::schedules::command_label(), Input::new(&self.command))))
            .child(labelled(t::hosting::schedules::how_often(), Select::new(&self.kind)))
            .when(kind == Kind::Weekly, |this| this.child(h_flex().gap_1p5().flex_wrap().children((1..=7u8).map(|day| {
                let on = self.days.contains(&day);
                Button::new(("day", day as usize)).label(day_name(day)).selected(on).when(on, |this| this.primary())
                    .on_click(cx.listener(move |form, _, _, cx| {
                        if form.days.contains(&day) { form.days.retain(|other| *other != day); } else { form.days.push(day); }
                        cx.notify();
                    }))
            }))))
            .child(if kind == Kind::Hours {
                labelled(t::hosting::schedules::hours_between(), Input::new(&self.every))
            } else {
                labelled(t::hosting::schedules::time(), Input::new(&self.time))
            })
            .when(warns(action), |this| this.child(v_flex().gap_1()
                .child(labelled(t::hosting::schedules::warn(), Input::new(&self.warnings)))
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::schedules::warn_hint()))))
            .children(self.problem.map(|problem| notice(Tone::Bad, problem, theme)))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn reads_times_and_warnings() {
        assert_eq!(parse_time("5:00").as_deref(), Some("05:00"));
        assert_eq!(parse_time("23:59").as_deref(), Some("23:59"));
        for wrong in ["24:00", "5", "5:0", "+5:00", "05:60", ""] {
            assert_eq!(parse_time(wrong), None, "{wrong}");
        }
        assert_eq!(parse_warnings("5, 1"), Some(vec![5, 1]));
        assert_eq!(parse_warnings(""), Some(vec![]));
        assert_eq!(parse_warnings("0"), None);
        assert_eq!(parse_warnings("5, soon"), None);
    }
}
