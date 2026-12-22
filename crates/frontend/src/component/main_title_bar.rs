use gpui::*;
use gpui_component::{ActiveTheme, button::{Button, ButtonVariants}, tooltip::Tooltip};

use crate::{component::{generic_title_bar::TitleBar, page_path::PagePath}, entity::DataEntities, icon::UnluckyIcon};

#[derive(IntoElement)]
pub struct MainTitleBar {
    pub sidebar_collapsed: bool,
    pub page_path: PagePath,
    pub controls: AnyElement,
    pub data: DataEntities,
    pub borderless: bool,
}

impl RenderOnce for MainTitleBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (radius, muted, foreground, hover) =
            (theme.radius, theme.muted_foreground, theme.foreground, theme.secondary_hover);
        // Styled to match the notification bell next to it.
        let settings_button = div()
            .id("settings-button")
            .p_1p5()
            .rounded(radius)
            .cursor_pointer()
            .text_color(muted)
            .hover(move |this| this.bg(hover).text_color(foreground))
            .child(UnluckyIcon::Settings)
            .tooltip(|window, cx| Tooltip::new(t::settings::title()).build(window, cx))
            // The title bar is a window drag area: without this Windows starts a drag and the click never arrives
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click({
                let data = self.data.clone();
                move |_, window, cx| {
                    window.prevent_default();
                    crate::settings::open_settings_window(window, &data, cx);
                }
            });

        TitleBar {
            left_content: vec![
                Button::new("toggle-sidebar")
                    .ghost()
                    .icon(if self.sidebar_collapsed { UnluckyIcon::PanelLeftOpen } else { UnluckyIcon::PanelLeftClose })
                    .tooltip_with_action(
                        if self.sidebar_collapsed { t::sidebar::expand() } else { t::sidebar::collapse() },
                        &crate::ToggleSidebar,
                        None,
                    )
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::ToggleSidebar), cx))
                    .into_any_element(),
                div().overflow_hidden().pr_8().child(self.page_path).into_any_element(),
                self.controls
            ],
            right_content: vec![
                crate::component::snow::SnowToggle.into_any_element(),
                crate::component::notification_bell::NotificationBell.into_any_element(),
                settings_button.into_any_element(),
            ],
            content_only: !crate::root::should_render_custom_titlebar(),
            borderless: self.borderless,
        }
    }
}
