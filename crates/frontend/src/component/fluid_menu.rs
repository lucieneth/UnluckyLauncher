//! A menu that grows out of the button that opened it, as one continuous outline.
//!
//! A tab wraps the trigger and flows through inverted corners into the panel. Several triggers can
//! share one menu: switching between them slides the tab across and resizes the panel, with the old
//! content fading out first and the new one fading in once the shape has nearly arrived.
//!
//! The outline is painted twice: once behind the trigger, clipped to it, and once above the whole
//! window, clipped to the rest. Both use the same path, so the seam is invisible and the trigger's
//! icon does not have to be drawn a second time.

use crate::deck::pad;
use crate::deck::pad::OnPress;
use std::{cell::RefCell, collections::HashMap, rc::{Rc, Weak}, time::Instant};

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Icon, IconName, h_flex, v_flex};

const TAB_RADIUS: f32 = 9.;
const NECK_RADIUS: f32 = 12.;
const PANEL_RADIUS: f32 = 14.;
/// Room between the trigger and the panel, where the inverted corners live.
const NECK: f32 = 8.;
const WINDOW_MARGIN: f32 = 12.;
/// Quarter circle approximated by a cubic curve.
const KAPPA: f32 = 0.5523;

#[derive(Clone, Copy, Default, Debug)]
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    fn at(x: f32) -> Self {
        Self { x, v: 0. }
    }

    fn step(&mut self, target: f32, frequency: f32, dt: f32) {
        // Slightly under-damped, so the outline settles like a liquid instead of stopping dead.
        const DAMPING: f32 = 0.86;
        let steps = (dt * 240.).ceil().max(1.);
        let h = dt / steps;
        for _ in 0..steps as usize {
            self.v += (frequency * frequency * (target - self.x) - 2. * DAMPING * frequency * self.v) * h;
            self.x += self.v * h;
        }
        if (self.x - target).abs() < 0.15 && self.v.abs() < 4. {
            *self = Self::at(target);
        }
    }

    fn resting_at(&self, target: f32) -> bool {
        self.x == target && self.v == 0.
    }
}

/// Where the panel sits relative to its trigger.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Align {
    /// Left edges line up.
    Start,
    /// Right edges line up.
    End,
    /// Against the right edge of the window, wherever the trigger is.
    WindowEnd,
}

#[derive(Clone, Copy)]
pub(crate) struct Placement {
    align: Align,
    width: Option<Pixels>,
    max_height: Pixels,
    outset: Pixels,
    upwards: bool,
    priority: usize,
}

impl Placement {
    pub fn new(align: Align) -> Self {
        Self { align, width: None, max_height: px(f32::MAX), outset: px(3.), upwards: false, priority: 2 }
    }

    /// Fixed width; without it the panel is as wide as its content.
    pub fn width(mut self, width: impl Into<Pixels>) -> Self {
        self.width = Some(width.into());
        self
    }

    pub fn max_height(mut self, height: impl Into<Pixels>) -> Self {
        self.max_height = height.into();
        self
    }

    /// How far the tab reaches around the trigger.
    pub fn outset(mut self, outset: impl Into<Pixels>) -> Self {
        self.outset = outset.into();
        self
    }

    /// Prefer opening above the trigger.
    pub fn upwards(mut self) -> Self {
        self.upwards = true;
        self
    }

    /// Menus that can open from inside another menu or a dialog have to be painted above it. Dialogs start at 10.
    pub fn nested(mut self) -> Self {
        self.priority = 100;
        self
    }
}

/// The outline of one frame. `Y` runs from the trigger's outer edge towards the panel, so the same
/// shape serves menus opening down and up.
#[derive(Clone, Copy, Debug)]
struct Shape {
    tab: (f32, f32),
    panel: (f32, f32),
    origin: f32,
    direction: f32,
    /// Y of the panel's near edge.
    neck: f32,
    /// Y of the panel's far edge.
    depth: f32,
    /// Window coordinate where the two painted halves meet.
    seam: f32,
    alpha: f32,
}

