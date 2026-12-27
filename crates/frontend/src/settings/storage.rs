use std::sync::Arc;

use bridge::{handle::BackendHandle, message::{MessageToBackend, SyncFailure}, storage::{StorageCleanResult, StorageReport, UnusedFile}};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Disableable, Sizable, button::ButtonVariants, h_flex, notification::NotificationType, spinner::Spinner, v_flex};
use rustc_hash::FxHashSet;
use tokio::sync::oneshot;

use crate::component::controls::{Button, Checkbox};
use crate::{
    component::{depth::top_highlight, empty_state::EmptyState, responsive_grid::ResponsiveGrid, error_alert::ErrorAlert, section::{panel, section_header}},
    icon::UnluckyIcon, notifications::notify,
    pages::{instance::backups_subpage::describe_failure, syncing_page::{format_size, icon_badge, open_question}},
    settings::{SettingGroup, SettingItem, SettingPage},
};

/// How many files of a group are listed before asking for the rest
const VISIBLE_FILES: usize = 10;

/// The page has no settings, the item is there for the search
pub(super) fn create_page() -> SettingPage {
    SettingPage {
        icon: UnluckyIcon::HardDrive,
        title: t::storage::title,
        groups: vec![SettingGroup {
            title: None,
            items: vec![SettingItem { title: t::storage::title, description: t::storage::description, ..Default::default() }].into(),
            searched_items: None,
        }].into(),
        searched_groups: None,
    }
}

/// Shows what takes up space, and removes downloaded files that no instance uses
pub(super) struct StorageView {
    backend_handle: BackendHandle,
    report: Option<Result<StorageReport, SharedString>>,
    chosen: FxHashSet<Arc<str>>,
    is_scanning: bool,
    is_cleaning: bool,
    show_all: [bool; 2],
}

