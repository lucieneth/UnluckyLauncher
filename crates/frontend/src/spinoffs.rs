//! Finds the other Minecraft games (Dungeons, Legends, Story Mode) on this PC.
//!
//! Only what is installed can be seen: Steam and the Microsoft Store do not tell other programs what an account
//! owns. Everything here reads files or asks Windows, so call [`detect`] from a background thread.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub struct Game {
    /// Used in the config, never change it.
    pub id: &'static str,
    pub name: &'static str,
    pub steam_id: u32,
    /// The official artwork, loaded from Steam's servers. The launcher ships none of it.
    pub artwork: &'static str,
    /// A wide picture without a logo, for the banner on top of the page.
    pub banner: &'static str,
    /// `None` for games that are no longer sold.
    pub store_id: Option<&'static str>,
    package_family: Option<&'static str>,
}

pub static GAMES: [Game; 5] = [
    Game {
        id: "dungeons",
        name: "Minecraft Dungeons",
        steam_id: 1672970,
        artwork: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1672970/header.jpg",
        banner: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1672970/library_hero.jpg",
        store_id: Some("9P8MK4NC0LJB"),
        package_family: Some("Microsoft.Lovika_8wekyb3d8bbwe"),
    },
    Game {
        id: "dungeons_2",
        name: "Minecraft Dungeons II",
        steam_id: 1912410,
        artwork: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1912410/86cbba83c1aaffa0b0efa4197ce29c2264ea9dc2/header.jpg",
        banner: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1912410/06b50826a23eb7a0aebc5ba3f2d78a798b416b25/ss_06b50826a23eb7a0aebc5ba3f2d78a798b416b25.1920x1080.jpg",
        store_id: Some("9P5786PJB9RP"),
        package_family: Some("Microsoft.MinecraftDungeons2_8wekyb3d8bbwe"),
    },
    Game {
        id: "legends",
        name: "Minecraft Legends",
        steam_id: 1928870,
        artwork: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1928870/header.jpg",
        banner: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1928870/library_hero.jpg",
        store_id: Some("9N98Z825TNFW"),
        package_family: Some("Microsoft.BadgerWin10_8wekyb3d8bbwe"),
    },
    Game {
        id: "story_mode",
        name: "Minecraft: Story Mode",
        steam_id: 376870,
        // A screenshot, because the banner still advertises a free episode
        artwork: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/376870/ss_081db2a4549834fab48e04e4313ac73e4ffc216c.600x338.jpg",
        banner: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/376870/ss_081db2a4549834fab48e04e4313ac73e4ffc216c.1920x1080.jpg",
        store_id: None,
        package_family: None,
    },
    Game {
        id: "story_mode_2",
        name: "Minecraft: Story Mode – Season Two",
        steam_id: 639170,
        artwork: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/639170/header.jpg",
        banner: "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/639170/ss_e0bab673edc217911327b800a732868ebb9e5895.1920x1080.jpg",
        store_id: None,
        package_family: None,
    },
];

impl Game {
    pub fn steam_page(&self) -> String {
        format!("https://store.steampowered.com/app/{}", self.steam_id)
    }

    pub fn steam_install(&self) -> String {
        format!("steam://install/{}", self.steam_id)
    }

