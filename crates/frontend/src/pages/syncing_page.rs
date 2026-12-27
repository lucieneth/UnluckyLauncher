use std::{cell::RefCell, rc::Rc, sync::Arc, time::SystemTime};

use bridge::{handle::BackendHandle, message::{MessageToBackend, SyncBackup, SyncBackupReason, SyncBackupScope, SyncBackups, SyncFailure, SyncFileFix, SyncIssue, SyncIssueKind, SyncState}, safe_path::SafePath};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, Sizable, WindowExt, button::ButtonVariants, h_flex, input::InputState, notification::NotificationType, spinner::Spinner, tooltip::Tooltip, v_flex
};
use rustc_hash::FxHashSet;
use tokio::sync::oneshot;

use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox, Input, Switch};
use crate::{
    component::{depth::{lift, top_highlight}, empty_state::EmptyState, motion::{self, SlidingHighlight}, responsive_grid::ResponsiveGrid, section::{hero_action, page_header, panel, section_header, switch_bar, switch_tab}},
    entity::DataEntities, icon::UnluckyIcon, notifications::{ago, notify}, pages::page::Page,
};

/// How many backups are listed before asking for the rest
const VISIBLE_BACKUPS: usize = 12;

/// A file or folder that is offered by name
struct NamedTarget {
    name: &'static str,
    is_file: bool,
    icon: UnluckyIcon,
    title: fn() -> &'static str,
    hint: fn() -> &'static str,
}

const fn file(name: &'static str, icon: UnluckyIcon, title: fn() -> &'static str, hint: fn() -> &'static str) -> NamedTarget {
    NamedTarget { name, is_file: true, icon, title, hint }
}

const fn folder(name: &'static str, icon: UnluckyIcon, title: fn() -> &'static str, hint: fn() -> &'static str) -> NamedTarget {
    NamedTarget { name, is_file: false, icon, title, hint }
}

static SETTINGS: [NamedTarget; 5] = [
    file("options.txt", UnluckyIcon::Settings, t::syncing::target::options::title, t::syncing::target::options::hint),
    folder("config", UnluckyIcon::Puzzle, t::syncing::target::config::title, t::syncing::target::config::hint),
    file("servers.dat", UnluckyIcon::Server, t::syncing::target::servers::title, t::syncing::target::servers::hint),
    file("hotbar.nbt", UnluckyIcon::Layers, t::syncing::target::hotbars::title, t::syncing::target::hotbars::hint),
    file("command_history.txt", UnluckyIcon::SquareTerminal, t::syncing::target::commands::title, t::syncing::target::commands::hint),
];

static CONTENT: [NamedTarget; 5] = [
    folder("saves", UnluckyIcon::HardDrive, t::syncing::target::saves::title, t::syncing::target::saves::hint),
    folder("screenshots", UnluckyIcon::Camera, t::syncing::target::screenshots::title, t::syncing::target::screenshots::hint),
    folder("resourcepacks", UnluckyIcon::Palette, t::syncing::target::resourcepacks::title, t::syncing::target::resourcepacks::hint),
    folder("shaderpacks", UnluckyIcon::Sun, t::syncing::target::shaderpacks::title, t::syncing::target::shaderpacks::hint),
    folder("downloads", UnluckyIcon::Download, t::syncing::target::downloads::title, t::syncing::target::downloads::hint),
];

static MODS: [NamedTarget; 7] = [
    folder("xaero", UnluckyIcon::Map, t::syncing::target::xaero::title, t::syncing::target::xaero::hint),
    folder("journeymap", UnluckyIcon::Map, t::syncing::target::journeymap::title, t::syncing::target::journeymap::hint),
    folder("Distant_Horizons_server_data", UnluckyIcon::Image, t::syncing::target::dh::title, t::syncing::target::dh::hint),
    folder(".voxy", UnluckyIcon::Image, t::syncing::target::voxy::title, t::syncing::target::voxy::hint),
    folder(".bobby", UnluckyIcon::Image, t::syncing::target::bobby::title, t::syncing::target::bobby::hint),
    folder("flashback", UnluckyIcon::Camera, t::syncing::target::flashback::title, t::syncing::target::flashback::hint),
    folder("schematics", UnluckyIcon::Box, t::syncing::target::schematics::title, t::syncing::target::schematics::hint),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Shared,
    Backups,
}