impl Shape {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(self.origin + self.direction * y))
    }

    /// The panel grows sideways only once it has some height, so it bulges out of the tab instead
    /// of appearing as a flat line.
    fn sides(&self) -> (f32, f32) {
        let open = ((self.depth - self.neck) / 28.).clamp(0., 1.);
        let open = open * open * (3. - 2. * open);
        (self.tab.0 - (self.tab.0 - self.panel.0).max(0.) * open, self.tab.1 + (self.panel.1 - self.tab.1).max(0.) * open)
    }

    fn path(&self, mut path: PathBuilder) -> Option<Path<Pixels>> {
        let (tab_l, tab_r) = self.tab;
        let (left, right) = self.sides();
        let shelf = (self.depth - self.neck).max(0.);
        let tab_radius = TAB_RADIUS.min((tab_r - tab_l) / 2.).min(self.depth / 2.).max(0.);

        // (inverted corner, panel's near corner, panel's far corner)
        let corners = |gap: f32| {
            let inverted = NECK_RADIUS.min(gap * 0.46).min((self.neck - tab_radius).max(0.));
            let near = PANEL_RADIUS.min(gap - inverted).min(shelf / 2.).max(0.);
            let pill = PANEL_RADIUS.min(self.depth / 2.).min((right - left) / 2.).max(0.);
            let full = PANEL_RADIUS.min(shelf - near).max(0.);
            let blend = (gap / 12.).clamp(0., 1.);
            (inverted, near, pill + (full - pill) * blend)
        };
        let (inv_l, near_l, far_l) = corners(tab_l - left);
        let (inv_r, near_r, far_r) = corners(right - tab_r);

        let corner = |path: &mut PathBuilder, from: (f32, f32), at: (f32, f32), to: (f32, f32)| {
            let mix = |a: (f32, f32)| self.at(a.0 + (at.0 - a.0) * KAPPA, a.1 + (at.1 - a.1) * KAPPA);
            path.line_to(self.at(from.0, from.1));
            path.cubic_bezier_to(self.at(to.0, to.1), mix(from), mix(to));
        };

        let (neck, depth) = (self.neck, self.depth);
        path.move_to(self.at(tab_l + tab_radius, 0.));
        corner(&mut path, (tab_r - tab_radius, 0.), (tab_r, 0.), (tab_r, tab_radius));
        if right - tab_r > 0.5 {
            corner(&mut path, (tab_r, neck - inv_r), (tab_r, neck), (tab_r + inv_r, neck));
            corner(&mut path, (right - near_r, neck), (right, neck), (right, neck + near_r));
        }
        corner(&mut path, (right, depth - far_r), (right, depth), (right - far_r, depth));
        corner(&mut path, (left + far_l, depth), (left, depth), (left, depth - far_l));
        if tab_l - left > 0.5 {
            corner(&mut path, (left, neck + near_l), (left, neck), (left + near_l, neck));
            corner(&mut path, (tab_l - inv_l, neck), (tab_l, neck), (tab_l, neck - inv_l));
        }
        corner(&mut path, (tab_l, tab_radius), (tab_l, 0.), (tab_l + tab_radius, 0.));
        path.close();
        path.build().ok()
    }

    fn panel_bounds(&self) -> Bounds<Pixels> {
        let (left, right) = self.sides();
        let (a, b) = (self.at(left, self.neck), self.at(right, self.depth.max(self.neck)));
        Bounds::from_corners(point(a.x, a.y.min(b.y)), point(b.x, a.y.max(b.y)))
    }

    /// The part of the window on the trigger's side of the seam, or on the panel's side.
    fn half(&self, trigger_side: bool, viewport: Size<Pixels>) -> ContentMask<Pixels> {
        let above = trigger_side == (self.direction > 0.);
        let (top, bottom) = if above { (px(0.), px(self.seam)) } else { (px(self.seam), viewport.height) };
        ContentMask { bounds: Bounds::from_corners(point(px(0.), top), point(viewport.width, bottom)) }
    }

    fn paint(&self, trigger_side: bool, window: &mut Window, cx: &mut App) {
        let theme = cx.theme();
        let fill = theme.popover.opacity(self.alpha);
        let line = theme.popover.blend(theme.foreground.opacity(0.16)).opacity(self.alpha);
        let viewport = window.viewport_size();
        window.with_content_mask(Some(self.half(trigger_side, viewport)), |window| {
            if !trigger_side {
                let bounds = self.panel_bounds();
                let strength = self.alpha * ((self.depth - self.neck) / 60.).clamp(0., 1.);
                window.paint_drop_shadows(bounds, Corners::all(px(PANEL_RADIUS)), &[
                    BoxShadow {
                        color: black().opacity(0.42 * strength),
                        offset: point(px(0.), px(14.)),
                        blur_radius: px(36.),
                        spread_radius: px(-6.),
                        inset: false,
                    },
                    BoxShadow {
                        color: black().opacity(0.25 * strength),
                        offset: point(px(0.), px(3.)),
                        blur_radius: px(8.),
                        spread_radius: px(0.),
                        inset: false,
                    },
                ]);
            }
            if let Some(path) = self.path(PathBuilder::fill()) {
                window.paint_path(path, fill);
            }
            if let Some(path) = self.path(PathBuilder::stroke(px(1.))) {
                window.paint_path(path, line);
            }
        });
    }
}

