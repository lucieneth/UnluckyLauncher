//! The small standing figure drawn from a skin, a port of `scripts/skin-avatar/index.html`
//! with its default options (facing right, 3D hat, no outline).

use std::sync::Arc;

use gpui::RenderImage;
use image::{Rgba, RgbaImage, imageops::FilterType};

pub const WIDTH: u32 = 24;
pub const HEIGHT: u32 = 33;
const BODY: u32 = 17;
const SIDE_LIGHT: f32 = 0.78;

struct Sprite<'a> {
    skin: &'a RgbaImage,
    legacy: bool,
    thin: bool,
    out: RgbaImage,
}

/// Draw the figure at its native resolution. `None` when this is not a 64×64 or 64×32 skin.
fn draw(skin: &RgbaImage) -> Option<RgbaImage> {
    let legacy = skin.height() == 32;
    if skin.width() != 64 || !(legacy || skin.height() == 64) {
        return None;
    }
    let thin = !legacy && [(54, 20), (55, 20), (46, 52), (47, 52)].iter().all(|&(x, y)| skin.get_pixel(x, y)[3] == 0);
    let mut sprite = Sprite { skin, legacy, thin, out: RgbaImage::new(WIDTH, HEIGHT) };
    sprite.arm(false);
    sprite.torso();
    sprite.leg(false);
    sprite.leg(true);
    sprite.arm(true);
    sprite.head(false);
    sprite.head(true);
    Some(sprite.out)
}

/// `scale` is a whole number of device pixels per texel, which keeps the pixel art sharp.
pub fn render(skin_png: &[u8], scale: u32) -> Option<Arc<RenderImage>> {
    let skin = image::load_from_memory_with_format(skin_png, image::ImageFormat::Png).ok()?.into_rgba8();
    let figure = draw(&skin)?;
    let mut figure = image::imageops::resize(&figure, WIDTH * scale, HEIGHT * scale, FilterType::Nearest);
    for pixel in figure.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(figure)])))
}

