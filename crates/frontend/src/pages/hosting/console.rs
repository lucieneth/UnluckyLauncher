//! The live output of a server, its older logs and the line for commands

use std::sync::Arc;

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, Sizable, Theme, button::ButtonVariants, h_flex, input::{InputEvent, InputState},
    scroll::Scrollbar, select::{Select, SelectEvent, SelectState}, spinner::Spinner, v_flex,
};
use schema::hosting::{CommandBody, ConsoleLine, HostingMethod, LineStream, LogContent, LogFile};

use crate::component::controls::{Button, Input};
use crate::{
    component::{empty_state::EmptyState, named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, section::panel},
    entity::{DataEntities, hosting::{HostingView, encode}},
    icon::UnluckyIcon,
    pages::hosting::{Tone, format_size, notice, save_as},
};

const MAX_COMMAND: usize = 1000;
const MAX_HISTORY: usize = 100;

/// None is the live console
type Source = Option<Arc<str>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    Plain,
    Warning,
    Bad,
    Command,
    App,
}

struct Row {
    text: SharedString,
    level: Level,
}

pub struct ConsoleTab {
    data: DataEntities,
    id: Arc<str>,
    command: Entity<InputState>,
    search: Entity<InputState>,
    source: Entity<SelectState<NamedDropdown<Source>>>,
    showing: Source,
    log: Option<LogContent>,
    rows: Vec<Row>,
    list: ListState,
    query: String,
    level: Level,
    /// How much of the live console is in `rows`
    seen: (usize, usize),
    /// Place in the history of commands and what was typed before going there
    recalled: Option<(usize, SharedString)>,
    sending: bool,
    _subscriptions: Vec<Subscription>,
}

impl HostingView for ConsoleTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

