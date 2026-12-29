//! Turns a downloaded modpack into an ordinary instance: its mods, configs and other files are placed
//! directly in the instance, so that they can be changed like any other content.

use std::{path::{Path, PathBuf}, sync::Arc};

use bridge::{instance::{ContentFolder, ContentSummary, ContentType, InstancePath, ModpackFile, ModpackFilePath, ModpackFileSource}, message::EmbeddedOrRaw, modal_action::{ModalAction, ProgressTrackerFinishType}, safe_path::SafePath};
use enum_map::EnumMap;
use image::{ImageFormat, imageops::FilterType};
use indexmap::IndexMap;
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use schema::{content::{ContentInstallReason, ContentSource}, curseforge::CurseforgeModpackMinecraft, instance::{GithubLink, InstanceConfiguration}, loader::Loader, modrinth::ModrinthProjectRequest, unique_bytes::UniqueBytes};
use ustr::Ustr;

use crate::{BackendState, content_record::{InstalledFile, version_id_from_url}, install_content::InstallFromContentLibrary, instance::InstanceContentDirectories, metadata::items::{CurseforgeProjectItem, ForgeInstallerMavenMetadataItem, ModrinthProjectMetadataItem}};

const ICON_SIZE: u32 = 128;
const MAX_ICON_BYTES: u64 = 8 * 1024 * 1024;

