//! The sidebar of Deck mode, and what the controller and the arrow keys do.

use std::time::Duration;

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Icon, WindowExt, h_flex, v_flex};

use super::{
    ACCOUNT, GAP, HINTS_HEIGHT, LOGO, PADDING_BOTTOM, PADDING_TOP, ROW_GAP, SidebarLayout,
    gamepad::{self, PadButton},
    is_active,
    pad::{self, Direction},
};
use crate::{
    component::fluid_menu,
    icon::UnluckyIcon,
    interface_config::InterfaceConfig,
    ui::{LauncherUI, PageGroup, PageType},
};

/// What the controller can stop at, from top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Page { page: PageType, active: bool },
    Settings,
    Account,
}

impl Entry {
    fn is_active(&self) -> bool {
        matches!(self, Entry::Page { active: true, .. })
    }
}

fn entries(groups: &[PageGroup], show_skins: bool, wardrobe_active: bool) -> Vec<Entry> {
    groups.iter()
        .flat_map(|group| &group.pages)
        .filter(|entry| entry.show)
        .map(|entry| Entry::Page { page: entry.page.clone(), active: entry.active })
        .chain(show_skins.then_some(Entry::Page { page: PageType::Skins, active: wardrobe_active }))
        .chain([Entry::Settings, Entry::Account])
        .collect()
}

/// One step from the cursor, or from the open page before anything was picked. It stops at the ends.
fn step(entries: &[Entry], cursor: Option<usize>, by: isize) -> usize {
    let from = cursor.or_else(|| entries.iter().position(Entry::is_active)).unwrap_or(0);
    from.saturating_add_signed(by).min(entries.len().saturating_sub(1))
}

/// The page before or after the open one. It goes around.
fn neighbour(entries: &[Entry], by: isize) -> Option<(usize, PageType)> {
    let pages: Vec<(usize, &PageType, bool)> = entries.iter().enumerate()
        .filter_map(|(index, entry)| match entry {
            Entry::Page { page, active } => Some((index, page, *active)),
            _ => None,
        })
        .collect();
    let next = match pages.iter().position(|(_, _, active)| *active) {
        Some(open) => (open as isize + by).rem_euclid(pages.len() as isize) as usize,
        None => 0,
    };
    pages.get(next).map(|(index, page, _)| (*index, (*page).clone()))
}

/// Whether the arrow keys and the controller move through the sidebar, and not through something above it.
fn has_control(window: &mut Window, cx: &mut App) -> bool {
    is_active(cx) && !window.has_active_dialog(cx) && !window.has_active_sheet(cx) && !fluid_menu::any_open(window)
}

impl LauncherUI {
    fn deck_entries(&self, cx: &App) -> Vec<Entry> {
        let config = InterfaceConfig::get(cx);
        entries(&self.page_groups(cx), !config.hide_skins, config.main_page.in_wardrobe())
    }

    fn deck_move(&mut self, by: isize, cx: &mut Context<Self>) {
        self.deck_cursor = Some(step(&self.deck_entries(cx), self.deck_cursor, by));
        cx.notify();
    }

