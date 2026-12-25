//! Copying an instance to another version of Minecraft or another mod loader.

use std::sync::Arc;

use schema::loader::Loader;
use ustr::Ustr;

use crate::{install::ContentInstallFile, instance::ContentFolder, safe_path::SafePath};

/// What is known about a file for the version that the instance is copied to
#[derive(Debug, Clone)]
pub enum PortStatus {
    /// The installed file already works with it
    Fits,
    /// There is a file for it
    Found {
        version: Arc<str>,
        install: Box<ContentInstallFile>,
        /// CurseForge projects that this file needs. Modrinth finds them while installing.
        dependencies: Arc<[u32]>,
    },
    /// It supports the version of Minecraft, but not with this mod loader
    OnlyOtherLoader,
    NoVersion,
    /// There is a file, but its author doesn't allow launchers to download it
    Blocked,
    /// Nobody knows where the file came from, usually because it was added by hand
    UnknownSource,
    /// The website couldn't be asked
    Failed,
}

#[derive(Debug, Clone)]
pub struct PortFile {
    pub folder: ContentFolder,
    /// Relative to the folder, including ".disabled"
    pub path: SafePath,
    pub name: Arc<str>,
    pub version: Arc<str>,
    pub enabled: bool,
    /// Only installed because something else needs it
    pub is_dependency: bool,
    pub status: PortStatus,
}

impl PortFile {
    /// Mods of another version usually crash the game, while resource packs and shaders often still work
    pub fn keep_by_default(&self) -> bool {
        match self.status {
            PortStatus::Fits | PortStatus::Found { .. } => true,
            _ => self.folder != ContentFolder::Mods,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PortPlan {
    pub files: Vec<PortFile>,
    /// Folders that are shared with other instances. Their files stay as they are.
    pub shared_folders: Vec<ContentFolder>,
    /// The copy would use the same worlds as the original
    pub shares_worlds: bool,
}

#[derive(Debug, Clone)]
pub struct PortRequest {
    pub name: Arc<str>,
    pub minecraft_version: Ustr,
    pub loader: Loader,
    /// Every file of the plan, and whether the copy should have it
    pub files: Vec<(PortFile, bool)>,
}
