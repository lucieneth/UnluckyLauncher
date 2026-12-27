//! The form that signs the launcher in to a hosting

use std::sync::Arc;

use bridge::{handle::BackendHandle, message::{MessageToBackend, SecretText}};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Icon, input::{InputEvent, InputState}, spinner::Spinner, v_flex};
use schema::hosting::HostingError;

use crate::component::controls::Input;
use crate::{component::section::{lavender_button, panel}, icon::UnluckyIcon, interface_config::HEADING_FONT, pages::hosting::{Tone, notice}};

pub struct SignIn {
    backend: BackendHandle,
    address: Entity<InputState>,
    name: Entity<InputState>,
    password: Entity<InputState>,
    connecting: bool,
    error: Option<Arc<str>>,
    _subscriptions: Vec<Subscription>,
}

impl SignIn {
    pub fn new(address: Option<Arc<str>>, name: Option<Arc<str>>, backend: BackendHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("192.168.1.10").default_value(address.as_deref().unwrap_or_default().to_string()));
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name.as_deref().unwrap_or_default().to_string()));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let _subscriptions = [&address, &name, &password].map(|input| cx.subscribe_in(input, window, |form, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => form.connect(window, cx),
                InputEvent::Change => form.error = None,
                _ => {},
            }
            cx.notify();
        })).into();
        Self { backend, address, name, password, connecting: false, error: None, _subscriptions }
    }

    fn is_filled(&self, cx: &App) -> bool {
        !self.address.read(cx).value().trim().is_empty()
            && !self.name.read(cx).value().trim().is_empty()
            && !self.password.read(cx).value().is_empty()
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting || !self.is_filled(cx) {
            return;
        }
        self.connecting = true;
        self.error = None;
        let (channel, receive) = tokio::sync::oneshot::channel();
        self.backend.send(MessageToBackend::HostingSignIn {
            address: self.address.read(cx).value().trim().into(),
            name: self.name.read(cx).value().trim().into(),
            password: SecretText::new(self.password.read(cx).value().to_string()),
            channel,
        });
        cx.spawn_in(window, async move |form, cx| {
            let answer = receive.await.unwrap_or_else(|_| Err(HostingError::new(HostingError::NETWORK, t::hosting::sign_in::failed())));
            _ = form.update_in(cx, |form, window, cx| {
                form.connecting = false;
                match answer {
                    Ok(()) => form.password.update(cx, |password, cx| password.set_value("", window, cx)),
                    Err(error) => form.error = Some(crate::entity::hosting::translated(error).message),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}

impl Render for SignIn {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.is_filled(cx) && !self.connecting;
        let theme = cx.theme();
        let button = lavender_button("hosting-connect", enabled, cx.listener(|form, _, window, cx| form.connect(window, cx)))
            .h(px(44.)).w_full().gap_2().rounded(theme.radius).font_weight(FontWeight::BOLD)
            .aria_label(t::hosting::sign_in::connect())
            .map(|button| if self.connecting {
                button.child(Spinner::new()).child(t::hosting::sign_in::connecting())
            } else {
                button.child(t::hosting::sign_in::connect())
            });
        v_flex().size_full().items_center().justify_center().p_8()
            .child(panel(theme).max_w(px(440.)).p_8().gap_5()
                .child(v_flex().gap_2()
                    .child(Icon::new(UnluckyIcon::Server).size_8().text_color(theme.primary))
                    .child(div().font_family(HEADING_FONT).font_weight(FontWeight::BOLD).text_size(rems(1.6)).line_height(rems(2.)).child(t::hosting::sign_in::title()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::sign_in::hint())))
                .children(self.error.clone().map(|error| notice(Tone::Bad, SharedString::new(error), theme)))
                .child(crate::labelled(t::hosting::sign_in::address(), Input::new(&self.address).disabled(self.connecting)))
                .child(crate::labelled(t::hosting::sign_in::name(), Input::new(&self.name).disabled(self.connecting)))
                .child(crate::labelled(t::hosting::sign_in::password(), Input::new(&self.password).mask_toggle().disabled(self.connecting)))
                .child(button)
                .child(div().text_xs().text_color(theme.muted_foreground).child(t::hosting::sign_in::note())))
    }
}