    /// Opens what the cursor is on.
    fn deck_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.deck_cursor.and_then(|cursor| self.deck_entries(cx).into_iter().nth(cursor)) {
            // The open page is there already, so go into it
            Some(Entry::Page { active: true, .. }) => self.deck_enter_page(cx),
            Some(Entry::Page { page, .. }) => self.switch_page(page, &[], window, cx),
            Some(Entry::Settings) => self.title_menu.open_settings(window, cx),
            Some(Entry::Account) => self.account_menu.open(0, window, cx),
            None => self.deck_move(0, cx),
        }
    }

    fn deck_enter_page(&mut self, cx: &mut Context<Self>) {
        if pad::enter() {
            self.deck_cursor = None;
            cx.notify();
        }
    }

    /// Back from the page to its entry in the sidebar.
    fn deck_leave_page(&mut self, cx: &mut Context<Self>) {
        pad::forget();
        self.deck_cursor = None;
        self.deck_move(0, cx);
    }

    fn deck_turn_page(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((index, page)) = neighbour(&self.deck_entries(cx), by) {
            pad::forget();
            self.deck_cursor = Some(index);
            self.switch_page(page, &[], window, cx);
        }
    }

    /// The part between the logo and the account. Nothing in here scrolls.
    pub(crate) fn deck_menu(&self, groups: &[PageGroup], window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let config = InterfaceConfig::get(cx);
        let (show_skins, wardrobe_active) = (!config.hide_skins, config.main_page.in_wardrobe());
        let layout = deck_layout(groups, window);
        let cursor = self.deck_focused(window, cx);
        let label_color = cx.theme().muted_foreground;
        let mut index = 0;
        let mut next = || { index += 1; cursor == Some(index - 1) };

        let mut parts: Vec<AnyElement> = Vec::with_capacity(groups.len() + 2);
        for group in groups {
            let mut rows = Vec::new();
            for entry in group.pages.iter().filter(|entry| entry.show) {
                let page = entry.page.clone();
                rows.push(row(entry.title, entry.icon.clone(), entry.active, next(), layout.row, cx)
                    .on_click(cx.listener(move |ui, _, window, cx| ui.switch_page(page.clone(), &[], window, cx))));
            }
            parts.push(v_flex().flex_none().w_full()
                .child(h_flex().h(layout.label).overflow_hidden().px_3().text_size(px(16.)).font_weight(FontWeight::MEDIUM)
                    .text_color(label_color).child(group.title.to_uppercase()))
                .child(v_flex().gap(px(ROW_GAP)).children(rows))
                .into_any_element());
        }

        if show_skins {
            let focused = next();
            let theme = cx.theme();
            let (foreground, hover) = (theme.sidebar_accent_foreground, theme.sidebar_accent);
            parts.push(div().id("deck-wardrobe").relative().flex_1().min_h(layout.row).w_full()
                .rounded(px(10.)).border_1().cursor_pointer()
                .map(|card| if wardrobe_active {
                    card.bg(theme.sidebar_accent).border_color(theme.sidebar_primary.opacity(0.5)).text_color(foreground)
                } else {
                    card.bg(theme.secondary.opacity(0.4)).border_color(theme.sidebar_border).hover(move |card| card.bg(hover))
                })
                .child(v_flex().size_full().overflow_hidden()
                    .when(layout.show_character, |card| card.child(
                        div().relative().flex_1().min_h_0().mt_2()
                            .child(v_flex().absolute().inset_0().items_center().justify_center().child(self.avatar.clone()))))
                    .child(h_flex().w_full().justify_center().gap_3().text_size(px(20.))
                        .map(|label| if layout.show_character { label.flex_none().h(px(40.)) } else { label.flex_1() })
                        .child(Icon::new(UnluckyIcon::Shirt).size(px(22.)))
                        .child(t::sidebar::wardrobe())))
                .when(focused, |card| card.child(ring(cx)))
                .on_click(cx.listener(|ui, _, window, cx| ui.switch_page(PageType::Skins, &[], window, cx)))
                .into_any_element());
        } else {
            parts.push(div().flex_1().into_any_element());
        }

        parts.push(row(t::settings::title(), UnluckyIcon::Settings, self.title_menu.is_showing_settings(), next(), layout.row, cx)
            .on_click(cx.listener(|ui, _, window, cx| ui.title_menu.open_settings(window, cx)))
            .into_any_element());
        parts
    }

    /// Which entry to draw the ring around. It would be misleading under an open menu.
    fn deck_focused(&self, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.deck_cursor.filter(|_| has_control(window, cx))
    }

    pub(crate) fn deck_account_focused(&self, window: &mut Window, cx: &mut App) -> bool {
        self.deck_focused(window, cx).is_some_and(|cursor| self.deck_entries(cx).get(cursor) == Some(&Entry::Account))
    }

    /// What the buttons do, under the page.
    pub(crate) fn deck_hints(&self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let in_page = has_control(window, cx);
        let offers = pad::offers();
        let can_play = in_page && self.can_play(cx);
        let theme = cx.theme();
        let (glyph, on_glyph) = (theme.foreground, theme.sidebar);
        let hint = move |button: &'static str, label: &'static str| {
            h_flex().gap_2()
                .child(h_flex().justify_center().h(px(26.)).min_w(px(26.)).px(px(7.)).rounded_full()
                    .bg(glyph).text_color(on_glyph).font_weight(FontWeight::BOLD).child(button))
                .child(label)
        };
        h_flex().flex_none().w_full().h(px(HINTS_HEIGHT)).px_5().gap_6().justify_end()
            .border_t_1().border_color(theme.border).bg(theme.sidebar)
            .text_size(px(16.)).line_height(px(20.)).text_color(theme.muted_foreground)
            .when(can_play, |hints| hints.child(hint("X", t::instance::play())))
            .when(in_page, |hints| hints.child(hint("L1 R1", t::deck::hint::page())))
            .when(offers.tabs, |hints| hints.child(hint("L2 R2", t::deck::hint::tab())))
            .when(offers.search, |hints| hints.child(hint("Y", t::deck::hint::search())))
            .when(in_page || offers.press, |hints| hints.child(hint("A", t::deck::hint::select())))
            .child(hint("B", t::deck::hint::back()))
    }
}

