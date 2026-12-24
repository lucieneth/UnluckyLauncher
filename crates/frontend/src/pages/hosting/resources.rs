//! Processor and memory of a server over the last minutes

use std::{sync::Arc, time::Duration};

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Icon, Sizable, Theme, h_flex, v_flex};
use schema::hosting::{Server, ServerResources};

use crate::{
    component::section::{panel, section_header},
    entity::{DataEntities, hosting::HostingView},
    icon::UnluckyIcon,
    pages::hosting::{Tone, format_duration, format_memory, format_size, format_time, notice, now_ms, shared, tab_body},
};

const RELOAD: Duration = Duration::from_secs(10);

pub struct ResourcesTab {
    data: DataEntities,
    id: Arc<str>,
    resources: Option<ServerResources>,
    problem: Option<SharedString>,
    _subscription: Subscription,
    _reload: Task<()>,
}

impl HostingView for ResourcesTab {
    fn backend(&self) -> BackendHandle {
        self.data.backend_handle.clone()
    }

    fn server_id(&self) -> &Arc<str> {
        &self.id
    }
}

/// Top of a chart: whole steps, so it doesn't jump with every sample
fn ceiling(peak: f64, step: f64) -> f64 {
    (peak / step).ceil().max(1.) * step
}

impl ResourcesTab {
    pub fn new(data: &DataEntities, id: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&data.hosting, |_, _, cx| cx.notify());
        let _reload = cx.spawn_in(window, async move |page, cx| {
            loop {
                if page.update_in(cx, |page, window, cx| page.load(window, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(RELOAD).await;
            }
        });
        Self { data: data.clone(), id, resources: None, problem: None, _subscription, _reload }
    }

    fn load(&self, window: &Window, cx: &mut Context<Self>) {
        self.get::<ServerResources>("/resources", window, cx, |page, resources, _, _| match resources {
            Ok(resources) => {
                page.resources = Some(resources);
                page.problem = None;
            },
            Err(error) => page.problem = Some(shared(&error.message)),
        });
    }
}

struct Chart {
    icon: UnluckyIcon,
    title: &'static str,
    hint: &'static str,
    points: Vec<(i64, f64)>,
    step: f64,
    format: fn(f64) -> String,
}

fn percent(value: f64) -> String {
    format!("{value:.0} %")
}

fn render_chart(chart: Chart, on: bool, theme: &Theme) -> Div {
    let Chart { icon, title, hint, points, step, format } = chart;
    let peak = points.iter().map(|(_, value)| *value).fold(0., f64::max);
    let top = ceiling(peak, step);
    let color = theme.primary;
    let grid = theme.border.opacity(0.6);
    let times = points.first().zip(points.last()).map(|(first, last)| (first.0, last.0));
    let current = points.last().map(|(_, value)| format(*value));

    let body = if points.len() < 2 {
        h_flex().size_full().justify_center().text_sm().text_color(theme.muted_foreground)
            .child(if on { t::hosting::resources::waiting() } else { t::hosting::resources::begins() })
            .into_any_element()
    } else {
        canvas(|_, _, _| {}, move |bounds, _, window, _| {
            for part in 0..=4 {
                let y = bounds.top() + bounds.size.height * (part as f32 / 4.);
                window.paint_quad(fill(Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.))), grid));
            }
            let (start, end) = (points[0].0, points[points.len() - 1].0);
            let span = (end - start).max(1) as f32;
            let place = |(at, value): &(i64, f64)| point(
                bounds.left() + bounds.size.width * ((at - start) as f32 / span),
                bounds.bottom() - bounds.size.height * ((value / top) as f32).clamp(0., 1.),
            );
            let mut line = PathBuilder::stroke(px(2.));
            let mut area = PathBuilder::fill();
            area.move_to(point(bounds.left(), bounds.bottom()));
            for (index, sample) in points.iter().enumerate() {
                let at = place(sample);
                if index == 0 { line.move_to(at) } else { line.line_to(at) }
                area.line_to(at);
            }
            area.line_to(point(bounds.right(), bounds.bottom()));
            area.close();
            if let Ok(area) = area.build() {
                window.paint_path(area, color.opacity(0.16));
            }
            if let Ok(line) = line.build() {
                window.paint_path(line, color);
            }
        }).size_full().into_any_element()
    };

    panel(theme).flex_1().min_w_0().p_5().gap_3()
        .child(h_flex().w_full().justify_between()
            .child(section_header(icon, title, None, theme))
            .children(current.map(|current| div().text_xl().font_weight(FontWeight::BOLD).child(current))))
        .child(h_flex().w_full().justify_between().text_xs().text_color(theme.muted_foreground)
            .child(hint)
            .when(peak > 0., |this| this.child(t::hosting::resources::peak(&format(peak)))))
        .child(h_flex().w_full().h(px(170.)).gap_2().items_start()
            .child(v_flex().h_full().w(px(56.)).flex_none().justify_between().text_xs().text_color(theme.muted_foreground)
                .child(format(top)).child(format(top / 2.)).child(format(0.)))
            .child(div().flex_1().h_full().min_w_0().child(body)))
        .children(times.map(|(first, last)| h_flex().w_full().pl(px(64.)).justify_between().text_xs().text_color(theme.muted_foreground)
            .child(format_time(first)).child(format_time(last))))
}