/// The one long action that can run at a time
#[derive(Clone, PartialEq, Eq)]
enum Busy {
    Backup,
    Restore(Arc<str>),
    Delete(Arc<str>),
    Repair,
}

pub struct SyncingPage {
    backend_handle: BackendHandle,
    tab: Tab,
    tab_highlight: SlidingHighlight,
    sync_state: Option<SyncState>,
    backups: Option<SyncBackups>,
    issues: Option<Vec<SyncIssue>>,
    /// Answers to older questions are ignored
    revision: usize,
    is_scanning: bool,
    /// The targets that are being switched on or off
    switching: FxHashSet<Arc<str>>,
    busy: Option<Busy>,
    show_all_backups: bool,
    custom_input_state: Entity<InputState>,
}

impl SyncingPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            backend_handle: data.backend_handle.clone(),
            tab: Tab::Shared,
            tab_highlight: SlidingHighlight::default(),
            sync_state: None,
            backups: None,
            issues: None,
            revision: 0,
            is_scanning: false,
            switching: FxHashSet::default(),
            busy: None,
            show_all_backups: false,
            custom_input_state: cx.new(|cx| InputState::new(window, cx).placeholder(t::syncing::custom::placeholder())),
        };
        page.refresh(window, cx);
        page
    }

    /// Ask the backend and handle the answer, which is `None` if it failed to give one
    fn request<T: Send + 'static>(
        &self,
        message: impl FnOnce(oneshot::Sender<T>) -> MessageToBackend,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<T>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (send, receive) = oneshot::channel();
        self.backend_handle.send(message(send));
        cx.spawn_in(window, async move |page, cx| {
            let answer = receive.await.ok();
            _ = page.update_in(cx, |page, window, cx| {
                then(page, answer, window, cx);
                cx.notify();
            });
        }).detach();
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revision += 1;
        self.is_scanning = true;
        let revision = self.revision;
        self.request(|channel| MessageToBackend::GetSyncState { channel }, window, cx, move |page, state, _, _| {
            if page.revision == revision && state.is_some() {
                page.sync_state = state;
            }
        });
        self.request(|channel| MessageToBackend::GetSyncBackups { channel }, window, cx, move |page, backups, _, _| {
            if page.revision == revision && backups.is_some() {
                page.backups = backups;
            }
        });
        self.request(|channel| MessageToBackend::ScanSync { channel }, window, cx, move |page, issues, _, _| {
            if page.revision == revision {
                page.issues = issues;
                page.is_scanning = false;
            }
        });
        cx.notify();
    }

    fn set_syncing(&mut self, target: Arc<str>, is_file: bool, value: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.switching.insert(target.clone()) {
            return;
        }
        let message = {
            let target = target.clone();
            |done| MessageToBackend::SetSyncing { target, is_file, value, done }
        };
        self.request(message, window, cx, move |page, _, window, cx| {
            page.switching.remove(&target);
            page.refresh(window, cx);
        });
        cx.notify();
    }

    fn sync_custom(&mut self, is_file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.custom_input_state.read(cx).value();
        let input = input.trim();
        if input.is_empty() {
            return;
        }
        if SafePath::new(input).is_none() {
            notify(window, NotificationType::Error, t::syncing::custom::invalid(), cx);
            return;
        }
        self.set_syncing(input.into(), is_file, true, window, cx);
        self.custom_input_state.update(cx, |state, cx| state.set_value("", window, cx));
    }

    /// Run one of the long actions and load everything again when it ends
    fn run<T: Send + 'static>(
        &mut self,
        busy: Busy,
        message: impl FnOnce(oneshot::Sender<Result<T, SyncFailure>>) -> MessageToBackend,
        describe: impl FnOnce(T) -> (NotificationType, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(busy);
        self.request(message, window, cx, move |page, answer, window, cx| {
            let (kind, text) = match answer {
                Some(Ok(result)) => describe(result),
                Some(Err(SyncFailure::Running(name))) => (NotificationType::Error, t::syncing::failure::running(&name)),
                Some(Err(SyncFailure::Other(error))) => (NotificationType::Error, t::syncing::failure::other(&error)),
                None => (NotificationType::Error, t::syncing::failure::unknown().to_owned()),
            };
            notify(window, kind, text, cx);
            page.busy = None;
            page.refresh(window, cx);
        });
        cx.notify();
    }

    fn create_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(
            Busy::Backup,
            |channel| MessageToBackend::CreateSyncBackup { channel },
            |()| (NotificationType::Success, t::syncing::backup::created().to_owned()),
            window, cx,
        );
    }

    fn restore(&mut self, id: Arc<str>, scopes: Vec<SyncBackupScope>, window: &mut Window, cx: &mut Context<Self>) {
        self.run(
            Busy::Restore(id.clone()),
            |channel| MessageToBackend::RestoreSyncBackup { id, scopes, channel },
            |result| if result.skipped > 0 {
                (NotificationType::Warning, t::syncing::restore::partly(result.restored, result.skipped))
            } else {
                (NotificationType::Success, t::syncing::restore::done(result.restored))
            },
            window, cx,
        );
    }

    fn delete_backup(&mut self, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        self.run(
            Busy::Delete(id.clone()),
            |channel| MessageToBackend::DeleteSyncBackup { id, channel },
            |()| (NotificationType::Success, t::syncing::delete::done().to_owned()),
            window, cx,
        );
    }

    fn repair(&mut self, issues: Vec<SyncIssue>, window: &mut Window, cx: &mut Context<Self>) {
        self.run(
            Busy::Repair,
            |channel| MessageToBackend::RepairSync { issues, channel },
            |result| {
                let mut text = if result.failed > 0 {
                    t::syncing::repair::partly(result.repaired, result.failed)
                } else {
                    t::syncing::repair::done(result.repaired)
                };
                for folder in &result.kept {
                    text.push('\n');
                    text.push_str(&t::syncing::repair::kept(&folder.to_string_lossy()));
                }
                (if result.failed > 0 { NotificationType::Error } else { NotificationType::Success }, text)
            },
            window, cx,
        );
    }

    fn render_health(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let issues = self.issues.as_deref().unwrap_or_default();
        // The files of an instance are only moved when asked for one by one
        let repairable = issues.iter().filter(|issue| issue.kind != SyncIssueKind::OwnFolder).cloned().collect::<Vec<_>>();
        let (icon, color, title) = match &self.issues {
            None if self.is_scanning => (UnluckyIcon::RefreshCcw, theme.primary, t::syncing::health::checking().to_owned()),
            None => (UnluckyIcon::TriangleAlert, theme.warning, t::syncing::health::failed().to_owned()),
            Some(issues) if issues.is_empty() => (UnluckyIcon::CircleCheck, theme.success, t::syncing::health::good().to_owned()),
            Some(issues) => (UnluckyIcon::TriangleAlert, theme.warning, t::syncing::health::problems(issues.len())),
        };
        let last_backup: SharedString = match &self.backups {
            None => t::syncing::health::checking().into(),
            Some(backups) => match backups.backups.first() {
                Some(backup) => t::syncing::health::last_backup(&ago(backup.created)).into(),
                None => t::syncing::health::no_backup().into(),
            },
        };
        let is_repairing = self.busy == Some(Busy::Repair);

        let summary = h_flex()
            .w_full()
            .gap_4()
            .flex_wrap()
            .child(icon_badge(icon, color, 44.))
            .child(v_flex().flex_1().min_w(px(220.)).gap_0p5()
                .child(div().font_weight(FontWeight::BOLD).child(title))
                .child(div().text_sm().text_color(muted).child(last_backup)))
            .child(Button::new("check").ghost().icon(UnluckyIcon::RefreshCcw).label(t::syncing::health::check())
                .loading(self.is_scanning)
                .disabled(self.is_scanning || self.busy.is_some())
                .on_click(cx.listener(|page, _, window, cx| page.refresh(window, cx))))
            .when(!repairable.is_empty(), |this| this.child(
                Button::new("repair-all").primary().icon(UnluckyIcon::WandSparkles).label(t::syncing::repair::all())
                    .loading(is_repairing)
                    .disabled(self.busy.is_some())
                    .on_click(cx.listener(move |page, _, window, cx| page.repair(repairable.clone(), window, cx)))));

        let rows = issues.iter().enumerate().map(|(index, issue)| {
            let (title, detail) = describe_issue(issue);
            let issue = issue.clone();
            h_flex()
                .w_full()
                .gap_4()
                .pt_3()
                .border_t_1()
                .border_color(border)
                .child(v_flex().flex_1().min_w_0().gap_0p5()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().text_xs().text_color(muted).child(detail)))
                .child(Button::new(("repair", index)).outline().small().label(t::syncing::repair::one())
                    .disabled(self.busy.is_some())
                    .on_click(cx.listener(move |page, _, window, cx| page.repair(vec![issue.clone()], window, cx))))
        }).collect::<Vec<_>>();

        panel(cx.theme()).relative().p_5().child(top_highlight(cx.theme().radius_lg)).child(summary).children(rows)
    }

    fn render_target(
        &self, state: &SyncState, name: Arc<str>, is_file: bool, icon: UnluckyIcon, title: SharedString, hint: Option<SharedString>, cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = state.targets.get(&name).filter(|target| target.is_file == is_file);
        let enabled = target.is_some_and(|target| target.enabled);
        let synced = target.map_or(0, |target| target.sync_count);
        let blocked = target.map_or(0, |target| target.cannot_sync_count);
        let total = target.map_or(0, |target| target.total_count);
        let blocked_names = target.filter(|target| target.cannot_sync_count > 0).map(|target| {
            SharedString::from(format!("{}\n{}", t::syncing::status::own_folder_tooltip(), target.cannot_sync_instances.join("\n")))
        });
        let is_switching = self.switching.contains(&name);
        let theme = cx.theme();
        let color = if enabled { theme.primary } else { theme.muted_foreground };

        let (status, status_color) = if blocked > 0 && !is_file {
            let text = if enabled { t::syncing::status::partly(synced, total) } else { t::syncing::status::own_folder(blocked) };
            (text, theme.warning)
        } else if !enabled {
            (t::syncing::status::off().to_owned(), theme.muted_foreground)
        } else if is_file {
            (t::syncing::status::at_launch().to_owned(), theme.success)
        } else {
            (t::syncing::status::synced(synced, total), theme.success)
        };

        let switch = Switch::new(SharedString::from(format!("switch-{name}")))
            .checked(enabled)
            .disabled(is_switching || !enabled && blocked > 0)
            .on_click(cx.listener({
                let (name, title) = (name.clone(), title.clone());
                move |page, value: &bool, window, cx| {
                    // Settings are copied back to the instances, everything else stays where it is
                    let leaves_files = !*value && !is_file && synced > 0 && name.split('/').next() != Some("config");
                    if leaves_files {
                        confirm_stop_syncing(name.clone(), title.clone(), window, cx);
                    } else {
                        page.set_syncing(name.clone(), is_file, *value, window, cx);
                    }
                }
            }));

        let card = v_flex()
            .relative()
            .size_full()
            .p_4()
            .gap_3()
            .rounded(theme.radius_lg)
            .bg(theme.popover)
            .border_1()
            .child(top_highlight(theme.radius_lg))
            .child(h_flex().w_full().gap_3().items_start()
                .child(icon_badge(icon, color, 36.))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().font_weight(FontWeight::BOLD).child(title))
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(name.to_string())))
                .when(is_switching, |this| this.child(Spinner::new().small()))
                .child(div().flex_none().child(switch)))
            .when_some(hint, |this, hint| this.child(div().text_sm().text_color(theme.muted_foreground).child(hint)))
            .child(
                div()
                    .id(SharedString::from(format!("status-{name}")))
                    .text_xs()
                    .text_color(status_color)
                    .child(status)
                    .when_some(blocked_names, |this, names| this.tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx))));
        lift(SharedString::from(format!("target-{name}")), card).into_any_element()
    }

    fn render_shared(&self, state: &SyncState, cx: &mut Context<Self>) -> Div {
        let mut page = v_flex().w_full().gap_8();
        for (icon, title, targets) in [
            (UnluckyIcon::Settings, t::syncing::section::settings(), &SETTINGS[..]),
            (UnluckyIcon::Folder, t::syncing::section::content(), &CONTENT[..]),
            (UnluckyIcon::Box, t::syncing::section::mods(), &MODS[..]),
        ] {
            let cards = targets.iter().map(|target| {
                self.render_target(state, target.name.into(), target.is_file, target.icon.clone(), (target.title)().into(), Some((target.hint)().into()), cx)
            }).collect::<Vec<_>>();
            page = page.child(v_flex().w_full().gap_4().child(section_header(icon, title, None, cx.theme())).child(target_grid(cards)));
        }

        let named = |name: &str| SETTINGS.iter().chain(&CONTENT).chain(&MODS).any(|target| target.name == name);
        let custom = state.targets.iter().filter(|(name, target)| target.enabled && !named(name)).map(|(name, target)| {
            let icon = if target.is_file { UnluckyIcon::File } else { UnluckyIcon::Folder };
            let title = name.rsplit('/').next().unwrap_or(name).to_owned();
            self.render_target(state, name.clone(), target.is_file, icon, title.into(), None, cx)
        }).collect::<Vec<_>>();
        let muted = cx.theme().muted_foreground;
        let add = panel(cx.theme())
            .child(div().text_sm().text_color(muted).child(t::syncing::custom::description()))
            .child(h_flex().w_full().gap_2().flex_wrap()
                .child(div().flex_1().min_w(px(220.)).child(Input::new(&self.custom_input_state)))
                .child(Button::new("custom-file").icon(UnluckyIcon::File).label(t::syncing::custom::file())
                    .on_click(cx.listener(|page, _, window, cx| page.sync_custom(true, window, cx))))
                .child(Button::new("custom-folder").icon(UnluckyIcon::Folder).label(t::syncing::custom::folder())
                    .on_click(cx.listener(|page, _, window, cx| page.sync_custom(false, window, cx)))));
        page.child(v_flex().w_full().gap_4()
            .child(section_header(UnluckyIcon::Plus, t::syncing::section::custom(), None, cx.theme()))
            .when(!custom.is_empty(), |this| this.child(target_grid(custom)))
            .child(add))
    }

    fn render_backups(&self, backups: &SyncBackups, cx: &mut Context<Self>) -> Div {
        let folder = backups.folder.clone();
        let theme = cx.theme();
        let about = panel(theme)
            .child(h_flex().w_full().gap_4().flex_wrap()
                .child(v_flex().flex_1().min_w(px(260.)).gap_1().text_sm()
                    .child(t::syncing::backup::about())
                    .child(div().text_color(theme.muted_foreground).child(t::syncing::backup::not_included())))
                .child(Button::new("open-backups").ghost().icon(UnluckyIcon::FolderOpen).label(t::syncing::backup::open_folder())
                    .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx))))
            .when(backups.unreadable > 0, |this| this.child(
                div().text_sm().text_color(theme.warning).child(t::syncing::backup::unreadable(backups.unreadable))));

        let page = v_flex().w_full().gap_4().child(about);
        if backups.backups.is_empty() {
            return page.child(EmptyState::new(UnluckyIcon::Archive, t::syncing::backup::none()).hint(t::syncing::backup::none_hint()));
        }

        let visible = if self.show_all_backups { backups.backups.len() } else { VISIBLE_BACKUPS };
        let rows = backups.backups.iter().take(visible).enumerate().map(|(index, backup)| self.render_backup(index, backup, cx)).collect::<Vec<_>>();
        let hidden = backups.backups.len().saturating_sub(visible);
        page
            .child(v_flex().w_full().gap_2().children(rows))
            .when(hidden > 0, |this| this.child(h_flex().w_full().justify_center().child(
                Button::new("all-backups").ghost().label(t::syncing::backup::show_all(hidden))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.show_all_backups = true;
                        cx.notify();
                    })))))
    }

    fn render_backup(&self, index: usize, backup: &SyncBackup, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_manual = backup.reason == SyncBackupReason::Manual;
        let (icon, color) = if is_manual { (UnluckyIcon::Archive, theme.primary) } else { (UnluckyIcon::Clock, theme.muted_foreground) };
        let files = backup.groups.iter().map(|group| group.file_count).sum::<usize>();
        let mut details = vec![format_date(backup.created), format_size(backup.size), t::syncing::backup::files(files)];
        if backup.skipped > 0 {
            details.push(t::syncing::backup::skipped(backup.skipped));
        }

        let row = h_flex()
            .relative()
            .w_full()
            .gap_4()
            .px_4()
            .py_3()
            .rounded(theme.radius_lg)
            .bg(theme.popover)
            .border_1()
            .child(icon_badge(icon, color, 36.))
            .child(v_flex().flex_1().min_w_0().gap_0p5()
                .child(h_flex().gap_2()
                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(describe_reason(backup)))
                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(ago(backup.created))))
                .child(div().text_xs().text_color(theme.muted_foreground).child(details.join("  ·  "))))
            .child(Button::new(("restore", index)).outline().small().icon(UnluckyIcon::RefreshCcw).label(t::syncing::restore::label())
                .loading(self.busy == Some(Busy::Restore(backup.id.clone())))
                .disabled(self.busy.is_some())
                .on_click(cx.listener({
                    let backup = backup.clone();
                    move |_, _, window, cx| open_restore(&backup, window, cx)
                })))
            .child(Button::new(("delete", index)).ghost().small().icon(UnluckyIcon::Trash2).tooltip(t::syncing::delete::label())
                .loading(self.busy == Some(Busy::Delete(backup.id.clone())))
                .disabled(self.busy.is_some())
                .on_click(cx.listener({
                    let backup = backup.clone();
                    move |_, _, window, cx| confirm_delete(&backup, window, cx)
                })));
        lift(("backup", index), row).into_any_element()
    }
}

