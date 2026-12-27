use std::{cell::Cell, rc::Rc, sync::Arc};

use bridge::{handle::BackendHandle, instance::InstanceID, message::{MessageToBackend, SyncFailure, WorldBackup, WorldBackupReason, WorldBackupWorld, WorldBackups}};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Sizable, button::ButtonVariants, h_flex, notification::NotificationType, scroll::ScrollableElement, spinner::Spinner, v_flex
};
use tokio::sync::oneshot;

use crate::component::controls::{Button, Checkbox, Switch};
use crate::{
    component::{depth::lift, empty_state::EmptyState, section::{panel, section_header}},
    entity::instance::InstanceEntry, icon::UnluckyIcon, notifications::{ago, notify},
    pages::syncing_page::{format_date, format_size, icon_badge, open_question},
};

/// How many backups of a world are listed before asking for the rest
const VISIBLE_BACKUPS: usize = 5;

#[derive(Clone, PartialEq, Eq)]
enum Busy {
    /// Backing up one world, or all of them
    Backup(Option<Arc<str>>),
    Restore(Arc<str>, Arc<str>),
    Delete(Arc<str>, Arc<str>),
}

/// The backups of the worlds of an instance
pub struct InstanceBackupsSubpage {
    backend_handle: BackendHandle,
    instance_id: InstanceID,
    back_up_worlds: bool,
    /// `None` while they are loading
    backups: Option<Result<WorldBackups, SharedString>>,
    busy: Option<Busy>,
    /// The worlds whose older backups are listed too
    expanded: Vec<Arc<str>>,
}

pub(crate) fn describe_failure(failure: Option<SyncFailure>) -> String {
    match failure {
        Some(SyncFailure::Running(name)) => t::instance::backups::running(&name),
        Some(SyncFailure::Other(error)) => t::instance::backups::failed(&error),
        None => t::syncing::failure::unknown().to_owned(),
    }
}

