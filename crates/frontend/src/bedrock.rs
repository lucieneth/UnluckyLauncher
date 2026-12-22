//! What Bedrock Edition keeps on disk, read only: its worlds and saved servers.
//! Also the servers added in the launcher, and asking a Bedrock server for its status.

use std::{
    io::Read,
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use schema::unique_bytes::UniqueBytes;
use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 19132;

const MAX_LEVEL_DAT: u64 = 4 * 1024 * 1024;
const MAX_ICON: u64 = 8 * 1024 * 1024;
const MAX_SERVER_LIST: u64 = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct World {
    pub id: String,
    pub name: String,
    pub game_mode: Option<i32>,
    pub hardcore: bool,
    pub last_played_ms: i64,
    pub icon: Option<UniqueBytes>,
    /// Belongs to the profile that played last. The game only sees the worlds of the
    /// signed-in profile, so it can't open the others.
    pub current_profile: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub address: String,
    pub port: u16,
}

impl Server {
    pub fn same_address(&self, other: &Self) -> bool {
        self.port == other.port && self.address.eq_ignore_ascii_case(&other.address)
    }

    /// The address as people write it, without the usual port.
    pub fn display_address(&self) -> String {
        match (self.port, self.address.contains(':')) {
            (DEFAULT_PORT, _) => self.address.clone(),
            (port, true) => format!("[{}]:{port}", self.address),
            (port, false) => format!("{}:{port}", self.address),
        }
    }
}

/// `host`, `host:port`, `[ipv6]` or `[ipv6]:port`.
pub fn parse_address(text: &str) -> Option<(String, u16)> {
    let text = text.trim();
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (host, rest) = rest.split_once(']')?;
        host.parse::<std::net::Ipv6Addr>().ok()?;
        (host, if rest.is_empty() { None } else { Some(rest.strip_prefix(':')?) })
    } else if text.parse::<std::net::Ipv6Addr>().is_ok() {
        (text, None)
    } else {
        let (host, port) = match text.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        };
        let valid = !host.is_empty() && host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !valid {
            return None;
        }
        (host, port)
    };
    let port = match port {
        Some(port) => port.parse().ok().filter(|port| *port != 0)?,
        None => DEFAULT_PORT,
    };
    Some((host.to_string(), port))
}

#[derive(Clone, Default, Debug)]
pub struct Saved {
    pub worlds: Vec<World>,
    pub servers: Vec<Server>,
}

/// Read the worlds and servers of every profile below the game's data folder.
pub fn scan(data_folder: &Path) -> Saved {
    let mut profiles: Vec<(SystemTime, PathBuf)> = subfolders(&data_folder.join("Users"))
        .map(|profile| profile.join("games").join("com.mojang"))
        .filter(|root| root.is_dir())
        .map(|root| {
            let last_used = std::fs::metadata(root.join("minecraftpe").join("options.txt"))
                .and_then(|options| options.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (last_used, root)
        })
        .collect();
    profiles.sort_by_key(|(last_used, _)| std::cmp::Reverse(*last_used));

    let mut saved = Saved::default();
    for (index, (_, root)) in profiles.iter().enumerate() {
        saved.worlds.extend(subfolders(&root.join("minecraftWorlds"))
            .filter_map(|folder| read_world(&folder, index == 0)));
        if index == 0 && let Some(list) = read_limited(&root.join("minecraftpe").join("external_servers.txt"), MAX_SERVER_LIST) {
            saved.servers = parse_server_list(&String::from_utf8_lossy(&list));
        }
    }
    saved.worlds.sort_by_key(|world| (!world.current_profile, std::cmp::Reverse(world.last_played_ms)));
    saved
}

fn subfolders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(folder).into_iter().flatten().flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
}

fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn read_world(folder: &Path, current_profile: bool) -> Option<World> {
    let id = folder.file_name()?.to_str()?.to_string();
    let level_dat = read_limited(&folder.join("level.dat"), MAX_LEVEL_DAT)?;
    // A damaged level.dat still gets a card, with the name from the text file.
    let level = parse_level_dat(&level_dat).unwrap_or_default();
    let name = level.name
        .or_else(|| read_limited(&folder.join("levelname.txt"), 4096).map(|name| String::from_utf8_lossy(&name).trim().to_string()))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| id.clone());
    Some(World {
        id,
        name,
        game_mode: level.game_mode,
        hardcore: level.hardcore,
        last_played_ms: level.last_played_seconds.saturating_mul(1000),
        icon: ["world_icon.jpeg", "world_icon.png"].iter()
            .find_map(|name| read_limited(&folder.join(name), MAX_ICON))
            .map(UniqueBytes::from),
        current_profile,
    })
}