pub(crate) fn icon_badge(icon: UnluckyIcon, color: Hsla, size: f32) -> Div {
    h_flex()
        .flex_none()
        .size(px(size))
        .justify_center()
        .rounded_lg()
        .bg(color.opacity(0.15))
        .text_color(color)
        .child(Icon::new(icon))
}

fn target_grid(cards: Vec<AnyElement>) -> ResponsiveGrid {
    ResponsiveGrid::new(Size::new(AvailableSpace::Definite(px(320.)), AvailableSpace::MinContent)).fill_columns().w_full().gap_4().children(cards)
}

pub(crate) fn format_date(at: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(at).format(t::syncing::date_format()).to_string()
}

pub(crate) fn format_size(bytes: u64) -> String {
    match bytes {
        0..10_000 => format!("{bytes} B"),
        10_000..10_000_000 => format!("{} kB", bytes / 1000),
        _ => format!("{} MB", bytes / 1_000_000),
    }
}

fn describe_reason(backup: &SyncBackup) -> SharedString {
    match backup.reason {
        SyncBackupReason::Manual => t::syncing::reason::manual().into(),
        SyncBackupReason::BeforeLaunch => match &backup.instance {
            Some(instance) => t::syncing::reason::launch(instance).into(),
            None => t::syncing::reason::any_launch().into(),
        },
        SyncBackupReason::BeforeChange => t::syncing::reason::change().into(),
        SyncBackupReason::BeforeRestore => t::syncing::reason::restore().into(),
        SyncBackupReason::BeforeRepair => t::syncing::reason::repair().into(),
    }
}

