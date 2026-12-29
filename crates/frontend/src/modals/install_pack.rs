use std::path::PathBuf;

use bridge::{handle::BackendHandle, message::MessageToBackend, modal_action::ModalAction, share::{PackPreview, ShareSource}};
use gpui::{prelude::*, *};
use gpui_component::{Disableable, WindowExt, button::ButtonVariants, dialog::Dialog, h_flex, spinner::Spinner, v_flex};

use crate::component::controls::Button;
use crate::{component::{error_alert::ErrorAlert, pack_contents::{describe_game, describe_source, hint, row}}, modals::generic, pages::syncing_page::format_size};

enum State {
    Loading,
    Failed(SharedString),
    Ready(PackPreview),
}

/// Shows what is in a pack file before it's installed
struct InstallPackModal {
    file: PathBuf,
    backend_handle: BackendHandle,
    state: State,
}

fn heading(title: &str, count: usize) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(format!("{title} ({count})"))
}

fn group(title: &str, note: Option<&'static str>, rows: Vec<Div>, cx: &App) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(v_flex().w_full().gap_1().child(heading(title, rows.len())).children(note.map(|note| hint(note, cx))).children(rows))
}

impl InstallPackModal {
    fn new(file: PathBuf, backend_handle: BackendHandle, cx: &mut Context<Self>) -> Self {
        let (channel, receiver) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::PreviewPack { file: file.clone(), channel });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(Ok(preview)) => State::Ready(preview),
                    Ok(Err(error)) => State::Failed(error.into()),
                    Err(_) => State::Failed(t::share::no_answer().into()),
                };
                cx.notify();
            });
        }).detach();
        Self { file, backend_handle, state: State::Loading }
    }

    fn render_preview(pack: &PackPreview, cx: &App) -> Div {
        // Nobody but the sharer has checked these, so they come first
        let is_unchecked = |source: &ShareSource| matches!(source, ShareSource::Bundled | ShareSource::Website(_) | ShareSource::Unknown);
        let content = |unchecked: bool| pack.content.iter().filter(|content| is_unchecked(&content.source) == unchecked).map(|content| {
            let mut details = Vec::new();
            if !content.enabled {
                details.push(SharedString::from(t::share::disabled()));
            }
            details.push(describe_source(&content.source));
            if content.bytes > 0 {
                details.push(format_size(content.bytes).into());
            }
            row(SharedString::from(&content.name), details.join(" · "), cx)
        }).collect::<Vec<_>>();
        let settings = pack.settings.iter().map(|settings| row(SharedString::from(&settings.path), format_size(settings.bytes), cx)).collect();
        let missing = pack.missing.iter().map(|name| row(SharedString::from(name), "", cx)).collect();
        let kept = pack.kept.iter().map(|path| row(SharedString::from(path), "", cx)).collect();

        let name = pack.name.as_ref().map_or_else(|| t::share::install::unnamed().into(), SharedString::from);
        let mut details = describe_game(&pack.minecraft_version, pack.loader, pack.loader_version.as_deref()).to_string();
        if !pack.version.is_empty() {
            details = format!("{} · {details}", pack.version);
        }

        v_flex()
            .w_full()
            .gap_4()
            .child(v_flex().child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(name)).child(hint(details, cx))
                .children(pack.github.as_ref().map(|repo| hint(t::github::updates_from(repo.as_str()), cx))))
            .children(group(t::share::install::unchecked(), Some(t::share::install::unchecked::hint()), content(true), cx))
            .children(group(t::share::install::missing(), Some(t::share::install::missing::hint()), missing, cx))
            .children(group(t::share::content(), None, content(false), cx))
            .when(pack.unnamed_content > 0, |this| this.child(hint(t::share::install::unnamed_content(pack.unnamed_content), cx)))
            .children(group(t::share::settings(), None, settings, cx))
            .children(group(t::share::install::kept(), Some(t::share::install::kept::hint()), kept, cx))
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        let modal_action = ModalAction::default();
        self.backend_handle.send(MessageToBackend::CreateInstanceFromFile { file: self.file.clone(), modal_action: modal_action.clone() });
        generic::show_notification(window, cx, t::instance::content::install::error().into(), modal_action);
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let body = match &self.state {
            State::Loading => h_flex().gap_2().child(Spinner::new()).child(t::share::install::loading()).into_any_element(),
            State::Failed(error) => ErrorAlert::new(t::share::install::error().into(), error.clone()).into_any_element(),
            State::Ready(pack) => Self::render_preview(pack, cx).into_any_element(),
        };
        dialog
            .w(px(680.))
            .title(t::share::install::title())
            .child(div().id("pack-scroll").max_h(px(520.)).overflow_y_scroll().child(body))
            .footer(h_flex()
                .gap_2()
                .child(Button::new("cancel").label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("install")
                    .label(t::share::install::action())
                    .primary()
                    .disabled(!matches!(self.state, State::Ready(_)))
                    .on_click(cx.listener(|this, _, window, cx| this.install(window, cx)))))
    }
}

pub fn open_install_pack(file: PathBuf, backend_handle: BackendHandle, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| InstallPackModal::new(file, backend_handle, cx));
    window.open_dialog(cx, move |dialog, _, cx| state.update(cx, |state, cx| state.render(dialog, cx)));
}
