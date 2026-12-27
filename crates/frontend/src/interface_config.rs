use std::{cmp::Ordering, io::Write, path::Path, sync::Arc, time::Duration};

use bridge::instance::InstanceContentSummary;
use gpui::{App, BorrowAppContext, SharedString, Task};
use rand::RngCore;
use rustc_hash::FxHashSet;
use schema::quickplay::QuickplayPreset;
use serde::{Deserialize, Serialize};

use crate::{deck::DeckMode, component::named_dropdown::DropdownName, pages::{instance::instance_page::InstanceSubpageType, store_page::StoreKind}, ui::PageType};

struct InterfaceConfigHolder {
    config: InterfaceConfig,
    default_mono_font: SharedString,
    write_task: Option<Task<()>>,
    path: Arc<Path>,
}

impl gpui::Global for InterfaceConfigHolder {}

#[derive(Debug, Serialize, Deserialize)]
pub struct InterfaceConfig {
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub language: t::Language,

    // Theme
    #[serde(default, skip_serializing_if = "schema::skip_if_none", deserialize_with = "schema::try_deserialize")]
    pub active_theme: Option<SharedString>,
    #[serde(default, skip_serializing_if = "schema::skip_if_none", deserialize_with = "schema::try_deserialize")]
    pub font_family: Option<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub minecraft_font_everywhere: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub custom_backgrounds: bool,
    #[serde(default, skip_serializing_if = "schema::skip_if_none", deserialize_with = "schema::try_deserialize")]
    pub font_size: Option<i32>,

    // Window state
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub main_window_bounds: WindowBounds,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub main_page: PageType,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub page_path: Arc<[PageType]>,

    /// Snow over the main window from December to February.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub winter_snow: bool,
    /// Percent of the usual number of flakes.
    #[serde(default = "default_snow_amount", deserialize_with = "schema::try_deserialize")]
    pub winter_snow_amount: u32,

    /// The launcher as a full-screen app for a controller.
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub deck_mode: DeckMode,
    /// Black behind the pages in Deck mode, where an OLED screen turns its pixels off.
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub deck_oled_black: bool,

    // Sidebar options
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub sidebar_width: f32,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub show_sidebar_icons: bool,
    #[serde(default)]
    pub store_source_curseforge: bool,
    /// The tabs to open again on the Gameplay and Visuals pages
    #[serde(default, skip_serializing_if = "schema::skip_if_none", deserialize_with = "schema::try_deserialize")]
    pub store_gameplay_tab: Option<StoreKind>,
    #[serde(default, skip_serializing_if = "schema::skip_if_none", deserialize_with = "schema::try_deserialize")]
    pub store_visuals_tab: Option<StoreKind>,

    // Instance management
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quick_delete_mods: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quick_delete_instance: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub preferred_add_content_source: PreferredAddContentSource,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_mods_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_mods_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_resourcepacks_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_resourcepacks_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_shaders_sort_key: InstanceContentSortKey,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_shaders_sort_enabled_first: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub show_snapshots_in_create_instance: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instances_view_mode: InstancesViewMode,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_group_order: Vec<Arc<str>>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_groups_closed: FxHashSet<SharedString>,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub instance_subpage: InstanceSubpageType,

    // Content
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub content_install_latest: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub content_filter_version: bool,

    // Window options
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_main_window_on_launch: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub live_game_output_display: LiveGameOutputDisplay,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quit_on_main_closed: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub use_os_titlebar: bool,

    // Privacy options
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_usernames: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_skins: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub hide_server_addresses: bool,

    // Skins page
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub collapse_capes_in_skins_page: bool,
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub skin_list_sort_desc: bool,
    #[serde(default = "schema::default_true", deserialize_with = "schema::try_deserialize")]
    pub skin_list_show_3d: bool,
    #[serde(default = "default_zoom", deserialize_with = "schema::try_deserialize")]
    pub player_model_zoom: i32,

