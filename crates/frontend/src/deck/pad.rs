//! Moving through a page with a controller.
//!
//! Everything that can be pressed notes where it is on the screen while it is drawn. A direction then
//! picks the nearest of those places, and A clicks in the middle of it, so that pages don't have to know
//! about controllers. Nothing is noted outside Deck mode.

use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, slider::{SliderEvent, SliderState, SliderValue}};

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether Deck mode is on, for elements that are built without access to the settings.
pub(crate) fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub(super) fn set_active(active: bool) {
    ACTIVE.store(active, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub fn is_vertical(self) -> bool {
        matches!(self, Direction::Up | Direction::Down)
    }
}

type Rect = Bounds<Pixels>;

/// What a place is for, apart from being pressed.
#[derive(Debug, Clone, Default)]
pub enum Kind {
    #[default]
    Press,
    /// One of the tabs in the bar of this name
    Tab { bar: &'static str, selected: bool },
    Search,
    /// Left and right change its value
    Slider(WeakEntity<SliderState>),
}

/// What the page has buttons of their own for
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Offers {
    pub press: bool,
    pub tabs: bool,
    pub search: bool,
}

#[derive(Debug, Clone)]
struct Place {
    id: GlobalElementId,
    kind: Kind,
    bounds: Rect,
    /// The part that isn't scrolled away
    visible: Rect,
}

impl Place {
    fn is_visible(&self) -> bool {
        self.visible.size.width > px(4.) && self.visible.size.height > px(4.)
    }

    /// Up to a rounding error
    fn is_whole(&self) -> bool {
        self.visible.size.width + px(2.) >= self.bounds.size.width && self.visible.size.height + px(2.) >= self.bounds.size.height
    }
}

#[derive(Default)]
struct Places {
    window: Option<WindowId>,
    all: Vec<Place>,
    /// Where the controller is
    focus: Option<(GlobalElementId, Rect)>,
    /// Where it was before it opened something, to go back there
    trail: Vec<(GlobalElementId, Rect)>,
    /// Where on the screen the focused element was before the right stick scrolled it away
    left_at: Option<Point<Pixels>>,
    /// Of the frame before
    offers: Offers,
}

thread_local! {
    static PLACES: RefCell<Places> = RefCell::default();
    static CLICKING: Cell<bool> = const { Cell::new(false) };
    static CLOSING: Cell<bool> = const { Cell::new(false) };
}

/// Elements in a list can share an id, then the one that is closest to where it was is meant.
fn find<'a>(all: &'a [Place], id: &GlobalElementId, last: &Rect) -> Option<&'a Place> {
    let distance = |place: &Place| {
        let offset = place.bounds.center() - last.center();
        (offset.x.abs() + offset.y.abs()).as_f32()
    };
    all.iter().filter(|place| place.id == *id).min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

/// [`find`] on a page that was closed since. It is a new view or has a new number then, with the same elements inside.
fn find_again<'a>(all: &'a [Place], id: &GlobalElementId, last: &Rect) -> Option<&'a Place> {
    find(all, id, last).or_else(|| {
        let inside = inside_view(id);
        let again = all.iter().find(|place| place.id.len() == id.len() && inside_view(&place.id) == inside)?;
        find(all, &again.id, last)
    })
}

fn inside_view(path: &[ElementId]) -> &[ElementId] {
    let view = path.iter().rposition(|id| match id {
        ElementId::View(_) => true,
        ElementId::NamedInteger(name, _) => name == "page",
        _ => false,
    });
    &path[view.map_or(0, |view| view + 1)..]
}

impl Places {
    fn focus_on(&mut self, place: &Place) {
        self.focus = Some((place.id.clone(), place.bounds));
        self.left_at = None;
    }

    /// After the page was scrolled under it, the controller goes on from what is there now.
    fn catch_up(&mut self) -> Option<Place> {
        let at = self.left_at.take()?;
        if self.focused().is_some_and(|place| place.is_visible()) {
            return None;
        }
        let distance = |place: &Place| {
            let offset = place.visible.center() - at;
            (offset.x.abs() + offset.y.abs()).as_f32()
        };
        let place = self.all.iter().filter(|place| place.is_visible()).min_by(|a, b| distance(a).total_cmp(&distance(b)))?.clone();
        self.focus_on(&place);
        Some(place)
    }

