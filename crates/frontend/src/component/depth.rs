//! Depth and material for cards: layered shadows, a top highlight, a springy hover lift
//! and a soft accent glow for primary actions.

use std::collections::HashSet;

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;

/// How far a hovered card rises, in pixels.
const LIFT: f32 = 2.;

/// Cards currently under the pointer. Kept globally because cards are rendered as plain
/// functions without a view of their own.
#[derive(Default)]
struct Hovered(HashSet<ElementId>);

impl Global for Hovered {}

fn is_hovered(id: &ElementId, cx: &App) -> bool {
    cx.try_global::<Hovered>().is_some_and(|hovered| hovered.0.contains(id))
}

/// The resting and lifted shadow stack: a tight contact shadow and a wide ambient one.
pub fn shadows(t: f32) -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: black().opacity(0.28),
            offset: point(px(0.), px(1.)),
            blur_radius: px(2.),
            spread_radius: px(0.),
            inset: false,
        },
        BoxShadow {
            color: black().opacity(0.18 + 0.22 * t),
            offset: point(px(0.), px(4. + 8. * t)),
            blur_radius: px(12. + 16. * t),
            spread_radius: px(-2.),
            inset: false,
        },
    ]
}

/// A 1px light edge along the top, like light catching a bevel.
pub fn top_highlight(radius: Pixels) -> Div {
    div()
        .absolute()
        .top_0()
        .left(radius)
        .right(radius)
        .h(px(1.))
        .bg(linear_gradient(90.,
            linear_color_stop(white().opacity(0.0), 0.),
            linear_color_stop(white().opacity(0.16), 0.5)))
}

/// Lift a card on hover with a spring, so a quick pass of the pointer reverses smoothly.
/// `card` must not already use `top`, since the lift is applied as a relative offset.
pub fn lift(id: impl Into<ElementId>, card: Div, cx: &App) -> AnyElement {
    let id: ElementId = id.into();
    let card = card.id(id.clone());
    let hovered = is_hovered(&id, cx);
    let reduced = cx.reduce_motion();
    let border = cx.theme().primary;

    let key = id.clone();
    let card = card
        .relative()
        .on_hover(move |hovering, _window, cx| {
            let set = &mut cx.default_global::<Hovered>().0;
            let changed = if *hovering { set.insert(key.clone()) } else { set.remove(&key) };
            if changed {
                cx.refresh_windows();
            }
        });

    if reduced {
        let t = if hovered { 1. } else { 0. };
        return card.shadow(shadows(t))
            .when(hovered, |card| card.border_color(border.opacity(0.7)))
            .into_any_element();
    }

    let spring_id = ElementId::NamedChild(std::sync::Arc::new(id), "lift".into());
    card.with_spring(
        spring_id,
        SpringAnimation::new(SpringConfig::new(700., 52., 1.))
            .to(if hovered { 1.0_f32 } else { 0. })
            .with_epsilon(0.004),
        move |card, t| {
            let t = t.clamp(0., 1.);
            card.top(px(-LIFT * t))
                .shadow(shadows(t))
                .when(t > 0.01, |card| card.border_color(border.opacity(0.7 * t)))
        },
    )
    .into_any_element()
}

/// Darken art at rest and clear it as the card lifts, which reads as the picture
/// coming forward without scaling (scaling would spill past the rounded corners).
/// `card` is the id given to [`lift`].
pub fn art_veil(card: impl Into<ElementId>, radius: Pixels, cx: &App) -> AnyElement {
    let card: ElementId = card.into();
    let veil = div().absolute().inset_0().rounded_tl(radius).rounded_tr(radius).bg(black());
    let hovered = is_hovered(&card, cx);
    let id = ElementId::NamedChild(std::sync::Arc::new(card), "veil".into());
    if cx.reduce_motion() {
        return veil.opacity(if hovered { 0. } else { 0.12 }).into_any_element();
    }
    veil.with_spring(
        id,
        SpringAnimation::new(SpringConfig::new(700., 52., 1.))
            .to(if hovered { 1.0_f32 } else { 0. })
            .with_epsilon(0.004),
        |veil, t| veil.opacity(0.12 * (1. - t.clamp(0., 1.))),
    )
    .into_any_element()
}

/// A soft accent glow behind a primary action. The glow lives on a wrapper so the
/// button keeps its own hover and pressed styles.
pub fn glow(button: impl IntoElement, radius: Pixels, cx: &App) -> Div {
    let accent = cx.theme().primary;
    div()
        .rounded(radius)
        .shadow(vec![
            BoxShadow {
                color: accent.opacity(0.35),
                offset: point(px(0.), px(4.)),
                blur_radius: px(22.),
                spread_radius: px(-4.),
            inset: false,
            },
            BoxShadow {
                color: accent.opacity(0.18),
                offset: point(px(0.), px(0.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
            inset: false,
            },
        ])
        .child(button)
}
