use std::{collections::BTreeSet, path::Path, sync::Arc};

use bridge::{handle::BackendHandle, instance::InstanceID, message::MessageToBackend, modal_action::ModalAction, share::{SharePreview, ShareRequest, ShareSelection, ShareSource}};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Sizable, WindowExt, button::ButtonVariants, dialog::Dialog, h_flex, input::{InputState, TextareaState}, spinner::Spinner, v_flex,
};

use crate::component::controls::{Button, Checkbox, Input, Textarea};
use crate::{component::{error_alert::ErrorAlert, pack_contents::{describe_game, describe_reason, describe_source, hint, row}}, labelled, modals::generic, pages::syncing_page::format_size};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    /// Mods that everyone can download
    Content,
    /// Mods that would have to be copied into the pack
    Copies,
    Settings,
    LeftOut,
}

impl Section {
    fn id(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::Copies => "copies",
            Self::Settings => "settings",
            Self::LeftOut => "left-out",
        }
    }
}

enum State {
    Loading,
    Failed(SharedString),
    Ready(SharePreview),
}

/// One line that can be selected
struct Choice {
    path: Arc<str>,
    label: SharedString,
    details: SharedString,
}

struct ShareInstanceModal {
    instance_id: InstanceID,
    instance_name: SharedString,
    backend_handle: BackendHandle,
    /// Cancelled when the dialog is closed
    loading: ModalAction,
    state: State,
    selection: ShareSelection,
    expanded: BTreeSet<Section>,
    name_input: Entity<InputState>,
    version_input: Entity<InputState>,
    summary_input: Entity<TextareaState>,
}

impl Drop for ShareInstanceModal {
    fn drop(&mut self) {
        self.loading.request_cancel.cancel();
    }
}

