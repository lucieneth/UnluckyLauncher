//! Edits a skin as a stack of layers. The skin that was opened is never changed,
//! the layers are only put on top of it when the result is needed.

use std::{collections::BTreeMap, io::Cursor, path::{Path, PathBuf}, sync::Arc};

use image::{ImageFormat, Rgba, RgbaImage};
use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};
use serde::{Deserialize, Serialize};

const SIZE: u32 = 64;
const MAX_HISTORY: usize = 100;
const MAX_PRESET_SIZE: u64 = 1024 * 1024;
const CLEAR: Rgba<u8> = Rgba([0; 4]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Head,
    Body,
    RightArm,
    LeftArm,
    RightLeg,
    LeftLeg,
}

/// A skin has every part twice, the outer one is slightly bigger and can have holes
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Depth {
    Inner,
    Outer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Top,
    Bottom,
    Right,
    Front,
    Left,
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    pub fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    fn pixels(self) -> impl Iterator<Item = (u32, u32)> {
        (self.y..self.y + self.height).flat_map(move |y| (self.x..self.x + self.width).map(move |x| (x, y)))
    }
}

/// One of the boxes that a player is made of, unfolded on the skin
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartArea {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    depth: u32,
}

impl PartArea {
    pub fn new(part: Part, layer: Depth, slim: bool) -> Self {
        let outer = layer == Depth::Outer;
        let arm = if slim { 3 } else { 4 };
        let (x, y, width, height, depth) = match (part, outer) {
            (Part::Head, false) => (0, 0, 8, 8, 8),
            (Part::Head, true) => (32, 0, 8, 8, 8),
            (Part::Body, false) => (16, 16, 8, 12, 4),
            (Part::Body, true) => (16, 32, 8, 12, 4),
            (Part::RightArm, false) => (40, 16, arm, 12, 4),
            (Part::RightArm, true) => (40, 32, arm, 12, 4),
            (Part::LeftArm, false) => (32, 48, arm, 12, 4),
            (Part::LeftArm, true) => (48, 48, arm, 12, 4),
            (Part::RightLeg, false) => (0, 16, 4, 12, 4),
            (Part::RightLeg, true) => (0, 32, 4, 12, 4),
            (Part::LeftLeg, false) => (16, 48, 4, 12, 4),
            (Part::LeftLeg, true) => (0, 48, 4, 12, 4),
        };
        Self { x, y, width, height, depth }
    }

    /// Everything that the unfolded box covers, its two upper corners belong to no side
    pub fn bounds(&self) -> Area {
        Area { x: self.x, y: self.y, width: 2 * (self.depth + self.width), height: self.depth + self.height }
    }

    pub fn sides(&self) -> [(Side, Area); 6] {
        let Self { x, y, width, height, depth } = *self;
        [
            (Side::Top, Area { x: x + depth, y, width, height: depth }),
            (Side::Bottom, Area { x: x + depth + width, y, width, height: depth }),
            (Side::Right, Area { x, y: y + depth, width: depth, height }),
            (Side::Front, Area { x: x + depth, y: y + depth, width, height }),
            (Side::Left, Area { x: x + depth + width, y: y + depth, width: depth, height }),
            (Side::Back, Area { x: x + 2 * depth + width, y: y + depth, width, height }),
        ]
    }

    pub fn side_at(&self, x: u32, y: u32) -> Option<(Side, Area)> {
        self.sides().into_iter().find(|(_, area)| area.contains(x, y))
    }
}

impl Part {
    pub const ALL: [Self; 6] = [Self::Head, Self::Body, Self::RightArm, Self::LeftArm, Self::RightLeg, Self::LeftLeg];
}

impl Depth {
    pub const ALL: [Self; 2] = [Self::Inner, Self::Outer];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    Greyscale,
    Sepia,
    Invert,
    Lighten,
    Darken,
    Tint([u8; 3]),
}

impl Filter {
    fn apply(self, [r, g, b]: [u8; 3]) -> [u8; 3] {
        let (red, green, blue) = (r as f32, g as f32, b as f32);
        let grey = 0.299 * red + 0.587 * green + 0.114 * blue;
        match self {
            Self::Greyscale => [grey; 3],
            Self::Sepia => [
                0.393 * red + 0.769 * green + 0.189 * blue,
                0.349 * red + 0.686 * green + 0.168 * blue,
                0.272 * red + 0.534 * green + 0.131 * blue,
            ],
            Self::Invert => [255. - red, 255. - green, 255. - blue],
            Self::Lighten => [255.; 3],
            Self::Darken => [0.; 3],
            // Keeps the shading of the skin, only the color changes
            Self::Tint(color) => color.map(|channel| channel as f32 * grey / 255.),
        }.map(|channel| channel.round().clamp(0., 255.) as u8)
    }
}

