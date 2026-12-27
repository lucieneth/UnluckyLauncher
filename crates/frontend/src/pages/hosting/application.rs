//! The version of the hosting itself and its update. Only for admins.

use std::{sync::Arc, time::Duration};

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, StyledExt, button::ButtonVariants, h_flex, spinner::Spinner, v_flex};
use schema::hosting::{HostingMethod, JobStarted, SystemInfo, UpdateStatus};
use serde::Serialize;

use super::{Tone, admin_controls, ask, confirm, every, format_memory, format_time, job_progress, notice, shared, success};
use crate::component::controls::Button;
use crate::{
    component::section::{panel, section_header}, entity::{DataEntities, hosting::{call, json, show_error, wait_for_job}}, icon::UnluckyIcon, pages::page::Page,
    ui::PageType,
};

const RELOAD: Duration = Duration::from_secs(10);
/// How long the hosting may be gone while it changes to the new version
const RESTART: Duration = Duration::from_secs(60);
const RESTART_STEP: Duration = Duration::from_millis(700);

#[derive(Serialize)]
struct Empty {}

fn short(version: &Option<Arc<str>>) -> SharedString {
    match version {
        Some(version) => version.chars().take(7).collect::<String>().into(),
        None => t::hosting::application::unknown().into(),
    }
}

pub struct ApplicationPage {
    data: DataEntities,
    status: Option<UpdateStatus>,
    system: Option<SystemInfo>,
    checking: bool,
    /// An update was started here and its result is not known yet
    updating: Option<Task<()>>,
    problem: Option<SharedString>,
    _reload: Task<()>,
}

