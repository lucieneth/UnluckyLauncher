use std::sync::Arc;

use bridge::{message::{AccountCapesResult, AccountSkinResult, MessageToBackend, UrlOrFile}, modal_action::ModalAction};
use futures::FutureExt;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, tooltip::Tooltip, button::ButtonVariants, h_flex, input::InputState, notification::NotificationType, scroll::ScrollableElement, skeleton::Skeleton, v_flex}
;
use once_cell::sync::Lazy;
use rustc_hash::FxHashMap;
use schema::{minecraft_profile::{SkinState, SkinVariant}, unique_bytes::UniqueBytes};
use uuid::Uuid;
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Input};
use crate::component::fluid_menu::{Align, FluidMenu, Placement};
use crate::{
    component::{player_model_widget::PlayerModelWidget, shrinking_text::ShrinkingText}, data_asset_loader::DataAssetLoader, entity::{DataEntities, account::AccountExt}, icon::UnluckyIcon, interface_config::InterfaceConfig, pages::page::Page, component::section::section_header, png_render_cache::ImageTransformation, skin_thumbnail_cache::SkinThumbnailCache, skin_renderer::determine_skin_variant,
};
use itertools::Either;

pub struct SkinsPage {
    account_skins: FxHashMap<Uuid, AccountSkinResult>,
    account_capes: FxHashMap<Uuid, AccountCapesResult>,
    pending_login: Option<ModalAction>,
    applying_to_account: Option<Uuid>,
    request_account_skin: Option<Task<()>>,
    selected_skin: UniqueBytes,
    selected_cape: Option<(Uuid, Arc<str>)>,
    active_cape: Option<(Uuid, Arc<str>)>,
    pending_apply_cape: bool,
    player_model_widget: Entity<PlayerModelWidget>,
    skin_download_input: Entity<InputState>,
    /// Both popups that add a skin by name or address, so one flows into the other
    add_menu: FluidMenu,
    copy_skin_input: Entity<InputState>,
    add_from_file_task: Task<()>,
    data: DataEntities,
    skin_thumbnail_cache: Entity<SkinThumbnailCache>,
}

pub(crate) static DEFAULT_SKIN: Lazy<UniqueBytes> = Lazy::new(|| UniqueBytes::new(include_bytes!("../../../../assets/images/default_skin.png")));

impl SkinsPage {
    fn render_add_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        const FROM_PLAYER: usize = 0;
        const FROM_URL: usize = 1;

