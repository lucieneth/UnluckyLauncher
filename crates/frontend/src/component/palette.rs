//! Ctrl+K command palette: jump to any page or instance, or launch an instance, from the keyboard.

use bridge::instance::{InstanceID, InstanceStatus};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable, WindowExt, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};

use crate::deck::pad::OnPress;
use crate::component::controls::Input;
use crate::{Confirm, entity::DataEntities, icon::UnluckyIcon, pages::store_page::StoreGroup, root, ui::PageType};

/// How many rows the palette shows before it scrolls.
const VISIBLE_ROWS: usize = 8;

#[derive(Clone)]
enum Command {
    Page(PageType),
    Settings,
    Storage,
    NewInstance,
    OpenInstance(SharedString),
    Launch(InstanceID, SharedString),
}

#[derive(Clone)]
struct Item {
    icon: UnluckyIcon,
    label: SharedString,
    hint: SharedString,
    command: Command,
}

pub struct Palette {
    data: DataEntities,
    input: Entity<InputState>,
    selected: usize,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

/// Open the palette over the current page.
pub fn open(data: &DataEntities, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let palette = cx.new(|cx| Palette::new(data.clone(), window, cx));
    let focus = palette.read(cx).input.read(cx).focus_handle(cx);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(560.))
            .margin_top(px(96.))
            .p_0()
            .close_button(false)
            .child(palette.clone())
    });
    window.focus(&focus, cx);
}

impl Palette {
    fn new(data: DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t::palette::placeholder()));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                this.selected = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            },
            _ => {},
        });
        Self { data, input, selected: 0, scroll: ScrollHandle::new(), _subscription: subscription }
    }

    /// Every command, in the order shown for an empty query.
    fn items(&self, cx: &App) -> Vec<Item> {
        let mut items = Vec::new();

        let mut instances: Vec<_> = self.data.instances.read(cx).entries.values()
            .map(|entry| entry.read(cx))
            .filter(|entry| entry.name != schema::quickplay::INSTANCE_NAME)
            .map(|entry| (entry.id, entry.name.clone(), entry.status, entry.playtime.last_played_unix_ms.unwrap_or(i64::MIN)))
            .collect();
        instances.sort_by_key(|(.., last_played)| std::cmp::Reverse(*last_played));

        for (id, name, status, _) in &instances {
            if *status == InstanceStatus::NotRunning {
                items.push(Item {
                    icon: UnluckyIcon::Play,
                    label: t::palette::play(name).into(),
                    hint: t::palette::kind::launch().into(),
                    command: Command::Launch(*id, name.clone()),
                });
            }
        }

        let pages = [
            (UnluckyIcon::Box, t::java::title(), PageType::Quickplay),
            (UnluckyIcon::Mountain, t::bedrock::title(), PageType::Bedrock),
            (UnluckyIcon::Swords, t::spinoffs::title(), PageType::SpinOffs),
            (UnluckyIcon::Shirt, t::skins::title(), PageType::Skins),
            (UnluckyIcon::Archive, t::sidebar::modded(), PageType::Modpacks),
            (UnluckyIcon::Download, t::import::label(), PageType::Import),
            (UnluckyIcon::RefreshCcw, t::instance::sync::label(), PageType::Syncing),
            (UnluckyIcon::Brush, t::skin_editor::title(), PageType::SkinEditor),
        ];
        let stores = StoreGroup::ALL.into_iter().flat_map(StoreGroup::kinds)
            .map(|kind| (kind.icon(), kind.title(), PageType::Store { kind, installing_for: None }));
        for (icon, label, page) in pages.into_iter().chain(stores) {
            if matches!(page, PageType::Bedrock | PageType::SpinOffs) && !cfg!(windows) {
                continue;
            }
            items.push(Item { icon, label: label.into(), hint: t::palette::kind::page().into(), command: Command::Page(page) });
        }
        items.push(Item {
            icon: UnluckyIcon::Settings,
            label: t::settings::title().into(),
            hint: t::palette::kind::page().into(),
            command: Command::Settings,
        });
        items.push(Item {
            icon: UnluckyIcon::HardDrive,
            label: t::storage::title().into(),
            hint: t::palette::kind::page().into(),
            command: Command::Storage,
        });
        items.push(Item {
            icon: UnluckyIcon::Plus,
            label: t::palette::new_instance().into(),
            hint: t::palette::kind::action().into(),
            command: Command::NewInstance,
        });

        for (_, name, ..) in &instances {
            items.push(Item {
                icon: UnluckyIcon::Box,
                label: t::palette::open(name).into(),
                hint: t::palette::kind::instance().into(),
                command: Command::OpenInstance(name.clone()),
            });
        }

        items
    }

    /// The commands matching the query, best match first.
    fn matches(&self, cx: &App) -> Vec<Item> {
        let query = self.input.read(cx).value().to_lowercase();
        let query = query.trim();
        let items = self.items(cx);
        if query.is_empty() {
            return items;
        }
        let mut scored: Vec<(u32, usize, Item)> = items.into_iter().enumerate()
            .filter_map(|(order, item)| score(query, &item.label.to_lowercase()).map(|score| (score, order, item)))
            .collect();
        scored.sort_by_key(|(score, order, _)| (std::cmp::Reverse(*score), *order));
        scored.into_iter().map(|(.., item)| item).collect()
    }

    fn select(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.matches(cx).len();
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count as isize) as usize;
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    fn run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.matches(cx).into_iter().nth(index) else { return };
        window.close_dialog(cx);
        let data = self.data.clone();
        match item.command {
            // Importing is reached from the list of instances, so that is where it leads back to
            Command::Page(page @ PageType::Import) => root::switch_page(page, &[PageType::Quickplay], window, cx),
            Command::Page(page @ PageType::SkinEditor) => root::switch_page(page, &[PageType::Skins], window, cx),
            Command::Page(page) => root::switch_page(page, &[], window, cx),
            Command::Settings => root::open_settings(window, cx),
            Command::Storage => root::open_storage(window, cx),
            Command::NewInstance => crate::modals::create_instance::open_create_instance(
                data.metadata.clone(), data.instances.clone(), data.backend_handle.clone(), window, cx),
            Command::OpenInstance(name) => root::switch_page(PageType::InstancePage { name }, &[PageType::Quickplay], window, cx),
            Command::Launch(id, name) => root::start_instance(id, name, None, &data, window, cx),
        }
    }
}

