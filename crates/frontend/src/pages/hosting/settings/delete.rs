//! Deleting a server. The hosting saves a final backup first.

use std::sync::Arc;

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, StyledExt, Disableable, WindowExt, button::ButtonVariants, input::InputState, v_flex};
use schema::hosting::{DeleteServerBody, HostingMethod};

use crate::component::controls::{Button, Input};
use crate::{
    component::section::panel,
    entity::{DataEntities, hosting::HostingView},
    icon::UnluckyIcon,
    labelled,
    pages::hosting::form_footer,
};

pub struct DeleteSettings {
    data: DataEntities,
    id: Arc<str>,
    _subscription: Subscription,
}

impl HostingView for DeleteSettings {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl DeleteSettings {
    pub fn new(data: &DataEntities, id: Arc<str>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&data.hosting, |_, _, cx| cx.notify());
        Self { data: data.clone(), id, _subscription }
    }

    fn ask_delete(&mut self, name: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = cx.new(|cx| InputState::new(window, cx));
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (page, wanted) = (page.clone(), name.clone());
            let matches = typed.read(cx).value().trim() == &*name;
            dialog.title(t::hosting::settings::delete_title(&name))
                .child(v_flex().gap_3()
                    .child(t::hosting::settings::delete_text())
                    .child(labelled(t::hosting::settings::delete_type(&name), Input::new(&typed))))
                .footer(form_footer(t::hosting::settings::delete(), matches, move |window, cx| {
                    window.close_dialog(cx);
                    let body = DeleteServerBody { confirm_name: wanted.clone() };
                    page.update(cx, |page, cx| page.change(HostingMethod::Delete, "", &body, window, cx, |_, _, _, _| {}));
                }))
        });
    }
}

impl Render for DeleteSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let server = self.data.hosting.read(cx).server(&self.id).cloned();
        let theme = cx.theme();
        let name: Arc<str> = server.as_ref().map(|server| server.name.clone()).unwrap_or_default();
        let busy = server.is_none_or(|server| server.job.is_some());
        panel(theme)
            .border_color(theme.danger.opacity(0.45))
            .child(div().font_medium().child(t::hosting::settings::delete()))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::delete_hint()))
            .child(Button::new("delete-server")
                .danger()
                .self_start()
                .icon(UnluckyIcon::Trash2)
                .label(t::hosting::settings::delete_button(&name))
                .disabled(busy)
                .on_click(cx.listener(move |page, _, window, cx| page.ask_delete(name.clone(), window, cx))))
    }
}
