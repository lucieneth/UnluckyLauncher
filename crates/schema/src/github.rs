use std::{collections::BTreeSet, sync::Arc};

use serde::{Deserialize, Serialize};

/// The name of a GitHub repository, like `owner/name`. It ends up in urls, so only valid names can be created.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Hash)]
#[serde(try_from = "String", into = "String")]
pub struct GithubRepo(Arc<str>);

/// What the owner chose the last time, so that the next version doesn't have to be put together again
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishedPack {
    pub name: Arc<str>,
    pub version: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Arc<str>>,
    /// Paths without `.disabled`
    pub included: BTreeSet<Arc<str>>,
    pub skipped: BTreeSet<Arc<str>>,
}

impl PublishedPack {
    /// Nothing is known about files that were added since
    pub fn is_included(&self, path: &str) -> Option<bool> {
        let path = path.strip_suffix(".disabled").unwrap_or(path);
        if self.included.contains(path) {
            Some(true)
        } else {
            self.skipped.contains(path).then_some(false)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidGithubRepo;

impl std::fmt::Display for InvalidGithubRepo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Enter the repository as owner/name or as a link to it on github.com")
    }
}

impl std::error::Error for InvalidGithubRepo {}

impl GithubRepo {
    /// Accepts `owner/name` and the links that people copy from GitHub
    pub fn parse(text: &str) -> Result<Self, InvalidGithubRepo> {
        let text = text.trim();
        let mut rest = text;
        if let Some(ssh) = rest.strip_prefix("git@github.com:") {
            rest = ssh;
        } else {
            let had_scheme = ["https://", "http://"].iter().find_map(|scheme| rest.strip_prefix(scheme));
            let without_scheme = had_scheme.unwrap_or(rest);
            let without_scheme = without_scheme.strip_prefix("www.").unwrap_or(without_scheme);
            match without_scheme.strip_prefix("github.com/") {
                Some(path) => rest = path,
                None if had_scheme.is_some() => return Err(InvalidGithubRepo),
                None => {},
            }
        }

        let is_link = rest.len() != text.len();
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let mut parts = rest.trim_end_matches('/').split('/');
        let (Some(owner), Some(name)) = (parts.next(), parts.next()) else {
            return Err(InvalidGithubRepo);
        };
        // Links to a file or branch still say which repository it is
        if !is_link && parts.next().is_some() {
            return Err(InvalidGithubRepo);
        }
        let name = name.strip_suffix(".git").unwrap_or(name);

        let valid_owner = !owner.is_empty() && owner.len() <= 39 && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let valid_name = !name.is_empty() && name.len() <= 100 && name != "." && name != ".."
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !valid_owner || !valid_name {
            return Err(InvalidGithubRepo);
        }
        Ok(Self(format!("{owner}/{name}").into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// GitHub doesn't tell apart upper and lower case in names
    pub fn is_same(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{}", self.0)
    }
}

impl TryFrom<String> for GithubRepo {
    type Error = InvalidGithubRepo;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<GithubRepo> for String {
    fn from(repo: GithubRepo) -> Self {
        repo.0.to_string()
    }
}

impl std::fmt::Display for GithubRepo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_names_and_links() {
        for text in [
            "lucien/my.pack", " lucien/my.pack ", "https://github.com/lucien/my.pack", "github.com/lucien/my.pack/",
            "https://github.com/lucien/my.pack.git", "git@github.com:lucien/my.pack.git", "https://www.github.com/lucien/my.pack/tree/main?tab=readme",
        ] {
            assert_eq!(GithubRepo::parse(text).unwrap().as_str(), "lucien/my.pack", "{text}");
        }
    }

    #[test]
    fn refuses_everything_else() {
        for text in ["", "lucien", "lucien/", "/pack", "a/b/c", "a/..", "a/b c", "a/b%2F", "https://example.com/a/b", "../../x", "a@evil.com/b"] {
            assert_eq!(GithubRepo::parse(text), Err(InvalidGithubRepo), "{text}");
        }
    }
}