fn is_continuation(text: &str) -> bool {
    let trimmed = text.trim_start();
    let indented = trimmed.len() < text.len();
    (indented && trimmed.starts_with("at "))
        || trimmed.starts_with("Caused by: ")
        || trimmed.strip_prefix("... ").is_some_and(|rest| rest.ends_with(" more") && rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// `previous` is the level of the line before, the lines of a stack trace belong to it.
fn level_of(text: &str, previous: Level) -> Level {
    if is_continuation(text) {
        return if previous == Level::Warning { Level::Warning } else { Level::Bad };
    }
    let start = &text[..text.floor_char_boundary(160)];
    for (at, _) in start.match_indices(['[', '/', ' ']) {
        let rest = &start[at + 1..];
        for (word, level) in [
            ("WARNING", Level::Warning), ("WARN", Level::Warning), ("ERROR", Level::Bad), ("FATAL", Level::Bad), ("SEVERE", Level::Bad),
        ] {
            if rest.strip_prefix(word).is_some_and(|rest| rest.starts_with([']', ':'])) {
                return level;
            }
        }
    }
    if text.starts_with("WARNING: ") {
        return Level::Warning;
    }
    let first = text.split([':', ' ']).next().unwrap_or_default();
    if (first.ends_with("Exception") || first.ends_with("Error")) && first.contains('.') {
        return Level::Bad;
    }
    Level::Plain
}

impl ConsoleTab {
    pub fn new(data: &DataEntities, id: Arc<str>, open: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let command = cx.new(|cx| InputState::new(window, cx).placeholder(t::hosting::console::type_command()));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t::hosting::console::search()));
        let live = NamedDropdownItem { name: DropdownName::translated(t::hosting::console::live), item: None };
        let source = cx.new(|cx| SelectState::new(NamedDropdown::new(vec![live]), Some(gpui_component::IndexPath::new(0)), window, cx));

        let token = data.hosting.update(cx, |hosting, cx| hosting.watch_console(id.clone(), cx));
        let hosting = data.hosting.downgrade();
        cx.on_release(move |_, cx| {
            _ = hosting.update(cx, |hosting, cx| hosting.unwatch_console(token, cx));
        }).detach();

        let _subscriptions = vec![
            cx.observe(&data.hosting, |page: &mut Self, _, cx| {
                page.take_live_lines(cx);
                cx.notify();
            }),
            cx.subscribe_in(&command, window, |page, _, event: &InputEvent, window, cx| if let InputEvent::PressEnter { .. } = event {
                page.send(window, cx);
            }),
            cx.subscribe(&search, |page, search, event: &InputEvent, cx| if let InputEvent::Change = event {
                page.query = search.read(cx).value().trim().to_lowercase();
                page.rebuild(cx);
            }),
            cx.subscribe_in(&source, window, |page, _, event: &SelectEvent<NamedDropdown<Source>>, window, cx| {
                let SelectEvent::Confirm(Some(source)) = event else { return };
                page.show(source.clone(), window, cx);
            }),
        ];

        let mut page = Self {
            data: data.clone(), id, command, search, source, showing: None, log: None, rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)), query: String::new(), level: Level::Plain, seen: (0, 0),
            recalled: None, sending: false, _subscriptions,
        };
        page.list.set_follow_mode(FollowMode::Tail);
        page.rebuild(cx);
        page.load_logs(open.clone(), window, cx);
        if open.is_some() {
            page.show(open, window, cx);
        }
        page
    }

    fn load_logs(&self, select: Source, window: &Window, cx: &mut Context<Self>) {
        self.get::<Vec<LogFile>>("/logs", window, cx, move |page, logs, window, cx| {
            // The live console works without the list of logs.
            let logs = logs.unwrap_or_default();
            let mut items = vec![NamedDropdownItem { name: DropdownName::translated(t::hosting::console::live), item: None }];
            items.extend(logs.into_iter().map(|log| NamedDropdownItem {
                name: DropdownName::new(format!("{} ({})", log.name, format_size(log.size))),
                item: Some(log.name),
            }));
            page.source.update(cx, |source, cx| {
                source.set_items(NamedDropdown::new(items), window, cx);
                source.set_selected_value(&select, window, cx);
            });
        });
    }

    fn show(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        self.showing = source.clone();
        self.log = None;
        self.rebuild(cx);
        let Some(name) = source else { return };
        self.get::<LogContent>(&format!("/logs/{}", encode(&name)), window, cx, move |page, log, window, cx| {
            if page.showing.as_ref() != Some(&name) {
                return;
            }
            match log {
                Ok(log) => page.log = Some(log),
                Err(error) => {
                    crate::entity::hosting::show_error(&error, window, cx);
                    page.showing = None;
                    page.source.update(cx, |source, cx| source.set_selected_value(&None, window, cx));
                },
            }
            page.rebuild(cx);
        });
    }

    fn add_row(&mut self, text: &str, stream: Option<LineStream>) {
        let (text, level) = match stream {
            Some(LineStream::In) => (format!("> {text}"), Level::Command),
            Some(LineStream::App) => (text.to_string(), Level::App),
            _ => {
                self.level = level_of(text, self.level);
                (text.replace('\t', "    "), self.level)
            },
        };
        if self.query.is_empty() || text.to_lowercase().contains(&self.query) {
            self.rows.push(Row { text: text.into(), level });
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.level = Level::Plain;
        if self.showing.is_none() {
            let hosting = self.data.hosting.clone();
            let hosting = hosting.read(cx);
            for ConsoleLine { text, stream, .. } in &hosting.console {
                self.add_row(text, Some(*stream));
            }
            self.seen = (hosting.console_revision, hosting.console.len());
        } else if let Some(log) = self.log.take() {
            for line in log.content.lines() {
                self.add_row(line, None);
            }
            self.log = Some(log);
        }
        self.list.reset(self.rows.len());
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    fn take_live_lines(&mut self, cx: &mut Context<Self>) {
        if self.showing.is_some() {
            return;
        }
        let hosting = self.data.hosting.clone();
        let hosting = hosting.read(cx);
        let (revision, seen) = self.seen;
        if hosting.console_revision != revision || hosting.console.len() < seen {
            // The user keeps their place when only the oldest lines were dropped.
            let follows = self.list.is_following_tail();
            let top = self.list.logical_scroll_top();
            self.rebuild(cx);
            if !follows && top.item_ix < self.rows.len() {
                self.list.pause_following_tail();
                self.list.scroll_to(top);
            }
            return;
        }
        let before = self.rows.len();
        for ConsoleLine { text, stream, .. } in &hosting.console[seen..] {
            self.add_row(text, Some(*stream));
        }
        self.seen = (revision, hosting.console.len());
        self.list.splice(before..before, self.rows.len() - before);
    }

    fn accepts_commands(&self, cx: &App) -> bool {
        self.data.hosting.read(cx).server(&self.id).is_some_and(|server| server.process_state.accepts_commands())
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.command.read(cx).value();
        let command = typed.trim().trim_start_matches('/').to_string();
        if command.is_empty() || self.sending || !self.accepts_commands(cx) {
            return;
        }
        if command.chars().count() > MAX_COMMAND {
            crate::notifications::notify(window, gpui_component::notification::NotificationType::Error, t::hosting::console::too_long(), cx);
            return;
        }
        self.sending = true;
        self.change(HostingMethod::Post, "/command", &CommandBody { command: command.clone().into() }, window, cx, move |page, ok, window, cx| {
            page.sending = false;
            if !ok {
                return;
            }
            page.recalled = None;
            page.command.update(cx, |input, cx| input.set_value("", window, cx));
            let id = page.id.clone();
            page.data.hosting.update(cx, |hosting, _| {
                let history = hosting.commands.entry(id).or_default();
                if history.last() != Some(&command) {
                    history.push(command);
                }
                if history.len() > MAX_HISTORY {
                    history.remove(0);
                }
            });
        });
        cx.notify();
    }

    fn recall(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let history = self.data.hosting.read(cx).commands.get(&self.id).cloned().unwrap_or_default();
        let typed = match &self.recalled {
            Some((_, typed)) => typed.clone(),
            None => self.command.read(cx).value(),
        };
        let place = self.recalled.as_ref().map_or(history.len(), |(place, _)| *place);
        let place = if older { place.saturating_sub(1) } else { place + 1 };
        let text = match history.get(place) {
            Some(command) => {
                self.recalled = Some((place, typed));
                command.clone().into()
            },
            None if self.recalled.is_some() => {
                self.recalled = None;
                typed
            },
            None => return,
        };
        self.command.update(cx, |input, cx| input.set_value(text, window, cx));
    }

    fn render_row(&self, index: usize, theme: &Theme) -> AnyElement {
        let Some(row) = self.rows.get(index) else { return div().into_any_element() };
        let mut marks = Vec::new();
        // Lowercasing can move bytes outside ASCII, those lines are only filtered.
        if !self.query.is_empty() && row.text.is_ascii() {
            let mark = HighlightStyle { background_color: Some(theme.primary.opacity(0.35)), ..Default::default() };
            marks.extend(row.text.to_lowercase().match_indices(&self.query).map(|(at, hit)| (at..at + hit.len(), mark)));
        }
        div().w_full().px_4().py(px(1.)).font_family(theme.mono_font_family.clone()).text_size(px(13.)).line_height(px(19.))
            .map(|line| match row.level {
                Level::Plain => line.text_color(theme.foreground.opacity(0.88)),
                Level::Warning => line.text_color(theme.warning),
                Level::Bad => line.text_color(theme.danger),
                Level::Command => line.text_color(theme.primary),
                Level::App => line.text_color(theme.primary).italic(),
            })
            .child(StyledText::new(row.text.clone()).with_highlights(marks))
            .into_any_element()
    }

    fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let showing = self.showing.clone();
        h_flex().w_full().flex_none().gap_2()
            .child(div().flex_1().min_w_0().child(Input::new(&self.search).prefix(Icon::new(UnluckyIcon::Search).small().text_color(theme.muted_foreground)).cleanable(true)))
            .child(div().w(px(280.)).flex_none().child(Select::new(&self.source)))
            .children(showing.map(|name| Button::new("download_log").icon(UnluckyIcon::Download).tooltip(t::hosting::download())
                .on_click(cx.listener(move |page, _, window, cx| {
                    let path = format!("/servers/{}/logs/{}/download", page.id, encode(&name));
                    save_as(page.backend(), path, &name, window, cx);
                }))))
            .child(Button::new("copy_log").icon(UnluckyIcon::Copy).tooltip(t::hosting::console::copy()).disabled(self.rows.is_empty())
                .on_click(cx.listener(|page, _, window, cx| {
                    let text = page.rows.iter().map(|row| row.text.as_ref()).collect::<Vec<_>>().join("\n");
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    crate::notifications::notify(window, gpui_component::notification::NotificationType::Success, t::hosting::console::copied(), cx);
                })))
    }
}

