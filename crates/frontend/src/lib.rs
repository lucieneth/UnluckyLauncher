#![deny(unused_must_use)]

use std::{
    borrow::Cow, path::Path, sync::{Arc, atomic::AtomicBool}
};

use bridge::{
    handle::{BackendHandle, FrontendReceiver}, quit::QuitCoordinator}
;
use gpui::*;
use gpui_component::{
    Root, StyledExt, notification::NotificationType
};
use indexmap::IndexMap;
use parking_lot::RwLock;

use crate::{
    entity::{
        DataEntities, PanicMessages, account::AccountEntries, instance::InstanceEntries, metadata::FrontendMetadata
    }, interface_config::InterfaceConfig, processor::Processor, root::{LauncherRoot, LauncherRootGlobal}
};

pub mod bedrock;
pub mod component;
pub mod data_asset_loader;
pub mod deck;
pub mod entity;
pub mod fixed_window;
pub mod game_output;
pub mod modals;
pub mod pages;
pub mod icon;
pub mod interface_config;
pub mod notifications;
pub mod png_render_cache;
pub mod processor;
pub mod root;
pub mod root_move;
pub mod settings;
pub mod skin_edit;
pub mod skin_renderer;
pub mod skin_thumbnail_cache;
pub mod spinoffs;
pub mod ui;

#[derive(rust_embed::RustEmbed)]
#[folder = "../../assets"]
#[include = "icons/**/*.svg"]
#[include = "images/**/*.png"]
#[include = "images/**/*.webp"]
#[include = "fonts/**/*.ttf"]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }

        Self::get(path)
            .map(|f| Some(f.data))
            .ok_or_else(|| anyhow::anyhow!("could not find asset at path \"{path}\""))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter().filter_map(|p| p.starts_with(path).then(|| p.into())).collect())
    }
}

actions!([Quit, CloseWindow, OpenSettings, Forwards, Backwards, Confirm, OpenPalette, Dismiss, ToggleSidebar, MoveUp, MoveDown, MoveLeft, MoveRight]);

pub fn init_launcher_dir(cx: &mut App, launcher_dir: Arc<Path>) {
    InterfaceConfig::init(cx, launcher_dir.join("interface.json").into());

    let canonical = launcher_dir.canonicalize().map(Arc::from).unwrap_or_else(|_| launcher_dir.clone());

    let theme_folder = canonical.join("themes");
    let background_folder = canonical.join("backgrounds");

    cx.set_global(FrontendDirectories {
        root_folder: launcher_dir,
        canonical_root_folder: canonical,
        theme_folder: theme_folder.into(),
        background_folder: background_folder.into(),
    });
}

pub struct FrontendDirectories {
    pub root_folder: Arc<Path>,
    pub canonical_root_folder: Arc<Path>,
    pub theme_folder: Arc<Path>,
    pub background_folder: Arc<Path>,
}

impl gpui::Global for FrontendDirectories {}

/// Set once an update is downloaded, it is applied when the launcher quits
pub(crate) static UPDATE_INSTALLED: AtomicBool = AtomicBool::new(false);

/// What every window needs: fonts, components, the language and the theme
fn init_appearance(launcher_dir: Arc<Path>, cx: &mut App) {
    let _ = cx.text_system().add_fonts(vec![
        Assets.load("fonts/minecraft.ttf").unwrap().unwrap(),
        Assets.load("fonts/monocraft/Monocraft.ttf").unwrap().unwrap(),
        Assets.load("fonts/monocraft/Monocraft-Bold.ttf").unwrap().unwrap(),
        Assets.load("fonts/inter/Inter-Regular.ttf").unwrap().unwrap(),
        Assets.load("fonts/roboto-mono/RobotoMono-Regular.ttf").unwrap().unwrap(),
    ]);

    gpui_component::init(cx);
    gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);

    init_launcher_dir(cx, launcher_dir);

    t::set_lang(&InterfaceConfig::get(cx).language);
    InterfaceConfig::register_bundled_themes(cx);
    InterfaceConfig::apply_theme(cx, false);

    cx.set_quit_mode(QuitMode::Explicit);
}

/// The launcher quits once nothing else keeps it running
fn close_all_windows(cx: &mut App) {
    for window in cx.windows() {
        _ = window.update(cx, |_, window, _| {
            window.remove_window();
        });
    }
}

