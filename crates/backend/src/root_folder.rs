//! Where the root folder is, and moving it somewhere else
//!
//! A running launcher has files in its root folder open all the time, so it can't move the folder itself.
//! It only writes the move down (see [`Location`]) and restarts. The new process moves the folder before
//! anything else is loaded. Every step is written down before it's needed, so a move that was
//! interrupted continues the next time the launcher starts.

use std::{fs::{File, Metadata, OpenOptions}, io::{ErrorKind, Read, Write}, path::{Component, Path, PathBuf}, time::{Duration, Instant}};

use bridge::root_move::{RootMoveError, RootMovePlan, RootMoveProgress, RootMoveStage, RootMoveWarning};
use once_cell::sync::OnceCell;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::{fs::{FileMetadata, HardLinkId}, syncing::linking};

const FOLDER_NAME: &str = "UnluckyLauncher";
const STATE_FILE: &str = "UnluckyLauncher.location.json";
const LOCK_FILE: &str = "UnluckyLauncher.move.lock";

/// Free space that has to be left after copying
const SPARE_SPACE: u64 = 100 * 1024 * 1024;

/// Files larger than this are copied in parts of [`COPY_BUFFER`]
const LARGE_FILE: u64 = 16 * 1024 * 1024;
const COPY_BUFFER: usize = 4 * 1024 * 1024;
/// Otherwise the system only remembers the data at first and the progress stops at the end while it's really written
const SYNC_EVERY: usize = 64 * 1024 * 1024;

static LOCATION: OnceCell<Location> = OnceCell::new();

/// Remembers the location for the backend. The root folder itself can't say where it is
pub fn init(location: Location) {
    _ = LOCATION.set(location);
}

pub(crate) fn location() -> Result<&'static Location, RootMoveError> {
    LOCATION.get().ok_or_else(|| RootMoveError::Other("The location of the root folder isn't known".into()))
}

#[derive(Debug, Clone)]
pub struct Location {
    state_file: PathBuf,
    lock_file: PathBuf,
    default_root: PathBuf,
    program_dir: Option<PathBuf>,
    /// Behave like the new folder is on another drive
    #[cfg(test)]
    always_copy: bool,
}

