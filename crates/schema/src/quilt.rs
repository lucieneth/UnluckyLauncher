use std::{collections::HashMap, sync::Arc};

use serde::Deserialize;
use ustr::Ustr;

use crate::{
    fabric_mod::{FabricModJson, Icon, Person},
    version::LaunchArguments,
};

pub const QUILT_LOADER_MANIFEST_URL: &str = "https://meta.quiltmc.org/v3/versions/loader";

/// Every published version of the loader, newest first
#[derive(Deserialize, Debug)]
pub struct QuiltLoaderManifest(pub Vec<QuiltLoaderVersion>);

#[derive(Deserialize, Debug)]
pub struct QuiltLoaderVersion {
    pub version: Ustr,
}

impl QuiltLoaderManifest {
    /// The newest release, or the newest beta when nothing has been released.
    /// Quilt marks betas only in the version itself, like `0.30.0-beta.2`.
    pub fn latest(&self) -> Option<Ustr> {
        let release = self.0.iter().find(|loader| !loader.version.contains('-'));
        Some(release.or_else(|| self.0.first())?.version)
    }
}

/// What the loader adds on top of a Minecraft version
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct QuiltProfile {
    pub main_class: Ustr,
    pub arguments: Option<LaunchArguments>,
    pub libraries: Vec<QuiltLibrary>,
}

#[derive(Deserialize, Debug)]
pub struct QuiltLibrary {
    pub name: Ustr,
    /// The Maven repository that has it
    pub url: Ustr,
}

/// `quilt.mod.json`
#[derive(Deserialize, Debug)]
pub struct QuiltModJson {
    pub quilt_loader: QuiltModLoaderSection,
}

#[derive(Deserialize, Debug)]
pub struct QuiltModLoaderSection {
    pub id: Arc<str>,
    pub version: Arc<str>,
    #[serde(default)]
    pub metadata: QuiltModMetadata,
}

#[derive(Deserialize, Debug, Default)]
pub struct QuiltModMetadata {
    pub name: Option<Arc<str>>,
    /// Names with what each person did, which is one role or a list of them
    #[serde(default)]
    pub contributors: serde_json::Map<String, serde_json::Value>,
    pub icon: Option<QuiltIcon>,
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
pub enum QuiltIcon {
    Single(Arc<str>),
    Sizes(HashMap<String, Arc<str>>),
}

impl From<QuiltModJson> for FabricModJson {
    fn from(json: QuiltModJson) -> Self {
        let QuiltModLoaderSection { id, version, metadata } = json.quilt_loader;
        let authors: Vec<Person> =
            metadata.contributors.keys().map(|name| Person::Name(name.as_str().into())).collect();
        FabricModJson {
            id,
            version,
            name: metadata.name,
            authors: (!authors.is_empty()).then_some(authors),
            icon: metadata.icon.map(|icon| match icon {
                QuiltIcon::Single(path) => Icon::Single(path),
                QuiltIcon::Sizes(sizes) => Icon::Sizes(
                    sizes.into_iter().filter_map(|(size, path)| Some((size.parse().ok()?, path))).collect(),
                ),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_skips_betas() {
        let manifest: QuiltLoaderManifest = serde_json::from_str(
            r#"[{"version":"0.31.0-beta.1","build":1},{"version":"0.30.2"},{"version":"0.30.1"}]"#,
        )
        .unwrap();
        assert_eq!(manifest.latest().unwrap(), "0.30.2");

        let only_beta: QuiltLoaderManifest = serde_json::from_str(r#"[{"version":"0.1.0-beta.1"}]"#).unwrap();
        assert_eq!(only_beta.latest().unwrap(), "0.1.0-beta.1");
    }

    #[test]
    fn profile_reads_with_and_without_arguments() {
        let new: QuiltProfile = serde_json::from_str(
            r#"{"id":"q","inheritsFrom":"1.21.11","mainClass":"org.quiltmc.loader.impl.launch.knot.KnotClient",
            "arguments":{"game":[],"jvm":["-XX:-UseBASE64Intrinsics"]},
            "libraries":[{"name":"org.quiltmc:quilt-loader:0.30.2","url":"https://maven.quiltmc.org/repository/release/"}]}"#,
        )
        .unwrap();
        assert_eq!(new.arguments.unwrap().jvm.len(), 1);
        assert_eq!(new.libraries[0].name, "org.quiltmc:quilt-loader:0.30.2");

        let old: QuiltProfile =
            serde_json::from_str(r#"{"mainClass":"a.B","arguments":{"game":[]},"libraries":[]}"#).unwrap();
        assert!(old.arguments.unwrap().jvm.is_empty());
        let none: QuiltProfile = serde_json::from_str(r#"{"mainClass":"a.B","libraries":[]}"#).unwrap();
        assert!(none.arguments.is_none());
    }

    #[test]
    fn mod_json_becomes_the_fabric_form() {
        let json: QuiltModJson = serde_json::from_str(
            r#"{"schema_version":1,"quilt_loader":{"group":"g","id":"example","version":"1.2.3",
            "metadata":{"name":"Example","contributors":{"Ann":"Owner","Bob":["Artist","Author"]},
            "icon":{"32":"small.png","128":"big.png"}}}}"#,
        )
        .unwrap();
        let json = FabricModJson::from(json);
        assert_eq!(&*json.id, "example");
        assert_eq!(json.name.as_deref(), Some("Example"));
        assert_eq!(json.authors.unwrap().iter().map(Person::name).collect::<Vec<_>>(), ["Ann", "Bob"]);
        assert!(matches!(json.icon, Some(Icon::Sizes(sizes)) if sizes.len() == 2));

        let bare: QuiltModJson =
            serde_json::from_str(r#"{"quilt_loader":{"id":"bare","version":"1"}}"#).unwrap();
        assert!(FabricModJson::from(bare).authors.is_none());
    }
}
