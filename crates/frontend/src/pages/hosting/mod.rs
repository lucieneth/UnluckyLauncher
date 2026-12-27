//! Servers of the user's Unlucky Hosting. Everything here goes through its API.

use std::sync::Arc;

use bridge::handle::BackendHandle;
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Disableable, Icon, Selectable, Sizable, Theme, WindowExt, button::ButtonVariants, h_flex, notification::NotificationType, v_flex};
use schema::hosting::{HostingError, HostingMethod, Job, Server, ServerState, Software};

use crate::component::controls::Button;
use crate::{component::{instance_list::banner_colors, progress_bar::ProgressBar}, entity::{DataEntities, hosting}, ui::PageType, notifications::notify, icon::UnluckyIcon, png_render_cache};

pub mod account;
pub mod actions;
pub mod addresses;
pub mod application;
mod local_mods;
pub mod import;
pub mod new_server;
mod play;
pub mod backups;
pub mod console;
pub mod files;
pub mod mods;
pub mod players;
pub mod ports;
pub mod resources;
pub mod schedules;
pub mod send;
pub mod server_page;
pub mod settings;
pub mod servers_page;
mod sign_in;
pub mod users;

pub fn state_name(state: ServerState) -> &'static str {
    match state {
        ServerState::Stopped => t::hosting::state::stopped(),
        ServerState::Starting => t::hosting::state::starting(),
        ServerState::Running => t::hosting::state::running(),
        ServerState::Paused => t::hosting::state::paused(),
        ServerState::Sleeping => t::hosting::state::sleeping(),
        ServerState::Stopping => t::hosting::state::stopping(),
        ServerState::Crashed => t::hosting::state::crashed(),
        ServerState::Working => t::hosting::state::working(),
        ServerState::Unknown => t::common::unknown(),
    }
}

fn state_color(state: ServerState, theme: &Theme) -> Hsla {
    match state {
        ServerState::Running | ServerState::Paused => theme.success,
        ServerState::Starting | ServerState::Stopping | ServerState::Working => theme.warning,
        ServerState::Sleeping => theme.primary,
        ServerState::Crashed => theme.danger,
        ServerState::Stopped | ServerState::Unknown => theme.muted_foreground,
    }
}

pub fn state_label(state: ServerState, theme: &Theme) -> Div {
    h_flex().gap_2().flex_none().text_sm().font_weight(FontWeight::MEDIUM)
        .child(div().size_2().flex_none().rounded_full().bg(state_color(state, theme)))
        .child(state_name(state))
}

/// The state on a tinted pill, for places with more things around it
pub fn state_pill(state: ServerState, theme: &Theme) -> Div {
    let color = state_color(state, theme);
    h_flex().h(px(24.)).px_2p5().gap_1p5().flex_none().rounded_full().text_xs().font_weight(FontWeight::SEMIBOLD)
        .bg(color.opacity(0.14)).text_color(color)
        .child(div().size(px(6.)).flex_none().rounded_full().bg(color))
        .child(state_name(state))
}

/// "Fabric 26.4.1"
pub fn software_line(server: &Server) -> String {
    match &server.mc_version {
        Some(version) => format!("{} {version}", server.software.name()),
        None => server.software.name().to_string(),
    }
}

pub fn has_plugins(software: Software) -> bool {
    matches!(software, Software::Paper | Software::Purpur)
}

pub fn server_icon(icon: Option<schema::unique_bytes::UniqueBytes>, size: Pixels, radius: Pixels, cx: &mut App) -> AnyElement {
    if let Some(icon) = icon {
        return png_render_cache::render(icon, cx).size(size).flex_none().rounded(radius).into_any_element();
    }
    let theme = cx.theme();
    h_flex().size(size).flex_none().rounded(radius).items_center().justify_center()
        .bg(theme.primary.opacity(0.14))
        .child(Icon::new(UnluckyIcon::Server).size(size * 0.5).text_color(theme.primary))
        .into_any_element()
}

/// The server's icon, or its first letter on a colour of its own
pub fn server_tile(name: &str, icon: Option<schema::unique_bytes::UniqueBytes>, size: Pixels, radius: Pixels, cx: &mut App) -> AnyElement {
    let letter = name.trim().chars().next().filter(|_| icon.is_none());
    let Some(letter) = letter else {
        return server_icon(icon, size, radius, cx);
    };
    let (from, to) = banner_colors(name);
    h_flex().size(size).flex_none().rounded(radius).items_center().justify_center()
        .bg(linear_gradient(145., linear_color_stop(from, 0.), linear_color_stop(to, 1.)))
        .border_1().border_color(white().opacity(0.14))
        .font_family(crate::interface_config::HEADING_FONT).font_weight(FontWeight::BOLD)
        .text_size(size * 0.46).line_height(size * 0.5).text_color(white().opacity(0.92))
        .child(letter.to_uppercase().to_string())
        .into_any_element()
}