/// Contents of `UnluckyLauncher.location.json`. The file only exists if there is something to remember
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Where the root folder is, unless it's in the default place
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<PathBuf>,
    /// A move that was requested, but isn't done
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<Pending>,
    /// The folder has been moved, but what refers to it may not be updated yet
    #[serde(skip_serializing_if = "Option::is_none")]
    finish: Option<Finish>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Pending {
    from: PathBuf,
    to: PathBuf,
    /// Where files are copied to before they're all there
    #[serde(default, skip_serializing_if = "Option::is_none")]
    partial: Option<PathBuf>,
    /// Everything has been copied and checked, only `partial` has to be renamed
    #[serde(default)]
    copied: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Finish {
    from: PathBuf,
    to: PathBuf,
    /// The folder was copied, so the old one has to be deleted
    delete_from: bool,
}

impl State {
    pub fn has_work(&self) -> bool {
        self.pending.is_some() || self.finish.is_some()
    }
}

/// Keeps other processes from moving the root folder for as long as it exists
pub struct UseLock(#[allow(dead_code, reason = "only held")] File);

impl Location {
    /// `program_dir` is where the launcher itself is installed, the root folder can't be moved into that
    pub fn new(data_dir: &Path, program_dir: Option<&Path>) -> Self {
        Self {
            state_file: data_dir.join(STATE_FILE),
            lock_file: data_dir.join(LOCK_FILE),
            default_root: data_dir.join(FOLDER_NAME),
            program_dir: program_dir.map(Path::to_path_buf),
            #[cfg(test)]
            always_copy: false,
        }
    }

    pub fn state_file(&self) -> &Path {
        &self.state_file
    }

    pub fn default_root(&self) -> &Path {
        &self.default_root
    }

    /// An unreadable file is an error, the launcher would look empty if it used the default folder instead
    pub fn load(&self) -> Result<State, String> {
        let content = match std::fs::read(&self.state_file) {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(State::default()),
            Err(error) => return Err(error.to_string()),
        };
        serde_json::from_slice(&content).map_err(|error| error.to_string())
    }

    fn save(&self, state: &State) -> Result<(), RootMoveError> {
        let result = if *state == State::default() {
            crate::fs::remove_file_if_exists(&self.state_file)
        } else {
            serde_json::to_vec_pretty(state)
                .map_err(std::io::Error::from)
                .and_then(|content| crate::fs::write_safe(&self.state_file, &content))
        };
        result.map_err(|error| RootMoveError::Other(format!("{}: {error}", self.state_file.display())))
    }

    pub fn root(&self, state: &State) -> PathBuf {
        state.location.clone().unwrap_or_else(|| self.default_root.clone())
    }

    /// The folder was moved somewhere that isn't there now, like a drive that isn't connected
    pub fn is_missing(&self, state: &State) -> bool {
        state.location.as_ref().is_some_and(|location| !location.is_dir())
    }

    /// Go back to the default place without touching the folder that was used until now
    pub fn forget(&self) -> Result<(), RootMoveError> {
        if is_link(&self.default_root) && !self.default_root.is_dir() {
            remove_any_link(&self.default_root)
                .map_err(|error| RootMoveError::Other(format!("{}: {error}", self.default_root.display())))?;
        }
        self.save(&State::default())
    }

    fn open_lock(&self) -> std::io::Result<File> {
        OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.lock_file)
    }

    /// `None` if another process is moving the folder right now
    pub fn lock_for_use(&self) -> Option<UseLock> {
        let file = match self.open_lock() {
            Ok(file) => file,
            Err(error) => {
                log::warn!("Unable to open {:?}: {error}", self.lock_file);
                return None;
            },
        };
        // The process that moved the folder may still be closing
        for _ in 0..20 {
            if file.try_lock_shared().is_ok() {
                return Some(UseLock(file));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }

    fn lock_for_move(&self, progress: &RootMoveProgress, timeout: Duration) -> Result<File, RootMoveError> {
        let file = self.open_lock()
            .map_err(|error| RootMoveError::Other(format!("{}: {error}", self.lock_file.display())))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::Error(error)) => {
                    return Err(RootMoveError::Other(format!("{}: {error}", self.lock_file.display())));
                },
                Err(std::fs::TryLockError::WouldBlock) => {},
            }
            if progress.is_cancelled() {
                return Err(RootMoveError::Cancelled);
            }
            if start.elapsed() > timeout {
                return Err(RootMoveError::LauncherStillRunning);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn is_link_to_root(&self, path: &Path, root: &Path) -> bool {
        same_path(path, &self.default_root) && is_link(path) && leads_to(path, root)
    }

    /// Check if the current root folder can be moved to the folder the user picked
    pub fn plan(&self, picked: &Path) -> Result<RootMovePlan, RootMoveError> {
        let other = |path: &Path, error: std::io::Error| RootMoveError::Other(format!("{}: {error}", path.display()));

        let state = self.load().map_err(RootMoveError::Other)?;
        // The root folder can be a link that the user made. What has to be moved is the folder behind it
        let root = self.root(&state);
        let from = resolve(&root).map_err(|error| other(&root, error))?;

        let mut picked = strip_verbatim(&std::path::absolute(picked).map_err(|error| other(picked, error))?);
        let to = if self.is_link_to_root(&picked, &from) {
            picked
        } else {
            if is_link(&picked) {
                picked = resolve(&picked).map_err(|error| other(&picked, error))?;
            }
            if leads_to(&picked, &from) {
                return Err(RootMoveError::SameFolder);
            }
            let use_directly = match picked.symlink_metadata() {
                Ok(metadata) => metadata.is_dir() && picked.parent().is_some() && is_empty_dir(&picked),
                Err(error) if error.kind() == ErrorKind::NotFound => picked.parent().is_some(),
                Err(error) => return Err(other(&picked, error)),
            };
            if use_directly { picked } else { picked.join(FOLDER_NAME) }
        };

        let (existing, resolved_to) = resolve_future(&to).map_err(|error| other(&to, error))?;
        if !self.is_link_to_root(&to, &from) {
            if same_path(&resolved_to, &from) {
                return Err(RootMoveError::SameFolder);
            }
            match to.symlink_metadata() {
                Ok(metadata) if !metadata.is_dir() || !is_empty_dir(&to) => return Err(RootMoveError::NotEmpty(to)),
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(other(&to, error)),
                _ => {},
            }
            if strip_prefix(&resolved_to, &from).is_some() {
                return Err(RootMoveError::InsideCurrent);
            }
            if let Some(program_dir) = self.program_dir.as_ref().and_then(|dir| resolve(dir).ok())
                && strip_prefix(&resolved_to, &program_dir).is_some()
            {
                return Err(RootMoveError::InsideProgram);
            }
        }

        // For a link the ancestor is the folder that contains it, not the current root folder
        let test_in = if self.is_link_to_root(&to, &from) {
            to.parent().unwrap_or(&existing).to_path_buf()
        } else {
            existing
        };
        let same_drive = test_destination(&from, &test_in)?;
        let copy_bytes = if same_drive {
            None
        } else {
            let bytes = Tree::scan(&from, &|| false).map_err(|error| other(&from, error))?.bytes;
            let needed = bytes.saturating_add(SPARE_SPACE);
            if let Some(free) = free_space(&test_in) && free < needed {
                return Err(RootMoveError::NotEnoughSpace { needed, free });
            }
            Some(bytes)
        };

        Ok(RootMovePlan { from, to, copy_bytes })
    }

    /// Write the move down, it happens once the launcher has been restarted
    pub fn request(&self, plan: &RootMovePlan) -> Result<(), RootMoveError> {
        let mut state = self.load().map_err(RootMoveError::Other)?;
        state.pending = Some(Pending {
            from: plan.from.clone(),
            to: plan.to.clone(),
            partial: None,
            copied: false,
        });
        self.save(&state)
    }

    /// Do whatever is written down. Without an error the root folder is in its new place.
    pub fn run(&self, progress: &RootMoveProgress) -> Result<Vec<RootMoveWarning>, RootMoveError> {
        let _lock = self.lock_for_move(progress, Duration::from_secs(60)).inspect_err(|_| {
            // Otherwise the launcher would try again and again if it can't get the lock
            if let Ok(mut state) = self.load() && state.pending.as_ref().is_some_and(|pending| pending.partial.is_none()) {
                state.pending = None;
                _ = self.save(&state);
            }
        })?;

        // Another process could have done the work while this one was waiting
        let mut state = self.load().map_err(RootMoveError::Other)?;

        if let Some(pending) = state.pending.clone() {
            let (from, to) = (pending.from.clone(), pending.to.clone());
            match self.transfer(&mut state, pending, progress) {
                Ok(delete_from) => {
                    state.location = (!same_path(&to, &self.default_root)).then(|| to.clone());
                    state.pending = None;
                    state.finish = Some(Finish { from, to, delete_from });
                    self.save(&state)?;
                },
                Err(error) => {
                    state.pending = None;
                    self.save(&state)?;
                    return Err(error);
                },
            }
        }

        let mut warnings = Vec::new();
        if let Some(finish) = state.finish.take() {
            self.finish(&finish, progress, &mut warnings);
            self.save(&state)?;
        }
        Ok(warnings)
    }

    /// Returns whether the old folder is still there and has to be deleted
    fn transfer(&self, state: &mut State, mut pending: Pending, progress: &RootMoveProgress) -> Result<bool, RootMoveError> {
        let (from, to) = (pending.from.clone(), pending.to.clone());

        // Continue a move that was interrupted
        if let Some(partial) = &pending.partial {
            if pending.copied {
                if partial.symlink_metadata().is_ok() {
                    self.put_in_place(partial, &from, &to)?;
                    return Ok(true);
                } else if to.is_dir() && !is_link(&to) {
                    return Ok(true);
                }
            }
            remove_dir(partial).map_err(|error| in_use(partial, &error))?;
            pending.partial = None;
            pending.copied = false;
        }
        if !from.is_dir() {
            return if to.is_dir() && !is_link(&to) {
                Ok(false)
            } else {
                Err(RootMoveError::Other(format!("{}: {}", from.display(), std::io::Error::from(ErrorKind::NotFound))))
            };
        }
        if progress.is_cancelled() {
            return Err(RootMoveError::Cancelled);
        }

        progress.set_stage(RootMoveStage::Moving);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|error| RootMoveError::NotWritable(error.to_string()))?;
        }
        #[cfg(test)]
        let try_rename = !self.always_copy;
        #[cfg(not(test))]
        let try_rename = true;
        if try_rename {
            match self.put_in_place(&from, &from, &to) {
                Err(PutError::OtherDrive) => {},
                result => return result.map(|()| false).map_err(RootMoveError::from),
            }
        }

        let partial = crate::fs::temp_sibling(&to);
        pending.partial = Some(partial.clone());
        state.pending = Some(pending.clone());
        self.save(state)?;

        let result = copy_tree(&from, &partial, progress).and_then(|()| {
            pending.copied = true;
            state.pending = Some(pending);
            self.save(state)?;
            self.put_in_place(&partial, &from, &to).map_err(RootMoveError::from)
        });
        match result {
            Ok(()) => Ok(true),
            Err(error) => {
                _ = remove_dir(&partial);
                Err(error)
            },
        }
    }

    /// Rename `folder` to `to`, which can be an empty folder or the link that leads to the root folder
    fn put_in_place(&self, folder: &Path, root: &Path, to: &Path) -> Result<(), PutError> {
        let failed = |path: &Path, error: std::io::Error| match error.kind() {
            ErrorKind::CrossesDevices => PutError::OtherDrive,
            _ => PutError::Failed(in_use(path, &error)),
        };

        let was_link = self.is_link_to_root(to, root);
        let was_folder = !was_link && to.symlink_metadata().is_ok();
        if was_link {
            remove_any_link(to).map_err(|error| failed(to, error))?;
        } else if was_folder {
            std::fs::remove_dir(to).map_err(|error| match error.kind() {
                ErrorKind::DirectoryNotEmpty | ErrorKind::NotADirectory => PutError::Failed(RootMoveError::NotEmpty(to.into())),
                _ => failed(to, error),
            })?;
        }

        // Antivirus programs and the search index open files for a moment
        let start = Instant::now();
        let result = loop {
            match std::fs::rename(folder, to) {
                Err(error) if is_sharing_problem(&error) && start.elapsed() < sharing_timeout() => {
                    std::thread::sleep(Duration::from_millis(200));
                },
                result => break result,
            }
        };
        result.map_err(|error| {
            if was_link {
                _ = linking::link_dir(root, to);
            } else if was_folder {
                _ = std::fs::create_dir(to);
            }
            failed(folder, error)
        })
    }

    /// Update everything that refers to the old folder. This can run again if it was interrupted
    fn finish(&self, finish: &Finish, progress: &RootMoveProgress, warnings: &mut Vec<RootMoveWarning>) {
        let Finish { from, to, delete_from } = finish;
        progress.set_stage(RootMoveStage::Updating);

        // Until now the default folder could have been a link to the old one
        let mut old = vec![from.clone()];
        if !same_path(&self.default_root, from) && !same_path(&self.default_root, to)
            && std::fs::read_link(&self.default_root)
                .is_ok_and(|target| same_path(&strip_verbatim(&target), from) || same_path(&strip_verbatim(&target), to))
        {
            old.push(self.default_root.clone());
        }

        let moved = Moved { from, to, old: &old };
        moved.update_links(to, true, warnings);
        moved.update_json_files(to, warnings);
        for folder in moved.outside_folders() {
            moved.update_links(&folder, false, warnings);
        }
        for instance in read_dir_paths(&to.join("instances")) {
            if instance.is_dir() {
                moved.update_json_files(&instance, warnings);
            }
        }

        if *delete_from && to.is_dir() && !same_path(from, to) {
            progress.set_stage(RootMoveStage::RemovingOld);
            if let Err(error) = remove_dir(from) {
                warnings.push(RootMoveWarning::OldFolderLeft { path: from.clone(), error: error.to_string() });
            }
        }

        // Mod configs and older launchers can still have the default path in them
        if !same_path(&self.default_root, to) {
            let is_free = match self.default_root.symlink_metadata() {
                Ok(_) => is_link(&self.default_root) && !leads_to(&self.default_root, to),
                Err(error) => error.kind() == ErrorKind::NotFound,
            };
            if is_free && let Err(error) = replace_link(&self.default_root, &|temp| linking::link_dir(to, temp)) {
                warnings.push(RootMoveWarning::LinkNotUpdated { path: self.default_root.clone(), error: error.to_string() });
            }
        }
    }
}

enum PutError {
    OtherDrive,
    Failed(RootMoveError),
}

impl From<PutError> for RootMoveError {
    fn from(error: PutError) -> Self {
        match error {
            PutError::OtherDrive => RootMoveError::Other(std::io::Error::from(ErrorKind::CrossesDevices).to_string()),
            PutError::Failed(error) => error,
        }
    }
}

fn is_sharing_problem(error: &std::io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

fn sharing_timeout() -> Duration {
    if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(10) }
}

fn in_use(path: &Path, error: &std::io::Error) -> RootMoveError {
    let message = format!("{}: {error}", path.display());
    if is_sharing_problem(error) { RootMoveError::InUse(message) } else { RootMoveError::Other(message) }
}

/// A folder has been moved, and `old` are the paths it was known by
struct Moved<'a> {
    from: &'a Path,
    to: &'a Path,
    old: &'a [PathBuf],
}

