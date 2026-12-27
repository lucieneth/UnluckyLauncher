//! The window that is open instead of the launcher while the root folder is being moved

use std::{path::Path, sync::Arc, time::Duration};

use bridge::root_move::{RootMoveError, RootMoveProgress, RootMoveStage, RootMoveWarning};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Root, button::ButtonVariants, h_flex, scroll::ScrollableElement, v_flex};
use tokio::sync::oneshot::{self, error::TryRecvError};

use crate::component::controls::Button;
use crate::{Assets, component::{error_alert::ErrorAlert, pack_contents::hint, progress_bar::ProgressBar}, pages::syncing_page::format_size};

type MoveResult = Result<Vec<RootMoveWarning>, RootMoveError>;

pub fn describe_error(error: &RootMoveError) -> SharedString {
    match error {
        RootMoveError::SameFolder => t::root_move::error::same_folder().into(),
        RootMoveError::InsideCurrent => t::root_move::error::inside_current().into(),
        RootMoveError::InsideProgram => t::root_move::error::inside_program().into(),
        RootMoveError::NotEmpty(path) => t::root_move::error::not_empty(&path.to_string_lossy()).into(),
        RootMoveError::NotWritable(error) => t::root_move::error::not_writable(error).into(),
        RootMoveError::LinksUnsupported => t::root_move::error::links_unsupported().into(),
        RootMoveError::NotEnoughSpace { needed, free } => {
            t::root_move::error::not_enough_space(&format_size(*needed), &format_size(*free)).into()
        },
        RootMoveError::InstanceRunning => t::root_move::error::instance_running().into(),
        RootMoveError::InUse(path) => t::root_move::error::in_use(path).into(),
        RootMoveError::LauncherStillRunning => t::root_move::error::launcher_still_running().into(),
        RootMoveError::Cancelled => t::root_move::error::cancelled().into(),
        RootMoveError::Other(error) => SharedString::new(error.as_str()),
    }
}

fn describe_warning(warning: &RootMoveWarning) -> SharedString {
    match warning {
        RootMoveWarning::OldFolderLeft { path, error } => t::root_move::warning::old_folder_left(&path.to_string_lossy(), error),
        RootMoveWarning::LinkNotUpdated { path, error } => t::root_move::warning::link_not_updated(&path.to_string_lossy(), error),
        RootMoveWarning::FileNotUpdated { path, error } => t::root_move::warning::file_not_updated(&path.to_string_lossy(), error),
    }.into()
}

fn describe_stage(stage: RootMoveStage) -> SharedString {
    match stage {
        RootMoveStage::Waiting => t::root_move::stage::waiting().into(),
        RootMoveStage::Moving => t::root_move::stage::moving().into(),
        RootMoveStage::Copying { done, total } => t::root_move::stage::copying(&format_size(done), &format_size(total)).into(),
        RootMoveStage::Checking => t::root_move::stage::checking().into(),
        RootMoveStage::Updating => t::root_move::stage::updating().into(),
        RootMoveStage::RemovingOld => t::root_move::stage::removing_old().into(),
    }
}

struct RootMoveWindow {
    progress: Arc<RootMoveProgress>,
    result: Option<MoveResult>,
    open_launcher: fn(),
}

impl RootMoveWindow {
    fn finish(&mut self, result: MoveResult, cx: &mut Context<Self>) {
        match result {
            // Nothing the user has to know about
            Ok(warnings) if warnings.is_empty() => self.open_launcher(cx),
            Err(RootMoveError::Cancelled) => self.open_launcher(cx),
            result => {
                self.result = Some(result);
                cx.notify();
            },
        }
    }

    fn open_launcher(&self, cx: &mut App) {
        (self.open_launcher)();
        cx.quit();
    }
}