pub(crate) fn deck_layout(groups: &[PageGroup], window: &Window) -> SidebarLayout {
    let rows: Vec<usize> = groups.iter().map(|group| group.pages.iter().filter(|entry| entry.show).count()).collect();
    SidebarLayout::new(window.viewport_size().height, &rows)
}

/// The logo, the menu and the account in one column of exactly the height of the window.
pub(crate) fn column(logo: impl IntoElement, menu: Vec<AnyElement>, account: impl IntoElement) -> Div {
    v_flex().size_full().overflow_hidden()
        .px_3().pt(px(PADDING_TOP)).pb(px(PADDING_BOTTOM)).gap(px(GAP))
        .child(div().flex_none().w_full().h(px(LOGO)).child(logo))
        .children(menu)
        .child(div().flex_none().w_full().h(px(ACCOUNT)).child(account))
}

fn row(title: &'static str, icon: UnluckyIcon, active: bool, focused: bool, height: Pixels, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (hover, foreground) = (theme.sidebar_accent, theme.sidebar_accent_foreground);
    h_flex().id(title).relative().flex_none().w_full().h(height).px_3().gap(px(14.))
        .rounded(px(10.)).border_1().border_color(transparent_black()).cursor_pointer()
        .text_size(px(20.)).line_height(px(26.)).whitespace_nowrap()
        .map(|row| if active {
            row.bg(theme.sidebar_accent).border_color(theme.sidebar_primary.opacity(0.5)).text_color(foreground)
        } else {
            row.hover(move |row| row.bg(hover).text_color(foreground))
        })
        .child(Icon::new(icon).size(px(22.)).flex_none())
        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().child(title))
        .when(focused, |row| row.child(ring(cx)))
}

/// Shows where the controller is, apart from which page is open. Goes into something `relative`.
pub(crate) fn ring(cx: &App) -> Div {
    div().absolute().inset(px(-5.)).rounded(px(14.)).border_3().border_color(cx.theme().ring)
}

/// Follows the controllers for as long as the task is kept.
pub fn follow_gamepads(ui: Entity<LauncherUI>, root_focus: FocusHandle, window: &mut Window, cx: &mut App) -> Option<Task<()>> {
    use futures::StreamExt;

    let mut presses = gamepad::listen()?;
    Some(window.spawn(cx, async move |cx| {
        while let Some(button) = presses.next().await {
            let pressed = cx.update(|window, cx| press(button, &ui, &root_focus, window, cx));
            if pressed.is_err() {
                return;
            }
        }
    }))
}