#[derive(Default)]
struct State {
    open: Option<usize>,
    /// Trigger the shape belongs to; stays set while closing.
    anchor: usize,
    /// Whose content is in the panel, lags behind `open` while the old content fades out.
    shown: usize,
    visible: bool,
    triggers: HashMap<usize, Bounds<Pixels>>,
    tab_l: Spring,
    tab_r: Spring,
    panel_l: Spring,
    panel_r: Spring,
    depth: Spring,
    depth_target: f32,
    alpha: f32,
    content_alpha: f32,
    revealed: bool,
    up: bool,
    last_step: Option<Instant>,
    last_trigger: Option<(usize, Bounds<Pixels>)>,
    shape: Option<Shape>,
    /// Submenu whose rows are in the panel, 0 is the menu itself.
    page: usize,
    focus_before: Option<FocusHandle>,
}

struct Step {
    /// Final place of the content, independent of how far the shape got.
    origin: Point<Pixels>,
    content_alpha: f32,
    moving: bool,
}

impl State {
    fn step(
        &mut self, content: Size<Pixels>, viewport: Size<Pixels>, placement: &Placement,
        scale: f32, now: Instant, reduced: bool,
    ) -> Option<Step> {
        let trigger = *self.triggers.get(&self.anchor)?;
        let outset = f32::from(placement.outset);
        let tab = (f32::from(trigger.left()) - outset, f32::from(trigger.right()) + outset);
        let height = f32::from(trigger.size.height);
        let pill = height + 2. * outset;
        let neck = height + outset + NECK;

        if !self.visible {
            let needed = f32::from(content.height) + NECK + WINDOW_MARGIN;
            let above = f32::from(trigger.top());
            let below = f32::from(viewport.height - trigger.bottom());
            self.up = if placement.upwards { above >= needed || above > below } else { below < needed && above > below };
            self.visible = true;
            (self.tab_l, self.tab_r) = (Spring::at(tab.0), Spring::at(tab.1));
            (self.panel_l, self.panel_r) = (self.tab_l, self.tab_r);
            self.depth = Spring::at(pill);
            (self.alpha, self.content_alpha, self.revealed) = (0., 0., false);
            self.last_step = Some(now);
            self.last_trigger = None;
        }
        // Stick to a trigger that moved by itself (scrolling, resizing) instead of chasing it.
        if let Some((key, before)) = self.last_trigger && key == self.anchor {
            let dx = f32::from(trigger.left() - before.left());
            for spring in [&mut self.tab_l, &mut self.tab_r, &mut self.panel_l, &mut self.panel_r] {
                spring.x += dx;
            }
        }
        self.last_trigger = Some((self.anchor, trigger));

        let dt = self.last_step.replace(now).map_or(0., |last| (now - last).as_secs_f32()).min(0.05);

        let width = f32::from(content.width).max(tab.1 - tab.0);
        let right_limit = f32::from(viewport.width) - WINDOW_MARGIN;
        let left = match placement.align {
            Align::Start => tab.0,
            Align::End => tab.1 - width,
            Align::WindowEnd => right_limit - width,
        };
        let left = left.min(right_limit - width).max(WINDOW_MARGIN).min(tab.0);

        if self.open == Some(self.shown) {
            self.depth_target = neck + f32::from(content.height);
        }
        let (panel, depth_target) = match self.open {
            Some(_) => ((left, left + width), self.depth_target),
            None => (tab, pill),
        };

        // Sideways leads, height follows; that is what makes the shape look poured.
        let targets = [
            (&mut self.tab_l, tab.0, 24.), (&mut self.tab_r, tab.1, 24.),
            (&mut self.panel_l, panel.0, 25.), (&mut self.panel_r, panel.1, 25.),
            (&mut self.depth, depth_target, 21.),
        ];
        let mut moving = false;
        for (spring, target, frequency) in targets {
            if reduced { *spring = Spring::at(target) } else { spring.step(target, frequency, dt) }
            moving |= !spring.resting_at(target);
        }

        let arrived = (self.depth.x - depth_target).abs() < (depth_target * 0.3).max(24.)
            && (self.tab_l.x - tab.0).abs() < 24.;
        let mut switched = false;
        if self.open == Some(self.shown) {
            self.revealed |= arrived;
            if self.revealed {
                self.content_alpha = if reduced { 1. } else { (self.content_alpha + dt / 0.16).min(1.) };
            }
        } else {
            self.revealed = false;
            self.content_alpha = if reduced { 0. } else { (self.content_alpha - dt / 0.09).max(0.) };
            if let Some(open) = self.open && self.content_alpha == 0. {
                self.shown = open;
                switched = true;
            }
        }

        if self.open.is_some() {
            self.alpha = if reduced { 1. } else { (self.alpha + dt / 0.08).min(1.) };
        } else if reduced || self.depth.x < pill + 14. {
            self.alpha = if reduced { 0. } else { (self.alpha - dt / 0.1).max(0.) };
            if self.alpha == 0. {
                self.visible = false;
                self.shape = None;
                self.last_step = None;
                return None;
            }
        }
        moving |= switched || self.alpha < 1. || self.open.is_none()
            || (self.content_alpha < 1. && self.open.is_some());

        let snap = |y: f32| (y * scale).round() / scale;
        let direction = if self.up { -1. } else { 1. };
        let origin = if self.up { f32::from(trigger.bottom()) + outset } else { f32::from(trigger.top()) - outset };
        self.shape = Some(Shape {
            tab: (self.tab_l.x, self.tab_r.x),
            panel: (self.panel_l.x, self.panel_r.x),
            origin,
            direction,
            neck,
            depth: self.depth.x.max(TAB_RADIUS),
            seam: snap(f32::from(if self.up { trigger.top() } else { trigger.bottom() })),
            alpha: self.alpha,
        });
        let near = snap(origin + direction * neck);
        let top = if self.up { near - f32::from(content.height) } else { near };
        Some(Step { origin: point(px(snap(left)), px(top)), content_alpha: self.content_alpha, moving })
    }
}