impl ShareInstanceModal {
    fn new(instance_id: InstanceID, instance_name: SharedString, backend_handle: BackendHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let loading = ModalAction::default();
        let (channel, receiver) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::PreviewShare { id: instance_id, channel, modal_action: loading.clone() });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(preview)) => this.show(preview),
                    Ok(Err(error)) => this.state = State::Failed(error.into()),
                    Err(_) => this.state = State::Failed(t::share::no_answer().into()),
                }
                cx.notify();
            });
        }).detach();

        Self {
            name_input: cx.new(|cx| InputState::new(window, cx).default_value(instance_name.clone())),
            version_input: cx.new(|cx| InputState::new(window, cx).placeholder("1.0.0")),
            summary_input: cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 4)),
            instance_id,
            instance_name,
            backend_handle,
            loading,
            state: State::Loading,
            selection: ShareSelection::default(),
            expanded: BTreeSet::from([Section::Copies]),
        }
    }

    fn show(&mut self, preview: SharePreview) {
        // Copies and personal settings are only shared when the user chooses to
        self.selection.content = preview.content.iter().filter(|content| content.source != ShareSource::Unknown).map(|content| content.path.clone()).collect();
        self.selection.settings = preview.settings.iter().filter(|settings| !settings.personal).map(|settings| settings.path.clone()).collect();
        self.state = State::Ready(preview);
    }

    fn selected(&mut self, section: Section) -> Option<&mut BTreeSet<Arc<str>>> {
        match section {
            Section::Content => Some(&mut self.selection.content),
            Section::Copies => Some(&mut self.selection.bundled),
            Section::Settings => Some(&mut self.selection.settings),
            Section::LeftOut => None,
        }
    }

    fn render_toggle(&self, section: Section, cx: &mut Context<Self>) -> Button {
        let label = if self.expanded.contains(&section) { t::share::hide() } else { t::share::show() };
        Button::new(SharedString::from(format!("toggle-{}", section.id()))).ghost().small().label(label).on_click(cx.listener(move |this, _, _, cx| {
            if !this.expanded.remove(&section) {
                this.expanded.insert(section);
            }
            cx.notify();
        }))
    }

    fn render_choices(&self, section: Section, title: &str, note: Option<&'static str>, choices: Vec<Choice>, cx: &mut Context<Self>) -> Option<Div> {
        if choices.is_empty() {
            return None;
        }
        let selected = match section {
            Section::Content => &self.selection.content,
            Section::Copies => &self.selection.bundled,
            Section::Settings | Section::LeftOut => &self.selection.settings,
        };
        let count = choices.iter().filter(|choice| selected.contains(&choice.path)).count();
        let all = choices.iter().map(|choice| choice.path.clone()).collect::<Vec<_>>();

        let header = h_flex()
            .w_full()
            .justify_between()
            .child(Checkbox::new(section.id())
                .checked(count == choices.len())
                .label(format!("{title} ({count}/{})", choices.len()))
                .on_click(cx.listener(move |this, value: &bool, _, cx| {
                    if let Some(selected) = this.selected(section) {
                        if *value {
                            selected.extend(all.iter().cloned());
                        } else {
                            selected.clear();
                        }
                    }
                    cx.notify();
                })))
            .child(self.render_toggle(section, cx));

        let mut rows = v_flex().w_full().gap_1().pl_6();
        if self.expanded.contains(&section) {
            for choice in choices {
                let checked = selected.contains(&choice.path);
                let checkbox = Checkbox::new(SharedString::from(format!("{}-{}", section.id(), choice.path)))
                    .checked(checked)
                    .label(choice.label)
                    .on_click(cx.listener(move |this, value: &bool, _, cx| {
                        if let Some(selected) = this.selected(section) {
                            if *value {
                                selected.insert(choice.path.clone());
                            } else {
                                selected.remove(&choice.path);
                            }
                        }
                        cx.notify();
                    }));
                rows = rows.child(row(checkbox, choice.details, cx));
            }
        }

        Some(v_flex().w_full().gap_1().child(header).children(note.map(|note| hint(note, cx).pl_6())).child(rows))
    }

    fn render_left_out(&self, preview: &SharePreview, cx: &mut Context<Self>) -> Option<Div> {
        if preview.left_out.is_empty() {
            return None;
        }
        let header = h_flex()
            .w_full()
            .justify_between()
            .child(div().text_sm().child(format!("{} ({})", t::share::left_out::title(), preview.left_out.len())))
            .child(self.render_toggle(Section::LeftOut, cx));
        let mut rows = v_flex().w_full().gap_1().pl_6();
        if self.expanded.contains(&Section::LeftOut) {
            for file in &preview.left_out {
                rows = rows.child(row(SharedString::from(&file.path), describe_reason(file.reason), cx));
            }
        }
        Some(v_flex().w_full().gap_1().child(header).child(rows))
    }

    fn render_preview(&self, preview: &SharePreview, cx: &mut Context<Self>) -> Div {
        let choices = |unknown: bool| preview.content.iter().filter(|content| (content.source == ShareSource::Unknown) == unknown).map(|content| {
            let mut details = Vec::new();
            if !content.enabled {
                details.push(SharedString::from(t::share::disabled()));
            }
            if content.synced {
                details.push(t::share::synced().into());
            }
            if !unknown {
                details.push(describe_source(&content.source));
            }
            details.push(format_size(content.bytes).into());
            Choice { path: content.path.clone(), label: SharedString::from(&content.name), details: details.join(" · ").into() }
        }).collect::<Vec<_>>();
        let settings = preview.settings.iter().map(|settings| Choice {
            path: settings.path.clone(),
            label: match &*settings.path {
                "options.txt" => t::share::settings::options().into(),
                "servers.dat" => t::share::settings::servers().into(),
                path => SharedString::from(path.to_owned()),
            },
            details: format_size(settings.bytes).into(),
        }).collect();

        let copied = preview.content.iter().filter(|content| self.selection.bundled.contains(&content.path)).map(|content| content.bytes).sum::<u64>();
        let copied = copied + preview.settings.iter().filter(|settings| self.selection.settings.contains(&settings.path)).map(|settings| settings.bytes).sum::<u64>();

        v_flex()
            .w_full()
            .gap_3()
            .child(hint(describe_game(&preview.minecraft_version, preview.loader, preview.loader_version.as_ref().map(|version| version.as_str())), cx))
            .children(self.render_choices(Section::Content, t::share::content(), Some(t::share::content::hint()), choices(false), cx))
            .children(self.render_choices(Section::Copies, t::share::copies(), Some(t::share::copies::hint()), choices(true), cx))
            .children(self.render_choices(Section::Settings, t::share::settings(), Some(t::share::settings::hint()), settings, cx))
            .children(self.render_left_out(preview, cx))
            .child(hint(t::share::size(&format_size(copied)), cx))
    }

    fn request(&self, preview: &SharePreview, cx: &App) -> ShareRequest {
        let or_default = |text: SharedString, default: &str| -> Arc<str> {
            let text = text.trim();
            if text.is_empty() { default.into() } else { text.into() }
        };
        let summary = self.summary_input.read(cx).value();
        let summary = summary.trim();

        let mut selection = self.selection.clone();
        selection.missing = preview.content.iter()
            .filter(|content| content.source == ShareSource::Unknown && !selection.bundled.contains(&content.path))
            .map(|content| content.name.clone())
            .collect();
        ShareRequest {
            name: or_default(self.name_input.read(cx).value(), &self.instance_name),
            version: or_default(self.version_input.read(cx).value(), "1.0.0"),
            summary: (!summary.is_empty()).then(|| summary.into()),
            selection,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let State::Ready(preview) = &self.state else { return };
        let request = self.request(preview, cx);
        let id = self.instance_id;
        let backend_handle = self.backend_handle.clone();
        window.close_dialog(cx);

        // Not every character of a name can be in a file name
        let file_name = request.name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect::<String>();
        let user_dirs = directories::UserDirs::new();
        let directory = user_dirs.as_ref().and_then(directories::UserDirs::desktop_dir).unwrap_or(Path::new("."));
        let receiver = cx.prompt_for_new_path(directory, Some(&format!("{file_name}.mrpack")));
        let modal_action = ModalAction::default();
        generic::show_modal(window, cx, t::share::progress().into(), t::share::error().into(), modal_action.clone());

        cx.spawn(async move |_, _| {
            let Ok(Ok(Some(mut output))) = receiver.await else {
                modal_action.set_finished();
                return;
            };
            if output.extension().is_none_or(|extension| !extension.eq_ignore_ascii_case("mrpack")) {
                output.as_mut_os_string().push(".mrpack");
            }
            backend_handle.send(MessageToBackend::ShareInstance { id, request, output, modal_action });
        }).detach();
    }

    fn render(&mut self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let contents = match &self.state {
            State::Loading => h_flex().gap_2().child(Spinner::new()).child(t::share::loading()).into_any_element(),
            State::Failed(error) => ErrorAlert::new(t::share::error_loading().into(), error.clone()).into_any_element(),
            State::Ready(preview) => self.render_preview(preview, cx).into_any_element(),
        };
        let nothing_selected = self.selection.content.is_empty() && self.selection.bundled.is_empty() && self.selection.settings.is_empty();
        let can_save = matches!(self.state, State::Ready(_)) && !nothing_selected;

        let body = v_flex()
            .w_full()
            .gap_3()
            .child(h_flex()
                .w_full()
                .gap_3()
                .child(div().flex_1().child(labelled(t::instance::export::name(), Input::new(&self.name_input))))
                .child(div().w(px(140.)).child(labelled(t::instance::export::version(), Input::new(&self.version_input)))))
            .child(labelled(t::instance::export::summary(), Textarea::new(&self.summary_input)))
            .child(contents);

        dialog
            .w(px(760.))
            .title(t::share::title())
            .child(div().id("share-scroll").max_h(px(520.)).overflow_y_scroll().child(body))
            .footer(h_flex()
                .gap_2()
                .child(Button::new("cancel").label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("save")
                    .label(t::share::save())
                    .primary()
                    .disabled(!can_save)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))))
    }
}

pub fn open_share_instance(instance_id: InstanceID, instance_name: SharedString, backend_handle: BackendHandle, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| ShareInstanceModal::new(instance_id, instance_name, backend_handle, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| state.update(cx, |state, cx| state.render(dialog, cx)));
}