fn press(button: PadButton, ui: &Entity<LauncherUI>, root_focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    // Controllers report to everyone, also while a game is in front.
    if !window.is_window_active() || !is_active(cx) {
        return;
    }
    let direction = match button {
        PadButton::Up => Some(Direction::Up),
        PadButton::Down => Some(Direction::Down),
        PadButton::Left => Some(Direction::Left),
        PadButton::Right => Some(Direction::Right),
        _ => None,
    };
    let covered = !has_control(window, cx);
    if covered && !pad::has_places() {
        // The lists in menus have a cursor of their own
        let key = match button {
            PadButton::Up => "up",
            PadButton::Down => "down",
            PadButton::Left => "left",
            PadButton::Right => "right",
            PadButton::A => "enter",
            PadButton::B => "escape",
            _ => return,
        };
        window.dispatch_keystroke(Keystroke { key: key.into(), ..Default::default() }, cx);
        return;
    }

    if window.has_focused_input(cx) {
        if button == PadButton::A {
            window.dispatch_keystroke(Keystroke { key: "enter".into(), ..Default::default() }, cx);
            return;
        }
        // Done with typing
        root_focus.focus(window, cx);
        if button == PadButton::B {
            return;
        }
    }
    if let Some(direction) = direction {
        go(ui, direction, window, cx);
        return;
    }
    // These work in pages as well as in menus
    match button {
        PadButton::ScrollUp => return pad::scroll_page(Direction::Up, window, cx),
        PadButton::ScrollDown => return pad::scroll_page(Direction::Down, window, cx),
        PadButton::L2 | PadButton::R2 => {
            if pad::turn_tab(if button == PadButton::L2 { -1 } else { 1 }, window, cx) {
                settle_soon(ui, window, cx);
            }
            return;
        },
        PadButton::Y => {
            if pad::search(window, cx) {
                ui.update(cx, |ui, cx| {
                    ui.deck_cursor = None;
                    cx.notify();
                });
            }
            return;
        },
        _ => {},
    }
    if covered {
        match button {
            PadButton::A => if !confirm(ui, window, cx) {
                pad::enter();
                window.refresh();
            },
            PadButton::B => escape(ui, window, cx),
            // Closes the settings that it opened
            PadButton::Menu if ui.read(cx).title_menu.is_showing_settings() => escape(ui, window, cx),
            _ => {},
        }
        return;
    }
    // Something clicked before must not hold on to the keys
    if button != PadButton::A {
        root_focus.focus(window, cx);
    }
    match button {
        PadButton::A => if !confirm(ui, window, cx) {
            ui.update(cx, |ui, cx| ui.deck_move(0, cx));
        },
        PadButton::B => ui.update(cx, |ui, cx| {
            // From a page opened inside another one it goes there, and otherwise to the sidebar first
            let nested = !InterfaceConfig::get(cx).page_path.is_empty() && ui.can_go_back();
            if pad::has_focus() && !nested {
                ui.deck_leave_page(cx);
                return;
            }
            ui.nav_backwards(window, cx);
            return_soon(cx.entity(), window, cx);
            // The cursor goes back with the page
            if ui.deck_cursor.take().is_some() {
                ui.deck_move(0, cx);
            }
        }),
        PadButton::X => ui.update(cx, |ui, cx| { ui.confirm(window, cx); }),
        PadButton::L1 => ui.update(cx, |ui, cx| ui.deck_turn_page(-1, window, cx)),
        PadButton::R1 => ui.update(cx, |ui, cx| ui.deck_turn_page(1, window, cx)),
        PadButton::Menu => {
            ui.update(cx, |ui, cx| ui.title_menu.open_settings(window, cx));
            settle_soon(ui, window, cx);
        },
        _ => {},
    }
}

fn escape(ui: &Entity<LauncherUI>, window: &mut Window, cx: &mut App) {
    window.dispatch_keystroke(Keystroke { key: "escape".into(), ..Default::default() }, cx);
    settle_soon(ui, window, cx);
}

/// An arrow key. Text fields and lists keep theirs.
pub(crate) fn arrow(ui: &Entity<LauncherUI>, direction: Direction, window: &mut Window, cx: &mut App) {
    let own = !is_active(cx) || window.has_focused_input(cx) || !has_control(window, cx) && !pad::has_places();
    if own {
        cx.propagate();
    } else {
        go(ui, direction, window, cx);
    }
}

