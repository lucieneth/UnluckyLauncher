//! The controls of `gpui_component`, which the controller can reach in Deck mode. Use these in the main window.

use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, FocusableExt, Icon, RoleOverride, Selectable, Sizable, Size,
    button::{self, ButtonRounded, ButtonVariant, ButtonVariants},
    checkbox, input, radio, slider, spinner::Spinner, switch,
};

use crate::deck::pad::{Kind, marker, reachable};

/// Methods that only pass their arguments on.
macro_rules! pass_on {
    ($($name:ident($($arg:ident: $type:ty),*);)*) => {
        $(pub fn $name(mut self, $($arg: $type),*) -> Self {
            self.inner = self.inner.$name($($arg),*);
            self
        })*
    };
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    inner: button::Button,
    disabled: bool,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self { inner: button::Button::new(id.clone()), id, disabled: false }
    }

    pass_on! {
        outline();
        compact();
        rounded(rounded: impl Into<ButtonRounded>);
        label(label: impl Into<SharedString>);
        tooltip(tooltip: impl Into<SharedString>);
        tooltip_with_action(tooltip: impl Into<SharedString>, action: &dyn Action, context: Option<&str>);
        loading(loading: bool);
        on_click(handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static);
        dropdown_caret(caret: bool);
        tab_stop(tab_stop: bool);
    }
}

impl Button {
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.inner = self.inner.icon(icon.into());
        self
    }

    /// In place of the icon
    pub fn spinner(mut self) -> Self {
        self.inner = self.inner.icon(Spinner::new());
        self
    }

    /// For what only takes a button of `gpui_component`.
    pub fn into_inner(self) -> button::Button {
        self.inner.child(marker(self.id))
    }
}

impl From<Button> for AnyElement {
    fn from(button: Button) -> Self {
        button.into_any_element()
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(self.id, !self.disabled, self.inner)
    }
}

impl ButtonVariants for Button {
    fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.inner = self.inner.with_variant(variant);
        self
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    inner: switch::Switch,
    disabled: bool,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self { inner: switch::Switch::new(id.clone()), id, disabled: false }
    }

    pass_on! {
        checked(checked: bool);
        label(label: impl Into<gpui_component::text::Text>);
        tooltip(tooltip: impl Into<SharedString>);
        on_click(handler: impl Fn(&bool, &mut Window, &mut App) + 'static);
    }
}

impl RenderOnce for Switch {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(self.id, !self.disabled, self.inner)
    }
}

#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    inner: checkbox::Checkbox,
    disabled: bool,
}

impl Checkbox {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self { inner: checkbox::Checkbox::new(id.clone()), id, disabled: false }
    }

    pass_on! {
        checked(checked: bool);
        label(label: impl Into<gpui_component::text::Text>);
        tooltip(tooltip: impl Into<SharedString>);
        on_click(handler: impl Fn(&bool, &mut Window, &mut App) + 'static);
    }
}

impl RenderOnce for Checkbox {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(self.id, !self.disabled, self.inner)
    }
}

impl InteractiveElement for Checkbox {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

#[derive(IntoElement)]
pub struct Input {
    id: ElementId,
    inner: input::Input,
    disabled: bool,
    is_search: bool,
}

impl Input {
    pub fn new(state: &Entity<input::InputState>) -> Self {
        Self { id: ElementId::View(state.entity_id()), inner: input::Input::new(state), disabled: false, is_search: false }
    }

    /// The field that Y goes to
    pub fn search(mut self) -> Self {
        self.is_search = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.inner = self.inner.disabled(disabled);
        self
    }

    pub fn focus_ring(mut self, enabled: bool) -> Self {
        self.inner = self.inner.focus_ring(enabled);
        self
    }

    pass_on! {
        prefix(prefix: impl IntoElement);
        suffix(suffix: impl IntoElement);
        h_full();
        h(height: impl Into<DefiniteLength>);
        appearance(appearance: bool);
        bordered(bordered: bool);
        focus_bordered(bordered: bool);
        cleanable(cleanable: bool);
        mask_toggle();
        readonly(readonly: bool);
        role(role: impl Into<RoleOverride>);
    }
}

impl RenderOnce for Input {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(self.id, !self.disabled, self.inner).kind(if self.is_search { Kind::Search } else { Kind::Press })
    }
}

#[derive(IntoElement)]
pub struct Slider {
    state: Entity<slider::SliderState>,
    disabled: bool,
}

impl Slider {
    pub fn new(state: &Entity<slider::SliderState>) -> Self {
        Self { state: state.clone(), disabled: false }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(ElementId::View(self.state.entity_id()), !self.disabled, slider::Slider::new(&self.state).disabled(self.disabled))
            .kind(Kind::Slider(self.state.downgrade()))
    }
}

#[derive(IntoElement)]
pub struct NumberInput {
    id: ElementId,
    inner: input::NumberInput,
    disabled: bool,
}

impl NumberInput {
    pub fn new(state: &Entity<input::InputState>) -> Self {
        Self { id: ElementId::View(state.entity_id()), inner: input::NumberInput::new(state), disabled: false }
    }

    pub fn focus_ring(mut self, enabled: bool) -> Self {
        self.inner = self.inner.focus_ring(enabled);
        self
    }

    pass_on! {
        suffix(suffix: impl IntoElement);
    }
}

impl RenderOnce for NumberInput {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(self.id, !self.disabled, self.inner)
    }
}

#[derive(IntoElement)]
pub struct Textarea {
    id: ElementId,
    inner: input::Textarea,
}

impl Textarea {
    pub fn new(state: &Entity<input::TextareaState>) -> Self {
        Self { id: ElementId::View(state.entity_id()), inner: input::Textarea::new(state) }
    }
}

impl RenderOnce for Textarea {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(self.id, true, self.inner)
    }
}

#[derive(IntoElement)]
pub struct Radio {
    id: ElementId,
    inner: radio::Radio,
    disabled: bool,
}

impl Radio {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self { inner: radio::Radio::new(id.clone()), id, disabled: false }
    }

    pass_on! {
        checked(checked: bool);
        label(label: impl Into<gpui_component::text::Text>);
        on_click(handler: impl Fn(&bool, &mut Window, &mut App) + 'static);
    }
}

impl RenderOnce for Radio {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reachable(self.id, !self.disabled, self.inner)
    }
}

macro_rules! styled {
    ($($type:ty),*) => {
        $(impl Styled for $type {
            fn style(&mut self) -> &mut StyleRefinement {
                self.inner.style()
            }
        }

        impl Sizable for $type {
            fn with_size(mut self, size: impl Into<Size>) -> Self {
                self.inner = self.inner.with_size(size);
                self
            }
        })*
    };
}
styled!(Button, Switch, Checkbox, Input, NumberInput, Radio);

macro_rules! disableable {
    ($($type:ty),*) => {
        $(impl Disableable for $type {
            fn disabled(mut self, disabled: bool) -> Self {
                self.disabled = disabled;
                self.inner = self.inner.disabled(disabled);
                self
            }
        })*
    };
}
disableable!(Button, Switch, Checkbox, NumberInput, Radio);

macro_rules! selectable_parent {
    ($($type:ty),*) => {
        $(impl Selectable for $type {
            fn selected(mut self, selected: bool) -> Self {
                self.inner = self.inner.selected(selected);
                self
            }

            fn is_selected(&self) -> bool {
                self.inner.is_selected()
            }
        }

        impl ParentElement for $type {
            fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
                self.inner.extend(elements);
            }
        })*
    };
}
selectable_parent!(Button, Checkbox);