pub fn start(
    launcher_dir: Arc<Path>,
    panic_message: Arc<RwLock<Option<String>>>,
    deadlock_message: Arc<RwLock<Option<String>>>,
    backend_handle: BackendHandle,
    mut recv: FrontendReceiver,
    quit_coordinator: QuitCoordinator,
) {
    let http_client = Arc::new(reqwest_client::ReqwestClient::user_agent(&*schema::USER_AGENT).unwrap());

    gpui_platform::application().with_http_client(http_client).with_assets(Assets).run(move |cx: &mut App| {
        init_appearance(launcher_dir, cx);

        cx.on_app_quit(|cx| {
            InterfaceConfig::force_save(cx);
            async {}
        }).detach();

        let main_window_hidden = Arc::new(AtomicBool::new(false));

        cx.on_window_closed({
            let main_window_hidden = main_window_hidden.clone();
            let quit_coordinator = quit_coordinator.clone();
            move |cx, _window| {
                if main_window_hidden.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }

                let windows = cx.windows();

                let config = InterfaceConfig::get(cx);
                // An open settings window would otherwise keep the old version running
                if config.quit_on_main_closed || UPDATE_INSTALLED.load(std::sync::atomic::Ordering::SeqCst) {
                    for window in &windows {
                        let is_main = window.read(cx, |window: Entity<Root>, cx| {
                            window.read(cx).view().clone().downcast::<LauncherRoot>().is_ok()
                        }).unwrap_or(false);
                        if is_main {
                            return;
                        }
                    }

                    for window in &windows {
                        _ = window.update(cx, |_, window, _| {
                            window.remove_window();
                        });
                    }
                }

                // Read again, the windows closed above are gone now and don't call this handler themselves
                quit_coordinator.set_can_quit(cx.windows().is_empty());
            }
        }).detach();

        cx.bind_keys([
            KeyBinding::new("secondary-q", Quit, None),
            KeyBinding::new("secondary-w", CloseWindow, None),
            KeyBinding::new("secondary-,", OpenSettings, None),
            KeyBinding::new("secondary-[", Backwards, None),
            KeyBinding::new("secondary-]", Forwards, None),
            KeyBinding::new("enter", Confirm, None),
            KeyBinding::new("secondary-k", OpenPalette, None),
            KeyBinding::new("secondary-b", ToggleSidebar, None),
            KeyBinding::new("escape", Dismiss, Some("LauncherRoot")),
            KeyBinding::new("up", MoveUp, Some("LauncherRoot")),
            KeyBinding::new("down", MoveDown, Some("LauncherRoot")),
            KeyBinding::new("left", MoveLeft, Some("LauncherRoot")),
            KeyBinding::new("right", MoveRight, Some("LauncherRoot")),
        ]);

        cx.on_action(|_: &Quit, cx| close_all_windows(cx));

        let instances = cx.new(|_| InstanceEntries {
            entries: IndexMap::new(),
        });
        let metadata = cx.new(|_| FrontendMetadata::new(backend_handle.clone()));
        let accounts = cx.new(|_| AccountEntries::default());
        let hosting = cx.new(|_| entity::hosting::HostingEntity::new(backend_handle.clone()));
        let data = DataEntities {
            instances,
            metadata,
            backend_handle,
            accounts,
            hosting,
            panic_messages: Arc::new(PanicMessages {
                panic_message,
                deadlock_message,
            })
        };

        let mut processor = Processor::new(data.clone(), main_window_hidden, quit_coordinator);

        while let Some(message) = recv.try_recv() {
            processor.process(message, cx);
        }

        cx.spawn(async move |cx| {
            while let Some(message) = recv.recv().await {
                _ = cx.update(|cx| {
                    processor.process(message, cx);
                });
            }
        }).detach();
    });
}

/// The main window has this size or is maximized, so that everything has its place.
const MAIN_WINDOW_SIZE: Size<Pixels> = size(px(1380.), px(830.));

/// Where to open the main window: the saved place, at `MAIN_WINDOW_SIZE`.
fn main_window_placement(saved: Option<(f32, f32, f32, f32)>, cx: &App) -> Bounds<Pixels> {
    let saved = saved.map(|(x, y, w, h)| Bounds::new(point(px(x), px(y)), size(px(w), px(h))));
    let display = saved
        .and_then(|saved| cx.displays().into_iter().find(|display| display.bounds().contains(&saved.center())))
        .or_else(|| cx.primary_display());
    let Some(display) = display else {
        return saved.unwrap_or(Bounds::new(Point::default(), MAIN_WINDOW_SIZE));
    };
    fit_main_window(saved, display.visible_bounds())
}

