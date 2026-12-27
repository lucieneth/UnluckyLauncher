//! A dropdown whose list grows out of the field as a [`FluidMenu`].
//!
//! Drop-in for `gpui_component::select`: it uses the same delegates and items, but the library's
//! own popup cannot be restyled from outside.

use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, IconName, IndexPath, Sizable, Size, StyleSized, StyledExt, button::ButtonVariants, dialog::Cancel, h_flex, list::{List, ListDelegate, ListState}, select::SelectListItem
};
pub use gpui_component::select::{SearchableVec, SelectDelegate, SelectItem};

use super::fluid_menu::{Align, FluidMenu, Placement};
use crate::deck::pad::OnPress;
use crate::component::controls::Button;

type Value<D> = <<D as SelectDelegate>::Item as SelectItem>::Value;

const MAX_LIST_HEIGHT: f32 = 320.;

pub enum SelectEvent<D: SelectDelegate> {
    Confirm(Option<Value<D>>),
}

/// Feeds the library's list from a [`SelectDelegate`].
struct Rows<D: SelectDelegate> {
    delegate: D,
    owner: WeakEntity<SelectState<D>>,
    selection: Vec<(IndexPath, D::Item)>,
    cursor: Option<IndexPath>,
    query: String,
    size: Size,
}

impl<D: SelectDelegate> ListDelegate for Rows<D> {
    type Item = SelectListItem;

    fn perform_search(&mut self, query: &str, window: &mut Window, cx: &mut Context<ListState<Self>>) -> Task<()> {
        self.query = query.to_owned();
        self.delegate.perform_search(query, window, cx)
    }

    fn sections_count(&self, cx: &App) -> usize {
        self.delegate.sections_count(cx)
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.delegate.items_count(section)
    }

