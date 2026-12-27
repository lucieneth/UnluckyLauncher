//! A new server: what to install, its name, memory and port.

use std::sync::Arc;

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable, StyledExt, button::ButtonVariants, h_flex,
    input::{InputEvent, InputState}, notification::NotificationType, slider::{Slider, SliderState}, spinner::Spinner, v_flex,
};
use schema::hosting::{GameVersion, HostingError, HostingMethod, NewServerBody, NewServerDefaults, NewServerStarted, PortOverview, Software, SystemInfo};

use super::{Tone, actions::EULA_URL, format_memory, job_progress, notice, servers_page::open_server, settings::network::port_items, shared};
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Checkbox, Input};
use crate::{
    component::{
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem, SearchableNamedDropdown},
        section::{lavender_button, panel, section_header}, select::{Select, SelectState},
    },
    entity::{DataEntities, hosting::{call, json, wait_for_job}},
    icon::UnluckyIcon,
    notifications::notify,
    pages::page::Page,
    root, ui::PageType,
};

const STEP_MB: u32 = 512;
const MAX_NAME: usize = 40;

type Kind = (fn() -> &'static str, fn() -> &'static str, &'static [(Software, fn() -> &'static str)]);

const KINDS: [Kind; 3] = [
    (t::hosting::create::plain, t::hosting::create::plain_hint, &[(Software::Vanilla, t::hosting::create::vanilla)]),
    (t::hosting::create::plugins, t::hosting::create::plugins_hint, &[
        (Software::Paper, t::hosting::create::paper), (Software::Purpur, t::hosting::create::purpur),
    ]),
    (t::hosting::create::mods, t::hosting::create::mods_hint, &[
        (Software::Fabric, t::hosting::create::fabric), (Software::Neoforge, t::hosting::create::neoforge), (Software::Forge, t::hosting::create::forge),
    ]),
];

/// What has to stay as it is, because an instance will be sent to the server.
pub struct Preset {
    pub software: Software,
    pub mc_version: Arc<str>,
    pub name: SharedString,
}

struct Limits {
    memory: Entity<SliderState>,
    free_mb: u32,
    /// None when every port is taken
    port: Option<Entity<SelectState<NamedDropdown<u16>>>>,
}

pub struct NewServerForm {
    backend: BackendHandle,
    software: Software,
    /// The version is given by the instance
    fixed_version: Option<Arc<str>>,
    versions: Vec<GameVersion>,
    version: Option<Entity<SelectState<SearchableNamedDropdown<Arc<str>>>>>,
    version_request: usize,
    name: Entity<InputState>,
    limits: Option<Limits>,
    eula: bool,
    problem: Option<SharedString>,
    _name: Subscription,
    _selects: Vec<Subscription>,
}

