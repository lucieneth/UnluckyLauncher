//! Starts Minecraft: Bedrock Edition, which the Microsoft Store installs, updates and signs in to.
//! The launcher only opens the links and files the game registers with Windows.

use std::{collections::HashMap, path::{Path, PathBuf}, time::{Duration, Instant}};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    h_flex,
    notification::NotificationType,
    v_flex,
};

use crate::{
    bedrock::{self, Saved, Server, ServerStatus, World},
    component::{
        depth,
        empty_state::EmptyState,
        instance_list::banner_colors,
        motion::stagger_in,
        responsive_grid::ResponsiveGrid,
        section::{lavender_button, section_header},
        section_code_text,
    },
    entity::DataEntities,
    icon::UnluckyIcon,
    interface_config::InterfaceConfig,
    modals,
    notifications::notify,
    pages::{page::Page, quickplay::{loading, ping_color, relative_day}},
    png_render_cache,
};

const WORLD_BATCH: usize = 6;
const SERVER_BATCH: usize = 5;
/// Coming back to the window asks the servers again, but not more often than this.
const PING_INTERVAL: Duration = Duration::from_secs(30);

/// Files the game imports, as listed in its app manifest.
const IMPORT_EXTENSIONS: [&str; 5] = ["mcpack", "mcaddon", "mcworld", "mctemplate", "mceditoraddon"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Edition {
    Release,
    Preview,
}

impl Edition {
    const ALL: [Self; 2] = [Self::Release, Self::Preview];

    const fn name(self) -> &'static str {
        match self {
            Self::Release => "Minecraft for Windows",
            Self::Preview => "Minecraft Preview",
        }
    }

    const fn scheme(self) -> &'static str {
        match self {
            Self::Release => "minecraft",
            Self::Preview => "minecraft-preview",
        }
    }

    fn play_url(self) -> String {
        format!("{}://", self.scheme())
    }

    /// Documented by Microsoft; `Editor=true` is case-sensitive.
    fn editor_url(self) -> String {
        format!("{}://creator/?Editor=true", self.scheme())
    }

    fn store_url(self) -> String {
        let product = match self {
            Self::Release => "9NBLGGH2JHXJ",
            Self::Preview => "9P5X4QVLC2XR",
        };
        format!("ms-windows-store://pdp/?ProductId={product}")
    }

    fn data_folder(self) -> Option<PathBuf> {
        let name = match self {
            Self::Release => "Minecraft Bedrock",
            Self::Preview => "Minecraft Bedrock Preview",
        };
        Some(directories::BaseDirs::new()?.config_dir().join(name))
    }
}

#[derive(Clone, Default)]
struct EditionState {
    installed: bool,
    /// Set only when the folder exists, so opening it never creates one.
    data_folder: Option<PathBuf>,
    saved: Saved,
}

fn detect() -> [EditionState; 2] {
    Edition::ALL.map(|edition| {
        let data_folder = edition.data_folder().filter(|path| path.is_dir());
        EditionState {
            installed: has_app_for_scheme(edition.scheme()),
            saved: data_folder.as_deref().map(bedrock::scan).unwrap_or_default(),
            data_folder,
        }
    })
}

/// Bedrock numbers its game modes differently from Java above adventure.
fn game_mode_name(world: &World) -> Option<&'static str> {
    if world.hardcore {
        return Some(t::quickplay::game_mode::hardcore());
    }
    match world.game_mode? {
        0 => Some(t::quickplay::game_mode::survival()),
        1 => Some(t::quickplay::game_mode::creative()),
        2 => Some(t::quickplay::game_mode::adventure()),
        6 => Some(t::quickplay::game_mode::spectator()),
        _ => None,
    }
}

struct Check {
    asked: Instant,
    /// `None` while waiting, then the answer, if one came.
    answer: Option<Option<ServerStatus>>,
}

/// Whether an installed Store app opens links of this type.
#[cfg(windows)]
fn has_app_for_scheme(scheme: &str) -> bool {
    use windows::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_APPID, AssocQueryStringW};

    let mut length = 0;
    // SAFETY: without an output buffer the call only writes the needed length.
    let result = unsafe {
        AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_APPID, &windows::core::HSTRING::from(scheme), None, None, &mut length)
    };
    result.is_ok() && length > 1
}

