//! Starts the other Minecraft games. Steam or the Microsoft Store installs, updates and signs in to them,
//! the launcher only finds the installed copies and opens them.

use std::path::Path;

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Icon, Selectable, Sizable,
    button::ButtonVariants,
    h_flex,
    notification::NotificationType,
    v_flex,
};

use crate::component::controls::Button;
use crate::{
    component::{
        depth,
        motion::stagger_in,
        section::{button_text, lavender_button},
    },
    entity::DataEntities,
    icon::UnluckyIcon,
    interface_config::InterfaceConfig,
    notifications::notify,
    pages::{page::Page, quickplay::{loading, relative_day}},
    spinoffs::{self, Detected, GAMES, Game, Launch, Source},
};

const BANNER_HEIGHT: f32 = 320.;
/// The shape of Steam's artwork, so no logo gets cut off
const ART_RATIO: f32 = 460. / 215.;
/// From this window width on, the other games fit in one row
const ONE_ROW_WIDTH: f32 = 1600.;

/// Shown until the artwork has loaded, and instead of it when offline.
fn look(game: &Game) -> (UnluckyIcon, u32, u32) {
    match game.id {
        "dungeons" => (UnluckyIcon::Swords, 0xea580c, 0x4c1d95),
        "dungeons_2" => (UnluckyIcon::Compass, 0x0891b2, 0x312e81),
        "legends" => (UnluckyIcon::Flag, 0x65a30d, 0x134e4a),
        _ => (UnluckyIcon::Film, 0x7c3aed, 0x1e3a8a),
    }
}

/// The game for the banner: the one played last, else an installed one, else the newest.
fn featured(games: &[Detected]) -> usize {
    let newest = GAMES.iter().position(|game| game.id == "dungeons_2").unwrap_or(0);
    games.iter().enumerate()
        .filter(|(_, detected)| !detected.copies.is_empty())
        .max_by_key(|(index, detected)| {
            (detected.copies.iter().filter_map(|copy| copy.last_played).max(), *index == newest)
        })
        .map_or(newest, |(index, _)| index)
}

/// The official picture over our own colours, which show while it loads or when offline.
fn artwork(game: &Game, url: &'static str, icon_size: Pixels, radius: Pixels) -> Div {
    let (icon, from, to) = look(game);
    div()
        .bg(linear_gradient(135., linear_color_stop(rgb(from), 0.), linear_color_stop(rgb(to), 1.)))
        .child(gpui::img(SharedUri::from(url))
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(ObjectFit::Cover)
            .rounded(radius)
            .with_fallback(move || h_flex()
                .size_full()
                .justify_center()
                .child(Icon::new(icon.clone()).size(icon_size).text_color(gpui::white().opacity(0.85)))
                .into_any_element()))
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Steam => "Steam",
        Source::MicrosoftStore => "Microsoft Store",
        Source::Located => t::spinoffs::located(),
    }
}