    pub fn store_page(&self) -> Option<String> {
        self.store_id.map(|id| format!("ms-windows-store://pdp/?ProductId={id}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Steam,
    MicrosoftStore,
    /// An executable the user pointed at.
    Located,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// A link or shell target Windows knows how to open.
    Open(OsString),
    /// An executable, run from its own folder.
    Run(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledCopy {
    pub source: Source,
    pub launch: Launch,
    pub folder: Option<PathBuf>,
    /// Unix milliseconds.
    pub last_played: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detected {
    pub copies: Vec<InstalledCopy>,
    /// A Steam account on this PC has played it, so it can most likely be installed again.
    pub played_on_steam: bool,
}

impl Detected {
    /// The copy to play: the one the user chose, or the first one found.
    pub fn copy(&self, preferred: Option<Source>) -> Option<&InstalledCopy> {
        self.copies.iter().find(|copy| Some(copy.source) == preferred).or_else(|| self.copies.first())
    }
}

/// One entry per game, in the order of [`GAMES`].
pub fn detect(located: &BTreeMap<String, PathBuf>) -> Vec<Detected> {
    let steam = steam_folder();
    let libraries = steam.as_deref().map(steam_libraries).unwrap_or_default();
    let configs = steam.as_deref().map(steam_user_configs).unwrap_or_default();

    GAMES
        .iter()
        .map(|game| {
            let mut copies = Vec::new();
            copies.extend(libraries.iter().find_map(|library| steam_copy(library, game.steam_id)));
            copies.extend(game.package_family.and_then(store_copy));
            copies.extend(located.get(game.id).and_then(|path| located_copy(path)));

            Detected {
                copies,
                played_on_steam: configs.iter().any(|config| has_played(config, game.steam_id)),
            }
        })
        .collect()
}

fn located_copy(path: &Path) -> Option<InstalledCopy> {
    path.is_file().then(|| InstalledCopy {
        source: Source::Located,
        launch: Launch::Run(path.to_path_buf()),
        folder: path.parent().map(Path::to_path_buf),
        last_played: None,
    })
}

// Steam

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Text(String),
    Open,
    Close,
}

/// Splits Valve's text format into its quoted strings and braces.
fn tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        match char {
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            '"' => {
                let mut value = String::new();
                while let Some(char) = chars.next() {
                    match char {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('n') => value.push('\n'),
                            Some('t') => value.push('\t'),
                            Some(escaped) => value.push(escaped),
                            None => break,
                        },
                        _ => value.push(char),
                    }
                }
                tokens.push(Token::Text(value));
            },
            _ => {},
        }
    }
    tokens
}

/// Every key directly followed by a text value, at any depth.
fn pairs(tokens: &[Token]) -> Vec<(&str, &str)> {
    let mut pairs = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        match (&tokens[index], tokens.get(index + 1)) {
            (Token::Text(key), Some(Token::Text(value))) => {
                pairs.push((key.as_str(), value.as_str()));
                index += 2;
            },
            _ => index += 1,
        }
    }
    pairs
}

fn value<'a>(pairs: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    pairs.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).map(|(_, value)| *value)
}

fn read_tokens(path: &Path) -> Option<Vec<Token>> {
    let bytes = std::fs::read(path).ok()?;
    Some(tokens(&String::from_utf8_lossy(&bytes)))
}

fn steam_libraries(steam: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![steam.to_path_buf()];
    if let Some(tokens) = read_tokens(&steam.join("steamapps").join("libraryfolders.vdf")) {
        libraries.extend(
            pairs(&tokens)
                .into_iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case("path"))
                .map(|(_, path)| PathBuf::from(path)),
        );
    }
    libraries
}

fn steam_copy(library: &Path, id: u32) -> Option<InstalledCopy> {
    const FULLY_INSTALLED: u32 = 4;

    let steamapps = library.join("steamapps");
    let tokens = read_tokens(&steamapps.join(format!("appmanifest_{id}.acf")))?;
    let pairs = pairs(&tokens);

    let state: u32 = value(&pairs, "StateFlags")?.parse().ok()?;
    if state & FULLY_INSTALLED == 0 {
        return None;
    }

    // The manifest stays behind when a drive is swapped or the folder is deleted by hand.
    let folder = steamapps.join("common").join(value(&pairs, "installdir")?);
    if !folder.is_dir() {
        return None;
    }

    Some(InstalledCopy {
        source: Source::Steam,
        launch: Launch::Open(format!("steam://rungameid/{id}").into()),
        folder: Some(folder),
        last_played: value(&pairs, "LastPlayed")
            .and_then(|seconds| seconds.parse::<i64>().ok())
            .filter(|seconds| *seconds > 0)
            .map(|seconds| seconds.saturating_mul(1000)),
    })
}

fn steam_user_configs(steam: &Path) -> Vec<Vec<Token>> {
    let Ok(users) = std::fs::read_dir(steam.join("userdata")) else {
        return Vec::new();
    };
    users
        .flatten()
        .filter_map(|user| read_tokens(&user.path().join("config").join("localconfig.vdf")))
        .collect()
}