thread_local! {
    /// Every menu that was opened, newest last, so Esc closes the one on top.
    static OPENED: RefCell<Vec<(WindowId, Weak<RefCell<State>>)>> = const { RefCell::new(Vec::new()) };
}

/// Whether a menu is open in this window.
pub(crate) fn any_open(window: &Window) -> bool {
    let id = window.window_handle().window_id();
    OPENED.with_borrow(|opened| {
        opened.iter().any(|(window, state)| *window == id && state.upgrade().is_some_and(|state| state.borrow().open.is_some()))
    })
}

/// Closes the most recently opened menu of this window. Returns whether there was one.
pub(crate) fn dismiss_top(window: &mut Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    let top = OPENED.with_borrow_mut(|opened| {
        opened.retain(|(_, state)| state.upgrade().is_some_and(|state| state.borrow().open.is_some()));
        opened.iter().rev().find(|(window, _)| *window == id).and_then(|(_, state)| state.upgrade())
    });
    let Some(state) = top else { return false };
    FluidMenu(state).close(window, cx);
    true
}

/// Handle to one menu. Cheap to clone into listeners.
#[derive(Clone, Default)]
pub(crate) struct FluidMenu(Rc<RefCell<State>>);

impl FluidMenu {
    /// A menu whose state lives as long as the element with this id is on screen.
    pub fn keyed(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        window.use_keyed_state(id, cx, |_, _| Self::default()).read(cx).clone()
    }

