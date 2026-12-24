//! Finding the root folder at startup, and moving it when that was requested

use std::{ffi::OsString, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Arc};

use backend::root_folder::{Location, UseLock};
use native_dialog::{DialogBuilder, MessageLevel};

use crate::show_error;

/// `None` if the launcher shouldn't open now. The user knows why
pub fn prepare(location: &Location) -> Option<(Arc<Path>, Option<UseLock>)> {
    // The language from the settings is in the root folder, which isn't known yet
    t::set_lang(&t::Language::System);

    let mut state = match location.load() {
        Ok(state) => state,
        Err(error) => {
            show_error(t::root_move::startup::unreadable(&location.state_file().to_string_lossy(), &error).to_string());
            return None;
        },
    };

    let use_lock = location.lock_for_use();
    if state.has_work() {
        if use_lock.is_none() {
            show_error(t::root_move::startup::in_progress().to_string());
            return None;
        }
        drop(use_lock);
        // A folder that is the current one of a process can't be moved
        if let Some(program_dir) = program_dir() {
            _ = std::env::set_current_dir(program_dir);
        }
        let root = location.root(&state).into();
        let location = location.clone();
        frontend::root_move::run(root, move |progress| location.run(progress), || {
            // It still has to do what this process was asked for, such as starting an instance
            if let Err(error) = start_launcher(std::env::args_os().skip(1)) {
                show_error(error.to_string());
            }
        });
        return None;
    }

    while location.is_missing(&state) {
        let root = location.root(&state);
        if confirm(t::root_move::startup::missing(&root.to_string_lossy()).to_string()) {
            continue;
        }
        if !confirm(t::root_move::startup::start_empty(&location.default_root().to_string_lossy()).to_string()) {
            return None;
        }
        if let Err(error) = location.forget() {
            show_error(frontend::root_move::describe_error(&error).to_string());
            return None;
        }
        state = Default::default();
    }

    let root = location.root(&state);
    _ = std::fs::create_dir_all(&root);
    if !root.is_dir() {
        show_error("Launcher root folder doesn't exist and couldn't be created".into());
        return None;
    }

    backend::root_folder::init(location.clone());
    Some((root.into(), use_lock))
}

/// Starts the process that moves the folder, if the user asked for it. Called when this process is about to end
pub fn start_requested_move(location: &Location) {
    if !location.load().is_ok_and(|state| state.has_work()) {
        return;
    }
    if let Err(error) = start_launcher(std::iter::empty()) {
        // It's written down, so it happens the next time the user opens the launcher
        log::error!("Unable to restart to move the root folder: {error}");
    }
}

fn program() -> std::io::Result<PathBuf> {
    // The path of the running program is inside a temporary mount for an AppImage
    match std::env::var_os("APPIMAGE") {
        Some(app_image) => Ok(app_image.into()),
        None => std::env::current_exe(),
    }
}

fn program_dir() -> Option<PathBuf> {
    Some(program().ok()?.parent()?.to_path_buf())
}

fn start_launcher(args: impl Iterator<Item = OsString>) -> std::io::Result<()> {
    let mut command = Command::new(program()?);
    if let Some(program_dir) = program_dir() {
        command.current_dir(program_dir);
    }
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}

fn confirm(text: String) -> bool {
    DialogBuilder::message()
        .set_level(MessageLevel::Warning)
        .set_title("Unlucky Launcher")
        .set_text(text)
        .confirm()
        .show()
        .unwrap_or(false)
}