    // Quickplay
    #[serde(default, deserialize_with = "schema::try_deserialize")]
    pub quickplay_preset: QuickplayPreset,
    #[serde(default, skip_serializing_if = "schema::skip_if_none", deserialize_with = "schema::try_deserialize")]
    pub quickplay_minecraft_version: Option<SharedString>,
    #[serde(default, skip_serializing_if = "schema::skip_if_none", deserialize_with = "schema::try_deserialize")]
    pub quickplay_instance: Option<SharedString>,

    /// Screenshot file name chosen as the cover of each instance; missing means the newest one.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "schema::try_deserialize")]
    pub instance_covers: std::collections::BTreeMap<SharedString, SharedString>,

    /// Bedrock servers added in the launcher. The game's own list is never written.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "schema::try_deserialize")]
    pub bedrock_servers: Vec<crate::bedrock::Server>,
    /// Which copy of a spin-off game to play when there is more than one, by game id
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "schema::try_deserialize")]
    pub spinoff_sources: std::collections::BTreeMap<String, crate::spinoffs::Source>,
    /// Executables the user pointed at, by game id
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "schema::try_deserialize")]
    pub spinoff_paths: std::collections::BTreeMap<String, std::path::PathBuf>,
    /// The user's own order of servers, by hosting address
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "schema::try_deserialize")]
    pub hosting_server_order: std::collections::BTreeMap<Arc<str>, Vec<Arc<str>>>,
}

pub const DEFAULT_THEME: &'static str = "Unlucky Dark";

/// Bundled Unlucky theme set, registered at startup by [`InterfaceConfig::register_bundled_themes`].
const UNLUCKY_THEME_JSON: &str = include_str!("unlucky_theme.json");

#[cfg(windows)]
pub const DEFAULT_FONT: &'static str = "Inter 24pt 24pt";
#[cfg(not(windows))]
pub const DEFAULT_FONT: &'static str = "Inter 24pt";

pub const HEADING_FONT: &str = "Monocraft";
pub const DEFAULT_FONT_SIZE: i32 = 16;

impl InterfaceConfig {
    /// Older versions saved any dragged width; the narrow ones count as collapsed.
    pub fn sidebar_collapsed(&self) -> bool {
        self.sidebar_width > 0. && self.sidebar_width < 100.
    }

    pub fn set_active_theme(&mut self, theme: SharedString) {
        if theme == DEFAULT_THEME {
            self.active_theme = None;
        } else {
            self.active_theme = Some(theme);
        }
    }

    pub fn set_font_family(&mut self, font_family: SharedString) {
        if font_family == DEFAULT_FONT {
            self.font_family = None;
        } else {
            self.font_family = Some(font_family);
        }
    }

    pub fn set_font_size(&mut self, font_size: i32) {
        if font_size == DEFAULT_FONT_SIZE {
            self.font_size = None;
        } else {
            self.font_size = Some(font_size);
        }
    }

    pub fn register_bundled_themes(cx: &mut App) {
        if let Err(err) = gpui_component::ThemeRegistry::global_mut(cx).load_themes_from_str(UNLUCKY_THEME_JSON) {
            log::error!("Failed to load bundled Unlucky theme: {err}");
        }
    }

