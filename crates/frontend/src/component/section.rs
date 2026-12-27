use gpui::{prelude::*, *};
use gpui_component::{Icon, Sizable, Theme, h_flex, v_flex};

use crate::deck::pad::OnPress;
use crate::{component::motion::SlidingHighlight, icon::UnluckyIcon};

/// The height of a [`switch_bar`] and of the controls next to it
/// Of a row of controls above a list
pub(crate) fn control_height() -> Pixels {
    px(if crate::deck::pad::is_active() { 52. } else { 44. })
}

pub(crate) fn panel(theme: &Theme) -> Div {
    v_flex()
        .w_full()
        .flex_none()
        .p_4()
        .gap_3()
        .rounded(theme.radius_lg)
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
}

pub(crate) fn section_header(icon: UnluckyIcon, title: impl Into<SharedString>, count: Option<usize>, theme: &Theme) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(Icon::new(icon).text_color(theme.primary))
        .child(div().font_family(crate::interface_config::HEADING_FONT).text_lg().font_weight(FontWeight::BOLD).child(title.into()))
        .when_some(count, |this, count| this.child(div()
            .px_2()
            .rounded_full()
            .text_xs()
            .bg(theme.primary.opacity(0.2))
            .text_color(theme.primary)
            .child(count.to_string())))
        .into_any_element()
}

/// A filled light-lavender button. gpui-component's custom button variant
/// renders its background at 20% opacity, which is too faint over images.
pub(crate) fn lavender_button(
    id: impl Into<ElementId>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let button = div()
        .id(id)
        .role(gpui::Role::Button)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(rgb(0xc4b5fd))
        .text_color(rgb(0x1e1033));
    if enabled {
        button
            .cursor_pointer()
            .hover(|this| this.bg(rgb(0xddd6fe)))
            .active(|this| this.bg(rgb(0xa78bfa)))
            .on_press(on_click)
    } else {
        button.opacity(0.4)
    }
}

/// The page name with its main actions on one line
pub(crate) fn page_header(title: impl Into<SharedString>, actions: impl IntoElement) -> Div {
    h_flex()
        .w_full()
        .pt_4()
        .gap_4()
        .justify_between()
        .flex_wrap()
        .child(div().font_family(crate::interface_config::HEADING_FONT).font_weight(FontWeight::BOLD).text_size(rems(1.75)).line_height(rems(2.25)).child(title.into()))
        .child(actions)
}

/// The label of a gpui-component button cuts off letters like "g", because its line is only as high as the font size
pub(crate) fn button_text(text: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().line_height(relative(1.4)).child(text.into())
}

pub(crate) fn hero_action(
    id: &'static str,
    icon: UnluckyIcon,
    label: impl Into<SharedString>,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    lavender_button(id, true, on_click)
        .min_h(px(40.))
        .px_5()
        .gap_2()
        .rounded(theme.radius)
        .font_weight(FontWeight::BOLD)
        .child(icon)
        .child(label.into())
}

/// The frame around a few options of which one is chosen
pub(crate) fn switch_bar(highlight: &SlidingHighlight, theme: &Theme) -> Div {
    h_flex()
        .relative()
        .flex_none()
        .h(control_height())
        .p_1()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .child(highlight.layer(theme.radius))
}

/// One option of a [`switch_bar`]
pub(crate) fn switch_tab(
    highlight: &SlidingHighlight, index: usize, selected: bool, icon: UnluckyIcon, label: &'static str, theme: &Theme,
) -> Stateful<Div> {
    let (foreground, muted) = (theme.foreground, theme.muted_foreground);
    h_flex()
        .id(label)
        .relative()
        .h_full()
        .px_4()
        .gap_2()
        .text_sm()
        .cursor_pointer()
        .text_color(if selected { foreground } else { muted })
        .hover(move |this| this.text_color(foreground))
        .when(selected, |this| this.child(highlight.marker(index)))
        .child(Icon::new(icon).small())
        .child(label)
}