/// What is wrong, and what repairing it does
fn describe_issue(issue: &SyncIssue) -> (String, String) {
    let target = &*issue.target;
    let place = issue.instance.as_ref().map_or(t::syncing::shared_files(), |(_, name)| name);
    match &issue.kind {
        SyncIssueKind::SharedFolderLost { backup: Some(backup) } =>
            (t::syncing::issue::lost(target), t::syncing::issue::from_backup(&format_date(*backup))),
        SyncIssueKind::SharedFolderLost { backup: None } =>
            (t::syncing::issue::lost(target), t::syncing::issue::lost_fix().to_owned()),
        SyncIssueKind::BrokenLink => (t::syncing::issue::link(place, target), t::syncing::issue::link_fix().to_owned()),
        SyncIssueKind::OwnFolder => (t::syncing::issue::own(place, target), t::syncing::issue::own_fix(target)),
        SyncIssueKind::DamagedFile { fix } => (t::syncing::issue::damaged(place, target), match fix {
            SyncFileFix::Backup(backup) => t::syncing::issue::from_backup(&format_date(*backup)),
            SyncFileFix::OtherInstance(name) => t::syncing::issue::from_instance(name),
            SyncFileFix::SetAside => t::syncing::issue::set_aside(target),
        }),
    }
}

