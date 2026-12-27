use std::rc::Rc;

use gpui::*;
use crate::component::controls::{Button, Slider, Switch};
use crate::component::select::{Select, SelectEvent};
use gpui_component::{ActiveTheme, Disableable, ThemeRegistry, h_flex, slider::{SliderEvent, SliderState}};

use crate::{FrontendDirectories, deck::DeckMode, component::{named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem, SearchableNamedDropdown}, snow}, icon::UnluckyIcon, interface_config::InterfaceConfig, settings::{SettingGroup, SettingItem, SettingItemWidget, SettingPage}};

pub(super) fn create_page(window: &mut Window, cx: &mut App) -> SettingPage {
    SettingPage {
        icon: crate::icon::UnluckyIcon::Palette,
        title: t::settings::appearance,
        groups: vec![
            SettingGroup {
                title: Some(t::settings::appearance::theme),
                items: vec![
                    SettingItem {
                        title: t::settings::appearance::theme::base_theme,
                        description: t::settings::appearance::theme::base_theme_desc,
                        widget: create_theme_dropdown(window, cx),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::open_theme_folder,
                        description: t::settings::appearance::theme::open_theme_folder_desc,
                        widget: SettingItemWidget::Any(Rc::new({
                            move |_, _| {
                                Button::new("open-theme-folder").icon(UnluckyIcon::FolderOpen).label(t::settings::appearance::theme::open_theme_folder()).on_click({
                                    move |_, window, cx| {
                                        let theme_folder = cx.global::<FrontendDirectories>().theme_folder.clone();
                                        crate::open_folder(&theme_folder, window, cx);
                                    }
                                }).into_any_element()
                            }
                        })),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::minecraft_font,
                        description: t::settings::appearance::theme::minecraft_font_desc,
                        widget: SettingItemWidget::Any(Rc::new(|_, cx| {
                            Switch::new("minecraft-font-everywhere")
                                .checked(InterfaceConfig::get(cx).minecraft_font_everywhere)
                                .on_click(|enabled, _, cx| {
                                    InterfaceConfig::get_mut(cx).minecraft_font_everywhere = *enabled;
                                    InterfaceConfig::apply_theme(cx, true);
                                })
                                .into_any_element()
                        })),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::custom_backgrounds,
                        description: t::settings::appearance::theme::custom_backgrounds_desc,
                        widget: SettingItemWidget::Switch(|cfg| cfg.custom_backgrounds, |cfg, val| cfg.custom_backgrounds = val),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::open_background_folder,
                        description: t::settings::appearance::theme::open_background_folder_desc,
                        widget: SettingItemWidget::Any(Rc::new({
                            move |_, _| {
                                Button::new("open-background-folder").icon(UnluckyIcon::FolderOpen).label(t::settings::appearance::theme::open_background_folder()).on_click({
                                    move |_, window, cx| {
                                        let folder = cx.global::<FrontendDirectories>().background_folder.clone();
                                        let _ = std::fs::create_dir_all(&folder);
                                        crate::open_folder(&folder, window, cx);
                                    }
                                }).into_any_element()
                            }
                        })),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::winter_snow,
                        description: t::settings::appearance::theme::winter_snow_desc,
                        widget: SettingItemWidget::Switch(|cfg| cfg.winter_snow, |cfg, val| cfg.winter_snow = val),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::winter_snow_amount,
                        description: t::settings::appearance::theme::winter_snow_amount_desc,
                        widget: create_snow_amount_slider(cx),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::font,
                        description: t::settings::appearance::theme::font_desc,
                        widget: create_font_dropdown(window, cx),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::theme::font_size,
                        description: t::settings::appearance::theme::font_size_desc,
                        widget: SettingItemWidget::Integer {
                            get: |cx| InterfaceConfig::get(cx).font_size.unwrap_or(crate::interface_config::DEFAULT_FONT_SIZE),
                            set: |val, cx| {
                                InterfaceConfig::get_mut(cx).set_font_size(val);
                                InterfaceConfig::apply_theme(cx, true);
                            },
                            min: Some(8),
                            max: Some(32),
                        },
                        ..Default::default()
                    },
                ].into(),
                searched_items: None
            },
            SettingGroup {
                title: Some(t::settings::appearance::window),
                items: vec![
                    SettingItem {
                        title: t::settings::appearance::window::use_os_titlebar,
                        description: t::settings::appearance::window::use_os_titlebar_desc,
                        widget: SettingItemWidget::Switch(|cfg| cfg.use_os_titlebar, |cfg, val| cfg.use_os_titlebar = val),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::window::hide_main_window,
                        description: t::settings::appearance::window::hide_main_window_desc,
                        widget: SettingItemWidget::Switch(|cfg| cfg.hide_main_window_on_launch, |cfg, val| cfg.hide_main_window_on_launch = val),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::window::quit_when_main_window_closed,
                        description: t::settings::appearance::window::quit_when_main_window_closed_desc,
                        widget: SettingItemWidget::Switch(|cfg| cfg.quit_on_main_closed, |cfg, val| cfg.quit_on_main_closed = val),
                        ..Default::default()
                    },
                ].into(),
                searched_items: None
            },
            SettingGroup {
                title: Some(t::settings::appearance::deck),
                items: vec![
                    SettingItem {
                        title: t::settings::appearance::deck::mode,
                        description: t::settings::appearance::deck::mode_desc,
                        widget: create_deck_mode_dropdown(window, cx),
                        ..Default::default()
                    },
                    SettingItem {
                        title: t::settings::appearance::deck::oled_black,
                        description: t::settings::appearance::deck::oled_black_desc,
                        widget: SettingItemWidget::Any(Rc::new(|_, cx| {
                            Switch::new("deck-oled-black")
                                .checked(InterfaceConfig::get(cx).deck_oled_black)
                                .disabled(!crate::deck::is_active(cx))
                                .on_click(|enabled, _, cx| {
                                    InterfaceConfig::get_mut(cx).deck_oled_black = *enabled;
                                    InterfaceConfig::apply_theme(cx, true);
                                })
                                .into_any_element()
                        })),
                        ..Default::default()
                    },
                ].into(),
                searched_items: None
            },
            SettingGroup {
                title: Some(t::settings::appearance::sidebar),
                items: vec![
                    SettingItem {
                        title: t::settings::appearance::sidebar::show_sidebar_icons,
                        description: t::settings::appearance::sidebar::show_sidebar_icons_desc,
                        widget: SettingItemWidget::Switch(|cfg| cfg.show_sidebar_icons, |cfg, val| cfg.show_sidebar_icons = val),
                        ..Default::default()
                    },
                ].into(),
                searched_items: None
            },
        ].into(),
        searched_groups: None
    }
}

