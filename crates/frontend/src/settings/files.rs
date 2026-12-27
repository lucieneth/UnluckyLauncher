use std::{cell::RefCell, rc::Rc};

use gpui::*;
use gpui_component::{h_flex, notification::NotificationType};

use crate::component::controls::Button;
use crate::{FrontendDirectories, component::path_label::PathLabel, settings::{SettingGroup, SettingItem, SettingItemWidget, SettingPage}};

pub(super) fn create_page(window: &mut Window, cx: &mut App) -> SettingPage {
    SettingPage {
        icon: crate::icon::UnluckyIcon::Folder,
        title: t::settings::files,
        groups: vec![
            SettingGroup {
                title: None,
                items: vec![
                    SettingItem {
                        title: t::settings::files::root_folder,
                        description: t::settings::files::root_folder_desc,
                        widget: create_root_folder_widget(window, cx),
                        ..Default::default()
                    },
                ].into(),
                searched_items: None
            },
        ].into(),
        searched_groups: None
    }
}

fn create_root_folder_widget(_window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let root_path = FrontendDirectories::global(cx).canonical_root_folder.clone();
    let path_label = RefCell::new(PathLabel::new(root_path, true));

    SettingItemWidget::Any(Rc::new(move |_, cx| {
        let mut path_label = path_label.borrow_mut();

        let root_path = FrontendDirectories::global(cx).canonical_root_folder.clone();
        if root_path != path_label.path() {
            *path_label = PathLabel::new(root_path.clone(), true);
        }

        h_flex()
            .w_full()
            .gap_2()
            .min_w_0()
            .child(path_label.button("root-folder").min_w_0().flex_shrink(1.0).on_click(move |_, window, cx| {
                crate::open_folder(&root_path, window, cx);
            }))
            .child(Button::new("move-root-folder").flex_shrink_0().label(t::root_move::button()).on_click(cx.listener(|root, _, window, cx| {
                // The update replaces the launcher when it closes, and the move would start it again at the same time
                if crate::UPDATE_INSTALLED.load(std::sync::atomic::Ordering::SeqCst) {
                    crate::notifications::notify(window, NotificationType::Warning, t::root_move::update_first(), cx);
                    return;
                }

                let receiver = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(t::root_move::pick().into()),
                });
                let backend_handle = root.backend_handle.clone();
                window.spawn(cx, async move |cx| {
                    let path = match receiver.await {
                        Ok(Ok(Some(paths))) => paths.into_iter().next(),
                        Ok(Err(error)) => {
                            log::error!("Unable to pick a new root folder: {error}");
                            _ = cx.update(|window, cx| {
                                crate::notifications::notify(window, NotificationType::Error, SharedString::new(error.to_string()), cx);
                            });
                            None
                        },
                        _ => None,
                    };
                    if let Some(path) = path {
                        _ = cx.update(|window, cx| crate::modals::move_root_folder::open(path, backend_handle, window, cx));
                    }
                }).detach();
            })))
            .into_any_element()
    }))
}