#[derive(Default, Debug, PartialEq)]
struct Level {
    name: Option<String>,
    game_mode: Option<i32>,
    hardcore: bool,
    last_played_seconds: i64,
}

/// `level.dat` is an 8 byte header followed by little-endian NBT.
fn parse_level_dat(bytes: &[u8]) -> Option<Level> {
    let mut nbt = LittleEndianNbt { bytes: bytes.get(8..)? };
    if nbt.take::<1>()? != [TAG_COMPOUND] {
        return None;
    }
    nbt.string()?;

    let mut level = Level::default();
    loop {
        let [tag] = nbt.take()?;
        if tag == TAG_END {
            return Some(level);
        }
        let key = nbt.string()?;
        match (tag, key) {
            (TAG_STRING, b"LevelName") => level.name = Some(String::from_utf8_lossy(nbt.string()?).into_owned()),
            (TAG_INT, b"GameType") => level.game_mode = Some(i32::from_le_bytes(nbt.take()?)),
            (TAG_BYTE, b"IsHardcore") => level.hardcore = nbt.take()? != [0],
            (TAG_LONG, b"LastPlayed") => level.last_played_seconds = i64::from_le_bytes(nbt.take()?),
            _ => nbt.skip(tag, 0)?,
        }
    }
}

const TAG_END: u8 = 0;
const TAG_BYTE: u8 = 1;
const TAG_INT: u8 = 3;
const TAG_LONG: u8 = 4;
const TAG_STRING: u8 = 8;
const TAG_COMPOUND: u8 = 10;

/// Just enough of a reader to pick values from the top level. Every read is bounds checked.
struct LittleEndianNbt<'a> {
    bytes: &'a [u8],
}

impl<'a> LittleEndianNbt<'a> {
    fn slice(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.bytes.split_at_checked(length)?;
        self.bytes = rest;
        Some(taken)
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.slice(N)?.try_into().ok()
    }

    fn length(&mut self) -> Option<usize> {
        i32::from_le_bytes(self.take()?).try_into().ok()
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let length = u16::from_le_bytes(self.take()?);
        self.slice(length as usize)
    }

    fn skip(&mut self, tag: u8, depth: usize) -> Option<()> {
        if depth > 64 {
            return None;
        }
        match tag {
            1 => { self.slice(1)?; },
            2 => { self.slice(2)?; },
            3 | 5 => { self.slice(4)?; },
            4 | 6 => { self.slice(8)?; },
            7 => { let length = self.length()?; self.slice(length)?; },
            TAG_STRING => { self.string()?; },
            9 => {
                let [item] = self.take()?;
                let count = self.length()?;
                if item != TAG_END {
                    for _ in 0..count {
                        self.skip(item, depth + 1)?;
                    }
                }
            },
            TAG_COMPOUND => loop {
                let [item] = self.take()?;
                if item == TAG_END {
                    break;
                }
                self.string()?;
                self.skip(item, depth + 1)?;
            },
            11 => { let length = self.length()?; self.slice(length.checked_mul(4)?)?; },
            12 => { let length = self.length()?; self.slice(length.checked_mul(8)?)?; },
            _ => return None,
        }
        Some(())
    }
}

/// The game's own list, one `id:name:address:port:time` per line. Mojang doesn't document
/// the format, so lines that don't fit are left out.
fn parse_server_list(text: &str) -> Vec<Server> {
    text.lines().filter_map(|line| {
        let (_, rest) = line.trim().split_once(':')?;
        let mut parts = rest.rsplitn(4, ':');
        parts.next()?.parse::<u64>().ok()?;
        let port = parts.next()?;
        let host = parts.next()?;
        let name = parts.next()?;
        let (address, port) = parse_address(&format!("{host}:{port}"))?;
        Some(Server { name: name.to_string(), address, port })
    }).collect()
}

/// Opens a world. Neither this link nor the one below is documented by Mojang.
pub fn world_url(scheme: &str, id: &str) -> String {
    // World ids are base64, and players' links keep their trailing `=` as it is.
    let id = urlencoding::encode(id).replace("%3D", "=");
    format!("{scheme}://?load={id}")
}