impl Moved<'_> {
    fn new_path(&self, path: &Path) -> Option<PathBuf> {
        let path = strip_verbatim(path);
        self.old.iter().find_map(|old| {
            let rest = strip_prefix(&path, old)?;
            Some(if rest.as_os_str().is_empty() { self.to.to_path_buf() } else { self.to.join(rest) })
        })
    }

    /// Where a link has to lead now, if that changed
    fn new_target(&self, link: &Path, target: &Path, was_moved: bool) -> Option<PathBuf> {
        if target.has_root() || strip_verbatim(target).is_absolute() {
            return self.new_path(target);
        }
        if !was_moved {
            // It's outside of the folder, so where it leads didn't change unless that was inside
            return self.new_path(&normalize(&link.parent()?.join(target)));
        }
        let old_link = self.from.join(link.strip_prefix(self.to).ok()?);
        let old_target = normalize(&old_link.parent()?.join(target));
        // Relative links between two files in the folder still work
        strip_prefix(&old_target, self.from).is_none().then_some(old_target)
    }

    fn update_links(&self, folder: &Path, was_moved: bool, warnings: &mut Vec<RootMoveWarning>) {
        let result = walk(folder, &mut |path, metadata| {
            if !metadata.is_symlink() {
                return Ok(());
            }
            let result = LinkKind::of(path, metadata).and_then(|kind| {
                let target = std::fs::read_link(path)?;
                match self.new_target(path, &target, was_moved) {
                    Some(target) => replace_link(path, &|temp| kind.create(&target, temp)),
                    None => Ok(()),
                }
            });
            if let Err(error) = result {
                warnings.push(RootMoveWarning::LinkNotUpdated { path: path.into(), error: error.to_string() });
            }
            Ok(())
        });
        if let Err(error) = result {
            warnings.push(RootMoveWarning::LinkNotUpdated { path: folder.into(), error: error.to_string() });
        }
    }

    /// Instances (or their .minecraft) that were relocated, their synced folders lead into the root folder
    fn outside_folders(&self) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = Vec::new();
        for instance in read_dir_paths(&self.to.join("instances")) {
            for path in [instance.join(".minecraft"), instance] {
                if is_link(&path) && let Ok(target) = resolve(&path) && target.is_dir()
                    && strip_prefix(&target, self.to).is_none() && !folders.contains(&target)
                {
                    folders.push(target);
                }
            }
        }
        folders
    }

    fn update_json_files(&self, folder: &Path, warnings: &mut Vec<RootMoveWarning>) {
        for path in read_dir_paths(folder) {
            if path.extension().is_none_or(|extension| extension != "json") || !path.is_file() {
                continue;
            }
            let result = std::fs::read(&path).and_then(|content| {
                let Ok(content) = String::from_utf8(content) else {
                    return Ok(());
                };
                match self.update_json(&content) {
                    Some(content) => crate::fs::write_safe(&path, content.as_bytes()),
                    None => Ok(()),
                }
            });
            if let Err(error) = result {
                warnings.push(RootMoveWarning::FileNotUpdated { path, error: error.to_string() });
            }
        }
    }

    /// Replaces the old paths in all strings and keys. Everything else stays exactly the way it is
    fn update_json(&self, json: &str) -> Option<String> {
        let mut result = String::new();
        let mut copied_to = 0;
        let mut position = 0;
        while let Some(start) = json[position..].find('"').map(|offset| position + offset) {
            let mut end = start + 1;
            loop {
                match json.as_bytes().get(end)? {
                    b'"' => break,
                    b'\\' => end += 2,
                    _ => end += 1,
                }
            }
            end += 1;

            if let Ok(text) = serde_json::from_str::<String>(&json[start..end]) && let Some(text) = self.update_text(&text) {
                result.push_str(&json[copied_to..start]);
                result.push_str(&serde_json::to_string(&text).ok()?);
                copied_to = end;
            }
            position = end;
        }
        (copied_to > 0).then(|| result + &json[copied_to..])
    }

    fn update_text(&self, text: &str) -> Option<String> {
        let to = self.to.to_str()?;
        let mut result = String::new();
        let mut copied_to = 0;
        let mut previous: Option<char> = None;
        let mut position = 0;
        while let Some(char) = text[position..].chars().next() {
            let length = if previous.is_some_and(|previous| previous.is_alphanumeric()) {
                None
            } else {
                self.old.iter().filter_map(|old| path_length_at_start(&text[position..], old.to_str()?)).max()
            };
            if let Some(length) = length {
                let found = &text[position..position + length];
                result.push_str(&text[copied_to..position]);
                if cfg!(windows) && found.contains('/') {
                    result.push_str(&to.replace('\\', "/"));
                } else {
                    result.push_str(to);
                }
                position += length;
                copied_to = position;
                previous = found.chars().last();
            } else {
                position += char.len_utf8();
                previous = Some(char);
            }
        }
        (copied_to > 0).then(|| result + &text[copied_to..])
    }
}

