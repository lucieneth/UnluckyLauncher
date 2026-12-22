use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use atomic_time::AtomicInstant;
use gpui::{App, RenderImage};
use image::{imageops::FilterType, Frame};
use intrusive_collections::{LinkedList, LinkedListLink, intrusive_adapter};
use rustc_hash::FxHashMap;
use schema::unique_bytes::UniqueBytes;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub enum ImageTransformation {
    None,
    Resize {
        width: u32,
        height: u32,
    },
    ResizeToWidth {
        width: u32,
    },
    CropAndScale {
        min_x: u32,
        min_y: u32,
        width: u32,
        height: u32,
        scale: u32,
    }
}

struct CacheEntry {
    link: LinkedListLink,
    source: UniqueBytes,
    transform: ImageTransformation,
    expiring: AtomicInstant,
    /// `None` while the image is still decoding in the background, or if it failed.
    value: RefCell<Option<Arc<RenderImage>>>,
    pending: std::cell::Cell<bool>,
}

intrusive_adapter!(CacheEntryAdapter = Rc<CacheEntry>: CacheEntry { link: LinkedListLink });

#[derive(Default)]
struct PngRenderCache {
    map: FxHashMap<(UniqueBytes, ImageTransformation), Rc<CacheEntry>>,
    expiring: LinkedList<CacheEntryAdapter>,
    submitted_cleanup: bool,
    blank: Option<Arc<RenderImage>>,
}

impl gpui::Global for PngRenderCache {}

// Long enough that switching pages back and forth doesn't decode the same icons again.
const EXPIRY_SECONDS: u64 = 30;

pub fn render(image: UniqueBytes, cx: &mut App) -> gpui::Img {
    render_with_transform(image, ImageTransformation::None, cx)
}

pub fn render_with_transform(image: UniqueBytes, transform: ImageTransformation, cx: &mut App) -> gpui::Img {
    let cache = cx.default_global::<PngRenderCache>();

    let lookup = cache.get_or_create(image.clone(), transform);
    // A transparent pixel keeps the layout stable without flashing the "missing" icon.
    let blank = cache.blank.get_or_insert_with(|| {
        Arc::new(RenderImage::new([Frame::new(image::RgbaImage::new(1, 1))]))
    }).clone();

    let result = match lookup {
        Lookup::Ready(result) => gpui::img(result),
        Lookup::Failed => gpui::img(gpui::ImageSource::Resource(gpui::Resource::Embedded("images/missing.png".into()))),
        Lookup::Decoding { start } => {
            if start {
                // Decode and resize off the UI thread, then fill the entry and redraw.
                let decode = cx.background_executor().spawn({
                    let image = image.clone();
                    async move { decode(&image, transform) }
                });
                cx.spawn(async move |cx| {
                    let decoded = decode.await;
                    let _ = cx.update_global(|cache: &mut PngRenderCache, cx| {
                        if let Some(entry) = cache.map.get(&(image, transform)) {
                            *entry.value.borrow_mut() = decoded.map(Arc::new);
                            entry.pending_done();
                        }
                        cx.refresh_windows();
                    });
                }).detach();
            }
            gpui::img(blank)
        },
    };

    let cache = cx.default_global::<PngRenderCache>();
    if !cache.submitted_cleanup {
        cache.submitted_cleanup = true;
        cx.spawn(async |cx| {
            let _ = cx.update_global(|cache: &mut PngRenderCache, cx| {
                let now = Instant::now();
                let mut cursor = cache.expiring.front_mut();
                while let Some(entry) = cursor.get() {
                    if now > entry.expiring.load(Ordering::Relaxed) {
                        let entry = cursor.remove().expect("present");
                        cache.map.remove(&(entry.source.clone(), entry.transform)).expect("present");

                        debug_assert_eq!(Rc::strong_count(&entry), 1);

                        if let Some(image) = entry.value.borrow().as_ref() {
                            cx.drop_image(image.clone(), None);
                        }
                    } else {
                        break;
                    }
                }
                cache.submitted_cleanup = false;
            });
        }).detach();
    }

    result
}

enum Lookup {
    Ready(Arc<RenderImage>),
    Failed,
    /// `start` is true for the call that must kick off the decode.
    Decoding { start: bool },
}

impl CacheEntry {
    fn pending_done(&self) {
        self.pending.set(false);
    }
}

impl PngRenderCache {
    fn get_or_create(&mut self, image: UniqueBytes, transform: ImageTransformation) -> Lookup {
        let key = (image, transform);

        if let Some(result) = self.map.get(&key) {
            // Update expiry
            result.expiring.store(Instant::now() + Duration::from_secs(EXPIRY_SECONDS), Ordering::Relaxed);
            unsafe {
                self.expiring.cursor_mut_from_ptr(Rc::as_ptr(result)).remove();
            }
            self.expiring.push_back(result.clone());

            return match result.value.borrow().clone() {
                Some(image) => Lookup::Ready(image),
                None if result.pending.get() => Lookup::Decoding { start: false },
                None => Lookup::Failed,
            };
        }

        let entry = Rc::new(CacheEntry {
            link: LinkedListLink::new(),
            source: key.0.clone(),
            transform,
            expiring: AtomicInstant::new(Instant::now() + Duration::from_secs(EXPIRY_SECONDS)),
            value: RefCell::new(None),
            pending: std::cell::Cell::new(true),
        });
        self.map.insert(key, entry.clone());
        self.expiring.push_back(entry);

        Lookup::Decoding { start: true }
    }
}

fn decode(bytes: &UniqueBytes, transform: ImageTransformation) -> Option<RenderImage> {
    // CatmullRom is close to Lanczos3 for downscaling icons at a fraction of the cost.
    // Bedrock world pictures are JPEG; everything else is PNG.
    let format = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Jpeg) => image::ImageFormat::Jpeg,
        _ => image::ImageFormat::Png,
    };
    let result = image::load_from_memory_with_format(bytes, format).map(|mut image| {
        match transform {
            ImageTransformation::None => {},
            ImageTransformation::Resize { width, height } => {
                let old_width = image.width();
                let old_height = image.height();
                if old_width != width || old_height != height {
                    let filter = if old_width > width || old_height > height {
                        FilterType::CatmullRom
                    } else {
                        FilterType::Nearest
                    };
                    image = image.resize(width, height, filter);
                }
            },
            ImageTransformation::ResizeToWidth { width } => {
                let old_width = image.width();
                let old_height = image.height();
                let ratio = width as f64 / old_width as f64;
                let height = ((old_height as f64 * ratio).round() as u32).max(1);
                if old_width != width || old_height != height {
                    let filter = if old_width > width || old_height > height {
                        FilterType::CatmullRom
                    } else {
                        FilterType::Nearest
                    };
                    image = image.resize_exact(width, height, filter);
                }
            },
            ImageTransformation::CropAndScale { min_x, min_y, width, height, scale } => {
                let cropped = image.crop_imm(min_x, min_y, width, height);
                image = cropped.resize_exact(width*scale, height*scale, FilterType::Nearest);
            }
        }

        let mut data = image.into_rgba8();

        // Convert from RGBA to BGRA.
        for pixel in data.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }

        RenderImage::new([Frame::new(data)])
    });

    match result {
        Ok(render_image) => Some(render_image),
        Err(error) => {
            log::warn!("Error loading image: {error:?}");
            None
        },
    }
}