impl NewServerForm {
    pub fn new(backend: BackendHandle, preset: Option<Preset>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder(t::hosting::create::name_example());
            match &preset {
                Some(preset) => input.default_value(preset.name.chars().take(MAX_NAME).collect::<String>()),
                None => input,
            }
        });
        let _name = cx.subscribe(&name, |_, _, event: &InputEvent, cx| if matches!(event, InputEvent::Change) { cx.notify() });
        let (software, fixed_version) = match preset {
            Some(preset) => (preset.software, Some(preset.mc_version)),
            None => (Software::Paper, None),
        };
        let mut form = Self {
            backend, software, fixed_version, versions: Vec::new(), version: None, version_request: 0, name,
            limits: None, eula: false, problem: None, _name, _selects: Vec::new(),
        };
        form.load_versions(window, cx);
        form.load_limits(window, cx);
        form
    }

    fn load_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.version_request += 1;
        self.version = None;
        self.versions.clear();
        self.problem = None;
        let this_request = self.version_request;
        let Ok(serde_json::Value::String(software)) = serde_json::to_value(self.software) else { return };
        let request = call::<Vec<GameVersion>>(self.backend.clone(), HostingMethod::Get, format!("/software/{software}/versions"), None);
        cx.spawn_in(window, async move |form, cx| {
            let answer = request.await;
            _ = form.update_in(cx, |form, window, cx| {
                // Another software was picked in the meantime
                if form.version_request != this_request {
                    return;
                }
                match answer {
                    Ok(versions) => form.set_versions(versions, window, cx),
                    Err(error) => form.problem = Some(shared(&error.message)),
                }
                cx.notify();
            });
        }).detach();
    }

    fn set_versions(&mut self, versions: Vec<GameVersion>, window: &mut Window, cx: &mut Context<Self>) {
        self.versions = versions;
        if let Some(fixed) = &self.fixed_version {
            if !self.versions.iter().any(|version| version.mc_version == *fixed) {
                self.problem = Some(t::hosting::create::no_version(self.software.name(), fixed).into());
            }
            return;
        }
        let Some(first) = self.versions.iter().find(|version| version.stable).or(self.versions.first()) else { return };
        let first = first.mc_version.clone();
        let items = self.versions.iter().map(|version| NamedDropdownItem {
            name: DropdownName::new(if version.stable { version.mc_version.to_string() } else { t::hosting::create::test_version(&version.mc_version) }),
            item: version.mc_version.clone(),
        }).collect();
        let select = SearchableNamedDropdown::create_and_select(items, first, window, cx);
        self._selects = vec![cx.observe(&select, |_, _, cx| cx.notify())];
        self.version = Some(select);
    }

    fn load_limits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = call::<NewServerDefaults>(self.backend.clone(), HostingMethod::Get, "/new-server".into(), None);
        let system = call::<SystemInfo>(self.backend.clone(), HostingMethod::Get, "/system".into(), None);
        let ports = call::<PortOverview>(self.backend.clone(), HostingMethod::Get, "/ports".into(), None);
        cx.spawn_in(window, async move |form, cx| {
            let answer = async { Ok::<_, HostingError>((defaults.await?, system.await?, ports.await?)) }.await;
            _ = form.update_in(cx, |form, window, cx| {
                match answer {
                    Ok((defaults, system, ports)) => {
                        let most = (system.memory_total_mb / STEP_MB * STEP_MB).max(STEP_MB * 2);
                        // The upper limit goes first: the slider starts at 100 and panics when the lower one is above it.
                        let memory = cx.new(|_| SliderState::new()
                            .max(most as f32).min(STEP_MB as f32).step(STEP_MB as f32).default_value(defaults.memory_mb.min(most) as f32));
                        cx.observe(&memory, |_, _, cx| cx.notify()).detach();
                        let port = defaults.port.map(|port| {
                            let mut items = port_items(&ports, None);
                            if !items.iter().any(|item| item.item == port) {
                                items.insert(0, NamedDropdownItem { name: DropdownName::new(port.to_string()), item: port });
                            }
                            NamedDropdown::create_and_select(items, port, window, cx)
                        });
                        form.limits = Some(Limits { memory, free_mb: system.memory_available_mb, port });
                    },
                    Err(error) => form.problem = Some(shared(&error.message)),
                }
                cx.notify();
            });
        }).detach();
    }

    fn picked_version(&self, cx: &App) -> Option<&GameVersion> {
        let version = match &self.fixed_version {
            Some(version) => version,
            None => self.version.as_ref()?.read(cx).selected_value()?,
        };
        self.versions.iter().find(|known| known.mc_version == *version)
    }

    /// None until everything is filled in
    pub fn body(&self, cx: &App) -> Option<NewServerBody> {
        let name = self.name.read(cx).value().trim().to_string();
        if !self.eula || name.is_empty() || name.chars().count() > MAX_NAME {
            return None;
        }
        let limits = self.limits.as_ref()?;
        Some(NewServerBody {
            software: self.software,
            mc_version: self.picked_version(cx)?.mc_version.clone(),
            name: name.into(),
            memory_mb: limits.memory.read(cx).value().start().round() as u32,
            port: *limits.port.as_ref()?.read(cx).selected_value()?,
            accept_eula: true,
        })
    }

    fn render_software(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        v_flex().w_full().gap_4().children(KINDS.iter().map(|(title, hint, choices)| {
            v_flex().w_full().gap_2()
                .child(h_flex().gap_2().items_baseline()
                    .child(div().font_medium().child(title()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(hint())))
                .child(h_flex().w_full().gap_3().items_stretch().children(choices.iter().map(|(software, hint)| {
                    let software = *software;
                    choice(software.name(), software.name().into(), hint().into(), self.software == software, cx.listener(move |form, _, window, cx| {
                        if form.software != software {
                            form.software = software;
                            form.load_versions(window, cx);
                            cx.notify();
                        }
                    }), &theme)
                })))
        }))
    }
}