/// Which part a filter changes, on both its layers
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Everything,
    Part(Part),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edit {
    /// Colors by their place on the skin, a color without opacity makes a hole
    Paint(#[serde(with = "pixel_list")] BTreeMap<(u8, u8), [u8; 4]>),
    /// A picture made of characters. A space leaves the skin as it is.
    Stamp {
        x: u8,
        y: u8,
        colors: BTreeMap<char, String>,
        rows: Vec<String>,
    },
    Filter {
        filter: Filter,
        amount: f32,
        #[serde(default)]
        scope: Scope,
    },
}

/// JSON only has text as keys, so the pixels are written as a list
mod pixel_list {
    use super::*;

    pub fn serialize<S: serde::Serializer>(pixels: &BTreeMap<(u8, u8), [u8; 4]>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(pixels.iter())
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<(u8, u8), [u8; 4]>, D::Error> {
        Ok(Vec::<((u8, u8), [u8; 4])>::deserialize(deserializer)?.into_iter().collect())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// Only layers from a preset have a name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    pub edit: Edit,
}

impl Layer {
    pub fn new(edit: Edit) -> Self {
        Self { name: None, hidden: false, edit }
    }
}

fn parse_color(text: &str) -> Option<[u8; 4]> {
    let mut color = [0, 0, 0, 255];
    let text = text.strip_prefix('#')?;
    if text.len() != 6 && text.len() != 8 {
        return None;
    }
    hex::decode_to_slice(text, &mut color[..text.len() / 2]).ok()?;
    Some(color)
}

/// Inner parts are drawn without holes by the game, so nothing can make one there
fn put(image: &mut RgbaImage, x: u32, y: u32, color: [u8; 4], slim: bool) {
    if x >= SIZE || y >= SIZE || (color[3] == 0 && is_inner(x, y, slim)) {
        return;
    }
    image.put_pixel(x, y, Rgba(color));
}

fn is_inner(x: u32, y: u32, slim: bool) -> bool {
    Part::ALL.into_iter().any(|part| PartArea::new(part, Depth::Inner, slim).side_at(x, y).is_some())
}

fn apply(image: &mut RgbaImage, edit: &Edit, slim: bool) {
    match edit {
        Edit::Paint(pixels) => for ((x, y), color) in pixels {
            put(image, *x as u32, *y as u32, *color, slim);
        },
        Edit::Stamp { x, y, colors, rows } => for (row, line) in rows.iter().enumerate() {
            for (column, key) in line.chars().enumerate() {
                if let Some(color) = colors.get(&key).and_then(|color| parse_color(color)) {
                    put(image, *x as u32 + column as u32, *y as u32 + row as u32, color, slim);
                }
            }
        },
        Edit::Filter { filter, amount, scope } => {
            let amount = amount.clamp(0., 1.);
            let mut change = |x, y| {
                let Rgba([r, g, b, alpha]) = *image.get_pixel(x, y);
                if alpha == 0 {
                    return;
                }
                let new = filter.apply([r, g, b]);
                let mix = |old: u8, new: u8| (old as f32 + (new as f32 - old as f32) * amount).round() as u8;
                image.put_pixel(x, y, Rgba([mix(r, new[0]), mix(g, new[1]), mix(b, new[2]), alpha]));
            };
            match scope {
                Scope::Everything => (0..SIZE).for_each(|y| (0..SIZE).for_each(|x| change(x, y))),
                Scope::Part(part) => for depth in Depth::ALL {
                    for (_, area) in PartArea::new(*part, depth, slim).sides() {
                        area.pixels().for_each(|(x, y)| change(x, y));
                    }
                },
            }
        },
    }
}

/// Old skins have no left arm and leg of their own, the game mirrors the right ones
fn upgrade_old_skin(old: &RgbaImage) -> RgbaImage {
    let mut skin = RgbaImage::new(SIZE, SIZE);
    image::imageops::replace(&mut skin, old, 0, 0);
    // A hat without any holes was never meant to be seen
    let hat = PartArea::new(Part::Head, Depth::Outer, false).sides();
    if hat.iter().all(|(_, area)| area.pixels().all(|(x, y)| old.get_pixel(x, y)[3] == 255)) {
        hat.iter().flat_map(|(_, area)| area.pixels()).for_each(|(x, y)| skin.put_pixel(x, y, CLEAR));
    }
    for (from, to) in [(Part::RightArm, Part::LeftArm), (Part::RightLeg, Part::LeftLeg)] {
        let from = PartArea::new(from, Depth::Inner, false).sides();
        for (side, target) in PartArea::new(to, Depth::Inner, false).sides() {
            let mirrored = match side {
                Side::Left => Side::Right,
                Side::Right => Side::Left,
                side => side,
            };
            let Some((_, source)) = from.iter().find(|(side, _)| *side == mirrored) else { continue };
            for (x, y) in target.pixels() {
                let color = *old.get_pixel(source.x + source.width - 1 - (x - target.x), source.y + y - target.y);
                skin.put_pixel(x, y, color);
            }
        }
    }
    skin
}

/// A skin that is being edited
#[derive(Clone)]
pub struct SkinDraft {
    source: Arc<RgbaImage>,
    slim: bool,
    layers: Vec<Layer>,
    undo: Vec<Vec<Layer>>,
    redo: Vec<Vec<Layer>>,
    /// The layer whose amount was changed last, dragging a slider is only one step back
    adjusting: Option<usize>,
    /// The layers that were saved last
    saved: Vec<Layer>,
}

impl SkinDraft {
    pub fn open(png: &[u8], variant: SkinVariant) -> Option<Self> {
        let image = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?.into_rgba8();
        let (source, slim) = match image.dimensions() {
            (64, 32) => (upgrade_old_skin(&image), false),
            (64, 64) => {
                let slim = match variant {
                    SkinVariant::Classic => false,
                    SkinVariant::Slim => true,
                    SkinVariant::Other => image.get_pixel(54, 20)[3] < 20,
                };
                (image, slim)
            },
            _ => return None,
        };
        Some(Self {
            source: Arc::new(source), slim, layers: Vec::new(), undo: Vec::new(), redo: Vec::new(),
            adjusting: None, saved: Vec::new(),
        })
    }

    pub fn is_slim(&self) -> bool {
        self.slim
    }

    pub fn variant(&self) -> SkinVariant {
        if self.slim { SkinVariant::Slim } else { SkinVariant::Classic }
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.layers != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.layers.clone();
    }

    /// For when more was painted while it was being saved
    pub fn take_saved_from(&mut self, other: &Self) {
        self.saved = other.saved.clone();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn remember(&mut self) {
        self.adjusting = None;
        self.redo.clear();
        self.undo.push(self.layers.clone());
        if self.undo.len() > MAX_HISTORY {
            self.undo.remove(0);
        }
    }

    pub fn undo(&mut self) {
        if let Some(layers) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.layers, layers));
            self.adjusting = None;
        }
    }

    pub fn redo(&mut self) {
        if let Some(layers) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.layers, layers));
            self.adjusting = None;
        }
    }

    /// Puts layers on top of the others
    pub fn add(&mut self, layers: impl IntoIterator<Item = Layer>) {
        self.remember();
        self.layers.extend(layers);
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.layers.len() {
            self.remember();
            self.layers.remove(index);
        }
    }

    pub fn clear(&mut self) {
        if !self.layers.is_empty() {
            self.remember();
            self.layers.clear();
        }
    }

    pub fn toggle_hidden(&mut self, index: usize) {
        if index < self.layers.len() {
            self.remember();
            self.layers[index].hidden ^= true;
        }
    }

    pub fn swap(&mut self, a: usize, b: usize) {
        if a < self.layers.len() && b < self.layers.len() {
            self.remember();
            self.layers.swap(a, b);
        }
    }

    pub fn set_amount(&mut self, index: usize, value: f32) {
        if !matches!(self.layers.get(index), Some(Layer { edit: Edit::Filter { amount, .. }, .. }) if *amount != value) {
            return;
        }
        if self.adjusting != Some(index) {
            self.remember();
            self.adjusting = Some(index);
        }
        if let Edit::Filter { amount, .. } = &mut self.layers[index].edit {
            *amount = value;
        }
    }

    /// Finds the layer to paint on, or adds one. What follows until the next call is one step back.
    pub fn start_painting(&mut self, preferred: Option<usize>) -> usize {
        self.remember();
        let can_paint = |layer: &Layer| !layer.hidden && layer.name.is_none() && matches!(layer.edit, Edit::Paint(_));
        if let Some(index) = preferred && self.layers.get(index).is_some_and(can_paint) {
            return index;
        }
        if !self.layers.last().is_some_and(can_paint) {
            self.layers.push(Layer::new(Edit::Paint(BTreeMap::new())));
        }
        self.layers.len() - 1
    }

    pub fn paint(&mut self, layer: usize, pixels: impl IntoIterator<Item = (u32, u32)>, color: [u8; 3]) {
        if let Some(Layer { edit: Edit::Paint(painted), .. }) = self.layers.get_mut(layer) {
            painted.extend(pixels.into_iter().map(|(x, y)| ((x as u8, y as u8), [color[0], color[1], color[2], 255])));
        }
    }

    /// Makes a hole in an outer part. An inner part gets back what is below the paint.
    pub fn erase(&mut self, layer: usize, pixels: impl IntoIterator<Item = (u32, u32)>) {
        let slim = self.slim;
        if let Some(Layer { edit: Edit::Paint(painted), .. }) = self.layers.get_mut(layer) {
            for (x, y) in pixels {
                let key = (x as u8, y as u8);
                if is_inner(x, y, slim) {
                    painted.remove(&key);
                } else {
                    painted.insert(key, [0; 4]);
                }
            }
        }
    }

    /// The skin with all visible layers on top
    pub fn flatten(&self) -> RgbaImage {
        let mut image = (*self.source).clone();
        for layer in self.layers.iter().filter(|layer| !layer.hidden) {
            apply(&mut image, &layer.edit, self.slim);
        }
        if self.slim {
            // The column that slim arms don't use tells them apart from the normal ones
            for (part, depth) in [Part::RightArm, Part::LeftArm].into_iter().flat_map(|part| Depth::ALL.map(|depth| (part, depth))) {
                let slim = PartArea::new(part, depth, true);
                let wide = PartArea::new(part, depth, false);
                wide.sides().into_iter().flat_map(|(_, area)| area.pixels())
                    .filter(|(x, y)| slim.side_at(*x, *y).is_none())
                    .for_each(|(x, y)| image.put_pixel(x, y, CLEAR));
            }
        }
        image
    }
}