    pub fn is_open(&self) -> bool {
        self.0.borrow().open.is_some()
    }

    /// The submenu to show. Every opening starts at 0.
    pub fn page(&self) -> usize {
        self.0.borrow().page
    }

    /// Width of a trigger in the last frame.
    pub fn trigger_width(&self, key: usize) -> Pixels {
        self.0.borrow().triggers.get(&key).map_or(px(0.), |bounds| bounds.size.width)
    }

    pub fn is_showing(&self, key: usize) -> bool {
        self.0.borrow().open == Some(key)
    }

    pub fn open(&self, key: usize, window: &mut Window, cx: &mut App) {
        {
            let mut state = self.0.borrow_mut();
            if state.open == Some(key) {
                return;
            }
            if state.open.is_none() {
                state.page = 0;
                state.focus_before = window.focused(cx);
            }
            if !state.visible {
                state.shown = key;
            }
            state.open = Some(key);
            state.anchor = key;
        }
        let id = window.window_handle().window_id();
        OPENED.with_borrow_mut(|opened| {
            opened.retain(|(_, state)| state.upgrade().is_some_and(|state| !Rc::ptr_eq(&state, &self.0)));
            opened.push((id, Rc::downgrade(&self.0)));
        });
        window.refresh();
    }

    pub fn close(&self, window: &mut Window, cx: &mut App) {
        let mut state = self.0.borrow_mut();
        if state.open.take().is_none() {
            return;
        }
        let before = state.focus_before.take();
        drop(state);
        if let Some(before) = before && window.focused(cx).as_ref() != Some(&before) {
            before.focus(window, cx);
        }
        window.refresh();
    }

    pub fn toggle(&self, key: usize, window: &mut Window, cx: &mut App) {
        if self.is_showing(key) { self.close(window, cx) } else { self.open(key, window, cx) }
    }

    pub fn on_click(&self) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let menu = self.clone();
        move |_, window, cx| menu.toggle(0, window, cx)
    }

    /// Remembers where the trigger is. Every trigger needs this around it.
    pub fn trigger(&self, key: usize, child: impl IntoElement) -> Div {
        let state = self.0.clone();
        div().relative().child(child).child(
            canvas(move |bounds, _, _| { state.borrow_mut().triggers.insert(key, bounds); }, |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
    }

    /// The outline behind the triggers. Goes before them in the same container.
    pub fn tab(&self) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(|_, _, _| {}, move |_, _, window, cx| {
            let shape = state.borrow().shape;
            if let Some(shape) = shape {
                shape.paint(true, window, cx);
            }
        }).absolute().inset_0()
    }

    /// The panel. `content` gets the key of the trigger whose content should be shown.
    pub fn layer(
        &self, placement: Placement, window: &mut Window, cx: &mut App,
        content: impl FnOnce(usize, &mut Window, &mut App) -> AnyElement,
    ) -> Option<Deferred> {
        let shown = {
            let state = self.0.borrow();
            (state.visible || state.open.is_some()).then_some(state.shown)
        }?;
        let content = content(shown, window, cx);
        Some(deferred(Layer { state: self.clone(), placement, shown, content: Some(content) })
            .with_priority(placement.priority))
    }
}

struct Layer {
    state: FluidMenu,
    placement: Placement,
    shown: usize,
    content: Option<AnyElement>,
}

struct Prepared {
    content: AnyElement,
    backdrop: Hitbox,
    clip: ContentMask<Pixels>,
}

