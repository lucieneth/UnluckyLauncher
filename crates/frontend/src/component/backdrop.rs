use std::{path::Path, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;

use crate::{FrontendDirectories, entity::instance::InstanceEntry, interface_config::InterfaceConfig};

/// The user's own screenshots, one picked at random behind pages that show artwork.
pub(crate) const BACKDROPS: &[&str] = &[
    "images/backgrounds/bg1.webp",
    "images/backgrounds/bg2.webp",
    "images/backgrounds/bg3.webp",
    "images/backgrounds/bg4.webp",
    "images/backgrounds/bg5.webp",
];

/// What a backdrop layer shows: bundled art or a picture from the user's backgrounds folder.
#[derive(Clone, PartialEq)]
pub(crate) enum BackdropSource {
    Bundled(usize),
    Custom(Arc<Path>),
}

impl BackdropSource {
    /// A random picture: the user's own when custom backgrounds are on and the folder has any,
    /// otherwise one of ours. Never the same as `previous` when there is a choice.
    pub fn random(previous: Option<&BackdropSource>, cx: &App) -> Self {
        let mut pool: Vec<BackdropSource> = Vec::new();
        if InterfaceConfig::get(cx).custom_backgrounds {
            let folder = cx.global::<FrontendDirectories>().background_folder.clone();
            if let Ok(entries) = std::fs::read_dir(&folder) {
                pool.extend(entries.flatten().map(|entry| entry.path()).filter(|path| {
                    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
                        matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp")
                    })
                }).map(|path| BackdropSource::Custom(path.into())));
            }
        }
        if pool.is_empty() {
            pool.extend((0..BACKDROPS.len()).map(BackdropSource::Bundled));
        }
        if pool.len() > 1 {
            if let Some(previous) = previous {
                pool.retain(|source| source != previous);
            }
        }
        let index = rand::Rng::gen_range(&mut rand::thread_rng(), 0..pool.len());
        pool.swap_remove(index)
    }

    /// Whether a picture that was picked earlier can still be shown
    pub fn is_current(&self, cx: &App) -> bool {
        let custom = InterfaceConfig::get(cx).custom_backgrounds;
        match self {
            BackdropSource::Bundled(_) => !custom,
            BackdropSource::Custom(path) => custom && path.exists(),
        }
    }
}

/// Loads a picture before it is shown, so that it can fade in.
pub(crate) fn preload(source: &BackdropSource, cx: &mut App) {
    let resource = match source {
        BackdropSource::Bundled(index) => Resource::Embedded(BACKDROPS[*index].into()),
        BackdropSource::Custom(path) => Resource::Path(path.clone()),
    };
    drop(cx.fetch_asset::<ImgResourceLoader>(&resource));
}

fn image_layer(source: &BackdropSource) -> Img {
    let image = match source {
        BackdropSource::Bundled(index) => gpui::img(ImageSource::Resource(Resource::Embedded(BACKDROPS[*index].into()))),
        BackdropSource::Custom(path) => gpui::img(path.to_path_buf()),
    };
    image.absolute().inset_0().size_full().object_fit(ObjectFit::Cover)
}

fn artwork() -> Div {
    div().absolute().top_0().left_0().right_0().h(px(440.)).overflow_hidden()
}

pub(crate) fn background_artwork(source: &BackdropSource, cx: &App) -> impl IntoElement {
    artwork().child(image_layer(source)).child(shading(cx))
}

/// One picture turning into another under the same shading. `t` is how visible the new one is.
pub(crate) fn background_crossfade(from: &BackdropSource, to: &BackdropSource, t: f32, cx: &App) -> impl IntoElement {
    artwork().child(image_layer(from)).child(image_layer(to).opacity(t)).child(shading(cx))
}

/// The instance's own cover behind its page, shorter than the shared backdrops so lists stay calm.
pub(crate) fn instance_artwork(instance: &Entity<InstanceEntry>, cx: &mut App) -> AnyElement {
    let art = instance.update(cx, |entry, cx| super::instance_list::instance_art(entry, true, px(0.), cx));
    artwork().h(px(290.)).child(art).child(shading(cx)).into_any_element()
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

