use std::{f64::consts::TAU, time::{Duration, Instant}};

use chrono::Datelike;
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, tooltip::Tooltip};

use crate::deck::pad::OnPress;
use crate::{icon::UnluckyIcon, interface_config::InterfaceConfig};

/// Logical pixels per Minecraft GUI unit; the numbers below are in GUI units, as in Unlucky Client.
const UNIT: f64 = 2.;
/// Flakes per square GUI unit.
const DENSITY: f64 = 1. / 900.;
/// Most flakes at the usual amount, reached on very large windows.
const MAX_FLAKES: f64 = 900.;
/// Bounds of the amount setting, in percent.
pub(crate) const MIN_AMOUNT: u32 = 25;
pub(crate) const MAX_AMOUNT: u32 = 300;
/// Every frame presents the whole window, so the snow does not run at the full refresh rate.
const FRAME: Duration = Duration::from_millis(33);
/// The longest step the snow takes at once, so it carries on where it stopped after a pause.
const MAX_STEP: Duration = Duration::from_millis(100);

/// Snowfall behind the launcher's pages in winter, the same one Unlucky Client has over its menus.
///
/// A flake's position depends only on its index and the time, so a resized window is always full
/// of snow. The snow stands still while the window is in the background, to leave the computer to the game.
pub(crate) struct Snow {
    time: f64,
    last_frame: Option<Instant>,
    next_frame: Option<Task<()>>,
    moved: bool,
    _activation: Subscription,
}

impl Snow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            time: 0.,
            last_frame: None,
            next_frame: None,
            moved: false,
            _activation: cx.observe_window_activation(window, |_, _, cx| cx.notify()),
        }
    }

    /// Whether this frame is drawn because the snow moved. The page above it can then be reused from
    /// the last frame, which is most of the work of drawing one.
    pub fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }
}

impl Render for Snow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !can_snow(cx) || !InterfaceConfig::get(cx).winter_snow {
            self.last_frame = None;
            self.next_frame = None;
            return Empty.into_any_element();
        }

        if window.is_window_active() {
            let now = Instant::now();
            if let Some(last) = self.last_frame.replace(now) {
                self.time += now.duration_since(last).min(MAX_STEP).as_secs_f64();
            }
            if self.next_frame.is_none() {
                self.next_frame = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(FRAME).await;
                    _ = this.update(cx, |this, cx| {
                        this.next_frame = None;
                        this.moved = true;
                        cx.notify();
                    });
                }));
            }
        } else {
            self.last_frame = None;
        }

        let time = self.time;
        let amount = InterfaceConfig::get(cx).winter_snow_amount;
        // White would disappear on a light theme.
        let color: Hsla = if cx.theme().is_dark() { rgb(0xEEF4FF) } else { rgb(0x8FB4E8) }.into();
        // A canvas has no hitbox, so clicks go through to the page.
        canvas(|_, _, _| {}, move |bounds, _, window, _| {
            // One layer for all flakes: they need no order among themselves, and finding it is slow.
            window.paint_layer(bounds, |window| {
                let width = bounds.size.width.as_f32() as f64 / UNIT;
                let height = bounds.size.height.as_f32() as f64 / UNIT;
                for index in 0..flake_count(width, height, amount) {
                    paint_flake(&flake(index as u64, time, width, height), bounds.origin, color, window);
                }
            });
        })
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

/// Title bar button that turns the snow on and off, there only when it could be snowing.
#[derive(IntoElement)]
pub(crate) struct SnowToggle;

impl RenderOnce for SnowToggle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if !can_snow(cx) {
            return Empty.into_any_element();
        }

        let enabled = InterfaceConfig::get(cx).winter_snow;
        let theme = cx.theme();
        let (foreground, hover) = (theme.foreground, theme.secondary_hover);
        // Styled to match the notification bell next to it, dimmed while the snow is off.
        div()
            .id("snow-toggle")
            .p_1p5()
            .rounded(theme.radius)
            .cursor_pointer()
            .text_color(if enabled { theme.muted_foreground } else { theme.muted_foreground.opacity(0.45) })
            .hover(move |this| this.bg(hover).text_color(foreground))
            .child(UnluckyIcon::Snowflake)
            .tooltip(move |window, cx| {
                let text = if enabled { t::title_bar::snow_off() } else { t::title_bar::snow_on() };
                Tooltip::new(text).build(window, cx)
            })
            // The title bar is a window drag area: without this Windows starts a drag and the click never arrives
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_press(|_, window, cx| {
                window.prevent_default();
                let config = InterfaceConfig::get_mut(cx);
                config.winter_snow = !config.winter_snow;
                // The settings window shows the same switch.
                cx.refresh_windows();
            })
            .into_any_element()
    }
}