/// A dialog with a cancel button and the given one, which also closes it
pub(crate) fn open_question(
    title: SharedString,
    accept: SharedString,
    is_danger: bool,
    can_accept: impl Fn() -> bool + 'static,
    content: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    on_accept: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_accept = Rc::new(on_accept);
    let can_accept = Rc::new(can_accept);
    window.open_dialog(cx, move |dialog, window, cx| {
        let button = Button::new("accept").flex_1().label(accept.clone()).disabled(!can_accept());
        dialog
            .title(title.clone())
            .child(content(window, cx))
            .on_ok({
                let (on_accept, can_accept) = (on_accept.clone(), can_accept.clone());
                move |_, window, cx| {
                    let accepted = can_accept();
                    if accepted {
                        on_accept(window, cx);
                    }
                    accepted
                }
            })
            .footer(h_flex().gap_2().w_full()
                .child(Button::new("cancel").flex_1().label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(if is_danger { button.danger() } else { button.primary() }.on_click({
                    let on_accept = on_accept.clone();
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        on_accept(window, cx);
                    }
                })))
    });
}

fn confirm_stop_syncing(name: Arc<str>, title: SharedString, window: &mut Window, cx: &mut Context<SyncingPage>) {
    let page = cx.entity();
    let text = SharedString::from(t::syncing::stop::description(&name));
    open_question(
        t::syncing::stop::title(&title).into(), t::syncing::stop::accept().into(), false, || true,
        move |_, _| div().text_sm().child(text.clone()).into_any_element(),
        move |window, cx| page.update(cx, |page, cx| page.set_syncing(name.clone(), false, false, window, cx)),
        window, cx,
    );
}

