use std::sync::Arc;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::{fabric_mod::Person, github::GithubRepo, modification::ModrinthModpackFileDownload};

fn default_format_version() -> u32 {
    1
}

fn default_game() -> Arc<str> {
    "minecraft".into()
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthIndexJson {
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    #[serde(default = "default_game")]
    pub game: Arc<str>,
    pub version_id: Arc<str>,
    pub name: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Arc<str>>,
    pub files: Arc<[ModrinthModpackFileDownload]>,
    pub dependencies: IndexMap<Arc<str>, Arc<str>>,

    // Unofficial
    #[serde(default, deserialize_with = "crate::try_deserialize", skip_serializing)]
    pub authors: Option<Vec<Person>>,
    #[serde(default, deserialize_with = "crate::try_deserialize", skip_serializing)]
    pub author: Option<Person>,
}

pub const UNLUCKY_PACK_FILE_NAME: &str = "unlucky.pack.json";
pub const UNLUCKY_PACK_FORMAT_VERSION: u32 = 1;

/// An extra file in packs shared by this launcher. The Modrinth format can't refer to CurseForge,
/// and other launchers ignore files they don't know.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct UnluckyPackJson {
    pub format_version: u32,
    #[serde(default)]
    pub curseforge: Vec<UnluckyPackCurseforgeFile>,
    /// Names of files that aren't published anywhere and weren't included
    #[serde(default)]
    pub missing: Vec<Arc<str>>,
    /// Where updates of the pack are published
    #[serde(default, skip_serializing_if = "crate::skip_if_none", deserialize_with = "crate::try_deserialize")]
    pub github: Option<UnluckyPackGithub>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct UnluckyPackGithub {
    pub repo: GithubRepo,
    /// The commit that the pack was made from. Packs that are shared as a file don't have one.
    #[serde(default, skip_serializing_if = "crate::skip_if_none")]
    pub commit: Option<Arc<str>>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct UnluckyPackCurseforgeFile {
    pub path: Arc<str>,
    pub project_id: u32,
    pub file_id: u32,
    pub sha1: Arc<str>,
    pub size: u64,
}
