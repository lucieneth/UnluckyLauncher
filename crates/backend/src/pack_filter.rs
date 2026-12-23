//! Decides which files of an instance must not be handed to other people.

use std::sync::LazyLock;

use bridge::{safe_path::SafePath, share::LeftOutReason};
use regex::{Regex, bytes};

/// Settings files are tiny, anything above this is data that a mod has downloaded or created
pub const MAX_SETTINGS_FILE_BYTES: u64 = 5 * 1024 * 1024;

const SECRET_WORDS: &[&str] = &[
    "account", "accounts", "alt", "alts", "auth", "cookie", "cookies", "credential", "credentials", "ias", "license",
    "login", "logins", "password", "passwords", "secret", "secrets", "token", "tokens",
];

const PERSONAL_WORDS: &[&str] = &["chests", "friends", "history", "sessions", "stashes", "usercache", "usernamecache", "waypoints"];

const PERSONAL_PATHS: &[&str] = &["config/spark/activity.json"];

const GENERATED_WORDS: &[&str] = &["backup", "backups", "bak", "cache", "caches", "log", "logs", "mapping", "mappings", "old", "tmp"];

const GENERATED_EXTENSIONS: &[&str] = &["srg", "tiny", "tsrg"];

const GENERATED_PATHS: &[&str] = &["config/sodium-fingerprint.json", "config/etf_warnings.json"];

/// Worlds and downloaded content have their own names, which say nothing about what's inside
const FOLDERS_WITH_FREE_NAMES: &[&str] = &["mods", "resourcepacks", "saves", "screenshots", "shaderpacks"];

/// Splits "InGameAccountSwitcher.json" into in, game, account, switcher and json
fn words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut after_lowercase = false;
    for c in name.chars() {
        if (!c.is_alphanumeric() || (after_lowercase && c.is_uppercase())) && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
        after_lowercase = c.is_lowercase();
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn has_word(path: &SafePath, list: &[&str]) -> bool {
    path.as_str().split('/').any(|component| words(component).iter().any(|word| list.contains(&word.as_str())))
}

/// Files where mods keep accounts and tokens, going by their name. The path is relative to .minecraft.
pub fn is_secret_file(path: &SafePath) -> bool {
    if path.first_folder().is_some_and(|folder| FOLDERS_WITH_FREE_NAMES.contains(&folder)) {
        return false;
    }
    has_word(path, SECRET_WORDS)
}

/// Mods name files after the server, so the name alone gives away where someone plays
fn names_a_server(path: &SafePath) -> bool {
    static SERVER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(^|[^0-9.])[0-9]{1,3}(\.[0-9]{1,3}){3}($|[^0-9.]|\.[a-z])|^(mp|multiplayer)_|^(mc|play|smp)\.[a-z0-9.-]+\.[a-z]{2,}|_per_(world|server)$").unwrap()
    });
    path.as_str().split('/').any(|component| SERVER.is_match(component))
}

/// Why a settings file has to stay out of a shared pack, going by its name
pub fn reason_to_leave_out(path: &SafePath) -> Option<LeftOutReason> {
    if is_secret_file(path) {
        return Some(LeftOutReason::Secret);
    }
    if names_a_server(path) || has_word(path, PERSONAL_WORDS) || PERSONAL_PATHS.contains(&path.as_str())
        // One file for each world and server, named after it
        || path.as_str().starts_with("config/litematica/litematica_")
    {
        return Some(LeftOutReason::Personal);
    }
    if has_word(path, GENERATED_WORDS) || GENERATED_PATHS.contains(&path.as_str())
        || path.extension().is_some_and(|extension| GENERATED_EXTENSIONS.contains(&extension))
    {
        return Some(LeftOutReason::Generated);
    }
    None
}

/// Finds passwords, tokens and webhooks that are written inside a settings file
pub fn contains_secret(data: &[u8]) -> bool {
    static SECRET: LazyLock<bytes::Regex> = LazyLock::new(|| {
        bytes::Regex::new(concat!(
            r#"(?i)(password|passwd|token|secret|api[_-]?key)["']?\s*[:=]\s*["']?[^\s"',;}\]]{8,}"#,
            r"|discord(app)?\.com/api/webhooks/[0-9]+/",
            r"|eyJ[a-z0-9_-]{10,}\.[a-z0-9_-]{10,}\.",
        )).unwrap()
    });
    SECRET.is_match(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(path: &str) -> Option<LeftOutReason> {
        reason_to_leave_out(&SafePath::new(path).unwrap())
    }

    #[test]
    fn keeps_accounts_out() {
        for path in [
            "config/unlucky/alts.json", "config - kopie/unlucky/alts.json", "meteor-client/accounts.nbt", "config/ias.json",
            "config/InGameAccountSwitcher.json", "config/axiom/.license", "config/bot-token.txt", "config/authTokens.json",
        ] {
            assert_eq!(reason(path), Some(LeftOutReason::Secret), "{path}");
        }
    }

    #[test]
    fn keeps_servers_and_friends_out() {
        for path in [
            "config/litematica/litematica_116.58.189.18_25565.json", "config/litematica/litematica_New World.json",
            "config/litematica/area_selections_per_world/eol/a.json", "config/unlucky/chests/mp_example.org/1.json",
            "config/unlucky/friends.json", "config/jade/usernamecache.json", "config/worldedit/sessions/a.json",
            "config/somemod/10.0.0.1.json", "config/somemod/play.example.org.json",
        ] {
            assert_eq!(reason(path), Some(LeftOutReason::Personal), "{path}");
        }
    }

    #[test]
    fn keeps_generated_files_out() {
        for path in [
            "config/clientcommands/mappings/1.20.4.txt", "config/carpettisaddition/mapping/yarn-1.21.11+build.3-v2.tiny",
            "config/axiom/.axiom.json.backup", "config/sodium-fingerprint.json",
        ] {
            assert_eq!(reason(path), Some(LeftOutReason::Generated), "{path}");
        }
    }

    #[test]
    fn keeps_ordinary_settings() {
        for path in [
            "config/sodium-options.json", "config/litematica.json", "config/unlucky/config.json", "config/unlucky/configs/basic.json",
            "config/yarn-1.21.11.json", "config/dialog.json", "config/default.toml", "config/threshold.json", "defaultconfigs/forge-server.toml",
            "config/iris.properties", "config/salty-altitude.json", "options.txt", "kubejs/server_scripts/main.js",
        ] {
            assert_eq!(reason(path), None, "{path}");
        }
        // The name of a mod or world isn't chosen by the mod that stores the accounts
        assert!(!is_secret_file(&SafePath::new("mods/account-tweaks.jar").unwrap()));
    }

    #[test]
    fn finds_secrets_inside_files() {
        for text in [
            r#"{"accessToken": "abcdefgh12345678"}"#, "bot_token = 'abcdefgh12345678'", "password: correcthorse", "api-key=abcdefgh1234",
            r#""url": "https://discord.com/api/webhooks/1234/abc""#, "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0.abc",
        ] {
            assert!(contains_secret(text.as_bytes()), "{text}");
        }
        for text in [r#"{"password": ""}"#, "hideTokens: true", "token = none", "maxTokens=100000000", "# the password: has to be set"] {
            assert!(!contains_secret(text.as_bytes()), "{text}");
        }
    }
}
