//! Our mods for Fabric servers. Each has its own GitHub repository with one jar for every Minecraft version.

use crate::unlucky_client::{UnluckyClientAsset, UnluckyClientReleases};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnluckyPlugin {
    Events,
    GreenText,
    Mobs,
    Scoreboard,
    Tablist,
    Welcomer,
}

impl UnluckyPlugin {
    pub const ALL: [Self; 6] = [Self::Events, Self::GreenText, Self::Mobs, Self::Scoreboard, Self::Tablist, Self::Welcomer];

    /// Also the end of the repository's name and of the jar's name before the version
    pub fn name(self) -> &'static str {
        match self {
            Self::Events => "Events",
            Self::GreenText => "GreenText",
            Self::Mobs => "Mobs",
            Self::Scoreboard => "Scoreboard",
            Self::Tablist => "Tablist",
            Self::Welcomer => "Welcomer",
        }
    }

    pub fn needs_fabric_api(self) -> bool {
        self == Self::GreenText
    }

    pub fn releases_url(self) -> String {
        format!("https://api.github.com/repos/lucieneth/UnluckySMP-{}/releases?per_page=100", self.name())
    }

    pub fn file_name(self, minecraft_version: &str) -> String {
        format!("UnluckySMP-{}.{minecraft_version}.jar", self.name())
    }

    /// Whether a file on a server is this plugin, for any version of Minecraft
    pub fn is_file(self, file: &str) -> bool {
        let start = format!("unluckysmp-{}", self.name().to_lowercase());
        file.to_lowercase().strip_prefix(&start).is_some_and(|rest| rest.starts_with(['.', '-', '_', ' ']))
    }

    /// Only a jar for exactly this version of Minecraft, others would keep the server from starting.
    /// Found by the name of the file, because tags are not always just the version.
    pub fn jar_for<'a>(self, releases: &'a UnluckyClientReleases, minecraft_version: &str) -> Option<&'a UnluckyClientAsset> {
        let wanted = self.file_name(minecraft_version);
        releases.stable().flat_map(|release| &release.assets).find(|asset| *asset.name == *wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_newest_jar_for_exactly_this_version() {
        let releases: UnluckyClientReleases = serde_json::from_str(r#"[
            {"tag_name": "26.4.1-v1.3", "prerelease": true, "assets": [
                {"name": "UnluckySMP-Tablist.26.4.1.jar", "size": 3, "digest": null, "browser_download_url": "x"}]},
            {"tag_name": "26.4.1-v1.2", "assets": [
                {"name": "UnluckySMP-Tablist.26.4.1.jar", "size": 2, "digest": null, "browser_download_url": "x"}]},
            {"tag_name": "26.2-v1.2", "assets": [
                {"name": "UnluckySMP-Tablist.26.2.jar", "size": 2, "digest": null, "browser_download_url": "x"}]},
            {"tag_name": "26.2", "assets": [
                {"name": "UnluckySMP-Tablist.26.2.jar", "size": 1, "digest": null, "browser_download_url": "x"}]}
        ]"#).unwrap();
        let size = |version| UnluckyPlugin::Tablist.jar_for(&releases, version).map(|asset| asset.size);
        assert_eq!(size("26.4.1"), Some(2));
        assert_eq!(size("26.2"), Some(2));
        assert_eq!(size("26.4"), None);
        assert_eq!(size("26.3"), None);
    }

    #[test]
    fn recognizes_its_files() {
        assert!(UnluckyPlugin::Mobs.is_file("UnluckySMP-Mobs.26.4.1.jar"));
        assert!(UnluckyPlugin::Mobs.is_file("unluckysmp-mobs-1.0.jar.disabled"));
        assert!(!UnluckyPlugin::Mobs.is_file("UnluckySMP-MobsExtra.26.4.1.jar"));
        assert!(!UnluckyPlugin::Mobs.is_file("UnluckySMP-Events.26.4.1.jar"));
    }
}