fn create_theme_dropdown(window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let themes = ThemeRegistry::global(cx).sorted_themes()
        .iter()
        .map(|theme| NamedDropdownItem {
            name: DropdownName::Literal(theme.name.clone()),
            item: theme.name.clone()
        })
        .collect();

    let initial = cx.theme().theme_name().clone();
    let dropdown = SearchableNamedDropdown::create_and_select(themes, initial, window, cx);

    cx.subscribe(&dropdown, |_, event: &SelectEvent<_>, cx| {
        let SelectEvent::Confirm(Some(theme_name)) = event else {
            return
        };
        InterfaceConfig::get_mut(cx).set_active_theme(theme_name.clone());
        InterfaceConfig::apply_theme(cx, true);
    }).detach();

    SettingItemWidget::Any(Rc::new(move |_, _| {
        Select::new(&dropdown).menu_width(px(200.0)).into_any_element()
    }))
}

fn create_deck_mode_dropdown(window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let options = vec![
        NamedDropdownItem { name: DropdownName::translated(t::settings::appearance::deck::mode::auto), item: DeckMode::Auto },
        NamedDropdownItem { name: DropdownName::translated(t::settings::appearance::deck::mode::on), item: DeckMode::On },
        NamedDropdownItem { name: DropdownName::translated(t::settings::appearance::deck::mode::off), item: DeckMode::Off },
    ];
    let initial = InterfaceConfig::get(cx).deck_mode;
    let dropdown = NamedDropdown::create_and_select(options, initial, window, cx);

    cx.subscribe(&dropdown, |_, event: &SelectEvent<_>, cx| {
        let SelectEvent::Confirm(Some(mode)) = event else {
            return
        };
        InterfaceConfig::get_mut(cx).deck_mode = *mode;
        InterfaceConfig::apply_theme(cx, true);
    }).detach();

    SettingItemWidget::Any(Rc::new(move |_, _| {
        Select::new(&dropdown).menu_width(px(200.0)).into_any_element()
    }))
}

fn create_snow_amount_slider(cx: &mut App) -> SettingItemWidget {
    let amount = InterfaceConfig::get(cx).winter_snow_amount;
    let slider = cx.new(|_| {
        SliderState::new()
            .min(snow::MIN_AMOUNT as f32)
            .max(snow::MAX_AMOUNT as f32)
            .step(25.)
            .default_value(amount as f32)
    });

    cx.subscribe(&slider, |_, event: &SliderEvent, cx| {
        let SliderEvent::Change(value) = event else {
            return
        };

        InterfaceConfig::get_mut(cx).winter_snow_amount = value.start().round() as u32;
        cx.refresh_windows();
    }).detach();

    SettingItemWidget::Any(Rc::new(move |_, cx| {
        let config = InterfaceConfig::get(cx);
        h_flex()
            .gap_3()
            .child(div().w(px(160.)).child(Slider::new(&slider).disabled(!config.winter_snow)))
            .child(div().min_w(px(56.)).whitespace_nowrap().text_right().child(format!("{} %", config.winter_snow_amount)))
            .into_any_element()
    }))
}

fn create_font_dropdown(window: &mut Window, cx: &mut App) -> SettingItemWidget {
    let fonts = cx.text_system().all_font_names()
        .iter().filter(|name| !name.starts_with('.')).map(|font_name| {
            let font_name = SharedString::from(font_name);
            NamedDropdownItem { name: font_name.clone().into(), item: font_name }
        }).collect();

    let initial = InterfaceConfig::get(cx).font_family.clone()
        .unwrap_or_else(|| crate::interface_config::DEFAULT_FONT.into());
    let dropdown = SearchableNamedDropdown::create_and_select(fonts, initial, window, cx);

    cx.subscribe(&dropdown, |_, event: &SelectEvent<_>, cx| {
        let SelectEvent::Confirm(Some(font_family)) = event else {
            return
        };

        InterfaceConfig::get_mut(cx).set_font_family(font_family.clone());
        InterfaceConfig::apply_theme(cx, true);
    }).detach();

    SettingItemWidget::Any(Rc::new(move |_, cx| {
        Select::new(&dropdown)
            .menu_width(px(200.0))
            .disabled(InterfaceConfig::get(cx).minecraft_font_everywhere)
            .into_any_element()
    }))
}
