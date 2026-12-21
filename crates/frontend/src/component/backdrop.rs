use std::{sync::Arc, time::{Duration, Instant}};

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

/// What a backdrop layer shows: bundled art or an instance's own screenshot.
#[derive(Clone)]
pub(crate) enum BackdropSource {
    Bundled(usize),
    Cover(Arc<RenderImage>),
}

impl PartialEq for BackdropSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Bundled(a), Self::Bundled(b)) => a == b,
            (Self::Cover(a), Self::Cover(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// One slow pan across the picture and back.
const KEN_BURNS: Duration = Duration::from_secs(30);
/// How far the picture drifts, as a fraction of its size.
const DRIFT: f32 = 0.035;

/// Blend from what is currently visible, including when navigation interrupts a fade.
pub(crate) struct Backdrop {
    from: Vec<(BackdropSource, f32)>,
    target: Option<BackdropSource>,
    started: Option<Instant>,
    epoch: Instant,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self { from: Vec::new(), target: None, started: None, epoch: Instant::now() }
    }
}

impl Backdrop {
    pub fn show(&mut self, target: Option<BackdropSource>, cx: &mut Context<Self>) {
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

    fn sample(&self, t: f32) -> Vec<(BackdropSource, f32)> {
        let t = motion::smooth(t);
        let mut layers: Vec<(BackdropSource, f32)> = self.from.iter()
            .map(|(source, weight)| (source.clone(), weight * (1. - t)))
            .filter(|(_, weight)| *weight > 0.001)
            .collect();
        if let Some(target) = &self.target {
            match layers.iter_mut().find(|(source, _)| source == target) {
                Some((_, weight)) => *weight += t,
                None => layers.push((target.clone(), t)),
            }
        }
        layers
    }
}

impl Render for Backdrop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress = self.progress(cx);
        if progress >= 1. {
            self.started = None;
        }
        let layers = self.sample(progress);
        if layers.is_empty() {
            return div().absolute().into_any_element();
        }
        let reduced = cx.reduce_motion();
        if progress < 1. || !reduced {
            window.request_animation_frame();
        }
        let drift = if reduced {
            0.
        } else {
            let phase = self.epoch.elapsed().as_secs_f32() / KEN_BURNS.as_secs_f32();
            (phase * std::f32::consts::TAU).sin()
        };
        // Convert linear weights to source-over opacity. With two images the lower
        // image stays opaque, so there is no flash of the background between them.
        let mut remaining = 1.0_f32;
        let mut elements = Vec::new();
        for (source, weight) in layers.into_iter().rev() {
            elements.push(image_layer(&source, (weight / remaining).min(1.), drift));
            remaining = (remaining - weight).max(0.);
        }
        artwork().children(elements.into_iter().rev()).child(shading(cx)).into_any_element()
    }
}

fn image_layer(source: &BackdropSource, opacity: f32, drift: f32) -> Img {
    let image = match source {
        BackdropSource::Bundled(index) => gpui::img(ImageSource::Resource(Resource::Embedded(BACKDROPS[*index].into()))),
        BackdropSource::Cover(image) => gpui::img(image.clone()),
    };
    // Oversized by twice the drift so the moving picture never shows an edge.
    image.absolute()
        .top(relative(-DRIFT))
        .left(relative(-DRIFT + DRIFT * drift))
        .w(relative(1. + 2. * DRIFT))
        .h(relative(1. + 2. * DRIFT))
        .object_fit(ObjectFit::Cover)
        .opacity(opacity)
}

fn artwork() -> Div {
    div().absolute().top_0().left_0().right_0().h(px(440.)).overflow_hidden()
}

pub(crate) fn settings_artwork(path: &'static str, cx: &App) -> impl IntoElement {
    let index = BACKDROPS.iter().position(|candidate| *candidate == path).unwrap_or(0);
    artwork().child(image_layer(&BackdropSource::Bundled(index), 1., 0.)).child(shading(cx))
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

