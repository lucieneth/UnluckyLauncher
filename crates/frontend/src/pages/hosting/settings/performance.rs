//! Memory, Java and falling asleep.

use std::sync::Arc;

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, StyledExt, Disableable, WindowExt, button::ButtonVariants, h_flex, input::{InputEvent, TextareaState}, notification::NotificationType,
    slider::{Slider, SliderState}, v_flex,
};
use schema::hosting::{HostingMethod, PerformanceBody, ServerPerformance, ServerSettings, ServerState, SleepBody, WhoCanWake};

use super::{control, java_flags, row};
use crate::component::controls::{Button, Radio, Switch, Textarea};
use crate::{
    component::{
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, section::{panel, section_header}, select::{Select, SelectEvent, SelectState},
    },
    entity::{DataEntities, hosting::{HostingView, json, show_error}},
    icon::UnluckyIcon,
    pages::hosting::{Tone, form_footer, format_memory, notice, shared},
    notifications::notify,
};

const STEP_MB: u32 = 512;
const JAVA: [u8; 4] = [8, 17, 21, 25];
const SLEEP_AFTER: [u32; 5] = [0, 5, 10, 30, 60];
const MAX_ARGS: usize = 4000;

pub struct PerformanceSettings {
    data: DataEntities,
    id: Arc<str>,
    saved: ServerPerformance,
    memory: Entity<SliderState>,
    java: Entity<SelectState<NamedDropdown<u8>>>,
    args: Entity<TextareaState>,
    sleep_after: Entity<SelectState<NamedDropdown<u32>>>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl HostingView for PerformanceSettings {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

impl PerformanceSettings {
    pub fn new(data: &DataEntities, id: Arc<str>, saved: ServerPerformance, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let most = (saved.max_memory_mb / STEP_MB * STEP_MB).max(STEP_MB * 2);
        // The upper limit goes first: the slider starts at 100 and panics when the lower one is above it.
        let memory = cx.new(|_| SliderState::new()
            .max(most as f32).min(STEP_MB as f32).step(STEP_MB as f32).default_value(saved.memory_mb as f32));

        let mut versions = JAVA.to_vec();
        if !versions.contains(&saved.java) {
            versions.push(saved.java);
        }
        let versions = versions.into_iter().map(|java| NamedDropdownItem {
            name: DropdownName::new(if saved.recommended_java == Some(java) {
                t::hosting::settings::java_recommended(&java.to_string())
            } else {
                format!("Java {java}")
            }),
            item: java,
        }).collect();
        let java = NamedDropdown::create_and_select(versions, saved.java, window, cx);

        let args = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 12).default_value(saved.jvm_args.to_string()));

        let mut minutes = SLEEP_AFTER.to_vec();
        if !minutes.contains(&saved.sleep_after) {
            minutes.push(saved.sleep_after);
        }
        let minutes = minutes.into_iter().map(|minutes| NamedDropdownItem {
            name: match minutes {
                0 => DropdownName::translated(t::hosting::settings::sleep_off),
                _ => DropdownName::new(t::hosting::settings::sleep_after(minutes as usize)),
            },
            item: minutes,
        }).collect();
        let sleep_after = NamedDropdown::create_and_select(minutes, saved.sleep_after, window, cx);

        let _subscriptions = vec![
            cx.observe(&data.hosting, |_, _, cx| cx.notify()),
            cx.observe(&memory, |_, _, cx| cx.notify()),
            cx.subscribe(&args, |_, _, event: &InputEvent, cx| if matches!(event, InputEvent::Change) { cx.notify() }),
            cx.subscribe_in(&java, window, |page, _, event: &SelectEvent<NamedDropdown<u8>>, window, cx| {
                let SelectEvent::Confirm(Some(java)) = event else { return };
                if *java < java_flags::COMPACT_HEADERS_SINCE {
                    page.set_compact_headers(false, window, cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&sleep_after, window, |page, _, event: &SelectEvent<NamedDropdown<u32>>, window, cx| {
                let SelectEvent::Confirm(Some(minutes)) = event else { return };
                if *minutes != page.saved.sleep_after {
                    page.save_sleep(SleepBody { sleep_after: Some(*minutes), sleep_wake: None }, window, cx);
                }
            }),
        ];
        Self { data: data.clone(), id, saved, memory, java, args, sleep_after, saving: false, _subscriptions }
    }

    fn memory_mb(&self, cx: &App) -> u32 {
        self.memory.read(cx).value().start().round() as u32
    }

    fn java(&self, cx: &App) -> u8 {
        self.java.read(cx).selected_value().copied().unwrap_or(self.saved.java)
    }

    fn set_args(&mut self, args: String, window: &mut Window, cx: &mut Context<Self>) {
        self.args.update(cx, |input, cx| input.set_value(args, window, cx));
        cx.notify();
    }

    fn set_compact_headers(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let args = self.args.read(cx).value();
        if java_flags::has_compact_headers(&args) != on {
            self.set_args(java_flags::with_compact_headers(&args, on), window, cx);
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = PerformanceBody {
            memory_mb: Some(self.memory_mb(cx)),
            java: Some(self.java(cx)),
            jvm_args: Some(self.args.read(cx).value().trim().into()),
        };
        self.saving = true;
        cx.notify();
        self.change(HostingMethod::Patch, "/performance", &body.clone(), window, cx, move |page, ok, window, cx| {
            page.saving = false;
            if !ok {
                return;
            }
            page.saved.memory_mb = body.memory_mb.unwrap_or(page.saved.memory_mb);
            page.saved.java = body.java.unwrap_or(page.saved.java);
            page.saved.jvm_args = body.jvm_args.unwrap_or_default();
            let runs = page.data.hosting.read(cx).server(&page.id)
                .is_some_and(|server| !matches!(server.process_state, ServerState::Stopped | ServerState::Crashed));
            let text = if runs { t::hosting::settings::saved_restart() } else { t::hosting::settings::saved() };
            notify(window, NotificationType::Success, text, cx);
        });
    }

    /// Applies right away. The hosting then tells whether falling asleep can work.
    fn save_sleep(&mut self, body: SleepBody, window: &mut Window, cx: &mut Context<Self>) {
        self.ask::<serde::de::IgnoredAny>(HostingMethod::Patch, "/sleep", json(&body), window, cx, |page, answer, window, cx| {
            match answer {
                Ok(_) => notify(window, NotificationType::Success, t::hosting::settings::saved(), cx),
                Err(error) => show_error(&error, window, cx),
            }
            page.get::<ServerSettings>("/settings", window, cx, |page, answer, window, cx| {
                let Ok(settings) = answer else { return };
                page.saved.sleep_after = settings.performance.sleep_after;
                page.saved.sleep_wake = settings.performance.sleep_wake;
                page.saved.sleep_problem = settings.performance.sleep_problem;
                let after = page.saved.sleep_after;
                page.sleep_after.update(cx, |select, cx| select.set_selected_value(&after, window, cx));
            });
        });
    }

    fn ask_recommended(&mut self, args: String, window: &mut Window, cx: &mut Context<Self>) {
        let changes = java_flags::compare(&self.args.read(cx).value(), &args);
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let lines = changes.iter().map(|(change, arg)| {
                let (sign, color) = match change {
                    java_flags::Change::Removed => ("−", theme.danger),
                    java_flags::Change::Same => (" ", theme.muted_foreground),
                    java_flags::Change::Added => ("+", theme.success),
                };
                h_flex().items_start().gap_2().text_color(color)
                    .child(div().w_3().flex_none().child(sign))
                    .child(div().flex_1().min_w_0().child(SharedString::from(arg)))
            }).collect::<Vec<_>>();
            let (page, args) = (page.clone(), args.clone());
            dialog.title(t::hosting::settings::flags_title())
                .child(v_flex().gap_3()
                    .child(t::hosting::settings::flags_text())
                    .child(v_flex().id("flags").max_h(px(280.)).overflow_y_scroll().p_3().gap_0p5().rounded(theme.radius)
                        .bg(theme.background).font_family(theme.mono_font_family.clone()).text_sm().children(lines)))
                .footer(form_footer(t::hosting::settings::flags_use(), true, move |window, cx| {
                    window.close_dialog(cx);
                    page.update(cx, |page, cx| page.set_args(args.clone(), window, cx));
                }))
        });
    }

    fn render_sleep(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let is_on = self.saved.sleep_after > 0;
        let ways = [
            (WhoCanWake::Known, t::hosting::settings::wake_known(), t::hosting::settings::wake_known_hint()),
            (WhoCanWake::Anyone, t::hosting::settings::wake_anyone(), t::hosting::settings::wake_anyone_hint()),
            (WhoCanWake::Nobody, t::hosting::settings::wake_nobody(), t::hosting::settings::wake_nobody_hint()),
        ].into_iter().map(|(who, name, hint)| v_flex()
            .child(Radio::new(name).label(name).checked(self.saved.sleep_wake == who).on_click(cx.listener(move |page, _: &bool, window, cx| {
                if page.saved.sleep_wake != who {
                    page.save_sleep(SleepBody { sleep_after: None, sleep_wake: Some(who) }, window, cx);
                }
            })))
            .child(div().pl_6().text_sm().text_color(theme.muted_foreground).child(hint))).collect::<Vec<_>>();
        panel(theme)
            .child(section_header(UnluckyIcon::Clock, t::hosting::settings::sleep(), None, theme))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::sleep_hint()))
            .children(self.saved.sleep_problem.as_ref().map(|problem| notice(Tone::Warning, shared(problem), theme)))
            .child(row(
                t::hosting::settings::fall_asleep(), is_on.then(|| t::hosting::settings::sleep_transfers().into()),
                control(Select::new(&self.sleep_after)), theme,
            ))
            .when(is_on, |this| this.child(v_flex().pt_3().gap_2().border_t_1().border_color(theme.border.opacity(0.6))
                .child(div().font_medium().child(t::hosting::settings::wake()))
                .children(ways)))
    }
}

