use enumset::EnumSetType;
use serde::{Deserialize, Serialize};

use crate::{curseforge::CurseforgeModLoaderType, modrinth::ModrinthLoader};

#[derive(EnumSetType, Serialize, Deserialize, Debug, Hash, strum::EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum Loader {
    #[serde(alias = "Fabric")]
    Fabric,
    #[serde(alias = "Forge")]
    Forge,
    #[serde(alias = "NeoForge")]
    NeoForge,
    #[serde(alias = "Quilt")]
    Quilt,
    #[serde(other)]
    #[serde(alias = "Vanilla")]
    Vanilla,
}

impl Loader {
    pub fn pretty_name(self) -> &'static str {
        match self {
            Loader::Vanilla => "Vanilla",
            Loader::Fabric => "Fabric",
            Loader::Forge => "Forge",
            Loader::NeoForge => "NeoForge",
            Loader::Quilt => "Quilt",
        }
    }

    pub fn from_name(str: &str) -> Option<Self> {
        match str {
            "Vanilla" | "vanilla" => Some(Self::Vanilla),
            "Fabric" | "fabric" => Some(Self::Fabric),
            "Forge" | "forge" => Some(Self::Forge),
            "NeoForge" | "neoforge" => Some(Self::NeoForge),
            "Quilt" | "quilt" => Some(Self::Quilt),
            _ => None,
        }
    }

    pub fn as_modrinth_loader(self) -> ModrinthLoader {
        match self {
            Loader::Vanilla => ModrinthLoader::Unknown,
            Loader::Fabric => ModrinthLoader::Fabric,
            Loader::Forge => ModrinthLoader::Forge,
            Loader::NeoForge => ModrinthLoader::NeoForge,
            Loader::Quilt => ModrinthLoader::Quilt,
        }
    }

    /// The loaders whose mods run on this one, best match first. Quilt also runs Fabric mods.
    pub fn modrinth_loaders(self) -> &'static [ModrinthLoader] {
        match self {
            Loader::Vanilla => &[],
            Loader::Fabric => &[ModrinthLoader::Fabric],
            Loader::Forge => &[ModrinthLoader::Forge],
            Loader::NeoForge => &[ModrinthLoader::NeoForge],
            Loader::Quilt => &[ModrinthLoader::Quilt, ModrinthLoader::Fabric],
        }
    }

    /// The loaders whose mods run on this one, best match first. Quilt also runs Fabric mods.
    pub fn curseforge_loaders(self) -> &'static [CurseforgeModLoaderType] {
        match self {
            Loader::Vanilla => &[],
            Loader::Fabric => &[CurseforgeModLoaderType::Fabric],
            Loader::Forge => &[CurseforgeModLoaderType::Forge],
            Loader::NeoForge => &[CurseforgeModLoaderType::NeoForge],
            Loader::Quilt => &[CurseforgeModLoaderType::Quilt, CurseforgeModLoaderType::Fabric],
        }
    }

    /// Whether mods made for `other` run on this loader
    pub fn runs_mods_for(self, other: Loader) -> bool {
        self == other || (self == Loader::Quilt && other == Loader::Fabric)
    }

    pub fn as_curseforge_loader(&self) -> CurseforgeModLoaderType {
        match self {
            Loader::Vanilla => CurseforgeModLoaderType::Any,
            Loader::Fabric => CurseforgeModLoaderType::Fabric,
            Loader::Forge => CurseforgeModLoaderType::Forge,
            Loader::NeoForge => CurseforgeModLoaderType::NeoForge,
            Loader::Quilt => CurseforgeModLoaderType::Quilt,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quilt_runs_fabric_mods_but_not_the_other_way_round() {
        assert!(Loader::Quilt.runs_mods_for(Loader::Quilt));
        assert!(Loader::Quilt.runs_mods_for(Loader::Fabric));
        assert!(!Loader::Quilt.runs_mods_for(Loader::Forge));
        assert!(!Loader::Fabric.runs_mods_for(Loader::Quilt));
        assert_eq!(Loader::Quilt.modrinth_loaders(), [ModrinthLoader::Quilt, ModrinthLoader::Fabric]);
    }

    #[test]
    fn unknown_loaders_still_read_as_vanilla() {
        assert_eq!(serde_json::from_str::<Loader>("\"quilt\"").unwrap(), Loader::Quilt);
        assert_eq!(serde_json::from_str::<Loader>("\"Quilt\"").unwrap(), Loader::Quilt);
        assert_eq!(serde_json::from_str::<Loader>("\"rift\"").unwrap(), Loader::Vanilla);
    }
}