    fn render_item(
        &mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let item = self.delegate.item(ix)?;
        let checked = self.delegate.is_item_checked(ix, item, &self.selection, cx);
        let row = SelectListItem::new(ix.row)
            .disabled(!self.delegate.is_item_enabled(ix, item, cx))
            .with_size(self.size);
        Some(match self.delegate.render_item(ix, item, checked, window, cx) {
            Some(custom) => row.child(custom),
            None => row
                .checked(checked)
                .child(div().whitespace_nowrap().child(item.render(window, cx).into_any_element())),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<ListState<Self>>) -> impl IntoElement {
        h_flex()
            .justify_center()
            .py_6()
            .text_color(cx.theme().muted_foreground.opacity(0.6))
            .child(Icon::new(IconName::Inbox).size(px(28.)))
    }

    fn set_selected_index(&mut self, ix: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {
        self.cursor = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some((ix, item)) = self.cursor.and_then(|ix| Some((ix, self.delegate.item(ix)?.clone()))) else { return };
        if !self.delegate.is_item_enabled(ix, &item, cx) {
            return;
        }
        let owner = self.owner.clone();
        // The list is borrowed right now and the owner has to write to it.
        window.defer(cx, move |window, cx| {
            _ = owner.update(cx, |this, cx| {
                let value = item.value().clone();
                this.selection = Some((ix, item));
                this.sync_selection(cx);
                this.menu.close(window, cx);
                cx.emit(SelectEvent::Confirm(Some(value)));
                cx.notify();
            });
        });
    }
}

#[derive(Clone, Default)]
struct Options {
    style: StyleRefinement,
    size: Size,
    placeholder: Option<SharedString>,
    title_prefix: Option<SharedString>,
    search_placeholder: Option<SharedString>,
    menu_width: Option<Pixels>,
    cleanable: bool,
    disabled: bool,
}

pub struct SelectState<D: SelectDelegate> {
    list: Entity<ListState<Rows<D>>>,
    menu: FluidMenu,
    focus_handle: FocusHandle,
    selection: Option<(IndexPath, D::Item)>,
    searchable: bool,
    options: Rc<Options>,
}

impl<D: SelectDelegate> SelectState<D> {
    pub fn new(delegate: D, selected_index: Option<IndexPath>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let selection = selected_index.and_then(|ix| Some((ix, delegate.item(ix)?.clone())));
        let rows = Rows {
            delegate,
            owner: cx.weak_entity(),
            selection: selection.iter().cloned().collect(),
            cursor: None,
            query: String::new(),
            size: Size::default(),
        };
        Self {
            list: cx.new(|cx| ListState::new(rows, window, cx)),
            menu: FluidMenu::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            selection,
            searchable: false,
            options: Rc::default(),
        }
    }

    /// Whether the menu starts with a search field.
    pub fn searchable(mut self, searchable: bool) -> Self {
        self.searchable = searchable;
        self
    }

    pub fn set_selected_index(&mut self, ix: Option<IndexPath>, window: &mut Window, cx: &mut Context<Self>) {
        self.selection = ix.and_then(|ix| Some((ix, self.list.read(cx).delegate().delegate.item(ix)?.clone())));
        self.list.update(cx, |list, cx| list.set_selected_index(ix, window, cx));
        self.sync_selection(cx);
        cx.notify();
    }

    pub fn set_selected_value(&mut self, value: &Value<D>, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_query(window, cx);
        let ix = self.list.read(cx).delegate().delegate.position(value);
        self.set_selected_index(ix, window, cx);
    }

    pub fn set_items(&mut self, items: D, _: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().delegate = items;
            cx.notify();
        });
        cx.notify();
    }

    pub fn selected_index(&self, _: &App) -> Option<IndexPath> {
        self.selection.as_ref().map(|(ix, _)| *ix)
    }

    pub fn selected_value(&self) -> Option<&Value<D>> {
        self.selection.as_ref().map(|(_, item)| item.value())
    }

    fn sync_selection(&self, cx: &mut Context<Self>) {
        let selection = self.selection.iter().cloned().collect();
        self.list.update(cx, |list, cx| {
            list.delegate_mut().selection = selection;
            cx.notify();
        });
    }

    /// The delegate only knows positions within the current matches.
    fn clear_query(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list.read(cx).delegate().query.is_empty() {
            self.list.update(cx, |list, cx| list.set_query("", window, cx));
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.disabled {
            return;
        }
        if self.menu.is_open() {
            self.menu.close(window, cx);
        } else {
            self.clear_query(window, cx);
            let position = self.selected_value()
                .and_then(|value| self.list.read(cx).delegate().delegate.position(value));
            self.focus_handle.focus(window, cx);
            self.menu.open(0, window, cx);
            self.list.update(cx, |list, cx| {
                list.set_searchable(self.searchable, cx);
                list.set_selected_index(position, window, cx);
                if let Some(position) = position {
                    list.scroll_to_item(position, ScrollStrategy::Center, window, cx);
                }
                list.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_selected_index(None, window, cx);
        cx.emit(SelectEvent::Confirm(None));
    }

    fn render_title(&self, cx: &App) -> AnyElement {
        let Some((_, item)) = &self.selection else {
            return div()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(self.options.placeholder.clone().unwrap_or_else(|| t::instance::none_selected().into()))
                .into_any_element();
        };
        let title = item.display_title().unwrap_or_else(|| match &self.options.title_prefix {
            Some(prefix) => format!("{prefix}{}", item.title()).into_any_element(),
            None => item.title().into_any_element(),
        });
        div().truncate().child(title).into_any_element()
    }
}

impl<D: SelectDelegate> EventEmitter<SelectEvent<D>> for SelectState<D> {}

impl<D: SelectDelegate> Focusable for SelectState<D> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl<D: SelectDelegate> Render for SelectState<D> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let options = self.options.clone();
        let open = self.menu.is_open();
        let focused = !open && !options.disabled && self.focus_handle.is_focused(window);

        let width = options.menu_width.unwrap_or(px(0.)).max(self.menu.trigger_width(0));
        let placement = Placement::new(Align::Start).width(width).outset(px(0.)).nested();
        let menu = self.menu.clone();
        let layer = menu.layer(placement, window, cx, |_, window, cx| {
            let height = (window.viewport_size().height * 0.45).min(px(MAX_LIST_HEIGHT));
            self.list.update(cx, |list, _| list.delegate_mut().size = options.size);
            let menu = menu.clone();
            let list = self.list.clone();
            div()
                // The list lets Esc through; without this it would also close the dialog around it.
                .on_action(move |_: &Cancel, window, cx| menu.close(window, cx))
                // The launcher binds Enter to its own `Confirm` globally, so the list never sees the key.
                .on_action(move |_: &crate::Confirm, window, cx| {
                    list.update(cx, |list, cx| list.delegate_mut().confirm(false, window, cx));
                })
                .child(List::new(&self.list)
                    .when_some(options.search_placeholder.clone(), |this, text| this.search_placeholder(text))
                    .with_size(options.size)
                    .max_h(height)
                    .paddings(Edges::all(px(5.))))
                .into_any_element()
        });

        let theme = cx.theme();
        let hover = theme.primary.opacity(0.55);
        let clearable = options.cleanable && !options.disabled && self.selection.is_some();
        let field = h_flex()
            .id("select-field")
            .w_full()
            .gap_1()
            .justify_between()
            .border_1()
            .rounded(theme.radius)
            .input_size(options.size)
            .input_text_size(options.size)
            .track_focus(&self.focus_handle)
            .map(|this| if open {
                // The outline of the menu takes over.
                this.border_color(transparent_black())
            } else {
                this.bg(theme.background).border_color(if focused { theme.ring } else { theme.input })
            })
            .map(|this| if options.disabled {
                this.opacity(0.5)
            } else {
                this.cursor_pointer()
                    .when(!open, |this| this.hover(|this| this.border_color(hover)))
                    .on_press(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "down" | "up") && !this.menu.is_open() {
                            this.toggle(window, cx);
                            cx.stop_propagation();
                        }
                    }))
            })
            .child(div().flex_1().min_w_0().overflow_hidden().child(self.render_title(cx)))
            .child(if clearable {
                Button::new("select-clear")
                    .icon(IconName::CircleX)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.clear(window, cx);
                    }))
                    .into_any_element()
            } else {
                Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown })
                    .xsmall()
                    .text_color(theme.muted_foreground)
                    .into_any_element()
            });

        div()
            .relative()
            .w_full()
            .refine_style(&options.style)
            .child(self.menu.tab())
            .child(self.menu.trigger(0, field))
            .children(layer)
    }
}