        let page = cx.entity();
        let layer = self.add_menu.layer(Placement::new(Align::Start).width(px(400.)), window, cx, |key, window, _| {
            let (input, confirm) = if key == FROM_PLAYER {
                (&self.copy_skin_input, Button::new("copy-skin-confirm").label(t::skins::copy())
                    .on_click(window.listener_for(&page, |page, _, window, cx| {
                        let username: Arc<str> = page.copy_skin_input.read(cx).value().into();
                        if !username.trim().is_empty() {
                            page.data.backend_handle.send(MessageToBackend::CopyPlayerSkin { username });
                        }
                        page.add_menu.close(window, cx);
                    })))
            } else {
                (&self.skin_download_input, Button::new("download-skin").label(t::skins::download())
                    .on_click(window.listener_for(&page, |page, _, window, cx| {
                        let url: Arc<str> = page.skin_download_input.read(cx).value().into();
                        page.data.backend_handle.send(MessageToBackend::AddToSkinLibrary {
                            source: UrlOrFile::Url { url }
                        });
                        page.add_menu.close(window, cx);
                    })))
            };
            h_flex()
                .p_3()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(input)))
                .child(confirm.primary())
                .into_any_element()
        });

        let trigger = |key: usize, button: Button, input: &Entity<InputState>| {
            let (menu, input) = (self.add_menu.clone(), input.clone());
            self.add_menu.trigger(key, button.primary().small().compact().on_click(move |_, window, cx| {
                menu.toggle(key, window, cx);
                if menu.is_showing(key) {
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
            }))
        };
        h_flex()
            .relative()
            .gap_3()
            .child(self.add_menu.tab())
            .child(trigger(FROM_PLAYER,
                Button::new("copy-skin").label(t::skins::copy_from_player()).icon(UnluckyIcon::Download), &self.copy_skin_input))
            .child(trigger(FROM_URL,
                Button::new("add-url").label(t::skins::add_from_url()).icon(UnluckyIcon::Link), &self.skin_download_input))
            .children(layer)
    }

    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut App) -> Self {
        Self {
            account_skins: FxHashMap::default(),
            account_capes: FxHashMap::default(),
            pending_login: None,
            applying_to_account: None,
            request_account_skin: None,
            selected_skin: DEFAULT_SKIN.clone(),
            selected_cape: None,
            active_cape: None,
            pending_apply_cape: false,
            player_model_widget: cx.new(|cx| PlayerModelWidget::new(cx, DEFAULT_SKIN.clone())),
            skin_download_input: cx.new(|cx| InputState::new(window, cx)),
            add_menu: FluidMenu::default(),
            copy_skin_input: cx.new(|cx| InputState::new(window, cx)),
            add_from_file_task: Task::ready(()),
            data: data.clone(),
            skin_thumbnail_cache: SkinThumbnailCache::new(cx),
        }
    }

    fn can_request_account_skin(&self) -> bool {
        if self.request_account_skin.is_some() {
            return false;
        }
        !self.has_pending_login()
    }

    fn select_skin(&mut self, skin: UniqueBytes, variant: SkinVariant, cx: &mut Context<Self>) {
        self.selected_skin = skin.clone();
        self.player_model_widget.update(cx, |widget, cx| {
            widget.set_skin(cx, skin, variant);
        });
    }

    fn select_cape(&mut self, id: Uuid, url: Arc<str>) {
        self.selected_cape = Some((id, url));
        self.pending_apply_cape = true;
    }

    fn select_no_cape(&mut self, cx: &mut Context<Self>) {
        self.selected_cape = None;
        self.pending_apply_cape = false;
        self.player_model_widget.update(cx, |widget, cx| {
            widget.set_cape(cx, None);
        });
    }

    fn request_account_skin(&mut self, uuid: Uuid, cx: &mut Context<Self>) {
        self.pending_login = None;

        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountSkin {
            account: uuid,
            result: send
        });
        let (send2, recv2) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountCapes {
            account: uuid,
            result: send2
        });

        self.request_account_skin = Some(cx.spawn(async move |page, cx| {
            let skin_result = recv.await;
            let capes_result = recv2.await;

            let _ = page.update(cx, move |page, cx| {
                // Handle skin result
                let mut new_skin = None;
                if let Ok(skin_result) = skin_result {
                    if let AccountSkinResult::Success { skin, variant } = &skin_result {
                        if let Some(skin) = skin.clone() {
                            page.selected_skin = skin.clone();
                            new_skin = Some((skin, *variant));
                        }
                    }
                    page.account_skins.insert(uuid, skin_result);
                }

                // Handle cape result
                page.active_cape = None;
                page.selected_cape = None;
                page.pending_apply_cape = false;
                if let Ok(capes_result) = capes_result {
                    if let AccountCapesResult::Success { capes } = &capes_result {
                        for cape in capes {
                            if cape.state == SkinState::Active {
                                page.active_cape = Some((cape.id, cape.url.clone()));
                                page.selected_cape = page.active_cape.clone();
                                page.pending_apply_cape = true;
                                break;
                            }
                        }
                    }
                    page.account_capes.insert(uuid, capes_result);
                }

                // Update model widget
                page.player_model_widget.update(cx, |widget, cx| {
                    if let Some((skin, variant)) = new_skin {
                        widget.set_skin_and_cape(cx, skin, variant, None);
                    } else {
                        widget.set_cape(cx, None);
                    }
                });
                page.applying_to_account = None;
                page.request_account_skin = None;
                cx.notify();
            });
        }));
    }

    fn has_pending_login(&self) -> bool {
        if let Some(pending_login) = &self.pending_login {
            !pending_login.get_finished_at().is_some() && !pending_login.has_requested_cancel()
        } else {
            false
        }
    }
}

