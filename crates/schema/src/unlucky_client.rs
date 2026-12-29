//! GitHub releases of our Fabric mods for players, Unlucky Client and Unlucky Performance.

use std::sync::Arc;

use serde::Deserialize;

/// Their releases are named the same way, and both need Fabric API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnluckyMod {
    Client,
    /// The performance modules of the client on their own. Does nothing next to the client.
    Performance,
}

impl UnluckyMod {
    pub const ALL: [Self; 2] = [Self::Client, Self::Performance];

    pub fn from_mod_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unlucky_mod| unlucky_mod.mod_id() == id)
    }

    pub fn mod_id(self) -> &'static str {
        match self {
            Self::Client => "unlucky",
            Self::Performance => "unlucky-performance",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Client => "Unlucky Client",
            Self::Performance => "Unlucky Performance",
        }
    }

    fn repository(self) -> &'static str {
        match self {
            Self::Client => "UnluckyUtilityMod",
            Self::Performance => "UnluckyPerformance",
        }
    }

    pub fn releases_url(self) -> String {
        format!("https://api.github.com/repos/lucieneth/{}/releases?per_page=100", self.repository())
    }

    /// Whether a github.com link leads to a file of this mod
    pub fn is_download(self, url: &str) -> bool {
        url.contains(&format!("/lucieneth/{}/", self.repository()))
    }
}

/// Newest release first, as GitHub returns them.
#[derive(Deserialize, Debug, Clone)]
#[serde(transparent)]
pub struct UnluckyClientReleases(pub Vec<UnluckyClientRelease>);

#[derive(Deserialize, Debug, Clone)]
pub struct UnluckyClientRelease {
    /// "v<version>"
    #[serde(default)]
    pub tag_name: Arc<str>,
    /// "<mod name> <version> - <minecraft version>"
    pub name: Option<Arc<str>>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<UnluckyClientAsset>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct UnluckyClientAsset {
    pub name: Arc<str>,
    pub size: usize,
    /// "sha256:<hex>"
    pub digest: Option<Arc<str>>,
    pub browser_download_url: Arc<str>,
}

#[derive(Debug, Clone, Copy)]
pub enum UnluckyClientCheck<'a> {
    UpToDate,
    Update(&'a UnluckyClientAsset),
    /// The installed version isn't a number, as in local "dev" builds.
    UnknownVersion,
    /// No release supports the Minecraft version.
    NotFound,
}

impl UnluckyClientAsset {
    pub fn sha256(&self) -> Option<&str> {
        self.digest.as_deref()?.strip_prefix("sha256:")
    }
}

impl UnluckyClientReleases {
    /// The newest stable jar built for the same major.minor version of Minecraft.
    pub fn jar_for(&self, minecraft_version: &str) -> Option<&UnluckyClientAsset> {
        self.newest_for(minecraft_version).map(|(_, asset)| asset)
    }

    /// Compares an installed version such as "2.7" with the release that fits the Minecraft version.
    pub fn check(&self, installed_version: &str, minecraft_version: &str) -> UnluckyClientCheck<'_> {
        let installed = version_numbers(installed_version);
        if installed.is_none() {
            return UnluckyClientCheck::UnknownVersion;
        }

        // A build newer than everything published is the developer's own, so don't offer to replace it
        if self.stable().all(|release| version_numbers(&release.tag_name) < installed) {
            return UnluckyClientCheck::UpToDate;
        }

        match self.newest_for(minecraft_version) {
            Some((release, _)) if version_numbers(&release.tag_name) == installed => UnluckyClientCheck::UpToDate,
            Some((_, asset)) => UnluckyClientCheck::Update(asset),
            None => UnluckyClientCheck::NotFound,
        }
    }

    pub(crate) fn stable(&self) -> impl Iterator<Item = &UnluckyClientRelease> {
        self.0.iter().filter(|release| !release.draft && !release.prerelease)
    }

    fn newest_for(&self, minecraft_version: &str) -> Option<(&UnluckyClientRelease, &UnluckyClientAsset)> {
        let wanted = major_minor(minecraft_version)?;
        self.stable()
            .filter(|release| {
                release.name.as_deref()
                    .and_then(|name| name.rsplit_once(" - "))
                    .and_then(|(_, version)| major_minor(version.trim())) == Some(wanted)
            })
            .find_map(|release| {
                let asset = release.assets.iter().find(|asset| asset.name.ends_with(".jar"))?;
                Some((release, asset))
            })
    }
}