#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum PackError {
    #[error("The file isn't a Modrinth or CurseForge modpack")]
    NotAModpack,
    #[error("The modpack doesn't say which Minecraft version it needs")]
    NoMinecraftVersion,
    #[error("The modpack needs the mod loader {0}, which isn't supported")]
    UnsupportedLoader(Arc<str>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct PackRequirements {
    pub minecraft_version: Ustr,
    pub loader: Loader,
    pub loader_version: Option<Arc<str>>,
}

/// What the instance has to look like, according to the manifest of the modpack
pub fn pack_requirements(summary: &ContentSummary) -> Result<PackRequirements, PackError> {
    match &summary.extra {
        ContentType::ModrinthModpack { dependencies, .. } => modrinth_requirements(dependencies),
        ContentType::CurseforgeModpack { minecraft, .. } => curseforge_requirements(minecraft),
        _ => Err(PackError::NotAModpack),
    }
}

fn modrinth_requirements(dependencies: &IndexMap<Arc<str>, Arc<str>>) -> Result<PackRequirements, PackError> {
    let mut minecraft_version = None;
    let mut loader = Loader::Vanilla;
    let mut loader_version = None;

    for (key, value) in dependencies {
        let dependency_loader = match &**key {
            "minecraft" => {
                minecraft_version = Some(Ustr::from(value));
                continue;
            },
            "forge" => Loader::Forge,
            "neoforge" => Loader::NeoForge,
            "fabric-loader" => Loader::Fabric,
            "quilt-loader" => Loader::Quilt,
            other => return Err(PackError::UnsupportedLoader(other.into())),
        };
        loader = dependency_loader;
        loader_version = Some(value.clone());
    }

    finish_requirements(minecraft_version, loader, loader_version)
}

fn curseforge_requirements(minecraft: &CurseforgeModpackMinecraft) -> Result<PackRequirements, PackError> {
    let minecraft_version = minecraft.version.as_deref().map(Ustr::from);

    let mod_loader = minecraft.mod_loaders.iter().find(|loader| loader.primary).or_else(|| minecraft.mod_loaders.first());
    let Some(mod_loader) = mod_loader else {
        return finish_requirements(minecraft_version, Loader::Vanilla, None);
    };

    let (loader, version) = match mod_loader.id.split_once('-') {
        Some(("forge", version)) => (Loader::Forge, version),
        Some(("neoforge", version)) => (Loader::NeoForge, version),
        Some(("fabric", version)) => (Loader::Fabric, version),
        Some(("quilt", version)) => (Loader::Quilt, version),
        _ => return Err(PackError::UnsupportedLoader(mod_loader.id.clone())),
    };

    finish_requirements(minecraft_version, loader, Some(version.into()))
}

fn finish_requirements(minecraft_version: Option<Ustr>, loader: Loader, loader_version: Option<Arc<str>>) -> Result<PackRequirements, PackError> {
    let minecraft_version = minecraft_version.filter(|version| !version.is_empty()).ok_or(PackError::NoMinecraftVersion)?;

    // The first NeoForge releases were published as a different artifact, which can't be launched
    if loader == Loader::NeoForge && minecraft_version == "1.20.1" {
        return Err(PackError::UnsupportedLoader("NeoForge 1.20.1".into()));
    }

    // Some packs repeat the Minecraft version, like 1.20.1-47.2.0
    let loader_version = loader_version.map(|version| {
        match version.strip_prefix(minecraft_version.as_str()).and_then(|rest| rest.strip_prefix('-')) {
            Some(stripped) => stripped.into(),
            None => version,
        }
    }).filter(|version| !version.is_empty());

    Ok(PackRequirements { minecraft_version, loader, loader_version })
}

/// Forge versions contain the Minecraft version, and some old ones also have a suffix (1.7.10-10.13.4.1614-1.7.10)
fn find_forge_version(versions: &[Ustr], minecraft_version: Ustr, loader_version: &str) -> Option<Ustr> {
    let full = format!("{minecraft_version}-{loader_version}");
    versions.iter().find(|version| version.as_str() == full)
        .or_else(|| versions.iter().find(|version| {
            version.strip_prefix(full.as_str()).is_some_and(|rest| rest.starts_with('-'))
        }))
        .copied()
}

#[derive(Debug)]
pub(crate) enum UnpackSource {
    Bytes(Arc<[u8]>),
    Library(PathBuf),
}

#[derive(Debug, Default)]
pub(crate) struct UnpackPlan {
    pub(crate) files: IndexMap<InstancePath, UnpackSource>,
    /// Files that nobody knows where to put
    pub(crate) skipped: Vec<String>,
    /// Files that aren't downloaded
    pub(crate) missing: Vec<String>,
}

pub(crate) fn unpack_path(file: &ModpackFile) -> Option<InstancePath> {
    let path = file.instance_path().or_else(|| {
        // A jar without any recognizable metadata is still a mod
        let ModpackFilePath::Filename(filename) = &file.path else {
            return None;
        };
        (filename.extension() == Some("jar")).then(|| InstancePath::InContentFolder {
            folder: ContentFolder::Mods,
            path: filename.clone(),
        })
    })?;

    if !file.default_disabled {
        return Some(path);
    }
    let disable = |path: SafePath| path.with_added_extension("disabled");
    Some(match path {
        InstancePath::InDotMinecraft(path) => InstancePath::InDotMinecraft(disable(path)),
        InstancePath::InContentFolder { folder, path } => InstancePath::InContentFolder { folder, path: disable(path) },
    })
}

pub(crate) fn plan_unpack(content: &ContentType, content_library_dir: &Path) -> UnpackPlan {
    let mut plan = UnpackPlan::default();

    if let ContentType::CurseforgeModpack { unknown_files, .. } = content {
        plan.missing.extend(unknown_files.iter().map(|file| format!("CurseForge file {}", file.file_id)));
    }

    let files = content.modpack_files().map(|files| &**files).unwrap_or_default();

    // Overrides go last, since they win over downloaded files with the same path
    let (overrides, downloads): (Vec<_>, Vec<_>) = files.iter()
        .partition(|file| matches!(file.source, ModpackFileSource::Builtin { .. }));

    for file in downloads.into_iter().chain(overrides) {
        let source = if let ModpackFileSource::Builtin { bytes } = &file.source {
            UnpackSource::Bytes(bytes.clone())
        } else {
            let path = crate::fs::create_content_library_path(content_library_dir, file.hash, file.path.extension());
            if !path.is_file() {
                plan.missing.push(file.path.as_str().to_string());
                continue;
            }
            UnpackSource::Library(path)
        };

        if let Some(path) = unpack_path(file) {
            plan.files.insert(path, source);
        } else {
            plan.skipped.push(file.path.as_str().to_string());
        }
    }

    plan
}

pub(crate) fn write_unpacked(directories: &InstanceContentDirectories, path: &InstancePath, source: &UnpackSource) -> std::io::Result<()> {
    let target = directories.resolve(path.clone());
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match source {
        UnpackSource::Bytes(bytes) => crate::fs::write_safe(&target, bytes),
        // Mods are hard linked, so instances with the same version of a mod share one file. The game can't change it,
        // since it only gets a copy of the mods folder. It does write to other files, so those must be separate.
        UnpackSource::Library(from) => {
            let hard_link = matches!(path, InstancePath::InContentFolder { folder: ContentFolder::Mods, .. });
            crate::fs::fastcopy(from, &target, true, hard_link)
        },
    }
}

/// The mods, resource packs and shaders that were unpacked from the modpack
pub(crate) fn unpacked_content(content: &ContentType, directories: &InstanceContentDirectories) -> Vec<InstalledFile> {
    let files = content.modpack_files().map(|files| &**files).unwrap_or_default();
    files.iter().filter_map(|file| {
        let path = unpack_path(file)?;
        if !matches!(path, InstancePath::InContentFolder { .. }) {
            return None;
        }
        Some(InstalledFile {
            sha1: file.hash,
            replaced: None,
            path: directories.resolve(path).to_path_buf(),
            version_id: match &file.source {
                ModpackFileSource::DownloadUrl { url, .. } => version_id_from_url(url),
                ModpackFileSource::DownloadCurseforge { file_id } => Some(file_id.to_string().into()),
                ModpackFileSource::Builtin { .. } => None,
            },
            reason: ContentInstallReason::Modpack,
        })
    }).collect()
}

fn encode_icon(bytes: &[u8]) -> Option<UniqueBytes> {
    let image = image::load_from_memory(bytes).ok()?;
    let image = if image.width() > ICON_SIZE || image.height() > ICON_SIZE {
        image.resize(ICON_SIZE, ICON_SIZE, FilterType::Lanczos3)
    } else {
        image
    };
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner().into())
}

