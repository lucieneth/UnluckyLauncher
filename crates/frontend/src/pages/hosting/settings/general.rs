//! What the server is called, how it shows up in Minecraft, and everything from server.properties.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Sizable, button::ButtonVariants, h_flex, input::{InputEvent, InputState, TextareaState},
    notification::NotificationType, v_flex,
};
use schema::{
    hosting::{GeneralBody, HostingMethod, ServerSettings},
    text_component::{FlatTextComponent, TextComponentRun, TextComponentStyle},
};

use super::{control, row};
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Input, Switch, Textarea};
use crate::{
    component::{
        create_styled_text, named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, section::{panel, section_header},
        select::{Select, SelectEvent, SelectState},
    },
    entity::{DataEntities, hosting::{HostingView, json, show_error, upload}},
    icon::UnluckyIcon,
    labelled,
    notifications::notify,
    pages::hosting::{Tone, notice, server_icon},
};

/// These have their own fields
const SHOWN_ABOVE: [&str; 7] = ["motd", "difficulty", "gamemode", "max-players", "white-list", "view-distance", "server-port"];
const ICON_SIZE: u32 = 64;
const MAX_MOTD: usize = 400;
const COLORS: [(char, u32); 16] = [
    ('0', 0x000000), ('1', 0x0000aa), ('2', 0x00aa00), ('3', 0x00aaaa), ('4', 0xaa0000), ('5', 0xaa00aa), ('6', 0xffaa00), ('7', 0xaaaaaa),
    ('8', 0x555555), ('9', 0x5555ff), ('a', 0x55ff55), ('b', 0x55ffff), ('c', 0xff5555), ('d', 0xff55ff), ('e', 0xffff55), ('f', 0xffffff),
];

/// Minecraft writes colors as § and a letter. A color also ends bold, italic and the rest.
fn parse_motd(text: &str) -> FlatTextComponent {
    let plain = TextComponentStyle { colour: Some(0xaaaaaa), ..Default::default() };
    let mut flat = FlatTextComponent::default();
    let mut style = plain.clone();
    for (index, piece) in text.split('§').enumerate() {
        let mut rest = piece;
        if index > 0 {
            let mut characters = piece.chars();
            let code = characters.next().unwrap_or(' ').to_ascii_lowercase();
            rest = characters.as_str();
            match code {
                'l' => style.bold = Some(true),
                'o' => style.italic = Some(true),
                'n' => style.underlined = Some(true),
                'm' => style.strikethrough = Some(true),
                'r' => style = plain.clone(),
                _ => if let Some((_, color)) = COLORS.iter().find(|(letter, _)| *letter == code) {
                    style = TextComponentStyle { colour: Some(*color), ..Default::default() };
                },
            }
        }
        if !rest.is_empty() {
            let start = flat.content.len();
            flat.content.push_str(rest);
            flat.runs.push(TextComponentRun { range: start..flat.content.len(), style: style.clone() });
        }
    }
    flat
}

/// Any picture, cut to a square and made as small as Minecraft wants it
fn make_icon(picture: PathBuf) -> Option<PathBuf> {
    let picture = image::ImageReader::open(picture).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let icon = picture.resize_to_fill(ICON_SIZE, ICON_SIZE, image::imageops::FilterType::Lanczos3).to_rgba8();
    let path = std::env::temp_dir().join(format!("unlucky-server-icon-{}.png", uuid::Uuid::new_v4()));
    icon.save_with_format(&path, image::ImageFormat::Png).ok()?;
    Some(path)
}

enum Value {
    Switch(bool),
    Text(Entity<InputState>),
}

/// A row in "All settings"
struct Property {
    key: Arc<str>,
    value: Value,
}

type Choice = Entity<SelectState<NamedDropdown<Arc<str>>>>;