#[cfg(not(windows))]
fn has_app_for_scheme(_scheme: &str) -> bool {
    false
}

fn can_import(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| IMPORT_EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(extension)))
}

pub struct BedrockPage {
    /// `None` until the first check finishes.
    editions: Option<[EditionState; 2]>,
    checks: HashMap<(String, u16), Check>,
    world_limit: usize,
    server_limit: usize,
    _detect_task: Task<()>,
    _activation_subscription: Subscription,
}

impl BedrockPage {
    pub fn new(_data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Check again when the user comes back, for example from installing it in the Store.
        let _activation_subscription = cx.observe_window_activation(window, |page, window, cx| {
            if window.is_window_active() {
                page.detect(cx);
            }
        });
        let mut page = Self {
            editions: None,
            checks: HashMap::new(),
            world_limit: WORLD_BATCH,
            server_limit: SERVER_BATCH,
            _detect_task: Task::ready(()),
            _activation_subscription,
        };
        page.detect(cx);
        page
    }

    fn detect(&mut self, cx: &mut Context<Self>) {
        let detect = cx.background_executor().spawn(async { detect() });
        self._detect_task = cx.spawn(async move |page, cx| {
            let editions = detect.await;
            _ = page.update(cx, |page, cx| {
                page.editions = Some(editions);
                page.ping_servers(cx);
                cx.notify();
            });
        });
    }

    fn state(&self, edition: Edition) -> Option<&EditionState> {
        self.editions.as_ref().map(|editions| &editions[edition as usize])
    }

    fn installed(&self, edition: Edition) -> bool {
        self.state(edition).is_some_and(|state| state.installed)
    }

    /// Servers added in the launcher, then the game's own. The flag marks the launcher's,
    /// which are the only ones it can remove.
    fn servers(&self, cx: &App) -> Vec<(Server, bool)> {
        let mut servers: Vec<_> = InterfaceConfig::get(cx).bedrock_servers.iter().map(|server| (server.clone(), true)).collect();
        for server in self.editions.iter().flatten().flat_map(|edition| &edition.saved.servers) {
            if !servers.iter().any(|(known, _)| known.same_address(server)) {
                servers.push((server.clone(), false));
            }
        }
        servers
    }

    fn ping_servers(&mut self, cx: &mut Context<Self>) {
        for (server, _) in self.servers(cx) {
            let key = (server.address.clone(), server.port);
            if self.checks.get(&key).is_some_and(|check| check.asked.elapsed() < PING_INTERVAL) {
                continue;
            }
            // Keep showing the last answer while asking again.
            let answer = self.checks.remove(&key).and_then(|check| check.answer);
            self.checks.insert(key.clone(), Check { asked: Instant::now(), answer });
            let ping = cx.background_executor().spawn(async move { bedrock::ping(&server) });
            cx.spawn(async move |page, cx| {
                let status = ping.await;
                _ = page.update(cx, |page, cx| {
                    if let Some(check) = page.checks.get_mut(&key) {
                        check.answer = Some(status);
                        cx.notify();
                    }
                });
            }).detach();
        }
    }

    /// Hand a link or file to Windows, saying what is starting and whether it failed.
    fn open(target: impl Into<std::ffi::OsString>, name: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let target = target.into();
        notify(window, NotificationType::Info, t::bedrock::opening(name.as_str()), cx);
        let open = cx.background_executor().spawn(async move { open::that_detached(target) });
        cx.spawn_in(window, async move |page, cx| {
            if let Err(err) = open.await {
                _ = page.update_in(cx, |_, window, cx| {
                    notify(window, NotificationType::Error, t::bedrock::open_error(name.as_str(), err), cx);
                });
            }
        }).detach();
    }