pub fn server_url(scheme: &str, server: &Server) -> String {
    format!("{scheme}://connect/?serverUrl={}&serverPort={}", urlencoding::encode(&server.address), server.port)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerStatus {
    pub motd: String,
    pub players: u32,
    pub max_players: u32,
    pub ping: Duration,
}

const RAKNET_MAGIC: [u8; 16] = [0x00, 0xff, 0xff, 0x00, 0xfe, 0xfe, 0xfe, 0xfe, 0xfd, 0xfd, 0xfd, 0xfd, 0x12, 0x34, 0x56, 0x78];
const PING_TIMEOUT: Duration = Duration::from_secs(2);

/// The same question the game's server list asks. Blocks for up to a few seconds.
pub fn ping(server: &Server) -> Option<ServerStatus> {
    let addresses: Vec<_> = (server.address.as_str(), server.port).to_socket_addrs().ok()?.collect();
    // A name can have an IPv6 address the server doesn't listen on ("localhost" often does), so
    // one silent address doesn't mean the server is offline.
    let ipv4 = addresses.iter().find(|address| address.is_ipv4());
    let ipv6 = addresses.iter().find(|address| address.is_ipv6());
    ipv4.into_iter().chain(ipv6).find_map(|address| ping_address(*address))
}

fn ping_address(address: SocketAddr) -> Option<ServerStatus> {
    let local = if address.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(local).ok()?;
    socket.connect(address).ok()?;

    let mut request = vec![0x01];
    request.extend(0u64.to_be_bytes());
    request.extend(RAKNET_MAGIC);
    request.extend(rand::random::<u64>().to_be_bytes());

    // UDP may lose a packet, so ask twice.
    for _ in 0..2 {
        let sent = Instant::now();
        socket.send(&request).ok()?;
        let mut buffer = [0; 2048];
        while let Some(left) = PING_TIMEOUT.checked_sub(sent.elapsed()).filter(|left| !left.is_zero()) {
            socket.set_read_timeout(Some(left)).ok()?;
            let Ok(length) = socket.recv(&mut buffer) else { break };
            if let Some((motd, players, max_players)) = parse_pong(&buffer[..length]) {
                return Some(ServerStatus { motd, players, max_players, ping: sent.elapsed() });
            }
        }
    }
    None
}

fn parse_pong(packet: &[u8]) -> Option<(String, u32, u32)> {
    if *packet.first()? != 0x1c || packet.get(17..33)? != RAKNET_MAGIC {
        return None;
    }
    let length = u16::from_be_bytes(packet.get(33..35)?.try_into().ok()?) as usize;
    let text = String::from_utf8_lossy(packet.get(35..35 + length)?);
    // MCPE;motd;protocol;version;players;max players;…
    let mut parts = text.split(';').skip(1);
    let motd = parts.next()?.to_string();
    let mut parts = parts.skip(2);
    Some((motd, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tag: u8, name: &str, value: &[u8]) -> Vec<u8> {
        let mut bytes = vec![tag];
        bytes.extend((name.len() as u16).to_le_bytes());
        bytes.extend(name.as_bytes());
        bytes.extend(value);
        bytes
    }

    fn level_dat() -> Vec<u8> {
        let mut bytes = vec![10, 0, 0, 0, 0, 0, 0, 0];
        bytes.extend(entry(TAG_COMPOUND, "", &[]));
        // A list of ints, a nested compound and an empty list come before what we look for.
        bytes.extend(entry(9, "lastOpenedWithVersion", &[3, 2, 0, 0, 0, 1, 0, 0, 0, 26, 0, 0, 0]));
        bytes.extend(entry(TAG_COMPOUND, "abilities", &[entry(5, "flySpeed", &[0; 4]), vec![0]].concat()));
        bytes.extend(entry(9, "empty", &[0, 0xff, 0xff, 0xff, 0x7f]));
        bytes.extend(entry(TAG_STRING, "LevelName", &[&[10, 0], "Můj svět".as_bytes()].concat()));
        bytes.extend(entry(TAG_INT, "GameType", &1i32.to_le_bytes()));
        bytes.extend(entry(TAG_LONG, "LastPlayed", &1_790_669_792i64.to_le_bytes()));
        bytes.extend(entry(TAG_BYTE, "IsHardcore", &[1]));
        bytes.push(TAG_END);
        bytes
    }

    #[test]
    fn reads_level_dat() {
        assert_eq!(parse_level_dat(&level_dat()), Some(Level {
            name: Some("Můj svět".into()),
            game_mode: Some(1),
            hardcore: true,
            last_played_seconds: 1_790_669_792,
        }));
    }

    #[test]
    fn damaged_level_dat_is_refused() {
        let whole = level_dat();
        for length in 0..whole.len() {
            assert_eq!(parse_level_dat(&whole[..length]), None, "cut to {length} bytes");
        }
        // Lists nested without end must not overflow the stack.
        let mut nested = vec![0; 8];
        nested.extend(entry(TAG_COMPOUND, "", &entry(9, "a", &[])));
        nested.extend([9, 1, 0, 0, 0].repeat(10_000));
        assert_eq!(parse_level_dat(&nested), None);
    }

    #[test]
    fn scans_profiles() {
        let root = std::env::temp_dir().join(format!("unlucky_bedrock_test_{}", std::process::id()));
        let profile = |name: &str| root.join("Users").join(name).join("games").join("com.mojang");
        let world = |profile: &Path, id: &str, level: &[u8]| {
            let folder = profile.join("minecraftWorlds").join(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("level.dat"), level).unwrap();
            std::fs::write(folder.join("levelname.txt"), "From text").unwrap();
        };
        world(&profile("old"), "a=", &level_dat());
        world(&profile("current"), "b=", b"damaged");
        std::fs::create_dir_all(profile("current").join("minecraftWorlds").join("not a world")).unwrap();
        std::fs::create_dir_all(profile("current").join("minecraftpe")).unwrap();
        std::fs::write(profile("current").join("minecraftpe").join("options.txt"), "").unwrap();
        std::fs::write(profile("current").join("minecraftpe").join("external_servers.txt"), "1:Home:play.example.net:19133:1700000000\n").unwrap();

        let saved = scan(&root);
        std::fs::remove_dir_all(&root).unwrap();

        let worlds: Vec<_> = saved.worlds.iter().map(|w| (&*w.id, &*w.name, w.current_profile)).collect();
        assert_eq!(worlds, [("b=", "From text", true), ("a=", "Můj svět", false)]);
        assert_eq!(saved.worlds[1].last_played_ms, 1_790_669_792_000);
        assert_eq!(saved.servers, [Server { name: "Home".into(), address: "play.example.net".into(), port: 19133 }]);
        assert!(scan(&root).worlds.is_empty());
    }

    #[test]
    fn server_list_lines() {
        let servers = parse_server_list("1:A: B:1.2.3.4:19132:1700000000\nnonsense\n2:C:host:notaport:1\n\n");
        assert_eq!(servers, [Server { name: "A: B".into(), address: "1.2.3.4".into(), port: 19132 }]);
    }

    #[test]
    fn addresses() {
        let parsed = |text| parse_address(text).map(|(address, port)| Server { name: String::new(), address, port }.display_address());
        assert_eq!(parsed(" play.example.net ").as_deref(), Some("play.example.net"));
        assert_eq!(parsed("play.example.net:19132").as_deref(), Some("play.example.net"));
        assert_eq!(parsed("1.2.3.4:5").as_deref(), Some("1.2.3.4:5"));
        assert_eq!(parsed("[::1]:5").as_deref(), Some("[::1]:5"));
        assert_eq!(parsed("::1").as_deref(), Some("::1"));
        for wrong in ["", ":19132", "a b", "a:0", "a:70000", "a:", "http://a", "a&serverPort=1", "[a]", "[::1]5"] {
            assert_eq!(parsed(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn links() {
        assert_eq!(world_url("minecraft", "rH7uf7cgQac="), "minecraft://?load=rH7uf7cgQac=");
        assert_eq!(world_url("minecraft", "a&b#c"), "minecraft://?load=a%26b%23c");
        let server = Server { name: "x".into(), address: "::1".into(), port: 7 };
        assert_eq!(server_url("minecraft-preview", &server), "minecraft-preview://connect/?serverUrl=%3A%3A1&serverPort=7");
    }

    #[test]
    fn pings_a_server() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let server = Server { name: String::new(), address: "localhost".into(), port: socket.local_addr().unwrap().port() };
        let responder = std::thread::spawn(move || {
            let mut request = [0; 64];
            let (length, from) = socket.recv_from(&mut request).unwrap();
            assert_eq!((length, request[0], &request[9..25]), (33, 1, &RAKNET_MAGIC[..]));
            let text = b"MCPE;Hello;800;1.26.0;3;20;1;Second;Survival;1;";
            let mut reply = vec![0x1c];
            reply.extend([0; 16]);
            reply.extend(RAKNET_MAGIC);
            reply.extend((text.len() as u16).to_be_bytes());
            reply.extend(text);
            socket.send_to(b"junk", from).unwrap();
            socket.send_to(&reply, from).unwrap();
        });
        let status = ping(&server).unwrap();
        responder.join().unwrap();
        assert_eq!((&*status.motd, status.players, status.max_players), ("Hello", 3, 20));
    }
}
