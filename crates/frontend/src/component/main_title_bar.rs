use gpui::*;
use gpui_component::button::ButtonVariants;

use crate::component::controls::Button;
use crate::{component::{generic_title_bar::TitleBar, page_path::PagePath, title_menu::{TitleMenu, TitleMenuButtons}}, entity::DataEntities, icon::UnluckyIcon};

#[derive(IntoElement)]
pub(crate) struct MainTitleBar {
    pub sidebar_collapsed: bool,
    pub page_path: PagePath,
    pub controls: AnyElement,
    pub data: DataEntities,
    pub menu: TitleMenu,
    pub borderless: bool,
}

impl RenderOnce for MainTitleBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        // The sidebar of Deck mode is always open.
        let toggle = (!crate::deck::is_active(cx)).then(|| {
            Button::new("toggle-sidebar")
                .ghost()
                .icon(if self.sidebar_collapsed { UnluckyIcon::PanelLeftOpen } else { UnluckyIcon::PanelLeftClose })
                .tooltip_with_action(
                    if self.sidebar_collapsed { t::sidebar::expand() } else { t::sidebar::collapse() },
                    &crate::ToggleSidebar,
                    None,
                )
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::ToggleSidebar), cx))
                .into_any_element()
        });
        TitleBar {
            left_content: toggle.into_iter().chain([
                div().overflow_hidden().pr_8().child(self.page_path).into_any_element(),
                self.controls,
            ]).collect(),
            right_content: vec![
                TitleMenuButtons { menu: self.menu, data: self.data }.into_any_element(),
            ],
            content_only: !crate::root::should_render_custom_titlebar(),
            borderless: self.borderless,
        }
    }
}