impl StorageView {
    pub fn new(backend_handle: BackendHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            backend_handle,
            report: None,
            chosen: FxHashSet::default(),
            is_scanning: false,
            is_cleaning: false,
            show_all: [false; 2],
        };
        page.scan(window, cx);
        page
    }

    pub(super) fn scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Cleaning ends with a scan of its own
        if self.is_scanning || self.is_cleaning {
            return;
        }
        self.is_scanning = true;
        let (channel, receive) = oneshot::channel();
        self.backend_handle.send(MessageToBackend::ScanStorage { channel });
        cx.spawn_in(window, async move |page, cx| {
            let answer = receive.await.ok();
            _ = page.update(cx, |page, cx| {
                page.is_scanning = false;
                page.show_all = [false; 2];
                page.chosen.clear();
                let report = match answer {
                    Some(Ok(report)) => Ok(report),
                    Some(Err(failure)) => Err(describe_failure(Some(failure)).into()),
                    None => Err(describe_failure(None).into()),
                };
                if let Ok(report) = &report {
                    // Files that can't be downloaded again are only removed when they were picked by hand
                    page.chosen.extend(report.unused.iter().filter(|file| file.can_download_again).map(|file| file.id.clone()));
                }
                page.report = Some(report);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_cleaning || self.is_scanning || self.chosen.is_empty() {
            return;
        }
        self.is_cleaning = true;
        let (channel, receive) = oneshot::channel::<Result<StorageCleanResult, SyncFailure>>();
        self.backend_handle.send(MessageToBackend::CleanStorage { files: self.chosen.iter().cloned().collect(), channel });
        cx.spawn_in(window, async move |page, cx| {
            let answer = receive.await.ok();
            _ = page.update_in(cx, |page, window, cx| {
                page.is_cleaning = false;
                let (kind, text) = match answer {
                    Some(Ok(result)) if result.kept > 0 => (NotificationType::Warning, t::storage::partly(result.removed, &format_size(result.freed), result.kept)),
                    Some(Ok(result)) => (NotificationType::Success, t::storage::done(result.removed, &format_size(result.freed))),
                    Some(Err(failure)) => (NotificationType::Error, describe_failure(Some(failure))),
                    None => (NotificationType::Error, describe_failure(None)),
                };
                notify(window, kind, text, cx);
                page.scan(window, cx);
            });
        }).detach();
        cx.notify();
    }

    fn chosen_size(&self, report: &StorageReport) -> u64 {
        report.unused.iter().filter(|file| self.chosen.contains(&file.id)).map(|file| file.size).sum()
    }

    fn confirm_clean(&self, report: &StorageReport, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = report.unused.iter().filter(|file| self.chosen.contains(&file.id)).collect::<Vec<_>>();
        let by_hand = chosen.iter().filter(|file| !file.can_download_again).count();
        let text = SharedString::from(t::storage::confirm::description(chosen.len(), &format_size(self.chosen_size(report))));
        let by_hand = (by_hand > 0).then(|| SharedString::from(if cfg!(windows) {
            t::storage::confirm::by_hand(by_hand)
        } else {
            t::storage::confirm::by_hand_permanent(by_hand)
        }));
        let page = cx.entity();
        open_question(
            t::storage::confirm::title().into(), t::storage::clean().into(), true, || true,
            move |_, _| v_flex().gap_3().text_sm().child(text.clone()).children(by_hand.clone()).into_any_element(),
            move |window, cx| page.update(cx, |page, cx| page.clean(window, cx)),
            window, cx,
        );
    }

    fn render_group(&self, index: usize, title: &'static str, hint: &'static str, files: &[&UnusedFile], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let size = files.iter().map(|file| file.size).sum::<u64>();
        let ids: Arc<[Arc<str>]> = files.iter().map(|file| file.id.clone()).collect();
        let all_chosen = ids.iter().all(|id| self.chosen.contains(id));
        let is_busy = self.is_cleaning || self.is_scanning;
        let visible = if self.show_all[index] { files.len() } else { VISIBLE_FILES };

        let header = h_flex().w_full().gap_4()
            .child(v_flex().flex_1().min_w_0().gap_0p5()
                .child(Checkbox::new(("all", index)).label(title).checked(all_chosen).disabled(is_busy)
                    .on_click(cx.listener(move |page, checked, _, cx| {
                        for id in ids.iter() {
                            if *checked {
                                page.chosen.insert(id.clone());
                            } else {
                                page.chosen.remove(id);
                            }
                        }
                        cx.notify();
                    })))
                .child(div().pl_6().text_xs().text_color(muted).child(hint)))
            .child(div().flex_none().text_sm().text_color(muted).child(format_size(size)));

        let rows = files.iter().take(visible).enumerate().map(|(row, file)| {
            let id = file.id.clone();
            let name = file.name.as_ref().unwrap_or(&file.id);
            h_flex().w_full().gap_4().pl_6()
                .child(div().flex_1().min_w_0().child(Checkbox::new(SharedString::from(format!("file-{index}-{row}")))
                    .label(SharedString::new(name.clone()))
                    .checked(self.chosen.contains(&id))
                    .disabled(is_busy)
                    .on_click(cx.listener(move |page, checked, _, cx| {
                        if *checked {
                            page.chosen.insert(id.clone());
                        } else {
                            page.chosen.remove(&id);
                        }
                        cx.notify();
                    }))))
                .child(div().flex_none().text_xs().text_color(muted).child(format_size(file.size)))
        }).collect::<Vec<_>>();

        panel(cx.theme()).p_5()
            .child(header)
            .children(rows)
            .when(files.len() > visible, |this| this.child(
                Button::new(("more", index)).ghost().label(t::storage::show_all(files.len()))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.show_all[index] = true;
                        cx.notify();
                    }))))
    }

    fn render_report(&self, report: &StorageReport, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let areas = [
            (UnluckyIcon::Box, t::storage::area::instances(), report.instances),
            (UnluckyIcon::Puzzle, t::storage::area::library(), report.content_library),
            (UnluckyIcon::HardDrive, t::storage::area::game(), report.game_files),
            (UnluckyIcon::Archive, t::storage::area::backups(), report.backups),
        ].into_iter().map(|(icon, title, size)| {
            panel(theme).relative().child(top_highlight(theme.radius_lg)).child(h_flex().gap_3()
                .child(icon_badge(icon, theme.primary, 40.))
                .child(v_flex().min_w_0()
                    .child(div().font_weight(FontWeight::BOLD).child(format_size(size)))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(title))))
                .into_any_element()
        }).collect::<Vec<_>>();

        let (again, by_hand): (Vec<_>, Vec<_>) = report.unused.iter().partition(|file| file.can_download_again);
        // Only Windows has a recycle bin here
        let by_hand_hint = if cfg!(windows) { t::storage::by_hand::hint() } else { t::storage::by_hand::hint_permanent() };
        let size = self.chosen_size(report);
        let header = h_flex().w_full().gap_4().flex_wrap()
            .child(div().flex_1().child(section_header(UnluckyIcon::Trash2, t::storage::unused(), Some(report.unused.len()), theme)))
            .when(!report.unused.is_empty(), |this| this.child(
                Button::new("clean").danger().icon(UnluckyIcon::Trash2)
                    .label(if self.chosen.is_empty() { t::storage::clean().to_owned() } else { t::storage::clean_size(&format_size(size)) })
                    .loading(self.is_cleaning)
                    .disabled(self.chosen.is_empty() || self.is_cleaning || self.is_scanning)
                    .on_click(cx.listener(|page, _, window, cx| {
                        if let Some(Ok(report)) = &page.report {
                            page.confirm_clean(report, window, cx);
                        }
                    }))));

        v_flex().w_full().gap_6()
            .child(ResponsiveGrid::new(Size::new(AvailableSpace::Definite(px(220.)), AvailableSpace::MinContent)).gap_3().children(areas))
            .child(v_flex().w_full().gap_3()
                .child(header)
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(t::storage::explanation()))
                .when(report.unused.is_empty(), |this| this.child(EmptyState::new(UnluckyIcon::CircleCheck, t::storage::nothing())))
                .when(!again.is_empty(), |this| this.child(
                    self.render_group(0, t::storage::downloaded::title(), t::storage::downloaded::hint(), &again, cx)))
                .when(!by_hand.is_empty(), |this| this.child(
                    self.render_group(1, t::storage::by_hand::title(), by_hand_hint, &by_hand, cx))))
    }
}