impl Render for ConsoleTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accepts = self.accepts_commands(cx);
        let theme = cx.theme().clone();
        let loading = self.showing.is_some() && self.log.is_none();
        let empty = if !self.query.is_empty() {
            t::hosting::console::no_match()
        } else if self.showing.is_some() {
            t::hosting::console::empty_file()
        } else {
            t::hosting::console::empty()
        };
        let following = self.list.is_following_tail();
        let toolbar = self.render_toolbar(&theme, cx);

        v_flex().size_full().px_6().py_4().gap_3()
            .child(toolbar)
            .when(self.log.as_ref().is_some_and(|log| log.truncated), |page| {
                page.child(notice(Tone::Info, t::hosting::console::truncated(), &theme))
            })
            .child(panel(&theme).relative().flex_1().min_h_0().w_full().p_0().overflow_hidden()
                .map(|panel| if loading {
                    panel.child(h_flex().size_full().justify_center().child(Spinner::new()))
                } else if self.rows.is_empty() {
                    panel.child(v_flex().size_full().p_4().justify_center().child(EmptyState::new(UnluckyIcon::SquareTerminal, empty)))
                } else {
                    panel.child(list(self.list.clone(), cx.processor(|page, index, _, cx| page.render_row(index, cx.theme()))).size_full().py_3())
                        .child(div().absolute().top_0().right_0().bottom_0().w_3().child(Scrollbar::vertical(&self.list)))
                        .when(!following, |panel| panel.child(div().absolute().bottom_3().right_5()
                            .child(Button::new("latest").small().primary().icon(UnluckyIcon::ArrowDown).label(t::hosting::console::latest())
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.list.set_follow_mode(FollowMode::Tail);
                                    cx.notify();
                                })))))
                }))
            .when(self.showing.is_none(), |page| page.child(h_flex().w_full().flex_none().gap_2()
                .capture_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "up" => page.recall(true, window, cx),
                        "down" => page.recall(false, window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(div().flex_1().min_w_0().child(Input::new(&self.command).disabled(!accepts)
                    .prefix(Icon::new(UnluckyIcon::ChevronRight).small().text_color(theme.primary))))
                .child(Button::new("send").primary().label(t::hosting::console::send()).disabled(!accepts).loading(self.sending)
                    .on_click(cx.listener(|page, _, window, cx| page.send(window, cx)))))
                .when(!accepts, |page| page.child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(t::hosting::console::start_first()))))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn levels() {
        assert_eq!(level_of("[12:00:00] [Server thread/WARN]: Can't keep up!", Level::Plain), Level::Warning);
        assert_eq!(level_of("[12:00:00 ERROR]: Broken", Level::Plain), Level::Bad);
        assert_eq!(level_of("\tat net.minecraft.Main.run(Main.java:1)", Level::Warning), Level::Warning);
        assert_eq!(level_of("Caused by: java.io.IOException", Level::Plain), Level::Bad);
        assert_eq!(level_of("java.lang.IllegalStateException: no", Level::Plain), Level::Bad);
        assert_eq!(level_of("[12:00:00] [Server thread/INFO]: ERRORS are fine", Level::Bad), Level::Plain);
    }
}
