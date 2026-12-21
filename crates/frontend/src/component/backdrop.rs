use std::time::Instant;

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;

use super::motion;

/// The user's own screenshots, one picked at random behind pages that show artwork.
pub(crate) const BACKDROPS: &[&str] = &[
    "images/backgrounds/bg1.webp",
    "images/backgrounds/bg2.webp",
    "images/backgrounds/bg3.webp",
    "images/backgrounds/bg4.webp",
    "images/backgrounds/bg5.webp",
];

type Weights = [f32; BACKDROPS.len()];

/// Blend from what is currently visible, including when navigation interrupts a fade.
#[derive(Default)]
pub(crate) struct Backdrop {
    from: Weights,
    target: Option<usize>,
    started: Option<Instant>,
}

impl Backdrop {
    pub fn show(&mut self, target: Option<usize>, cx: &mut Context<Self>) {
        if self.target == target {
            return;
        }
        self.from = self.sample(self.progress(cx));
        self.target = target;
        self.started = Some(Instant::now());
        cx.notify();
    }

    fn progress(&self, cx: &App) -> f32 {
        self.started.map_or(1., |start| motion::progress(start, motion::BACKDROP, cx.reduce_motion()))
    }

    fn sample(&self, t: f32) -> Weights {
        let t = motion::smooth(t);
        let mut weights = self.from.map(|value| value * (1. - t));
        if let Some(i) = self.target {
            weights[i] += t;
        }
        weights
    }
}

impl Render for Backdrop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress = self.progress(cx);
        if progress < 1. {
            window.request_animation_frame();
        } else {
            self.started = None;
        }
        let weights = self.sample(progress);
        if weights.iter().all(|weight| *weight == 0.) {
            return div().absolute().into_any_element();
        }
        // Convert linear weights to source-over opacity. With two images the lower
        // image stays opaque, so there is no flash of the background between them.
        let mut remaining = 1.0_f32;
        let mut layers = Vec::new();
        for (path, weight) in BACKDROPS.iter().zip(weights).rev() {
            if weight > 0.001 {
                layers.push(image_layer(path, (weight / remaining).min(1.)));
                remaining = (remaining - weight).max(0.);
            }
        }
        artwork().children(layers.into_iter().rev()).child(shading(cx)).into_any_element()
    }
}

fn image_layer(path: &'static str, opacity: f32) -> impl IntoElement {
    gpui::img(ImageSource::Resource(Resource::Embedded(path.into())))
        .absolute().inset_0().size_full().object_fit(ObjectFit::Cover).opacity(opacity)
}

fn artwork() -> Div {
    div().absolute().top_0().left_0().right_0().h(px(440.)).overflow_hidden()
}

pub(crate) fn settings_artwork(path: &'static str, cx: &App) -> impl IntoElement {
    artwork().child(image_layer(path, 1.)).child(shading(cx))
        .with_animation("settings-artwork", Animation::new(motion::BACKDROP).with_easing(motion::ease_out),
            |view, t| view.opacity(t))
}

fn shading(cx: &App) -> Div {
    let background = cx.theme().background;
    let dim = 0.35;
    div().absolute().inset_0()
        .child(div().absolute().inset_0().bg(background.opacity(dim)))
        .child(div().absolute().inset_0().bg(linear_gradient(90.,
            linear_color_stop(background.opacity(0.92), 0.),
            linear_color_stop(background.opacity(0.0), 0.65))))
        .child(div().absolute().inset_0().bg(linear_gradient(180.,
            linear_color_stop(background.opacity(0.0), 0.45),
            linear_color_stop(background, 1.))))
}