/// The hosting reports in English. A step it adds later is shown as it came.
fn job_text(text: &str) -> SharedString {
    let known = match text {
        "Waking up the backup disk…" => t::hosting::job::waking_disk(),
        "Waiting for other backup work to finish…" => t::hosting::job::waiting_backups(),
        "Backing up…" | "Backing up" => t::hosting::job::backing_up(),
        "Waiting until the server starts…" => t::hosting::job::waiting_start(),
        "Saving the world…" => t::hosting::job::saving_world(),
        "Removing old backups…" | "Cleaning up old backups" => t::hosting::job::removing_old(),
        "Checking the backups…" => t::hosting::job::checking_backups(),
        "Reading the files…" => t::hosting::job::reading_files(),
        "Packing…" => t::hosting::job::packing(),
        "Copying…" => t::hosting::job::copying(),
        "Unpacking…" => t::hosting::job::unpacking(),
        "Putting the files in place…" => t::hosting::job::placing_files(),
        "Starting the server for the first time…" => t::hosting::job::first_start(),
        "Downloading the backup tool…" => t::hosting::job::backup_tool(),
        "Stopping the server…" => t::hosting::job::stopping(),
        "Restoring…" | "Restoring a backup" => t::hosting::job::restoring(),
        "Starting the server…" => t::hosting::job::starting(),
        "Deleting the files…" | "Deleting the server" => t::hosting::job::deleting(),
        "Getting ready to start" | "Getting ready to restart" => t::hosting::job::preparing(),
        _ => {
            let named = |start: &str, end: &str| text.strip_prefix(start).and_then(|rest| rest.strip_suffix(end));
            return if let Some(name) = named("Installing ", ". This can take a few minutes…") {
                t::hosting::job::installing_long(name).into()
            } else if let Some(name) = named("Downloading ", "…") {
                t::hosting::job::downloading(name).into()
            } else if let Some(name) = named("Unpacking ", "…") {
                t::hosting::job::unpacking_named(name).into()
            } else if let Some(name) = named("Installing ", "") {
                t::hosting::job::installing(name).into()
            } else {
                SharedString::new(text)
            };
        },
    };
    known.into()
}

pub fn job_progress(job: &Job, theme: &Theme) -> Div {
    let text = job_text(job.message.as_deref().filter(|message| !message.is_empty()).unwrap_or(&job.title));
    let mut bar = ProgressBar::new();
    if let Some(progress) = job.progress {
        bar.amount = progress.clamp(0., 1.);
    }
    v_flex().w_full().gap_1p5().text_sm().text_color(theme.muted_foreground)
        .child(div().w_full().truncate().child(text))
        .child(bar)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Info,
    Warning,
    Bad,
}

/// A message above the content that stays until it's solved
pub fn notice(tone: Tone, text: impl Into<SharedString>, theme: &Theme) -> Div {
    let (color, icon) = match tone {
        Tone::Info => (theme.primary, UnluckyIcon::Info),
        Tone::Warning => (theme.warning, UnluckyIcon::TriangleAlert),
        Tone::Bad => (theme.danger, UnluckyIcon::TriangleAlert),
    };
    h_flex().w_full().flex_none().gap_3().px_4().py_2p5().rounded(theme.radius_lg).text_sm()
        .bg(color.opacity(0.12)).border_1().border_color(color.opacity(0.4))
        .child(Icon::new(icon).small().flex_none().text_color(color))
        .child(div().flex_1().min_w_0().child(text.into()))
}

/// Asks the hosting and hands the answer back to the page
fn ask<P: 'static, T: serde::de::DeserializeOwned + 'static>(
    data: &DataEntities, method: HostingMethod, path: impl Into<String>, body: Option<String>, window: &mut Window, cx: &mut Context<P>,
    then: impl FnOnce(&mut P, Result<T, HostingError>, &mut Window, &mut Context<P>) + 'static,
) {
    let request = hosting::call::<T>(data.backend_handle.clone(), method, path.into(), body);
    cx.spawn_in(window, async move |page, cx| {
        let answer = request.await;
        _ = page.update_in(cx, |page, window, cx| {
            then(page, answer, window, cx);
            cx.notify();
        });
    }).detach();
}

/// Runs again and again until the page is closed
fn every<P: 'static>(
    interval: std::time::Duration, window: &mut Window, cx: &mut Context<P>, run: impl Fn(&mut P, &mut Window, &mut Context<P>) + 'static,
) -> Task<()> {
    cx.spawn_in(window, async move |page, cx| loop {
        cx.background_executor().timer(interval).await;
        if page.update_in(cx, |page, window, cx| run(page, window, cx)).is_err() {
            return;
        }
    })
}

