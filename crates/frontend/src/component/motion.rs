use std::{cell::Cell, rc::Rc, time::{Duration, Instant}};

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;

pub const PANEL: Duration = Duration::from_millis(210);
pub const SWAP: Duration = Duration::from_millis(250);

pub fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

pub fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

pub fn progress(start: Instant, duration: Duration, reduced: bool) -> f32 {
    if reduced { 1. } else { (start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.) }
}

/// Content of a set height behind a tab, which fades in where it is.
pub fn settle(id: impl Into<ElementId>, content: Div) -> impl IntoElement {
    content.relative().with_animation(id, Animation::new(SWAP).with_easing(ease_out), |view, t| {
        view.opacity(t).top(px(10. * (1. - t)))
    })
}

/// Keep navigation and window controls stationary while the content settles.
pub fn page(id: impl Into<ElementId>, content: impl IntoElement) -> impl IntoElement {
    gpui_component::v_flex().flex_1().min_h_0().w_full().relative().child(content)
        .with_animation(id, Animation::new(PANEL).with_easing(ease_out), |view, t| {
            view.opacity(0.25 + 0.75 * t).top(px(6. * (1. - t)))
        })
}

/// How the content in a window or behind a tab makes place for other content. The old content fades out
/// quickly while the new content slides in over it, so nothing is ever cut off or blank.
#[derive(Clone, Copy)]
pub struct Switch {
    started: Instant,
    from: Point<f32>,
}

impl Switch {
    const LEAVE: Duration = Duration::from_millis(120);
    const ENTER: Duration = Duration::from_millis(300);
    const BACKDROP: Duration = Duration::from_millis(380);

    /// `from` is where the new content starts, in pixels from its own place.
    pub fn new(from: Point<f32>) -> Self {
        Self { started: Instant::now(), from }
    }

    pub fn is_done(&self) -> bool {
        self.started.elapsed() >= Self::BACKDROP
    }

    pub fn has_left(&self) -> bool {
        self.started.elapsed() >= Self::LEAVE
    }

    /// How visible the new picture behind a page is
    pub fn backdrop(&self) -> f32 {
        smooth(progress(self.started, Self::BACKDROP, false))
    }

    /// `switch` is none when nothing moves. The leaving content does not react to the mouse
    /// or a controller.
    pub fn render(switch: Option<Self>, content: impl IntoElement, leaving: Option<AnyElement>) -> Div {
        let layer = |content: AnyElement| gpui_component::v_flex().absolute().size_full().top_0().left_0().child(content);
        let has_leaving = leaving.is_some();
        div().relative().flex_1().min_h_0().size_full()
            .when_some(switch.zip(leaving), |this, (switch, leaving)| {
                let (start, end) = crate::deck::pad::leaving();
                this.child(start)
                    .child(layer(leaving).opacity(1. - smooth(progress(switch.started, Self::LEAVE, false))))
                    .child(end)
            })
            .child(layer(content.into_any_element())
                .when_some(switch, |layer, switch| {
                    let t = progress(switch.started, Self::ENTER, false);
                    let rest = (1. - t).powi(4);
                    layer.opacity(1. - (1. - t).powi(3)).left(px(switch.from.x * rest)).top(px(switch.from.y * rest))
                })
                .when(has_leaving, |layer| layer.occlude()))
    }
}

/// The view behind a row of tabs. Another view slides in from the side that its tab is on.
#[derive(Default)]
pub struct TabSwitch {
    shown: Option<(AnyView, usize)>,
    leaving: Option<AnyView>,
    switch: Option<Switch>,
}

impl TabSwitch {
    /// `position` is the place of the tab in its row.
    pub fn render(&mut self, view: AnyView, position: usize, window: &mut Window, cx: &App) -> Div {
        if let Some((shown, from)) = self.shown.replace((view.clone(), position)) && shown != view {
            let side = if position < from { -24. } else { 24. };
            self.leaving = Some(shown);
            self.switch = Some(Switch::new(point(side, 0.)));
        }
        if cx.reduce_motion() || self.switch.is_some_and(|switch| switch.is_done()) {
            self.switch = None;
        }
        if self.switch.is_none_or(|switch| switch.has_left()) {
            self.leaving = None;
        }
        if self.switch.is_some() {
            window.request_animation_frame();
        }
        Switch::render(self.switch, view, self.leaving.clone().map(IntoElement::into_any_element))
    }
}

/// Fades in content that was loaded while its placeholders were on screen.
#[derive(Clone, Copy, Default)]
pub struct Arrival(Option<Instant>);

impl Arrival {
    pub fn now() -> Self {
        Self(Some(Instant::now()))
    }

    pub fn render(self, content: Div, window: &mut Window, cx: &App) -> Div {
        let t = self.0.map_or(1., |start| progress(start, SWAP, cx.reduce_motion()));
        if t < 1. {
            window.request_animation_frame();
        }
        content.opacity(ease_out(t))
    }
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

type TabBounds = (usize, Bounds<Pixels>);

/// One highlight shared by a row of tabs: it slides from the previous tab to the selected one.
#[derive(Clone, Default)]
pub struct SlidingHighlight {
    target: Rc<Cell<Option<TabBounds>>>,
    slide: Rc<Cell<Option<Slide>>>,
}

#[derive(Clone, Copy)]
struct Slide {
    tab: usize,
    from: Bounds<Pixels>,
    drawn: Bounds<Pixels>,
    start: Instant,
}

impl SlidingHighlight {
    /// Put inside the selected tab to report where it is.
    pub fn marker(&self, tab: usize) -> impl IntoElement + use<> {
        let target = self.target.clone();
        canvas(move |bounds, _, _| target.set(Some((tab, bounds))), |_, _, _, _| {}).absolute().inset_0()
    }

    /// Put behind the tabs. Several bars can share it, each draws the part inside its own bounds.
    pub fn layer(&self, radius: Pixels) -> impl IntoElement + use<> {
        let this = self.clone();
        canvas(|_, _, _| {}, move |bar, _, window, cx| {
            let Some((tab, target)) = this.target.get() else { return };
            let now = Instant::now();
            let mut slide = this.slide.get().unwrap_or(Slide { tab, from: target, drawn: target, start: now });
            if slide.tab != tab {
                slide = Slide { tab, from: slide.drawn, drawn: slide.drawn, start: now };
            }
            let t = if slide.from == target { 1. } else { progress(slide.start, SWAP, cx.reduce_motion()) };
            if t < 1. {
                window.request_animation_frame();
            } else {
                // A resized window moves the tab, not the highlight.
                slide.from = target;
            }
            let t = ease_out(t);
            let between = |from: Pixels, to: Pixels| from + (to - from) * t;
            slide.drawn = Bounds {
                origin: point(between(slide.from.origin.x, target.origin.x), between(slide.from.origin.y, target.origin.y)),
                size: size(between(slide.from.size.width, target.size.width), between(slide.from.size.height, target.size.height)),
            };
            this.slide.set(Some(slide));
            window.with_content_mask(Some(ContentMask { bounds: bar }), |window| {
                window.paint_quad(fill(slide.drawn, cx.theme().primary.opacity(0.24)).corner_radii(radius));
            });
        })
        .absolute()
        .inset_0()
    }
}
