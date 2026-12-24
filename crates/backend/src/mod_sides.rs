//! Tells which mods of an instance belong on a server, which only on a player's computer.

use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::Arc};

use bridge::{message::HostingModFile, modal_action::ModalAction};
use rc_zip_sync::ReadZip;
use schema::{hosting::ModSide, modrinth::{ModrinthProjectsRequest, ModrinthSideRequirement, ModrinthVersionsFromHashesRequest}};
use serde::Deserialize;

use crate::{
    BackendState,
    export::compute_hashes,
    metadata::items::{ModrinthProjectsMetadataItem, ModrinthVersionsFromHashesMetadataItem},
};

impl BackendState {
    /// Finds the files and tells where they belong, one answer for every file.
    pub async fn find_and_sort_mods(&self, files: Vec<HostingModFile>) -> Vec<(Option<PathBuf>, ModSide)> {
        let library = self.directories.content_library_dir.clone();
        let paths = tokio::task::spawn_blocking(move || {
            files.into_iter().map(|file| match file {
                HostingModFile::Path(path) => path.is_file().then_some(path),
                HostingModFile::Library { hash, extension } => {
                    let path = crate::fs::create_content_library_path(&library, hash, extension.as_deref());
                    path.is_file().then_some(path)
                },
                HostingModFile::Bytes { hash, extension, bytes } => {
                    let path = crate::fs::create_content_library_path(&library, hash, extension.as_deref());
                    if !path.is_file() && let Err(error) = crate::fs::write_safe(&path, &bytes) {
                        log::warn!("Could not unpack a mod from a modpack: {error}");
                        return None;
                    }
                    Some(path)
                },
            }).collect::<Vec<_>>()
        }).await.unwrap_or_default();

        let mut sides = self.sort_mods_by_side(paths.iter().flatten().cloned().collect()).await.into_iter();
        paths.into_iter().map(|path| {
            let side = path.as_ref().and_then(|_| sides.next()).unwrap_or(ModSide::Unknown);
            (path, side)
        }).collect()
    }

    /// One answer for every file, in the same order. What nobody says stays unknown.
    async fn sort_mods_by_side(&self, files: Vec<PathBuf>) -> Vec<ModSide> {
        let count = files.len();
        let read = tokio::task::spawn_blocking(move || {
            let mut buffer = vec![0_u8; 128 * 1024];
            files.iter().map(|file| {
                let hash = compute_hashes(file, &ModalAction::default(), &mut buffer).ok().map(|hashes| Arc::<str>::from(hashes.1));
                (side_from_file(file), hash)
            }).collect::<Vec<_>>()
        }).await;
        let Ok(read) = read else {
            return vec![ModSide::Unknown; count];
        };

        // What the file itself says is certain, only the rest is looked up
        let wanted = read.iter().filter(|(side, _)| side.is_none()).filter_map(|(_, hash)| hash.clone()).collect::<Vec<_>>();
        let known = if wanted.is_empty() { HashMap::new() } else { self.modrinth_sides(wanted).await };

        read.into_iter().map(|(side, hash)| {
            side.or_else(|| known.get(&hash?).copied()).unwrap_or(ModSide::Unknown)
        }).collect()
    }

    async fn modrinth_sides(&self, hashes: Vec<Arc<str>>) -> HashMap<Arc<str>, ModSide> {
        let request = ModrinthVersionsFromHashesRequest { hashes: hashes.into(), algorithm: "sha512".into() };
        let versions = match self.meta.fetch(ModrinthVersionsFromHashesMetadataItem(&request)).await {
            Ok(versions) => versions,
            Err(error) => {
                log::warn!("Could not ask Modrinth where mods belong: {error}");
                return HashMap::new();
            },
        };
        let projects_by_hash = versions.0.iter()
            .filter_map(|(hash, version)| Some((Arc::<str>::from(&**hash), version.as_ref()?.project_id.clone())))
            .collect::<HashMap<_, _>>();
        if projects_by_hash.is_empty() {
            return HashMap::new();
        }

        let ids = projects_by_hash.values().cloned().collect::<HashSet<_>>().into_iter().collect::<Vec<_>>();
        let request = ModrinthProjectsRequest { ids: ids.into() };
        let projects = match self.meta.fetch(ModrinthProjectsMetadataItem(&request)).await {
            Ok(projects) => projects,
            Err(error) => {
                log::warn!("Could not ask Modrinth where mods belong: {error}");
                return HashMap::new();
            },
        };
        let sides = projects.0.iter()
            .map(|project| (project.id.clone(), side_from_modrinth(project.client_side, project.server_side)))
            .collect::<HashMap<_, _>>();

        projects_by_hash.into_iter().filter_map(|(hash, project)| Some((hash, *sides.get(&project)?))).collect()
    }
}