/// Whether the modpack already contains the same mod
fn pack_contains(pack: &ContentSummary, other: &ContentSummary) -> bool {
    pack.extra.modpack_files().is_some_and(|files| files.iter().any(|file| {
        file.hash == other.hash
            || file.summary.as_ref().is_some_and(|summary| summary.id.is_some() && summary.id == other.id)
    }))
}

impl BackendState {
    /// Create an instance for the modpack in `files`, and unpack the modpack into it.
    ///
    /// The files that still need to be copied into the instance are left in `files`. That includes the modpack itself
    /// if some of its files are missing, because then only the modpack knows what still has to be downloaded.
    pub(crate) async fn create_instance_from_modpack(
        &self,
        name: Option<Arc<str>>,
        source: &ContentSource,
        files: &mut Vec<InstallFromContentLibrary>,
        modal_action: &ModalAction,
    ) -> Option<InstanceContentDirectories> {
        let pack_index = files.iter().position(|file| file.mod_summary.extra.modpack_files().is_some())?;
        let pack = files[pack_index].mod_summary.clone();

        let requirements = match pack_requirements(&pack) {
            Ok(requirements) => requirements,
            Err(err) => {
                modal_action.set_finished_with_error(err.to_string().into());
                return None;
            },
        };

        let (minecraft_version, loader) = (requirements.minecraft_version, requirements.loader);
        let mut configuration = InstanceConfiguration::new(minecraft_version, loader);
        configuration.preferred_loader_version = self.preferred_loader_version(&requirements).await;
        configuration.is_modpack = true;
        let github = {
            let from = files[pack_index].from.clone();
            tokio::task::spawn_blocking(move || crate::github_sync::link_from_pack(&from)).await.ok().flatten()
        };
        // Without the state that is saved at the end, nothing is updated automatically
        configuration.github = github.as_ref().map(|github| GithubLink { repo: github.repo.clone(), auto_update: true });

        let icon = match self.fetch_project_icon(source).await {
            Some(icon) => Some(icon),
            None => pack.png_icon.as_ref().and_then(|bytes| encode_icon(bytes)),
        };

        let name = name.or_else(|| pack.name.clone());
        let name = name.as_deref().unwrap_or("New Instance");
        let Some(instance_dir) = self.create_instance_sanitized_with(name, configuration, icon.map(EmbeddedOrRaw::Raw)) else {
            modal_action.set_finished_with_error("Unable to create an instance for the modpack".into());
            return None;
        };

        let dot_minecraft = instance_dir.join(".minecraft");
        let directories = InstanceContentDirectories {
            content_folders: EnumMap::from_fn(|folder: ContentFolder| dot_minecraft.join(folder.folder_name()).into()),
            dot_minecraft: dot_minecraft.into(),
        };

        let mut plan = {
            let pack = pack.clone();
            let content_library_dir = self.directories.content_library_dir.clone();
            tokio::task::spawn_blocking(move || plan_unpack(&pack.extra, &content_library_dir)).await.unwrap()
        };

        if !plan.missing.is_empty() {
            self.report_failed_files("are missing, so the modpack was added without unpacking it. \
                Start the instance to download them again, then unpack the modpack in its Mods tab", &plan.missing);
            return Some(directories);
        }

        // The newest version of a synced file is copied to every instance, so the pack would change all of them
        plan.files.retain(|path, _| !matches!(path, InstancePath::InDotMinecraft(path) if crate::share::keeps_own_file(self, path.as_str())));

        let tracker = modal_action.push_tracker("Unpacking modpack".into());
        tracker.set_total(plan.files.len());

        let failed = {
            let directories = directories.clone();
            let tracker = tracker.clone();
            let files = plan.files.into_iter().collect::<Vec<_>>();
            tokio::task::spawn_blocking(move || {
                files.into_par_iter().filter_map(|(path, source)| {
                    let result = write_unpacked(&directories, &path, &source);
                    tracker.add_count(1);
                    let err = result.err()?;
                    let target = directories.resolve(path);
                    log::error!("Unable to unpack {source:?} to {target:?}: {err:?}");
                    Some(target.file_name().unwrap_or_default().to_string_lossy().into_owned())
                }).collect::<Vec<_>>()
            }).await.unwrap()
        };

        tracker.set_finished(ProgressTrackerFinishType::from_err(!failed.is_empty()));
        self.report_failed_files("from the modpack aren't mods, resource packs or shaders and were skipped", &plan.skipped);

        if !failed.is_empty() {
            // Keep the modpack, the failed files can only be recovered from it
            self.report_failed_files("from the modpack couldn't be written, so the modpack was kept in the Mods tab", &failed);
            return Some(directories);
        }

        self.record_installed_files(instance_dir.as_path().into(), unpacked_content(&pack.extra, &directories), loader, minecraft_version).await;

        if let Some(github) = github && let Err(error) = crate::github_sync::remember_installed(&instance_dir, &github, &pack) {
            self.send.send_error(error);
        }

        files.remove(pack_index);
        files.retain(|file| !pack_contains(&pack, &file.mod_summary));

        Some(directories)
    }

