//! What the launcher and its windows need to know about moving the root folder

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;

/// A move that has been checked and can be started
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootMovePlan {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Size of everything that has to be copied, if the new folder is on another drive.
    /// Without it the folder only has to be renamed
    pub copy_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootMoveError {
    SameFolder,
    InsideCurrent,
    /// The folder with the launcher's program, updates and the uninstaller work with it
    InsideProgram,
    NotEmpty(PathBuf),
    NotWritable(String),
    /// Synced folders need links, which for example exFAT and network drives don't have
    LinksUnsupported,
    NotEnoughSpace { needed: u64, free: u64 },
    InstanceRunning,
    /// Another process has something in the folder open
    InUse(String),
    /// The previous launcher process hasn't closed
    LauncherStillRunning,
    Cancelled,
    Other(String),
}

/// The root folder has been moved, but something around it needs attention
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootMoveWarning {
    OldFolderLeft { path: PathBuf, error: String },
    LinkNotUpdated { path: PathBuf, error: String },
    FileNotUpdated { path: PathBuf, error: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RootMoveStage {
    /// Waiting for the previous launcher process to close
    #[default]
    Waiting,
    Moving,
    Copying { done: u64, total: u64 },
    Checking,
    /// Updating synced folders and saved paths
    Updating,
    RemovingOld,
}

/// Shared between the thread that moves the folder and the window that shows it
#[derive(Default)]
pub struct RootMoveProgress {
    stage: Mutex<RootMoveStage>,
    cancelled: AtomicBool,
}

impl RootMoveProgress {
    pub fn stage(&self) -> RootMoveStage {
        *self.stage.lock()
    }

    pub fn set_stage(&self, stage: RootMoveStage) {
        *self.stage.lock() = stage;
    }

    /// Only has an effect until everything has been copied
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}