impl IntoElement for Layer {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Layer {
    type RequestLayoutState = ();
    type PrepaintState = Option<Prepared>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style { position: Position::Absolute, ..Default::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (),
        window: &mut Window, cx: &mut App,
    ) -> Option<Prepared> {
        let viewport = window.viewport_size();
        let content = self.content.take()?;
        let (alpha, room) = {
            let state = self.state.0.borrow();
            let trigger = state.triggers.get(&state.anchor)?;
            let (above, below) = (trigger.top(), viewport.height - trigger.bottom());
            let room = if state.visible {
                if state.up { above } else { below }
            } else {
                above.max(below)
            };
            (state.content_alpha, room - self.placement.outset - px(NECK + WINDOW_MARGIN))
        };
        let widest = viewport.width - px(2. * WINDOW_MARGIN);
        // One frame old, which nobody can see; the element has to exist before the shape can move.
        let mut content = div()
            .id(("fluid-content", self.shown))
            .opacity(alpha)
            .max_w(widest)
            .max_h(room.min(self.placement.max_height).max(px(80.)))
            .overflow_y_scroll()
            .text_color(cx.theme().popover_foreground)
            .when_some(self.placement.width, |this, width| this.w(width.min(widest)))
            .child(content)
            .into_any_element();
        let size = content.layout_as_root(AvailableSpace::min_size().map(|_| AvailableSpace::MaxContent), window, cx);

        let step = self.state.0.borrow_mut().step(
            size, viewport, &self.placement, window.scale_factor(), Instant::now(), cx.reduce_motion(),
        );
        let Some(step) = step else {
            // Fully closed: one more frame drops the layer.
            window.request_animation_frame();
            return None;
        };
        if step.moving || step.content_alpha != alpha {
            window.request_animation_frame();
        }

        let panel = self.state.0.borrow().shape?.panel_bounds();
        let everything = Bounds { origin: Point::default(), size: viewport };
        let backdrop = window.insert_hitbox(everything, HitboxBehavior::Normal);
        window.insert_hitbox(panel, HitboxBehavior::BlockMouse);
        let clip = ContentMask { bounds: panel };
        pad::draw_menu(self.state.is_open(), window, |window| {
            window.with_content_mask(Some(clip), |window| content.prepaint_at(step.origin, window, cx));
        });
        Some(Prepared { content, backdrop, clip })
    }

    fn paint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (),
        prepared: &mut Option<Prepared>, window: &mut Window, cx: &mut App,
    ) {
        let Some(Prepared { content, backdrop, clip }) = prepared else { return };
        let shape = self.state.0.borrow().shape;
        let Some(shape) = shape else { return };
        shape.paint(false, window, cx);
        window.with_content_mask(Some(*clip), |window| content.paint(window, cx));

        let (menu, backdrop) = (self.state.clone(), backdrop.id);
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            // Not hovered means something lies over the page here: this panel or a menu opened from it.
            if phase != DispatchPhase::Capture || !backdrop.is_hovered(window) {
                return;
            }
            // A press on a trigger is handled by its own click.
            if menu.0.borrow().triggers.values().any(|bounds| bounds.contains(&event.position)) {
                return;
            }
            menu.close(window, cx);
        });
    }
}

/// One button with one menu.
#[derive(IntoElement)]
pub(crate) struct FluidPopover {
    id: ElementId,
    placement: Placement,
    trigger: Box<dyn FnOnce(&FluidMenu, &mut Window, &mut App) -> AnyElement>,
    content: Box<dyn FnOnce(&FluidMenu, &mut Window, &mut App) -> AnyElement>,
}

impl FluidPopover {
    /// `trigger` has to open the menu itself, usually with [`FluidMenu::on_click`].
    pub fn new<T: IntoElement, C: IntoElement>(
        id: impl Into<ElementId>, placement: Placement,
        trigger: impl FnOnce(&FluidMenu, &mut Window, &mut App) -> T + 'static,
        content: impl FnOnce(&FluidMenu, &mut Window, &mut App) -> C + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            placement,
            trigger: Box::new(|menu, window, cx| trigger(menu, window, cx).into_any_element()),
            content: Box::new(|menu, window, cx| content(menu, window, cx).into_any_element()),
        }
    }
}

impl RenderOnce for FluidPopover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let menu = FluidMenu::keyed(self.id, window, cx);
        let trigger = (self.trigger)(&menu, window, cx);
        let content = self.content;
        let layer = menu.layer(self.placement, window, cx, |_, window, cx| content(&menu, window, cx));
        div().relative().flex_none().child(menu.tab()).child(menu.trigger(0, trigger)).children(layer)
    }
}

/// A row of a plain menu.
pub(crate) struct MenuRow {
    label: SharedString,
    checked: Option<bool>,
    /// Shows another page of the same menu instead of closing it.
    leads_to: Option<usize>,
    on_click: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
}

impl MenuRow {
    pub fn new(
        label: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { label: label.into(), checked: None, leads_to: None, on_click: Rc::new(on_click) }
    }