impl Render for StorageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let library = match &self.report {
            Some(Ok(report)) => report.library_folder.clone(),
            _ => None,
        };
        let scan_label = if self.is_scanning { t::storage::scanning() } else { t::storage::scan() };
        let actions = h_flex().gap_2().flex_wrap()
            .child(Button::new("scan").outline().small().icon(UnluckyIcon::RefreshCcw).label(scan_label)
                .disabled(self.is_scanning || self.is_cleaning)
                .on_click(cx.listener(|page, _, window, cx| page.scan(window, cx))))
            .when_some(library, |this, folder| this.child(
                Button::new("open").outline().small().icon(UnluckyIcon::FolderOpen).label(t::storage::open_folder())
                    .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx))));

        // Taken out while rendering, the rows need the page itself for their listeners
        let report = self.report.take();
        let content = match &report {
            Some(Ok(report)) => self.render_report(report, cx).into_any_element(),
            Some(Err(error)) => ErrorAlert::new(t::storage::failed().into(), error.clone()).into_any_element(),
            None => h_flex().w_full().justify_center().p_8().child(Spinner::new().large()).into_any_element(),
        };
        self.report = report;

        v_flex().w_full().px_5().pt_1p5().pb_4().gap_5()
            .child(v_flex().w_full().gap_3()
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(t::storage::description()))
                .child(actions))
            .child(content)
    }
}