pub fn to_png(image: &RgbaImage) -> UniqueBytes {
    let mut bytes = Vec::new();
    // Writing to memory can't fail, and the size of the image is always right
    _ = image.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png);
    bytes.into()
}

/// The connected pixels of one color around a point, without leaving the side of the box
pub fn same_color_around(image: &RgbaImage, area: Area, x: u32, y: u32) -> Vec<(u32, u32)> {
    if !area.contains(x, y) {
        return Vec::new();
    }
    let color = *image.get_pixel(x, y);
    let mut found = Vec::new();
    let mut open = vec![(x, y)];
    while let Some((x, y)) = open.pop() {
        if !area.contains(x, y) || *image.get_pixel(x, y) != color || found.contains(&(x, y)) {
            continue;
        }
        found.push((x, y));
        open.extend([(x + 1, y), (x, y + 1), (x.wrapping_sub(1), y), (x, y.wrapping_sub(1))]);
    }
    found
}

/// The pixels between two points, a fast mouse skips some
pub fn line((x0, y0): (u32, u32), (x1, y1): (u32, u32)) -> Vec<(u32, u32)> {
    let steps = x0.abs_diff(x1).max(y0.abs_diff(y1)).max(1);
    let between = |a: u32, b: u32, step: u32| (a as f32 + (b as f32 - a as f32) * step as f32 / steps as f32).round() as u32;
    (0..=steps).map(|step| (between(x0, x1, step), between(y0, y1, step))).collect()
}