/// Whether the user config has a block for the game with a play date. The id also appears as a plain key elsewhere
/// in the file, with a value that is none of our business.
fn has_played(config: &[Token], id: u32) -> bool {
    let id = id.to_string();
    config.windows(2).enumerate().any(|(index, window)| {
        if !matches!(window, [Token::Text(key), Token::Open] if *key == id) {
            return false;
        }
        let block = &config[index + 2..];
        let mut depth = 1;
        let end = block
            .iter()
            .position(|token| {
                match token {
                    Token::Open => depth += 1,
                    Token::Close => depth -= 1,
                    Token::Text(_) => {},
                }
                depth == 0
            })
            .unwrap_or(block.len());
        value(&pairs(&block[..end]), "LastPlayed").is_some_and(|played| played != "0")
    })
}

#[cfg(windows)]
fn steam_folder() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    registry_text(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
        .or_else(|| registry_text(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"))
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
}

#[cfg(not(windows))]
fn steam_folder() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn registry_text(root: windows::Win32::System::Registry::HKEY, key: &str, name: &str) -> Option<String> {
    use windows::{
        Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW},
        core::HSTRING,
    };

    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut bytes = 0u32;
    unsafe { RegGetValueW(root, &key, &name, RRF_RT_REG_SZ, None, None, Some(&mut bytes)) }.ok().ok()?;

    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    unsafe {
        RegGetValueW(root, &key, &name, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut bytes))
    }
    .ok()
    .ok()?;

    let text = String::from_utf16_lossy(&buffer);
    let text = text.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_string())
}

// Microsoft Store

/// Asks Windows whether a Store or Game Pass package is installed for this user.
#[cfg(windows)]
fn store_copy(family: &str) -> Option<InstalledCopy> {
    use windows::{
        Win32::{
            Foundation::ERROR_INSUFFICIENT_BUFFER,
            Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily},
        },
        core::{HSTRING, PCWSTR, PWSTR},
    };

    let family = HSTRING::from(family);
    let (mut count, mut length) = (0u32, 0u32);
    let status = unsafe { GetPackagesByPackageFamily(&family, &mut count, None, &mut length, None) };
    if status != ERROR_INSUFFICIENT_BUFFER || count == 0 {
        return None;
    }

    // `names` points into `buffer`, which has to stay alive for as long as `full_name` is used.
    let mut names = vec![PWSTR::null(); count as usize];
    let mut buffer = vec![0u16; length as usize];
    unsafe {
        GetPackagesByPackageFamily(
            &family,
            &mut count,
            Some(names.as_mut_ptr()),
            &mut length,
            Some(PWSTR(buffer.as_mut_ptr())),
        )
    }
    .ok()
    .ok()?;
    let full_name = PCWSTR(names.first()?.0);

    let app_id = store_app_id(full_name)?;

    let mut length = 0u32;
    let mut folder = None;
    if unsafe { GetPackagePathByFullName(full_name, &mut length, None) } == ERROR_INSUFFICIENT_BUFFER {
        let mut path = vec![0u16; length as usize];
        if unsafe { GetPackagePathByFullName(full_name, &mut length, Some(PWSTR(path.as_mut_ptr()))) }.is_ok() {
            let path = String::from_utf16_lossy(&path);
            // Windows keeps most package folders closed, a button that only shows an error helps nobody.
            folder = Some(PathBuf::from(path.trim_end_matches('\0'))).filter(|path| std::fs::read_dir(path).is_ok());
        }
    }

    Some(InstalledCopy {
        source: Source::MicrosoftStore,
        launch: Launch::Open(format!(r"shell:AppsFolder\{app_id}").into()),
        folder,
        last_played: None,
    })
}

#[cfg(not(windows))]
fn store_copy(_family: &str) -> Option<InstalledCopy> {
    None
}

