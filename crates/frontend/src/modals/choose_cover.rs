use std::path::Path;
use std::sync::Arc;

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, StyledExt, WindowExt, h_flex, v_flex};

use crate::deck::pad::OnPress;
use crate::{component::covers, entity::instance::InstanceEntry, interface_config::InterfaceConfig};

/// Pick which of the instance's screenshots is used as its cover.
pub fn open(instance: &InstanceEntry, window: &mut Window, cx: &mut App) {
    let name = instance.name.clone();
    let folder = instance.dot_minecraft_folder.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let shots = covers::screenshots(&folder, cx);
        let chosen = InterfaceConfig::get(cx).instance_covers.get(&name).cloned();
        let theme = cx.theme();
        let (border, primary, muted) = (theme.border, theme.primary, theme.muted_foreground);
        let radius = theme.radius_lg;

        let body = match shots {
            None => div().text_color(muted).child(t::instance::cover::loading()).into_any_element(),
            Some(shots) if shots.is_empty() => v_flex()
                .gap_1()
                .child(div().font_semibold().child(t::instance::cover::empty_title()))
                .child(div().text_sm().text_color(muted).child(t::instance::cover::empty_hint()))
                .into_any_element(),
            Some(shots) => {
                let newest = tile(
                    "cover-auto".into(),
                    None,
                    chosen.is_none(),
                    (border, primary, radius),
                    name.clone(),
                    None,
                    cx,
                );
                let mut tiles = vec![newest.into_any_element()];
                for (index, path) in shots.iter().enumerate() {
                    let file = path.file_name().map(|name| SharedString::from(name.to_string_lossy().into_owned()));
                    let selected = chosen.is_some() && chosen == file;
                    tiles.push(tile(
                        ElementId::NamedInteger("cover".into(), index as u64),
                        Some(path.clone()),
                        selected,
                        (border, primary, radius),
                        name.clone(),
                        file,
                        cx,
                    ).into_any_element());
                }
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .children(tiles)
                    .into_any_element()
            }
        };

        dialog
            .w(px(760.))
            .overlay_closable(true)
            .title(t::instance::cover::title(name.as_ref()))
            .child(div().id("cover-scroll").max_h(px(520.)).overflow_y_scroll().child(body))
    });
}

fn tile(
    id: ElementId,
    path: Option<Arc<Path>>,
    selected: bool,
    (border, primary, radius): (Hsla, Hsla, Pixels),
    instance: SharedString,
    file: Option<SharedString>,
    cx: &mut App,
) -> impl IntoElement {
    let picture = match &path {
        Some(path) => match covers::thumbnail(path, covers::PICKER_WIDTH, cx) {
            Some(image) => gpui::img(image).size_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => div().size_full().bg(gpui::white().opacity(0.05)).into_any_element(),
        },
        None => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .font_semibold()
            .bg(gpui::white().opacity(0.06))
            .child(t::instance::cover::newest())
            .into_any_element(),
    };

    div()
        .id(id)
        .w(px(166.))
        .h(px(94.))
        .rounded(radius)
        .overflow_hidden()
        .border_2()
        .border_color(if selected { primary } else { border.opacity(0.6) })
        .cursor_pointer()
        .hover(|this| this.border_color(primary.opacity(0.7)))
        .child(picture)
        .on_press(move |_, window, cx| {
            let covers = &mut InterfaceConfig::get_mut(cx).instance_covers;
            match &file {
                Some(file) => covers.insert(instance.clone(), file.clone()),
                None => covers.remove(&instance),
            };
            window.close_dialog(cx);
        })
}