    fn pick_import(window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t::bedrock::import().into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            _ = page.update_in(cx, |_, window, cx| {
                // Anything else would open in whatever program owns it, or run it.
                if !can_import(&path) {
                    notify(window, NotificationType::Error, t::bedrock::import_unsupported(), cx);
                    return;
                }
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                Self::open(path, name.into(), window, cx);
            });
        }).detach();
    }

    fn add_server(window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.weak_entity();
        modals::add_bedrock_server::open(move |_, cx| {
            _ = page.update(cx, |page, cx| {
                page.ping_servers(cx);
                cx.notify();
            });
        }, window, cx);
    }

    fn render_hero(&self, cx: &mut Context<Self>) -> AnyElement {
        let edition = Edition::Release;
        let state = self.state(edition);
        let installed = self.installed(edition);

        let (icon, label, url, target) = if installed || state.is_none() {
            (UnluckyIcon::Play, t::instance::play(), edition.play_url(), edition.name())
        } else {
            (UnluckyIcon::Download, t::bedrock::get_from_store(), edition.store_url(), "Microsoft Store")
        };
        let play = lavender_button("bedrock-hero-play", state.is_some(), cx.listener(move |_, _, window, cx| {
                Self::open(url.clone(), target.into(), window, cx);
            }))
            .h(px(40.))
            .min_w(px(150.))
            .px_5()
            .gap_2()
            .rounded(cx.theme().radius)
            .font_weight(FontWeight::BOLD)
            .child(Icon::new(icon).size_5())
            .child(label);

        let dark = ButtonCustomVariant::new(cx)
            .color(gpui::black().opacity(0.35))
            .hover(gpui::black().opacity(0.5))
            .active(gpui::black().opacity(0.6))
            .foreground(gpui::white());
        let editor = installed.then(|| Button::new("bedrock-hero-editor")
            .large()
            .custom(dark)
            .icon(UnluckyIcon::Brush)
            .label(t::bedrock::open_editor())
            .tooltip(t::bedrock::editor_description())
            .on_click(cx.listener(move |_, _, window, cx| {
                Self::open(edition.editor_url(), "Bedrock Editor".into(), window, cx);
            })));
        let import = self.editions.iter().flatten().any(|edition| edition.installed).then(|| Button::new("bedrock-hero-import")
            .large()
            .custom(dark)
            .icon(UnluckyIcon::PackageOpen)
            .label(t::bedrock::import())
            .tooltip(t::bedrock::import_description())
            .on_click(cx.listener(|_, _, window, cx| Self::pick_import(window, cx))));
        let folder = state.and_then(|state| state.data_folder.clone()).map(|folder| Button::new("bedrock-hero-folder")
            .large()
            .custom(dark)
            .icon(UnluckyIcon::FolderOpen)
            .tooltip(t::bedrock::data_folder())
            .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)));

        // The artwork itself is drawn by the page frame behind the title bar.
        v_flex()
            .w_full()
            .min_h(px(250.))
            .gap_3()
            .justify_center()
            .items_start()
            .text_color(gpui::white())
            .child(div()
                .font_family(crate::interface_config::HEADING_FONT)
                .font_weight(FontWeight::BOLD)
                .text_size(rems(3.0))
                .line_height(rems(3.5))
                .max_w_full()
                .child("Bedrock Edition"))
            .child(div()
                .max_w(px(620.))
                .text_sm()
                .text_color(gpui::white().opacity(0.85))
                .child(t::bedrock::description()))
            .child(h_flex().pt_3().gap_3().items_center().flex_wrap()
                .child(depth::glow(play, cx.theme().radius, cx))
                .children(editor)
                .children(import)
                .children(folder))
            .into_any_element()
    }

    fn list_button(
        id: &'static str, total: usize, batch: usize, visible: usize, set_limit: fn(&mut Self, usize), cx: &mut Context<Self>,
    ) -> Option<Button> {
        if total <= batch {
            return None;
        }
        let expanded = visible >= total;
        Some(Button::new(id)
            .w_full()
            .outline()
            .icon(if expanded { UnluckyIcon::ChevronUp } else { UnluckyIcon::ChevronDown })
            .label(if expanded { t::quickplay::show_less() } else { t::quickplay::show_more() })
            .on_click(cx.listener(move |page, _, _, cx| {
                set_limit(page, if expanded { batch } else { visible + batch });
                cx.notify();
            })))
    }

    fn render_worlds(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut worlds: Vec<(Edition, &World)> = Edition::ALL.into_iter()
            .flat_map(|edition| self.state(edition).into_iter().flat_map(move |state| state.saved.worlds.iter().map(move |world| (edition, world))))
            .collect();
        worlds.sort_by_key(|(_, world)| (!world.current_profile, std::cmp::Reverse(world.last_played_ms)));
        let count = self.editions.as_ref().map(|_| worlds.len());

        let body = if count.is_none() {
            loading(cx.theme())
        } else if worlds.is_empty() {
            EmptyState::new(UnluckyIcon::Globe, t::quickplay::no_worlds()).hint(t::empty::worlds_hint()).compact().into_any_element()
        } else {
            let cards: Vec<_> = worlds.iter().take(self.world_limit).enumerate()
                .map(|(index, (edition, world))| stagger_in(div().child(self.render_world_card(*edition, world, index, cx)),
                    format!("bedrock-world-{index}"), index % WORLD_BATCH).into_any_element())
                .collect();
            ResponsiveGrid::new(Size::new(AvailableSpace::Definite(px(220.)), AvailableSpace::MinContent))
                .w_full()
                .gap_4()
                .children(cards)
                .into_any_element()
        };

        v_flex().w_full().gap_3()
            .child(section_header(UnluckyIcon::Globe, t::instance::worlds(), count, cx.theme()))
            .child(body)
            .children(Self::list_button("bedrock-worlds-more", worlds.len(), WORLD_BATCH, self.world_limit,
                |page, limit| page.world_limit = limit, cx))
            .into_any_element()
    }

    fn render_world_card(&self, edition: Edition, world: &World, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let image = match world.icon.as_ref() {
            Some(icon) => png_render_cache::render(icon.clone(), cx),
            None => gpui::img(ImageSource::Resource(Resource::Embedded("images/default_world.png".into()))),
        };

        let mut details: Vec<SharedString> = Vec::new();
        if edition == Edition::Preview {
            details.push("Preview".into());
        }
        details.extend(game_mode_name(world).map(SharedString::from));
        details.extend(relative_day(world.last_played_ms).map(SharedString::from));

        // The game can't open worlds of an account that isn't signed in, so say that instead.
        let (play, other_account) = if world.current_profile {
            let url = bedrock::world_url(edition.scheme(), &world.id);
            let name = SharedString::from(world.name.clone());
            let play = lavender_button(("bedrock-world-play", index), self.installed(edition), cx.listener(move |_, _, window, cx| {
                    Self::open(url.clone(), name.clone(), window, cx);
                }))
                .size_8()
                .rounded_full()
                .child(Icon::new(UnluckyIcon::Play).size_4());
            (Some(play), None)
        } else {
            let label = Button::new(("bedrock-world-other", index))
                .small()
                .ghost()
                .text_color(gpui::white())
                .icon(UnluckyIcon::Info)
                .label(t::bedrock::other_profile())
                .tooltip(t::bedrock::other_profile_hint());
            (None, Some(div().absolute().top_2().right_2().rounded(cx.theme().radius).bg(gpui::black().opacity(0.6)).child(label)))
        };

        let theme = cx.theme();
        let card = div()
            .w_full()
            .h(px(150.))
            .rounded(theme.radius_lg)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(gpui::black().opacity(0.3))
            .child(image.absolute().inset_0().size_full().rounded(theme.radius_lg).object_fit(ObjectFit::Cover))
            .child(div().absolute().inset_0().rounded(theme.radius_lg).bg(linear_gradient(180.,
                linear_color_stop(gpui::black().opacity(0.0), 0.35),
                linear_color_stop(gpui::black().opacity(0.85), 1.))))
            .child(h_flex().absolute().left_0().right_0().bottom_0().p_3().gap_2().items_end()
                .child(v_flex().flex_1().min_w_0().gap_0p5()
                    .child(div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(gpui::white())
                        .truncate()
                        .child(section_code_text(&world.name, false, theme)))
                    .child(div()
                        .text_xs()
                        .text_color(gpui::white().opacity(0.75))
                        .truncate()
                        .child(details.join(" · "))))
                .children(play))
            .children(other_account)
            .child(depth::top_highlight(theme.radius_lg));
        depth::lift(("bedrock-world", index), card).into_any_element()
    }

    fn render_servers(&self, cx: &mut Context<Self>) -> AnyElement {
        let servers = self.servers(cx);
        let count = self.editions.as_ref().map(|_| servers.len());
        let add_button = |id: &'static str, cx: &mut Context<Self>| Button::new(id)
            .small()
            .icon(UnluckyIcon::Plus)
            .label(t::bedrock::add_server())
            .on_click(cx.listener(|_, _, window, cx| Self::add_server(window, cx)));

        let mut header = h_flex().w_full().justify_between().gap_2()
            .child(section_header(UnluckyIcon::Server, t::instance::servers(), count, cx.theme()));
        let body = if count.is_none() {
            loading(cx.theme())
        } else if servers.is_empty() {
            EmptyState::new(UnluckyIcon::Server, t::quickplay::no_servers())
                .hint(t::bedrock::servers_hint())
                .action(add_button("bedrock-add-first-server", cx))
                .compact()
                .into_any_element()
        } else {
            header = header.child(add_button("bedrock-add-server", cx));
            let rows: Vec<_> = servers.iter().take(self.server_limit).enumerate()
                .map(|(index, (server, own))| stagger_in(div().child(self.render_server_row(server, *own, index, cx)),
                    format!("bedrock-server-{index}"), index % SERVER_BATCH).into_any_element())
                .collect();
            v_flex().w_full().gap_2().children(rows).into_any_element()
        };

        v_flex().w_full().gap_3().child(header).child(body)
            .children(Self::list_button("bedrock-servers-more", servers.len(), SERVER_BATCH, self.server_limit,
                |page, limit| page.server_limit = limit, cx))
            .into_any_element()
    }

    fn render_server_row(&self, server: &Server, own: bool, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let hide_address = InterfaceConfig::get(cx).hide_server_addresses;
        let address = server.display_address();
        let has_name = !server.name.trim().is_empty();
        let name: SharedString = match (has_name, hide_address) {
            (true, _) => server.name.clone().into(),
            (false, true) => t::common::unknown().into(),
            (false, false) => address.clone().into(),
        };

        let edition = if self.installed(Edition::Release) { Edition::Release } else { Edition::Preview };
        let url = bedrock::server_url(edition.scheme(), server);
        let play = lavender_button(("bedrock-server-play", index), self.installed(edition), {
                let name = name.clone();
                cx.listener(move |_, _, window, cx| Self::open(url.clone(), name.clone(), window, cx))
            })
            .size_8()
            .rounded_full()
            .child(Icon::new(UnluckyIcon::Play).size_4());
        let remove = own.then(|| {
            let server = server.clone();
            Button::new(("bedrock-server-remove", index))
                .small()
                .ghost()
                .icon(UnluckyIcon::Trash2)
                .tooltip(t::bedrock::remove_server())
                .on_click(cx.listener(move |_, _, _, cx| {
                    InterfaceConfig::get_mut(cx).bedrock_servers.retain(|known| known != &server);
                    cx.notify();
                }))
        });

        let theme = cx.theme();
        let answer = self.checks.get(&(server.address.clone(), server.port)).and_then(|check| check.answer.as_ref());
        let status = answer.and_then(|answer| answer.as_ref());
        let subtitle = match status {
            Some(status) if !status.motd.trim().is_empty() => Some(section_code_text(status.motd.trim(), false, theme).into_any_element()),
            _ => (has_name && !hide_address).then(|| SharedString::from(address).into_any_element()),
        };
        let note = match answer {
            None => Some(t::instance::quickplay::pinging()),
            Some(None) => Some(t::instance::quickplay::unable_to_get_status()),
            Some(Some(_)) => None,
        };
        let numbers = status.map(|status| {
            let millis = status.ping.as_millis();
            h_flex().gap_4().text_sm()
                .child(h_flex().gap_1p5().text_color(theme.muted_foreground)
                    .child(Icon::new(UnluckyIcon::Users).small())
                    .child(format!("{} / {}", status.players, status.max_players)))
                .child(h_flex().gap_1p5().text_color(ping_color(millis, theme))
                    .child(Icon::new(UnluckyIcon::Signal).small())
                    .child(format!("{millis} ms")))
        });

        let (from, to) = banner_colors(&name);
        let row = h_flex()
            .w_full()
            .px_3()
            .py_2p5()
            .gap_3()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .child(h_flex().size_11().flex_none().justify_center().rounded(theme.radius)
                .bg(linear_gradient(135., linear_color_stop(from, 0.), linear_color_stop(to, 1.)))
                .child(Icon::new(UnluckyIcon::Server).size_5().text_color(gpui::white())))
            .child(v_flex().flex_1().min_w_0().gap_0p5()
                .child(div().font_weight(FontWeight::BOLD).truncate().child(name))
                .children(subtitle.map(|subtitle| div().text_xs().text_color(theme.muted_foreground).truncate().child(subtitle)))
                .children(note.map(|note| div().text_xs().text_color(theme.muted_foreground).truncate().child(note))))
            .children(numbers)
            .children(remove)
            .child(play);
        depth::lift_row(("bedrock-server", index), row, theme.secondary.opacity(0.5), theme.secondary.opacity(0.85)).into_any_element()
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let edition = Edition::Preview;
        let state = self.state(edition);
        let installed = self.installed(edition);

        let (icon, label, url, target) = if installed {
            (UnluckyIcon::Play, t::instance::play(), edition.play_url(), edition.name())
        } else {
            (UnluckyIcon::Download, t::bedrock::get_from_store(), edition.store_url(), "Microsoft Store")
        };
        let main_button = state.is_some().then(|| Button::new("bedrock-preview-main")
            .icon(icon)
            .label(label)
            .on_click(cx.listener(move |_, _, window, cx| Self::open(url.clone(), target.into(), window, cx))));
        let editor = installed.then(|| Button::new("bedrock-preview-editor")
            .ghost()
            .icon(UnluckyIcon::Brush)
            .tooltip(t::bedrock::open_editor())
            .on_click(cx.listener(move |_, _, window, cx| {
                Self::open(edition.editor_url(), "Bedrock Editor".into(), window, cx);
            })));
        let folder = state.and_then(|state| state.data_folder.clone()).map(|folder| Button::new("bedrock-preview-folder")
            .ghost()
            .icon(UnluckyIcon::FolderOpen)
            .tooltip(t::bedrock::data_folder())
            .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)));

        let theme = cx.theme();
        let (from, to) = banner_colors(edition.name());
        h_flex()
            .w_full()
            .p_3()
            .gap_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.5))
            .child(h_flex().size_12().flex_none().justify_center().rounded(theme.radius)
                .bg(linear_gradient(135., linear_color_stop(from, 0.), linear_color_stop(to, 1.)))
                .child(Icon::new(UnluckyIcon::WandSparkles).size_6().text_color(gpui::white())))
            .child(v_flex().flex_1().min_w_0().gap_0p5()
                .child(div().font_weight(FontWeight::BOLD).child(edition.name()))
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::bedrock::preview_description())))
            .child(h_flex().flex_none().gap_2().children(folder).children(editor).children(main_button))
            .into_any_element()
    }
}

