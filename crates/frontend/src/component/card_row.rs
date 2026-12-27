use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Selectable, Theme, button::{ButtonCustomVariant, ButtonVariants}, h_flex, list::{List, ListDelegate, ListState}, scroll::Scrollbar};
use crate::deck::pad::OnPress;
use crate::component::controls::Button;

/// Hover group of a row: children can react with `group_hover(CARD_ROW, ..)`.
pub(crate) const CARD_ROW: &str = "card-row";

/// A searchable list of cards. Its scrollbar runs in the page margin to the right, so the
/// cards line up with the rest of the page and nothing is drawn over them.
pub(crate) fn card_list<D: ListDelegate>(list: &Entity<ListState<D>>, cx: &App) -> Div {
    let scroll_handle = list.read(cx).scroll_handle().clone();
    div()
        .relative()
        .size_full()
        .child(List::new(list).pt_3().scrollbar_visible(false).search_placeholder(t::common::search()))
        .child(div()
            .absolute()
            .top(px(32.))
            .bottom_0()
            .right(px(-18.))
            .w(px(16.))
            .child(Scrollbar::vertical(&scroll_handle).viewport_from_layout()))
}

/// Corner radius of something sitting `inset` inside a `radius_lg` card. Both corners then
/// share one centre; deep insets stop at half the control radius instead of going square.
pub(crate) fn inner_radius(theme: &Theme, inset: Pixels) -> Pixels {
    (theme.radius_lg - inset).max(theme.radius * 0.5)
}

/// The delete action at the right end of a row: quiet until pointed at, then clearly destructive.
pub(crate) fn row_delete_button(id: impl Into<ElementId>, cx: &App) -> Button {
    let theme = cx.theme();
    Button::new(id)
        .custom(ButtonCustomVariant::new(cx)
            .foreground(theme.muted_foreground)
            .hover(theme.danger.opacity(0.22))
            .active(theme.danger.opacity(0.36)))
        .icon(crate::icon::UnluckyIcon::Trash2)
}

/// A list row drawn as its own card. The gap under it belongs to the row, because
/// virtualised lists need every row to have the same height and no spacing between them.
#[derive(IntoElement)]
pub struct CardRow {
    card: Stateful<Div>,
    children: Vec<AnyElement>,
    selected: bool,
    indent: Pixels,
    dense: bool,
}

impl CardRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { card: h_flex().id(id), children: Vec::new(), selected: false, indent: px(0.), dense: false }
    }

    pub fn indent(mut self, indent: Pixels) -> Self {
        self.indent = indent;
        self
    }

    /// Lower rows for long lists that get scanned rather than browsed.
    pub fn dense(mut self) -> Self {
        self.dense = true;
        self
    }

    pub fn on_click(mut self, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.card = self.card.on_press(on_click);
        self
    }
}

impl ParentElement for CardRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Selectable for CardRow {
    fn selected(mut self, selected: bool) -> Self {
        // The list calls this for keyboard focus; it must not clear the row's own selection.
        self.selected |= selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for CardRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let selected = self.selected;
        div().w_full().pb(px(if self.dense { 5. } else { 8. })).pl(self.indent).child(self.card
            .group(CARD_ROW)
            .relative()
            .w_full()
            .h(px(if self.dense { 54. } else { 72. }))
            .pl_2()
            .pr_3()
            .gap_3()
            .items_center()
            .overflow_hidden()
            .rounded(theme.radius_lg)
            .border_1()
            .bg(if selected { theme.primary.opacity(0.14) } else { theme.popover.opacity(0.8) })
            .border_color(if selected { theme.primary.opacity(0.7) } else { theme.border })
            .hover(|this| this.border_color(theme.primary.opacity(if selected { 0.9 } else { 0.45 })))
            .children(self.children))
    }
}
