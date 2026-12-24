//! The mods of an instance as one flat list, with the ones inside of a modpack.

use std::{path::Path, sync::Arc};

use bridge::{
    instance::{ContentFolder, InstanceContentID, InstanceContentSummary, InstanceID, InstancePath, ModpackFileSource},
    message::{HostingModFile, MessageToBackend},
    safe_path::SafePath,
};
use gpui::SharedString;
use schema::{
    content::ContentSource,
    hosting::{ModSource, ServerMod},
};

use super::shared;

#[derive(Clone)]
pub(super) struct LocalMod {
    /// Without `.disabled`
    pub file: Arc<str>,
    /// What the mod calls itself, `sodium`
    pub mod_id: Option<Arc<str>>,
    pub project_id: Option<Arc<str>>,
    pub name: Option<Arc<str>>,
    pub version: Arc<str>,
    pub enabled: bool,
    pub origin: Origin,
}

#[derive(Clone)]
pub(super) enum Origin {
    Folder { id: InstanceContentID, path: SafePath },
    Modpack { id: InstanceContentID, path: Arc<str>, disabled_default: bool, file: HostingModFile },
}

/// Everything in the mods folder, modpacks are replaced by the mods they hold.
pub(super) fn local_mods(content: &[InstanceContentSummary]) -> Vec<LocalMod> {
    let mut mods = Vec::new();
    for item in content {
        let Some(files) = item.content_summary.extra.modpack_files() else {
            mods.push(LocalMod {
                file: item.filename.strip_suffix(".disabled").unwrap_or(&item.filename).into(),
                mod_id: item.content_summary.id.clone(),
                project_id: match &item.content_source {
                    ContentSource::ModrinthProject { project_id } => Some(project_id.clone()),
                    _ => None,
                },
                name: item.content_summary.name.clone(),
                version: item.content_summary.version_str.clone(),
                enabled: item.enabled,
                origin: Origin::Folder { id: item.id, path: item.relative_path.clone() },
            });
            continue;
        };
        for file in files.iter() {
            let Some(InstancePath::InContentFolder { folder: ContentFolder::Mods, path }) = file.instance_path() else { continue };
            let Some(filename) = path.file_name() else { continue };
            let summary = file.summary.as_ref();
            let mod_id = summary.and_then(|summary| summary.id.clone());
            let name = summary.and_then(|summary| summary.name.clone());
            let enabled = item.disabled_children.is_enabled(file.default_disabled, mod_id.as_deref(), name.as_deref(), file.path.as_str());
            let extension = path.extension().map(Arc::from);
            mods.push(LocalMod {
                file: filename.into(),
                project_id: None,
                version: summary.map_or_else(|| "".into(), |summary| summary.version_str.clone()),
                enabled: item.enabled && enabled,
                origin: Origin::Modpack {
                    id: item.id,
                    path: file.path.as_str().into(),
                    disabled_default: file.default_disabled,
                    file: match &file.source {
                        ModpackFileSource::Builtin { bytes } => HostingModFile::Bytes { hash: file.hash, extension, bytes: bytes.clone() },
                        _ => HostingModFile::Library { hash: file.hash, extension },
                    },
                },
                mod_id,
                name,
            });
        }
    }
    mods
}

impl LocalMod {
    pub fn title(&self) -> SharedString {
        shared(self.name.as_ref().unwrap_or(&self.file))
    }

    pub fn is_same_project(&self, server: &ServerMod) -> bool {
        if server.source == ModSource::Modrinth && let (Some(server), Some(local)) = (&server.project_id, &self.project_id) {
            return server == local;
        }
        self.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case(&server.name))
    }

    /// Where the backend finds the file
    pub fn source(&self, dot_minecraft: &Path) -> HostingModFile {
        match &self.origin {
            Origin::Folder { path, .. } => HostingModFile::Path(path.to_path(&dot_minecraft.join("mods"))),
            Origin::Modpack { file, .. } => file.clone(),
        }
    }

    pub fn set_enabled(&self, instance: InstanceID, enabled: bool) -> MessageToBackend {
        match &self.origin {
            Origin::Folder { id, .. } => MessageToBackend::SetContentEnabled { id: instance, content_ids: vec![*id], enabled },
            Origin::Modpack { id, path, disabled_default, .. } => MessageToBackend::SetContentChildEnabled {
                id: instance,
                content_id: *id,
                child_id: self.mod_id.clone(),
                child_name: self.name.clone(),
                child_filename: path.clone(),
                disabled_default: *disabled_default,
                enabled,
            },
        }
    }
}