/// If `text` starts with `path` (and not with a folder that only starts with the same name), returns its length
fn path_length_at_start(text: &str, path: &str) -> Option<usize> {
    let mut rest = text.chars();
    for expected in path.chars() {
        let actual = rest.next()?;
        let is_same = if cfg!(windows) {
            (matches!(actual, '/' | '\\') && matches!(expected, '/' | '\\')) || actual.to_lowercase().eq(expected.to_lowercase())
        } else {
            actual == expected
        };
        if !is_same {
            return None;
        }
    }
    let ends_here = match rest.clone().next() {
        None | Some('/' | '\\' | '"' | '\'' | ';' | ',') => true,
        Some(':') => cfg!(unix),
        Some(_) => false,
    };
    ends_here.then(|| text.len() - rest.as_str().len())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkKind {
    #[cfg(windows)]
    Junction,
    #[cfg(windows)]
    Directory,
    File,
}

impl LinkKind {
    #[cfg(windows)]
    fn of(path: &Path, metadata: &Metadata) -> std::io::Result<Self> {
        use std::os::windows::fs::FileTypeExt;
        Ok(if junction::exists(path)? {
            Self::Junction
        } else if metadata.file_type().is_symlink_dir() {
            Self::Directory
        } else {
            Self::File
        })
    }

    #[cfg(unix)]
    fn of(_path: &Path, _metadata: &Metadata) -> std::io::Result<Self> {
        Ok(Self::File)
    }

    #[cfg(windows)]
    fn create(self, target: &Path, link: &Path) -> std::io::Result<()> {
        match self {
            Self::Junction => linking::link_dir(&strip_verbatim(target), link),
            // Symlinks need developer mode or an administrator
            Self::Directory => std::os::windows::fs::symlink_dir(target, link).or_else(|error| {
                if target.is_absolute() { linking::link_dir(&strip_verbatim(target), link) } else { Err(error) }
            }),
            Self::File => std::os::windows::fs::symlink_file(target, link),
        }
    }

    #[cfg(unix)]
    fn create(self, target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|metadata| metadata.is_symlink())
}

/// This removes only the link, not what it leads to
fn remove_any_link(link: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if link.symlink_metadata()?.file_type().is_symlink_dir() {
            return std::fs::remove_dir(link);
        }
    }
    std::fs::remove_file(link)
}

/// Create a link with `create` at a temporary path, then replace the one at `link`, if there is one
fn replace_link(link: &Path, create: &dyn Fn(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let temp = crate::fs::temp_sibling(link);
    create(&temp)?;

    let result = (|| {
        if !is_link(link) {
            return std::fs::rename(&temp, link);
        }
        let old = crate::fs::temp_sibling(link);
        std::fs::rename(link, &old)?;
        if let Err(error) = std::fs::rename(&temp, link) {
            _ = std::fs::rename(&old, link);
            return Err(error);
        }
        remove_any_link(&old)
    })();
    if result.is_err() {
        _ = remove_any_link(&temp);
    }
    result
}

/// Call `visit` for everything in a folder, without following links. Folders come before what's in them
fn walk(root: &Path, visit: &mut dyn FnMut(&Path, &Metadata) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = std::fs::read_dir(&folder).and_then(|entries| entries.collect::<Result<Vec<_>, _>>());
        for entry in entries.map_err(|error| with_path(&folder, error))? {
            let path = entry.path();
            // Not the entry's own metadata, Windows doesn't keep that up to date for hard links
            let metadata = path.symlink_metadata().map_err(|error| with_path(&path, error))?;
            visit(&path, &metadata)?;
            if metadata.is_dir() {
                folders.push(path);
            }
        }
    }
    Ok(())
}