impl InstanceBackupsSubpage {
    pub fn new(instance: &Entity<InstanceEntry>, backend_handle: BackendHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let entry = instance.read(cx);
        let mut page = Self {
            backend_handle,
            instance_id: entry.id,
            back_up_worlds: entry.configuration.back_up_worlds,
            backups: None,
            busy: None,
            expanded: Vec::new(),
        };
        page.refresh(window, cx);
        page
    }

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
        let id = self.instance_id;
        self.request(|channel| MessageToBackend::GetWorldBackups { id, channel }, window, cx, |page, answer, _, _| {
            page.backups = Some(match answer {
                Some(Ok(backups)) => Ok(backups),
                Some(Err(failure)) => Err(describe_failure(Some(failure)).into()),
                None => Err(describe_failure(None).into()),
            });
        });
    }

    fn run<T: Send + 'static>(
        &mut self,
        busy: Busy,
        message: impl FnOnce(oneshot::Sender<Result<T, SyncFailure>>) -> MessageToBackend,
        describe: impl FnOnce(T) -> String + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(busy);
        self.request(message, window, cx, move |page, answer, window, cx| {
            let (kind, text) = match answer {
                Some(Ok(result)) => (NotificationType::Success, describe(result)),
                Some(Err(failure)) => (NotificationType::Error, describe_failure(Some(failure))),
                None => (NotificationType::Error, describe_failure(None)),
            };
            notify(window, kind, text, cx);
            page.busy = None;
            page.refresh(window, cx);
        });
        cx.notify();
    }

    fn back_up(&mut self, world: Option<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.instance_id;
        self.run(
            Busy::Backup(world.clone()),
            |channel| MessageToBackend::CreateWorldBackups { id, world, reason: WorldBackupReason::Manual, channel },
            t::instance::backups::created,
            window, cx,
        );
    }

    fn restore(&mut self, world: Arc<str>, backup: Arc<str>, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.instance_id;
        self.run(
            Busy::Restore(world.clone(), backup.clone()),
            |channel| MessageToBackend::RestoreWorldBackup { id, world, backup, as_copy, channel },
            |folder| t::instance::backups::restored(&folder),
            window, cx,
        );
    }

    fn delete(&mut self, world: Arc<str>, backup: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.instance_id;
        self.run(
            Busy::Delete(world.clone(), backup.clone()),
            |channel| MessageToBackend::DeleteWorldBackup { id, world, backup, channel },
            |()| t::instance::backups::deleted().to_owned(),
            window, cx,
        );
    }

    fn render_about(&self, backups: &WorldBackups, cx: &mut Context<Self>) -> Div {
        let folder = backups.folder.clone();
        let has_worlds = backups.worlds.iter().any(|world| world.exists);
        let theme = cx.theme();
        panel(theme)
            .child(h_flex().w_full().gap_3().flex_wrap()
                .child(v_flex().flex_1().min_w(px(260.)).gap_1()
                    .child(section_header(UnluckyIcon::Archive, t::instance::backups::title(), None, theme))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::instance::backups::about())))
                .child(Button::new("open-backups").ghost().icon(UnluckyIcon::FolderOpen).label(t::syncing::backup::open_folder())
                    .on_click(move |_, window, cx| {
                        // There is no folder before the first backup
                        _ = std::fs::create_dir_all(&folder);
                        crate::open_folder(&folder, window, cx);
                    }))
                .child(Button::new("back-up-all").primary().icon(UnluckyIcon::Archive).label(t::instance::backups::back_up_all())
                    .loading(self.busy == Some(Busy::Backup(None)))
                    .disabled(self.busy.is_some() || !has_worlds)
                    .on_click(cx.listener(|page, _, window, cx| page.back_up(None, window, cx)))))
            .child(h_flex().w_full().gap_3()
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t::instance::backups::automatic()))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(t::instance::backups::automatic_hint())))
                .child(Switch::new("back-up-worlds").checked(self.back_up_worlds).on_click(cx.listener(|page, value: &bool, _, cx| {
                    page.back_up_worlds = *value;
                    page.backend_handle.send(MessageToBackend::SetInstanceBackUpWorlds { id: page.instance_id, back_up_worlds: *value });
                    cx.notify();
                }))))
            .when(backups.unreadable > 0, |this| this.child(
                div().text_sm().text_color(theme.warning).child(t::syncing::backup::unreadable(backups.unreadable))))
    }

    fn render_world(&self, index: usize, world: &WorldBackupWorld, cx: &mut Context<Self>) -> Div {
        let total = world.backups.iter().map(|backup| backup.size).sum::<u64>();
        let details = match (world.exists, world.backups.is_empty()) {
            (_, true) => t::instance::backups::none().to_owned(),
            (true, false) => format_size(total),
            (false, false) => format!("{}  ·  {}", t::instance::backups::world_gone(), format_size(total)),
        };
        let is_expanded = self.expanded.contains(&world.folder);
        let visible = if is_expanded { world.backups.len() } else { VISIBLE_BACKUPS };
        let hidden = world.backups.len().saturating_sub(visible);
        let folder = world.folder.clone();
        let rows = world.backups.iter().take(visible).enumerate()
            .map(|(row, backup)| self.render_backup(index * 10_000 + row, world, backup, cx)).collect::<Vec<_>>();

        v_flex().w_full().gap_2()
            .child(h_flex().w_full().gap_3()
                .child(v_flex().flex_1().min_w_0()
                    .child(div().truncate().font_weight(FontWeight::BOLD).child(SharedString::from(world.title.clone())))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(details)))
                .when(world.exists, |this| this.child(
                    Button::new(("back-up", index)).outline().small().icon(UnluckyIcon::Archive).label(t::syncing::backup::create())
                        .loading(self.busy == Some(Busy::Backup(Some(folder.clone()))))
                        .disabled(self.busy.is_some())
                        .on_click(cx.listener({
                            let folder = folder.clone();
                            move |page, _, window, cx| page.back_up(Some(folder.clone()), window, cx)
                        })))))
            .children(rows)
            .when(hidden > 0, |this| this.child(h_flex().w_full().justify_center().child(
                Button::new(("all-backups", index)).ghost().small().label(t::syncing::backup::show_all(hidden))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.expanded.push(folder.clone());
                        cx.notify();
                    })))))
    }

    fn render_backup(&self, index: usize, world: &WorldBackupWorld, backup: &WorldBackup, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_manual = backup.reason == WorldBackupReason::Manual;
        let (icon, color) = if is_manual { (UnluckyIcon::Archive, theme.primary) } else { (UnluckyIcon::Clock, theme.muted_foreground) };
        let reason = match backup.reason {
            WorldBackupReason::Manual => t::syncing::reason::manual(),
            WorldBackupReason::BeforePlaying => t::instance::backups::reason::playing(),
            WorldBackupReason::BeforeVersionChange => t::instance::backups::reason::version(),
            WorldBackupReason::BeforeRestore => t::syncing::reason::restore(),
        };
        let details = [format_date(backup.created), backup.minecraft_version.to_string(), format_size(backup.size)].join("  ·  ");
        let key = (world.folder.clone(), backup.id.clone());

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
                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(reason))
                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(ago(backup.created))))
                .child(div().text_xs().text_color(theme.muted_foreground).child(details)))
            .child(Button::new(("restore", index)).outline().small().icon(UnluckyIcon::RefreshCcw).label(t::syncing::restore::label())
                .loading(self.busy == Some(Busy::Restore(key.0.clone(), key.1.clone())))
                .disabled(self.busy.is_some())
                .on_click(cx.listener({
                    let (world, backup) = (world.clone(), backup.clone());
                    move |_, _, window, cx| open_restore(&world, &backup, window, cx)
                })))
            .child(Button::new(("delete", index)).ghost().small().icon(UnluckyIcon::Trash2).tooltip(t::syncing::delete::label())
                .loading(self.busy == Some(Busy::Delete(key.0, key.1)))
                .disabled(self.busy.is_some())
                .on_click(cx.listener({
                    let (world, backup) = (world.folder.clone(), backup.clone());
                    move |_, _, window, cx| confirm_delete(&world, &backup, window, cx)
                })));
        lift(("backup", index), row).into_any_element()
    }
}

