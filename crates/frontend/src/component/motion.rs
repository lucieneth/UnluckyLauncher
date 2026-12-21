use std::time::{Duration, Instant};

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;

pub const PANEL: Duration = Duration::from_millis(210);
pub const SWAP: Duration = Duration::from_millis(250);
pub const BACKDROP: Duration = Duration::from_millis(360);

pub fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

pub fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

pub fn progress(start: Instant, duration: Duration, reduced: bool) -> f32 {
    if reduced { 1. } else { (start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.) }
}

/// Keep navigation and window controls stationary while the content settles.
pub fn page(id: impl Into<ElementId>, content: impl IntoElement) -> impl IntoElement {
    gpui_component::v_flex().flex_1().min_h_0().w_full().relative().child(content)
        .with_animation(id, Animation::new(PANEL).with_easing(ease_out), |view, t| {
            view.opacity(0.25 + 0.75 * t).top(px(6. * (1. - t)))
        })
}

/// Bound the delay even for long lists. The first items appear together with the page.
pub fn stagger_in<E: IntoElement + Styled + 'static>(
    element: E, id: impl Into<SharedString>, index: usize,
) -> impl IntoElement {
    let delay = 14 * index.min(5) as u64;
    let total = 170 + delay;
    element.with_animation(
        ElementId::Name(id.into()),
        Animation::new(Duration::from_millis(total)).with_easing(move |t| {
            ease_out(((t * total as f32 - delay as f32) / 170.).clamp(0., 1.))
        }),
        |view, t| view.opacity(t).relative().top(px(5. * (1. - t))),
    )
}

/// A critically damped highlight can reverse direction without restarting from zero.
pub fn highlight(
    item: Stateful<Div>, id: impl Into<ElementId>, active: bool, cx: &App,
) -> impl IntoElement {
    let accent = cx.theme().sidebar_accent;
    let border = cx.theme().sidebar_primary;
    item.border_1().with_spring(
        id,
        SpringAnimation::new(SpringConfig::new(900., 60., 1.))
            .to(if active { 1.0_f32 } else { 0. }).with_epsilon(0.005),
        move |item, t| {
            let t = t.clamp(0., 1.);
            item.bg(accent.opacity(t)).border_color(border.opacity(0.35 * t))
        },
    )
}

/// Time-based approach for rows whose target can change every pointer event.
#[derive(Default, Clone)]
pub struct DragClock(Option<Instant>);

impl DragClock {
    pub fn step(&mut self, reduced: bool) -> f32 {
        let now = Instant::now();
        let delta = self.0.replace(now).map_or(0., |prev| now.duration_since(prev).as_secs_f32());
        if reduced { 1. } else { 1. - (-delta * 32.).exp() }
    }
}