/// A card that works as a radio button
pub(super) fn choice(
    id: impl Into<ElementId>, title: SharedString, hint: SharedString, selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, theme: &gpui_component::Theme,
) -> Stateful<Div> {
    h_flex().id(id).flex_1().min_w_0().gap_3().items_start().px_4().py_3().rounded(theme.radius_lg).border_1().cursor_pointer()
        .map(|card| if selected {
            card.border_color(theme.primary).bg(theme.primary.opacity(0.12))
        } else {
            card.border_color(theme.border).bg(theme.popover).hover(|card| card.border_color(theme.primary.opacity(0.6)))
        })
        .child(div().flex_none().mt_1().size(px(14.)).rounded_full().border_2()
            .border_color(if selected { theme.primary } else { theme.muted_foreground })
            .when(selected, |dot| dot.bg(theme.primary)))
        .child(v_flex().flex_1().min_w_0().gap_0p5()
            .child(div().font_medium().truncate().child(title))
            .child(div().text_sm().text_color(theme.muted_foreground).child(hint)))
        .role(Role::RadioButton)
        .on_press(on_click)
}

impl Render for NewServerForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let software = self.fixed_version.is_none().then(|| self.render_software(cx));
        let test_version = self.picked_version(cx).filter(|version| !version.stable)
            .map(|version| t::hosting::create::test_warning(self.software.name(), &version.mc_version));
        let name_length = self.name.read(cx).value().trim().chars().count();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let version = match (&self.fixed_version, &self.version) {
            (Some(version), _) => div().py_1().child(format!("{} {version}", self.software.name())).into_any_element(),
            (None, Some(select)) => Select::new(select).into_any_element(),
            (None, None) if self.problem.is_some() => div().text_color(muted).child("–").into_any_element(),
            (None, None) => Spinner::new().small().into_any_element(),
        };
        let limits = self.limits.as_ref().map(|limits| {
            let memory = limits.memory.read(cx).value().start();
            v_flex().w_full().gap_4()
                .child(v_flex().gap_1p5()
                    .child(div().text_sm().font_medium().child(t::hosting::settings::memory(&format_memory(f64::from(memory)))))
                    .child(Slider::new(&limits.memory))
                    .child(div().text_sm().text_color(muted).child(t::hosting::create::memory_hint(&format_memory(f64::from(limits.free_mb))))))
                .child(match &limits.port {
                    Some(port) => crate::labelled(t::hosting::settings::port(), div().w(px(280.)).child(Select::new(port))).into_any_element(),
                    None => notice(Tone::Bad, t::hosting::create::no_port(), theme).into_any_element(),
                })
        });
        v_flex().w_full().gap_6()
            .children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, theme)))
            .children(software)
            .child(panel(theme).gap_4()
                .child(v_flex()
                    .child(section_header(UnluckyIcon::Settings, t::hosting::create::settings(), None, theme))
                    .child(div().text_sm().text_color(muted).child(t::hosting::create::settings_hint())))
                .child(h_flex().w_full().gap_4().items_start()
                    .child(v_flex().flex_1().min_w_0().gap_1()
                        .child(crate::labelled(t::hosting::settings::name(), Input::new(&self.name)))
                        .when(name_length > MAX_NAME, |this| this.child(div().text_sm().text_color(theme.danger).child(t::hosting::settings::name_wrong()))))
                    .child(div().flex_1().min_w_0().child(crate::labelled(t::hosting::create::version(), version))))
                .children(test_version.map(|text| notice(Tone::Warning, text, theme)))
                .children(limits)
                .child(h_flex().gap_2()
                    .child(Checkbox::new("eula").checked(self.eula).label(t::hosting::action::eula_agree()).on_click(cx.listener(|form, checked: &bool, _, cx| {
                        form.eula = *checked;
                        cx.notify();
                    })))
                    .child(Button::new("eula-link").link().small().icon(UnluckyIcon::ExternalLink).label(EULA_URL).on_click(|_, _, cx| cx.open_url(EULA_URL)))))
    }
}

