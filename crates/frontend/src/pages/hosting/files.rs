//! The files of a server: a browser with an editor for text files.

use std::{ops::Range, path::{Path, PathBuf}, sync::Arc};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, Sizable, WindowExt, button::ButtonVariants, h_flex,
    input::{Editor, EditorState, InputEvent, InputState}, notification::NotificationType, scroll::ScrollableElement,
    spinner::Spinner, v_flex,
};
use rustc_hash::FxHashSet;
use schema::hosting::{
    FileContent, FileEntry, FileKind, FileList, HostingError, HostingMethod, MoveFilesBody, NewFileBody, RenameFileBody, SaveFileBody,
    SavedFile, ServerState, UnpackFileBody, ZipFilesBody,
};
use serde::Serialize;

use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox, Input, Radio, Switch};
use crate::{
    component::{empty_state::EmptyState, error_alert::ErrorAlert, fluid_menu::{Align, FluidPopover, MenuRow, Placement, menu_rows}},
    entity::{DataEntities, hosting::{self, FileDraft, HostingNews, HostingView, encode, json, show_error}},
    icon::UnluckyIcon,
    labelled,
    notifications::notify,
    pages::hosting::{Tone, confirm, form_footer, format_size, format_time, notice, save_as, shared},
};

const ROW_HEIGHT: f32 = 46.;
const MAX_NAME: usize = 200;

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") }
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The name without the ending of an archive, or None when it isn't one
fn archive_stem(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    [".zip", ".tar.gz", ".tgz"].iter().find(|ending| lower.ends_with(*ending)).map(|ending| &name[..name.len() - ending.len()])
}

/// The part of a file name before its ending
fn stem_range(name: &str) -> Range<usize> {
    match name.rfind('.') {
        Some(dot) if dot > 0 => 0..dot,
        _ => 0..name.len(),
    }
}

/// Every folder on the way to a path, with the name to show
fn crumbs(path: &str) -> Vec<(String, String)> {
    let mut all = Vec::new();
    let mut to = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        to = join(&to, part);
        all.push((to.clone(), part.to_string()));
    }
    all
}

fn crumb_row(prefix: &'static str, root: &str, path: &str, cx: &App, open: impl Fn(String, &mut Window, &mut App) + Clone + 'static) -> Div {
    let theme = cx.theme();
    let crumb = |index: usize, to: String, label: String, last: bool| {
        let open = open.clone();
        div().id((prefix, index)).px_1p5().py_0p5().rounded(theme.radius).font_weight(FontWeight::SEMIBOLD).max_w(px(260.)).truncate()
            .when(!last, |this| this.text_color(theme.muted_foreground))
            .hover(|this| this.bg(theme.accent).text_color(theme.accent_foreground)).cursor_pointer()
            .child(label)
            .on_press(move |_, window, cx| open(to.clone(), window, cx))
    };
    let parts = crumbs(path);
    let count = parts.len();
    h_flex().flex_wrap().gap_0p5().min_w_0()
        .child(crumb(0, String::new(), root.to_string(), count == 0))
        .children(parts.into_iter().enumerate().flat_map(|(index, (to, label))| [
            Icon::new(UnluckyIcon::ChevronRight).small().text_color(theme.muted_foreground).into_any_element(),
            crumb(index + 1, to, label, index + 1 == count).into_any_element(),
        ]))
}

/// "notes.txt" or "3 items"
fn listed(paths: &[Arc<str>]) -> String {
    match paths {
        [only] => name_of(only).to_string(),
        many => t::hosting::files::items(many.len()),
    }
}

struct OpenFile {
    path: Arc<str>,
    version: Arc<str>,
    saved: SharedString,
    editor: Entity<EditorState>,
    is_changed: bool,
    just_saved: bool,
    /// Somebody else changed the file in the meantime
    conflict: bool,
    saving: bool,
    _subscription: Subscription,
}

pub struct FilesTab {
    data: DataEntities,
    id: Arc<str>,
    folder: Arc<str>,
    entries: Option<Vec<FileEntry>>,
    problem: Option<SharedString>,
    /// Only the answer to the newest question counts
    asked: usize,
    marked: FxHashSet<Arc<str>>,
    filter: Entity<InputState>,
    uploading: Option<SharedString>,
    opening: Option<Arc<str>>,
    open: Option<OpenFile>,
    wrap: bool,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 4],
}