impl Page for BedrockPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for BedrockPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().w_full().px_8().pb_8().gap_8()
            .child(self.render_hero(cx))
            .child(h_flex().w_full().items_start().gap_8()
                .child(v_flex().flex_1().min_w_0().child(self.render_worlds(cx)))
                .child(v_flex().flex_1().min_w_0().child(self.render_servers(cx))))
            .child(self.render_preview(cx))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's own `test` attribute would replace the standard one.
    use std::path::Path;

    use super::{Edition, can_import, has_app_for_scheme};

    #[test]
    fn links() {
        assert_eq!(Edition::Release.play_url(), "minecraft://");
        assert_eq!(Edition::Release.editor_url(), "minecraft://creator/?Editor=true");
        assert_eq!(Edition::Preview.editor_url(), "minecraft-preview://creator/?Editor=true");
    }

    #[test]
    fn only_bedrock_files_are_imported() {
        assert!(can_import(Path::new("C:/a/Pack.McPack")));
        assert!(can_import(Path::new("world.mcworld")));
        assert!(!can_import(Path::new("pack.mcpack.exe")));
        assert!(!can_import(Path::new("mcpack")));
    }

    #[test]
    fn unknown_link_types_have_no_app() {
        assert!(!has_app_for_scheme("unlucky-launcher-test-no-such-scheme"));
    }
}
