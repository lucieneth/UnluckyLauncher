//! Friendly placeholder for lists with nothing in them: icon, title, hint and an optional action.

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, v_flex};

use crate::component::controls::Button;
use crate::icon::UnluckyIcon;

#[derive(IntoElement)]
pub struct EmptyState {
    icon: UnluckyIcon,
    title: SharedString,
    hint: Option<SharedString>,
    action: Option<Button>,
    compact: bool,
}

impl EmptyState {
    pub fn new(icon: UnluckyIcon, title: impl Into<SharedString>) -> Self {
        Self { icon, title: title.into(), hint: None, action: None, compact: false }
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn action(mut self, action: Button) -> Self {
        self.action = Some(action);
        self
    }

    /// Smaller variant for sections inside a page.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let badge = if self.compact { 36. } else { 52. };
        v_flex()
            .w_full()
            .items_center()
            .justify_center()
            .gap_2()
            .px_6()
            .py(px(if self.compact { 20. } else { 40. }))
            .rounded(theme.radius_lg)
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .child(
                div()
                    .size(px(badge))
                    .mb_1()
                    .rounded_full()
                    .bg(theme.secondary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child(self.icon),
            )
            .child(
                div()
                    .text_center()
                    .font_weight(FontWeight::MEDIUM)
                    .when(self.compact, |this| this.text_sm())
                    .child(self.title),
            )
            .children(self.hint.map(|hint| {
                div().max_w(px(380.)).text_xs().text_center().text_color(theme.muted_foreground).child(hint)
            }))
            .children(self.action.map(|action| div().mt_2().child(action)))
    }
}