fn confirm_delete(backup: &SyncBackup, window: &mut Window, cx: &mut Context<SyncingPage>) {
    let page = cx.entity();
    let id = backup.id.clone();
    let text = SharedString::from(t::syncing::delete::description(&format_date(backup.created)));
    open_question(
        t::syncing::delete::title().into(), t::syncing::delete::label().into(), true, || true,
        move |_, _| div().text_sm().child(text.clone()).into_any_element(),
        move |window, cx| page.update(cx, |page, cx| page.delete_backup(id.clone(), window, cx)),
        window, cx,
    );
}

fn open_restore(backup: &SyncBackup, window: &mut Window, cx: &mut Context<SyncingPage>) {
    let page = cx.entity();
    let id = backup.id.clone();
    let groups = backup.groups.clone();
    let chosen = Rc::new(RefCell::new(groups.iter().filter(|group| group.exists).map(|group| group.scope.clone()).collect::<Vec<_>>()));
    let subtitle = SharedString::from(t::syncing::restore::description(&format_date(backup.created)));

    let content = {
        let chosen = chosen.clone();
        move |_: &mut Window, cx: &mut App| {
            let muted = cx.theme().muted_foreground;
            let rows = groups.iter().enumerate().map(|(index, group)| {
                let name = if group.scope == SyncBackupScope::Shared { t::syncing::shared_files().to_owned() } else { group.name.to_string() };
                let detail = if group.exists { t::syncing::backup::files(group.file_count) } else { t::syncing::restore::gone().to_owned() };
                h_flex().w_full().gap_3()
                    .child(div().flex_1().min_w_0().child(Checkbox::new(("scope", index))
                        .label(name)
                        .checked(chosen.borrow().contains(&group.scope))
                        .disabled(!group.exists)
                        .on_click({
                            let (chosen, scope) = (chosen.clone(), group.scope.clone());
                            move |checked, window, _| {
                                let mut chosen = chosen.borrow_mut();
                                chosen.retain(|other| *other != scope);
                                if *checked {
                                    chosen.push(scope.clone());
                                }
                                window.refresh();
                            }
                        })))
                    .child(div().flex_none().text_xs().text_color(muted).child(detail))
            }).collect::<Vec<_>>();
            v_flex().gap_4()
                .child(div().text_sm().child(subtitle.clone()))
                .child(v_flex().id("scopes").max_h(px(280.)).overflow_y_scroll().gap_3().children(rows))
                .child(div().text_xs().text_color(muted).child(t::syncing::restore::safety()))
                .into_any_element()
        }
    };
    let has_choice = {
        let chosen = chosen.clone();
        move || !chosen.borrow().is_empty()
    };
    open_question(
        t::syncing::restore::title().into(), t::syncing::restore::label().into(), false, has_choice, content,
        move |window, cx| {
            let scopes = chosen.borrow().clone();
            page.update(cx, |page, cx| page.restore(id.clone(), scopes, window, cx));
        },
        window, cx,
    );
}

