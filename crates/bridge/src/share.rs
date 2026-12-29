//! Sharing an instance as a small pack file: a list of mods, and copies of the settings that belong to them.

use std::{collections::BTreeSet, sync::Arc};

use schema::{github::{GithubRepo, PublishedPack}, loader::Loader};
use ustr::Ustr;

/// Where the recipient gets a file from
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareSource {
    Modrinth,
    Curseforge,
    /// A release of Unlucky Client or Unlucky Performance
    UnluckyMod,
    /// Some other website, only found in packs that weren't made by this launcher
    Website(Arc<str>),
    /// The pack contains the file itself
    Bundled,
    /// Nobody publishes this exact file, so it would have to be bundled
    Unknown,
}

#[derive(Debug, Clone)]
pub struct ShareContent {
    /// Relative to .minecraft, including ".disabled"
    pub path: Arc<str>,
    pub name: Arc<str>,
    pub enabled: bool,
    pub bytes: u64,
    pub source: ShareSource,
    /// Comes from a folder that is shared between instances, so it may have nothing to do with this one
    pub synced: bool,
}

/// A file or folder with settings, such as "config/sodium"
#[derive(Debug, Clone)]
pub struct ShareSettings {
    pub path: Arc<str>,
    pub files: usize,
    pub bytes: u64,
    /// The player's own choices, such as key binds, which most packs shouldn't replace
    pub personal: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LeftOutReason {
    /// Accounts, passwords and tokens
    Secret,
    /// Says which servers or worlds someone plays on, or with whom
    Personal,
    /// Mods create it again when it's missing
    Generated,
    TooLarge,
    /// Isn't a mod, resource pack or shader file
    Unsupported,
    Unreadable,
}

#[derive(Debug, Clone)]
pub struct LeftOutFile {
    pub path: Arc<str>,
    pub reason: LeftOutReason,
}

/// Everything that can be shared, for the person who shares it to choose from
#[derive(Debug, Clone)]
pub struct SharePreview {
    pub minecraft_version: Ustr,
    pub loader: Loader,
    pub loader_version: Option<Ustr>,
    pub content: Vec<ShareContent>,
    pub settings: Vec<ShareSettings>,
    pub left_out: Vec<LeftOutFile>,
    /// What was published to GitHub before
    pub published: Option<PublishedPack>,
}

/// Only what is named here gets into the pack
#[derive(Debug, Clone, Default)]
pub struct ShareSelection {
    /// Files that the recipient downloads
    pub content: BTreeSet<Arc<str>>,
    /// Files nobody publishes, which the sharer says they may pass on
    pub bundled: BTreeSet<Arc<str>>,
    pub settings: BTreeSet<Arc<str>>,
    /// Names of files that aren't in the pack, for the recipient to know about
    pub missing: BTreeSet<Arc<str>>,
    /// Paths that could be shared, but weren't selected. Only used to remember the choice.
    pub skipped: BTreeSet<Arc<str>>,
}

#[derive(Debug, Clone)]
pub struct ShareRequest {
    pub name: Arc<str>,
    pub version: Arc<str>,
    pub summary: Option<Arc<str>>,
    pub selection: ShareSelection,
}

/// What a pack file contains, to look at before it's installed
#[derive(Debug, Clone)]
pub struct PackPreview {
    pub name: Option<Arc<str>>,
    pub version: Arc<str>,
    pub minecraft_version: Ustr,
    pub loader: Loader,
    pub loader_version: Option<Arc<str>>,
    pub content: Vec<ShareContent>,
    /// Mods from CurseForge whose names are only known once they are downloaded
    pub unnamed_content: usize,
    pub settings: Vec<ShareSettings>,
    /// Files that stay as they are, because the recipient shares them between instances
    pub kept: Vec<Arc<str>>,
    /// Files the sharer had, but couldn't include
    pub missing: Vec<Arc<str>>,
    /// Where the pack gets updates from
    pub github: Option<GithubRepo>,
}