pub struct GeneralSettings {
    data: DataEntities,
    id: Arc<str>,
    saved: ServerSettings,
    name: Entity<InputState>,
    address: Entity<InputState>,
    motd: Entity<TextareaState>,
    difficulty: Choice,
    game_mode: Choice,
    max_players: Entity<InputState>,
    view_distance: Entity<InputState>,
    whitelist: bool,
    /// None until "All settings" is opened
    others: Option<Vec<Property>>,
    show_others: bool,
    search: Entity<InputState>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl HostingView for GeneralSettings {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

fn choice(current: &str, known: &[(&'static str, fn() -> &'static str)], window: &mut Window, cx: &mut App) -> Choice {
    let mut items: Vec<_> = known.iter()
        .map(|(value, name)| NamedDropdownItem { name: DropdownName::translated(*name), item: Arc::from(*value) }).collect();
    if !known.iter().any(|(value, _)| *value == current) {
        items.push(NamedDropdownItem { name: DropdownName::new(current.to_string()), item: current.into() });
    }
    NamedDropdown::create_and_select(items, current.into(), window, cx)
}

impl GeneralSettings {
    pub fn new(data: &DataEntities, id: Arc<str>, saved: ServerSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let get = |key: &str, default: &str| saved.properties.get(key).map_or_else(|| default.to_string(), |value| value.to_string());
        let mut _subscriptions = vec![cx.observe(&data.hosting, |_, _, cx| cx.notify())];
        let mut input = |value: String, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value));
            _subscriptions.push(cx.subscribe(&input, |_, _, event: &InputEvent, cx| if matches!(event, InputEvent::Change) { cx.notify() }));
            input
        };
        let name = input(saved.name.to_string(), "", window, cx);
        let address = input(saved.player_address.to_string(), "play.example.com", window, cx);
        let max_players = input(get("max-players", "20"), "", window, cx);
        let view_distance = input(get("view-distance", "10"), "", window, cx);
        let search = input(String::new(), t::hosting::settings::search(), window, cx);

