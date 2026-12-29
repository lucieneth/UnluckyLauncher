use bridge::{handle::BackendHandle, message::MessageToBackend, modal_action::ModalAction};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Disableable, WindowExt, button::ButtonVariants, dialog::Dialog, h_flex, input::{InputEvent, InputState}, spinner::Spinner, v_flex};
use schema::github::GithubRepo;

use crate::component::controls::{Button, Input};
use crate::{component::{error_alert::ErrorAlert, pack_contents::hint}, labelled, modals::install_pack::open_install_pack};

enum State {
    Idle,
    Loading(ModalAction),
    Failed(SharedString),
}

/// Asks for a repository and downloads the modpack in it, which is then installed like a pack file
struct AddGithubPackModal {
    backend_handle: BackendHandle,
    repo_input: Entity<InputState>,
    state: State,
    _subscription: Subscription,
}

impl Drop for AddGithubPackModal {
    fn drop(&mut self) {
        if let State::Loading(modal_action) = &self.state {
            modal_action.request_cancel.cancel();
        }
    }
}

impl AddGithubPackModal {
    fn new(backend_handle: BackendHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let repo_input = cx.new(|cx| InputState::new(window, cx).placeholder(t::github::repo::placeholder()));
        let _subscription = cx.subscribe_in(&repo_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.download(window, cx);
            }
            cx.notify();
        });
        repo_input.update(cx, |input, cx| input.focus(window, cx));
        Self { backend_handle, repo_input, state: State::Idle, _subscription }
    }

    fn download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(repo) = GithubRepo::parse(&self.repo_input.read(cx).value()) else { return };
        if matches!(self.state, State::Loading(_)) {
            return;
        }
        let modal_action = ModalAction::default();
        let (channel, receiver) = tokio::sync::oneshot::channel();
        self.backend_handle.send(MessageToBackend::DownloadGithubPack { repo, channel, modal_action: modal_action.clone() });
        self.state = State::Loading(modal_action);
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.state = match result {
                    Ok(Ok(file)) => {
                        window.close_dialog(cx);
                        open_install_pack(file, this.backend_handle.clone(), window, cx);
                        State::Idle
                    },
                    Ok(Err(error)) => State::Failed(error.into()),
                    Err(_) => State::Failed(t::share::no_answer().into()),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let repo = self.repo_input.read(cx).value();
        let is_valid = GithubRepo::parse(&repo).is_ok();
        let is_loading = matches!(self.state, State::Loading(_));
        let body = v_flex()
            .w_full()
            .gap_3()
            .child(labelled(t::github::repo(), Input::new(&self.repo_input).disabled(is_loading)))
            .when(!is_valid && !repo.trim().is_empty(), |this| this.child(div().text_sm().text_color(cx.theme().danger).child(t::github::repo::invalid())))
            .child(hint(t::github::add::hint(), cx))
            .children(match &self.state {
                State::Idle => None,
                State::Loading(_) => Some(h_flex().gap_2().child(Spinner::new()).child(t::github::add::loading()).into_any_element()),
                State::Failed(error) => Some(ErrorAlert::new(t::github::add::error().into(), error.clone()).into_any_element()),
            });
        dialog
            .w(px(560.))
            .title(t::github::add::title())
            .child(body)
            .footer(h_flex()
                .gap_2()
                .child(Button::new("cancel").label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("continue")
                    .label(t::github::add::action())
                    .primary()
                    .disabled(!is_valid || is_loading)
                    .on_click(cx.listener(|this, _, window, cx| this.download(window, cx)))))
    }
}

pub fn open_add_github_pack(backend_handle: BackendHandle, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| AddGithubPackModal::new(backend_handle, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| state.update(cx, |state, cx| state.render(dialog, cx)));
}