fn success(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    notify(window, NotificationType::Success, text, cx);
}

/// The way back and a switch between the pages that manage the hosting itself
fn admin_controls(current: PageType) -> impl IntoElement {
    let pages = [
        ("admin-users", PageType::HostingUsers, t::hosting::users::title()),
        ("admin-ports", PageType::HostingPorts, t::hosting::ports::title()),
        ("admin-addresses", PageType::HostingAddresses, t::hosting::addresses::title()),
        ("admin-application", PageType::HostingApplication, t::hosting::application::title()),
    ];
    h_flex().gap_2().child(new_server::back_button()).children(pages.map(|(id, page, title)| {
        let is_current = page == current;
        Button::new(id).small().label(title).selected(is_current).when(!is_current, |button| button.ghost())
            .on_click(move |_, window, cx| if !is_current {
                crate::root::switch_page(page.clone(), &[PageType::Servers], window, cx);
            })
    }))
}

/// The usual question before something that can't be taken back
pub fn confirm(
    title: impl Into<SharedString>, text: impl Into<SharedString>, action: impl Into<SharedString>, danger: bool,
    window: &mut Window, cx: &mut App, run: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (title, text, action) = (title.into(), text.into(), action.into());
    let run = std::rc::Rc::new(run);
    window.open_dialog(cx, move |dialog, _, cx| {
        let run = run.clone();
        dialog.title(title.clone())
            .overlay_closable(false)
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(text.clone()))
            .footer(h_flex().gap_2().w_full()
                .child(Button::new("cancel").flex_1().label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("confirm").flex_1().label(action.clone())
                    .map(|button| if danger { button.danger() } else { button.primary() })
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        run(window, cx);
                    })))
    });
}

pub fn format_memory(megabytes: f64) -> String {
    if megabytes >= 1024. {
        let gigabytes = megabytes / 1024.;
        if (gigabytes - gigabytes.round()).abs() < 0.05 { format!("{gigabytes:.0} GB") } else { format!("{gigabytes:.1} GB") }
    } else {
        format!("{megabytes:.0} MB")
    }
}

pub fn format_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", bytes as f64 / 1024.),
        _ => format_memory(bytes as f64 / 1_048_576.),
    }
}

/// Milliseconds since 1970 as local time
pub fn format_time(at: i64) -> String {
    use chrono::{DateTime, Local};
    let Some(time) = DateTime::from_timestamp_millis(at) else { return String::new() };
    let time = time.with_timezone(&Local);
    if time.date_naive() == Local::now().date_naive() {
        time.format("%H:%M").to_string()
    } else {
        time.format("%Y-%m-%d %H:%M").to_string()
    }
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn format_duration(ms: i64) -> String {
    let minutes = (ms / 60_000).max(0);
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, minutes) => format!("{minutes} min"),
        (0, hours, minutes) => format!("{hours} h {minutes} min"),
        (days, hours, _) => format!("{days} d {hours} h"),
    }
}

pub fn shared(text: &Arc<str>) -> SharedString {
    SharedString::new(text.clone())
}

/// Ask where to put a file of the hosting and download it there. `path` comes after `/api/v1`.
pub fn save_as(backend: BackendHandle, path: String, name: &str, window: &mut Window, cx: &mut App) {
    let directory = directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(|dir| dir.to_path_buf()))
        .unwrap_or_else(std::env::temp_dir);
    let receiver = cx.prompt_for_new_path(&directory, Some(name));
    window.spawn(cx, async move |cx| {
        let Ok(Ok(Some(to))) = receiver.await else { return };
        let answer = hosting::download(backend, path, to.clone()).await;
        _ = cx.update(|window, cx| match answer {
            Ok(()) => {
                let name = to.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                notify(window, NotificationType::Success, t::hosting::saved(&name), cx);
            },
            Err(error) => hosting::show_error(&error, window, cx),
        });
    }).detach();
}

/// A dialog with a form. `run` gets the click and closes the dialog itself when it is done.
pub fn form_footer(action: impl Into<SharedString>, enabled: bool, run: impl Fn(&mut Window, &mut App) + 'static) -> Div {
    h_flex().gap_2().w_full()
        .child(Button::new("cancel").flex_1().label(t::common::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
        .child(Button::new("confirm").flex_1().primary().disabled(!enabled).label(action.into())
            .on_click(move |_, window, cx| run(window, cx)))
}

/// The scrolling body of a tab
pub fn tab_body(id: &'static str) -> Stateful<Div> {
    v_flex().id(id).size_full().overflow_y_scroll().px_6().py_4().gap_4()
}
