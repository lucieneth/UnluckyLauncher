//! Notifications and settings in the title bar, sharing one fluid menu.

use std::{cell::{Cell, RefCell}, rc::Rc};

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, h_flex, tooltip::Tooltip};

use crate::deck::pad::OnPress;
use crate::{
    component::{fluid_menu::{Align, FluidMenu, Placement}, notification_bell, snow::SnowToggle},
    entity::DataEntities,
    icon::UnluckyIcon,
    notifications::NotificationCenter,
    settings::SettingsRoot,
};

const DISCORD_INVITE: &str = "https://discord.com/invite/gbsmnt";

const BELL: usize = 0;
const SETTINGS: usize = 1;
const WIDTH: f32 = 600.;
const SETTINGS_HEIGHT: f32 = 600.;
/// Title bar, neck and the margin under the panel.
const AROUND: f32 = 84.;

#[derive(Clone, Default)]
pub(crate) struct TitleMenu {
    menu: FluidMenu,
    settings: Rc<RefCell<Option<Entity<SettingsRoot>>>>,
    /// The settings are only created when they are drawn, so the storage tab is picked then
    show_storage: Rc<Cell<bool>>,
}

impl TitleMenu {
    pub fn open_settings(&self, window: &mut Window, cx: &mut App) {
        if !self.menu.is_showing(SETTINGS) {
            self.toggle(SETTINGS, window, cx);
        }
    }

    pub fn is_showing_settings(&self) -> bool {
        self.menu.is_showing(SETTINGS)
    }

    pub fn open_storage(&self, window: &mut Window, cx: &mut App) {
        self.show_storage.set(true);
        self.open_settings(window, cx);
        cx.refresh_windows();
    }

    fn toggle(&self, key: usize, window: &mut Window, cx: &mut App) {
        self.menu.toggle(key, window, cx);
        if !self.menu.is_showing(key) {
            return;
        }
        if key == BELL {
            NotificationCenter::mark_read(cx);
        } else if let Some(settings) = self.settings.borrow().clone() {
            // Something else may have changed the configuration since the last time.
            settings.update(cx, |settings, cx| settings.reopened(window, cx));
        }
    }
}

/// Opens the invite to our Discord, styled to match the buttons next to it.
#[derive(IntoElement)]
struct DiscordButton;

impl RenderOnce for DiscordButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let invite = option_env!("DISCORD_INVITE").filter(|invite| !invite.is_empty()).unwrap_or(DISCORD_INVITE);
        let theme = cx.theme();
        let (foreground, hover) = (theme.foreground, theme.secondary_hover);
        div()
            .id("discord-button")
            .p_1p5()
            .rounded(theme.radius)
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .hover(move |this| this.bg(hover).text_color(foreground))
            .child(UnluckyIcon::Discord)
            .tooltip(|window, cx| Tooltip::new(t::system::join_discord()).build(window, cx))
            // The title bar is a window drag area: without this Windows starts a drag and the click never arrives
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_press(move |_, window, cx| {
                window.prevent_default();
                cx.open_url(invite);
            })
    }
}

#[derive(IntoElement)]
pub(crate) struct TitleMenuButtons {
    pub menu: TitleMenu,
    pub data: DataEntities,
}

impl RenderOnce for TitleMenuButtons {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { menu, data } = self;
        let button = |key: usize, id: &'static str, title: SharedString, icon: UnluckyIcon, cx: &App| {
            let theme = cx.theme();
            let showing = menu.menu.is_showing(key);
            let (hover, foreground) = (theme.secondary_hover, theme.foreground);
            let title_menu = menu.clone();
            div()
                .id(id)
                .relative()
                .p_1p5()
                .rounded(theme.radius)
                .cursor_pointer()
                .text_color(if showing { theme.foreground } else { theme.muted_foreground })
                .hover(move |this| if showing { this } else { this.bg(hover).text_color(foreground) })
                .child(icon)
                .when(!menu.menu.is_open(), |this| {
                    this.tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                })
                // The title bar is a window drag area: without this Windows starts a drag and the click never arrives
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_press(move |_, window, cx| {
                    window.prevent_default();
                    title_menu.toggle(key, window, cx);
                })
        };
        let bell = button(BELL, "notification-bell-button", t::notifications::title().into(), UnluckyIcon::Bell, cx)
            .children(notification_bell::badge(cx));
        let gear = button(SETTINGS, "settings-button", t::settings::title().into(), UnluckyIcon::Settings, cx);

        // The larger text of the Deck needs more of the screen
        let (width, settings_height, around) = if crate::deck::is_active(cx) {
            (780., 720., AROUND + crate::deck::HINTS_HEIGHT - 12.)
        } else {
            (WIDTH, SETTINGS_HEIGHT, AROUND)
        };
        let placement = Placement::new(Align::WindowEnd).width(px(width)).max_height(px(settings_height));
        let layer = menu.menu.layer(placement, window, cx, |key, window, cx| {
            if key == BELL {
                return notification_bell::panel(&menu.menu, cx).into_any_element();
            }
            let settings = menu.settings.borrow_mut()
                .get_or_insert_with(|| cx.new(|cx| SettingsRoot::new(&data, window, cx)))
                .clone();
            if menu.show_storage.take() {
                settings.update(cx, |settings, cx| settings.show_storage(window, cx));
            }
            let height = (window.viewport_size().height - px(around)).clamp(px(200.), px(settings_height));
            div().w_full().h(height).child(settings).into_any_element()
        });

        h_flex()
            .relative()
            .gap_1()
            .child(menu.menu.tab())
            .child(DiscordButton)
            .child(SnowToggle)
            .child(menu.menu.trigger(BELL, bell))
            .child(menu.menu.trigger(SETTINGS, gear))
            .children(layer)
    }
}
