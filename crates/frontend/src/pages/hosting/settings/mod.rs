//! Settings of one server. Each group is a page of its own, saved by itself.

mod delete;
mod general;
mod java_flags;
pub(super) mod network;
mod performance;

use std::sync::Arc;

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{Icon, StyledExt, Selectable, Theme, button::ButtonVariants, h_flex, spinner::Spinner, v_flex};
use schema::hosting::ServerSettings;

use crate::component::controls::Button;
use crate::{
    component::error_alert::ErrorAlert,
    entity::{DataEntities, hosting::HostingView},
    icon::UnluckyIcon,
    pages::hosting::{shared, tab_body},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    General,
    Performance,
    Network,
    Delete,
}

impl Group {
    const ALL: [Group; 4] = [Group::General, Group::Performance, Group::Network, Group::Delete];

    fn look(self) -> (&'static str, UnluckyIcon) {
        match self {
            Group::General => (t::hosting::settings::general(), UnluckyIcon::Settings2),
            Group::Performance => (t::hosting::settings::performance(), UnluckyIcon::Zap),
            Group::Network => (t::hosting::settings::network(), UnluckyIcon::Network),
            Group::Delete => (t::hosting::settings::delete(), UnluckyIcon::Trash2),
        }
    }
}

/// A title and a hint on the left, the control on the right
pub(super) fn row(title: impl Into<SharedString>, hint: Option<SharedString>, control: impl IntoElement, theme: &Theme) -> Div {
    h_flex()
        .w_full()
        .gap_6()
        .items_center()
        .justify_between()
        .pt_3()
        .border_t_1()
        .border_color(theme.border.opacity(0.6))
        .child(v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(div().font_medium().child(title.into()))
            .when_some(hint, |this, hint| this.child(div().text_sm().text_color(theme.muted_foreground).child(hint))))
        .child(div().flex_none().child(control))
}

pub(super) fn control(control: impl IntoElement) -> Div {
    div().w(px(280.)).child(control)
}

pub struct SettingsTab {
    data: DataEntities,
    id: Arc<str>,
    settings: Option<ServerSettings>,
    problem: Option<SharedString>,
    group: Group,
    /// Opened pages stay, so that switching between them keeps what isn't saved yet
    pages: Vec<(Group, AnyView)>,
}

impl HostingView for SettingsTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl SettingsTab {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self { data: data.clone(), id, settings: None, problem: None, group: Group::General, pages: Vec::new() };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.get::<ServerSettings>("/settings", window, cx, |page, answer, window, cx| match answer {
            Ok(settings) => {
                page.settings = Some(settings);
                page.problem = None;
                page.open(page.group, window, cx);
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }

    fn open(&mut self, group: Group, window: &mut Window, cx: &mut Context<Self>) {
        self.group = group;
        cx.notify();
        let Some(settings) = &self.settings else { return };
        if self.pages.iter().any(|(opened, _)| *opened == group) {
            return;
        }
        let (data, id) = (&self.data, self.id.clone());
        let view: AnyView = match group {
            Group::General => cx.new(|cx| general::GeneralSettings::new(data, id, settings.clone(), window, cx)).into(),
            Group::Performance => {
                cx.new(|cx| performance::PerformanceSettings::new(data, id, settings.performance.clone(), window, cx)).into()
            },
            Group::Network => cx.new(|cx| network::NetworkSettings::new(data, id, window, cx)).into(),
            Group::Delete => cx.new(|cx| delete::DeleteSettings::new(data, id, cx)).into(),
        };
        self.pages.push((group, view));
    }
}

impl Render for SettingsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = tab_body("hosting-settings");
        if let Some(problem) = &self.problem {
            return body.child(ErrorAlert::new(t::hosting::settings::load_failed().into(), problem.clone()));
        }
        let Some((_, page)) = self.pages.iter().find(|(group, _)| *group == self.group) else {
            return body.child(h_flex().w_full().py_8().justify_center().child(Spinner::new()));
        };
        let page = page.clone();
        let is_admin = self.data.hosting.read(cx).is_admin();
        let groups = Group::ALL.into_iter().filter(|_| is_admin).map(|group| {
            let (name, icon) = group.look();
            Button::new(name)
                .ghost()
                .w_full()
                .icon(Icon::new(icon))
                .label(name)
                // The button centers its content; an empty stretch behind it pushes it to the left.
                .child(div().flex_1())
                .selected(group == self.group)
                .on_click(cx.listener(move |page, _, window, cx| page.open(group, window, cx)))
        }).collect::<Vec<_>>();
        body.child(h_flex()
            .w_full()
            .items_start()
            .gap_5()
            .when(is_admin, |this| this.child(v_flex().w(px(180.)).flex_none().gap_1().children(groups)))
            .child(div().flex_1().min_w_0().child(page)))
    }
}
