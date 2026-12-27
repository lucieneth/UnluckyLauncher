//! Taking over a server folder that is already on the hosting, and folders of deleted servers from their backups. Only for admins.

use std::{sync::Arc, time::Duration};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, Sizable, StyledExt, button::ButtonVariants, h_flex,
    input::{InputState, TextareaState}, slider::{Slider, SliderState}, spinner::Spinner, v_flex,
};
use schema::hosting::{DeletedServerBackup, Detection, HostingError, HostingMethod, ImportBody, ImportFolder, ImportResult, JobStarted, MemorySource, PortOverview, Software, SystemInfo};
use serde::Serialize;

use super::{
    Tone, actions::EULA_URL, ask, confirm, every, format_memory, format_time, new_server::back_button, notice, servers_page::open_server,
    settings::network::port_items, shared, success,
};
use crate::component::controls::{Button, Checkbox, Input, Textarea};
use crate::{
    component::{
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, section::{lavender_button, panel, section_header}, select::{Select, SelectState},
    },
    entity::{DataEntities, hosting::{call, encode, json, show_error, wait_for_job}}, icon::UnluckyIcon, labelled, pages::page::Page,
};

const RELOAD: Duration = Duration::from_secs(10);
const STEP_MB: u32 = 512;
const MAX_NAME: usize = 40;
const JAVA_VERSIONS: [u8; 4] = [8, 17, 21, 25];

#[derive(Serialize)]
struct Empty {}

struct Form {
    found: Detection,
    name: Entity<InputState>,
    version: Entity<InputState>,
    jar: Option<Entity<SelectState<NamedDropdown<Arc<str>>>>>,
    java: Entity<SelectState<NamedDropdown<u8>>>,
    port: Entity<SelectState<NamedDropdown<u16>>>,
    address: Entity<InputState>,
    memory: Entity<SliderState>,
    args: Entity<TextareaState>,
    eula: bool,
}

pub struct ImportServerPage {
    data: DataEntities,
    folders: Option<Vec<ImportFolder>>,
    deleted: Vec<DeletedServerBackup>,
    form: Option<Form>,
    /// The folder being read, or anything else that must finish first
    busy: bool,
    restoring: Option<Arc<str>>,
    problem: Option<SharedString>,
    _reload: Task<()>,
}

