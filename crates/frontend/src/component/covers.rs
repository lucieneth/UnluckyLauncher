//! Instance covers taken from the instance's own `screenshots` folder.
//!
//! Folder scans and image decoding both run on the background executor, so a
//! card shows its fallback art for a frame or two instead of stalling the UI.

use std::{
    collections::VecDeque,
    path::Path,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use gpui::{App, RenderImage};
use image::Frame;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{entity::instance::InstanceEntry, interface_config::InterfaceConfig};

/// How long a folder listing is trusted before it is scanned again.
const RESCAN_AFTER: Duration = Duration::from_secs(20);
/// The picker shows at most this many screenshots.
pub const MAX_LISTED: usize = 48;
/// Decoded thumbnails kept in memory; older ones are released.
const MAX_THUMBNAILS: usize = 96;

pub const CARD_WIDTH: u32 = 640;
pub const HERO_WIDTH: u32 = 1600;
pub const PICKER_WIDTH: u32 = 320;

struct Listing {
    scanned: Instant,
    shots: Arc<[Arc<Path>]>,
}

#[derive(Default)]
struct Covers {
    listings: FxHashMap<Arc<Path>, Listing>,
    scanning: FxHashSet<Arc<Path>>,
    thumbnails: FxHashMap<(Arc<Path>, u32), Option<Arc<RenderImage>>>,
    order: VecDeque<(Arc<Path>, u32)>,
}

impl gpui::Global for Covers {}

/// Newest first. `None` until the first scan of the folder has finished.
pub fn screenshots(dot_minecraft: &Arc<Path>, cx: &mut App) -> Option<Arc<[Arc<Path>]>> {
    let covers = cx.default_global::<Covers>();
    let listing = covers.listings.get(dot_minecraft);
    let stale = listing.is_none_or(|listing| listing.scanned.elapsed() > RESCAN_AFTER);
    let shots = listing.map(|listing| listing.shots.clone());

    if stale && covers.scanning.insert(dot_minecraft.clone()) {
        let folder = dot_minecraft.clone();
        let scan = cx.background_executor().spawn({
            let folder = folder.clone();
            async move { scan(&folder.join("screenshots")) }
        });
        cx.spawn(async move |cx| {
            let shots = scan.await;
            let _ = cx.update(|cx| {
                let covers = cx.default_global::<Covers>();
                covers.scanning.remove(&folder);
                let changed = covers.listings.get(&folder).is_none_or(|old| old.shots != shots);
                covers.listings.insert(folder, Listing { scanned: Instant::now(), shots });
                if changed {
                    cx.refresh_windows();
                }
            });
        }).detach();
    }

    shots
}

fn scan(folder: &Path) -> Arc<[Arc<Path>]> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Arc::from([]);
    };
    let mut shots: Vec<(SystemTime, Arc<Path>)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, Arc::from(entry.path())))
        })
        .collect();
    shots.sort_by(|a, b| b.0.cmp(&a.0));
    shots.into_iter().take(MAX_LISTED).map(|(_, path)| path).collect()
}

/// The screenshot the user picked for this instance, or the newest one.
pub fn cover_path(entry: &InstanceEntry, cx: &mut App) -> Option<Arc<Path>> {
    let shots = screenshots(&entry.dot_minecraft_folder, cx)?;
    let chosen = InterfaceConfig::get(cx).instance_covers.get(&entry.name).cloned();
    if let Some(chosen) = chosen
        && let Some(found) = shots.iter().find(|path| path.file_name().is_some_and(|name| name == chosen.as_str()))
    {
        return Some(found.clone());
    }
    shots.first().cloned()
}

/// A decoded copy of `path` no wider than `width`. Starts decoding and returns
/// `None` the first time; the window is refreshed when the image is ready.
pub fn thumbnail(path: &Arc<Path>, width: u32, cx: &mut App) -> Option<Arc<RenderImage>> {
    let key = (path.clone(), width);
    let covers = cx.default_global::<Covers>();
    if let Some(state) = covers.thumbnails.get(&key) {
        return state.clone();
    }
    covers.thumbnails.insert(key.clone(), None);

    let decode = cx.background_executor().spawn({
        let path = path.clone();
        async move { decode(&path, width) }
    });
    cx.spawn(async move |cx| {
        let image = decode.await;
        let _ = cx.update(|cx| {
            let Some(image) = image else {
                // Leave the failed entry as `None` so a broken file is not retried every frame.
                return;
            };
            let covers = cx.default_global::<Covers>();
            covers.thumbnails.insert(key.clone(), Some(image));
            covers.order.push_back(key);
            let mut evicted = Vec::new();
            while covers.order.len() > MAX_THUMBNAILS {
                if let Some(oldest) = covers.order.pop_front()
                    && let Some(Some(image)) = covers.thumbnails.remove(&oldest)
                {
                    evicted.push(image);
                }
            }
            for image in evicted {
                cx.drop_image(image, None);
            }
            cx.refresh_windows();
        });
    }).detach();

    None
}

fn decode(path: &Path, width: u32) -> Option<Arc<RenderImage>> {
    let image = match image::open(path) {
        Ok(image) => image,
        Err(error) => {
            log::warn!("Unable to read screenshot {}: {error}", path.display());
            return None;
        }
    };
    let image = if image.width() > width {
        let height = ((image.height() as f64 * width as f64 / image.width() as f64).round() as u32).max(1);
        image.thumbnail(width, height)
    } else {
        image
    };
    let mut data = image.into_rgba8();
    for pixel in data.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([Frame::new(data)])))
}

/// The decoded cover for an instance at the given width, if it has screenshots.
pub fn cover(entry: &InstanceEntry, width: u32, cx: &mut App) -> Option<Arc<RenderImage>> {
    let path = cover_path(entry, cx)?;
    thumbnail(&path, width, cx)
}