    pub(crate) async fn preferred_loader_version(&self, requirements: &PackRequirements) -> Option<Ustr> {
        let loader_version = requirements.loader_version.as_deref()?;
        if requirements.loader != Loader::Forge {
            return Some(loader_version.into());
        }

        let minecraft_version = requirements.minecraft_version;
        match self.meta.fetch(ForgeInstallerMavenMetadataItem).await {
            Ok(manifest) => {
                let version = find_forge_version(&manifest.0, minecraft_version, loader_version);
                if version.is_none() {
                    self.send.send_warning(format!("Forge {loader_version} from the modpack doesn't exist, the newest one will be used instead"));
                }
                version
            },
            Err(err) => {
                log::warn!("Unable to check the Forge version of a modpack: {err:?}");
                Some(format!("{minecraft_version}-{loader_version}").into())
            },
        }
    }

    /// The icon is only decoration, so any failure just means that there is none
    async fn fetch_project_icon(&self, source: &ContentSource) -> Option<UniqueBytes> {
        let url = match source {
            ContentSource::ModrinthProject { project_id } => {
                let request = ModrinthProjectRequest { project_id: project_id.clone() };
                self.meta.fetch(ModrinthProjectMetadataItem(&request)).await.ok()?.icon_url.clone()?
            },
            ContentSource::CurseforgeProject { project_id } => {
                let project = self.meta.fetch(CurseforgeProjectItem { project_id: *project_id }).await.ok()?;
                project.logo.as_ref()?.thumbnail_url.clone()
            },
            _ => return None,
        };

        let download = async {
            let response = self.http_client_provider.redirecting().get(&*url).send().await?.error_for_status()?;
            if response.content_length().is_some_and(|length| length > MAX_ICON_BYTES) {
                return Ok(None);
            }
            response.bytes().await.map(Some)
        };
        let bytes = match tokio::time::timeout(std::time::Duration::from_secs(10), download).await {
            Ok(Ok(bytes)) => bytes?,
            Ok(Err(err)) => {
                log::warn!("Unable to download the icon of a modpack: {err:?}");
                return None;
            },
            Err(_) => {
                log::warn!("Downloading the icon of a modpack took too long");
                return None;
            },
        };
        tokio::task::spawn_blocking(move || encode_icon(&bytes)).await.ok()?
    }
}