impl ImportServerPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            data: data.clone(), folders: None, deleted: Vec::new(), form: None, busy: false, restoring: None, problem: None,
            _reload: every(RELOAD, window, cx, Self::load),
        };
        page.load(window, cx);
        page
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() {
            return;
        }
        ask(&self.data, HostingMethod::Get, "/import", None, window, cx, |page: &mut Self, answer: Result<Vec<ImportFolder>, _>, _, _| match answer {
            Ok(folders) => {
                page.folders = Some(folders);
                page.problem = None;
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
        ask(&self.data, HostingMethod::Get, "/deleted-servers", None, window, cx, |page: &mut Self, answer: Result<Vec<DeletedServerBackup>, _>, _, _| {
            if let Ok(deleted) = answer {
                page.deleted = deleted;
            }
        });
    }

    fn pick(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let backend = self.data.backend_handle.clone();
        let found = call::<Detection>(backend.clone(), HostingMethod::Get, format!("/import/{}", encode(folder)), None);
        let ports = call::<PortOverview>(backend.clone(), HostingMethod::Get, "/ports".into(), None);
        let system = call::<SystemInfo>(backend, HostingMethod::Get, "/system".into(), None);
        cx.spawn_in(window, async move |page, cx| {
            let answer = async { Ok::<_, HostingError>((found.await?, ports.await?, system.await?)) }.await;
            _ = page.update_in(cx, |page, window, cx| {
                page.busy = false;
                match answer {
                    Ok((found, ports, system)) => page.form = Some(Form::new(found, &ports, &system, window, cx)),
                    Err(error) => show_error(&error, window, cx),
                }
                cx.notify();
            });
        }).detach();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(body) = self.form.as_ref().and_then(|form| form.body(cx)) else { return };
        self.busy = true;
        cx.notify();
        let name = body.name.clone();
        ask(&self.data, HostingMethod::Post, "/import", json(&body), window, cx, move |page: &mut Self, answer: Result<ImportResult, _>, window, cx| {
            page.busy = false;
            match answer {
                Ok(ImportResult { server_id }) => {
                    success(window, cx, t::hosting::import::done(&name));
                    cx.defer_in(window, move |_, window, cx| open_server(&server_id, window, cx));
                },
                Err(error) => show_error(&error, window, cx),
            }
        });
    }

    fn restore(&mut self, deleted: &DeletedServerBackup, window: &mut Window, cx: &mut Context<Self>) {
        self.restoring = Some(deleted.backup.id.clone());
        cx.notify();
        let backend = self.data.backend_handle.clone();
        let path = format!("/deleted-servers/{}/{}/restore", encode(&deleted.server_id), encode(&deleted.backup.id));
        let folder = deleted.server_id.clone();
        cx.spawn_in(window, async move |page, cx| {
            let executor = cx.background_executor().clone();
            let result = async {
                let started = call::<JobStarted>(backend.clone(), HostingMethod::Post, path, json(&Empty {})).await?;
                match started.job_id {
                    Some(job) => wait_for_job(backend, &job, executor).await,
                    None => Ok(()),
                }
            }.await;
            _ = page.update_in(cx, |page, window, cx| {
                page.restoring = None;
                match result {
                    Ok(()) => success(window, cx, t::hosting::import::restored(&folder)),
                    Err(error) => show_error(&error, window, cx),
                }
                page.load(window, cx);
                cx.notify();
            });
        }).detach();
    }

    fn render_folders(&self, folders: &[ImportFolder], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rows: Vec<_> = folders.iter().enumerate().map(|(index, entry)| {
            let folder = entry.folder.clone();
            h_flex().w_full().flex_wrap().gap_3().py_3().border_t_1().border_color(theme.border.opacity(0.6))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().font_medium().child(shared(&entry.folder)))
                    .children(entry.problem.as_ref().map(|problem| div().text_sm().text_color(theme.muted_foreground).child(shared(problem)))))
                .child(Button::new(("import", index)).small().label(t::hosting::import::button()).disabled(self.busy || entry.problem.is_some())
                    .on_click(cx.listener(move |page, _, window, cx| page.pick(&folder, window, cx))))
        }).collect();
        panel(&theme).gap_3()
            .child(section_header(UnluckyIcon::Download, t::hosting::import::folders(), Some(folders.len()), &theme))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::import::folders_hint()))
            .map(|panel| if rows.is_empty() { panel.child(t::hosting::import::empty()) } else { panel.child(v_flex().w_full().children(rows)) })
    }

    fn render_deleted(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rows: Vec<_> = self.deleted.iter().enumerate().map(|(index, deleted)| {
            let entity = cx.entity();
            let picked = deleted.clone();
            let is_running = self.restoring.as_ref() == Some(&deleted.backup.id);
            h_flex().w_full().flex_wrap().gap_3().py_3().border_t_1().border_color(theme.border.opacity(0.6))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().font_medium().child(shared(&deleted.server_name)))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::import::backup_from(&format_time(deleted.backup.created_at))))
                    .when(deleted.folder_exists, |this| this.child(div().text_sm().text_color(theme.muted_foreground)
                        .child(t::hosting::import::folder_exists(&deleted.server_id)))))
                .child(Button::new(("restore", index)).small().label(t::hosting::import::restore()).loading(is_running)
                    .disabled(deleted.folder_exists || self.restoring.is_some())
                    .on_click(move |_, window, cx| {
                        let (page, picked) = (entity.clone(), picked.clone());
                        confirm(t::hosting::import::restore(), t::hosting::import::restore_text(&picked.server_id), t::hosting::import::restore(), false, window, cx,
                            move |window, cx| page.update(cx, |page, cx| page.restore(&picked, window, cx)));
                    }))
        }).collect();
        panel(&theme).gap_3()
            .child(section_header(UnluckyIcon::Trash2, t::hosting::import::deleted(), Some(rows.len()), &theme))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::import::deleted_hint()))
            .child(v_flex().w_full().children(rows))
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let hint = |text: SharedString| div().text_sm().text_color(muted).child(text);
        let found = &form.found;
        let recognized = match &found.software {
            Software::Unknown => t::hosting::import::not_recognized().to_string(),
            software => {
                let parts = [Some(software.name().to_string()), found.mc_version.as_ref().map(|version| version.to_string()),
                    found.loader_version.as_ref().map(|version| version.to_string())];
                t::hosting::import::found(&parts.into_iter().flatten().collect::<Vec<_>>().join(" "))
            },
        };
        let name_length = form.name.read(cx).value().trim().chars().count();
        let memory = form.memory.read(cx).value().start();
        let ready = !self.busy && form.body(cx).is_some();
        let half = |field: Div| div().flex_1().min_w(px(260.)).child(field);
        v_flex().w_full().gap_4()
            .children(found.warnings.iter().map(|warning| notice(Tone::Warning, shared(warning), &theme)))
            .child(panel(&theme).gap_4()
                .child(v_flex()
                    .child(section_header(UnluckyIcon::Server, t::hosting::import::folder(&found.folder), None, &theme))
                    .child(hint(recognized.into())))
                .child(h_flex().w_full().flex_wrap().gap_4().items_start()
                    .child(half(v_flex().gap_1().child(labelled(t::hosting::import::name(), Input::new(&form.name)))
                        .when(name_length > MAX_NAME, |this| this.child(div().text_sm().text_color(theme.danger).child(t::hosting::settings::name_wrong())))))
                    .child(half(v_flex().gap_1().child(labelled(t::hosting::import::version(), Input::new(&form.version)))
                        .when(found.mc_version.is_none(), |this| this.child(hint(t::hosting::import::version_hint().into()))))))
                .child(h_flex().w_full().flex_wrap().gap_4().items_start()
                    .children(form.jar.as_ref().map(|jar| half(v_flex().child(labelled(t::hosting::import::jar(), Select::new(jar))))))
                    .child(half(v_flex().child(labelled(t::hosting::import::java(), Select::new(&form.java))))))
                .child(h_flex().w_full().flex_wrap().gap_4().items_start()
                    .child(half(v_flex().gap_1().child(labelled(t::hosting::import::port(), Select::new(&form.port)))
                        .children(found.port_note.as_ref().map(|note| hint(shared(note))))))
                    .child(half(v_flex().gap_1().child(labelled(t::hosting::import::address(), Input::new(&form.address)))
                        .child(hint(t::hosting::import::address_hint().into())))))
                .child(v_flex().gap_1p5()
                    .child(div().text_sm().font_medium().child(t::hosting::settings::memory(&format_memory(f64::from(memory)))))
                    .child(Slider::new(&form.memory))
                    .when(matches!(found.memory_source, MemorySource::Default), |this| this.child(hint(t::hosting::import::memory_hint().into()))))
                .child(v_flex().gap_1()
                    .child(labelled(t::hosting::import::args(), Textarea::new(&form.args)))
                    .child(hint(t::hosting::import::args_hint().into())))
                // Only the user may agree, so the box is never ticked for them
                .when(!found.eula_accepted, |panel| panel.child(h_flex().gap_2()
                    .child(Checkbox::new("eula").checked(form.eula).label(t::hosting::action::eula_agree()).on_click(cx.listener(|page, checked: &bool, _, cx| {
                        if let Some(form) = &mut page.form {
                            form.eula = *checked;
                        }
                        cx.notify();
                    })))
                    .child(Button::new("eula-link").link().small().icon(UnluckyIcon::ExternalLink).label(EULA_URL).on_click(|_, _, cx| cx.open_url(EULA_URL)))))
                .child(hint(t::hosting::import::note().into())))
            .child(h_flex().w_full().justify_end().gap_3()
                .child(Button::new("cancel-import").label(t::common::cancel()).disabled(self.busy).on_click(cx.listener(|page, _, window, cx| {
                    page.form = None;
                    page.load(window, cx);
                    cx.notify();
                })))
                .child(lavender_button("import-server", ready, cx.listener(|page, _, window, cx| page.import(window, cx)))
                    .h(px(44.)).min_w(px(150.)).px_6().gap_2().rounded(theme.radius).font_weight(FontWeight::BOLD)
                    .child(if self.busy { Spinner::new().small().into_any_element() } else { Icon::new(UnluckyIcon::Download).small().into_any_element() })
                    .aria_label(t::hosting::import::button()).child(t::hosting::import::button())))
    }
}