fn side_from_modrinth(client: Option<ModrinthSideRequirement>, server: Option<ModrinthSideRequirement>) -> ModSide {
    use ModrinthSideRequirement::*;
    match (client, server) {
        (Some(Unsupported), Some(Required | Optional)) => ModSide::Server,
        (Some(Required | Optional), Some(Unsupported)) => ModSide::Client,
        (Some(Required | Optional), Some(Required | Optional)) => ModSide::Both,
        _ => ModSide::Unknown,
    }
}

/// Fabric mods made for one side only say so. The default covers both sides and says nothing,
/// because authors often leave it there.
fn side_from_file(path: &Path) -> Option<ModSide> {
    #[derive(Deserialize)]
    struct FabricSide {
        environment: Option<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct ForgeSide {
        #[serde(default, rename = "clientSideOnly")]
        client_only: bool,
    }

    let file = std::fs::File::open(path).ok()?;
    let archive = file.read_zip().ok()?;

    if let Some(entry) = archive.by_name("fabric.mod.json") {
        let mut bytes = entry.bytes().ok()?;
        // Some mods have raw line breaks inside of texts
        bytes.iter_mut().filter(|byte| **byte == b'\n').for_each(|byte| *byte = b' ');
        let side: FabricSide = serde_json::from_slice(&bytes).ok()?;
        return match side.environment?.as_str()? {
            "client" => Some(ModSide::Client),
            "server" => Some(ModSide::Server),
            _ => None,
        };
    }

    for name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        if let Some(entry) = archive.by_name(name) {
            let side: ForgeSide = toml::from_slice(&entry.bytes().ok()?).ok()?;
            return side.client_only.then_some(ModSide::Client);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn side_of(name: &str, content: &str) -> Option<ModSide> {
        let path = std::env::temp_dir().join(format!("unlucky-mod-side-{}.jar", uuid::Uuid::new_v4().simple()));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
        zip.finish().unwrap();
        let side = side_from_file(&path);
        std::fs::remove_file(&path).unwrap();
        side
    }

    #[test]
    fn file_only_decides_when_it_names_one_side() {
        assert_eq!(side_of("fabric.mod.json", "{\"id\":\"a\",\n\"environment\":\"client\"}"), Some(ModSide::Client));
        assert_eq!(side_of("fabric.mod.json", "{\"environment\":\"server\"}"), Some(ModSide::Server));
        assert_eq!(side_of("fabric.mod.json", "{\"environment\":\"*\"}"), None);
        assert_eq!(side_of("META-INF/mods.toml", "clientSideOnly=true"), Some(ModSide::Client));
        assert_eq!(side_of("META-INF/mods.toml", "modLoader=\"javafml\""), None);
    }

    #[test]
    fn modrinth_without_an_answer_stays_unknown() {
        use ModrinthSideRequirement::*;
        assert_eq!(side_from_modrinth(Some(Required), Some(Unsupported)), ModSide::Client);
        assert_eq!(side_from_modrinth(Some(Unsupported), Some(Required)), ModSide::Server);
        assert_eq!(side_from_modrinth(Some(Optional), Some(Required)), ModSide::Both);
        assert_eq!(side_from_modrinth(Some(Required), Some(Unknown)), ModSide::Unknown);
        assert_eq!(side_from_modrinth(None, None), ModSide::Unknown);
    }
}