fn confirm_delete(world: &Arc<str>, backup: &WorldBackup, window: &mut Window, cx: &mut Context<InstanceBackupsSubpage>) {
    let page = cx.entity();
    let (world, id) = (world.clone(), backup.id.clone());
    let text = SharedString::from(t::instance::backups::delete_description(&format_date(backup.created)));
    open_question(
        t::syncing::delete::title().into(), t::syncing::delete::label().into(), true, || true,
        move |_, _| div().text_sm().child(text.clone()).into_any_element(),
        move |window, cx| page.update(cx, |page, cx| page.delete(world.clone(), id.clone(), window, cx)),
        window, cx,
    );
}

fn open_restore(world: &WorldBackupWorld, backup: &WorldBackup, window: &mut Window, cx: &mut Context<InstanceBackupsSubpage>) {
    let page = cx.entity();
    let (folder, id, exists) = (world.folder.clone(), backup.id.clone(), world.exists);
    let text = SharedString::from(t::instance::backups::restore_description(&world.title, &format_date(backup.created)));
    let as_copy = Rc::new(Cell::new(false));
    open_question(
        t::instance::backups::restore_title().into(), t::syncing::restore::label().into(), false, || true,
        {
            let as_copy = as_copy.clone();
            move |_, cx| {
                let muted = cx.theme().muted_foreground;
                let safety = if as_copy.get() { t::instance::backups::copy_safety() } else { t::instance::backups::replace_safety() };
                v_flex().gap_3()
                    .child(div().text_sm().child(text.clone()))
                    .when(exists, |this| this
                        .child(Checkbox::new("as-copy").label(t::instance::backups::as_copy()).checked(as_copy.get()).on_click({
                            let as_copy = as_copy.clone();
                            move |checked, window, _| {
                                as_copy.set(*checked);
                                window.refresh();
                            }
                        }))
                        .child(div().text_xs().text_color(muted).child(safety)))
                    .into_any_element()
            }
        },
        move |window, cx| page.update(cx, |page, cx| page.restore(folder.clone(), id.clone(), as_copy.get(), window, cx)),
        window, cx,
    );
}

impl Render for InstanceBackupsSubpage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.backups {
            None => h_flex().w_full().py_8().justify_center().child(Spinner::new()),
            Some(Err(error)) => panel(cx.theme()).child(div().text_sm().text_color(cx.theme().danger).child(error.clone())),
            Some(Ok(backups)) => {
                let worlds = backups.worlds.iter().enumerate().map(|(index, world)| self.render_world(index, world, cx)).collect::<Vec<_>>();
                let is_empty = worlds.is_empty();
                v_flex().w_full().gap_6()
                    .child(self.render_about(backups, cx))
                    .children(worlds)
                    .when(is_empty, |this| this.child(
                        EmptyState::new(UnluckyIcon::HardDrive, t::instance::backups::no_worlds()).hint(t::instance::backups::no_worlds_hint())))
            },
        };
        div().size_full().overflow_y_scrollbar()
            .child(v_flex().w_full().max_w(px(960.)).mx_auto().p_4().child(content))
    }
}