fn with_path(path: &Path, error: std::io::Error) -> std::io::Error {
    std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// Everything that has to be copied
#[derive(Default)]
struct Tree {
    folders: Vec<(PathBuf, Metadata)>,
    files: Vec<(PathBuf, Metadata)>,
    links: Vec<(PathBuf, LinkKind)>,
    /// The first file of those that share their content, and the others
    hard_links: Vec<(PathBuf, PathBuf)>,
    bytes: u64,
}

impl Tree {
    fn scan(root: &Path, is_cancelled: &dyn Fn() -> bool) -> std::io::Result<Self> {
        let mut tree = Self::default();
        let mut shared: FxHashMap<HardLinkId, PathBuf> = FxHashMap::default();
        walk(root, &mut |path, metadata| {
            if is_cancelled() {
                return Err(ErrorKind::Interrupted.into());
            }
            if metadata.is_symlink() {
                tree.links.push((path.into(), LinkKind::of(path, metadata).map_err(|error| with_path(path, error))?));
            } else if metadata.is_dir() {
                tree.folders.push((path.into(), metadata.clone()));
            } else if metadata.is_file() {
                if let Some(id) = FileMetadata::new(path).ok().and_then(|metadata| metadata.hard_link_id()) {
                    if let Some(first) = shared.get(&id) {
                        tree.hard_links.push((first.clone(), path.into()));
                        return Ok(());
                    }
                    shared.insert(id, path.into());
                }
                tree.bytes += metadata.len();
                tree.files.push((path.into(), metadata.clone()));
            }
            // Sockets and pipes only exist while something is running
            Ok(())
        })?;
        Ok(tree)
    }
}

fn copy_tree(from: &Path, to: &Path, progress: &RootMoveProgress) -> Result<(), RootMoveError> {
    let failed = |path: &Path, error: std::io::Error| match error.kind() {
        ErrorKind::Interrupted => RootMoveError::Cancelled,
        _ => in_use(path, &error),
    };
    let target = |path: &Path| to.join(path.strip_prefix(from).unwrap_or(path));

    let tree = Tree::scan(from, &|| progress.is_cancelled()).map_err(|error| match error.kind() {
        ErrorKind::Interrupted => RootMoveError::Cancelled,
        _ => RootMoveError::Other(error.to_string()),
    })?;
    let total = tree.bytes;
    if let Some(parent) = to.parent() && let Some(free) = free_space(parent) && free < total {
        return Err(RootMoveError::NotEnoughSpace { needed: total, free });
    }
    progress.set_stage(RootMoveStage::Copying { done: 0, total });

    std::fs::create_dir(to).map_err(|error| failed(to, error))?;
    for (folder, _) in &tree.folders {
        let target = target(folder);
        std::fs::create_dir(&target).map_err(|error| failed(&target, error))?;
    }

    let mut done = 0;
    for (file, metadata) in &tree.files {
        copy_file(file, &target(file), metadata, progress, &mut |bytes| {
            done += bytes;
            progress.set_stage(RootMoveStage::Copying { done, total });
        }).map_err(|error| failed(file, error))?;
    }
    for (first, file) in &tree.hard_links {
        // The new drive may not support them, then it's a normal file
        let target_file = target(file);
        if std::fs::hard_link(target(first), &target_file).is_err() {
            let result = file.symlink_metadata().and_then(|metadata| copy_file(file, &target_file, &metadata, progress, &mut |_| {}));
            result.map_err(|error| failed(file, error))?;
        }
    }
    for (link, kind) in &tree.links {
        // Links that lead into the old folder are updated once everything is in place
        let result = std::fs::read_link(link).and_then(|link_target| kind.create(&link_target, &target(link)));
        result.map_err(|error| failed(link, error))?;
    }
    if progress.is_cancelled() {
        return Err(RootMoveError::Cancelled);
    }

    progress.set_stage(RootMoveStage::Checking);
    // The old folder is deleted after this, so nothing may be missing
    let copied_files = tree.files.iter().map(|(file, metadata)| (file, metadata.len()));
    let hard_links = tree.hard_links.iter().filter_map(|(_, file)| Some((file, file.symlink_metadata().ok()?.len())));
    for (file, length) in copied_files.chain(hard_links) {
        let target = target(file);
        let copied = target.symlink_metadata().map_err(|error| failed(&target, error))?;
        if !copied.is_file() || copied.len() != length {
            return Err(RootMoveError::Other(format!("{}: {} B != {length} B", target.display(), copied.len())));
        }
    }

    #[cfg(unix)]
    for (folder, metadata) in tree.folders.iter().rev() {
        // Only now, a read-only folder couldn't have been filled
        let target = target(folder);
        std::fs::set_permissions(&target, metadata.permissions()).map_err(|error| failed(&target, error))?;
    }
    Ok(())
}

/// `on_copied` gets how many bytes were copied since the last time. The error is `Interrupted` if the move was cancelled
fn copy_file(from: &Path, to: &Path, metadata: &Metadata, progress: &RootMoveProgress, on_copied: &mut dyn FnMut(u64)) -> std::io::Result<()> {
    if progress.is_cancelled() {
        return Err(ErrorKind::Interrupted.into());
    }
    if metadata.len() > LARGE_FILE {
        return copy_large_file(from, to, metadata, progress, on_copied);
    }

    let start = Instant::now();
    loop {
        match std::fs::copy(from, to) {
            Ok(_) => break,
            Err(error) if is_sharing_problem(&error) && start.elapsed() < sharing_timeout() => {
                std::thread::sleep(Duration::from_millis(200));
            },
            Err(error) => return Err(error),
        }
    }
    // Windows does this itself. The times tell the launcher which files it has already verified
    #[cfg(unix)]
    if let Ok(modified) = metadata.modified() {
        let times = std::fs::FileTimes::new().set_modified(modified);
        _ = File::open(to).and_then(|file| file.set_times(times));
    }
    on_copied(metadata.len());
    Ok(())
}

/// The system copies a file all at once, so there would be no progress for a long time and no way to cancel it
fn copy_large_file(from: &Path, to: &Path, metadata: &Metadata, progress: &RootMoveProgress, on_copied: &mut dyn FnMut(u64)) -> std::io::Result<()> {
    let start = Instant::now();
    let mut source = loop {
        match File::open(from) {
            Err(error) if is_sharing_problem(&error) && start.elapsed() < sharing_timeout() => {
                std::thread::sleep(Duration::from_millis(200));
            },
            result => break result?,
        }
    };
    let mut copy = OpenOptions::new().write(true).create_new(true).open(to)?;
    let mut buffer = vec![0; COPY_BUFFER];
    let mut unsynced = 0;
    loop {
        if progress.is_cancelled() {
            return Err(ErrorKind::Interrupted.into());
        }
        let length = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => length,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        copy.write_all(&buffer[..length])?;
        unsynced += length;
        if unsynced >= SYNC_EVERY {
            copy.sync_data()?;
            unsynced = 0;
        }
        on_copied(length as u64);
    }
    if let Ok(modified) = metadata.modified() {
        _ = copy.set_times(std::fs::FileTimes::new().set_modified(modified));
    }
    copy.sync_all()?;
    copy.set_permissions(metadata.permissions())
}

/// Deletes a folder, links in it are removed without touching what they lead to
fn remove_dir(path: &Path) -> std::io::Result<()> {
    let start = Instant::now();
    loop {
        match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() == ErrorKind::NotFound && path.symlink_metadata().is_err() => return Ok(()),
            Err(error) if is_sharing_problem(&error) && start.elapsed() < sharing_timeout() => {
                std::thread::sleep(Duration::from_millis(200));
            },
            result => return result,
        }
    }
}

