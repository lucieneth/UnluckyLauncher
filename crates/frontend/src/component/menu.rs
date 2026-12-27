use crate::deck::pad::OnPress;
use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, rems};
use gpui_component::{ActiveTheme, StyledExt, h_flex, tooltip::Tooltip, v_flex};

#[derive(IntoElement)]
pub struct MenuGroup {
    title: SharedString,
    children: Vec<MenuGroupItem>,
}

impl MenuGroup {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            children: Vec::new(),
        }
    }

    pub fn child(mut self, child: MenuGroupItem) -> Self {
        self.children.push(child);
        self
    }
}

impl RenderOnce for MenuGroup {
    fn render(self, _window: &mut gpui::Window, cx: &mut gpui::App) -> impl gpui::IntoElement {
        let title = div()
            .px_3()
            .pb_1()
            .text_xs()
            .font_semibold()
            .text_color(cx.theme().muted_foreground.opacity(0.8))
            .child(self.title.to_uppercase());

        v_flex().gap_1().overflow_x_hidden().child(title).children(self.children)
    }
}

#[derive(IntoElement)]
pub struct MenuGroupItem {
    title: SharedString,
    icon: Option<AnyElement>,
    active: bool,
    badge: Option<SharedString>,
    tooltip: Option<SharedString>,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl MenuGroupItem {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            icon: None,
            active: false,
            badge: None,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    pub fn badge(mut self, text: impl Into<SharedString>) -> Self {
        self.badge = Some(text.into());
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for MenuGroupItem {
    fn render(self, _window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let id = self.title.clone();
        let disabled = self.on_click.is_none();
        let mut item = h_flex()
            .line_height(rems(1.0))
            .id(self.title.clone())
            .role(gpui::Role::Button)
            .aria_label(self.title.clone())
            .px_3()
            .py_2()
            .gap_3()
            .when(cx.theme().font_family.as_ref() == crate::interface_config::HEADING_FONT, |item| {
                item.px_1().gap_1p5()
            })
            .items_center()
            .text_sm()
            .overflow_x_hidden()
            .whitespace_nowrap()
            .when_some(self.icon, ParentElement::child)
            .child(self.title)
            .when_some(self.badge, |item, badge| item.child(
                div().text_xs().rounded_sm().px_1().bg(cx.theme().sidebar_accent).child(badge)
            ))
            .rounded(cx.theme().radius)
            .when_some(self.tooltip, |this, tooltip| {
                this.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            })
            .when_some(self.on_click, |this, on_click| {
                this.on_press(move |event, window, cx| {
                    (on_click)(event, window, cx);
                })
            });

        if disabled {
            item = item.opacity(0.65);
        } else if self.active {
            item = item.font_medium().text_color(cx.theme().sidebar_accent_foreground);
        } else {
            item = item.hover(|this| {
                this.bg(cx.theme().sidebar_accent.opacity(0.5))
                    .text_color(cx.theme().sidebar_accent_foreground)
            });
        }
        crate::component::motion::highlight(item, id, self.active, cx)
    }
}