impl Page for SyncingPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for SyncingPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let backup_label = if self.busy == Some(Busy::Backup) { t::syncing::backup::creating() } else { t::syncing::backup::create() };
        let actions = h_flex().gap_3().flex_wrap()
            .child(hero_action("back-up", UnluckyIcon::Archive, backup_label, cx.theme(), cx.listener(|page, _, window, cx| page.create_backup(window, cx))))
            .when_some(self.sync_state.as_ref().map(|state| state.sync_folder.clone()), |this, folder| this.child(
                Button::new("open").ghost().h(px(40.)).icon(UnluckyIcon::FolderOpen).label(t::syncing::open_folder())
                    .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx))));

        let tabs = [
            (Tab::Shared, UnluckyIcon::RefreshCcw, t::syncing::tab::shared()),
            (Tab::Backups, UnluckyIcon::Archive, t::syncing::tab::backups()),
        ].into_iter().enumerate().map(|(index, (tab, icon, label))| {
            switch_tab(&self.tab_highlight, index, self.tab == tab, icon, label, cx.theme())
                .on_press_tab("syncing", self.tab == tab, cx.listener(move |page, _, _, cx| {
                    page.tab = tab;
                    cx.notify();
                }))
        }).collect::<Vec<_>>();

        let content = match (self.tab, &self.sync_state, &self.backups) {
            (Tab::Shared, Some(state), _) => self.render_shared(state, cx),
            (Tab::Backups, _, Some(backups)) => self.render_backups(backups, cx),
            _ => h_flex().w_full().justify_center().p_8().child(Spinner::new().large()),
        };

        v_flex().w_full().px_8().pb_8().gap_6()
            .child(page_header(t::syncing::title(), actions))
            .child(self.render_health(cx))
            .child(h_flex().child(switch_bar(&self.tab_highlight, cx.theme()).children(tabs)))
            .child(motion::settle(("syncing-tab", self.tab as usize), content))
    }
}