impl Render for RootMoveWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.result {
            None => {
                let stage = self.progress.stage();
                let cancelled = self.progress.is_cancelled();
                let mut progress_bar = ProgressBar::new();
                progress_bar.amount = match stage {
                    RootMoveStage::Waiting | RootMoveStage::Moving => 0.0,
                    RootMoveStage::Copying { done, total } => done as f32 / total.max(1) as f32,
                    RootMoveStage::Checking | RootMoveStage::Updating | RootMoveStage::RemovingOld => 1.0,
                };
                v_flex()
                    .size_full()
                    .gap_3()
                    .child(div().text_lg().child(t::root_move::title()))
                    .child(hint(describe_stage(stage), cx))
                    .child(progress_bar)
                    .when(matches!(stage, RootMoveStage::Waiting | RootMoveStage::Copying { .. }), |this| {
                        this.child(div().flex_1()).child(h_flex().justify_end().child(Button::new("cancel")
                            .label(t::common::cancel())
                            .loading(cancelled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.progress.cancel();
                                cx.notify();
                            }))))
                    })
            },
            Some(result) => {
                let message = match result {
                    Ok(warnings) => v_flex()
                        .gap_2()
                        .child(div().child(t::root_move::moved_with_warnings()))
                        .children(warnings.iter().map(|warning| hint(describe_warning(warning), cx)))
                        .into_any_element(),
                    Err(error) => ErrorAlert::new(t::root_move::failed().into(), describe_error(error)).into_any_element(),
                };
                v_flex()
                    .size_full()
                    .gap_3()
                    .child(div().flex_1().min_h_0().child(v_flex().size_full().child(message).overflow_y_scrollbar()))
                    .child(h_flex().justify_end().child(Button::new("open-launcher")
                        .primary()
                        .label(t::root_move::open_launcher())
                        .on_click(cx.listener(|this, _, _, cx| this.open_launcher(cx)))))
            },
        };

        div().size_full().p_4().bg(cx.theme().background).text_color(cx.theme().foreground).child(content)
    }
}

/// Runs `work` on another thread and shows how far it is. `root_folder` is only used to look like the launcher.
/// `open_launcher` starts the launcher again, it's called right before this process should end.
pub fn run(root_folder: Arc<Path>, work: impl FnOnce(&RootMoveProgress) -> MoveResult + Send + 'static, open_launcher: fn()) {
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        crate::init_appearance(root_folder, cx);

        let progress = Arc::new(RootMoveProgress::default());
        let (sender, mut receiver) = oneshot::channel();
        std::thread::spawn({
            let progress = progress.clone();
            move || _ = sender.send(work(&progress))
        });

        let view = cx.new(|_| RootMoveWindow { progress: progress.clone(), result: None, open_launcher });

        let window = cx.open_window(WindowOptions {
            app_id: Some("UnluckyLauncher".into()),
            titlebar: Some(TitlebarOptions {
                title: Some("Unlucky Launcher".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(520.), px(230.)), cx))),
            window_decorations: Some(WindowDecorations::Server),
            is_resizable: false,
            ..Default::default()
        }, {
            let view = view.clone();
            move |window, cx| {
                window.on_window_should_close(cx, {
                    let view = view.clone();
                    move |_, cx| {
                        if view.read(cx).result.is_some() {
                            cx.quit();
                            return true;
                        }
                        // The window closes once the thread is done, killing it would leave the move half done
                        progress.cancel();
                        false
                    }
                });
                window.activate_window();
                cx.new(|cx| Root::new(view, window, cx))
            }
        });
        if let Err(error) = window {
            // The move doesn't depend on the window
            log::error!("Unable to show the progress of the move: {error}");
        }

        cx.spawn(async move |cx| {
            loop {
                let result = match receiver.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Closed) => Err(RootMoveError::Other("The move stopped unexpectedly".into())),
                    Err(TryRecvError::Empty) => {
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                        view.update(cx, |_, cx| cx.notify());
                        continue;
                    },
                };
                view.update(cx, |view, cx| view.finish(result, cx));
                break;
            }
        }).detach();
    });
}