/// The `family!app` id of the first app in a package.
#[cfg(windows)]
fn store_app_id(full_name: windows::core::PCWSTR) -> Option<String> {
    use windows::{
        Win32::{
            Foundation::ERROR_INSUFFICIENT_BUFFER,
            Storage::Packaging::Appx::{ClosePackageInfo, GetPackageApplicationIds, OpenPackageInfoByFullName},
        },
        core::PCWSTR,
    };

    let mut package = std::ptr::null_mut();
    unsafe { OpenPackageInfoByFullName(full_name, None, &mut package) }.ok().ok()?;

    let (mut length, mut count) = (0u32, 0u32);
    let mut app_id = None;
    let status = unsafe { GetPackageApplicationIds(package, &mut length, None, Some(&mut count)) };
    if status == ERROR_INSUFFICIENT_BUFFER {
        // Windows writes `count` string pointers first and the strings after them, so align for pointers.
        let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        let status = unsafe {
            GetPackageApplicationIds(package, &mut length, Some(buffer.as_mut_ptr().cast()), Some(&mut count))
        };
        if status.is_ok() && count > 0 {
            app_id = unsafe { PCWSTR(buffer[0] as *const u16).to_string() }.ok();
        }
    }

    _ = unsafe { ClosePackageInfo(package) };
    app_id
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Detected, InstalledCopy, Launch, Source, has_played, pairs, steam_copy, steam_libraries, tokens, value};

    fn test_folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("unlucky-spinoffs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        folder
    }

    #[test]
    fn reads_escaped_library_paths() {
        let folder = test_folder();
        std::fs::create_dir(folder.join("steamapps")).unwrap();
        std::fs::write(
            folder.join("steamapps").join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Games\\\\Steam\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"1\"\t\t\"2\"\n\t\t}\n\t}\n}\n",
        )
        .unwrap();

        let libraries = steam_libraries(&folder);
        assert_eq!(libraries, [folder.clone(), r"D:\Games\Steam".into()]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_finished_steam_installs_count() {
        let folder = test_folder();
        let steamapps = folder.join("steamapps");
        std::fs::create_dir_all(steamapps.join("common").join("Game")).unwrap();

        let manifest = |state: u32| {
            format!("\"AppState\"\n{{\n\"StateFlags\" \"{state}\"\n\"installdir\" \"Game\"\n\"LastPlayed\" \"100\"\n}}")
        };

        // Installed with an update waiting.
        std::fs::write(steamapps.join("appmanifest_7.acf"), manifest(518)).unwrap();
        let copy = steam_copy(&folder, 7).unwrap();
        assert_eq!(copy.last_played, Some(100_000));
        assert_eq!(copy.launch, Launch::Open("steam://rungameid/7".into()));

        // Still downloading.
        std::fs::write(steamapps.join("appmanifest_7.acf"), manifest(1026)).unwrap();
        assert_eq!(steam_copy(&folder, 7), None);
        assert_eq!(steam_copy(&folder, 8), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn played_needs_a_block_with_a_date() {
        let played = tokens(r#""apps" { "7" { "cloud" { "state" "ok" } "LastPlayed" "100" } }"#);
        assert!(has_played(&played, 7));
        assert!(!has_played(&played, 8));

        let not_played = tokens(r#""tickets" { "7" "abcd" } "apps" { "7" { "Hidden" "1" } "9" { "LastPlayed" "5" } }"#);
        assert!(!has_played(&not_played, 7));
        assert!(has_played(&not_played, 9));
        assert!(!has_played(&tokens(r#""7" { "LastPlayed" "0" }"#), 7));
        assert!(!has_played(&tokens(r#""7" { } "LastPlayed" "5""#), 7));
    }

    #[test]
    fn broken_files_do_not_panic() {
        for text in ["", "\"", "\"a\\", "}}{", "\"7\" {", "\"path\""] {
            let tokens = tokens(text);
            _ = value(&pairs(&tokens), "path");
            _ = has_played(&tokens, 7);
        }
    }

    #[test]
    fn falls_back_to_a_copy_that_exists() {
        let copy = |source| InstalledCopy {
            source,
            launch: Launch::Run("game.exe".into()),
            folder: None,
            last_played: None,
        };
        let detected = Detected {
            copies: vec![copy(Source::Steam), copy(Source::Located)],
            played_on_steam: false,
        };
        assert_eq!(detected.copy(None).unwrap().source, Source::Steam);
        assert_eq!(detected.copy(Some(Source::Located)).unwrap().source, Source::Located);
        assert_eq!(detected.copy(Some(Source::MicrosoftStore)).unwrap().source, Source::Steam);
        assert_eq!(Detected::default().copy(None), None);
    }
}
