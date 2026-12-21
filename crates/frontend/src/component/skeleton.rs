//! Loading placeholders shaped like the content they stand in for, so the layout
//! does not jump when the real rows arrive.

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, h_flex, skeleton::Skeleton, v_flex};

/// Widths for the text lines, varied so a stack of rows does not look like a barcode.
const TITLE_WIDTHS: [f32; 5] = [0.42, 0.3, 0.5, 0.36, 0.46];
const DETAIL_WIDTHS: [f32; 5] = [0.7, 0.55, 0.62, 0.78, 0.5];

/// A compact list row: a square icon and two lines.
pub fn row(index: usize, cx: &App) -> Div {
    let radius = cx.theme().radius;
    h_flex()
        .w_full()
        .px_3()
        .py_2()
        .gap_3()
        .child(Skeleton::new().size_8().min_w_8().rounded(radius))
        .child(v_flex()
            .flex_1()
            .gap_1p5()
            .child(Skeleton::new().h_3p5().w(relative(TITLE_WIDTHS[index % TITLE_WIDTHS.len()])).rounded_sm())
            .child(Skeleton::new().secondary().h_3().w(relative(DETAIL_WIDTHS[index % DETAIL_WIDTHS.len()])).rounded_sm()))
}

/// Several list rows, for a list that is still loading.
pub fn rows(count: usize, cx: &App) -> Div {
    v_flex().w_full().gap_1().children((0..count).map(|index| row(index, cx)))
}

/// A search result card: a large icon, a title, two lines of description and a tag line.
pub fn result_card(index: usize, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .h(px(112.))
        .p_3()
        .gap_4()
        .items_start()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .child(Skeleton::new().size_16().min_w_16().rounded_lg())
        .child(v_flex()
            .flex_1()
            .gap_2()
            .child(Skeleton::new().h_4().w(relative(TITLE_WIDTHS[index % TITLE_WIDTHS.len()])).rounded_sm())
            .child(Skeleton::new().secondary().h_3().w(relative(0.92)).rounded_sm())
            .child(Skeleton::new().secondary().h_3().w(relative(DETAIL_WIDTHS[index % DETAIL_WIDTHS.len()])).rounded_sm())
            .child(h_flex().gap_2().pt_1()
                .child(Skeleton::new().secondary().h_3().w_16().rounded_sm())
                .child(Skeleton::new().secondary().h_3().w_12().rounded_sm())
                .child(Skeleton::new().secondary().h_3().w_20().rounded_sm())))
}
