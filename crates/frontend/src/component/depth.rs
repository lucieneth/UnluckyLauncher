//! Depth and material for cards: layered shadows, a top highlight, a springy hover lift
//! and a soft accent glow for primary actions.

use std::{cell::Cell, rc::Rc};

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;

/// Critically damped and quick enough to keep up with the pointer. It turns around
/// halfway without a jump.
const HOVER_SPRING: SpringConfig = SpringConfig::new(1100., 66.4, 1.);

/// Blend in RGB, so two unrelated hues do not pass through a third one.
fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let between = |from: f32, to: f32| from + (to - from) * t;
    Rgba {
        r: between(from.r, to.r),
        g: between(from.g, to.g),
        b: between(from.b, to.b),
        a: between(from.a, to.a),
    }.into()
}

/// Tells an [`ArtVeil`] inside a card whether that card is under the pointer.
#[derive(Clone, Default)]
pub struct CardHover(Rc<Cell<bool>>);

impl CardHover {
    /// Known only while the card's own children are rendered.
    pub fn is_hovered(&self) -> bool {
        self.0.get()
    }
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

/// Bring a card forward on hover: its shadow grows and its border lights up.
///
/// The card itself stays in place. Layout snaps to whole pixels, so a rise of a pixel or two
/// shows as a jump, and it moves the hover area out from under a pointer at the card's edge.
pub fn lift(id: impl Into<ElementId>, card: Div) -> HoverCard {
    HoverCard { id: id.into(), card, fill: None, hover: CardHover::default() }
}

/// Light up a see-through row on hover. Its shadow does not change, since that would darken
/// the row itself and its neighbours.
pub fn lift_row(id: impl Into<ElementId>, row: Div, rest: Hsla, hovered: Hsla) -> HoverCard {
    HoverCard { id: id.into(), card: row, fill: Some((rest, hovered)), hover: CardHover::default() }
}

#[derive(IntoElement)]
pub struct HoverCard {
    id: ElementId,
    card: Div,
    /// Background at rest and under the pointer.
    fill: Option<(Hsla, Hsla)>,
    hover: CardHover,
}

impl HoverCard {
    /// Share the hover with an [`ArtVeil`] inside this card.
    pub fn hover(mut self, hover: CardHover) -> Self {
        self.hover = hover;
        self
    }
}

impl RenderOnce for HoverCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, card, fill, hover } = self;
        // This state goes away together with the card, so a card that is removed while
        // hovered does not come back lit.
        let state = window.use_keyed_state(ElementId::NamedChild(std::sync::Arc::new(id.clone()), "hover".into()), cx, |_, _| false);
        let hovered = *state.read(cx);
        hover.0.set(hovered);

        let rest = cx.theme().border;
        let lit = mix(rest, cx.theme().primary, 0.7);
        let spring_id = ElementId::NamedChild(std::sync::Arc::new(id.clone()), "lift".into());
        card.id(id)
            .on_hover(move |hovering, _, cx| {
                state.update(cx, |state, cx| {
                    *state = *hovering;
                    cx.notify();
                });
            })
            .with_spring(
                spring_id,
                SpringAnimation::new(HOVER_SPRING).to(if hovered { 1.0_f32 } else { 0. }).with_epsilon(0.004),
                move |card, t| {
                    let t = t.clamp(0., 1.);
                    let card = card.border_color(mix(rest, lit, t));
                    match fill {
                        Some((rest, hovered)) => card.shadow(shadows(0.)).bg(mix(rest, hovered, t)),
                        None => card.shadow(shadows(t)),
                    }
                },
            )
    }
}

/// Darken art at rest and clear it as the card lifts, which reads as the picture
/// coming forward without scaling (scaling would spill past the rounded corners).
/// Give the same `hover` to [`HoverCard::hover`].
#[derive(IntoElement)]
pub struct ArtVeil {
    pub hover: CardHover,
    pub radius: Pixels,
}

impl RenderOnce for ArtVeil {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().absolute().inset_0().rounded_tl(self.radius).rounded_tr(self.radius).bg(black()).with_spring(
            "art-veil",
            SpringAnimation::new(HOVER_SPRING).to(if self.hover.0.get() { 1.0_f32 } else { 0. }).with_epsilon(0.004),
            |veil, t| veil.opacity(0.12 * (1. - t.clamp(0., 1.))),
        )
    }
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