        let motd = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 2).default_value(get("motd", "")));
        let difficulty = choice(&get("difficulty", "easy"), &[
            ("peaceful", t::hosting::settings::peaceful), ("easy", t::hosting::settings::easy),
            ("normal", t::hosting::settings::normal), ("hard", t::hosting::settings::hard),
        ], window, cx);
        let game_mode = choice(&get("gamemode", "survival"), &[
            ("survival", t::quickplay::game_mode::survival), ("creative", t::quickplay::game_mode::creative),
            ("adventure", t::quickplay::game_mode::adventure), ("spectator", t::quickplay::game_mode::spectator),
        ], window, cx);
        _subscriptions.push(cx.subscribe(&motd, |_, _, event: &InputEvent, cx| if matches!(event, InputEvent::Change) { cx.notify() }));
        for select in [&difficulty, &game_mode] {
            _subscriptions.push(cx.subscribe(select, |_, _, _: &SelectEvent<NamedDropdown<Arc<str>>>, cx| cx.notify()));
        }
        let whitelist = get("white-list", "false") == "true";
        Self {
            data: data.clone(), id, saved, name, address, motd, difficulty, game_mode, max_players, view_distance, whitelist, others: None,
            show_others: false, search, saving: false, _subscriptions,
        }
    }

    fn toggle_others(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_others = !self.show_others;
        cx.notify();
        if self.others.is_some() {
            return;
        }
        let mut others = Vec::new();
        for (key, value) in self.saved.properties.iter().filter(|(key, _)| !SHOWN_ABOVE.contains(&&***key)) {
            let value = match &**value {
                "true" => Value::Switch(true),
                "false" => Value::Switch(false),
                text => {
                    let secret = key.contains("password") || key.contains("secret");
                    let input = cx.new(|cx| InputState::new(window, cx).masked(secret).default_value(text.to_string()));
                    self._subscriptions.push(cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    }));
                    Value::Text(input)
                },
            };
            others.push(Property { key: key.clone(), value });
        }
        self.others = Some(others);
    }

    /// Only what is different from the saved settings
    fn changes(&self, cx: &App) -> GeneralBody {
        let mut properties: BTreeMap<Arc<str>, Arc<str>> = BTreeMap::new();
        let mut set = |key: &str, value: &str, default: &str| {
            if self.saved.properties.get(key).map_or(default, |saved| &**saved) != value {
                properties.insert(key.into(), value.into());
            }
        };
        set("motd", &self.motd.read(cx).value(), "");
        set("difficulty", self.difficulty.read(cx).selected_value().map_or("easy", |value| &**value), "easy");
        set("gamemode", self.game_mode.read(cx).selected_value().map_or("survival", |value| &**value), "survival");
        set("max-players", self.max_players.read(cx).value().trim(), "20");
        set("view-distance", self.view_distance.read(cx).value().trim(), "10");
        set("white-list", if self.whitelist { "true" } else { "false" }, "false");
        for property in self.others.iter().flatten() {
            match &property.value {
                Value::Switch(on) => set(&property.key, if *on { "true" } else { "false" }, ""),
                Value::Text(input) => set(&property.key, &input.read(cx).value(), ""),
            }
        }
        let (name, address) = (self.name.read(cx).value(), self.address.read(cx).value());
        GeneralBody {
            name: (name.trim() != &*self.saved.name).then(|| name.trim().into()),
            player_address: (address.trim() != &*self.saved.player_address).then(|| address.trim().into()),
            properties: (!properties.is_empty()).then_some(properties),
        }
    }

    fn mistake(&self, cx: &App) -> Option<&'static str> {
        let within = |input: &Entity<InputState>, from: u32, to: u32| {
            input.read(cx).value().trim().parse::<u32>().is_ok_and(|number| (from..=to).contains(&number))
        };
        let name = self.name.read(cx).value().trim().chars().count();
        let motd = self.motd.read(cx).value();
        if !(1..=40).contains(&name) {
            Some(t::hosting::settings::name_wrong())
        } else if self.address.read(cx).value().trim().chars().count() > 200 {
            Some(t::hosting::settings::address_long())
        } else if motd.lines().count() > 2 || motd.chars().count() > MAX_MOTD {
            Some(t::hosting::settings::motd_wrong())
        } else if !within(&self.max_players, 1, 10000) {
            Some(t::hosting::settings::max_players_wrong())
        } else if !within(&self.view_distance, 3, 32) {
            Some(t::hosting::settings::view_distance_wrong())
        } else {
            None
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.changes(cx);
        self.saving = true;
        cx.notify();
        self.ask::<ServerSettings>(HostingMethod::Patch, "/settings", json(&body), window, cx, |page, answer, window, cx| {
            page.saving = false;
            match answer {
                Ok(settings) => {
                    let text = if settings.pending_restart.is_empty() { t::hosting::settings::saved() } else { t::hosting::settings::saved_restart() };
                    page.saved = settings;
                    notify(window, NotificationType::Success, text, cx);
                },
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    fn pick_icon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some(t::hosting::settings::change_icon().into()),
        });
        let (backend, path) = (self.backend(), format!("/servers/{}/icon", self.id));
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            let Some(picture) = paths.into_iter().next() else { return };
            let icon = cx.background_executor().spawn(async move { make_icon(picture) }).await;
            let answer = match &icon {
                Some(icon) => Some(upload(backend, HostingMethod::Put, path, icon.clone()).await),
                None => None,
            };
            if let Some(icon) = icon {
                _ = std::fs::remove_file(icon);
            }
            _ = cx.update(|window, cx| match answer {
                Some(Ok(())) => notify(window, NotificationType::Success, t::hosting::settings::icon_changed(), cx),
                Some(Err(error)) => show_error(&error, window, cx),
                None => notify(window, NotificationType::Error, t::hosting::settings::not_a_picture(), cx),
            });
        }).detach();
    }

    fn insert_code(&mut self, code: char, window: &mut Window, cx: &mut Context<Self>) {
        self.motd.update(cx, |input, cx| {
            input.insert(format!("§{code}"), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn render_motd(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let colors = COLORS.into_iter().map(|(code, color)| div()
            .id(SharedString::from(format!("color-{code}")))
            .size_5()
            .rounded(px(4.))
            .border_1()
            .border_color(theme.border)
            .bg(rgb(color))
            .cursor_pointer()
            .hover(|this| this.border_color(theme.foreground))
            .on_press(cx.listener(move |page, _, window, cx| page.insert_code(code, window, cx)))).collect::<Vec<_>>();
        let styles = [
            ('l', t::hosting::settings::bold()), ('o', t::hosting::settings::italic()),
            ('n', t::hosting::settings::underlined()), ('r', t::hosting::settings::reset()),
        ].into_iter().map(|(code, name)| Button::new(name).ghost().xsmall().label(name)
            .on_click(cx.listener(move |page, _, window, cx| page.insert_code(code, window, cx)))).collect::<Vec<_>>();
        let preview = parse_motd(&self.motd.read(cx).value());
        v_flex().w_full().gap_2()
            .child(labelled(t::hosting::settings::motd(), Textarea::new(&self.motd)))
            .child(h_flex().flex_wrap().gap_1().children(colors).child(div().w_2()).children(styles))
            .when(!preview.content.trim().is_empty(), |this| this.child(div()
                .w_full().px_3().py_2().rounded(theme.radius).bg(rgb(0x000000)).child(create_styled_text(&preview, false))))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::motd_hint()))
    }

    fn render_others(&self, cx: &mut Context<Self>) -> Div {
        let search = self.search.read(cx).value().trim().to_lowercase();
        let theme = cx.theme();
        let rows = self.others.iter().flatten().enumerate().filter(|(_, property)| property.key.contains(&*search)).map(|(index, property)| {
            let field = match &property.value {
                Value::Switch(on) => Switch::new(("property", index)).checked(*on).on_click(cx.listener(move |page, on: &bool, _, cx| {
                    if let Some(property) = page.others.as_mut().and_then(|others| others.get_mut(index)) {
                        property.value = Value::Switch(*on);
                    }
                    cx.notify();
                })).into_any_element(),
                Value::Text(input) => control(Input::new(input)).into_any_element(),
            };
            row(SharedString::from(property.key.clone()), None, field, theme)
        }).collect::<Vec<_>>();
        panel(theme)
            .child(h_flex().w_full().justify_between().gap_4()
                .child(v_flex()
                    .child(section_header(UnluckyIcon::File, t::hosting::settings::all(), None, theme))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::all_hint())))
                .child(Button::new("show-all").ghost()
                    .icon(if self.show_others { UnluckyIcon::ChevronUp } else { UnluckyIcon::ChevronDown })
                    .label(if self.show_others { t::hosting::settings::hide() } else { t::hosting::settings::show() })
                    .on_click(cx.listener(|page, _, window, cx| page.toggle_others(window, cx)))))
            .when(self.show_others, |this| this
                .child(Input::new(&self.search))
                .when(rows.is_empty(), |this| this.child(div().text_color(theme.muted_foreground).child(t::hosting::settings::no_match())))
                .children(rows))
    }
}

