use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Disableable, WindowExt, button::ButtonVariants, dialog::Dialog, h_flex, input::{InputEvent, InputState}, v_flex};

use crate::component::controls::{Button, Input};
use crate::{bedrock::{Server, parse_address}, interface_config::InterfaceConfig};

type OnAdded = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

struct AddBedrockServer {
    name: Entity<InputState>,
    address: Entity<InputState>,
    on_added: OnAdded,
    _subscription: Subscription,
}

impl AddBedrockServer {
    fn server(&self, cx: &App) -> Option<Server> {
        let (address, port) = parse_address(&self.address.read(cx).value())?;
        Some(Server { name: self.name.read(cx).value().trim().to_string(), address, port })
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let valid = self.server(cx).is_some();
        let invalid = !valid && !self.address.read(cx).value().is_empty();
        let theme = cx.theme();
        dialog
            .title(t::bedrock::add_server())
            .child(v_flex().gap_3()
                .child(crate::labelled(t::instance::name(), Input::new(&self.name)))
                .child(crate::labelled(t::bedrock::server_address(),
                    Input::new(&self.address).when(invalid, |this| this.border_color(theme.danger))))
                .when(invalid, |this| this.child(div().text_xs().text_color(theme.danger).child(t::bedrock::server_address_invalid()))))
            .footer(h_flex().gap_2().w_full()
                .child(Button::new("cancel").flex_1().label(t::common::cancel())
                    .on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("add").primary().flex_1().label(t::bedrock::add_server()).disabled(!valid)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let Some(server) = this.server(cx) else { return };
                        let servers = &mut InterfaceConfig::get_mut(cx).bedrock_servers;
                        // Adding an address again renames it.
                        servers.retain(|known| !known.same_address(&server));
                        servers.insert(0, server);
                        window.close_dialog(cx);
                        (this.on_added.clone())(window, cx);
                    }))))
    }
}

pub fn open(on_added: impl Fn(&mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("play.example.net:19132"));
        let _subscription = cx.subscribe(&address, |_, _, _: &InputEvent, cx| cx.notify());
        AddBedrockServer { name, address, on_added: std::rc::Rc::new(on_added), _subscription }
    });
    window.open_dialog(cx, move |dialog, _, cx| state.update(cx, |state, cx| state.render(dialog, cx)));
}