    /// Opens a submenu, or goes back with page 0. See [`FluidMenu::page`].
    pub fn submenu(label: impl Into<SharedString>, page: usize) -> Self {
        Self { leads_to: Some(page), ..Self::new(label, |_, _, _| {}) }
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }
}

/// Plain menu content: rows that close the menu and then act.
pub(crate) fn menu_rows(menu: &FluidMenu, rows: Vec<MenuRow>, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().p_1p5().gap_0p5().min_w(px(190.)).children(rows.into_iter().enumerate().map(|(index, row)| {
        let menu = menu.clone();
        h_flex()
            .id(("menu-row", index))
            .px_2p5()
            .py_1p5()
            .gap_6()
            .justify_between()
            .rounded(px(PANEL_RADIUS - 6.))
            .text_sm()
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|this| this.bg(theme.accent).text_color(theme.accent_foreground))
            .when(row.checked == Some(true), |this| this.text_color(theme.primary))
            .map(|this| match row.leads_to {
                Some(0) => this.child(h_flex().gap_2().child(Icon::new(IconName::ChevronLeft).size_4()).child(row.label)),
                Some(_) => this.child(row.label).child(Icon::new(IconName::ChevronRight).size_4()),
                None => this.child(row.label),
            })
            .children(row.checked.map(|checked| {
                div().size_4().when(checked, |this| this.child(Icon::new(IconName::Check).size_4()))
            }))
            .on_press(move |event, window, cx| {
                if let Some(page) = row.leads_to {
                    menu.0.borrow_mut().page = page;
                    window.refresh();
                    return;
                }
                menu.close(window, cx);
                (row.on_click)(event, window, cx);
            })
    }))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use core::prelude::v1::test;

    use super::*;

    fn run(state: &mut State, content: Size<Pixels>, now: &mut Instant, frames: usize) -> bool {
        let placement = Placement::new(Align::WindowEnd);
        let mut moving = true;
        for _ in 0..frames {
            *now += Duration::from_millis(8);
            match state.step(content, size(px(1000.), px(700.)), &placement, 1., *now, false) {
                Some(step) => moving = step.moving,
                None => return false,
            }
            let shape = state.shape.unwrap();
            assert!(shape.path(PathBuilder::fill()).is_some(), "{shape:?}");
            assert!(shape.path(PathBuilder::stroke(px(1.))).is_some(), "{shape:?}");
        }
        moving
    }

    #[test]
    fn opens_switches_and_closes() {
        let mut state = State { open: Some(1), anchor: 1, shown: 1, ..Default::default() };
        let button = |x: f32| Bounds::new(point(px(x), px(14.)), size(px(28.), px(28.)));
        state.triggers.insert(0, button(800.));
        state.triggers.insert(1, button(840.));
        let mut now = Instant::now();

        assert!(!run(&mut state, size(px(560.), px(500.)), &mut now, 200), "still moving after 1.6 s");
        let shape = state.shape.unwrap();
        assert_eq!(shape.panel, (428., 988.));
        assert_eq!(shape.tab, (837., 871.));
        assert_eq!(state.content_alpha, 1.);

        // The new content must not appear before the old one is gone.
        (state.open, state.anchor) = (Some(0), 0);
        run(&mut state, size(px(560.), px(500.)), &mut now, 2);
        assert_eq!(state.shown, 1);
        assert!(!run(&mut state, size(px(560.), px(180.)), &mut now, 200));
        assert_eq!(state.shown, 0);
        assert_eq!(state.shape.unwrap().tab, (797., 831.));
        assert!(state.shape.unwrap().depth < 240.);

        state.open = None;
        run(&mut state, size(px(560.), px(180.)), &mut now, 200);
        assert!(!state.visible && state.shape.is_none());
    }

    #[test]
    fn opens_upwards_without_room_below() {
        let mut state = State { open: Some(0), ..Default::default() };
        state.triggers.insert(0, Bounds::new(point(px(10.), px(640.)), size(px(180.), px(40.))));
        run(&mut state, size(px(260.), px(300.)), &mut Instant::now(), 200);
        let panel = state.shape.unwrap().panel_bounds();
        assert!(state.up);
        assert!(panel.bottom() < px(640.) && panel.size.height == px(300.), "{panel:?}");
    }
}
