use bridge::handle::BackendHandle;
use gpui::*;
use gpui_component::{Sizable, button::{Button, ButtonVariants}};
use schema::unlucky_update::UpdatePrompt;

use crate::{component::{generic_title_bar::TitleBar, page_path::PagePath}, icon::UnluckyIcon};

#[derive(IntoElement)]
pub struct MainTitleBar {
    pub sidebar_collapsed: bool,
    pub page_path: PagePath,
    pub controls: AnyElement,
    pub update: Option<UpdatePrompt>,
    pub send: BackendHandle,
    pub borderless: bool,
}

impl RenderOnce for MainTitleBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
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
            right_content: {
                let mut right = vec![crate::component::notification_bell::NotificationBell.into_any_element()];
                if let Some(update) = self.update {
                right.push(
                    Button::new("update")
                        .label(t::system::update::available())
                        .primary()
                        .compact()
                        .small()
                        .ml_2()
                        .icon(UnluckyIcon::Download)
                        .on_click({
                            let send = self.send.clone();
                            move |_, window, cx| {
                                crate::modals::update_prompt::open_update_prompt(update.clone(), send.clone(), window, cx);
                            }
                        })
                        .into_any_element()
                );
                }
                right
            },
            content_only: !crate::root::should_render_custom_titlebar(),
            borderless: self.borderless,
        }
    }
}