/// "v2.6.1-dev" becomes [2, 6, 1]. None if it doesn't start with a number.
fn version_numbers(version: &str) -> Option<Vec<u32>> {
    let version = version.trim().trim_start_matches('v');
    let numbers = version.split(['-', '+', ' ']).next()?;
    numbers.split('.').map(|part| part.parse().ok()).collect()
}

/// None for anything that isn't a plain release number, such as a snapshot.
fn major_minor(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.').map(|part| part.parse::<u32>());
    let result = (parts.next()?.ok()?, parts.next()?.ok()?);
    parts.all(|part| part.is_ok()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn releases() -> UnluckyClientReleases {
        serde_json::from_str(r#"[
            {"tag_name": "v3.0", "name": "Unlucky Client 3.0 - 26.4.1", "draft": false, "prerelease": true, "assets": [
                {"name": "unlucky-3.0.jar", "size": 1, "digest": null, "browser_download_url": "x"}]},
            {"tag_name": "v2.8", "name": "Unlucky Client 2.8 - 26.4.1", "draft": false, "prerelease": false, "assets": [
                {"name": "notes.txt", "size": 1, "digest": null, "browser_download_url": "x"},
                {"name": "unlucky-2.8.jar", "size": 7, "digest": "sha256:abcd", "browser_download_url": "x"}]},
            {"tag_name": "v2.7", "name": "Unlucky Client 2.7 - 26.4.1", "assets": [
                {"name": "unlucky-2.7.jar", "size": 1, "digest": null, "browser_download_url": "x"}]},
            {"tag_name": "v2.6", "name": "Unlucky Client 2.6 - 26.3", "assets": [
                {"name": "unlucky-2.6.jar", "size": 1, "digest": null, "browser_download_url": "x"}]},
            {"tag_name": "v2.0", "name": "Unlucky Client 2.0", "assets": [
                {"name": "unlucky-2.0.jar", "size": 1, "digest": null, "browser_download_url": "x"}]},
            {"name": null, "assets": []}
        ]"#).unwrap()
    }

    #[test]
    fn picks_newest_stable_jar_for_the_minecraft_version() {
        let releases = releases();
        let name = |version| releases.jar_for(version).map(|asset| &*asset.name);
        assert_eq!(name("26.4"), Some("unlucky-2.8.jar"));
        assert_eq!(name("26.4.1"), Some("unlucky-2.8.jar"));
        assert_eq!(name("26.3.2"), Some("unlucky-2.6.jar"));
        assert_eq!(releases.jar_for("26.4").unwrap().sha256(), Some("abcd"));
    }

    #[test]
    fn tells_the_mods_apart() {
        assert_eq!(UnluckyMod::from_mod_id("unlucky"), Some(UnluckyMod::Client));
        assert_eq!(UnluckyMod::from_mod_id("unlucky-performance"), Some(UnluckyMod::Performance));
        assert_eq!(UnluckyMod::from_mod_id("unlucky-performance-test"), None);

        let url = "https://github.com/lucieneth/UnluckyPerformance/releases/download/v1.0.1/unlucky-performance-1.0.1.jar";
        assert!(UnluckyMod::Performance.is_download(url));
        assert!(!UnluckyMod::Client.is_download(url));
    }

    #[test]
    fn checks_the_installed_version() {
        let releases = releases();
        let check = |installed, minecraft| match releases.check(installed, minecraft) {
            UnluckyClientCheck::UpToDate => "up to date",
            UnluckyClientCheck::Update(asset) => &*asset.name,
            UnluckyClientCheck::UnknownVersion => "unknown",
            UnluckyClientCheck::NotFound => "not found",
        };
        assert_eq!(check("2.8", "26.4.1"), "up to date");
        assert_eq!(check("v2.8", "26.4.1"), "up to date");
        assert_eq!(check("2.7", "26.4.1"), "unlucky-2.8.jar");
        assert_eq!(check("2.7.10", "26.4.1"), "unlucky-2.8.jar");
        assert_eq!(check("vdev", "26.4.1"), "unknown");
        assert_eq!(check("", "26.4.1"), "unknown");
        // Newer than anything published
        assert_eq!(check("2.10-dev", "26.4.1"), "up to date");
        // Built for another Minecraft version
        assert_eq!(check("2.8", "26.3"), "unlucky-2.6.jar");
        assert_eq!(check("2.6", "26.3"), "up to date");
        assert_eq!(check("2.8", "1.21.4"), "not found");
    }

    #[test]
    fn finds_nothing_for_unsupported_versions() {
        let releases = releases();
        for version in ["1.21.4", "26.5", "26.4-snapshot-1", "26w10a", ""] {
            assert!(releases.jar_for(version).is_none(), "{version}");
        }
    }
}