#[derive(IntoElement)]
pub struct Select<D: SelectDelegate> {
    state: Entity<SelectState<D>>,
    options: Options,
}

impl<D: SelectDelegate> Select<D> {
    pub fn new(state: &Entity<SelectState<D>>) -> Self {
        Self { state: state.clone(), options: Options::default() }
    }

    /// Width of the menu if it should be wider than the field.
    pub fn menu_width(mut self, width: impl Into<Pixels>) -> Self {
        self.options.menu_width = Some(width.into());
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.options.placeholder = Some(placeholder.into());
        self
    }

    /// Text in front of the selected title.
    pub fn title_prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.options.title_prefix = Some(prefix.into());
        self
    }

    pub fn search_placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.options.search_placeholder = Some(placeholder.into());
        self
    }

    /// Whether the selection can be removed again.
    pub fn cleanable(mut self, cleanable: bool) -> Self {
        self.options.cleanable = cleanable;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.options.disabled = disabled;
        self
    }
}

impl<D: SelectDelegate> Sizable for Select<D> {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.options.size = size.into();
        self
    }
}

impl<D: SelectDelegate> Styled for Select<D> {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.options.style
    }
}

impl<D: SelectDelegate> RenderOnce for Select<D> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        self.state.update(cx, |state, _| state.options = Rc::new(self.options));
        self.state
    }
}