impl ApplicationPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&data.hosting, |_, _, cx| cx.notify()).detach();
        let mut page = Self {
            data: data.clone(), status: None, system: None, checking: false, updating: None, problem: None, _reload: every(RELOAD, window, cx, Self::load),
        };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ask(&self.data, HostingMethod::Get, "/update", None, window, cx, |page: &mut Self, answer: Result<UpdateStatus, _>, _, _| match answer {
            Ok(status) => {
                page.status = Some(status);
                page.problem = None;
            },
            // The hosting is gone for a moment during an update
            Err(_) if page.updating.is_some() => {},
            Err(error) => page.problem = Some(shared(&error.message)),
        });
        ask(&self.data, HostingMethod::Get, "/system", None, window, cx, |page: &mut Self, answer: Result<SystemInfo, _>, _, _| {
            page.system = answer.ok().or(page.system.take());
        });
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = true;
        cx.notify();
        ask(&self.data, HostingMethod::Post, "/update/check", json(&Empty {}), window, cx, |page: &mut Self, answer: Result<UpdateStatus, _>, window, cx| {
            page.checking = false;
            match answer {
                Ok(status) => page.status = Some(status),
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.data.backend_handle.clone();
        let before = self.status.as_ref().and_then(|status| status.current.clone());
        self.updating = Some(cx.spawn_in(window, async move |page, cx| {
            let executor = cx.background_executor().clone();
            let started = call::<JobStarted>(backend.clone(), HostingMethod::Post, "/update".into(), json(&Empty {})).await;
            let result = match started {
                Ok(JobStarted { job_id: Some(job) }) => wait_for_job(backend.clone(), &job, executor.clone()).await,
                Ok(_) => Ok(()),
                Err(error) => Err(error),
            };
            let mut changed = None;
            if result.is_ok() {
                for _ in 0..RESTART.as_millis() / RESTART_STEP.as_millis() {
                    if let Ok(status) = call::<UpdateStatus>(backend.clone(), HostingMethod::Get, "/update".into(), None).await
                        && status.current != before
                    {
                        changed = Some(status);
                        break;
                    }
                    executor.timer(RESTART_STEP).await;
                }
            }
            _ = page.update_in(cx, |page, window, cx| {
                page.updating = None;
                match (result, changed) {
                    (Ok(()), Some(status)) => {
                        page.status = Some(status);
                        success(window, cx, t::hosting::application::updated());
                    },
                    (Ok(()), None) => page.problem = Some(t::hosting::application::no_answer().into()),
                    (Err(error), _) => {
                        show_error(&error, window, cx);
                        page.load(window, cx);
                    },
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Page for ApplicationPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        admin_controls(PageType::HostingApplication)
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for ApplicationPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = v_flex().w_full().px_8().py_6().gap_6().children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, &theme)));
        let Some(status) = self.status.clone() else {
            return page.when(self.problem.is_none(), |page| page.child(Spinner::new()));
        };
        let has_new = status.supported && status.available.is_some() && status.available != status.current;
        // The job in the answer can be a few seconds old, the hosting tells about changes right away
        let job = status.job.as_ref().map(|job| self.data.hosting.read(cx).job(&job.id).cloned().unwrap_or_else(|| job.clone()));
        let is_updating = self.updating.is_some() || job.is_some();
        let line = |name: &'static str, value: SharedString| h_flex().w_full().gap_3().py_2().border_t_1().border_color(theme.border.opacity(0.6))
            .child(div().w(px(200.)).text_color(theme.muted_foreground).child(name)).child(div().font_medium().child(value));
        let title = if has_new { t::hosting::application::new_version() } else { t::hosting::application::version() };
        let checked = status.checked_at.map(|at| format_time(at).into()).unwrap_or_else(|| t::hosting::application::never().into());
        let entity = cx.entity();
        page.children(status.error.as_ref().map(|error| notice(Tone::Bad, shared(error), &theme)))
            .when(status.supervisor_outdated, |page| page.child(notice(Tone::Warning, t::hosting::application::restart_note(), &theme)))
            .child(panel(&theme).gap_3()
                .child(section_header(UnluckyIcon::Download, title, None, &theme))
                .child(v_flex().w_full()
                    .child(line(t::hosting::application::running(), short(&status.current)))
                    .when(status.supported, |lines| lines
                        .child(line(t::hosting::application::available(), short(&status.available)))
                        .child(line(t::hosting::application::last_check(), checked)))
                    .children(self.system.as_ref().map(|system| line(t::hosting::application::memory(), t::hosting::application::memory_free(
                        &format_memory(system.memory_available_mb as f64), &format_memory(system.memory_total_mb as f64)).into()))))
                .map(|panel| if !status.supported {
                    panel.child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::application::by_hand()))
                } else if is_updating {
                    panel.children(job.map(|job| job_progress(&job, &theme)))
                        .child(h_flex().gap_2().child(Spinner::new()).child(t::hosting::application::updating()))
                } else {
                    panel.when(!has_new && status.checked_at.is_some() && status.error.is_none(), |panel| panel.child(t::hosting::application::up_to_date()))
                        .child(h_flex().gap_3()
                            .when(has_new, |line| line.child(Button::new("update").primary().label(t::hosting::application::update()).on_click(move |_, window, cx| {
                                let page = entity.clone();
                                confirm(t::hosting::application::update_title(), t::hosting::application::update_text(), t::hosting::application::update(), false,
                                    window, cx, move |window, cx| page.update(cx, |page, cx| page.update(window, cx)));
                            })))
                            .child(Button::new("check").label(t::hosting::application::check()).loading(self.checking)
                                .on_click(cx.listener(|page, _, window, cx| page.check(window, cx)))))
                }))
            .when(has_new && !status.changes.is_empty(), |page| page.child(panel(&theme).gap_3()
                .child(section_header(UnluckyIcon::Info, t::hosting::application::changes(), Some(status.changes.len()), &theme))
                .child(v_flex().w_full().children(status.changes.iter().map(|change| h_flex().w_full().gap_3().py_2().border_t_1()
                    .border_color(theme.border.opacity(0.6))
                    .child(div().flex_1().min_w_0().child(shared(&change.summary)))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(format_time(change.at))))))))
    }
}