/// Checks that the launcher can work in a folder, returns whether it's on the same drive as the current one
fn test_destination(root: &Path, folder: &Path) -> Result<bool, RootMoveError> {
    let test_dir = folder.join(format!(".unlucky-move-test-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&test_dir).map_err(|error| RootMoveError::NotWritable(error.to_string()))?;
    let _cleanup = scopeguard::guard(&test_dir, |test_dir| _ = remove_dir(test_dir));

    let (target, link) = (test_dir.join("target"), test_dir.join("link"));
    std::fs::create_dir(&target)
        .and_then(|()| std::fs::write(target.join("file"), b"unlucky"))
        .map_err(|error| RootMoveError::NotWritable(error.to_string()))?;
    let is_linked = linking::link_dir(&target, &link)
        .and_then(|()| std::fs::read(link.join("file")))
        .is_ok_and(|content| content == b"unlucky");
    _ = remove_any_link(&link);
    if !is_linked {
        return Err(RootMoveError::LinksUnsupported);
    }

    let file = root.join(format!(".unlucky-move-test-{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&file, b"").map_err(|error| in_use(&file, &error))?;
    let result = std::fs::rename(&file, test_dir.join("moved"));
    _ = std::fs::remove_file(&file);
    match result {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::CrossesDevices => Ok(false),
        Err(error) => Err(RootMoveError::NotWritable(error.to_string())),
    }
}

/// How much can be written to the drive with this folder, if that's known
#[cfg(windows)]
fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0;
    let folder = windows::core::HSTRING::from(folder.as_os_str());
    unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&folder, Some(&mut free), None, None).ok()?;
    }
    Some(free)
}

#[cfg(target_os = "linux")]
fn free_space(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(folder.as_ptr(), &mut stats) } != 0 {
        return None;
    }
    Some(stats.f_bavail as u64 * stats.f_frsize as u64)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn free_space(_folder: &Path) -> Option<u64> {
    None
}

fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

fn read_dir_paths(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
}

/// `\\?\C:\folder` is the same as `C:\folder`, but junctions and other programs don't understand it
fn strip_verbatim(path: &Path) -> PathBuf {
    if cfg!(windows) && let Some(text) = path.to_str() {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") && rest.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

fn resolve(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize().map(|path| strip_verbatim(&path))
}

/// Resolve a path that may not exist yet, also returns the closest folder that does
fn resolve_future(path: &Path) -> std::io::Result<(PathBuf, PathBuf)> {
    for ancestor in path.ancestors() {
        match resolve(ancestor) {
            Ok(resolved) => {
                let rest = path.strip_prefix(ancestor).unwrap_or(Path::new(""));
                let full = if rest.as_os_str().is_empty() { resolved.clone() } else { resolved.join(rest) };
                return Ok((resolved, full));
            },
            Err(error) if error.kind() == ErrorKind::NotFound => {},
            Err(error) => return Err(error),
        }
    }
    Err(ErrorKind::NotFound.into())
}

fn leads_to(path: &Path, target: &Path) -> bool {
    match (resolve(path), resolve(target)) {
        (Ok(path), Ok(target)) => same_path(&path, &target),
        _ => false,
    }
}

/// Remove `.` and `..` without looking at the disk
fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {},
            Component::ParentDir => _ = result.pop(),
            component => result.push(component),
        }
    }
    result
}

fn same_component(a: &Component, b: &Component) -> bool {
    a == b || cfg!(windows) && match (a.as_os_str().to_str(), b.as_os_str().to_str()) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => false,
    }
}

fn strip_prefix(path: &Path, prefix: &Path) -> Option<PathBuf> {
    let mut rest = path.components();
    for expected in prefix.components() {
        if !same_component(&rest.next()?, &expected) {
            return None;
        }
    }
    Some(rest.as_path().to_path_buf())
}