/// Never larger than the `screen`. A window of the right size stays where it was.
fn fit_main_window(saved: Option<Bounds<Pixels>>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = MAIN_WINDOW_SIZE.min(&screen.size);
    let Some(saved) = saved else {
        return Bounds::centered_at(screen.center(), size);
    };
    if saved.size == size {
        return saved;
    }
    let origin = saved.origin.min(&(screen.bottom_right() - point(size.width, size.height))).max(&screen.origin);
    Bounds::new(origin, size)
}

pub fn open_main_window(data: &DataEntities, cx: &mut App) -> AnyWindowHandle {
    let config = InterfaceConfig::get(cx);
    let deck = deck::is_on(config);

    let window_bounds = match config.main_window_bounds {
        _ if deck => WindowBounds::Fullscreen(main_window_placement(None, cx)),
        interface_config::WindowBounds::Inherit => WindowBounds::Windowed(main_window_placement(None, cx)),
        interface_config::WindowBounds::Windowed { x, y, w, h } => {
            WindowBounds::Windowed(main_window_placement(Some((x, y, w, h)), cx))
        },
        interface_config::WindowBounds::Maximized { x, y, w, h }
        | interface_config::WindowBounds::Fullscreen { x, y, w, h } => {
            WindowBounds::Maximized(main_window_placement(Some((x, y, w, h)), cx))
        },
    };

    let min_size = window_bounds.get_bounds().size;

    let use_custom_titlebar = !config.use_os_titlebar;
    crate::root::set_should_render_custom_titlebar(use_custom_titlebar);
    let handle = cx.open_window(
        WindowOptions {
            app_id: Some("UnluckyLauncher".into()),
            window_min_size: (!deck).then_some(min_size),
            titlebar: Some(TitlebarOptions {
                title: Some("Unlucky Launcher".into()),
                appears_transparent: use_custom_titlebar,
                ..Default::default()
            }),
            app_owns_titlebar_drag: use_custom_titlebar,
            window_bounds: Some(window_bounds),
            window_decorations: Some(if use_custom_titlebar { WindowDecorations::Client } else { WindowDecorations::Server }),
            ..Default::default()
        },
        |window, cx| {
            if !deck {
                fixed_window::keep_size(window);
            }

            let launcher_root = cx.new(|cx| {
                cx.observe_window_bounds(window, move |_, window, cx| {
                    // Full screen is not where the window belongs once Deck mode is off
                    if deck {
                        return;
                    }
                    let origin = window.bounds().origin;
                    let size = window.viewport_size();
                    let new_bounds = (
                        origin.x.to_f64() as f32, origin.y.to_f64() as f32,
                        size.width.to_f64() as f32, size.height.to_f64() as f32
                    );

                    let old_window_bounds = InterfaceConfig::get(cx).main_window_bounds.clone();
                    let old_bounds = match old_window_bounds {
                        interface_config::WindowBounds::Inherit => new_bounds,
                        interface_config::WindowBounds::Windowed { x, y, w, h } => (x, y, w, h),
                        interface_config::WindowBounds::Maximized { x, y, w, h } => (x, y, w, h),
                        interface_config::WindowBounds::Fullscreen { x, y, w, h } => (x, y, w, h),
                    };

                    let new_window_bounds = if window.is_fullscreen() {
                        interface_config::WindowBounds::Fullscreen {
                            x: old_bounds.0,
                            y: old_bounds.1,
                            w: old_bounds.2,
                            h: old_bounds.3
                        }
                    } else if window.is_maximized() {
                        interface_config::WindowBounds::Maximized {
                            x: old_bounds.0,
                            y: old_bounds.1,
                            w: old_bounds.2,
                            h: old_bounds.3
                        }
                    } else {
                        interface_config::WindowBounds::Windowed {
                            x: new_bounds.0,
                            y: new_bounds.1,
                            w: new_bounds.2,
                            h: new_bounds.3
                        }
                    };

                    if new_window_bounds != old_window_bounds {
                        InterfaceConfig::get_mut(cx).main_window_bounds = new_window_bounds;
                    }
                }).detach();

                LauncherRoot::new(&data, window, cx)
            });

            DataEntities::init_globals(cx);
            cx.set_global(LauncherRootGlobal {
                root: launcher_root.clone(),
            });
            cx.new(|cx| Root::new(launcher_root, window, cx))
        },
    ).unwrap();

    cx.activate(true);

    handle.into()
}