/// Returns the ID of the server once it's installed and was started for the first time.
pub(super) async fn install(
    backend: BackendHandle, body: NewServerBody, executor: BackgroundExecutor, started: impl FnOnce(&NewServerStarted),
) -> Result<Arc<str>, HostingError> {
    let server = call::<NewServerStarted>(backend.clone(), HostingMethod::Post, "/servers".into(), json(&body)).await?;
    started(&server);
    wait_for_job(backend, &server.job_id, executor).await?;
    Ok(server.server_id)
}

pub struct NewServerPage {
    data: DataEntities,
    form: Entity<NewServerForm>,
    /// Some while it installs, the job is known a moment later.
    installing: Option<Option<Arc<str>>>,
    problem: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl NewServerPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| NewServerForm::new(data.backend_handle.clone(), None, window, cx));
        let _subscriptions = [cx.observe(&form, |_, _, cx| cx.notify()), cx.observe(&data.hosting, |_, _, cx| cx.notify())];
        Self { data: data.clone(), form, installing: None, problem: None, _subscriptions }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(body) = self.form.read(cx).body(cx) else { return };
        if self.installing.is_some() {
            return;
        }
        self.installing = Some(None);
        self.problem = None;
        cx.notify();
        let backend = self.data.backend_handle.clone();
        let name = body.name.clone();
        cx.spawn_in(window, async move |page, cx| {
            let executor = cx.background_executor().clone();
            let answer = {
                let (page, mut cx) = (page.clone(), cx.clone());
                install(backend, body, executor, move |started| {
                    _ = page.update(&mut cx, |page, cx| {
                        page.installing = Some(Some(started.job_id.clone()));
                        cx.notify();
                    });
                }).await
            };
            _ = cx.update(|window, cx| {
                match &answer {
                    Ok(_) => notify(window, NotificationType::Success, t::hosting::create::done(&name), cx),
                    Err(error) => notify(window, NotificationType::Error, error.message.to_string(), cx),
                }
                // The page may be closed by now
                _ = page.update(cx, |page, cx| {
                    page.installing = None;
                    match answer {
                        Ok(id) => cx.defer_in(window, move |_, window, cx| open_server(&id, window, cx)),
                        Err(error) => page.problem = Some(shared(&error.message)),
                    }
                    cx.notify();
                });
            });
        }).detach();
    }
}

pub(super) fn back_button() -> Button {
    Button::new("back").icon(UnluckyIcon::ArrowLeft).label(t::hosting::send::back())
        .on_click(|_, window, cx| root::switch_page(PageType::Servers, &[], window, cx))
}

impl Page for NewServerPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        back_button()
    }

    fn scrollable(&self, _cx: &App) -> bool {
        true
    }
}

impl Render for NewServerPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.form.read(cx).body(cx).is_some();
        let theme = cx.theme();
        let page = v_flex().w_full().max_w(px(1100.)).px_8().py_6().gap_6()
            .children(self.problem.clone().map(|problem| notice(Tone::Bad, problem, theme)));
        if let Some(job) = &self.installing {
            let job = job.as_ref().and_then(|id| self.data.hosting.read(cx).job(id));
            return page.child(panel(theme).p_6().gap_4()
                .child(section_header(UnluckyIcon::Download, t::hosting::create::installing(), None, theme))
                .child(match job {
                    Some(job) => job_progress(job, theme).into_any_element(),
                    None => h_flex().gap_2().child(Spinner::new().small()).child(t::hosting::create::preparing()).into_any_element(),
                })
                .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::create::can_leave())));
        }
        let radius = theme.radius;
        page.child(self.form.clone())
            .child(h_flex().w_full().justify_end()
                .child(lavender_button("install", ready, cx.listener(|page, _, window, cx| page.start(window, cx)))
                    .h(px(44.)).min_w(px(150.)).px_6().gap_2().rounded(radius).font_weight(FontWeight::BOLD)
                    .child(Icon::new(UnluckyIcon::Download).small())
                    .aria_label(t::hosting::create::install())
                    .child(t::hosting::create::install())))
    }
}