/// Whether it snows unless the user turned it off.
fn can_snow(cx: &App) -> bool {
    is_winter(chrono::Local::now().month()) && !cx.reduce_motion()
}

/// Meteorological winter on the northern hemisphere: December through February.
fn is_winter(month: u32) -> bool {
    matches!(month, 12 | 1 | 2)
}

fn flake_count(width: f64, height: f64, amount: u32) -> usize {
    let amount = amount.clamp(MIN_AMOUNT, MAX_AMOUNT) as f64 / 100.;
    ((width * height * DENSITY).min(MAX_FLAKES) * amount) as usize
}

struct Flake {
    x: f64,
    y: f64,
    /// 1 is far, 3 is near. Nearer flakes are bigger, brighter, faster and sway more.
    size: u32,
    alpha: f32,
}

fn flake(index: u64, time: f64, width: f64, height: f64) -> Flake {
    let seed = mix(index);
    let phase = unit(seed >> 26);
    let layer = ((seed >> 39) % 3) as u32;
    let depth = layer as f64;
    let size = layer + 1;

    let speed = 9. + depth * 9. + unit(seed >> 45) * 6.;
    let sway = (time * (0.6 + phase * 0.5) + phase * TAU).sin() * (3. + depth * 4.);
    let wind = time * 2.5;

    let fall = height + 2. * size as f64;
    let drift = width + 20.;
    Flake {
        x: (unit(seed) * drift - 10. + sway + wind).rem_euclid(drift) - 10.,
        y: (unit(seed >> 13) * fall + time * speed).rem_euclid(fall) - size as f64,
        size,
        alpha: (0x70 + layer * 0x38) as f32 / 255.,
    }
}

fn paint_flake(flake: &Flake, origin: Point<Pixels>, color: Hsla, window: &mut Window) {
    let color = color.opacity(flake.alpha);
    let mut rect = |x: f64, y: f64, w: f64, h: f64| {
        let to_px = |units: f64| px((units * UNIT) as f32);
        let corner = origin + point(to_px(flake.x + x), to_px(flake.y + y));
        window.paint_quad(fill(Bounds::new(corner, size(to_px(w), to_px(h))), color));
    };
    if flake.size < 3 {
        rect(0., 0., flake.size as f64, flake.size as f64);
    } else {
        // A plus looks like a round flake instead of a square.
        rect(1., 0., 1., 3.);
        rect(0., 1., 1., 1.);
        rect(2., 1., 1., 1.);
    }
}

fn mix(index: u64) -> u64 {
    let z = index.wrapping_add(0x9E3779B97F4A7C15).wrapping_mul(0xBF58476D1CE4E5B9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

fn unit(bits: u64) -> f64 {
    (bits & 0x1FFF) as f64 / 8192.
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::{MAX_AMOUNT, MIN_AMOUNT, flake, flake_count, is_winter};

    #[test]
    fn snows_from_december_to_february() {
        let months: Vec<u32> = (1..=12).filter(|month| is_winter(*month)).collect();
        assert_eq!(months, vec![1, 2, 12]);
    }

    #[test]
    fn amount_scales_the_flakes_on_any_window() {
        for (width, height) in [(640., 360.), (4000., 2000.)] {
            let usual = flake_count(width, height, 100);
            assert_eq!(flake_count(width, height, 200), usual * 2);
            // A hand-edited config cannot go past the slider.
            assert_eq!(flake_count(width, height, u32::MAX), flake_count(width, height, MAX_AMOUNT));
            assert_eq!(flake_count(width, height, 0), flake_count(width, height, MIN_AMOUNT));
        }
    }

    #[test]
    fn flakes_stay_around_the_window() {
        let (width, height) = (640., 360.);
        for index in 0..flake_count(width, height, 100) as u64 {
            for time in [0., 1.5, 60., 86_400.] {
                let flake = flake(index, time, width, height);
                assert!((-10. ..=width + 10.).contains(&flake.x));
                assert!((-3. ..=height + 3.).contains(&flake.y));
            }
        }
    }
}