/// Enter or A. Whether there was something to press.
pub(crate) fn confirm(ui: &Entity<LauncherUI>, window: &mut Window, cx: &mut App) -> bool {
    if !is_active(cx) || window.has_focused_input(cx) {
        return false;
    }
    if pad::has_focus() && pad::click(window, cx) {
        settle_soon(ui, window, cx);
        return true;
    }
    if !has_control(window, cx) {
        return false;
    }
    if ui.read(cx).deck_cursor.is_none() {
        return false;
    }
    ui.update(cx, |ui, cx| ui.deck_select(window, cx));
    settle_soon(ui, window, cx);
    true
}

fn go(ui: &Entity<LauncherUI>, direction: Direction, window: &mut Window, cx: &mut App) {
    let covered = !has_control(window, cx);
    if covered || pad::has_focus() {
        if pad::go(direction, window, cx) {
            return;
        }
        if direction.is_vertical() {
            // There may be more further down that isn't drawn yet
            pad::scroll_on(direction, window, cx);
        } else if direction == Direction::Left && !covered {
            ui.update(cx, |ui, cx| ui.deck_leave_page(cx));
        }
        return;
    }
    ui.update(cx, |ui, cx| match direction {
        Direction::Up => ui.deck_move(-1, cx),
        Direction::Down => ui.deck_move(1, cx),
        Direction::Right => ui.deck_enter_page(cx),
        Direction::Left => ui.deck_move(0, cx),
    });
}

/// After going back a page. A list can take a moment to come back.
fn return_soon(ui: Entity<LauncherUI>, window: &mut Window, cx: &mut App) {
    window.spawn(cx, async move |cx| {
        for _ in 0..6 {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let done = cx.update(|window, _| {
                let done = !pad::has_focus() || pad::return_on_trail();
                window.refresh();
                done
            });
            if done.unwrap_or(true) {
                return;
            }
        }
        _ = cx.update(|window, cx| settle_soon(&ui, window, cx));
    }).detach();
}

/// A click can open a menu or replace the page. Once that is drawn, the controller goes there.
fn settle_soon(ui: &Entity<LauncherUI>, window: &mut Window, cx: &mut App) {
    let ui = ui.clone();
    window.spawn(cx, async move |cx| {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        _ = cx.update(|window, cx| {
            let covered = !has_control(window, cx);
            if !covered && ui.read(cx).deck_cursor.is_some() {
                // What was opened from the sidebar has closed
                pad::forget();
            } else if (covered || pad::has_focus()) && !window.has_focused_input(cx) {
                pad::enter();
            }
            window.refresh();
        });
    }).detach();
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn menu(open: PageType) -> Vec<Entry> {
        [PageType::Quickplay, PageType::Modpacks, PageType::Servers, PageType::Skins].into_iter()
            .map(|page| Entry::Page { active: page == open, page })
            .chain([Entry::Settings, Entry::Account])
            .collect()
    }

    #[test]
    fn cursor_starts_at_the_open_page_and_stops_at_the_ends() {
        let entries = menu(PageType::Modpacks);
        assert_eq!(step(&entries, None, 1), 2);
        assert_eq!(step(&entries, None, 0), 1);
        assert_eq!(step(&entries, Some(0), -1), 0);
        assert_eq!(step(&entries, Some(5), 1), 5);
        // A page that isn't in the sidebar
        assert_eq!(step(&menu(PageType::Import), None, 1), 1);
    }

    #[test]
    fn shoulder_buttons_go_around_the_pages() {
        assert_eq!(neighbour(&menu(PageType::Quickplay), 1), Some((1, PageType::Modpacks)));
        assert_eq!(neighbour(&menu(PageType::Quickplay), -1), Some((3, PageType::Skins)));
        assert_eq!(neighbour(&menu(PageType::Skins), 1), Some((0, PageType::Quickplay)));
        assert_eq!(neighbour(&menu(PageType::Import), 1), Some((0, PageType::Quickplay)));
    }
}