    fn offers(&self) -> Offers {
        Offers {
            press: !self.all.is_empty(),
            tabs: self.all.iter().any(|place| matches!(place.kind, Kind::Tab { .. })),
            search: self.all.iter().any(|place| matches!(place.kind, Kind::Search)),
        }
    }

    /// The tab next to the open one, in the first bar on the page. It goes around at the ends.
    fn next_tab(&self, by: isize) -> Option<&Place> {
        let first = self.all.iter().find_map(|place| match place.kind { Kind::Tab { bar, .. } => Some(bar), _ => None })?;
        let tabs: Vec<(&Place, bool)> = self.all.iter().filter_map(|place| match place.kind {
            Kind::Tab { bar, selected } if bar == first => Some((place, selected)),
            _ => None,
        }).collect();
        let open = tabs.iter().position(|(_, selected)| *selected)? as isize;
        let next = (open + by).rem_euclid(tabs.len() as isize);
        (next != open).then(|| tabs[next as usize].0)
    }

    fn focused(&mut self) -> Option<Place> {
        let (id, last) = self.focus.as_mut()?;
        let place = find(&self.all, id, last)?.clone();
        *last = place.bounds;
        Some(place)
    }

    /// Goes back to where the focused element, if it is gone, was opened from.
    fn return_on_trail(&mut self) -> bool {
        if self.focused().is_some() {
            return true;
        }
        let found = self.trail.iter().enumerate().rev()
            .find_map(|(index, (id, last))| find_again(&self.all, id, last).map(|place| (index, place.id.clone(), place.bounds)));
        let Some((index, id, bounds)) = found else { return false };
        self.trail.truncate(index);
        self.focus = Some((id, bounds));
        true
    }

    fn remember(&mut self, id: GlobalElementId, bounds: Rect) {
        const STEPS: usize = 8;
        if self.trail.last().is_none_or(|(last, _)| *last != id) {
            self.trail.push((id, bounds));
        }
        let extra = self.trail.len().saturating_sub(STEPS);
        self.trail.drain(..extra);
    }

    /// Something to be at when the focused element is gone: where it came from, or the start.
    fn settle(&mut self) {
        if self.return_on_trail() {
            return;
        }
        // It is there again once the menu over it closes
        if let Some((id, bounds)) = self.focus.take() {
            self.remember(id, bounds);
        }
        let first = first(&self.all).map(|place| (place.id.clone(), place.bounds));
        self.focus = first;
        self.left_at = None;
    }
}

/// The first place in reading order. The title bar comes last.
fn first(all: &[Place]) -> Option<&Place> {
    const TITLE_BAR: Pixels = px(57.);
    all.iter().filter(|place| place.is_visible()).min_by(|a, b| {
        let key = |place: &Place| {
            let top = place.bounds.top().as_f32();
            (place.bounds.bottom() <= TITLE_BAR, (top / 12.).round() as i32, place.bounds.left().as_f32() as i32)
        };
        key(a).cmp(&key(b))
    })
}

/// The one of `candidates` to go to from `from`: near in that direction, and rather in line than closer.
fn nearest(from: &Rect, candidates: impl Iterator<Item = (usize, Rect)>, direction: Direction) -> Option<usize> {
    /// How much worse it is to be off to the side than far
    const SIDEWAYS: f32 = 3.;
    const OVERLAP: f32 = 4.;

    // (near edge, far edge) along the direction, growing the way it points, and the same across it
    let along = |rect: &Rect| {
        let (top, bottom) = (rect.top().as_f32(), rect.bottom().as_f32());
        let (left, right) = (rect.left().as_f32(), rect.right().as_f32());
        match direction {
            Direction::Up => ((-bottom, -top), (left, right)),
            Direction::Down => ((top, bottom), (left, right)),
            Direction::Left => ((-right, -left), (top, bottom)),
            Direction::Right => ((left, right), (top, bottom)),
        }
    };
    let middle = |(start, end): (f32, f32)| (start + end) / 2.;
    let inside = |inner: &Rect, outer: &Rect| {
        inner.left() >= outer.left() && inner.right() <= outer.right() && inner.top() >= outer.top() && inner.bottom() <= outer.bottom()
    };

    let (from_along, from_across) = along(from);
    candidates
        .filter(|(_, rect)| rect != from)
        .filter_map(|(index, rect)| {
            let (to_along, to_across) = along(&rect);
            // A button in a card is reached from the card and the other way around
            let nested = inside(&rect, from) || inside(from, &rect);
            let distance = if nested {
                middle(to_along) - middle(from_along)
            } else if to_along.0 >= from_along.1 - OVERLAP {
                (to_along.0 - from_along.1).max(0.) + 1.
            } else {
                return None;
            };
            if distance <= 0.5 {
                return None;
            }
            let aside = (to_across.0 - from_across.1).max(from_across.0 - to_across.1).max(0.);
            let off_center = (middle(to_across) - middle(from_across)).abs();
            Some((index, distance + SIDEWAYS * aside + 0.1 * off_center))
        })
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(index, _)| index)
}

