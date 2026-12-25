use std::{path::Path, sync::Arc};

/// The disk space that the folders of the launcher take
#[derive(Debug, Clone, Default)]
pub struct StorageReport {
    pub instances: u64,
    pub content_library: u64,
    /// Minecraft itself: assets, libraries, loaders and Java
    pub game_files: u64,
    pub backups: u64,
    pub library_folder: Option<Arc<Path>>,
    /// The files in the content library that no instance uses, the biggest first
    pub unused: Vec<UnusedFile>,
}

#[derive(Debug, Clone)]
pub struct UnusedFile {
    /// The name of the file in the content library
    pub id: Arc<str>,
    /// What's in the file, if that is known
    pub name: Option<Arc<str>>,
    pub size: u64,
    /// The launcher knows where to get the file again
    pub can_download_again: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageCleanResult {
    pub removed: usize,
    pub freed: u64,
    /// Files that are in use by now, or couldn't be removed
    pub kept: usize,
}