impl Form {
    fn new(found: Detection, ports: &PortOverview, system: &SystemInfo, window: &mut Window, cx: &mut Context<ImportServerPage>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(shared(&found.name)));
        let version = found.mc_version.as_ref().map(shared).unwrap_or_default();
        let version = cx.new(|cx| InputState::new(window, cx).default_value(version));
        let address = cx.new(|cx| InputState::new(window, cx));
        let args = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5).default_value(shared(&found.jvm_args)));
        // One jar that was recognized leaves nothing to choose
        let jar = (found.jars.len() > 1 || (found.jar.is_none() && !found.jars.is_empty())).then(|| {
            let items = found.jars.iter().map(|jar| NamedDropdownItem { name: DropdownName::new(shared(jar)), item: jar.clone() }).collect();
            NamedDropdown::create_and_select(items, found.jar.clone().unwrap_or_else(|| found.jars[0].clone()), window, cx)
        });
        let mut versions = JAVA_VERSIONS.to_vec();
        if !versions.contains(&found.java) {
            versions.push(found.java);
        }
        let java = versions.into_iter().map(|java| NamedDropdownItem {
            name: DropdownName::new(if java == found.java { t::hosting::settings::java_recommended(&java.to_string()) } else { format!("Java {java}") }),
            item: java,
        }).collect();
        let java = NamedDropdown::create_and_select(java, found.java, window, cx);
        let mut free = port_items(ports, None);
        if !free.iter().any(|item| item.item == found.port) {
            free.insert(0, NamedDropdownItem { name: DropdownName::new(found.port.to_string()), item: found.port });
        }
        let port = NamedDropdown::create_and_select(free, found.port, window, cx);
        let most = (system.memory_total_mb / STEP_MB * STEP_MB).max(STEP_MB * 2);
        // The upper limit goes first: the slider starts at 100 and panics when the lower one is above it.
        let memory = cx.new(|_| SliderState::new().max(most as f32).min(STEP_MB as f32).step(STEP_MB as f32)
            .default_value(found.memory_mb.clamp(STEP_MB, most) as f32));
        cx.observe(&memory, |_, _, cx| cx.notify()).detach();
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        Self { found, name, version, jar, java, port, address, memory, args, eula: false }
    }

    /// None until everything needed is filled in
    fn body(&self, cx: &App) -> Option<ImportBody> {
        let name = self.name.read(cx).value().trim().to_string();
        let accept_eula = self.found.eula_accepted || self.eula;
        if name.is_empty() || name.chars().count() > MAX_NAME || !accept_eula {
            return None;
        }
        let version = self.version.read(cx).value().trim().to_string();
        Some(ImportBody {
            folder: self.found.folder.clone(),
            name: name.into(),
            mc_version: Some(version.into()).filter(|version: &Arc<str>| !version.is_empty()),
            java: self.java.read(cx).selected_value().copied()?,
            memory_mb: self.memory.read(cx).value().start() as u32,
            jvm_args: self.args.read(cx).value().split_whitespace().collect::<Vec<_>>().join(" ").into(),
            jar: match &self.jar {
                Some(jar) => jar.read(cx).selected_value().cloned(),
                None => self.found.jar.clone(),
            },
            port: self.port.read(cx).selected_value().copied()?,
            player_address: self.address.read(cx).value().trim().into(),
            accept_eula,
        })
    }
}

impl Page for ImportServerPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        back_button()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for ImportServerPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = v_flex().w_full().px_8().py_6().gap_6().children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, &theme)));
        if let Some(form) = &self.form {
            return page.child(self.render_form(form, cx).into_any_element());
        }
        let Some(folders) = &self.folders else {
            return page.when(self.problem.is_none(), |page| page.child(Spinner::new()));
        };
        let folders = self.render_folders(folders, cx).into_any_element();
        page.child(folders).when(!self.deleted.is_empty(), |page| page.child(self.render_deleted(cx).into_any_element()))
    }
}
