//! Backups of a server: what there is, backing up now and going back.

use std::sync::Arc;

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Sizable, WindowExt, button::ButtonVariants, h_flex, input::InputState, 
    spinner::Spinner, tag::Tag, v_flex,
};
use schema::hosting::{Backup, BackupLimitBody, BackupOverview, BackupReason, CreateBackupBody, HostingMethod, RestoreBody, RestoreScope, ServerState};

use crate::component::controls::{Button, Input, Radio};
use crate::{
    component::{empty_state::EmptyState, error_alert::ErrorAlert, section::{panel, section_header}},
    entity::{DataEntities, hosting::{HostingNews, HostingView, encode}},
    icon::UnluckyIcon,
    labelled,
    pages::hosting::{Tone, form_footer, format_size, format_time, notice, shared, tab_body},
};

const MAX_NOTE: usize = 200;
const MAX_KEPT: u32 = 500;

fn reason_name(reason: BackupReason) -> &'static str {
    match reason {
        BackupReason::Schedule => t::hosting::backups::scheduled(),
        BackupReason::BeforeRestore => t::hosting::backups::before_restore(),
        BackupReason::BeforeDelete => t::hosting::backups::before_delete(),
        BackupReason::Manual => t::hosting::backups::manual(),
    }
}

pub struct BackupsTab {
    data: DataEntities,
    id: Arc<str>,
    overview: Option<BackupOverview>,
    problem: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl HostingView for BackupsTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl BackupsTab {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _subscriptions = [
            cx.observe(&data.hosting, |_, _, cx| cx.notify()),
            cx.subscribe_in(&data.hosting, window, |page, _, news, window, cx| {
                if let HostingNews::JobEnded(job) = news && job.server_id.as_ref() == Some(&page.id) {
                    page.load(window, cx);
                }
            }),
        ];
        let mut page = Self { data: data.clone(), id, overview: None, problem: None, _subscriptions };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.get::<BackupOverview>("/backups", window, cx, |page, answer, _, _| match answer {
            Ok(overview) => {
                page.overview = Some(overview);
                page.problem = None;
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }

    fn process_state(&self, cx: &App) -> Option<ServerState> {
        self.data.hosting.read(cx).server(&self.id).map(|server| server.process_state)
    }

    fn ask_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = cx.new(|cx| InputState::new(window, cx).placeholder(t::hosting::backups::note_example()));
        note.update(cx, |note, cx| note.focus(window, cx));
        let text = if self.process_state(cx) == Some(ServerState::Running) {
            t::hosting::backups::now_running()
        } else {
            t::hosting::backups::now_stopped()
        };
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (page, input) = (page.clone(), note.clone());
            dialog.title(t::hosting::backups::now())
                .child(v_flex().gap_3()
                    .child(div().text_color(cx.theme().muted_foreground).child(text))
                    .child(labelled(t::hosting::backups::note(), Input::new(&note))))
                .footer(form_footer(t::hosting::backups::start(), true, move |window, cx| {
                    let note: String = input.read(cx).value().trim().chars().take(MAX_NOTE).collect();
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| {
                        page.change(HostingMethod::Post, "/backups", &CreateBackupBody { note: note.into() }, window, cx, |_, _, _, _| {});
                    });
                }))
        });
    }

    fn ask_limit(&mut self, keep: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| LimitForm {
            only_newest: keep.is_some(),
            count: cx.new(|cx| InputState::new(window, cx).placeholder("10").default_value(keep.unwrap_or(10).to_string())),
            wrong: false,
        });
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, filled) = (page.clone(), form.clone());
            dialog.title(t::hosting::backups::limit_title())
                .child(form.clone())
                .footer(form_footer(t::hosting::files::save(), true, move |window, cx| {
                    let Some(keep) = filled.read(cx).keep(cx) else {
                        filled.update(cx, |form, cx| {
                            form.wrong = true;
                            cx.notify();
                        });
                        return;
                    };
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| {
                        page.change(HostingMethod::Put, "/backups/limit", &BackupLimitBody { keep }, window, cx, |page, _, window, cx| page.load(window, cx));
                    });
                }))
        });
    }

    fn ask_restore(&mut self, backup: &Backup, window: &mut Window, cx: &mut Context<Self>) {
        let is_on = !matches!(self.process_state(cx), None | Some(ServerState::Stopped | ServerState::Crashed));
        let form = cx.new(|_| RestoreForm { scope: RestoreScope::World, is_on });
        let title = t::hosting::backups::restore_title(&format_time(backup.created_at));
        let path = format!("/backups/{}/restore", encode(&backup.id));
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, chosen, path) = (page.clone(), form.clone(), path.clone());
            dialog.title(title.clone())
                .child(form.clone())
                .footer(form_footer(t::hosting::backups::restore(), true, move |window, cx| {
                    let scope = chosen.read(cx).scope;
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| page.change(HostingMethod::Post, &path, &RestoreBody { scope }, window, cx, |_, _, _, _| {}));
                }))
        });
    }
}