/// Starts over, when the main window is drawn anew.
pub(crate) fn clear(window: &Window) {
    if ACTIVE.load(Ordering::Relaxed) {
        PLACES.with_borrow_mut(|places| {
            places.window = Some(window.window_handle().window_id());
            places.all.clear();
        });
    }
}

fn note(id: &GlobalElementId, kind: &Kind, bounds: Rect, window: &Window) {
    if !ACTIVE.load(Ordering::Relaxed) || CLOSING.get() || bounds.size.width < px(4.) || bounds.size.height < px(4.) {
        return;
    }
    let visible = bounds.intersect(&window.content_mask().bounds);
    PLACES.with_borrow_mut(|places| {
        if places.window == Some(window.window_handle().window_id()) {
            places.all.push(Place { id: id.clone(), kind: kind.clone(), bounds, visible });
        }
    });
}

/// What was drawn before lies under a menu or a dialog and can't be reached.
pub(crate) fn cover(window: &Window) {
    PLACES.with_borrow_mut(|places| {
        if places.window == Some(window.window_handle().window_id()) {
            places.all.clear();
        }
    });
}

/// Draws a menu. While it closes, what is in it can't be reached any more.
pub(crate) fn draw_menu(open: bool, window: &mut Window, draw: impl FnOnce(&mut Window)) {
    if open {
        cover(window);
    }
    let closing = CLOSING.replace(!open);
    draw(window);
    CLOSING.set(closing);
}

/// Put before and after content that fades away. What is between them can't be reached any more.
pub(crate) fn leaving() -> (impl IntoElement, impl IntoElement) {
    let before = std::rc::Rc::new(Cell::new(false));
    let end = before.clone();
    (
        canvas(move |_, _, _| before.set(CLOSING.replace(true)), |_, _, _, _| {}).absolute().size_0(),
        canvas(move |_, _, _| CLOSING.set(end.get()), |_, _, _, _| {}).absolute().size_0(),
    )
}

/// [`cover`] as an element, to put in front of what is on top.
pub(crate) fn covering() -> impl IntoElement {
    canvas(|_, window, _| cover(window), |_, _, _, _| {}).absolute().size_0()
}

pub(crate) fn has_places() -> bool {
    PLACES.with_borrow(|places| !places.all.is_empty())
}

pub(crate) fn has_focus() -> bool {
    PLACES.with_borrow(|places| places.focus.is_some())
}

pub(crate) fn forget() {
    PLACES.with_borrow_mut(|places| {
        places.focus = None;
        places.left_at = None;
        places.trail.clear();
    });
}

/// The controller goes into what is on the screen now.
pub(crate) fn enter() -> bool {
    PLACES.with_borrow_mut(|places| {
        places.settle();
        places.focus.is_some()
    })
}

/// [`enter`] for something that opens by itself, once it is drawn.
pub(crate) fn enter_soon(window: &mut Window, cx: &mut App) {
    window.spawn(cx, async move |cx| {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        _ = cx.update(|window, _| {
            enter();
            window.refresh();
        });
    }).detach();
}

/// Like [`enter`], but only to where the controller was before.
pub(crate) fn return_on_trail() -> bool {
    PLACES.with_borrow_mut(Places::return_on_trail)
}