/// Games are started through a file the user picked, so it has to be a program. The config is JSON, which can't
/// hold a path that isn't valid Unicode.
fn can_run(path: &Path) -> bool {
    path.to_str().is_some()
        && path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

fn start(launch: Launch) -> std::io::Result<()> {
    match launch {
        Launch::Open(target) => open::that_detached(target),
        Launch::Run(path) => {
            let mut command = std::process::Command::new(&path);
            // Games look for their files next to the executable.
            if let Some(folder) = path.parent() {
                command.current_dir(folder);
            }
            command.spawn().map(drop)
        },
    }
}

pub struct SpinOffsPage {
    /// In the order of [`GAMES`], `None` until the first check finishes.
    games: Option<Vec<Detected>>,
    _detect_task: Task<()>,
    _activation_subscription: Subscription,
}

impl SpinOffsPage {
    pub fn new(_data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Check again when the user comes back, for example from installing a game in Steam.
        let _activation_subscription = cx.observe_window_activation(window, |page, window, cx| {
            if window.is_window_active() {
                page.detect(cx);
            }
        });
        let mut page = Self {
            games: None,
            _detect_task: Task::ready(()),
            _activation_subscription,
        };
        page.detect(cx);
        page
    }

    fn detect(&mut self, cx: &mut Context<Self>) {
        let located = InterfaceConfig::get(cx).spinoff_paths.clone();
        let detect = cx.background_executor().spawn(async move { spinoffs::detect(&located) });
        self._detect_task = cx.spawn(async move |page, cx| {
            let games = detect.await;
            _ = page.update(cx, |page, cx| {
                page.games = Some(games);
                cx.notify();
            });
        });
    }

    /// Start a game or open a link, saying what is starting and whether it failed.
    fn launch(launch: Launch, name: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        notify(window, NotificationType::Info, t::bedrock::opening(name), cx);
        let start = cx.background_executor().spawn(async move { start(launch) });
        cx.spawn_in(window, async move |page, cx| {
            if let Err(err) = start.await {
                _ = page.update_in(cx, |_, window, cx| {
                    notify(window, NotificationType::Error, t::bedrock::open_error(name, err), cx);
                });
            }
        }).detach();
    }

    fn locate(game: &'static Game, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t::spinoffs::locate().into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            _ = page.update_in(cx, |page, window, cx| {
                if !can_run(&path) {
                    notify(window, NotificationType::Error, t::spinoffs::locate_unsupported(), cx);
                    return;
                }
                InterfaceConfig::get_mut(cx).spinoff_paths.insert(game.id.to_string(), path);
                page.detect(cx);
            });
        }).detach();
    }

    fn render_game(&self, index: usize, game: &'static Game, detected: &Detected, is_featured: bool, cx: &mut Context<Self>) -> AnyElement {
        let copy = detected.copy(InterfaceConfig::get(cx).spinoff_sources.get(game.id).copied());

        let mut details: Vec<SharedString> = Vec::new();
        match copy {
            Some(copy) => {
                details.push(source_name(copy.source).into());
                details.extend(copy.last_played.and_then(relative_day).map(SharedString::from));
            },
            None if detected.played_on_steam => details.push(t::spinoffs::played_before().into()),
            None => {},
        }
        let is_sold = game.store_id.is_some();
        if copy.is_none() && !is_sold {
            details.push(t::spinoffs::not_sold().into());
        }

        let (icon, label, launch, target) = match copy {
            Some(copy) => (UnluckyIcon::Play, t::instance::play(), Some(copy.launch.clone()), game.name),
            None if detected.played_on_steam => {
                (UnluckyIcon::Download, t::spinoffs::install_steam(), Some(Launch::Open(game.steam_install().into())), "Steam")
            },
            None if is_sold => {
                (UnluckyIcon::ExternalLink, t::spinoffs::get_on_steam(), Some(Launch::Open(game.steam_page().into())), "Steam")
            },
            None => (UnluckyIcon::Search, t::spinoffs::locate(), None, game.name),
        };
        let can_locate = launch.is_some();
        let on_main = cx.listener(move |_, _, window, cx| {
            match &launch {
                Some(launch) => Self::launch(launch.clone(), target, window, cx),
                None => Self::locate(game, window, cx),
            }
        });
        // One bright button per page, on the banner
        let main = if is_featured {
            let button = lavender_button(("spinoff-main", index), true, on_main)
                .h(px(40.))
                .min_w(px(150.))
                .px_5()
                .gap_2()
                .rounded(cx.theme().radius)
                .font_weight(FontWeight::BOLD)
                .child(Icon::new(icon).size_5())
                .child(label);
            depth::glow(button, cx.theme().radius, cx).into_any_element()
        } else {
            Button::new(("spinoff-main", index))
                .outline()
                .icon(icon)
                .child(button_text(label))
                .on_click(on_main)
                .into_any_element()
        };

        let mut actions: Vec<AnyElement> = vec![main];
        if let Some(copy) = copy {
            if let Some(folder) = copy.folder.clone() {
                actions.push(Button::new(("spinoff-folder", index))
                    .outline()
                    .icon(UnluckyIcon::FolderOpen)
                    .tooltip(t::skins::open_folder())
                    .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx))
                    .into_any_element());
            }
            if copy.source == Source::Located {
                actions.push(Button::new(("spinoff-forget", index))
                    .ghost()
                    .icon(UnluckyIcon::Close)
                    .tooltip(t::spinoffs::forget())
                    .on_click(cx.listener(move |page, _, _, cx| {
                        InterfaceConfig::get_mut(cx).spinoff_paths.remove(game.id);
                        page.detect(cx);
                    }))
                    .into_any_element());
            }
        } else {
            if let Some(page) = game.store_page() {
                actions.push(Button::new(("spinoff-store", index))
                    .outline()
                    .icon(UnluckyIcon::ExternalLink)
                    .tooltip(t::bedrock::get_from_store())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        Self::launch(Launch::Open(page.clone().into()), "Microsoft Store", window, cx);
                    }))
                    .into_any_element());
            } else if !detected.played_on_steam {
                // Whoever bought it back then can still have it in their Steam library
                actions.push(Button::new(("spinoff-steam", index))
                    .outline()
                    .icon(UnluckyIcon::Download)
                    .tooltip(t::spinoffs::install_steam())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        Self::launch(Launch::Open(game.steam_install().into()), "Steam", window, cx);
                    }))
                    .into_any_element());
            }
            if can_locate {
                actions.push(Button::new(("spinoff-locate", index))
                    .outline()
                    .icon(UnluckyIcon::Search)
                    .tooltip(t::spinoffs::locate_hint())
                    .on_click(cx.listener(move |_, _, window, cx| Self::locate(game, window, cx)))
                    .into_any_element());
            }
        }

        // Only a game that is installed more than once needs a choice.
        let sources = (detected.copies.len() > 1).then(|| {
            let current = copy.map(|copy| copy.source);
            h_flex().gap_2().flex_wrap().children(detected.copies.iter().enumerate().map(|(copy_index, copy)| {
                let source = copy.source;
                Button::new(SharedString::from(format!("spinoff-source-{index}-{copy_index}")))
                    .small()
                    .outline()
                    .child(button_text(source_name(source)))
                    .selected(current == Some(source))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        InterfaceConfig::get_mut(cx).spinoff_sources.insert(game.id.to_string(), source);
                        cx.notify();
                    }))
            }).collect::<Vec<_>>())
        });

        let theme = cx.theme();
        let details = (!details.is_empty()).then(|| details.join(" · "));
        let actions = h_flex().flex_none().gap_2().children(actions);
        let radius = theme.radius_lg;

        if is_featured {
            let shade = gpui::black();
            return div()
                .relative()
                .w_full()
                .h(px(BANNER_HEIGHT))
                .flex_none()
                .rounded(radius)
                .overflow_hidden()
                .child(artwork(game, game.banner, px(96.), radius).absolute().inset_0().rounded(radius))
                // Keeps the text readable over any picture
                .child(div().absolute().inset_0().rounded(radius).bg(linear_gradient(90.,
                    linear_color_stop(shade.opacity(0.75), 0.),
                    linear_color_stop(shade.opacity(0.), 0.7))))
                .child(v_flex()
                    .absolute()
                    .inset_0()
                    .p_8()
                    .gap_3()
                    .justify_end()
                    .items_start()
                    .text_color(gpui::white())
                    .child(div()
                        .font_family(crate::interface_config::HEADING_FONT)
                        .font_weight(FontWeight::BOLD)
                        .text_size(rems(2.5))
                        .line_height(rems(3.))
                        .child(game.name))
                    .children(details.map(|details| div().text_sm().text_color(gpui::white().opacity(0.85)).child(details)))
                    .children(sources)
                    .child(actions.pt_2()))
                .child(depth::top_highlight(radius))
                .into_any_element();
        }

        let card = v_flex()
            .relative()
            .w_full()
            .rounded(radius)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .child(artwork(game, game.artwork, px(64.), px(0.)).relative().w_full().flex_none().aspect_ratio(ART_RATIO))
            .child(h_flex().w_full().flex_1().p_4().gap_3().flex_wrap().justify_between()
                .child(v_flex().flex_1().min_w(px(150.)).gap_1()
                    .child(div().font_weight(FontWeight::BOLD).child(game.name))
                    .children(details.map(|details| div().text_xs().text_color(theme.muted_foreground).child(details)))
                    .children(sources))
                .child(actions))
            .child(depth::top_highlight(radius));
        depth::lift(("spinoff-card", index), card).into_any_element()
    }
}