pub(crate) fn is_valid_instance_name(name: &str) -> bool {
    is_single_component_path(name) &&
    sanitize_filename::is_sanitized_with_options(name, sanitize_filename::OptionsForCheck { windows: true, ..Default::default() })
}

pub(crate) fn is_single_component_path(path: &str) -> bool {
    let path = std::path::Path::new(path);
    let mut components = path.components().peekable();

    if let Some(first) = components.peek()
        && !matches!(first, std::path::Component::Normal(_))
    {
        return false;
    }

    components.count() == 1
}

pub(crate) fn get_unique_instance_name(original_name: &str, existing_names: &[&str]) -> String {
    if !existing_names.iter().any(|n| *n == original_name) {
        return original_name.to_string();
    }
    for i in 1..100 {
        let numbered = format!("{original_name} ({i})");
        if !existing_names.iter().any(|n| *n == &numbered) {
            return numbered;
        }
    }
    String::new()
}

#[inline]
pub(crate) fn labelled(label: impl Into<SharedString>, element: impl IntoElement) -> Div {
    gpui_component::v_flex().gap_0p5().child(div().text_sm().font_medium().child(label.into())).child(element)
}

pub(crate) fn open_folder(path: &Path, window: &mut Window, cx: &mut App) {
    let mut is_dir = path.is_dir();
    if !is_dir && !path.exists() {
        _ = std::fs::create_dir_all(path);
        is_dir = true;
    }
    if is_dir {
        if let Err(err) = open::that_detached(path) {
            notifications::notify(window, NotificationType::Error, SharedString::new(t::file_system::open_folder::error(err)), cx);
        }
    } else {
        notifications::notify(window, NotificationType::Error, t::file_system::open_folder::not_a_directory(), cx);
    }
}

/// The translations always give English this id, see the build script of `t`.
const ENGLISH: u8 = 0;

pub fn format_downloads(downloads: u64) -> SharedString {
    // Every translation but English writes decimals with a comma
    let decimals = |hundredths: u64| {
        let number = (hundredths as f64 / 100.0).to_string();
        if t::get_current_lang_id() == ENGLISH { number } else { number.replace('.', ",") }
    };
    if downloads >= 1_000_000_000 {
        t::instance::content::downloads::b(&decimals(downloads / 10_000_000))
    } else if downloads >= 1_000_000 {
        t::instance::content::downloads::m(&decimals(downloads / 10_000))
    } else if downloads >= 10_000 {
        t::instance::content::downloads::k(&decimals(downloads / 10))
    } else {
        t::instance::content::downloads::n(downloads)
    }.into()
}

#[cfg(test)]
mod window_tests {
    use gpui::{Bounds, Pixels, point, px, size};

    use super::fit_main_window;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn main_window_opens_at_its_size() {
        let screen = rect(0., 0., 1920., 1040.);
        assert_eq!(fit_main_window(None, screen), rect(270., 105., 1380., 830.));
        assert_eq!(fit_main_window(Some(rect(100., 20., 900., 640.)), screen), rect(100., 20., 1380., 830.));
        // Growing must not push it off the screen.
        assert_eq!(fit_main_window(Some(rect(1000., 400., 900., 640.)), screen), rect(540., 210., 1380., 830.));
        // The right size already: left alone.
        assert_eq!(fit_main_window(Some(rect(-8., 5., 1380., 830.)), screen), rect(-8., 5., 1380., 830.));
        // Larger ones from older versions shrink.
        assert_eq!(fit_main_window(Some(rect(100., 5., 1500., 900.)), screen), rect(100., 5., 1380., 830.));
    }

    #[test]
    fn main_window_fits_small_screens() {
        let screen = rect(0., 0., 1280., 680.);
        assert_eq!(fit_main_window(None, screen), screen);
        assert_eq!(fit_main_window(Some(rect(100., 50., 900., 640.)), screen), screen);
    }
}