/// Goes one step. False when there is nothing in that direction.
pub(crate) fn go(direction: Direction, window: &mut Window, cx: &mut App) -> bool {
    if !direction.is_vertical() && let Some(slider) = focused_slider() {
        slide(&slider, direction, window, cx);
        return true;
    }
    let step = PLACES.with_borrow_mut(|places| {
        if let Some(to) = places.catch_up() {
            return Some((to.clone(), to));
        }
        let Some(from) = places.focused() else {
            places.settle();
            return places.focused().map(|to| (to.clone(), to));
        };
        let candidates = places.all.iter().enumerate()
            // Only up and down can bring something in that is scrolled away
            .filter(|(_, place)| place.is_visible() || direction.is_vertical())
            .map(|(index, place)| (index, place.bounds));
        let to = places.all[nearest(&from.bounds, candidates, direction)?].clone();
        places.focus_on(&to);
        Some((from, to))
    });
    let Some((from, to)) = step else { return false };
    scroll_to(&from, &to, window, cx);
    window.refresh();
    true
}

/// How far to scroll so that `to` is on the screen, and where to do it.
fn scroll(from: &Place, to: &Place) -> Option<(Point<Pixels>, Pixels)> {
    /// Leaves room for the ring and hints at what comes next
    const MARGIN: Pixels = px(24.);
    if to.is_whole() {
        return None;
    }
    if to.is_visible() {
        let above = to.visible.top() - to.bounds.top();
        let below = to.bounds.bottom() - to.visible.bottom();
        // Something taller than the view shows its top
        let by = if above >= below { above + MARGIN } else { -(below + MARGIN) };
        return Some((to.visible.center(), by));
    }
    // It takes the place of the one before
    from.is_visible().then(|| (from.visible.center(), from.bounds.center().y - to.bounds.center().y))
}

fn scroll_to(from: &Place, to: &Place, window: &mut Window, cx: &mut App) {
    if let Some((position, by)) = scroll(from, to) {
        wheel(position, by, window, cx);
    }
}

fn wheel(position: Point<Pixels>, by: Pixels, window: &mut Window, cx: &mut App) {
    window.dispatch_event(PlatformInput::ScrollWheel(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), by)),
        ..Default::default()
    }), cx);
}

/// Scrolls on at the end of what is drawn: a long list only draws the rows on the screen.
pub(crate) fn scroll_on(direction: Direction, window: &mut Window, cx: &mut App) {
    const STEP: Pixels = px(160.);
    let position = PLACES.with_borrow_mut(|places| places.focused()).filter(Place::is_visible).map(|place| place.visible.center());
    if let Some(position) = position {
        wheel(position, if direction == Direction::Up { STEP } else { -STEP }, window, cx);
    }
}

/// Scrolls the page with the right stick, which leaves the controller where it is on the screen.
pub(crate) fn scroll_page(direction: Direction, window: &mut Window, cx: &mut App) {
    /// For every repeat of the held stick
    const STEP: Pixels = px(22.);
    let focused = PLACES.with_borrow_mut(|places| {
        let focused = places.focused().filter(Place::is_visible).map(|place| place.visible.center());
        // Not where it is being scrolled to
        places.left_at = places.left_at.or(focused);
        places.left_at
    });
    let screen = window.viewport_size();
    // The column that the controller is in, away from what stays at the top
    let across = focused.map_or((screen.width + px(super::SIDEBAR_WIDTH)) / 2., |focused| focused.x);
    wheel(point(across, screen.height / 2.), if direction == Direction::Up { STEP } else { -STEP }, window, cx);
}

fn focused_slider() -> Option<Entity<SliderState>> {
    match PLACES.with_borrow_mut(|places| places.focused())?.kind {
        Kind::Slider(slider) => slider.upgrade(),
        _ => None,
    }
}

/// One step further, of which there are at most twenty.
fn slide(slider: &Entity<SliderState>, direction: Direction, window: &mut Window, cx: &mut App) {
    slider.update(cx, |slider, cx| {
        let SliderValue::Single(value) = slider.value() else { return };
        let value = slid(value, slider.min_value(), slider.max_value(), slider.step_value(), direction == Direction::Right);
        slider.set_value(value, window, cx);
        // Like dragging it does, so that whoever listens notices
        cx.emit(SliderEvent::Change(value.into()));
        cx.emit(SliderEvent::Release(value.into()));
    });
}