fn same_path(a: &Path, b: &Path) -> bool {
    strip_prefix(a, b).is_some_and(|rest| rest.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        dir: PathBuf,
        location: Location,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn json_path(path: &Path) -> String {
        serde_json::to_string(path.to_str().unwrap()).unwrap()
    }

    fn write(path: PathBuf, content: impl AsRef<[u8]>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    impl Fixture {
        fn new(always_copy: bool) -> Self {
            let dir = resolve(&crate::fs::test_dir()).unwrap();
            let mut location = Location::new(&dir.join("data"), Some(&dir.join("program")));
            location.always_copy = always_copy;
            let root = location.default_root.clone();

            write(dir.join("program/launcher.exe"), "");
            write(root.join("synced/resourcepacks/pack.zip"), "pack");
            write(root.join("contentlibrary/ab/mod.jar"), "mod");
            write(root.join("instances/A/info_v1.json"), "{}");
            write(root.join("instances/A/.minecraft/saves/World/level.dat"), "world");
            std::fs::create_dir_all(root.join("instances/A/.minecraft/mods")).unwrap();
            std::fs::hard_link(root.join("contentlibrary/ab/mod.jar"), root.join("instances/A/.minecraft/mods/mod.jar")).unwrap();
            linking::link_dir(&root.join("synced/resourcepacks"), &root.join("instances/A/.minecraft/resourcepacks")).unwrap();
            write(root.join("verified_files.json"), format!("{{{}: 1}}", json_path(&root.join("contentlibrary/ab/mod.jar"))));

            // An instance the user relocated
            write(dir.join("outside/B/info_v1.json"), format!("{{\"java\":{}}}", json_path(&root.join("runtime/java"))));
            std::fs::create_dir_all(dir.join("outside/B/.minecraft")).unwrap();
            linking::link_dir(&dir.join("outside/B"), &root.join("instances/B")).unwrap();
            linking::link_dir(&root.join("synced/resourcepacks"), &dir.join("outside/B/.minecraft/resourcepacks")).unwrap();

            Self { dir, location }
        }

        fn root(&self) -> PathBuf {
            self.location.root(&self.location.load().unwrap())
        }

        fn move_to(&self, picked: &Path) -> Vec<RootMoveWarning> {
            let plan = self.location.plan(picked).unwrap();
            self.location.request(&plan).unwrap();
            let warnings = self.location.run(&Default::default()).unwrap();
            assert!(!self.location.load().unwrap().has_work());
            warnings
        }

        /// Everything is in `root` and leads there
        fn check(&self, root: &Path) {
            assert!(same_path(&self.root(), root), "{:?} != {root:?}", self.root());
            assert!(!is_link(root));
            assert_eq!(std::fs::read(root.join("instances/A/.minecraft/saves/World/level.dat")).unwrap(), b"world");
            assert_eq!(std::fs::read(root.join("instances/A/.minecraft/mods/mod.jar")).unwrap(), b"mod");

            let synced = root.join("synced/resourcepacks");
            assert!(linking::is_targeting(&synced, &root.join("instances/A/.minecraft/resourcepacks")));
            assert!(linking::is_targeting(&synced, &self.dir.join("outside/B/.minecraft/resourcepacks")));
            assert!(linking::is_targeting(&self.dir.join("outside/B"), &root.join("instances/B")));
            assert_eq!(std::fs::read(root.join("instances/B/.minecraft/resourcepacks/pack.zip")).unwrap(), b"pack");

            let read_json = |path: PathBuf| serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).unwrap()).unwrap();
            let verified = read_json(root.join("verified_files.json"));
            let key = verified.as_object().unwrap().keys().next().unwrap();
            assert_eq!(Path::new(key), root.join("contentlibrary/ab/mod.jar"));
            assert_eq!(Path::new(read_json(root.join("instances/B/info_v1.json"))["java"].as_str().unwrap()), root.join("runtime/java"));

            let hard_link = FileMetadata::new(&root.join("contentlibrary/ab/mod.jar")).unwrap();
            assert!(hard_link.is_same(&FileMetadata::new(&root.join("instances/A/.minecraft/mods/mod.jar")).unwrap()));

            // The old default path still works
            let default = &self.location.default_root;
            assert!(same_path(default, root) || linking::is_targeting(root, default));

            // Nothing temporary is left
            walk(&self.dir, &mut |path, _| {
                let name = path.file_name().unwrap().to_str().unwrap();
                assert!(!name.ends_with(".new") && !name.starts_with(".unlucky"), "{path:?}");
                Ok(())
            }).unwrap();
        }
    }

    #[test]
    fn moves_there_and_back() {
        for always_copy in [false, true] {
            let fixture = Fixture::new(always_copy);
            let default = fixture.location.default_root.clone();

            // The folder with the picked name doesn't exist
            let first = fixture.dir.join("first/place");
            assert_eq!(fixture.move_to(&first), vec![]);
            fixture.check(&first);

            // An empty folder is used, one with something in it gets a new folder
            let second = fixture.dir.join("second");
            std::fs::create_dir(&second).unwrap();
            assert_eq!(fixture.move_to(&second), vec![]);
            fixture.check(&second);
            assert!(!first.exists());

            let third = fixture.dir.join("third");
            write(third.join("something.txt"), "");
            assert_eq!(fixture.move_to(&third), vec![]);
            fixture.check(&third.join(FOLDER_NAME));

            // Back to the default place, where a link to the current folder is
            assert_eq!(fixture.move_to(&default), vec![]);
            fixture.check(&default);
            assert!(!fixture.location.state_file.exists());

            // The folder that contains it works too
            assert_eq!(fixture.move_to(&first), vec![]);
            assert_eq!(fixture.move_to(default.parent().unwrap()), vec![]);
            fixture.check(&default);
        }
    }

    #[test]
    fn a_root_folder_that_is_a_link() {
        let fixture = Fixture::new(false);
        let default = fixture.location.default_root.clone();
        let real = fixture.dir.join("real");
        std::fs::rename(&default, &real).unwrap();
        linking::link_dir(&real, &default).unwrap();

        let new = fixture.dir.join("new");
        assert_eq!(fixture.move_to(&new), vec![]);
        fixture.check(&new);
        assert!(!real.exists());
    }

    #[test]
    fn refuses_unusable_folders() {
        let fixture = Fixture::new(false);
        let (location, dir) = (&fixture.location, &fixture.dir);
        let root = location.default_root.clone();

        assert_eq!(location.plan(&root), Err(RootMoveError::SameFolder));
        assert_eq!(location.plan(root.parent().unwrap()), Err(RootMoveError::SameFolder));
        assert_eq!(location.plan(&root.join("instances/new")), Err(RootMoveError::InsideCurrent));
        assert_eq!(location.plan(&root.join("instances")), Err(RootMoveError::InsideCurrent));
        assert_eq!(location.plan(&dir.join("program")), Err(RootMoveError::InsideProgram));

        let full = dir.join("full").join(FOLDER_NAME);
        write(full.join("file.txt"), "");
        assert_eq!(location.plan(&dir.join("full")), Err(RootMoveError::NotEmpty(full)));
        if cfg!(windows) {
            assert_eq!(location.plan(Path::new(&root.to_str().unwrap().to_uppercase())), Err(RootMoveError::SameFolder));
        }
        fixture.check(&root);
    }

    #[test]
    fn continues_after_an_interruption() {
        // Killed after the folder was renamed
        let fixture = Fixture::new(false);
        let new = fixture.dir.join("new");
        fixture.location.request(&fixture.location.plan(&new).unwrap()).unwrap();
        std::fs::rename(&fixture.location.default_root, &new).unwrap();
        assert_eq!(fixture.location.run(&Default::default()), Ok(vec![]));
        fixture.check(&new);

        for copied in [false, true] {
            // Killed while copying, or right before the copy was put in place
            let fixture = Fixture::new(true);
            let from = fixture.location.default_root.clone();
            let (new, partial) = (fixture.dir.join("new"), fixture.dir.join("new.1.new"));
            if copied {
                copy_tree(&from, &partial, &Default::default()).unwrap();
            } else {
                write(partial.join("instances/half"), "");
            }
            let pending = Some(Pending { from, to: new.clone(), partial: Some(partial), copied });
            fixture.location.save(&State { pending, ..Default::default() }).unwrap();
            assert_eq!(fixture.location.run(&Default::default()), Ok(vec![]));
            fixture.check(&new);
        }
    }

    #[test]
    fn cancelling_and_failing_change_nothing() {
        let fixture = Fixture::new(true);
        let root = fixture.location.default_root.clone();
        let new = fixture.dir.join("new");
        let plan = fixture.location.plan(&new).unwrap();

        fixture.location.request(&plan).unwrap();
        let progress = RootMoveProgress::default();
        progress.cancel();
        assert_eq!(fixture.location.run(&progress), Err(RootMoveError::Cancelled));
        fixture.check(&root);
        assert!(!new.exists());

        // Something appeared in the new folder after it was checked
        fixture.location.request(&plan).unwrap();
        write(new.join("file.txt"), "");
        assert_eq!(fixture.location.run(&Default::default()), Err(RootMoveError::NotEmpty(new.clone())));
        fixture.check(&root);
        assert!(new.join("file.txt").exists());
    }

    #[cfg(windows)]
    #[test]
    fn an_open_file_stops_the_move() {
        let fixture = Fixture::new(false);
        let root = fixture.location.default_root.clone();
        let new = fixture.dir.join("new");
        std::fs::create_dir(&new).unwrap();
        fixture.location.request(&fixture.location.plan(&new).unwrap()).unwrap();

        let open = File::open(root.join("synced/resourcepacks/pack.zip")).unwrap();
        assert!(matches!(fixture.location.run(&Default::default()), Err(RootMoveError::InUse(_))));
        fixture.check(&root);
        assert!(is_empty_dir(&new));
        drop(open);
    }

    #[test]
    fn copies_read_only_files_and_times() {
        let fixture = Fixture::new(true);
        let file = fixture.location.default_root.join("instances/A/.minecraft/options.txt");
        write(file.clone(), "options");
        let time = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        let mut permissions = file.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).unwrap();

        let new = fixture.dir.join("new");
        assert_eq!(fixture.move_to(&new), vec![]);
        fixture.check(&new);
        let metadata = new.join("instances/A/.minecraft/options.txt").metadata().unwrap();
        assert!(metadata.permissions().readonly());
        assert_eq!(metadata.modified().unwrap(), time);
    }

    #[test]
    fn the_state_is_never_guessed() {
        let fixture = Fixture::new(false);
        let new = fixture.dir.join("new");
        fixture.move_to(&new);

        // The drive isn't connected
        let away = fixture.dir.join("away");
        std::fs::rename(&new, &away).unwrap();
        let state = fixture.location.load().unwrap();
        assert!(fixture.location.is_missing(&state));
        fixture.location.forget().unwrap();
        assert!(fixture.location.default_root.symlink_metadata().is_err());
        assert_eq!(fixture.root(), fixture.location.default_root);
        assert!(away.join("instances/A").exists());

        std::fs::write(&fixture.location.state_file, "{").unwrap();
        assert!(fixture.location.load().is_err());
        assert!(matches!(fixture.location.plan(&fixture.dir.join("other")), Err(RootMoveError::Other(_))));
    }

    #[test]
    fn only_one_process_moves_the_folder() {
        let fixture = Fixture::new(false);
        let location = &fixture.location;
        let in_use = location.lock_for_use().unwrap();
        assert!(location.lock_for_use().is_some());
        let result = location.lock_for_move(&Default::default(), Duration::ZERO);
        assert_eq!(result.unwrap_err(), RootMoveError::LauncherStillRunning);
        drop(in_use);

        let moving = location.lock_for_move(&Default::default(), Duration::ZERO).unwrap();
        assert!(location.lock_for_use().is_none());
        drop(moving);
        assert!(location.lock_for_use().is_some());
    }

    #[test]
    fn replaces_only_the_old_folder_in_text() {
        let (from, to) = if cfg!(windows) { (r"C:\Data\Launcher", r"D:\Games\New") } else { ("/data/launcher", "/games/new") };
        let old = [PathBuf::from(from)];
        let moved = Moved { from: Path::new(from), to: Path::new(to), old: &old };

        let replaced = [
            ("{}", "{}"),
            ("-Dfolder={};other", "-Dfolder={};other"),
            ("\"{}\" {}", "\"{}\" {}"),
        ];
        for (before, after) in replaced {
            // A path before a space could be a folder that only starts the same
            assert_eq!(moved.update_text(&before.replace("{}", from)), Some(after.replace("{}", to)));
        }
        for unchanged in ["", "{} 2", "{}2", "x{}", "ž{}"] {
            assert_eq!(moved.update_text(&unchanged.replace("{}", from)), None, "{unchanged}");
        }
        if cfg!(windows) {
            assert_eq!(moved.update_text("c:/data/LAUNCHER/mods").as_deref(), Some("D:/Games/New/mods"));
            assert_eq!(moved.update_text(r"\\?\C:\Data\Launcher\ž").as_deref(), Some(r"\\?\D:\Games\New\ž"));
        }

        let json = format!("{{ {}: [340282366920938463463374607431768211455, 1.0, \"\\\"\\u017e\"],\n\"a\":{} }}", json_path(&old[0]), json_path(&old[0]));
        let expected = json.replace(&json_path(&old[0]), &json_path(Path::new(to)));
        assert_eq!(moved.update_json(&json), Some(expected));
        assert_eq!(moved.update_json("{\"a\": \"b"), None);
    }

    #[test]
    fn large_files_are_copied_in_parts() {
        let dir = resolve(&crate::fs::test_dir()).unwrap();
        let _cleanup = scopeguard::guard(&dir, |dir| _ = std::fs::remove_dir_all(dir));
        let content: Vec<u8> = (0..LARGE_FILE as usize + 12345).map(|index| (index % 251) as u8).collect();
        write(dir.join("large"), &content);
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        File::options().write(true).open(dir.join("large")).unwrap().set_modified(old).unwrap();
        let metadata = dir.join("large").symlink_metadata().unwrap();

        let progress = RootMoveProgress::default();
        let mut parts = Vec::new();
        copy_file(&dir.join("large"), &dir.join("copy"), &metadata, &progress, &mut |bytes| parts.push(bytes)).unwrap();
        assert!(std::fs::read(dir.join("copy")).unwrap() == content);
        assert_eq!(dir.join("copy").symlink_metadata().unwrap().modified().unwrap(), old);
        assert!(parts.len() > 1);
        assert_eq!(parts.iter().sum::<u64>(), content.len() as u64);

        // Cancelled after the first part
        let result = copy_file(&dir.join("large"), &dir.join("cancelled"), &metadata, &progress, &mut |_| progress.cancel());
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
        assert!(dir.join("cancelled").symlink_metadata().unwrap().len() < content.len() as u64);
    }
}