    pub fn apply_theme(cx: &mut App, log: bool) {
        cx.update_global::<InterfaceConfigHolder, _>(|holder, cx| {
            let registry = gpui_component::ThemeRegistry::global(cx);
            let default_theme = || registry.themes().get(DEFAULT_THEME).cloned()
                .unwrap_or_else(|| registry.default_dark_theme().clone());
            let theme_config = if let Some(active_theme) = &holder.config.active_theme {
                if let Some(theme_config) = registry.themes().get(active_theme).cloned() {
                    theme_config
                } else {
                    if log {
                        log::warn!("Unable to find theme with name {}, using default theme", active_theme);
                    }
                    default_theme()
                }
            } else {
                default_theme()
            };

            let theme = gpui_component::Theme::global_mut(cx);

            theme.mono_font_family = holder.default_mono_font.clone();
            theme.apply_config(&theme_config);
            crate::deck::mode_changed(&holder.config);
            if crate::deck::is_on(&holder.config) && holder.config.deck_oled_black && theme.mode.is_dark() {
                theme.background = gpui::black();
                theme.tokens.background = gpui::black().into();
                // Still a little apart from the page
                theme.sidebar.l = theme.sidebar.l.min(0.065);
            }

            if holder.config.minecraft_font_everywhere {
                theme.font_family = HEADING_FONT.into();
                theme.mono_font_family = HEADING_FONT.into();
            } else {
                theme.font_family = holder.config.font_family.clone().unwrap_or(SharedString::new_static(DEFAULT_FONT));
            }
            theme.font_size = gpui::px(holder.config.font_size.unwrap_or(DEFAULT_FONT_SIZE).clamp(8, 32) as f32 * crate::deck::text_scale(&holder.config));
            theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Always;
        });
        gpui_component::Theme::sync_base(cx);
        cx.refresh_windows();
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum LiveGameOutputDisplay {
    #[default]
    TabOnInstancePage,
    SeparateWindow,
    Hidden,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum InstanceContentSortKey {
    #[default]
    Name,
    ModId,
    Filename,
    ModifiedTime,
    FileSize,
}

impl InstanceContentSortKey {
    pub fn name(self) -> DropdownName {
        match self {
            InstanceContentSortKey::Name => DropdownName::translated(t::instance::content::sort_key::name),
            InstanceContentSortKey::ModId => DropdownName::translated(t::instance::content::sort_key::mod_id),
            InstanceContentSortKey::Filename => DropdownName::translated(t::instance::content::sort_key::filename),
            InstanceContentSortKey::ModifiedTime => DropdownName::translated(t::instance::content::sort_key::modified_time),
            InstanceContentSortKey::FileSize => DropdownName::translated(t::instance::content::sort_key::filesize),
        }
    }

    pub fn compare(self, a: &InstanceContentSummary, b: &InstanceContentSummary) -> Ordering {
        match self {
            InstanceContentSortKey::Name => {
                let name_a = a.content_summary.name.as_deref().or(a.content_summary.id.as_deref()).unwrap_or(&*a.filename);
                let name_b = b.content_summary.name.as_deref().or(b.content_summary.id.as_deref()).unwrap_or(&*b.filename);
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::ModId => {
                let name_a = a.content_summary.id.as_deref().or(a.content_summary.name.as_deref()).unwrap_or(&*a.filename);
                let name_b = b.content_summary.id.as_deref().or(b.content_summary.name.as_deref()).unwrap_or(&*b.filename);
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::Filename => {
                let name_a = &*a.filename;
                let name_b = &*b.filename;
                lexical_sort::natural_lexical_cmp(name_a, name_b)
            },
            InstanceContentSortKey::ModifiedTime => {
                a.modified_unix_ms.cmp(&b.modified_unix_ms).reverse()
            },
            InstanceContentSortKey::FileSize => {
                a.content_summary.filesize.unwrap_or(0).cmp(&b.content_summary.filesize.unwrap_or(0)).reverse()
            },
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PreferredAddContentSource {
    #[default]
    Modrinth,
    CurseForge,
    File,
}

fn default_snow_amount() -> u32 {
    50
}

fn default_zoom() -> i32 {
    100
}

impl Default for InterfaceConfig {
    fn default() -> Self {
        Self {
            language: Default::default(),
            active_theme: Default::default(),
            font_family: None,
            minecraft_font_everywhere: false,
            custom_backgrounds: false,
            winter_snow: true,
            winter_snow_amount: default_snow_amount(),
            deck_mode: DeckMode::Auto,
            deck_oled_black: true,
            font_size: None,
            main_window_bounds: Default::default(),
            main_page: Default::default(),
            page_path: Default::default(),
            sidebar_width: Default::default(),
            show_sidebar_icons: true,
            store_source_curseforge: false,
            store_gameplay_tab: None,
            store_visuals_tab: None,
            quick_delete_mods: Default::default(),
            quick_delete_instance: Default::default(),
            preferred_add_content_source: Default::default(),
            instance_mods_sort_key: Default::default(),
            instance_mods_sort_enabled_first: Default::default(),
            instance_resourcepacks_sort_key: Default::default(),
            instance_resourcepacks_sort_enabled_first: Default::default(),
            instance_shaders_sort_key: Default::default(),
            instance_shaders_sort_enabled_first: Default::default(),
            content_install_latest: true,
            content_filter_version: Default::default(),
            hide_main_window_on_launch: false,
            live_game_output_display: LiveGameOutputDisplay::default(),
            quit_on_main_closed: false,
            use_os_titlebar: false,
            hide_server_addresses: false,
            hide_usernames: false,
            hide_skins: false,
            show_snapshots_in_create_instance: Default::default(),
            instances_view_mode: Default::default(),
            instance_group_order: Vec::new(),
            instance_groups_closed: Default::default(),
            instance_subpage: Default::default(),
            collapse_capes_in_skins_page: false,
            skin_list_sort_desc: false,
            skin_list_show_3d: true,
            player_model_zoom: default_zoom(),
            quickplay_preset: QuickplayPreset::Vanilla,
            quickplay_minecraft_version: None,
            quickplay_instance: None,
            instance_covers: Default::default(),
            bedrock_servers: Default::default(),
            spinoff_sources: Default::default(),
            spinoff_paths: Default::default(),
            hosting_server_order: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum WindowBounds {
    #[default]
    Inherit,
    Windowed {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    Maximized {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    Fullscreen {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum InstancesViewMode {
    #[default]
    Cards,
    List,
}

impl InstancesViewMode {
    pub fn name(self) -> DropdownName {
        match self {
            InstancesViewMode::Cards => DropdownName::translated(t::common::layout::cards),
            InstancesViewMode::List => DropdownName::translated(t::common::layout::list),
        }
    }
}

impl InterfaceConfig {
    pub fn init(cx: &mut App, path: Arc<Path>) {
        cx.set_global(InterfaceConfigHolder {
            config: try_read_json(&path),
            default_mono_font: gpui_component::Theme::global(cx).mono_font_family.clone(),
            write_task: None,
            path,
        });
    }

    pub fn get(cx: &App) -> &Self {
        &cx.global::<InterfaceConfigHolder>().config
    }

    pub fn force_save(cx: &mut App) {
        cx.global_mut::<InterfaceConfigHolder>().write_to_disk();
    }

    pub fn get_mut(cx: &mut App) -> &mut Self {
        if cx.global::<InterfaceConfigHolder>().write_task.is_none() {
            let task = cx.spawn(async |app| {
                app.background_executor().timer(Duration::from_secs(5)).await;
                _ = app.update_global::<InterfaceConfigHolder, _>(|holder, _| {
                    holder.write_to_disk();
                });
            });

            let holder = cx.global_mut::<InterfaceConfigHolder>();
            holder.write_task = Some(task);
            &mut holder.config
        } else {
            &mut cx.global_mut::<InterfaceConfigHolder>().config
        }
    }
}

impl InterfaceConfigHolder {
    fn write_to_disk(&mut self) {
        self.write_task = None;
        let Ok(bytes) = serde_json::to_vec(&self.config) else {
            return;
        };
        _ = write_safe(&self.path, &bytes);
    }
}

pub(crate) fn try_read_json<T: std::fmt::Debug + Default + for <'de> Deserialize<'de>>(path: &Path) -> T {
    let Ok(data) = std::fs::read(path) else {
        return T::default();
    };
    serde_json::from_slice(&data).unwrap_or_default()
}

pub(crate) fn write_safe(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let mut temp = path.to_path_buf();
    temp.add_extension(format!("{}", rand::thread_rng().next_u32()));
    temp.add_extension("new");

    let mut temp_file = std::fs::File::create(&temp)?;

    temp_file.write_all(content)?;
    temp_file.flush()?;
    temp_file.sync_all()?;

    drop(temp_file);

    if let Err(err) = std::fs::rename(&temp, path) {
        _ = std::fs::remove_file(&temp);
        return Err(err);
    }

    Ok(())
}
