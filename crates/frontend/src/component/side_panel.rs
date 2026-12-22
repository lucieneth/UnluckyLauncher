use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;

/// A sidebar of a set width next to the content. There is nothing to drag.
///
/// The sidebar is laid out at `layout_width` and cut at `width`, so it can slide open without reflowing.
pub fn side_panel(
    width: Pixels, layout_width: Pixels, sidebar: impl IntoElement, content: impl IntoElement, cx: &App,
) -> impl IntoElement {
    div()
        .flex()
        .size_full()
        .child(
            div().flex_none().w(width).h_full().overflow_hidden().bg(cx.theme().sidebar)
                .child(div().w(layout_width).h_full().child(sidebar)),
        )
        .child(div().flex_none().w(px(1.)).h_full().bg(cx.theme().border))
        .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(content))
}