fn slid(value: f32, min: f32, max: f32, step: f32, up: bool) -> f32 {
    let step = step.max(f32::EPSILON);
    let by = ((max - min) / 20. / step).round().max(1.) * step;
    let value = if up { value + by } else { value - by };
    ((value / step).round() * step).clamp(min, max)
}

/// Opens the next tab. False when the page has none.
pub(crate) fn turn_tab(by: isize, window: &mut Window, cx: &mut App) -> bool {
    let tab = PLACES.with_borrow(|places| places.next_tab(by).cloned());
    let found = tab.is_some();
    if let Some(tab) = tab {
        click_at(tab.bounds.center(), window, cx);
    }
    found
}

/// Starts typing in the search field of the page. False when there is none.
pub(crate) fn search(window: &mut Window, cx: &mut App) -> bool {
    let field = PLACES.with_borrow_mut(|places| {
        let field = places.all.iter().find(|place| matches!(place.kind, Kind::Search) && place.is_visible())?.clone();
        places.focus_on(&field);
        Some(field)
    });
    let found = field.is_some();
    if let Some(field) = field {
        click_at(field.visible.center(), window, cx);
    }
    found
}

pub(crate) fn offers() -> Offers {
    PLACES.with_borrow(|places| places.offers)
}

/// Clicks the focused element. False when there is none.
pub(crate) fn click(window: &mut Window, cx: &mut App) -> bool {
    let place = PLACES.with_borrow_mut(|places| {
        let place = places.focused().filter(Place::is_visible)?;
        places.remember(place.id.clone(), place.bounds);
        Some(place)
    });
    let Some(place) = place else { return false };
    // A click would move a slider to where it lands
    if matches!(place.kind, Kind::Slider(_)) {
        return true;
    }
    // A card can have a button in its middle, then the click goes to the left of it
    let position = PLACES.with_borrow(|places| free_spot(&place, &places.all));
    click_at(position, window, cx);
    true
}

fn click_at(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::default(), 1);
    CLICKING.set(true);
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count }), cx);
    CLICKING.set(false);
}

/// A point of the element that no other one inside it covers.
fn free_spot(place: &Place, all: &[Place]) -> Point<Pixels> {
    let area = place.visible;
    let within = |other: &&Place| {
        other.bounds != place.bounds && area.contains(&other.bounds.center())
            && other.bounds.size.width <= place.bounds.size.width && other.bounds.size.height <= place.bounds.size.height
    };
    let inner: Vec<Rect> = all.iter().filter(within).map(|other| other.bounds).collect();
    let spot = |x: f32, y: f32| point(area.left() + area.size.width * x, area.top() + area.size.height * y);
    [0.5, 0.25, 0.1, 0.75, 0.9].into_iter()
        .flat_map(|y| [0.5, 0.25, 0.05, 0.75, 0.95].map(|x| spot(x, y)))
        .find(|spot| !inner.iter().any(|rect| rect.contains(spot)))
        .unwrap_or_else(|| area.center())
}

/// Whether the current click comes from the controller and not from a pointer.
pub(crate) fn is_clicking() -> bool {
    CLICKING.get()
}

/// Drawn over everything, around the focused element.
pub(crate) fn ring() -> impl IntoElement {
    deferred(canvas(|_, _, _| {}, |_, _, window, cx| {
        let (place, changed) = PLACES.with_borrow_mut(|places| {
            let offers = places.offers();
            let changed = std::mem::replace(&mut places.offers, offers) != offers;
            (places.focused(), changed)
        });
        if changed {
            // The hints under the page were drawn before
            window.on_next_frame(|window, _| window.refresh());
        }
        let Some(place) = place.filter(Place::is_visible) else { return };
        let color = cx.theme().ring;
        window.paint_quad(quad(place.visible.dilate(px(5.)), px(12.), transparent_black(), px(3.), color, BorderStyle::Solid));
    }).absolute().size_0()).with_priority(1000)
}

/// Lets the controller reach an element. The layout stays that of the element.
pub struct Reachable {
    id: ElementId,
    enabled: bool,
    kind: Kind,
    child: AnyElement,
}

impl Reachable {
    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }
}

