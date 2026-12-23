//! Areas the system treats as part of the window frame: dragging, minimize, maximize and close.
//!
//! gpui forgets these areas when it reuses a cached view. The main window reuses its page while only
//! the snow moves, so its areas are remembered here and added again to every such frame.

use gpui::*;
use rustc_hash::FxHashMap;

#[derive(Default)]
struct WindowAreas {
    areas: Vec<(WindowControlArea, Hitbox)>,
    /// The areas were painted in this frame, there is nothing to add again
    painted: bool,
}

#[derive(Default)]
struct TrackedWindows(FxHashMap<WindowId, WindowAreas>);

impl Global for TrackedWindows {}

/// Makes the parent act as `area` of the window. Add it before the other children, so it stays behind them.
pub fn window_area(area: WindowControlArea) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, cx| {
            window.insert_window_control_hitbox(area, hitbox.clone());

            let id = window.window_handle().window_id();
            // Other windows don't reuse their title bar and are not tracked
            if let Some(window_areas) = cx.default_global::<TrackedWindows>().0.get_mut(&id) {
                if !window_areas.painted {
                    window_areas.painted = true;
                    window_areas.areas.clear();
                }
                window_areas.areas.push((area, hitbox));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Keeps the areas of a view that may be reused. Add it right after that view.
pub fn keep_window_areas(window: &Window, cx: &mut App) -> impl IntoElement + use<> {
    let id = window.window_handle().window_id();
    cx.default_global::<TrackedWindows>().0.entry(id).or_default();

    canvas(
        |_, _, _| {},
        move |_, _, window, cx| {
            let Some(window_areas) = cx.default_global::<TrackedWindows>().0.get_mut(&id) else {
                return;
            };
            if std::mem::take(&mut window_areas.painted) {
                return;
            }
            for (area, hitbox) in &window_areas.areas {
                window.insert_window_control_hitbox(*area, hitbox.clone());
            }
        },
    )
    .absolute()
    .size_0()
}
