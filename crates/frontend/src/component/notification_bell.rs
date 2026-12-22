//! Bell in the title bar with an unread badge and a panel listing past notifications.

use std::time::Instant;

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, IconName, Sizable, button::{Button, ButtonVariants}, h_flex, notification::NotificationType, v_flex};

use crate::{
    component::motion,
    icon::UnluckyIcon,
    notifications::{NotificationCenter, ago},
};

const PANEL_WIDTH: f32 = 360.;
const PANEL_MAX_HEIGHT: f32 = 440.;

#[derive(Default)]
struct BellState {
    open: bool,
    changed: Option<Instant>,
}

impl BellState {
    /// 0 = closed, 1 = open; animates in both directions.
    fn progress(&self, reduced: bool) -> f32 {
        let t = self.changed.map_or(1., |start| motion::progress(start, motion::PANEL, reduced));
        let t = motion::ease_out(t);
        if self.open { t } else { 1. - t }
    }

    fn set_open(&mut self, open: bool, reduced: bool) {
        if self.open == open {
            return;
        }
        // Reverse from the current position instead of jumping to the other end.
        let current = self.progress(reduced);
        self.open = open;
        let remaining = if open { 1. - current } else { current };
        let elapsed = motion::PANEL.mul_f32(1. - remaining.clamp(0., 1.));
        self.changed = Some(Instant::now() - elapsed);
    }
}

#[derive(IntoElement)]
pub struct NotificationBell;

impl RenderOnce for NotificationBell {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("notification-bell", cx, |_, _| BellState::default());
        let reduced = cx.reduce_motion();
        let progress = state.read(cx).progress(reduced);
        let open = state.read(cx).open;
        if progress != if open { 1. } else { 0. } {
            window.request_animation_frame();
        }

        let unread = NotificationCenter::unread(cx);
        let theme = cx.theme();

        let badge = (unread > 0).then(|| {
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
        });

        let button = div()
            .id("notification-bell-button")
            .relative()
            .p_1p5()
            .rounded(theme.radius)
            .cursor_pointer()
            .text_color(if open { theme.foreground } else { theme.muted_foreground })
            .when(open, |this| this.bg(theme.secondary))
            .hover(|this| this.bg(theme.secondary_hover).text_color(theme.foreground))
            .child(UnluckyIcon::Bell)
            .children(badge)
            // The title bar is a window drag area: without this Windows starts a drag and the click never arrives
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click({
                let state = state.clone();
                move |_, window, cx| {
                    window.prevent_default();
                    let reduced = cx.reduce_motion();
                    let now_open = state.update(cx, |state, _| {
                        let open = !state.open;
                        state.set_open(open, reduced);
                        open
                    });
                    if now_open {
                        NotificationCenter::mark_read(cx);
                    }
                    window.refresh();
                }
            });

        let panel = (progress > 0.).then(|| {
            let close = {
                let state = state.clone();
                move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                    let reduced = cx.reduce_motion();
                    state.update(cx, |state, _| state.set_open(false, reduced));
                    window.refresh();
                }
            };
            deferred(
                anchored()
                    .anchor(Anchor::TopRight)
                    .snap_to_window_with_margin(px(8.))
                    .offset(point(px(0.), px(8.)))
                    .child(
                        render_panel(&state, cx)
                            .occlude()
                            .on_mouse_down_out(close)
                            .opacity(progress)
                            .relative()
                            .top(px(-6. * (1. - progress))),
                    ),
            )
            .with_priority(2)
        });

        div().relative().child(button).child(div().absolute().bottom_0().right_0().children(panel))
    }
}

fn render_panel(state: &Entity<BellState>, cx: &mut App) -> Stateful<Div> {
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
                    .on_click(|_, window, cx| {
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
            .max_h(px(PANEL_MAX_HEIGHT - 48.))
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
                                let state = state.clone();
                                h_flex().pt_1p5().child(
                                    Button::new(("notification-action", id as usize))
                                        .label(action.label)
                                        .primary()
                                        .small()
                                        .on_click(move |_, window, cx| {
                                            let reduced = cx.reduce_motion();
                                            state.update(cx, |state, _| state.set_open(false, reduced));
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
                            .on_click(move |_, window, cx| {
                                NotificationCenter::remove(id, cx);
                                window.refresh();
                            }),
                    );
                motion::stagger_in(row, format!("notification-in-{id}"), index)
            }))
            .into_any_element()
    };

    div()
        .id("notification-panel")
        .w(px(PANEL_WIDTH))
        .max_h(px(PANEL_MAX_HEIGHT))
        .overflow_hidden()
        .rounded(theme.radius_lg)
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
        .shadow_xl()
        .child(v_flex().child(header).child(body))
}