impl Render for PerformanceSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (memory, java) = (self.memory_mb(cx), self.java(cx));
        let args = self.args.read(cx).value();
        let recommended = java_flags::recommended(&args, java);
        let is_recommended = java_flags::compare(&args, &recommended).iter().all(|(change, _)| *change == java_flags::Change::Same);
        let changed = memory != self.saved.memory_mb || java != self.saved.java || args.trim() != self.saved.jvm_args.trim();
        let version = self.data.hosting.read(cx).server(&self.id).and_then(|server| server.mc_version.clone());
        let theme = cx.theme();
        let too_old = self.saved.recommended_java.is_some_and(|wanted| java < wanted);
        let too_long = args.chars().count() > MAX_ARGS;
        let java_hint = self.saved.recommended_java.zip(version)
            .map(|(wanted, version)| SharedString::from(t::hosting::settings::java_needs(&version, &wanted.to_string())));

        v_flex().w_full().gap_4()
            .child(panel(theme)
                .child(section_header(UnluckyIcon::Cpu, t::hosting::settings::performance(), None, theme))
                .child(v_flex().gap_2().pt_3().border_t_1().border_color(theme.border.opacity(0.6))
                    .child(div().font_medium().child(t::hosting::settings::memory(&format_memory(f64::from(memory)))))
                    .child(Slider::new(&self.memory))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::memory_hint())))
                .child(row(t::hosting::settings::java(), java_hint, control(Select::new(&self.java)), theme))
                .when(too_old, |this| this.child(notice(Tone::Bad, t::hosting::settings::java_too_old(&java.to_string()), theme)))
                .child(v_flex().gap_2().pt_3().border_t_1().border_color(theme.border.opacity(0.6))
                    .child(h_flex().w_full().justify_between().gap_4()
                        .child(div().font_medium().child(t::hosting::settings::args()))
                        .when(!is_recommended, |this| this.child(Button::new("recommended").outline().label(t::hosting::settings::flags_button())
                            .on_click(cx.listener(move |page, _, window, cx| page.ask_recommended(recommended.clone(), window, cx))))))
                    .child(div().font_family(theme.mono_font_family.clone()).child(Textarea::new(&self.args)))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(t::hosting::settings::args_hint())))
                .when(java >= java_flags::COMPACT_HEADERS_SINCE, |this| this.child(row(
                    t::hosting::settings::compact(), Some(t::hosting::settings::compact_hint().into()),
                    Switch::new("compact").checked(java_flags::has_compact_headers(&args))
                        .on_click(cx.listener(|page, on: &bool, window, cx| page.set_compact_headers(*on, window, cx))), theme,
                )))
                .child(Button::new("save").primary().self_start().label(t::hosting::settings::save())
                    .loading(self.saving).disabled(!changed || too_old || too_long || self.saving)
                    .on_click(cx.listener(|page, _, window, cx| page.save(window, cx)))))
            .child(self.render_sleep(cx))
    }
}