fn fact(icon: UnluckyIcon, title: &'static str, value: String, detail: String, theme: &Theme) -> Div {
    panel(theme).flex_1().min_w(px(180.)).p_4().gap_1()
        .child(h_flex().gap_2().text_sm().text_color(theme.muted_foreground).child(Icon::new(icon).small()).child(title))
        .child(div().text_lg().font_weight(FontWeight::BOLD).child(value))
        .child(div().text_xs().text_color(theme.muted_foreground).child(detail))
}

fn render_facts(server: &Server, resources: Option<&ServerResources>, threads: Option<f64>, theme: &Theme) -> Div {
    let dash = || "–".to_string();
    let files = resources.and_then(|resources| resources.folder_bytes).map_or_else(dash, format_size);
    let measured = resources.and_then(|resources| resources.measured_at)
        .map_or_else(|| t::hosting::resources::without_backups().to_string(), |at| t::hosting::resources::measured(&format_time(at)));
    let started = server.started_at.filter(|_| server.process_state.is_on());
    h_flex().w_full().flex_wrap().items_stretch().gap_4()
        .child(fact(UnluckyIcon::HardDrive, t::hosting::resources::files(), files, measured, theme))
        .child(fact(UnluckyIcon::Cpu, t::hosting::resources::heap(), format_memory(server.memory_mb as f64),
            threads.map_or_else(|| t::hosting::resources::configured().to_string(), |threads| t::hosting::resources::threads(threads as usize)), theme))
        .child(fact(UnluckyIcon::Clock, t::hosting::resources::uptime(),
            started.map_or_else(dash, |at| format_duration(now_ms() - at)),
            started.map_or_else(|| t::hosting::resources::offline().to_string(), |at| t::hosting::resources::started(&format_time(at))), theme))
        .child(fact(UnluckyIcon::Users, t::hosting::tab::players(),
            server.players.as_ref().map_or_else(dash, |players| format!("{} / {}", players.online, players.max)),
            t::hosting::resources::online_of_max().to_string(), theme))
}

impl Render for ResourcesTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(server) = self.data.hosting.read(cx).server(&self.id).cloned() else { return tab_body("resources") };
        let on = server.process_state.is_on();
        // Only this run. What came before belongs to a process that no longer exists.
        let samples: Vec<_> = self.resources.iter().flat_map(|resources| &resources.samples)
            .filter(|sample| on && server.started_at.is_none_or(|start| sample.at >= start)).cloned().collect();
        let status = match samples.last() {
            Some(last) => t::hosting::resources::updated(&format_time(last.at)),
            None if on => t::hosting::resources::collecting().to_string(),
            None => t::hosting::resources::no_process().to_string(),
        };
        let cpu = Chart {
            icon: UnluckyIcon::Cpu, title: t::hosting::resources::cpu(), hint: t::hosting::resources::cpu_hint(),
            points: samples.iter().filter_map(|sample| Some((sample.at, sample.cpu_percent?))).collect(), step: 100., format: percent,
        };
        let memory = Chart {
            icon: UnluckyIcon::ChartNoAxesCombined, title: t::hosting::resources::memory(), hint: t::hosting::resources::memory_hint(),
            points: samples.iter().filter_map(|sample| Some((sample.at, sample.resident_mb?))).collect(), step: 256., format: format_memory,
        };
        tab_body("resources")
            .children(self.problem.clone().map(|problem| notice(Tone::Warning, problem, &theme)))
            .child(div().text_sm().text_color(theme.muted_foreground).child(status))
            .child(h_flex().w_full().items_stretch().gap_4()
                .child(render_chart(cpu, on, &theme))
                .child(render_chart(memory, on, &theme)))
            .child(render_facts(&server, self.resources.as_ref(), samples.last().and_then(|sample| sample.threads), &theme))
    }
}