/// Rank a label against the query: a prefix beats a word start beats any substring
/// beats a scattered subsequence; `None` means no match.
fn score(query: &str, label: &str) -> Option<u32> {
    if label.starts_with(query) {
        return Some(400);
    }
    if let Some(at) = label.find(query) {
        let word_start = label[..at].ends_with(' ');
        return Some(if word_start { 300 } else { 200 });
    }
    let mut chars = label.chars();
    query.chars().filter(|c| !c.is_whitespace())
        .all(|wanted| chars.by_ref().any(|c| c == wanted))
        .then_some(100)
}

impl Render for Palette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let matches = self.matches(cx);
        if self.selected >= matches.len() {
            self.selected = matches.len().saturating_sub(1);
        }
        let theme = cx.theme();
        let (primary, muted, border, radius) = (theme.primary, theme.muted_foreground, theme.border, theme.radius);

        let rows = matches.iter().enumerate().map(|(index, item)| {
            let selected = index == self.selected;
            h_flex()
                .id(("palette-item", index))
                .w_full()
                .h(px(40.))
                .px_3()
                .gap_3()
                .rounded(radius)
                .cursor_pointer()
                .when(selected, |row| row.bg(primary.opacity(0.16)))
                .when(!selected, |row| row.hover(|row| row.bg(primary.opacity(0.07))))
                .child(Icon::new(item.icon.clone()).small().text_color(if selected { primary } else { muted }))
                .child(div().flex_1().truncate().child(item.label.clone()))
                .child(div().text_xs().text_color(muted).child(item.hint.clone()))
                .on_press(cx.listener(move |this, _, window, cx| this.run(index, window, cx)))
                .into_any_element()
        }).collect::<Vec<_>>();

        let list = if rows.is_empty() {
            div().px_3().py_4().text_sm().text_color(muted).child(t::palette::empty()).into_any_element()
        } else {
            v_flex()
                .id("palette-list")
                .p_1()
                .gap_px()
                .max_h(px(41. * VISIBLE_ROWS as f32 + 8.))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(rows)
                .into_any_element()
        };

        v_flex()
            .w_full()
            // The launcher binds Enter to `Confirm` globally, so it arrives here as an action.
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.run(this.selected, window, cx)))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "up" => this.select(-1, cx),
                    "down" => this.select(1, cx),
                    "tab" => this.select(if event.keystroke.modifiers.shift { -1 } else { 1 }, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(div()
                .p_2()
                .border_b_1()
                .border_color(border)
                .child(Input::new(&self.input).prefix(Icon::new(UnluckyIcon::Search).small()).appearance(false).large()))
            .child(list)
            .child(h_flex()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(border)
                .text_xs()
                .text_color(muted)
                .child(t::palette::footer()))
    }
}