impl Page for SpinOffsPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for SpinOffsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = v_flex().w_full().px_8().pt_4().pb_8().gap_4();
        let Some(games) = &self.games else {
            return page.child(loading(cx.theme()));
        };

        let featured = featured(games);
        let banner = self.render_game(featured, &GAMES[featured], &games[featured], true, cx);
        let cards: Vec<_> = GAMES.iter().zip(games).enumerate()
            .filter(|(index, _)| *index != featured)
            .enumerate()
            .map(|(position, (index, (game, detected)))| {
                let card = self.render_game(index, game, detected, false, cx);
                stagger_in(div().flex().min_w_0().child(card), format!("spinoff-{index}"), position + 1).into_any_element()
            })
            .collect();
        // Two or four columns, so four cards never leave a gap
        let columns = if window.viewport_size().width >= px(ONE_ROW_WIDTH) { 4 } else { 2 };

        page
            .child(stagger_in(div().w_full().child(banner), "spinoff-banner", 0))
            .child(div().grid().grid_cols(columns).w_full().gap_4().children(cards))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{can_run, featured};
    use crate::spinoffs::{Detected, GAMES, InstalledCopy, Launch, Source};

    #[test]
    fn only_programs_can_be_located() {
        assert!(can_run(Path::new("Dungeons.exe")));
        assert!(can_run(Path::new("Dungeons.EXE")));
        assert!(!can_run(Path::new("Dungeons.lnk")));
        assert!(!can_run(Path::new("Dungeons")));
    }

    fn installed(last_played: Option<i64>) -> Detected {
        let copy = InstalledCopy { source: Source::Steam, launch: Launch::Open("steam://".into()), folder: None, last_played };
        Detected { copies: vec![copy], played_on_steam: false }
    }

    #[test]
    fn banner_shows_the_game_played_last() {
        let mut games = vec![Detected::default(); GAMES.len()];
        assert_eq!(GAMES[featured(&games)].id, "dungeons_2");
        games[0] = installed(None);
        assert_eq!(featured(&games), 0);
        games[2] = installed(Some(5));
        games[3] = installed(Some(9));
        assert_eq!(featured(&games), 3);
    }
}