/// Layers that can be put on any skin
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub layers: Vec<Layer>,
}

impl Preset {
    /// The layers, called like the preset
    pub fn named_layers(&self, name: &str) -> Vec<Layer> {
        self.layers.iter().cloned().map(|layer| Layer { name: Some(name.to_owned()), ..layer }).collect()
    }
}

/// The presets that come with the launcher, by an id that their translated names go by
pub fn built_in_presets() -> Vec<(&'static str, Preset)> {
    [
        ("santa_hat", include_str!("../../../assets/skin_presets/santa_hat.json")),
        ("pumpkin_head", include_str!("../../../assets/skin_presets/pumpkin_head.json")),
        ("ghost", include_str!("../../../assets/skin_presets/ghost.json")),
        ("old_photo", include_str!("../../../assets/skin_presets/old_photo.json")),
    ].into_iter().filter_map(|(id, json)| Some((id, serde_json::from_str(json).ok()?))).collect()
}

/// Reads the presets in a folder. Files that aren't presets are left out and written to the log.
pub fn read_presets(folder: &Path) -> Vec<Preset> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut presets = entries.flatten().map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json")))
        .filter(|path| path.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_PRESET_SIZE))
        .filter_map(|path| {
            let text = std::fs::read(&path).ok()?;
            serde_json::from_slice::<Preset>(&text)
                .inspect_err(|error| log::warn!("Ignoring skin preset {:?}: {error}", path.file_name()))
                .ok()
        })
        .collect::<Vec<_>>();
    presets.sort_by_key(|preset| preset.name.to_lowercase());
    presets
}

