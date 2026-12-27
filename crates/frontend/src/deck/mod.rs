//! Deck mode: the launcher as a full-screen app for a handheld with a controller, sized for the
//! 1280×800 screen of the Steam Deck.

use gpui::{App, Pixels, px};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

use crate::interface_config::InterfaceConfig;

// Only Linux has a way to read controllers so far.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod gamepad;
pub mod pad;
#[cfg(target_os = "linux")]
pub mod screen;
pub mod sidebar;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum DeckMode {
    /// On in the Gaming Mode of SteamOS
    #[default]
    Auto,
    On,
    Off,
}

static IN_GAMING_MODE: Lazy<bool> = Lazy::new(|| in_gaming_mode(|name| std::env::var(name).ok()));

/// `SteamDeck` is also set on the Deck's desktop, where the launcher is a window like any other.
fn in_gaming_mode(var: impl Fn(&str) -> Option<String>) -> bool {
    let is = |name: &str, value: &str| var(name).is_some_and(|found| found == value);
    // The usual launch option to turn the Deck's settings off for one game
    !is("SteamDeck", "0") && (is("SteamGamepadUI", "1") || is("XDG_CURRENT_DESKTOP", "gamescope"))
}

impl DeckMode {
    fn is_on(self) -> bool {
        match self {
            DeckMode::Auto => *IN_GAMING_MODE,
            DeckMode::On => true,
            DeckMode::Off => false,
        }
    }
}

pub fn is_active(cx: &App) -> bool {
    is_on(InterfaceConfig::get(cx))
}

pub fn is_on(config: &InterfaceConfig) -> bool {
    config.deck_mode.is_on()
}

/// Called whenever the settings are applied.
pub(crate) fn mode_changed(config: &InterfaceConfig) {
    pad::set_active(is_on(config));
}

/// Pages are made for a screen that is twice as far away. The font size of the user still counts.
pub fn text_scale(config: &InterfaceConfig) -> f32 {
    if is_on(config) { 1.25 } else { 1. }
}

/// Heights in the sidebar. Everything is always visible: the character gives way first, then the rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SidebarLayout {
    pub row: Pixels,
    pub label: Pixels,
    pub show_character: bool,
}

pub const SIDEBAR_WIDTH: f32 = 240.;
pub const TITLE_BAR_HEIGHT: f32 = 57.;
pub const HINTS_HEIGHT: f32 = 48.;
const PADDING_TOP: f32 = 14.;
const PADDING_BOTTOM: f32 = 12.;
const LOGO: f32 = 61.;
const ACCOUNT: f32 = 64.;
/// Between the parts of the sidebar
const GAP: f32 = 8.;
/// Between the rows of a group
const ROW_GAP: f32 = 4.;
const LABEL: f32 = 28.;
const ROW: f32 = 50.;
const MIN_ROW: f32 = 34.;
/// The Wardrobe card needs this much for the character to be more than a smudge.
const CHARACTER: f32 = 130.;

impl SidebarLayout {
    /// `groups` is how many rows each group has. Wardrobe and Settings are rows as well.
    pub fn new(height: Pixels, groups: &[usize]) -> Self {
        let rows = groups.iter().sum::<usize>() + 2;
        let row_gaps = groups.iter().map(|rows| rows.saturating_sub(1)).sum::<usize>();
        // The logo, the groups, Wardrobe, Settings and the account
        let gaps = groups.len() + 3;
        let around = PADDING_TOP + LOGO + ACCOUNT + PADDING_BOTTOM + ROW_GAP * row_gaps as f32 + GAP * gaps as f32;
        let free = height.as_f32() - around;

        let label = if free >= rows as f32 * MIN_ROW + groups.len() as f32 * LABEL { LABEL } else { 0. };
        let for_rows = free - groups.len() as f32 * label;
        let row = (for_rows / rows as f32).floor().clamp(MIN_ROW, ROW);
        let card = for_rows - row * (rows - 1) as f32;
        Self { row: px(row), label: px(label), show_character: card >= CHARACTER }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    const LINUX: [usize; 3] = [2, 2, 2];
    const WINDOWS: [usize; 3] = [4, 2, 2];

    fn used(layout: SidebarLayout, groups: &[usize]) -> f32 {
        let rows = groups.iter().sum::<usize>() + 2;
        let row_gaps: usize = groups.iter().map(|rows| rows - 1).sum();
        PADDING_TOP + LOGO + ACCOUNT + PADDING_BOTTOM + GAP * (groups.len() + 3) as f32 + ROW_GAP * row_gaps as f32
            + layout.label.as_f32() * groups.len() as f32 + layout.row.as_f32() * rows as f32
    }

    #[test]
    fn everything_fits_the_deck_at_full_size() {
        // Two more pages on Windows cost a pixel per row
        for (groups, row) in [(LINUX, ROW), (WINDOWS, 49.)] {
            let layout = SidebarLayout::new(px(800.), &groups);
            assert_eq!((layout.row, layout.label), (px(row), px(LABEL)));
            assert!(used(layout, &groups) <= 800.);
        }
        assert!(SidebarLayout::new(px(800.), &LINUX).show_character);
    }

    #[test]
    fn smaller_windows_never_need_to_scroll() {
        for height in 560..1200 {
            for groups in [LINUX, WINDOWS] {
                let layout = SidebarLayout::new(px(height as f32), &groups);
                assert!(used(layout, &groups) <= height as f32, "{height} {groups:?} {layout:?}");
            }
        }
    }

    #[test]
    fn gaming_mode_is_not_the_desktop_of_the_deck() {
        let with = |vars: &'static [(&str, &str)]| {
            in_gaming_mode(|name| vars.iter().find(|(var, _)| *var == name).map(|(_, value)| value.to_string()))
        };
        assert!(with(&[("SteamDeck", "1"), ("SteamGamepadUI", "1")]));
        assert!(with(&[("XDG_CURRENT_DESKTOP", "gamescope")]));
        assert!(!with(&[("SteamDeck", "1"), ("XDG_CURRENT_DESKTOP", "KDE")]));
        assert!(!with(&[("SteamDeck", "0"), ("SteamGamepadUI", "1")]));
        assert!(!with(&[]));
    }
}