impl HostingView for FilesTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl FilesTab {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t::hosting::files::find()));
        let _subscriptions = [
            cx.observe(&data.hosting, |_, _, cx| cx.notify()),
            cx.subscribe_in(&data.hosting, window, |page, _, news, window, cx| {
                if let HostingNews::JobEnded(job) = news && job.server_id.as_ref() == Some(&page.id) {
                    page.load(window, cx);
                }
            }),
            cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify()),
            // Another tab or page was opened over a file that isn't saved. It is offered again on return.
            cx.on_release(|page, cx| page.keep_draft(cx)),
        ];
        let mut page = Self {
            data: data.clone(), id, folder: "".into(), entries: None, problem: None, asked: 0, marked: FxHashSet::default(), filter,
            uploading: None, opening: None, open: None, wrap: false, scroll: UniformListScrollHandle::new(), _subscriptions,
        };
        let draft = data.hosting.update(cx, |hosting, _| hosting.drafts.remove(&page.id));
        if let Some(draft) = draft {
            page.folder = folder_of(&draft.path).into();
            page.show_file(draft.path, draft.version, draft.saved, draft.text, window, cx);
        }
        page.load(window, cx);
        page
    }

    fn keep_draft(&mut self, cx: &mut App) {
        let Some(open) = self.open.take().filter(|open| open.is_changed) else { return };
        let draft = FileDraft { path: open.path, version: open.version, saved: open.saved, text: open.editor.read(cx).value() };
        let id = self.id.clone();
        self.data.hosting.update(cx, |hosting, _| hosting.drafts.insert(id, draft));
    }

    fn load(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        self.get::<FileList>(&format!("/files?path={}", encode(&self.folder)), window, cx, move |page, files, _, _| {
            if page.asked != asked {
                return;
            }
            match files {
                Ok(files) => {
                    let here: FxHashSet<Arc<str>> = files.entries.iter().map(|entry| join(&page.folder, &entry.name).into()).collect();
                    page.marked.retain(|path| here.contains(path));
                    page.entries = Some(files.entries);
                    page.problem = None;
                },
                Err(error) => page.problem = Some(shared(&error.message)),
            }
        });
    }

    fn go(&mut self, folder: impl Into<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) {
        self.folder = folder.into();
        self.entries = None;
        self.problem = None;
        self.marked.clear();
        self.filter.update(cx, |filter, cx| filter.set_value("", window, cx));
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.load(window, cx);
        cx.notify();
    }

    fn is_busy(&self, cx: &App) -> bool {
        self.uploading.is_some() || self.data.hosting.read(cx).server(&self.id).is_some_and(|server| server.job.is_some())
    }

    fn post<T: Serialize>(&mut self, action: &str, body: &T, window: &mut Window, cx: &mut Context<Self>) {
        self.change(HostingMethod::Post, &format!("/files/{action}"), body, window, cx, |page, ok, window, cx| {
            if ok {
                page.marked.clear();
            }
            page.load(window, cx);
        });
    }

    fn visible(&self, cx: &App) -> Vec<FileEntry> {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        self.entries.iter().flatten().filter(|entry| entry.name.to_lowercase().contains(&query)).cloned().collect()
    }

    // Dialogs

    /// Asks for one name. The part before the ending is selected, so it can be typed over at once.
    fn ask_name(
        &mut self, title: String, action: &'static str, initial: &str, hint: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>,
        run: impl Fn(&mut Self, Arc<str>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial.to_string()));
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_selected_range(stem_range(initial), cx);
        });
        let page = cx.entity();
        let old = initial.to_string();
        let finish = std::rc::Rc::new(move |name: SharedString, window: &mut Window, cx: &mut App| {
            let name = name.trim();
            if name.is_empty() || name.chars().count() > MAX_NAME {
                return;
            }
            window.close_dialog(cx);
            page.update(cx, |page, cx| run(page, name.into(), window, cx));
        });
        let is_rename = action == t::hosting::files::rename();
        window.open_dialog(cx, move |dialog, _, cx| {
            let name = input.read(cx).value();
            let enabled = !name.trim().is_empty() && !(is_rename && name.as_ref() == old);
            let finish = finish.clone();
            let (typed, on_enter) = (input.clone(), finish.clone());
            dialog.title(title.clone())
                .child(v_flex().gap_2()
                    // The launcher binds Enter to `Confirm` globally, so the field never sees the key.
                    .on_action(move |_: &crate::Confirm, window, cx| if enabled {
                        on_enter(typed.read(cx).value(), window, cx);
                    })
                    .child(labelled(t::instance::name(), Input::new(&input)))
                    .children(hint.map(|hint| div().text_sm().text_color(cx.theme().muted_foreground).child(hint))))
                .footer(form_footer(action, enabled, move |window, cx| finish(name.clone(), window, cx)))
        });
    }

    fn ask_new(&mut self, kind: FileKind, window: &mut Window, cx: &mut Context<Self>) {
        let is_file = kind == FileKind::File;
        let (title, hint) = if is_file {
            (t::hosting::files::new_file(), Some(t::hosting::files::new_file_hint()))
        } else {
            (t::hosting::files::new_folder(), None)
        };
        self.ask_name(title.to_string(), t::hosting::files::create(), "", hint, window, cx, move |page, name, window, cx| {
            let folder = page.folder.clone();
            let path = join(&folder, &name);
            let body = NewFileBody { path: folder, name, kind };
            page.change(HostingMethod::Post, "/files/new", &body, window, cx, move |page, ok, window, cx| {
                if !ok {
                    return;
                }
                if is_file {
                    page.open_file(path.into(), window, cx);
                    page.load(window, cx);
                } else {
                    page.go(path, window, cx);
                }
            });
        });
    }

    fn ask_rename(&mut self, path: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let old = name_of(&path).to_string();
        self.ask_name(t::hosting::files::rename_title(&old), t::hosting::files::rename(), &old, None, window, cx, move |page, name, window, cx| {
            page.post("rename", &RenameFileBody { path: path.clone(), name }, window, cx);
        });
    }

    fn ask_zip(&mut self, paths: Vec<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) {
        let base = match paths.as_slice() {
            [only] => name_of(only),
            _ if self.folder.is_empty() => &self.id,
            _ => name_of(&self.folder),
        };
        let (title, initial) = (t::hosting::files::zip_title(&listed(&paths)), format!("{base}.zip"));
        self.ask_name(title, t::hosting::files::pack(), &initial, Some(t::hosting::files::zip_hint()), window, cx, move |page, name, window, cx| {
            let folder = page.folder.clone();
            page.post("zip", &ZipFilesBody { paths: paths.clone(), folder, name }, window, cx);
        });
    }

    fn ask_folder(&mut self, paths: Vec<Arc<str>>, is_move: bool, window: &mut Window, cx: &mut Context<Self>) {
        let title = if is_move { t::hosting::files::move_title(&listed(&paths)) } else { t::hosting::files::copy_title(&listed(&paths)) };
        let from = self.folder.clone();
        let picker = cx.new(|cx| {
            let mut picker = FolderPicker {
                backend: self.backend(), id: self.id.clone(), folder: from.clone(), hidden: paths.clone(), folders: None, problem: None, asked: 0,
            };
            picker.go(from.clone(), window, cx);
            picker
        });
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let state = picker.read(cx);
            let to = state.folder.clone();
            let enabled = state.folders.is_some() && !(is_move && to == from);
            let (page, paths) = (page.clone(), paths.clone());
            dialog.title(title.clone())
                .child(picker.clone())
                .footer(form_footer(if is_move { t::hosting::files::move_here() } else { t::hosting::files::copy_here() }, enabled, move |window, cx| {
                    window.close_dialog(cx);
                    let body = MoveFilesBody { paths: paths.clone(), to: to.clone() };
                    page.update(cx, |page, cx| page.post(if is_move { "move" } else { "copy" }, &body, window, cx));
                }))
        });
    }

    fn ask_unpack(&mut self, path: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let name = name_of(&path).to_string();
        let stem = archive_stem(&name).unwrap_or(&name).to_string();
        let form = cx.new(|cx| {
            let name = cx.new(|cx| InputState::new(window, cx).default_value(stem));
            let _subscription = cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify());
            UnpackForm { here: false, overwrite: false, name, _subscription }
        });
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let state = form.read(cx);
            let folder = state.name.read(cx).value().trim().to_string();
            let body = UnpackFileBody {
                path: path.clone(), folder: (!state.here).then(|| folder.as_str().into()), overwrite: state.here && state.overwrite,
            };
            let page = page.clone();
            dialog.title(t::hosting::files::unpack_title(&name))
                .child(form.clone())
                .footer(form_footer(t::hosting::files::unpack(), state.here || !folder.is_empty(), move |window, cx| {
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| page.post("unpack", &body, window, cx));
                }))
        });
    }

    fn ask_delete(&mut self, paths: Vec<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) {
        let mut text = t::hosting::files::delete_text().to_string();
        if paths.len() > 1 {
            let names = paths.iter().take(12).map(|path| name_of(path)).collect::<Vec<_>>().join(", ");
            text = format!("{names}{}\n\n{text}", if paths.len() > 12 { "…" } else { "" });
        }
        let page = cx.entity();
        confirm(t::hosting::mods::delete_title(&listed(&paths)), text, t::instance::content::delete(), true, window, cx, move |window, cx| {
            page.update(cx, |page, cx| page.delete(paths.clone(), window, cx));
        });
    }

    fn delete(&mut self, paths: Vec<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) {
        let (backend, id) = (self.backend(), self.id.clone());
        cx.spawn_in(window, async move |page, cx| {
            let mut problem = None;
            for path in &paths {
                let path = format!("/servers/{id}/files?path={}", encode(path));
                if let Err(error) = hosting::call::<serde::de::IgnoredAny>(backend.clone(), HostingMethod::Delete, path, None).await {
                    problem = Some(error);
                    break;
                }
            }
            _ = page.update_in(cx, |page, window, cx| {
                if let Some(problem) = problem {
                    show_error(&problem, window, cx);
                }
                page.load(window, cx);
            });
        }).detach();
    }

    // Uploading and downloading

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: true, prompt: Some(t::hosting::mods::upload().into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            _ = page.update_in(cx, |page, window, cx| page.upload(page.folder.clone(), paths, false, window, cx));
        }).detach();
    }

    fn upload(&mut self, folder: Arc<str>, paths: Vec<PathBuf>, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy(cx) {
            notify(window, NotificationType::Error, t::hosting::files::busy(), cx);
            return;
        }
        let (files, others): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| path.is_file());
        if !others.is_empty() {
            notify(window, NotificationType::Error, t::hosting::files::no_folders(), cx);
        }
        if files.is_empty() {
            return;
        }
        let (backend, id) = (self.backend(), self.id.clone());
        self.uploading = Some(SharedString::default());
        cx.notify();
        cx.spawn_in(window, async move |page, cx| {
            let (mut taken, mut sent, mut problem) = (Vec::new(), 0, None);
            for path in files {
                let name = local_name(&path);
                let shown = SharedString::from(name.clone());
                _ = page.update(cx, |page, cx| {
                    page.uploading = Some(shown);
                    cx.notify();
                });
                let target = format!("/servers/{id}/files/upload?path={}&name={}&overwrite={overwrite}", encode(&folder), encode(&name));
                match hosting::upload(backend.clone(), HostingMethod::Post, target, path.clone()).await {
                    Ok(()) => sent += 1,
                    Err(error) if error.is("file-exists") => taken.push(path),
                    Err(error) => {
                        problem = Some(error);
                        break;
                    },
                }
            }
            _ = page.update_in(cx, |page, window, cx| {
                page.uploading = None;
                if let Some(problem) = problem {
                    show_error(&problem, window, cx);
                }
                if sent > 0 {
                    notify(window, NotificationType::Success, t::hosting::mods::uploaded(sent), cx);
                }
                if !taken.is_empty() {
                    let names = taken.iter().map(|path| local_name(path)).collect::<Vec<_>>().join(", ");
                    let text = format!("{}\n\n{}", t::hosting::mods::replace_text(&names), t::hosting::files::replace_lost());
                    let page = cx.entity();
                    confirm(t::hosting::mods::replace_title(), text, t::hosting::mods::replace(), true, window, cx, move |window, cx| {
                        page.update(cx, |page, cx| page.upload(folder.clone(), taken.clone(), true, window, cx));
                    });
                }
                page.load(window, cx);
                cx.notify();
            });
        }).detach();
    }

    fn download(&self, path: &str, kind: FileKind, window: &mut Window, cx: &mut App) {
        let (action, name) = match kind {
            FileKind::Folder => ("download-zip", format!("{}.zip", name_of(path))),
            _ => ("download", name_of(path).to_string()),
        };
        save_as(self.backend(), format!("/servers/{}/files/{action}?path={}", self.id, encode(path)), &name, window, cx);
    }

    // The editor

    fn open_file(&mut self, path: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening.is_some() {
            return;
        }
        self.opening = Some(path.clone());
        cx.notify();
        self.get::<FileContent>(&format!("/files/text?path={}", encode(&path)), window, cx, move |page, file, window, cx| {
            page.opening = None;
            match file {
                Ok(file) => {
                    let text = shared(&file.content);
                    page.show_file(path, file.version, text.clone(), text, window, cx);
                },
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    fn show_file(&mut self, path: Arc<str>, version: Arc<str>, saved: SharedString, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let wrap = self.wrap;
        let is_changed = saved != text;
        let editor = cx.new(|cx| EditorState::new(window, cx).line_number(true).searchable(true).soft_wrap(wrap).default_value(text));
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        let _subscription = cx.subscribe(&editor, |page, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && let Some(open) = &mut page.open {
                open.is_changed = editor.read(cx).value() != open.saved;
                open.just_saved = false;
                cx.notify();
            }
        });
        self.open = Some(OpenFile { path, version, saved, editor, is_changed, just_saved: false, conflict: false, saving: false, _subscription });
        cx.notify();
    }

    fn save(&mut self, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        if open.saving || !open.is_changed {
            return;
        }
        open.saving = true;
        cx.notify();
        let text = open.editor.read(cx).value();
        let path = open.path.clone();
        let body = SaveFileBody { path: path.clone(), content: text.as_ref().into(), version: (!overwrite).then(|| open.version.clone()) };
        self.ask::<SavedFile>(HostingMethod::Put, "/files/text", json(&body), window, cx, move |page, answer, window, cx| {
            let Some(open) = page.open.as_mut().filter(|open| open.path == path) else { return };
            open.saving = false;
            match answer {
                Ok(saved) => {
                    open.version = saved.version;
                    open.is_changed = open.editor.read(cx).value() != text;
                    open.saved = text;
                    open.just_saved = true;
                    open.conflict = false;
                },
                Err(error) if error.is("file-changed") => open.conflict = true,
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    /// Leaves the editor for a folder. Asks first when something isn't saved.
    fn leave(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|open| open.is_changed) {
            let page = cx.entity();
            confirm(t::hosting::files::leave_title(), t::hosting::files::leave_text(), t::hosting::files::leave(), true, window, cx, move |window, cx| {
                page.update(cx, |page, cx| {
                    page.open = None;
                    page.go(folder.as_str(), window, cx);
                });
            });
            return;
        }
        self.open = None;
        self.go(folder.as_str(), window, cx);
    }

    fn render_editor(&self, open: &OpenFile, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let page = cx.entity();
        let status = if open.is_changed {
            t::hosting::files::not_saved().to_string()
        } else if open.just_saved {
            t::hosting::files::saved().to_string()
        } else {
            format_size(open.saved.len() as u64)
        };
        let path = open.path.clone();
        let folder = folder_of(&open.path).to_string();
        let current = open.path.clone();
        v_flex().size_full().px_6().py_4().gap_3()
            .capture_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.secondary() && event.keystroke.key == "s" {
                    page.save(false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(h_flex().gap_2()
                .child(Button::new("close-file").ghost().icon(UnluckyIcon::ArrowLeft).tooltip(t::hosting::files::close())
                    .on_click(cx.listener(move |page, _, window, cx| page.leave(folder.clone(), window, cx))))
                .child(div().flex_1().min_w_0().child(crumb_row("editor-crumb", &self.id, &open.path, cx, move |to, window, cx| {
                    if to.as_str() != &*current {
                        page.update(cx, |page, cx| page.leave(to, window, cx));
                    }
                })))
                .child(div().flex_none().text_sm().text_color(theme.muted_foreground).child(status))
                .child(Switch::new("wrap").checked(self.wrap).label(t::hosting::files::wrap()).on_click(cx.listener(|page, wrap: &bool, window, cx| {
                    page.wrap = *wrap;
                    if let Some(open) = &page.open {
                        open.editor.update(cx, |editor, cx| editor.set_soft_wrap(*wrap, window, cx));
                    }
                    cx.notify();
                })))
                .child(Button::new("find").icon(UnluckyIcon::Search).tooltip(t::common::search()).on_click(cx.listener(|page, _, window, cx| {
                    if let Some(open) = &page.open {
                        open.editor.update(cx, |editor, cx| {
                            editor.focus(window, cx);
                            editor.open_search(false, cx);
                        });
                    }
                })))
                .child(Button::new("download-file").icon(UnluckyIcon::Download).tooltip(t::hosting::download())
                    .on_click(cx.listener(move |page, _, window, cx| page.download(&path, FileKind::File, window, cx))))
                .child(Button::new("save-file").primary().icon(UnluckyIcon::Check).label(t::hosting::files::save()).loading(open.saving)
                    .disabled(!open.is_changed).on_click(cx.listener(|page, _, window, cx| page.save(false, window, cx)))))
            .when(open.conflict, |this| this.child(notice(Tone::Warning, t::hosting::files::conflict(), theme)
                .child(Button::new("overwrite").small().label(t::hosting::files::overwrite())
                    .on_click(cx.listener(|page, _, window, cx| page.save(true, window, cx))))))
            .child(div().flex_1().min_h_0().rounded(theme.radius_lg).overflow_hidden().border_1().border_color(theme.border)
                .child(Editor::new(&open.editor).h(relative(1.)).appearance(false)))
    }

    fn render_row(&self, index: usize, entry: &FileEntry, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let path: Arc<str> = join(&self.folder, &entry.name).into();
        let is_marked = self.marked.contains(&path);
        let is_archive = entry.kind == FileKind::File && archive_stem(&entry.name).is_some();
        let icon = match entry.kind {
            FileKind::Folder => UnluckyIcon::Folder,
            FileKind::Link => UnluckyIcon::Link,
            _ if is_archive => UnluckyIcon::Archive,
            _ => UnluckyIcon::File,
        };
        let detail = match entry.kind {
            FileKind::File => format!("{}, {}", format_size(entry.size), format_time(entry.modified_at)),
            FileKind::Link => t::hosting::files::link().to_string(),
            _ => String::new(),
        };
        let (kind, editable) = (entry.kind, entry.editable);
        let opens = kind == FileKind::Folder || editable || (is_archive && !busy);
        let (mark, open, menu_path, page) = (path.clone(), path.clone(), path.clone(), cx.entity());
        let menu = FluidPopover::new(("file-menu", index), Placement::new(Align::End),
            move |menu, _, _| Button::new(("file-more", index)).ghost().small().icon(UnluckyIcon::EllipsisVertical).on_click(menu.on_click()),
            move |menu, window, cx| {
                type Run = fn(&mut FilesTab, Arc<str>, &mut Window, &mut Context<FilesTab>);
                let mut rows: Vec<(&'static str, Run)> = Vec::new();
                match kind {
                    FileKind::File => rows.push((t::hosting::download(), |page, path, window, cx| page.download(&path, FileKind::File, window, cx))),
                    FileKind::Folder => rows.push((t::hosting::files::download_zip(), |page, path, window, cx| page.download(&path, FileKind::Folder, window, cx))),
                    _ => {},
                }
                if !busy {
                    if is_archive {
                        rows.push((t::hosting::files::unpack(), |page, path, window, cx| page.ask_unpack(path, window, cx)));
                    }
                    rows.push((t::hosting::files::rename(), |page, path, window, cx| page.ask_rename(path, window, cx)));
                    rows.push((t::hosting::files::move_to(), |page, path, window, cx| page.ask_folder(vec![path], true, window, cx)));
                    if kind != FileKind::Link {
                        rows.push((t::hosting::files::copy(), |page, path, window, cx| page.ask_folder(vec![path], false, window, cx)));
                        rows.push((t::hosting::files::zip(), |page, path, window, cx| page.ask_zip(vec![path], window, cx)));
                    }
                    rows.push((t::instance::content::delete(), |page, path, window, cx| page.ask_delete(vec![path], window, cx)));
                }
                let rows = rows.into_iter().map(|(label, run)| {
                    let path = menu_path.clone();
                    MenuRow::new(label, window.listener_for(&page, move |page: &mut Self, _: &ClickEvent, window, cx| run(page, path.clone(), window, cx)))
                }).collect();
                menu_rows(menu, rows, cx)
            });

        h_flex().id(("file", index)).w_full().h(px(ROW_HEIGHT)).gap_3().px_3().border_b_1().border_color(theme.border.opacity(0.6))
            .when(is_marked, |this| this.bg(theme.accent.opacity(0.5)))
            .child(Checkbox::new(("mark", index)).checked(is_marked).on_click(cx.listener(move |page, checked: &bool, _, cx| {
                if *checked { page.marked.insert(mark.clone()); } else { page.marked.remove(&mark); }
                cx.notify();
            })))
            .child(h_flex().id(("open", index)).flex_1().min_w_0().h_full().gap_3()
                .child(if self.opening.as_ref() == Some(&path) {
                    Spinner::new().small().into_any_element()
                } else {
                    Icon::new(icon).text_color(if kind == FileKind::Folder { theme.primary } else { theme.muted_foreground }).into_any_element()
                })
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(shared(&entry.name)))
                .child(div().flex_none().text_sm().text_color(theme.muted_foreground).child(detail))
                .when(opens, |this| this.cursor_pointer().hover(|this| this.text_color(cx.theme().primary))
                    .on_press(cx.listener(move |page, _, window, cx| match kind {
                        FileKind::Folder => page.go(open.clone(), window, cx),
                        _ if editable => page.open_file(open.clone(), window, cx),
                        _ => page.ask_unpack(open.clone(), window, cx),
                    }))))
            .child(menu)
            .into_any_element()
    }
}

impl Render for FilesTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(open) = &self.open {
            return self.render_editor(open, cx).into_any_element();
        }
        let theme = cx.theme();
        let busy = self.is_busy(cx);
        let page = cx.entity();
        let hosting = self.data.hosting.read(cx);
        let server = hosting.server(&self.id);
        let is_up = server.is_some_and(|server| !matches!(server.process_state, ServerState::Stopped | ServerState::Crashed));
        let shown = self.visible(cx);
        let paths: Vec<Arc<str>> = shown.iter().map(|entry| join(&self.folder, &entry.name).into()).collect();
        let selected: Vec<Arc<str>> = paths.iter().filter(|path| self.marked.contains(*path)).cloned().collect();
        let all = !paths.is_empty() && selected.len() == paths.len();
        let count = self.entries.as_ref().map_or(0, Vec::len);

        let header = h_flex().gap_2()
            .child(div().flex_1().min_w_0().child(crumb_row("crumb", &self.id, &self.folder, cx, move |to, window, cx| {
                page.update(cx, |page, cx| page.go(to, window, cx));
            })))
            .when(count > 12, |this| this.child(div().w(px(220.)).child(Input::new(&self.filter)
                .prefix(Icon::new(UnluckyIcon::Search).small()).cleanable(true))))
            .child(Button::new("new-file").icon(UnluckyIcon::Plus).label(t::hosting::files::new_file()).disabled(busy)
                .on_click(cx.listener(|page, _, window, cx| page.ask_new(FileKind::File, window, cx))))
            .child(Button::new("new-folder").icon(UnluckyIcon::Folder).label(t::hosting::files::new_folder()).disabled(busy)
                .on_click(cx.listener(|page, _, window, cx| page.ask_new(FileKind::Folder, window, cx))))
            .child(Button::new("upload").primary().icon(UnluckyIcon::ArrowUp).label(t::hosting::mods::upload()).disabled(busy)
                .loading(self.uploading.is_some()).on_click(cx.listener(|page, _, window, cx| page.pick_files(window, cx))));

        type Run = fn(&mut FilesTab, Vec<Arc<str>>, &mut Window, &mut Context<FilesTab>);
        let actions: [(&'static str, UnluckyIcon, Run); 4] = [
            (t::hosting::files::zip(), UnluckyIcon::Archive, |page, paths, window, cx| page.ask_zip(paths, window, cx)),
            (t::hosting::files::move_to(), UnluckyIcon::ArrowRight, |page, paths, window, cx| page.ask_folder(paths, true, window, cx)),
            (t::hosting::files::copy(), UnluckyIcon::Copy, |page, paths, window, cx| page.ask_folder(paths, false, window, cx)),
            (t::instance::content::delete(), UnluckyIcon::Trash2, |page, paths, window, cx| page.ask_delete(paths, window, cx)),
        ];
        let toolbar = h_flex().h(px(44.)).px_3().gap_3().border_b_1().border_color(theme.border)
            .child(Checkbox::new("mark-all").checked(all)
                .label(if selected.is_empty() { t::hosting::files::select_all().to_string() } else { t::hosting::files::selected(selected.len()) })
                .on_click(cx.listener(move |page, checked: &bool, _, cx| {
                    for path in &paths {
                        if *checked { page.marked.insert(path.clone()); } else { page.marked.remove(path); }
                    }
                    cx.notify();
                })))
            .when(!selected.is_empty(), |this| this.children(actions.into_iter().enumerate().map(|(index, (label, icon, run))| {
                let selected = selected.clone();
                Button::new(("selected", index)).small().icon(icon).label(label).disabled(busy)
                    .on_click(cx.listener(move |page, _, window, cx| run(page, selected.clone(), window, cx)))
            })));

        let is_loaded = self.entries.is_some();
        let nothing = shown.is_empty();
        let rows = shown.len();
        let area = v_flex().id("server-files").flex_1().min_h_0().w_full().rounded(theme.radius_lg).border_1().border_color(theme.border)
            .bg(theme.group_box).overflow_hidden()
            .drag_over(|style, _: &ExternalPaths, _, cx| style.bg(cx.theme().accent))
            .on_drop(cx.listener(|page, paths: &ExternalPaths, window, cx| page.upload(page.folder.clone(), paths.paths().to_vec(), false, window, cx)))
            .map(|this| if let Some(problem) = &self.problem {
                this.p_4().child(ErrorAlert::new(t::hosting::files::load_failed().into(), problem.clone()))
            } else if !is_loaded {
                this.items_center().justify_center().child(Spinner::new())
            } else if count == 0 {
                this.items_center().justify_center()
                    .child(EmptyState::new(UnluckyIcon::FolderOpen, t::hosting::files::empty()).hint(t::hosting::files::empty_hint()))
            } else {
                this.child(toolbar)
                    .when(nothing, |this| this.child(div().p_6().text_color(theme.muted_foreground).child(t::hosting::files::no_match())))
                    .child(div().flex_1().min_h_0().relative()
                        .child(uniform_list("file-list", rows, cx.processor(move |page, range: Range<usize>, _, cx| {
                            range.filter_map(|index| shown.get(index).map(|entry| page.render_row(index, entry, busy, cx))).collect::<Vec<_>>()
                        })).size_full().track_scroll(&self.scroll))
                        .vertical_scrollbar(&self.scroll))
            });

        v_flex().size_full().px_6().py_4().gap_3()
            .child(header)
            .when(is_up, |this| this.child(notice(Tone::Info, t::hosting::files::running(), theme)))
            .children(self.uploading.as_ref().map(|name| notice(Tone::Info, t::hosting::mods::uploading(name), theme)))
            .child(area)
            .into_any_element()
    }
}

/// Picks a folder of the server to move or copy into
struct FolderPicker {
    backend: BackendHandle,
    id: Arc<str>,
    folder: Arc<str>,
    /// What is being moved can't be its own target
    hidden: Vec<Arc<str>>,
    folders: Option<Vec<Arc<str>>>,
    problem: Option<SharedString>,
    asked: usize,
}

impl HostingView for FolderPicker {
    fn backend(&self) -> BackendHandle {
        self.backend.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl FolderPicker {
    fn go(&mut self, folder: impl Into<Arc<str>>, window: &Window, cx: &mut Context<Self>) {
        self.folder = folder.into();
        self.folders = None;
        self.problem = None;
        self.asked += 1;
        let asked = self.asked;
        cx.notify();
        self.get::<FileList>(&format!("/files?path={}", encode(&self.folder)), window, cx, move |picker, files: Result<FileList, HostingError>, _, _| {
            if picker.asked != asked {
                return;
            }
            match files {
                Ok(files) => picker.folders = Some(files.entries.into_iter()
                    .filter(|entry| entry.kind == FileKind::Folder)
                    .map(|entry| join(&picker.folder, &entry.name).into())
                    .filter(|path| !picker.hidden.contains(path))
                    .collect()),
                Err(error) => picker.problem = Some(shared(&error.message)),
            }
        });
    }
}

impl Render for FolderPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let picker = cx.entity();
        v_flex().gap_2()
            .child(crumb_row("picker-crumb", &self.id, &self.folder, cx, move |to, window, cx| picker.update(cx, |picker, cx| picker.go(to, window, cx))))
            .child(v_flex().id("folders").h(px(260.)).overflow_y_scroll().rounded(theme.radius_lg).border_1().border_color(theme.border).p_1()
                .map(|this| match (&self.folders, &self.problem) {
                    (_, Some(problem)) => this.p_3().text_color(theme.danger).child(problem.clone()),
                    (None, _) => this.items_center().justify_center().child(Spinner::new()),
                    (Some(folders), _) if folders.is_empty() => this.p_3().text_color(theme.muted_foreground).child(t::hosting::files::no_folders_here()),
                    (Some(folders), _) => this.children(folders.iter().enumerate().map(|(index, path)| {
                        let to = path.clone();
                        h_flex().id(("folder", index)).flex_none().h(px(40.)).gap_3().px_2().rounded(theme.radius).cursor_pointer()
                            .hover(|this| this.bg(theme.accent))
                            .child(Icon::new(UnluckyIcon::Folder).text_color(theme.primary))
                            .child(div().min_w_0().truncate().child(name_of(path).to_string()))
                            .on_press(cx.listener(move |picker, _, window, cx| picker.go(to.clone(), window, cx)))
                    })),
                }))
    }
}

struct UnpackForm {
    here: bool,
    overwrite: bool,
    name: Entity<InputState>,
    _subscription: Subscription,
}

impl Render for UnpackForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let place = |id: &'static str, here: bool, label: &'static str, cx: &mut Context<Self>| Radio::new(id).label(label).checked(self.here == here)
            .on_click(cx.listener(move |form, _: &bool, _, cx| {
                form.here = here;
                cx.notify();
            }));
        v_flex().gap_3()
            .child(place("into-folder", false, t::hosting::files::unpack_folder(), cx))
            .when(!self.here, |this| this.child(div().pl_6().child(Input::new(&self.name))))
            .child(place("right-here", true, t::hosting::files::unpack_here(), cx))
            .when(self.here, |this| this.child(v_flex().pl_6().gap_1()
                .child(Checkbox::new("overwrite").checked(self.overwrite).label(t::hosting::files::unpack_overwrite())
                    .on_click(cx.listener(|form, checked: &bool, _, cx| {
                        form.overwrite = *checked;
                        cx.notify();
                    })))
                .child(div().text_sm().text_color(muted)
                    .child(if self.overwrite { t::hosting::files::replace_lost() } else { t::hosting::files::unpack_nothing() }))))
    }
}

fn local_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn splits_paths() {
        assert_eq!(join("", "world"), "world");
        assert_eq!(join("world", "level.dat"), "world/level.dat");
        assert_eq!((folder_of("a/b/c"), name_of("a/b/c")), ("a/b", "c"));
        assert_eq!((folder_of("a"), name_of("a")), ("", "a"));
        assert_eq!(crumbs("a/b"), [("a".into(), "a".into()), ("a/b".to_string(), "b".to_string())]);
    }

    #[test]
    fn knows_archives_and_endings() {
        assert_eq!(archive_stem("World.ZIP"), Some("World"));
        assert_eq!(archive_stem("old.tar.gz"), Some("old"));
        assert_eq!(archive_stem("ops.json"), None);
        assert_eq!(stem_range("ops.json"), 0..3);
        assert_eq!(stem_range(".env"), 0..4);
    }
}