pub fn reachable(id: impl Into<ElementId>, enabled: bool, child: impl IntoElement) -> Reachable {
    Reachable { id: ElementId::NamedChild(std::sync::Arc::new(id.into()), "pad".into()), enabled, kind: Kind::Press, child: child.into_any_element() }
}

impl IntoElement for Reachable {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Reachable {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (),
        window: &mut Window, cx: &mut App,
    ) {
        if let Some(id) = id && self.enabled {
            note(id, &self.kind, bounds, window);
        }
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (),
        window: &mut Window, cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// Makes the element that it is a child of reachable.
pub fn marker(id: impl Into<ElementId>) -> Reachable {
    reachable(id, true, div().absolute().inset_0())
}

pub trait OnPress: StatefulInteractiveElement + ParentElement + Sized {
    /// Like `on_click`, and the controller can get there. Use it instead of `on_click` on plain elements.
    fn on_press(self, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let element = self.on_click(listener);
        if ACTIVE.load(Ordering::Relaxed) { element.child(marker("press")) } else { element }
    }

    /// [`OnPress::on_press`] for a tab. L2 and R2 go through those with the same `bar`.
    fn on_press_tab(self, bar: &'static str, selected: bool, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let element = self.on_click(listener);
        if ACTIVE.load(Ordering::Relaxed) { element.child(marker("press").kind(Kind::Tab { bar, selected })) } else { element }
    }
}

impl OnPress for Stateful<Div> {}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn go(all: &[Rect], from: usize, direction: Direction) -> Option<usize> {
        nearest(&all[from], all.iter().copied().enumerate(), direction)
    }

    #[test]
    fn moves_through_a_grid() {
        let all: Vec<Rect> = (0..6).map(|i| rect((i % 3) as f32 * 110., (i / 3) as f32 * 60., 100., 50.)).collect();
        assert_eq!(go(&all, 0, Direction::Right), Some(1));
        assert_eq!(go(&all, 1, Direction::Down), Some(4));
        assert_eq!(go(&all, 5, Direction::Left), Some(4));
        assert_eq!(go(&all, 5, Direction::Up), Some(2));
        assert_eq!(go(&all, 2, Direction::Right), None);
        assert_eq!(go(&all, 4, Direction::Down), None);
    }

    #[test]
    fn reaches_buttons_inside_cards() {
        // Two cards below each other, each with a button at the right
        let all = [rect(0., 0., 400., 100.), rect(300., 40., 80., 30.), rect(0., 110., 400., 100.), rect(300., 150., 80., 30.)];
        assert_eq!(go(&all, 0, Direction::Right), Some(1));
        assert_eq!(go(&all, 1, Direction::Left), Some(0));
        assert_eq!(go(&all, 1, Direction::Down), Some(2));
        assert_eq!(go(&all, 2, Direction::Up), Some(0));
    }

    #[test]
    fn prefers_what_is_in_line() {
        // A wide row under two buttons, and something small closer but far to the side
        let all = [rect(0., 0., 100., 40.), rect(600., 45., 50., 20.), rect(0., 90., 500., 40.)];
        assert_eq!(go(&all, 0, Direction::Down), Some(2));
    }

    fn place(bounds: Rect, visible: Rect) -> Place {
        Place { id: GlobalElementId::default(), kind: Kind::Press, bounds, visible }
    }

    #[test]
    fn scrolls_only_as_far_as_needed() {
        let from = place(rect(0., 300., 100., 50.), rect(0., 300., 100., 50.));
        assert_eq!(scroll(&from, &from), None);
        let cut = place(rect(0., 380., 100., 50.), rect(0., 380., 100., 20.));
        assert_eq!(scroll(&from, &cut), Some((point(px(50.), px(390.)), px(-54.))));
        let hidden = place(rect(0., 420., 100., 50.), rect(0., 420., 100., 0.));
        assert_eq!(scroll(&from, &hidden), Some((point(px(50.), px(325.)), px(-120.))));
    }

    #[test]
    fn clicks_beside_a_button_in_the_middle() {
        let card = place(rect(0., 0., 200., 100.), rect(0., 0., 200., 100.));
        assert_eq!(free_spot(&card, std::slice::from_ref(&card)), point(px(100.), px(50.)));
        let button = place(rect(80., 40., 40., 20.), rect(80., 40., 40., 20.));
        assert_eq!(free_spot(&card, &[card.clone(), button]), point(px(50.), px(50.)));
    }

    #[test]
    fn returns_to_what_opened_a_page() {
        let named = |view: u64, name: &'static str, x: f32| {
            let mut id = GlobalElementId::default();
            *id = std::sync::Arc::from([ElementId::View(EntityId::from(view)), ElementId::from(name)]);
            Place { id, kind: Kind::Press, bounds: rect(x, 100., 50., 50.), visible: rect(x, 100., 50., 50.) }
        };
        let (card, install) = (named(1, "card", 100.), named(2, "install", 0.));
        let mut places = Places { all: vec![install.clone()], ..Default::default() };
        places.focus = Some((install.id.clone(), install.bounds));
        places.trail = vec![(card.id.clone(), card.bounds)];
        assert!(places.return_on_trail());
        // The list is still loading
        let (tab, card) = (named(3, "tab", 0.), named(3, "card", 100.));
        places.all = vec![tab.clone()];
        assert!(!places.return_on_trail());
        places.all = vec![tab, card.clone()];
        assert!(places.return_on_trail());
        assert_eq!(places.focused().unwrap().id, card.id);
        assert!(places.trail.is_empty());
    }