impl Render for GeneralSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mistake = self.mistake(cx);
        let changes = self.changes(cx);
        let changed = changes.name.is_some() || changes.player_address.is_some() || changes.properties.is_some();
        let icon = self.data.hosting.read(cx).icon(&self.id);
        let icon = server_icon(icon, px(64.), cx.theme().radius, cx);
        let motd = self.render_motd(cx);
        let others = self.render_others(cx);
        let theme = cx.theme();
        v_flex().w_full().gap_4()
            .child(panel(theme)
                .child(section_header(UnluckyIcon::Server, t::hosting::settings::general(), None, theme))
                .child(h_flex().gap_4()
                    .child(icon)
                    .child(v_flex().gap_1()
                        .child(Button::new("change-icon").outline().self_start().label(t::hosting::settings::change_icon())
                            .on_click(cx.listener(|page, _, window, cx| page.pick_icon(window, cx))))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::icon_hint()))))
                .child(labelled(t::hosting::settings::name(), Input::new(&self.name)))
                .child(v_flex().gap_1()
                    .child(labelled(t::hosting::settings::address(), Input::new(&self.address)))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::address_hint())))
                .child(motd))
            .child(panel(theme)
                .child(section_header(UnluckyIcon::Settings2, t::hosting::settings::game(), None, theme))
                .child(row(t::hosting::settings::difficulty(), None, control(Select::new(&self.difficulty)), theme))
                .child(row(t::hosting::settings::game_mode(), None, control(Select::new(&self.game_mode)), theme))
                .child(row(t::hosting::settings::max_players(), None, control(Input::new(&self.max_players)), theme))
                .child(row(
                    t::hosting::settings::view_distance(), Some(t::hosting::settings::view_distance_hint().into()),
                    control(Input::new(&self.view_distance)), theme,
                ))
                .child(row(
                    t::hosting::settings::whitelist(), None,
                    Switch::new("whitelist").checked(self.whitelist).on_click(cx.listener(|page, on: &bool, _, cx| {
                        page.whitelist = *on;
                        cx.notify();
                    })), theme,
                )))
            .child(others)
            .children(mistake.filter(|_| changed).map(|mistake| notice(Tone::Bad, mistake, theme)))
            .child(Button::new("save").primary().self_start().label(t::hosting::settings::save())
                .loading(self.saving).disabled(!changed || mistake.is_some() || self.saving)
                .on_click(cx.listener(|page, _, window, cx| page.save(window, cx))))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn a_color_ends_bold() {
        let motd = parse_motd("Hi §l§6gold §lbold§a green§r plain§");
        assert_eq!(motd.content, "Hi gold bold green plain");
        let runs: Vec<_> = motd.runs.iter().map(|run| (&motd.content[run.range.clone()], run.style.colour, run.style.bold)).collect();
        assert_eq!(runs, [
            ("Hi ", Some(0xaaaaaa), None), ("gold ", Some(0xffaa00), None), ("bold", Some(0xffaa00), Some(true)),
            (" green", Some(0x55ff55), None), (" plain", Some(0xaaaaaa), None),
        ]);
    }
}