impl Page for SkinsPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for SkinsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let secondary = theme.secondary;
        let secondary_hover = theme.secondary_hover;
        let primary = theme.primary;
        let border = theme.border;
        let panel_bg = theme.popover;
        let muted_fg = theme.muted_foreground;
        let secondary_skeleton = theme.secondary_foreground.opacity(0.5);

        if self.pending_apply_cape && let Some((_, cape_url)) = &self.selected_cape {
            let uri: SharedUri = SharedString::new(cape_url.clone()).into();
            let bytes = window.use_asset::<DataAssetLoader>(&Resource::Uri(uri), cx).flatten();
            if let Some(bytes) = bytes {
                self.player_model_widget.update(cx, |widget, cx| {
                    widget.set_cape(cx, Some(bytes));
                });
                self.pending_apply_cape = false;
            }
        }

        let split = window.viewport_size().width >= px(1130.);
        let mut cape_column = None;
        let mut library = v_flex().w_full().text_xl().items_start();

        let mut active_skin = None;
        let mut active_skin_variant = None;
        let controls;

        if let Some(account) = &self.data.accounts.read(cx).selected_account {
            let uuid = account.uuid;
            let username = account.username(InterfaceConfig::get(cx).hide_usernames);
            if account.offline {
                controls = t::skins::no_offline().into_any_element();
            } else if self.applying_to_account == Some(uuid) {
                if let Some(AccountSkinResult::Success { skin, variant }) = self.account_skins.get(&uuid) {
                    active_skin = skin.clone();
                    active_skin_variant = Some(*variant);
                }

                controls = h_flex()
                    .gap_2()
                    .child(Button::new("reset-changes")
                        .label(t::common::reset())
                        .disabled(true))
                    .child(Button::new("apply-changes")
                        .flex_1()
                        .label(t::common::apply_changes())
                        .primary()
                        .spinner()
                        .loading(true))
                    .into_any_element();
            } else {
                match self.account_skins.get(&uuid) {
                    Some(AccountSkinResult::Success { skin, variant }) => {
                        active_skin = skin.clone();
                        active_skin_variant = Some(*variant);
                        let selected_variant = self.player_model_widget.read(cx).get_variant();
                        let can_apply_changes = if let Some(skin) = skin {
                            *skin != self.selected_skin
                                || *variant != selected_variant
                                || self.active_cape != self.selected_cape
                        } else {
                            self.active_cape != self.selected_cape
                        };
                        controls = h_flex()
                            .gap_2()
                            .child(Button::new("reset-changes")
                                .label(t::common::reset())
                                .disabled(!can_apply_changes)
                                .on_click({
                                    let skin = skin.clone();
                                    let variant = *variant;
                                    cx.listener(move |page, _, _, cx| {
                                        if let Some((cape_id, cape_url)) = &page.active_cape {
                                            page.select_cape(*cape_id, cape_url.clone());
                                        } else {
                                            page.select_no_cape(cx);
                                        }

                                        if let Some(skin) = skin.clone() {
                                            page.select_skin(skin, variant, cx);
                                        }
                                        cx.notify();
                                    })
                                }))
                            .child(Button::new("apply-changes")
                                .flex_1()
                                .label(t::common::apply_changes())
                                .primary()
                                .disabled(!can_apply_changes)
                                .on_click({
                                    let skin = skin.clone();
                                    cx.listener(move |page, _, _, cx| {
                                        if let Some(skin) = &skin && skin != &page.selected_skin {
                                            page.data.backend_handle.send(MessageToBackend::SetAccountSkin {
                                                account: uuid,
                                                skin: page.selected_skin.clone(),
                                                variant: selected_variant
                                            });
                                        }
                                        if page.active_cape != page.selected_cape {
                                            page.data.backend_handle.send(MessageToBackend::SetAccountCape {
                                                account: uuid,
                                                cape: page.selected_cape.as_ref().map(|(id, _)| *id)
                                            });
                                        }
                                        page.data.accounts.update(cx, |_, cx| {
                                            cx.emit(crate::entity::account::AppearanceChanged(uuid));
                                        });
                                        page.applying_to_account = Some(uuid);
                                        page.request_account_skin(uuid, cx);
                                        cx.notify();
                                    })
                                }))
                            .into_any_element();
                    },
                    Some(AccountSkinResult::NeedsLogin) => {
                        controls = Button::new("login")
                            .label(t::skins::login_to_view_edit(&username))
                            .primary()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                let modal_action = ModalAction::default();
                                page.pending_login = Some(modal_action.clone());
                                page.account_skins.remove(&uuid);
                                page.account_capes.remove(&uuid);

                                page.data.backend_handle.send(MessageToBackend::Login {
                                    account: uuid,
                                    modal_action: modal_action.clone(),
                                });

                                let title: SharedString = t::login::title().into();
                                crate::modals::generic::show_modal(window, cx, title, t::login::error().into(), modal_action);
                            })
                        ).into_any_element();
                    },
                    Some(AccountSkinResult::UnableToLoadSkin) => {
                        controls = t::skins::unable_to_load(&username).into_any_element();
                    },
                    None => {
                        if self.can_request_account_skin() {
                            self.request_account_skin(uuid, cx);
                        }
                        controls = t::skins::loading(&username).into_any_element();
                    }
                }
            }

            if let Some(AccountCapesResult::Success { capes }) = self.account_capes.get(&uuid) {
                if !capes.is_empty() {
                    if InterfaceConfig::get(cx).collapse_capes_in_skins_page {
                        library = library
                            .child(h_flex()
                                .id("toggle-capes")
                                .mb_4()
                                .gap_2()
                                .items_center()
                                .cursor_pointer()
                                .child(section_header(UnluckyIcon::Flag, t::skins::capes(), Some(capes.len()), cx.theme()))
                                .child(Icon::new(UnluckyIcon::ChevronLeft).text_color(muted_fg))
                                .on_press(|_, _, cx| {
                                    InterfaceConfig::get_mut(cx).collapse_capes_in_skins_page = false;
                                })
                            )
                    } else {
                        const TRANSFORM: ImageTransformation = ImageTransformation::CropAndScale {
                            min_x: 1,
                            min_y: 1,
                            width: 10,
                            height: 16,
                            scale: 4
                        };

                        let capes_header = section_header(UnluckyIcon::Flag, t::skins::capes(), Some(capes.len()), cx.theme());
                        let cape_buttons = capes.iter().enumerate().map(|(i, cape)| {
                            let selected = self.selected_cape.as_ref().map(|(id, _)| *id) == Some(cape.id);
                            let active = self.active_cape.as_ref().map(|(id, _)| *id) == Some(cape.id);
                            let padding = if selected {
                                px(6.0)
                            } else {
                                px(7.0)
                            };
                            let button = v_flex()
                                .gap_1()
                                .w(px(100.))
                                .h(px(106.))
                                .flex_none()
                                .text_xs()
                                .cursor_pointer()
                                .id(("select-cape", i))
                                .rounded(cx.theme().radius_lg)
                                .items_center()
                                .justify_center()
                                .p(padding)
                                .when_else(selected, |this| {
                                    this.bg(primary.opacity(0.15))
                                        .border_2()
                                        .border_color(primary)
                                }, |this| {
                                    this.bg(secondary)
                                        .border_1()
                                        .border_color(border)
                                        .hover(|style| style.bg(secondary_hover))
                                })
                                .when(active, |this| {
                                    this.child(Icon::new(UnluckyIcon::Flag).text_color(primary).absolute().right(padding).bottom(padding))
                                })
                                .child(ShrinkingText::new(cape.alias.clone().into()))
                                .tooltip({
                                    let alias = SharedString::from(cape.alias.clone());
                                    move |window, cx| Tooltip::new(alias.clone()).build(window, cx)
                                })
                                .on_press({
                                    let cape_url = cape.url.clone();
                                    let uuid = cape.id;
                                    cx.listener(move |page, _, _, cx| {
                                        if page.selected_cape.as_ref().map(|(id, _)| *id) == Some(uuid) {
                                            page.select_no_cape(cx);
                                        } else {
                                            page.select_cape(uuid, cape_url.clone());
                                        }
                                        cx.notify();
                                    })
                                });

                            let uri: SharedUri = SharedString::new(cape.url.clone()).into();
                            let bytes = cx.fetch_asset::<DataAssetLoader>(&Resource::Uri(uri)).0.now_or_never().flatten();
                            if let Some(bytes) = bytes {
                                let cape_img = crate::png_render_cache::render_with_transform(bytes, TRANSFORM,  cx);
                                button.child(cape_img)
                            } else {
                                button.child(Skeleton::new().w(px(40.)).h(px(64.)).bg(secondary_skeleton))
                            }
                        });

                        let capes = v_flex().w_full().flex_none()
                            .child(h_flex()
                                .id("toggle-capes")
                                .mb_3()
                                .gap_2()
                                .items_center()
                                .cursor_pointer()
                                .child(capes_header)
                                .child(Icon::new(UnluckyIcon::ChevronDown).text_color(muted_fg))
                                .on_press(|_, _, cx| {
                                    InterfaceConfig::get_mut(cx).collapse_capes_in_skins_page = true;
                                }))
                            .child(h_flex().w_full().gap_2().flex_wrap().children(cape_buttons));
                        if split {
                            cape_column = Some(capes);
                        } else {
                            library = library.child(capes.mb_5());
                        }
                    }
                }
            }
        } else {
            controls = t::skins::select_account().into_any_element();
        }

        let skin_library = self.data.use_skin_library(cx).cloned();
        let sort_descending = InterfaceConfig::get(cx).skin_list_sort_desc;
        let skin_library_iter = skin_library.iter().flat_map(|l| {
            if sort_descending {
                Either::Left(l.skins.iter().rev())
            } else {
                Either::Right(l.skins.iter())
            }
        });
        let skins = active_skin.iter().chain(skin_library_iter).enumerate();

        let add_menu = self.render_add_menu(window, cx);
        library = library
            .child(h_flex()
                .flex_wrap()
                .gap_x_3()
                .gap_y_2()
                .mb_3()
                .items_center()
                .child(section_header(UnluckyIcon::User, t::skins::title(), skin_library.as_ref().map(|l| l.skins.len()), cx.theme()))
                .child(Button::new("add-file")
                    .label(t::skins::add_from_file())
                    .icon(UnluckyIcon::File)
                    .primary()
                    .small()
                    .compact()
                    .on_click({
                        cx.listener(move |page, _, window, cx| {
                            let receiver = cx.prompt_for_paths(PathPromptOptions {
                                files: true,
                                directories: false,
                                multiple: true,
                                prompt: Some(t::skins::select_skin().into())
                            });

                            let entity = cx.entity();
                            let add_from_file_task = window.spawn(cx, async move |cx| {
                                let Ok(result) = receiver.await else {
                                    return;
                                };
                                _ = cx.update_window_entity(&entity, move |this, window, cx| {
                                    match result {
                                        Ok(Some(paths)) => {
                                            for path in paths {
                                                this.data.backend_handle.send(MessageToBackend::AddToSkinLibrary {
                                                    source: UrlOrFile::File { path }
                                                });
                                            }
                                        },
                                        Ok(None) => {},
                                        Err(error) => {
                                            let error = format!("{}", error);
                                            crate::notifications::notify(window, NotificationType::Error, error, cx);
                                        },
                                    }
                                });
                            });
                            page.add_from_file_task = add_from_file_task;
                        })
                    }))
                .child(add_menu)
                .child(Button::new("skin-editor")
                    .label(t::skin_editor::title())
                    .icon(UnluckyIcon::Brush)
                    .outline()
                    .small()
                    .compact()
                    .on_click(|_, window, cx| crate::root::switch_page(crate::ui::PageType::SkinEditor, &[crate::ui::PageType::Skins], window, cx)))
                .child(Button::new("open-folder")
                    .label(t::skins::open_folder())
                    .icon(UnluckyIcon::FolderOpen)
                    .outline()
                    .small()
                    .compact()
                    .when_some(skin_library.as_ref(), |this, skin_library| {
                        let folder = skin_library.folder.clone();
                        this.on_click(move |_, window, cx| {
                            crate::open_folder(&folder, window, cx);
                        })
                    }))
                .child(Button::new("toggle-sort")
                    .icon(if InterfaceConfig::get(cx).skin_list_sort_desc { UnluckyIcon::SortDescending } else { UnluckyIcon::SortAscending })
                    .label(if InterfaceConfig::get(cx).skin_list_sort_desc { t::skins::sort::newest_first() } else { t::skins::sort::oldest_first() })
                    .small()
                    .compact()
                    .on_click(cx.listener(|_, _, _, cx| {
                        InterfaceConfig::get_mut(cx).skin_list_sort_desc ^= true;
                    })))
                .child(Button::new("toggle-3d")
                    .icon(if InterfaceConfig::get(cx).skin_list_show_3d { UnluckyIcon::Image } else { UnluckyIcon::Box })
                    .label(if InterfaceConfig::get(cx).skin_list_show_3d { t::skins::switch_view::texture() } else { t::skins::switch_view::model() })
                    .small()
                    .compact()
                    .on_click(cx.listener(|_, _, _, cx| {
                        InterfaceConfig::get_mut(cx).skin_list_show_3d ^= true;
                    }))))
            .child(h_flex().w_full().gap_3().flex_wrap().children(skins.filter_map(|(i, skin)| {
                let selected = &self.selected_skin == skin;
                let active = if let Some(active_skin) = &active_skin {
                    active_skin == skin
                } else {
                    false
                };
                if active && i > 0 {
                    return None;
                }

                let variant = if active && let Some(v) = active_skin_variant {
                    v
                } else {
                    crate::skin_renderer::determine_skin_variant(skin).unwrap_or(SkinVariant::Classic)
                };

                let show_3d = InterfaceConfig::get(cx).skin_list_show_3d;

                let padding = if selected {
                    px(6.0)
                } else {
                    px(7.0)
                };

                let skin_child: AnyElement = if show_3d {
                    let thumbnail = self.skin_thumbnail_cache.update(cx, |cache, cx| {
                        cache.get_or_queue(skin, variant, cx)
                    });
                    let thumb_w = px(crate::skin_thumbnail_cache::THUMB_WIDTH as f32);
                    let thumb_h = px(crate::skin_thumbnail_cache::THUMB_HEIGHT as f32);
                    if let Some(img) = thumbnail {
                        gpui::img(img)
                            .w(thumb_w)
                            .h(thumb_h)
                            .into_any_element()
                    } else {
                        Skeleton::new()
                            .w(thumb_w)
                            .h(thumb_h)
                            .bg(secondary_skeleton)
                            .into_any_element()
                    }
                } else {
                    crate::png_render_cache::render_with_transform(
                        skin.clone(),
                        ImageTransformation::ResizeToWidth { width: 128 },
                        cx,
                    ).into_any_element()
                };

                Some(div()
                    .id(("select-skin", i))
                    .rounded(cx.theme().radius_lg)
                    .text_base()
                    .p(padding)
                    .size(px(144.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_else(selected, |this| {
                        this.bg(primary.opacity(0.15))
                            .border_2()
                            .border_color(primary)
                    }, |this| {
                        this.bg(secondary)
                            .border_1()
                            .border_color(border)
                            .hover(|style| style.bg(secondary_hover))
                    })
                    .child(skin_child)
                    .when_else(active, |this| {
                        this.child(Icon::new(UnluckyIcon::Flag).text_color(primary).absolute().right(padding).bottom(padding))
                    }, |this| {
                        this.child(Button::new("delete-skin")
                            .icon(UnluckyIcon::Trash2)
                            .block_mouse_except_scroll()
                            .danger()
                            .outline()
                            .compact()
                            .absolute()
                            .small()
                            .left(padding)
                            .bottom(padding)
                            .on_click({
                                let skin = skin.clone();
                                let active_skin = active_skin.clone();
                                cx.listener(move |page, _, window, cx| {
                                    page.data.backend_handle.send(MessageToBackend::RemoveFromSkinLibrary {
                                        skin: { skin.clone() }
                                    });
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    if skin == page.selected_skin {
                                        if let Some(active_skin) = active_skin.clone() {
                                            let variant = if let Some(active_skin_variant) = active_skin_variant {
                                                active_skin_variant
                                            } else {
                                                determine_skin_variant(&active_skin).unwrap_or(SkinVariant::Classic)
                                            };
                                            page.select_skin(active_skin, variant, cx);
                                        }
                                    }
                                })
                            })
                        )
                    })
                    .on_press({
                        let skin = skin.clone();
                        cx.listener(move |page, _, _, cx| {
                            let variant = if active && let Some(active_skin_variant) = active_skin_variant {
                                active_skin_variant
                            } else {
                                crate::skin_renderer::determine_skin_variant(&skin).unwrap_or(SkinVariant::Classic)
                            };
                            page.select_skin(skin.clone(), variant, cx);
                        })
                    }))
            })));

        h_flex().w_full().flex_1().min_h_0().p_4()
            .gap_4()
            .child(v_flex()
                .gap_4()
                .h_full()
                .flex_shrink_0()
                .p_4()
                .rounded(cx.theme().radius_lg)
                .bg(panel_bg)
                .border_1()
                .border_color(border)
                .child(div().text_sm().child(controls))
                .child(div().flex_1().min_h_0().child(self.player_model_widget.clone()))
                .child(Button::new("edit-skin").w_full().icon(UnluckyIcon::Brush).label(t::skin_editor::edit())
                    .on_click(cx.listener(|page, _, window, cx| {
                        let variant = page.player_model_widget.read(cx).get_variant();
                        crate::pages::skin_editor_page::edit_skin(page.selected_skin.clone(), variant, window, cx);
                    }))))
            // 440px fits four capes and 316px fits two skins, both with room for the scrollbar
            .when_some(cape_column, |row, capes| {
                row.child(div().flex_grow_0().flex_shrink(1.).flex_basis(px(440.)).min_w(px(224.)).h_full()
                    .child(v_flex().size_full().overflow_y_scrollbar().id("cape-scroll").child(capes)))
            })
            .child(div().flex_1().min_w(if split { px(316.) } else { px(0.) }).h_full().child(v_flex().size_full()
                .overflow_y_scrollbar().id("skin-scroll")
                .child(library.flex_none())
                .drag_over(|style, _: &ExternalPaths, _, cx| {
                    style.bg(cx.theme().accent.opacity(0.5))
                })
                .on_drop(cx.listener(|page, paths: &ExternalPaths, _window, _cx| {
                    for path in paths.paths() {
                        page.data.backend_handle.send(MessageToBackend::AddToSkinLibrary {
                            source: UrlOrFile::File { path: path.clone() }
                        });
                    }
                }))))
            .overflow_hidden()
    }
}
