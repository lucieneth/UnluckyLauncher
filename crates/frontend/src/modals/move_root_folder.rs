use std::path::PathBuf;

use bridge::{handle::BackendHandle, message::MessageToBackend, root_move::{RootMoveError, RootMovePlan}};
use gpui::{prelude::*, *};
use gpui_component::{Disableable, WindowExt, button::ButtonVariants, dialog::Dialog, h_flex, spinner::Spinner, v_flex};

use crate::component::controls::Button;
use crate::{component::{error_alert::ErrorAlert, pack_contents::hint}, labelled, pages::syncing_page::format_size, root_move::describe_error};

enum State {
    Checking,
    Failed(SharedString),
    Ready(RootMovePlan),
    /// The launcher is about to close
    Requested(RootMovePlan),
}

struct MoveRootFolderModal {
    backend_handle: BackendHandle,
    state: State,
}

impl MoveRootFolderModal {
    fn new(path: PathBuf, backend_handle: BackendHandle, cx: &mut Context<Self>) -> Self {
        let (channel, receiver) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::PrepareRootMove { path, channel });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(Ok(plan)) => State::Ready(plan),
                    Ok(Err(error)) => State::Failed(describe_error(&error)),
                    Err(error) => State::Failed(describe_error(&RootMoveError::Other(error.to_string()))),
                };
                cx.notify();
            });
        }).detach();

        Self { backend_handle, state: State::Checking }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let State::Ready(plan) = &self.state else {
            return;
        };
        let plan = plan.clone();
        self.state = State::Requested(plan.clone());
        cx.notify();

        let (channel, receiver) = tokio::sync::oneshot::channel();
        self.backend_handle.send(MessageToBackend::RequestRootMove { plan, channel });
        // The move is written down once this succeeds, so the launcher closes even if the dialog is gone
        cx.spawn(async move |this, cx| {
            let error = match receiver.await {
                Ok(Ok(())) => {
                    cx.update(crate::close_all_windows);
                    return;
                },
                Ok(Err(error)) => error,
                Err(error) => RootMoveError::Other(error.to_string()),
            };
            _ = this.update(cx, |this, cx| {
                this.state = State::Failed(describe_error(&error));
                cx.notify();
            });
        }).detach();
    }

    fn render(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let body = match &self.state {
            State::Checking => h_flex().gap_2().child(Spinner::new()).child(t::root_move::checking()).into_any_element(),
            State::Failed(error) => ErrorAlert::new(t::root_move::failed().into(), error.clone()).into_any_element(),
            State::Ready(plan) | State::Requested(plan) => v_flex()
                .gap_3()
                .child(labelled(t::root_move::from(), div().text_sm().child(SharedString::new(plan.from.to_string_lossy()))))
                .child(labelled(t::root_move::to(), div().text_sm().child(SharedString::new(plan.to.to_string_lossy()))))
                .children(plan.copy_bytes.map(|bytes| hint(t::root_move::copy_note(&format_size(bytes)), cx)))
                .child(hint(t::root_move::restart_note(), cx))
                .into_any_element(),
        };
        let requested = matches!(self.state, State::Requested(_));

        dialog
            .w(px(560.))
            .title(t::root_move::title())
            .overlay_closable(!requested)
            .child(body)
            .footer(h_flex()
                .gap_2()
                .child(Button::new("cancel").label(t::common::cancel()).disabled(requested).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("move")
                    .label(t::root_move::confirm())
                    .primary()
                    .loading(requested)
                    .disabled(!matches!(self.state, State::Ready(_)))
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx)))))
    }
}

pub fn open(path: PathBuf, backend_handle: BackendHandle, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| MoveRootFolderModal::new(path, backend_handle, cx));
    window.open_dialog(cx, move |dialog, _, cx| state.update(cx, |state, cx| state.render(dialog, cx)));
}