#[cfg(test)]
mod tests {
    use sha1::{Digest, Sha1};

    use super::*;

    fn dependencies(entries: &[(&str, &str)]) -> IndexMap<Arc<str>, Arc<str>> {
        entries.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect()
    }

    fn curseforge(version: &str, loader: &str) -> CurseforgeModpackMinecraft {
        serde_json::from_value(serde_json::json!({
            "version": version,
            "modLoaders": [{ "id": loader, "primary": true }],
        })).unwrap()
    }

    fn builtin(path: ModpackFilePath, default_disabled: bool) -> ModpackFile {
        ModpackFile {
            source: ModpackFileSource::Builtin { bytes: Arc::from(*b"content") },
            path,
            hash: [1; 20],
            summary: None,
            default_disabled,
            disabled_third_party_downloads: false,
        }
    }

    fn path(path: &str) -> ModpackFilePath {
        ModpackFilePath::Path(SafePath::new(path).unwrap())
    }

    #[test]
    fn reads_requirements() {
        let fabric = modrinth_requirements(&dependencies(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.10")])).unwrap();
        assert_eq!((fabric.minecraft_version.as_str(), fabric.loader), ("1.21.1", Loader::Fabric));
        assert_eq!(fabric.loader_version.as_deref(), Some("0.16.10"));

        let forge = curseforge_requirements(&curseforge("1.20.1", "forge-47.2.0")).unwrap();
        assert_eq!((forge.loader, forge.loader_version.as_deref()), (Loader::Forge, Some("47.2.0")));

        let neoforge = curseforge_requirements(&curseforge("1.21.1", "neoforge-21.1.90")).unwrap();
        assert_eq!((neoforge.loader, neoforge.loader_version.as_deref()), (Loader::NeoForge, Some("21.1.90")));
    }

    #[test]
    fn reads_quilt_requirements() {
        let modrinth = modrinth_requirements(&dependencies(&[("minecraft", "1.21"), ("quilt-loader", "0.26.0")])).unwrap();
        let curseforge = curseforge_requirements(&curseforge("1.21", "quilt-0.26.0")).unwrap();
        for pack in [modrinth, curseforge] {
            assert_eq!((pack.loader, pack.loader_version.as_deref()), (Loader::Quilt, Some("0.26.0")));
        }
    }

    #[test]
    fn refuses_packs_it_cannot_run() {
        assert!(matches!(modrinth_requirements(&dependencies(&[("minecraft", "1.21"), ("rift-loader", "0.26")])), Err(PackError::UnsupportedLoader(_))));
        assert!(matches!(curseforge_requirements(&curseforge("1.12.2", "liteloader-1.12.2")), Err(PackError::UnsupportedLoader(_))));
        assert_eq!(modrinth_requirements(&dependencies(&[("forge", "47.2.0")])), Err(PackError::NoMinecraftVersion));
    }

    #[test]
    fn finds_forge_versions() {
        let versions = ["1.20.1-47.2.0", "1.20.1-47.2.20", "1.7.10-10.13.4.1614-1.7.10"].map(Ustr::from);
        let find = |minecraft: &str, loader| find_forge_version(&versions, minecraft.into(), loader).map(|v| v.as_str());
        assert_eq!(find("1.20.1", "47.2.0"), Some("1.20.1-47.2.0"));
        assert_eq!(find("1.7.10", "10.13.4.1614"), Some("1.7.10-10.13.4.1614-1.7.10"));
        assert_eq!(find("1.20.1", "47.2"), None);
    }

    #[test]
    fn packs_share_only_identical_mods() {
        let dir = crate::fs::test_dir();
        let library = dir.join("library");
        let download = |file_path: &str, content: &[u8]| {
            let hash: [u8; 20] = Sha1::digest(content).into();
            let file = ModpackFile {
                source: ModpackFileSource::DownloadCurseforge { file_id: 1 },
                hash,
                ..builtin(path(file_path), false)
            };
            // Files that are already in the library aren't downloaded again
            let library_path = crate::fs::create_content_library_path(&library, hash, file.path.extension());
            if !library_path.exists() {
                std::fs::create_dir_all(library_path.parent().unwrap()).unwrap();
                std::fs::write(library_path, content).unwrap();
            }
            file
        };
        let import = |name: &str, files: Vec<ModpackFile>| {
            let root = dir.join(name);
            let directories = InstanceContentDirectories {
                content_folders: EnumMap::from_fn(|folder: ContentFolder| root.join(folder.folder_name()).into()),
                dot_minecraft: root.clone().into(),
            };
            let plan = plan_unpack(&ContentType::ModrinthModpack { files: files.into(), dependencies: Default::default() }, &library);
            assert!(plan.missing.is_empty() && plan.skipped.is_empty());
            for (path, source) in &plan.files {
                write_unpacked(&directories, path, source).unwrap();
            }
            root
        };

        // The second pack has the same version of one mod under another name, and another version of a mod under the same name
        let one = import("one", vec![
            download("mods/same.jar", b"same"), download("mods/mod.jar", b"version 1"), download("config/a.txt", b"config"),
        ]);
        let two = import("two", vec![
            download("mods/renamed.jar", b"same"), download("mods/mod.jar", b"version 2"), download("config/a.txt", b"config"),
        ]);

        let shared = |a: &str, b: &str| {
            crate::fs::FileMetadata::new(&one.join(a)).unwrap().is_same(&crate::fs::FileMetadata::new(&two.join(b)).unwrap())
        };
        assert!(!shared("mods/mod.jar", "mods/mod.jar"));
        assert_eq!(std::fs::read(one.join("mods/mod.jar")).unwrap(), b"version 1");
        assert_eq!(std::fs::read(two.join("mods/mod.jar")).unwrap(), b"version 2");
        assert!(!shared("config/a.txt", "config/a.txt"));
        // File systems with copy on write share the content without a link
        if reflink_copy::reflink(one.join("mods/mod.jar"), dir.join("reflink")).is_err() {
            assert!(shared("mods/same.jar", "mods/renamed.jar"));
        }

        // Removing or replacing a mod in one instance leaves the other one alone
        std::fs::remove_file(one.join("mods/same.jar")).unwrap();
        crate::fs::write_safe(&one.join("mods/mod.jar"), b"version 3").unwrap();
        assert_eq!(std::fs::read(two.join("mods/renamed.jar")).unwrap(), b"same");
        assert_eq!(std::fs::read(two.join("mods/mod.jar")).unwrap(), b"version 2");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unpacks_files_where_the_game_expects_them() {
        let dir = std::env::temp_dir().join(format!("unlucky-modpack-test-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        let directories = InstanceContentDirectories {
            content_folders: EnumMap::from_fn(|folder: ContentFolder| dir.join(folder.folder_name()).into()),
            dot_minecraft: dir.clone().into(),
        };
        let content = ContentType::ModrinthModpack {
            files: Arc::from([
                builtin(path("mods/a.jar"), false),
                builtin(path("mods/b.jar"), true),
                builtin(path("config/sub/c.toml"), false),
                builtin(path("options.txt"), false),
                builtin(ModpackFilePath::Filename(SafePath::new("unknown.jar").unwrap()), false),
                builtin(ModpackFilePath::Filename(SafePath::new("unknown.bin").unwrap()), false),
                ModpackFile {
                    source: ModpackFileSource::DownloadCurseforge { file_id: 1 },
                    ..builtin(path("mods/missing.jar"), false)
                },
            ]),
            dependencies: Default::default(),
        };

        let plan = plan_unpack(&content, &dir.join("library"));
        assert_eq!(plan.skipped, ["unknown.bin"]);
        assert_eq!(plan.missing, ["mods/missing.jar"]);
        for (path, source) in &plan.files {
            write_unpacked(&directories, path, source).unwrap();
        }
        for file in ["mods/a.jar", "mods/b.jar.disabled", "config/sub/c.toml", "options.txt", "mods/unknown.jar"] {
            assert!(dir.join(file).is_file(), "{file} is missing");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