impl Sprite<'_> {
    fn pixel(&mut self, x: u32, y: u32, u: u32, v: u32, light: f32) {
        let Rgba([r, g, b, a]) = *self.skin.get_pixel(u, v);
        if a == 0 {
            return;
        }
        // Mix 12% luminance into each channel before shading.
        let gray = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
        let shade = |channel: u8| ((0.88 * channel as f32 + 0.12 * gray) * light).round() as u8;
        let source = Rgba([shade(r), shade(g), shade(b), a]);
        image::Pixel::blend(self.out.get_pixel_mut(x, y), &source);
    }

    /// A limb texel and the layer worn over it.
    fn part(&mut self, x: u32, y: u32, (u, v): (u32, u32), overlay: (u32, u32), light: f32) {
        self.pixel(x, y, u, v, light);
        if !self.legacy {
            self.pixel(x, y, overlay.0, overlay.1, light);
        }
    }

    /// The hat is drawn slightly larger than the head, so it looks raised.
    fn head(&mut self, hat: bool) {
        const HAT_SIDE: [[u32; 6]; 8] = [
            [1, 2, 2, 4, 5, 7], [1, 2, 2, 4, 5, 7], [0, 1, 3, 5, 6, 7], [1, 2, 3, 5, 5, 6],
            [1, 2, 2, 4, 5, 7], [0, 1, 3, 5, 6, 7], [1, 2, 3, 5, 6, 7], [1, 2, 3, 5, 6, 7],
        ];
        let offset = if hat { 32 } else { 0 };
        let (start, width, rows) = if hat { (0, 18, 0..18) } else { (1, 16, 1..17) };
        for y in rows {
            let v = 8 + if hat { (2 * y + 1) * 8 / 36 } else { (y - 1) / 2 };
            let side = match v {
                _ if hat => HAT_SIDE[v as usize - 8],
                15 => [0, 2, 2, 5, 6, 6],
                14 => [0, 2, 2, 5, 5, 6],
                _ => [0, 2, 2, 5, 5, 7],
            };
            for (x, u) in side.into_iter().enumerate() {
                self.pixel(start + x as u32, y, offset + u, v, SIDE_LIGHT);
            }
            for x in 0..width {
                self.pixel(start + 6 + x, y, offset + 8 + (2 * x + 1) * 8 / (2 * width), v, 1.);
            }
        }
    }

    fn arm(&mut self, near: bool) {
        const ROWS: [u32; 10] = [0, 0, 3, 3, 4, 4, 8, 9, 10, 11];
        let arm_width = if self.thin { 3 } else { 4 };
        let second = !near && !self.legacy;
        let (x0, depth, columns) = if near { (2, 3, 3 + arm_width) } else { (19, 1, arm_width) };
        for (j, row) in ROWS.into_iter().enumerate() {
            for i in 0..columns {
                let side = i < depth;
                let u = if !side { 4 + i - depth } else if near { i + 1 } else { 3 };
                let (base, overlay) = if second {
                    ((32 + u, 52 + row), (48 + u, 52 + row))
                } else {
                    ((40 + u, 20 + row), (40 + u, 36 + row))
                };
                self.part(x0 + i, BODY + j as u32, base, overlay, if side { SIDE_LIGHT } else { 1. });
            }
        }
    }

    fn leg(&mut self, near: bool) {
        const ROWS: [u32; 6] = [0, 1, 6, 6, 10, 11];
        let second = !near && !self.legacy;
        let front: [u32; 5] = if near { [4, 5, 5, 6, 7] } else { [4, 5, 6, 6, 7] };
        for (j, row) in ROWS.into_iter().enumerate() {
            let y = 27 + j as u32;
            let mut texel = |x: u32, u: u32, light: f32| {
                let (base, overlay) = if second {
                    ((16 + u, 52 + row), (u, 52 + row))
                } else {
                    ((u, 20 + row), (u, 36 + row))
                };
                self.part(x, y, base, overlay, light);
            };
            if near {
                for i in 0..4 {
                    texel(5 + i, i, SIDE_LIGHT);
                }
            }
            for (i, u) in front.into_iter().enumerate() {
                texel(if near { 9 } else { 14 } + i as u32, u, if near { 1. } else { 0.92 });
            }
        }
    }

    fn torso(&mut self) {
        const ROWS: [u32; 10] = [0, 2, 3, 4, 5, 6, 7, 8, 9, 11];
        const SIDE_ROWS: [u32; 10] = [0, 1, 2, 3, 4, 6, 7, 8, 9, 11];
        const JACKET_ROWS: [u32; 10] = [0, 1, 2, 4, 4, 7, 7, 8, 9, 11];
        const PLAIN: [u32; 10] = [0, 1, 1, 3, 3, 4, 5, 6, 6, 7];
        const JACKET: [u32; 10] = [0, 1, 2, 2, 3, 4, 4, 5, 5, 7];
        const NECKLINE: [u32; 10] = [0, 1, 2, 3, 3, 4, 4, 5, 6, 7];
        const HEM: [u32; 10] = [0, 1, 1, 3, 3, 4, 4, 6, 6, 7];
        const COLLAR: [u32; 10] = [0, 1, 2, 2, 2, 5, 5, 5, 6, 7];
        // The collar and jacket use their own sampling grid over the shirt.
        const JACKET_GRID: [[u32; 10]; 10] = [
            COLLAR, NECKLINE, JACKET, JACKET, NECKLINE, HEM, [0, 1, 1, 3, 3, 4, 4, 5, 5, 7], JACKET, JACKET, HEM,
        ];
        const SHIRT_GRID: [[u32; 10]; 10] = [
            PLAIN, JACKET, PLAIN, PLAIN, [0, 1, 1, 3, 3, 4, 5, 5, 6, 7],
            [0, 0, 2, 3, 3, 4, 5, 6, 7, 7], PLAIN, PLAIN, PLAIN, PLAIN,
        ];
        // Wide sleeves hide the first column of the chest without shifting its texture.
        let hidden = if self.thin { 0 } else { 1 };
        for row in 0..10 {
            let y = BODY + row as u32;
            let jacket_v = 36 + JACKET_ROWS[row];
            self.part(8 + hidden as u32, y, (18, 20 + SIDE_ROWS[row]), (18, jacket_v), SIDE_LIGHT);
            for col in hidden..10 {
                let shirt = (20 + SHIRT_GRID[row][col], 20 + ROWS[row]);
                self.part(9 + col as u32, y, shirt, (20 + JACKET_GRID[row][col], jacket_v), 1.);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::draw;

    /// Checksums come from running `sprite()` of the original page on the same skins.
    #[test]
    fn matches_the_original_generator() {
        let skin = image::load_from_memory(include_bytes!("../../../../assets/images/default_skin.png")).unwrap().into_rgba8();
        // Every texel different, so a wrong coordinate anywhere changes the result.
        let pattern = |height, thin: bool| image::RgbaImage::from_fn(64, height, |x, y| {
            let hole = thin && [(54, 20), (55, 20), (46, 52), (47, 52)].contains(&(x, y));
            image::Rgba([(x * 4) as u8, (y * 4) as u8, ((x * 7 + y * 13) % 256) as u8, if hole || (x + y) % 5 == 0 { 0 } else { 255 }])
        });
        let checksum = |skin: &image::RgbaImage| {
            draw(skin).unwrap().pixels().fold(0xcbf29ce484222325_u64, |hash, pixel| {
                let visible = if pixel[3] == 0 { [0; 4] } else { pixel.0 };
                visible.iter().fold(hash, |hash, byte| (hash ^ *byte as u64).wrapping_mul(0x100000001b3))
            })
        };
        assert_eq!(
            [checksum(&skin), checksum(&pattern(64, false)), checksum(&pattern(64, true)), checksum(&pattern(32, false))].map(|sum| format!("{sum:016x}")),
            EXPECTED,
        );
    }

    const EXPECTED: [&str; 4] = ["c9b57b4812700e7a", "5879e3192f39bef5", "9b70c18637fce0c9", "5013d9656194f0fa"];
}