/// Saves a preset as a new file, one with the same name is kept
pub fn save_preset(folder: &Path, preset: &Preset) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let name = sanitize_filename::sanitize_with_options(&preset.name, sanitize_filename::Options { windows: true, ..Default::default() });
    let name = if name.trim().is_empty() { "preset" } else { name.trim() };
    let path = (1..).map(|number| folder.join(if number == 1 { format!("{name}.json") } else { format!("{name} ({number}).json") }))
        .find(|path| !path.exists()).unwrap_or_else(|| folder.join("preset.json"));
    let temporary = path.with_extension("json.new");
    {
        let mut file = std::fs::File::create(&temporary)?;
        serde_json::to_writer(&mut file, preset)?;
        file.sync_all()?;
    }
    std::fs::rename(&temporary, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skin_renderer::{HeadLook, determine_skin_variant, render_skin_3d};

    /// Every pixel has its own color
    fn skin(height: u32) -> UniqueBytes {
        to_png(&RgbaImage::from_fn(64, height, |x, y| {
            let outer = y < 16 && x >= 32 && (x + y) % 3 == 0;
            Rgba([x as u8 * 4, y as u8 * 4, 90, if outer { 0 } else { 255 }])
        }))
    }

    fn draft() -> SkinDraft {
        SkinDraft::open(&skin(64), SkinVariant::Classic).unwrap()
    }

    #[test]
    fn unchanged_without_layers() {
        let png = skin(64);
        let original = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(SkinDraft::open(&png, SkinVariant::Classic).unwrap().flatten(), original);
        assert!(SkinDraft::open(&to_png(&RgbaImage::new(128, 128)), SkinVariant::Classic).is_none());
        assert!(SkinDraft::open(b"not a picture", SkinVariant::Classic).is_none());
    }

    #[test]
    fn sides_do_not_overlap() {
        for slim in [false, true] {
            let mut seen = std::collections::HashSet::new();
            for part in Part::ALL {
                for depth in Depth::ALL {
                    for (_, area) in PartArea::new(part, depth, slim).sides() {
                        for pixel in area.pixels() {
                            assert!(pixel.0 < 64 && pixel.1 < 64);
                            assert!(seen.insert(pixel), "{part:?} {depth:?} {pixel:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn old_skins_look_the_same() {
        let old = skin(32);
        let new = to_png(&SkinDraft::open(&old, SkinVariant::Slim).unwrap().flatten());
        for yaw in [0., 50., 130., 180., -50., -130.] {
            for pitch in [-30., 30.] {
                let render = |png: &[u8]| render_skin_3d(png, None, SkinVariant::Classic, 120, 200, yaw, pitch, 0., 0., 1., HeadLook::default()).unwrap();
                let (a, b) = (render(&old), render(&new));
                let different = a.pixels().zip(b.pixels()).filter(|(a, b)| a != b).count();
                // Mirrored edges can round to the pixel next to them
                assert!(different < 200, "{different} pixels differ at {yaw} {pitch}");
            }
        }
    }

    #[test]
    fn paints_and_goes_back() {
        let mut draft = draft();
        let before = draft.flatten();
        let layer = draft.start_painting(None);
        draft.paint(layer, line((8, 8), (11, 8)), [1, 2, 3]);
        assert_eq!(*draft.flatten().get_pixel(10, 8), Rgba([1, 2, 3, 255]));
        assert!(draft.has_unsaved_changes());
        assert_eq!(draft.start_painting(None), layer);
        draft.paint(layer, [(12, 8)], [1, 2, 3]);
        assert_eq!(draft.layers().len(), 1);
        draft.undo();
        assert_ne!(*draft.flatten().get_pixel(12, 8), Rgba([1, 2, 3, 255]));
        assert_eq!(*draft.flatten().get_pixel(11, 8), Rgba([1, 2, 3, 255]));
        draft.undo();
        assert_eq!(draft.flatten(), before);
        assert!(!draft.has_unsaved_changes() && !draft.can_undo());
        draft.redo();
        assert_eq!(*draft.flatten().get_pixel(10, 8), Rgba([1, 2, 3, 255]));
    }

    #[test]
    fn only_outer_parts_get_holes() {
        let mut draft = draft();
        let before = draft.flatten();
        let layer = draft.start_painting(None);
        draft.paint(layer, [(8, 8), (41, 9)], [1, 2, 3]);
        draft.erase(layer, [(8, 8), (41, 9)]);
        let after = draft.flatten();
        assert_eq!(after.get_pixel(8, 8), before.get_pixel(8, 8));
        assert_eq!(after.get_pixel(41, 9)[3], 0);
    }

    #[test]
    fn filters_only_their_part() {
        let mut draft = draft();
        let before = draft.flatten();
        draft.add([Layer::new(Edit::Filter { filter: Filter::Greyscale, amount: 1., scope: Scope::Part(Part::Head) })]);
        let after = draft.flatten();
        let Rgba([r, g, b, _]) = *after.get_pixel(10, 10);
        assert!(r == g && g == b);
        assert_eq!(after.get_pixel(20, 20), before.get_pixel(20, 20));
        // Holes stay holes
        assert!(before.pixels().zip(after.pixels()).all(|(a, b)| a[3] == b[3]));
        draft.set_amount(0, 0.5);
        draft.set_amount(0, 0.);
        assert_eq!(draft.flatten(), before);
        draft.undo();
        assert_eq!(draft.flatten(), after);
        draft.toggle_hidden(0);
        assert_eq!(draft.flatten(), before);
    }

    #[test]
    fn slim_skins_stay_slim() {
        let mut draft = SkinDraft::open(&skin(64), SkinVariant::Slim).unwrap();
        draft.add([Layer::new(Edit::Filter { filter: Filter::Lighten, amount: 1., scope: Scope::Everything })]);
        assert!(matches!(determine_skin_variant(&to_png(&draft.flatten())), Some(SkinVariant::Slim)));
    }

    #[test]
    fn fills_within_one_side() {
        let image = RgbaImage::new(64, 64);
        let (_, front) = PartArea::new(Part::Head, Depth::Inner, false).side_at(8, 8).unwrap();
        assert_eq!(same_color_around(&image, front, 10, 10).len(), 64);
        assert!(same_color_around(&image, front, 0, 0).is_empty());
        assert_eq!(line((0, 0), (3, 1)).len(), 4);
        assert_eq!(line((2, 2), (2, 2)).last(), Some(&(2, 2)));
    }

    #[test]
    fn presets_work() {
        let presets = built_in_presets();
        assert_eq!(presets.len(), 4);
        for (id, preset) in &presets {
            let mut draft = draft();
            let before = draft.flatten();
            draft.add(preset.named_layers(id));
            assert_ne!(draft.flatten(), before, "{id} changes nothing");
            for layer in &preset.layers {
                if let Edit::Stamp { x, y, colors, rows } = &layer.edit {
                    assert!(colors.values().all(|color| parse_color(color).is_some()), "{id}");
                    assert!(*y as usize + rows.len() <= 64, "{id}");
                    for row in rows {
                        assert!(*x as usize + row.chars().count() <= 64, "{id}");
                        assert!(row.chars().all(|key| key == ' ' || colors.contains_key(&key)), "{id}: {row}");
                    }
                }
            }
        }
    }

    #[test]
    fn saves_and_reads_presets() {
        let folder = std::env::temp_dir().join(format!("unlucky_skin_presets_{}", std::process::id()));
        let mut draft = draft();
        let layer = draft.start_painting(None);
        draft.paint(layer, [(8, 8)], [1, 2, 3]);
        let preset = Preset { name: "My: preset".into(), layers: draft.layers().to_vec() };
        let first = save_preset(&folder, &preset).unwrap();
        assert_ne!(first, save_preset(&folder, &preset).unwrap());
        std::fs::write(folder.join("broken.json"), "{").unwrap();
        let read = read_presets(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(read, [preset.clone(), preset]);
    }
}