impl Render for BackupsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let body = tab_body("backups");
        let Some(overview) = &self.overview else {
            return match &self.problem {
                Some(problem) => body.child(ErrorAlert::new(t::hosting::backups::load_failed().into(), problem.clone())),
                None => body.child(h_flex().w_full().py_8().justify_center().child(Spinner::new())),
            };
        };
        let busy = self.data.hosting.read(cx).server(&self.id).is_some_and(|server| server.job.is_some());
        let unknown = || t::hosting::backups::unknown().to_string();
        let fact = |label: &'static str, value: String, detail: Option<&'static str>| panel(theme).flex_1().min_w(px(190.)).gap_1()
            .child(div().text_sm().text_color(theme.muted_foreground).child(label))
            .child(div().font_weight(FontWeight::BOLD).child(value))
            .children(detail.map(|detail| div().text_sm().text_color(theme.muted_foreground).child(detail)));
        let never = || t::hosting::backups::never().to_string();

        body
            .children(overview.error.as_ref().map(|error| notice(Tone::Bad, shared(error), theme)))
            .children(self.problem.as_ref().map(|problem| notice(Tone::Bad, problem.clone(), theme)))
            .child(h_flex().flex_wrap().items_stretch().gap_3()
                .child(fact(t::hosting::backups::last_success(), overview.last_success_at.map_or_else(never, format_time), None))
                .child(fact(t::hosting::backups::last_check(), overview.last_checked_at.map_or_else(never, format_time),
                    (overview.unchanged && overview.last_checked_at.is_some()).then(t::hosting::backups::unchanged)))
                .child(fact(t::hosting::backups::all_size(), overview.storage.repository_bytes.map_or_else(unknown, format_size), None))
                .child(fact(t::hosting::backups::free(), overview.storage.free_bytes.map_or_else(unknown, format_size), None)))
            .child(panel(theme).gap_3()
                .child(h_flex().gap_3().justify_between()
                    .child(section_header(UnluckyIcon::Archive, t::hosting::tab::backups(), Some(overview.backups.len()), theme))
                    .child(Button::new("backup-now").primary().icon(UnluckyIcon::Archive).label(t::hosting::backups::now()).disabled(busy)
                        .on_click(cx.listener(|page, _, window, cx| page.ask_backup(window, cx)))))
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::backups::hint()))
                .children(overview.keep.map(|keep| h_flex().gap_3().justify_between()
                    .child(div().flex_1().min_w_0().child(match keep {
                        None => t::hosting::backups::keeps_usual().to_string(),
                        Some(count) => t::hosting::backups::keeps_newest(count as usize),
                    }))
                    .child(Button::new("backup-limit").small().label(t::hosting::backups::change_limit())
                        .on_click(cx.listener(move |page, _, window, cx| page.ask_limit(keep, window, cx))))))
                .map(|this| if overview.backups.is_empty() {
                    this.child(EmptyState::new(UnluckyIcon::Archive, t::hosting::backups::empty()).compact())
                } else {
                    this.child(v_flex().children(overview.backups.iter().enumerate().map(|(index, backup)| {
                        let mut size = t::hosting::backups::size(&format_size(backup.total_bytes), &format_size(backup.added_bytes));
                        if let Some(version) = &backup.mc_version {
                            size = format!("{size}, Minecraft {version}");
                        }
                        let chosen = backup.clone();
                        h_flex().w_full().gap_4().py_3().border_t_1().border_color(theme.border.opacity(0.6))
                            .child(v_flex().flex_1().min_w_0().gap_0p5()
                                .child(h_flex().gap_2()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format_time(backup.created_at)))
                                    .child(Tag::secondary().small().child(reason_name(backup.reason))))
                                .when(!backup.note.is_empty(), |this| this.child(div().child(shared(&backup.note))))
                                .child(div().text_sm().text_color(theme.muted_foreground).child(size)))
                            .child(Button::new(("restore", index)).icon(UnluckyIcon::RefreshCcw).label(t::hosting::backups::restore()).disabled(busy)
                                .on_click(cx.listener(move |page, _, window, cx| page.ask_restore(&chosen, window, cx))))
                    })))
                }))
    }
}

struct LimitForm {
    only_newest: bool,
    count: Entity<InputState>,
    wrong: bool,
}

impl LimitForm {
    /// `None` when the number makes no sense, `Some(None)` for the usual daily and weekly backups
    fn keep(&self, cx: &App) -> Option<Option<u32>> {
        if !self.only_newest {
            return Some(None);
        }
        self.count.read(cx).value().trim().parse().ok().filter(|count| (1..=MAX_KEPT).contains(count)).map(Some)
    }
}

impl Render for LimitForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = |id: &'static str, only_newest: bool, label: &'static str, cx: &mut Context<Self>| Radio::new(id).label(label)
            .checked(self.only_newest == only_newest).on_click(cx.listener(move |form, _: &bool, _, cx| {
                form.only_newest = only_newest;
                form.wrong = false;
                cx.notify();
            }));
        v_flex().gap_3()
            .child(choice("keep-usual", false, t::hosting::backups::limit_usual(), cx))
            .child(choice("keep-newest", true, t::hosting::backups::limit_newest(), cx))
            .when(self.only_newest, |this| this.child(labelled(t::hosting::backups::limit_count(), Input::new(&self.count))))
            .child(div().text_color(cx.theme().muted_foreground).child(t::hosting::backups::limit_note()))
            .when(self.wrong, |this| this.child(notice(Tone::Bad, t::hosting::backups::limit_wrong(), cx.theme())))
    }
}

struct RestoreForm {
    scope: RestoreScope,
    is_on: bool,
}

impl Render for RestoreForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let choice = |id: &'static str, scope: RestoreScope, label: &'static str, cx: &mut Context<Self>| Radio::new(id).label(label)
            .checked(self.scope == scope).on_click(cx.listener(move |form, _: &bool, _, cx| {
                form.scope = scope;
                cx.notify();
            }));
        v_flex().gap_3()
            .child(choice("only-world", RestoreScope::World, t::hosting::backups::only_world(), cx))
            .child(choice("whole-server", RestoreScope::Server, t::hosting::backups::whole_server(), cx))
            .when(self.is_on, |this| this.child(div().text_color(muted).child(t::hosting::backups::restore_restarts())))
            .child(div().text_color(muted).child(t::hosting::backups::restore_safe()))
    }
}
