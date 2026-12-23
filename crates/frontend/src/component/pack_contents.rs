//! What is in a shared pack, for the one who makes it and the one who gets it

use bridge::share::{LeftOutReason, ShareSource};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, h_flex};
use schema::loader::Loader;

pub fn describe_source(source: &ShareSource) -> SharedString {
    match source {
        ShareSource::Modrinth => "Modrinth".into(),
        ShareSource::Curseforge => "CurseForge".into(),
        ShareSource::UnluckyClient => "GitHub".into(),
        ShareSource::Website(website) => SharedString::from(website),
        ShareSource::Bundled => t::share::source::bundled().into(),
        ShareSource::Unknown => t::share::source::unknown().into(),
    }
}

pub fn describe_reason(reason: LeftOutReason) -> SharedString {
    match reason {
        LeftOutReason::Secret => t::share::left_out::secret(),
        LeftOutReason::Personal => t::share::left_out::personal(),
        LeftOutReason::Generated => t::share::left_out::generated(),
        LeftOutReason::TooLarge => t::share::left_out::too_large(),
        LeftOutReason::Unsupported => t::share::left_out::unsupported(),
        LeftOutReason::Unreadable => t::share::left_out::unreadable(),
    }.into()
}

/// The game that the pack is for, like `Minecraft 1.20.4 · Fabric 0.16.0`
pub fn describe_game(minecraft_version: &str, loader: Loader, loader_version: Option<&str>) -> SharedString {
    let mut text = format!("Minecraft {minecraft_version}");
    if loader != Loader::Vanilla {
        text.push_str(" · ");
        text.push_str(loader.pretty_name());
        if let Some(version) = loader_version {
            text.push(' ');
            text.push_str(version);
        }
    }
    text.into()
}

pub fn row(name: impl IntoElement, details: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .w_full()
        .gap_3()
        .justify_between()
        .text_sm()
        .child(div().flex_1().min_w_0().overflow_hidden().child(name))
        .child(div().flex_shrink_0().text_color(cx.theme().muted_foreground).child(details.into()))
}

pub fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div().w_full().text_sm().text_color(cx.theme().muted_foreground).child(text.into())
}