    #[test]
    fn goes_around_the_first_bar_of_tabs() {
        let tab = |bar: &'static str, x: f32, selected: bool| {
            Place { kind: Kind::Tab { bar, selected }, ..place(rect(x, 0., 50., 40.), rect(x, 0., 50., 40.)) }
        };
        let left = |places: &Places, by: isize| places.next_tab(by).map(|place| place.bounds.left().as_f32());
        let places = Places { all: vec![tab("a", 0., false), tab("a", 50., true), tab("b", 200., true), tab("b", 250., false)], ..Default::default() };
        assert_eq!(left(&places, 1), Some(0.));
        assert_eq!(left(&places, -1), Some(0.));
        let places = Places { all: vec![tab("a", 0., true), tab("a", 50., false), tab("a", 100., false)], ..Default::default() };
        assert_eq!((left(&places, 1), left(&places, -1)), (Some(50.), Some(100.)));
        let places = Places { all: vec![tab("a", 0., true)], ..Default::default() };
        assert_eq!(left(&places, 1), None);
    }

    #[test]
    fn slides_in_steps_and_stops_at_the_ends() {
        assert_eq!(slid(0., 0., 360., 1., true), 18.);
        assert_eq!(slid(350., 0., 360., 1., true), 360.);
        assert_eq!(slid(1., 0., 4., 1., false), 0.);
        // Never less than one step
        assert_eq!(slid(1024., 512., 2048., 512., true), 1536.);
    }

    #[test]
    fn goes_on_from_what_was_scrolled_to() {
        let named = |name: &'static str, y: f32, visible: f32| {
            let mut id = GlobalElementId::default();
            *id = std::sync::Arc::from([ElementId::from(name)]);
            Place { id, ..place(rect(0., y, 100., 50.), rect(0., y, 100., visible)) }
        };
        let (gone, near, far) = (named("gone", -300., 0.), named("near", 310., 50.), named("far", 100., 50.));
        let mut places = Places { all: vec![gone.clone(), far, near.clone()], ..Default::default() };
        places.focus_on(&gone);
        places.left_at = Some(point(px(50.), px(325.)));
        assert_eq!(places.catch_up().unwrap().id, near.id);
        assert!(places.catch_up().is_none());
    }

    #[test]
    fn knows_a_page_by_what_is_in_it() {
        let path = |page: u64, name: &'static str| [ElementId::from("root"), ElementId::NamedInteger("page".into(), page), ElementId::from(name)];
        assert_eq!(inside_view(&path(0, "play")), inside_view(&path(2, "play")));
        assert_ne!(inside_view(&path(0, "play")), inside_view(&path(0, "stop")));
    }

    #[test]
    fn starts_below_the_title_bar() {
        let whole = |rect| place(rect, rect);
        let all = [whole(rect(700., 10., 30., 30.)), whole(rect(300., 200., 90., 40.)), whole(rect(100., 203., 90., 40.))];
        assert_eq!(first(&all).unwrap().bounds, all[2].bounds);
    }
}
