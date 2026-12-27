//! Unread badge of the bell in the title bar and the list of past notifications.

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, IconName, Sizable, button::ButtonVariants, h_flex, notification::NotificationType, v_flex};

use crate::deck::pad::OnPress;
use crate::component::controls::Button;
use crate::{
    component::{fluid_menu::FluidMenu, motion},
    icon::UnluckyIcon,
    notifications::{NotificationCenter, ago},
};

const LIST_MAX_HEIGHT: f32 = 392.;

/// Number of unread notifications for the corner of the bell.
pub(crate) fn badge(cx: &App) -> Option<Div> {
    let unread = NotificationCenter::unread(cx);
    let theme = cx.theme();
    (unread > 0).then(|| {
        div()
            .absolute()
            .top(px(-3.))
            .right(px(-4.))
            .min_w(px(15.))
            .h(px(15.))
            .px(px(3.))
            .rounded_full()
            .bg(theme.primary)
            .text_color(theme.primary_foreground)
            .text_size(px(10.))
            .font_weight(FontWeight::BOLD)
            .flex()
            .items_center()
            .justify_center()
            .child(if unread > 9 { "9+".to_string() } else { unread.to_string() })
    })
}

/// Past notifications, as the content of the title bar menu.
pub(crate) fn panel(menu: &FluidMenu, cx: &mut App) -> Div {
    let theme = cx.theme();
    let entries: Vec<_> = NotificationCenter::entries(cx).cloned().collect();

    let header = h_flex()
        .px_4()
        .pt_3()
        .pb_2()
        .justify_between()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t::notifications::title()))
        .when(!entries.is_empty(), |this| {
            this.child(
                div()
                    .id("notifications-clear")
                    .text_xs()
                    .px_2()
                    .py_0p5()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .text_color(theme.muted_foreground)
                    .hover(|this| this.bg(theme.secondary).text_color(theme.foreground))
                    .child(t::notifications::clear())
                    .on_press(|_, window, cx| {
                        NotificationCenter::clear(cx);
                        window.refresh();
                    }),
            )
        });

    let body = if entries.is_empty() {
        v_flex()
            .items_center()
            .gap_2()
            .px_6()
            .py_8()
            .child(
                div()
                    .size(px(44.))
                    .rounded_full()
                    .bg(theme.secondary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child(UnluckyIcon::Inbox),
            )
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t::notifications::empty()))
            .child(
                div()
                    .text_xs()
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child(t::notifications::empty_hint()),
            )
            .into_any_element()
    } else {
        div()
            .id("notifications-list")
            .max_h(px(LIST_MAX_HEIGHT))
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .children(entries.into_iter().enumerate().map(|(index, entry)| {
                let (icon, color) = match entry.kind {
                    NotificationType::Success => (UnluckyIcon::CircleCheck, theme.success),
                    NotificationType::Warning => (UnluckyIcon::TriangleAlert, theme.warning),
                    NotificationType::Error => (UnluckyIcon::CircleX, theme.danger),
                    NotificationType::Info => (UnluckyIcon::Info, theme.info),
                };
                let id = entry.id;
                let group: SharedString = format!("notification-{id}").into();
                let row = h_flex()
                    .id(("notification", id as usize))
                    .group(group.clone())
                    .items_start()
                    .gap_3()
                    .px_2()
                    .py_2()
                    .rounded(theme.radius)
                    .hover(|this| this.bg(theme.secondary))
                    .child(div().pt(px(1.)).text_color(color).child(icon))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_sm().child(entry.message.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(ago(entry.at)),
                            )
                            .children(entry.action.map(|action| {
                                let menu = menu.clone();
                                h_flex().pt_1p5().child(
                                    Button::new(("notification-action", id as usize))
                                        .label(action.label)
                                        .primary()
                                        .small()
                                        .on_click(move |_, window, cx| {
                                            menu.close(window, cx);
                                            (action.run)(window, cx);
                                        }),
                                )
                            })),
                    )
                    .child(
                        div()
                            .id(("notification-remove", id as usize))
                            .invisible()
                            .group_hover(group, |this| this.visible())
                            .p_0p5()
                            .rounded(theme.radius)
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|this| this.bg(theme.secondary_hover).text_color(theme.foreground))
                            .child(gpui_component::Icon::new(IconName::Close).size_3p5())
                            .on_press(move |_, window, cx| {
                                NotificationCenter::remove(id, cx);
                                window.refresh();
                            }),
                    );
                motion::stagger_in(row, format!("notification-in-{id}"), index)
            }))
            .into_any_element()
    };

    v_flex().w_full().child(header).child(body)
}
