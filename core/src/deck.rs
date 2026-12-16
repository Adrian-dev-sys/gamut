//! Steam Deck play sessions from the Gamut Recorder plugin (docs/steamdeck.md).
use crate::db::Library;
use crate::model::{Game, Source};
use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// `store_links` / `store_skipped` name, and the store of games only played on the Deck.
pub const STORE: &str = "Steam Deck";
/// `sessions.kind` of Deck play.
pub const KIND: i64 = 4;
pub const PORT: u16 = 47615;
/// A Deck session takes Steam scan growth this long after it (offline play reaches Steam late).
const STEAM_LAG: i64 = 3 * 86400;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// "192.168.0.20:47615" or a host name; updated when the Deck moves.
    pub address: String,
    #[serde(with = "crate::secret")]
    pub code: String,
    /// The recorder's device id, so a Deck at a new address is recognised.
    pub device: String,
    /// Its host name, tried as "<name>.local".
    pub name: String,
}

impl Settings {
    pub fn is_set(&self) -> bool {
        !self.address.trim().is_empty() && !self.code.trim().is_empty()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Info {
    pub version: i64,
    pub device: String,
    #[serde(default)]
    pub name: String,
    pub first_at: i64,
    #[serde(default)]
    pub seq: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Session {
    pub seq: i64,
    pub id: String,
    pub app_id: u64,
    pub name: String,
    pub shortcut: bool,
    pub exe: String,
    pub launch: String,
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct App {
    pub name: String,
    pub exe: String,
    pub launch: String,
}

#[derive(Deserialize)]
struct List {
    sessions: Vec<Session>,
}

fn local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// Only addresses on the home network: the code must never go to the internet. Names count by what they
/// resolve to (a search domain can turn a bare name into a public host).
fn local(host: &str, port: u16) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = h.parse::<IpAddr>() {
        return local_ip(ip);
    }
    if h.contains('.') && !h.ends_with(".local") {
        return false;
    }
    (h.as_str(), port).to_socket_addrs().is_ok_and(|a| {
        let all: Vec<SocketAddr> = a.collect();
        !all.is_empty() && all.iter().all(|a| local_ip(a.ip()))
    })
}

/// "host" or "host:port" → "host:port".
pub fn with_port(address: &str) -> String {
    let a = address.trim().trim_start_matches("http://").trim_end_matches('/');
    match a.rsplit_once(':') {
        Some((_, p)) if p.parse::<u16>().is_ok() => a.to_string(),
        _ => format!("{a}:{PORT}"),
    }
}

pub struct Client {
    base: String,
    code: String,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(address: &str, code: &str, timeout: Duration) -> Result<Client> {
        let addr = with_port(address);
        let (host, port) = addr.rsplit_once(':').map_or((addr.as_str(), PORT), |(h, p)| (h, p.parse().unwrap_or(PORT)));
        if !local(host, port) {
            bail!("{host} isn't on your home network");
        }
        let agent = ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).max_redirects(0).build().into();
        Ok(Client { base: format!("http://{addr}"), code: code.trim().to_string(), agent })
    }

    fn get(&self, path: &str) -> Result<ureq::http::Response<ureq::Body>> {
        let r = self.agent.get(format!("{}{path}", self.base)).header("X-Gamut-Code", &self.code).call()?;
        match r.status().as_u16() {
            200 => Ok(r),
            401 => bail!("the pairing code is wrong"),
            429 => bail!("too many wrong pairing codes: wait 10 minutes"),
            404 => bail!("not found"),
            s => bail!("the Deck answered {s}"),
        }
    }

    fn json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        Ok(self.get(path)?.body_mut().with_config().limit(256 << 20).read_json()?)
    }

    pub fn info(&self) -> Result<Info> {
        self.json("/v1/info")
    }

    pub fn sessions(&self, after: i64) -> Result<Vec<Session>> {
        Ok(self.json::<List>(&format!("/v1/sessions?after={after}"))?.sessions)
    }

    pub fn apps(&self) -> Result<HashMap<String, App>> {
        self.json("/v1/apps")
    }

    pub fn playtime(&self) -> Result<Vec<Session>> {
        Ok(self.json::<List>("/v1/playtime")?.sessions)
    }

    /// Every screenshot on the Deck; None from a recorder too old to list them.
    pub fn shots(&self) -> Result<Option<Vec<RemoteShot>>> {
        #[derive(serde::Deserialize)]
        struct Shots {
            shots: Vec<RemoteShot>,
        }
        match self.json::<Shots>("/v1/shots") {
            Ok(s) => Ok(Some(s.shots)),
            Err(e) if e.to_string() == "not found" => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn shot(&self, app_id: u64, file: &str) -> Result<Vec<u8>> {
        let file: String = file.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        Ok(self.get(&format!("/v1/shot/{app_id}/{file}"))?.into_body().with_config().limit(64 << 20).read_to_vec()?)
    }

    /// A shortcut's custom art ("cover", "hero"), if it has one.
    pub fn art(&self, app_id: u64, kind: &str) -> Result<Option<Vec<u8>>> {
        match self.get(&format!("/v1/art/{app_id}/{kind}")) {
            Ok(r) => Ok(Some(r.into_body().with_config().limit(32 << 20).read_to_vec()?)),
            Err(e) if e.to_string() == "not found" => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// A screenshot in Steam's folder on the Deck (`760/remote/<app_id>/screenshots`).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RemoteShot {
    pub app_id: u64,
    pub file: String,
    pub size: u64,
    pub mtime: i64,
}

/// Steam's "20241103123456_1.jpg" as "2024-11-03 12-34-56 Deck 1.jpg", like Gamut's own shots.
fn shot_name(file: &str) -> String {
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, "jpg"));
    let (t, n) = stem.split_once('_').unwrap_or((stem, "1"));
    if t.len() == 14 && t.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{} {}-{}-{} Deck {n}.{ext}", &t[..4], &t[4..6], &t[6..8], &t[8..10], &t[10..12], &t[12..14])
    } else {
        format!("Deck {file}")
    }
}

/// What a screenshot pull did.
#[derive(Debug, Default, PartialEq)]
pub struct ShotsPulled {
    pub listed: usize,
    pub copied: usize,
    /// Of non-Steam games' shots, none matched a linked app.
    pub unmatched: usize,
}

/// Copies new screenshots of non-Steam Deck apps into their games' Gamut folders (Steam games' come
/// through Steam's own folder).
pub fn pull_shots(lib: &Library, client: &Client, device: &str) -> Result<ShotsPulled> {
    let Some(list) = client.shots()? else {
        log::info!("Steam Deck: the recorder is too old to send screenshots (update Gamut Recorder)");
        return Ok(ShotsPulled::default());
    };
    copy_shots(lib, device, &list, &crate::screenshots::root(), |s| client.shot(s.app_id, &s.file))
}

fn copy_shots(lib: &Library, device: &str, list: &[RemoteShot], root: &std::path::Path, fetch: impl Fn(&RemoteShot) -> Result<Vec<u8>>) -> Result<ShotsPulled> {
    let games = lib.all()?;
    let by_app: HashMap<u64, i64> = {
        // Steam games' shots reach the PC through Steam; Deck-only games made from a Steam app don't.
        let mut st = lib.conn.prepare(
            "SELECT DISTINCT d.app_id, d.game_id FROM deck_sessions d JOIN games g ON g.id = d.game_id WHERE g.source != 'steam'",
        )?;
        let r = st.query_map([], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        r
    };
    let done = |app: u64, file: &str| -> rusqlite::Result<bool> {
        lib.conn.query_row("SELECT EXISTS(SELECT 1 FROM deck_shots WHERE device = ?1 AND app_id = ?2 AND file = ?3)", params![device, app as i64, file], |r| r.get(0))
    };
    let steam: HashSet<String> = games.iter().filter(|g| g.source == Source::Steam).map(|g| g.source_id.clone()).collect();
    // Steam names a shortcut's screenshot folder by the low 24 bits of its app id (Deadpool 0xe6d8b188 → 0xd8b188).
    let mut by_app = by_app;
    let folders: Vec<(u64, i64)> = by_app.iter().filter(|(a, _)| **a > 0xFF_FFFF).map(|(a, g)| (a & 0xFF_FFFF, *g)).collect();
    for (f, g) in folders {
        if !steam.contains(&f.to_string()) {
            by_app.entry(f).or_insert(g);
        }
    }
    let mut out = ShotsPulled { listed: list.len(), ..Default::default() };
    let mut unknown: HashMap<u64, usize> = HashMap::new();
    for s in list {
        let Some(g) = by_app.get(&s.app_id).and_then(|id| games.iter().find(|g| g.id == *id)) else {
            if !steam.contains(&s.app_id.to_string()) {
                *unknown.entry(s.app_id).or_default() += 1;
            }
            continue;
        };
        if done(s.app_id, &s.file)? || s.file.contains(['/', '\\']) {
            continue;
        }
        let dir = root.join(crate::screenshots::folder_name(g, &games));
        let path = dir.join(shot_name(&s.file));
        // One bad file is skipped (tried again next time), not the rest.
        let r = (|| -> Result<bool> {
            if path.exists() {
                return Ok(false);
            }
            let bytes = fetch(s)?;
            std::fs::create_dir_all(&dir)?;
            std::fs::write(&path, &bytes)?;
            // Dated by when it was taken: the index and Replay go by the file's time.
            let at = std::time::UNIX_EPOCH + Duration::from_secs(s.mtime.max(0) as u64);
            std::fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(at))?;
            Ok(true)
        })();
        match r {
            Ok(new) => {
                out.copied += new as usize;
                lib.conn.execute("INSERT OR IGNORE INTO deck_shots (device, app_id, file) VALUES (?1, ?2, ?3)", params![device, s.app_id as i64, s.file])?;
            }
            Err(e) => log::warn!("Steam Deck screenshot {}/{}: {e:#}", s.app_id, s.file),
        }
    }
    out.unmatched = unknown.values().sum();
    log::info!("Steam Deck screenshots: {} listed, {} copied; not linked to a game (app id: count): {unknown:?}", out.listed, out.copied);
    Ok(out)
}

/// The recorder with device id `device` on the PC's local networks: each /24 is probed on the port.
pub fn find_on_network(device: &str, code: &str) -> Option<String> {
    let mut nets = HashSet::new();
    // The PC's own addresses, via the route to a private address (nothing is sent).
    for probe in ["192.168.0.1:9", "10.0.0.1:9", "172.16.0.1:9"] {
        if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if s.connect(probe).is_ok() {
                if let Ok(SocketAddr::V4(a)) = s.local_addr() {
                    if a.ip().is_private() {
                        nets.insert(a.ip().octets()[..3].to_vec());
                    }
                }
            }
        }
    }
    let found = std::sync::Mutex::new(None);
    let hosts: Vec<u8> = (1..=254).collect();
    for net in nets {
        std::thread::scope(|sc| {
            for chunk in hosts.chunks(32) {
                let (found, net) = (&found, &net);
                sc.spawn(move || {
                    for &last in chunk {
                        let ip = Ipv4Addr::new(net[0], net[1], net[2], last);
                        let sa = SocketAddr::new(IpAddr::V4(ip), PORT);
                        if TcpStream::connect_timeout(&sa, Duration::from_millis(300)).is_err() {
                            continue;
                        }
                        let addr = format!("{ip}:{PORT}");
                        let same = Client::new(&addr, code, Duration::from_secs(3)).and_then(|c| c.info()).is_ok_and(|i| i.device == device);
                        if same {
                            *found.lock().unwrap() = Some(addr);
                        }
                    }
                });
            }
        });
        if let Some(a) = found.lock().unwrap().take() {
            return Some(a);
        }
    }
    None
}

/// Whether `host:port` resolves at all (a ".local" name needs mDNS).
pub fn resolves(address: &str) -> bool {
    with_port(address).to_socket_addrs().is_ok_and(|mut a| a.next().is_some())
}

/// What a Deck app is, for matching.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ident {
    /// Stable across shortcut re-creation: "steam:<id>", "rom:<system>/<entry>", "vita:<id>", "exe:<path>", "name:<key>".
    pub key: String,
    /// The ROM's file (or folder) name under its system folder.
    pub rom: Option<String>,
    pub vita: Option<String>,
    /// The Windows exe's file name and its folder's, lowercase.
    pub exe: Option<(String, String)>,
    pub platform: Option<&'static str>,
}

/// EmuDeck's ROM folders and Gamut's (Playnite's) platform names.
const SYSTEMS: &[(&str, &str)] = &[
    ("gb", "Nintendo Game Boy"),
    ("gbc", "Nintendo Game Boy Color"),
    ("gba", "Nintendo Game Boy Advance"),
    ("nes", "Nintendo Entertainment System"),
    ("famicom", "Nintendo Entertainment System"),
    ("snes", "Nintendo SNES"),
    ("sfc", "Nintendo SNES"),
    ("snesna", "Nintendo SNES"),
    ("n64", "Nintendo 64"),
    ("nds", "Nintendo DS"),
    ("n3ds", "Nintendo 3DS"),
    ("3ds", "Nintendo 3DS"),
    ("gc", "Nintendo GameCube"),
    ("gamecube", "Nintendo GameCube"),
    ("wii", "Nintendo Wii"),
    ("wiiu", "Nintendo Wii U"),
    ("switch", "Nintendo Switch"),
    ("psx", "Sony PlayStation"),
    ("ps1", "Sony PlayStation"),
    ("ps2", "Sony PlayStation 2"),
    ("ps3", "Sony PlayStation 3"),
    ("psp", "Sony PlayStation Portable"),
    ("psvita", "Sony PlayStation Vita"),
    ("xbox", "Microsoft Xbox"),
    ("xbox360", "Microsoft Xbox 360"),
    ("genesis", "Sega Genesis"),
    ("megadrive", "Sega Genesis"),
    ("segacd", "Sega CD"),
    ("saturn", "Sega Saturn"),
    ("dreamcast", "Sega Dreamcast"),
    ("mastersystem", "Sega Master System"),
    ("gamegear", "Sega Game Gear"),
];

pub const PC: &str = "PC (Windows)";

/// Folders inside a system folder that aren't the game ("roms/xbox360/roms/xbla/Banjo Kazooie").
const NOT_GAMES: &[&str] = &["roms", "xbla", "games", "ps3_game", "usrdir"];

/// The quoted (or space-delimited) path around `at` in a command line. Double quotes first: names have apostrophes.
fn around(cmd: &str, at: usize) -> &str {
    for q in ['"', '\''] {
        // Quotes pair up in order: the region holding `at`, if any.
        let pos: Vec<usize> = cmd.match_indices(q).map(|(i, _)| i).collect();
        if let Some(p) = pos.chunks_exact(2).find(|p| p[0] < at && at < p[1]) {
            return cmd[p[0] + 1..p[1]].trim_matches('\'');
        }
    }
    let (before, rest) = (&cmd[..at], &cmd[at..]);
    let s = before.rfind(' ').map_or(0, |i| i + 1);
    &cmd[s..rest.find(' ').map_or(cmd.len(), |i| at + i)]
}

/// Steam tools and launchers rather than games: suggested as ignored in the review.
pub fn is_tool(key: &str, name: &str) -> bool {
    const STEAM: &[&str] = &["228980", "1070560", "1391110", "1628350", "1493710", "2805730", "2348590", "1887720", "1826330"];
    // Matched at the start of the name only ("Persona 3: Dancing in Moonlight" is a game).
    const NAMES: &[&str] = &[
        "moonlight", "chiaki", "greenlight", "xbplay", "geforce now", "nvidia geforce now", "nested desktop", "epic games", "heroic",
        "lutris", "steamworks", "emudeck", "steam rom manager", "decky", "xbox cloud", "google chrome", "chrome", "firefox",
    ];
    if key.strip_prefix("steam:").is_some_and(|id| STEAM.contains(&id)) {
        return true;
    }
    let n = name.to_lowercase();
    // An emulator started on its own (its name, no ROM).
    NAMES.iter().any(|t| n.starts_with(t)) || !key.starts_with("rom:") && crate::roms::is_emulator(n.trim()) || ["citra", "cemu", "xenia", "dolphin emulator", "ryujinx", "yuzu", "retroarch", "duckstation", "pcsx2", "ppsspp", "rpcs3", "vita3k"].iter().any(|e| n.starts_with(e) && !key.starts_with("rom:"))
}

fn stem(file: &str) -> String {
    let f = file.trim().to_lowercase();
    match f.rsplit_once('.') {
        Some((s, ext)) if !s.is_empty() && ext.len() <= 4 && ext.chars().all(|c| c.is_ascii_alphanumeric()) => s.to_string(),
        _ => f,
    }
}

pub fn ident(app_id: u64, shortcut: bool, name: &str, exe: &str, launch: &str) -> Ident {
    if !shortcut {
        return Ident { key: format!("steam:{app_id}"), ..Default::default() };
    }
    let cmd = format!("{exe} {launch}");
    if let Some(at) = cmd.find("/Emulation/roms/") {
        let path = around(&cmd, at);
        let after = &path[path.find("/Emulation/roms/").unwrap_or(0) + "/Emulation/roms/".len()..];
        let mut parts = after.split('/').filter(|p| !p.is_empty());
        if let Some(system) = parts.next().map(str::to_lowercase) {
            let platform = SYSTEMS.iter().find(|s| s.0 == system).map(|s| s.1);
            if let Some(entry) = parts.find(|p| !NOT_GAMES.contains(&p.to_lowercase().as_str())) {
                return Ident { key: format!("rom:{system}/{}", entry.to_lowercase()), rom: Some(entry.to_string()), platform, ..Default::default() };
            }
        }
    }
    // Vita3K: "-r PCSE00764" (title id).
    if exe.to_lowercase().contains("vita3k") {
        if let Some(id) = cmd.split(|c: char| !c.is_ascii_alphanumeric()).find(|w| w.len() == 9 && w[..4].chars().all(|c| c.is_ascii_uppercase()) && w[4..].chars().all(|c| c.is_ascii_digit())) {
            return Ident { key: format!("vita:{id}"), vita: Some(id.to_string()), platform: Some("Sony PlayStation Vita"), ..Default::default() };
        }
    }
    // ASCII lowercasing keeps byte offsets (full lowercasing can change lengths).
    if let Some(at) = cmd.to_ascii_lowercase().find(".exe") {
        let path = around(&cmd, at);
        let path = &path[..(path.to_ascii_lowercase().find(".exe").unwrap_or(0) + 4).min(path.len())];
        let mut segs = path.rsplit(['/', '\\']);
        let file = segs.next().unwrap_or("").to_lowercase();
        let dir = segs.next().unwrap_or("").to_lowercase();
        return Ident { key: format!("exe:{}", path.to_lowercase()), exe: Some((file, dir)), platform: Some(PC), ..Default::default() };
    }
    match crate::health::numeral_key(name) {
        k if k.is_empty() => Ident { key: format!("app:{app_id}"), ..Default::default() },
        k => Ident { key: format!("name:{k}"), ..Default::default() },
    }
}

/// How a Deck app relates to the library.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Found {
    Linked(i64),
    Ignored,
    /// Certain (same Steam app, ROM, title id or exe, or the only same-name game on the same platform).
    Sure(i64),
    /// Likely, for the user to confirm.
    Guess(i64),
    None,
}

fn path_parts(p: &str) -> Vec<String> {
    p.split(['/', '\\']).filter(|s| !s.is_empty()).map(stem).collect()
}

fn same_platform(g: &Game, p: &str) -> bool {
    crate::health::platform(g).eq_ignore_ascii_case(p) || p == PC && crate::health::platform(g).is_empty()
}

pub fn find(id: &Ident, name: &str, app_id: u64, games: &[Game], links: &HashMap<String, i64>, skipped: &HashSet<String>) -> Found {
    if let Some(g) = links.get(&id.key) {
        return Found::Linked(*g);
    }
    if skipped.contains(&id.key) {
        return Found::Ignored;
    }
    if id.key.starts_with("steam:") {
        let sid = app_id.to_string();
        if let Some(g) = games.iter().find(|g| g.source == Source::Steam && g.source_id == sid) {
            return Found::Sure(g.id);
        }
    }
    let custom = || games.iter().filter(|g| g.source == Source::Custom);
    let one = |v: Vec<&Game>| (v.len() == 1).then(|| v[0].id);
    if let Some(rom) = &id.rom {
        let s = stem(rom);
        let hits: Vec<&Game> = custom()
            .filter(|g| g.rom().or(g.args.clone()).is_some_and(|r| path_parts(&r).contains(&s)))
            .filter(|g| id.platform.is_none_or(|p| same_platform(g, p) || crate::health::platform(g).is_empty()))
            .collect();
        if let Some(g) = one(hits) {
            return Found::Sure(g);
        }
    }
    if let Some(v) = &id.vita {
        if let Some(g) = one(custom().filter(|g| g.args.as_deref().is_some_and(|a| a.contains(v.as_str()))).collect()) {
            return Found::Sure(g);
        }
    }
    if let Some((file, dir)) = &id.exe {
        let hits = custom()
            .filter(|g| {
                let e = g.exe.as_deref().unwrap_or("").to_lowercase();
                let mut segs = e.rsplit(['/', '\\']);
                segs.next() == Some(file.as_str()) && segs.next() == Some(dir.as_str())
            })
            .collect();
        if let Some(g) = one(hits) {
            return Found::Sure(g);
        }
    }
    let key = crate::health::numeral_key(name);
    if key.is_empty() {
        return Found::None;
    }
    let named: Vec<&Game> = games.iter().filter(|g| crate::health::numeral_key(&g.name) == key).collect();
    let same: Vec<&Game> = named.iter().copied().filter(|g| id.platform.is_some_and(|p| same_platform(g, p))).collect();
    if let Some(g) = one(same.clone()) {
        return Found::Sure(g);
    }
    if let Some(g) = same.first().or(named.first()) {
        return Found::Guess(g.id);
    }
    let loose = crate::health::loose_key(name);
    match games.iter().find(|g| !loose.is_empty() && crate::health::loose_key(&g.name) == loose) {
        Some(g) => Found::Guess(g.id),
        None => Found::None,
    }
}

/// Keeps new sessions (already-known ones are ignored). Returns how many were new.
pub fn store(lib: &Library, device: &str, list: &[Session], apps: &HashMap<String, App>) -> Result<usize> {
    let c = &lib.conn;
    let mut add = c.prepare(
        "INSERT OR IGNORE INTO deck_sessions (uid, device, app_id, name, key, platform, cmd, start, end) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut n = 0;
    for s in list.iter().filter(|s| s.end - s.start >= 60 && !s.id.is_empty()) {
        // PlayTime's sessions carry no exe: the shortcut's current one, if it still exists.
        let app = apps.get(&s.app_id.to_string());
        let (exe, launch) = match (s.exe.is_empty() && s.launch.is_empty(), app) {
            (true, Some(a)) => (a.exe.as_str(), a.launch.as_str()),
            _ => (s.exe.as_str(), s.launch.as_str()),
        };
        let name = if s.name.is_empty() { app.map_or("", |a| a.name.as_str()) } else { s.name.as_str() };
        let id = ident(s.app_id, s.shortcut, name, exe, launch);
        let cmd = format!("{exe} {launch}");
        n += add.execute(params![s.id, device, s.app_id as i64, name, id.key, id.platform, cmd.trim(), s.start, s.end])?;
    }
    Ok(n)
}

/// A Deck app waiting for the user: link, add or ignore.
#[derive(Debug, Clone)]
pub struct Pending {
    pub key: String,
    pub name: String,
    pub app_id: u64,
    pub platform: Option<String>,
    pub cmd: String,
    pub minutes: i64,
    pub sessions: usize,
    pub last: i64,
    pub guess: Option<i64>,
    /// A tool or launcher: suggested as ignored.
    pub tool: bool,
    /// Other apps with the same name (an old and a new shortcut of one game): decided together.
    pub also: Vec<String>,
}

impl Pending {
    /// This app's key and those of same-name apps.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.key).chain(&self.also)
    }
}

/// A Deck app that links to a library game without asking.
#[derive(Debug, Clone)]
pub struct Auto {
    pub name: String,
    pub game: i64,
    pub minutes: i64,
    pub sessions: usize,
}

/// What an import does: apps linked on their own, and the rest for review.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub auto: Vec<Auto>,
    pub pending: Vec<Pending>,
    /// Deck sessions waiting, and the oldest one's start.
    pub sessions: usize,
    pub since: Option<i64>,
}

const APPROVED: &str = "deck_approved";

/// Whether the user accepted the first import (until then pulls only fetch).
pub fn approved(lib: &Library) -> Result<bool> {
    Ok(lib.meta_value(APPROVED)?.is_some())
}

/// Accepts the first import and applies it.
pub fn approve(lib: &Library, games: &[Game]) -> Result<Plan> {
    lib.set_meta_value(APPROVED, crate::now())?;
    resolve(lib, games)
}

/// What `resolve` would do, changing nothing.
pub fn preview(lib: &Library, games: &[Game]) -> Result<Plan> {
    plan(lib, games, false)
}

/// Links what's certain, applies sessions of linked apps, and returns the rest for review.
pub fn resolve(lib: &Library, games: &[Game]) -> Result<Plan> {
    plan(lib, games, true)
}

fn plan(lib: &Library, games: &[Game], write: bool) -> Result<Plan> {
    let links = lib.store_links(STORE)?;
    let skipped = lib.store_skipped(STORE)?;
    let rows: Vec<(String, String, i64, Option<String>, String, i64, i64)> = {
        let mut st = lib.conn.prepare(
            "SELECT key, name, app_id, platform, cmd, start, end FROM deck_sessions WHERE session_id IS NULL ORDER BY start",
        )?;
        let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.collect::<rusqlite::Result<_>>()?;
        r
    };
    let mut pending: HashMap<String, Pending> = HashMap::new();
    for (key, name, app_id, platform, cmd, start, end) in rows {
        let p = pending.entry(key.clone()).or_insert_with(|| Pending {
            key: key.clone(),
            name: name.clone(),
            app_id: app_id as u64,
            platform: platform.clone(),
            cmd: cmd.clone(),
            minutes: 0,
            sessions: 0,
            last: 0,
            guess: None,
            tool: false,
            also: Vec::new(),
        });
        p.minutes += minutes(start, end);
        p.sessions += 1;
        if end >= p.last {
            (p.last, p.name, p.app_id, p.cmd) = (end, name, app_id as u64, cmd);
        }
    }
    // Names of apps linked already: an old shortcut of the same game (PlayTime's history) follows them.
    let mut by_name: HashMap<String, i64> = HashMap::new();
    {
        let mut st = lib.conn.prepare("SELECT DISTINCT d.name, l.game_id FROM deck_sessions d JOIN store_links l ON l.store = ?1 AND l.store_id = d.key")?;
        for r in st.query_map([STORE], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (n, g) = r?;
            by_name.insert(crate::health::numeral_key(&n), g);
        }
    }
    let mut list: Vec<(String, Pending)> = pending.into_iter().collect();
    // Names last, so they can follow what ROMs and exes linked.
    list.sort_by_key(|(k, _)| k.starts_with("name:"));
    let mut out = Vec::new();
    let mut auto = Vec::new();
    let sessions = list.iter().map(|(_, p)| p.sessions).sum();
    let since = lib.conn.query_row("SELECT MIN(start) FROM deck_sessions WHERE session_id IS NULL", [], |r| r.get::<_, Option<i64>>(0))?;
    for (key, mut p) in list {
        let id = ident(p.app_id, !key.starts_with("steam:"), &p.name, &p.cmd, "");
        let id = Ident { key: key.clone(), ..id };
        let mut found = find(&id, &p.name, p.app_id, games, &links, &skipped);
        if key.starts_with("name:") && matches!(found, Found::Guess(_) | Found::None) {
            if let Some(g) = by_name.get(&crate::health::numeral_key(&p.name)) {
                found = Found::Sure(*g);
            }
        }
        if let Found::Linked(g) | Found::Sure(g) = found {
            auto.push(Auto { name: p.name.clone(), game: g, minutes: p.minutes, sessions: p.sessions });
        }
        match found {
            Found::Linked(g) => {
                if write {
                    lib.atomic(|| apply(lib, &key, g))?;
                }
            }
            Found::Sure(g) => {
                if write {
                    lib.atomic(|| {
                        lib.link_store(STORE, &key, g)?;
                        apply(lib, &key, g)
                    })?;
                }
                by_name.insert(crate::health::numeral_key(&p.name), g);
            }
            Found::Ignored => {}
            Found::Guess(g) => {
                p.tool = is_tool(&key, &p.name);
                p.guess = Some(g);
                out.push(p);
            }
            Found::None => {
                p.tool = is_tool(&key, &p.name);
                out.push(p);
            }
        }
    }
    // One row per game name; the app with a ROM, exe or id leads.
    out.sort_by_key(|p| (p.key.starts_with("name:") || p.key.starts_with("app:"), -p.last));
    let mut merged: Vec<Pending> = Vec::new();
    for p in out {
        let k = crate::health::numeral_key(&p.name);
        // Same name, and not two known, different systems (a GB and an NES "Tetris").
        let fits = |m: &Pending| m.platform.is_none() || p.platform.is_none() || m.platform == p.platform;
        match merged.iter_mut().find(|m| !k.is_empty() && crate::health::numeral_key(&m.name) == k && fits(m)) {
            Some(m) => {
                m.also.push(p.key);
                (m.minutes, m.sessions, m.last) = (m.minutes + p.minutes, m.sessions + p.sessions, m.last.max(p.last));
                m.guess = m.guess.or(p.guess);
            }
            None => merged.push(p),
        }
    }
    let mut out = merged;
    out.sort_by(|a, b| b.last.cmp(&a.last));
    auto.sort_by(|a, b| b.minutes.cmp(&a.minutes));
    Ok(Plan { auto, pending: out, sessions, since })
}

fn minutes(start: i64, end: i64) -> i64 {
    ((end - start) + 30) / 60
}

/// Turns a linked app's pending Deck sessions into play sessions of `game`.
fn apply(lib: &Library, key: &str, game: i64) -> Result<()> {
    let c = &lib.conn;
    let steam = c
        .query_row("SELECT source = 'steam' FROM games WHERE id = ?1", [game], |r| r.get::<_, bool>(0))
        .optional()?;
    let Some(steam) = steam else { return Ok(()) };
    let rows: Vec<(String, i64, i64)> = {
        let mut st = c.prepare("SELECT uid, start, end FROM deck_sessions WHERE key = ?1 AND session_id IS NULL ORDER BY start")?;
        let r = st.query_map([key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        r
    };
    for (uid, start, end) in rows {
        let m = minutes(start, end);
        c.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, ?3, ?4)", params![game, start, m, KIND])?;
        let sid = c.last_insert_rowid();
        // Steam's total already has this play: it replaces the scan's rough session for it.
        let covered = if steam { consume(lib, game, start, end, m)? } else {
            c.execute("UPDATE games SET playtime_min = playtime_min + ?2, last_played = MAX(last_played, ?3) WHERE id = ?1", params![game, m, end])?;
            0
        };
        c.execute(
            "UPDATE deck_sessions SET game_id = ?2, session_id = ?3, minutes = ?4, covered = ?5 WHERE uid = ?1",
            params![uid, game, sid, m, covered],
        )?;
    }
    Ok(())
}

/// Takes up to `m` minutes off the game's Steam scan sessions dated from this Deck session on (scans date play late).
fn consume(lib: &Library, game: i64, start: i64, end: i64, m: i64) -> Result<i64> {
    let c = &lib.conn;
    let rows: Vec<(i64, i64)> = {
        let mut st = c.prepare(
            "SELECT id, minutes FROM sessions WHERE game_id = ?1 AND kind = 1 AND start >= ?2 - 3600 AND start <= ?3 ORDER BY start",
        )?;
        let r = st.query_map(params![game, start, end + STEAM_LAG], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        r
    };
    let mut left = m;
    for (id, mins) in rows {
        if left <= 0 {
            break;
        }
        let take = mins.min(left);
        if take == mins {
            c.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        } else {
            c.execute("UPDATE sessions SET minutes = minutes - ?2 WHERE id = ?1", params![id, take])?;
        }
        left -= take;
    }
    Ok(m - left)
}

/// Steam growth `delta` seen at a scan, less what Deck sessions already account for (marked covered).
pub(crate) fn steam_growth(c: &rusqlite::Connection, game: i64, delta: i64, scan_at: i64) -> rusqlite::Result<i64> {
    let rows: Vec<(String, i64)> = {
        let mut st = c.prepare(
            "SELECT uid, minutes - covered FROM deck_sessions WHERE game_id = ?1 AND session_id IS NOT NULL AND covered < minutes AND end >= ?2 ORDER BY start",
        )?;
        let r = st.query_map(params![game, scan_at - STEAM_LAG], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        r
    };
    let mut left = delta;
    for (uid, open) in rows {
        if left <= 0 {
            break;
        }
        let take = open.min(left);
        c.execute("UPDATE deck_sessions SET covered = covered + ?2 WHERE uid = ?1", params![uid, take])?;
        left -= take;
    }
    Ok(left)
}

/// Undoes a key's applied sessions (before linking it elsewhere or ignoring it).
fn unapply(lib: &Library, key: &str) -> Result<()> {
    let c = &lib.conn;
    let rows: Vec<(String, i64, i64, i64, i64, i64)> = {
        let mut st = c.prepare(
            "SELECT d.uid, d.game_id, d.session_id, d.minutes, d.covered, d.start FROM deck_sessions d WHERE d.key = ?1 AND d.session_id IS NOT NULL",
        )?;
        let r = st.query_map([key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<rusqlite::Result<_>>()?;
        r
    };
    for (uid, game, sid, m, covered, start) in rows {
        c.execute("DELETE FROM sessions WHERE id = ?1", [sid])?;
        let steam = c.query_row("SELECT source = 'steam' FROM games WHERE id = ?1", [game], |r| r.get::<_, bool>(0)).optional()?;
        match steam {
            // The scan's minutes it took come back as a Steam session.
            Some(true) if covered > 0 => {
                c.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, ?3, 1)", params![game, start, covered])?;
            }
            Some(false) => {
                c.execute("UPDATE games SET playtime_min = MAX(0, playtime_min - ?2) WHERE id = ?1", params![game, m])?;
            }
            _ => {}
        }
        c.execute("UPDATE deck_sessions SET game_id = NULL, session_id = NULL, minutes = 0, covered = 0 WHERE uid = ?1", [uid])?;
    }
    Ok(())
}

/// Takes a game's Deck apps off it (before it's merged into another); returns their keys.
pub(crate) fn unlink_game(lib: &Library, game: i64) -> Result<Vec<String>> {
    let keys: Vec<String> = {
        let mut st = lib.conn.prepare("SELECT store_id FROM store_links WHERE store = ?1 AND game_id = ?2")?;
        let r = st.query_map(params![STORE, game], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        r
    };
    lib.atomic(|| {
        for k in &keys {
            unapply(lib, k)?;
            lib.conn.execute("DELETE FROM store_links WHERE store = ?1 AND store_id = ?2", params![STORE, k])?;
        }
        Ok(())
    })?;
    Ok(keys)
}

/// The user's choice for a Deck app.
pub fn link(lib: &Library, key: &str, game: i64) -> Result<()> {
    lib.atomic(|| {
        unapply(lib, key)?;
        lib.conn.execute("DELETE FROM store_skipped WHERE store = ?1 AND store_id = ?2", params![STORE, key])?;
        lib.link_store(STORE, key, game)?;
        apply(lib, key, game)
    })
}

pub fn ignore(lib: &Library, key: &str) -> Result<()> {
    lib.atomic(|| {
        unapply(lib, key)?;
        lib.conn.execute("DELETE FROM store_links WHERE store = ?1 AND store_id = ?2", params![STORE, key])?;
        lib.skip_store_game(STORE, key)
    })
}

/// A new library game for a Deck-only app (no launch on the PC); returns its id.
pub fn add_new(lib: &Library, p: &Pending) -> Result<i64> {
    lib.atomic(|| {
        let steam = p.key.strip_prefix("steam:");
        lib.conn.execute(
            "INSERT INTO games (source, source_id, name, installed, platform, store, added) VALUES ('custom', ?1, ?2, 0, ?3, ?4, ?5)",
            params![steam.unwrap_or(""), p.name, p.platform.as_deref().unwrap_or(if steam.is_some() { PC } else { "" }), STORE, crate::now()],
        )?;
        let id = lib.conn.last_insert_rowid();
        for k in p.keys() {
            lib.link_store(STORE, k, id)?;
            apply(lib, k, id)?;
        }
        Ok(id)
    })
}

/// Apps linked to a game, for its details: (key, name).
pub fn linked_to(lib: &Library, game: i64) -> Result<Vec<(String, String)>> {
    let mut st = lib.conn.prepare(
        "SELECT l.store_id, COALESCE((SELECT name FROM deck_sessions d WHERE d.key = l.store_id ORDER BY end DESC LIMIT 1), '')
         FROM store_links l WHERE l.store = ?1 AND l.game_id = ?2",
    )?;
    let v = st.query_map(params![STORE, game], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

/// Deck-only games still waiting for their shortcut's art: (game, app id).
pub fn art_wanted(lib: &Library) -> Result<Vec<(i64, u64)>> {
    let mut st = lib.conn.prepare(
        "SELECT g.id, (SELECT d.app_id FROM deck_sessions d WHERE d.game_id = g.id AND d.key NOT LIKE 'steam:%' ORDER BY d.end DESC LIMIT 1) AS app
         FROM games g WHERE g.store = ?1 AND g.source = 'custom' AND app IS NOT NULL
         AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'deck_art:' || g.id)",
    )?;
    let v = st.query_map([STORE], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u64)))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

/// The Deck answered for this game's art (with or without any): not asked again.
pub fn art_done(lib: &Library, game: i64) -> Result<()> {
    lib.set_meta_value(&format!("deck_art:{game}"), crate::now())
}

/// Last imported recorder session per device (`meta`).
pub fn seq_key(device: &str) -> String {
    format!("deck_seq:{device}")
}

/// What one pull did.
#[derive(Debug, Default)]
pub struct Pulled {
    pub new: usize,
    /// The address now (changes when the Deck moved and was found again).
    pub address: String,
    pub name: String,
    pub device: String,
}

/// Fetches new sessions (and, once, PlayTime's history) into `deck_sessions`. `search`: look for a Deck
/// that moved to another address across the local network (not on every background pull).
pub fn pull(lib: &Library, s: &Settings, search: bool) -> Result<Pulled> {
    let short = Duration::from_secs(5);
    let mut address = with_port(&s.address);
    let mut info = Client::new(&address, &s.code, short).and_then(|c| c.info());
    // A new address from the router: by host name, then by searching the network.
    if info.is_err() && !s.device.is_empty() {
        let mut tries = Vec::new();
        if !s.name.is_empty() {
            tries.push(with_port(&format!("{}.local", s.name)));
        }
        for a in tries {
            if resolves(&a) {
                if let Ok(i) = Client::new(&a, &s.code, short).and_then(|c| c.info()) {
                    if i.device == s.device {
                        (address, info) = (a, Ok(i));
                        break;
                    }
                }
            }
        }
        if info.is_err() && search {
            if let Some(a) = find_on_network(&s.device, &s.code) {
                info = Client::new(&a, &s.code, short).and_then(|c| c.info());
                address = a;
            }
        }
    }
    let info = info?;
    let client = Client::new(&address, &s.code, Duration::from_secs(60))?;
    let key = seq_key(&info.device);
    let mut after = lib.conn.query_row("SELECT value FROM meta WHERE key = ?1", [&key], |r| r.get::<_, i64>(0)).optional()?.unwrap_or(0);
    let mut new = 0;
    let mut apps: Option<HashMap<String, App>> = None;
    let pt_key = format!("deck_playtime:{}", info.device);
    let pt_done = lib.conn.query_row("SELECT COUNT(*) FROM meta WHERE key = ?1", [&pt_key], |r| r.get::<_, i64>(0))? > 0;
    if !pt_done {
        let a = client.apps()?;
        // Imported once: a failed read is tried again next time, without holding up new sessions.
        match client.playtime() {
            Ok(list) => {
                new += lib.atomic(|| {
                    let n = store(lib, &info.device, &list, &a)?;
                    lib.conn.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![pt_key, list.len() as i64])?;
                    Ok(n)
                })?;
            }
            Err(e) => log::warn!("Steam Deck: PlayTime history not read yet: {e:#}"),
        }
        apps = Some(a);
    }
    loop {
        let list = client.sessions(after)?;
        let Some(last) = list.iter().map(|s| s.seq).max() else { break };
        let a = match &apps {
            Some(a) => a,
            None => apps.insert(client.apps()?),
        };
        new += lib.atomic(|| {
            let n = store(lib, &info.device, &list, a)?;
            lib.conn.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![key, last])?;
            Ok(n)
        })?;
        after = last;
    }
    Ok(Pulled { new, address, name: info.name, device: info.device })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idents_from_deck_shortcuts() {
        let i = ident(1, true, "Pokémon FireRed", "\"/home/deck/Emulation/tools/launchers/retroarch.sh\" -L /mgba_libretro.so \"/home/deck/Emulation/roms/gba/Pokemon FireRed.gba\"", "");
        assert_eq!((i.key.as_str(), i.rom.as_deref(), i.platform), ("rom:gba/pokemon firered.gba", Some("Pokemon FireRed.gba"), Some("Nintendo Game Boy Advance")));
        let i = ident(1, true, "Ben 10", "\"/home/deck/Emulation/tools/launchers/pcsx2-qt.sh\"", "-batch -fullscreen \"'/home/deck/Emulation/roms/ps2/Ben 10 - Alien Force (USA) (En,Fr,De,Es,It).iso'\"");
        assert_eq!(i.rom.as_deref(), Some("Ben 10 - Alien Force (USA) (En,Fr,De,Es,It).iso"));
        assert_eq!(i.platform, Some("Sony PlayStation 2"));
        let i = ident(1, true, "Banjo", "\"/home/deck/Emulation/tools/launchers/xenia.sh\" \"Z:/home/deck/Emulation/roms/xbox360/roms/xbla/Banjo Kazooie\"", "");
        assert_eq!((i.key.as_str(), i.platform), ("rom:xbox360/banjo kazooie", Some("Microsoft Xbox 360")));
        let i = ident(1, true, "R&C", "\"/home/deck/Emulation/tools/launchers/rpcs3.sh\" --no-gui \"'/home/deck/Emulation/roms/ps3/Ratchet & Clank Collection (USA) (En,Fr,Es)/PS3_GAME/USRDIR/EBOOT.BIN'\"", "");
        assert_eq!(i.rom.as_deref(), Some("Ratchet & Clank Collection (USA) (En,Fr,Es)"));
        let i = ident(1, true, "SSBB", "\"/home/deck/Emulation/tools/launchers/dolphin-emu.sh\"", "vblank_mode=0 %command% -b -e \"/home/deck/Emulation/roms/wii/SSBB_NTSC.gcz\"");
        assert_eq!(i.key, "rom:wii/ssbb_ntsc.gcz");
        let i = ident(1, true, "P4D", "\"/home/deck/Applications/Vita3K/Vita3K\" -Fr \"PCSE00764\"", "");
        assert_eq!((i.key.as_str(), i.platform), ("vita:PCSE00764", Some("Sony PlayStation Vita")));
        let i = ident(1, true, "Deadpool", "\"/run/media/deck/SD Card/non-steam games/Deadpool/Binaries/DP.exe\"", "");
        assert_eq!(i.exe, Some(("dp.exe".into(), "binaries".into())));
        assert_eq!(i.key, "exe:/run/media/deck/sd card/non-steam games/deadpool/binaries/dp.exe");
        assert_eq!(ident(1, true, "Nested Desktop", "\"steamos-nested-desktop\"", "").key, "name:nesteddesktop");
        assert_eq!(ident(1668510, false, "Trails", "", "").key, "steam:1668510");
        assert_eq!(ident(7, true, "", "", "").key, "app:7");
        assert_eq!(shot_name("20241103123456_2.jpg"), "2024-11-03 12-34-56 Deck 2.jpg");
        assert_eq!(shot_name("odd.png"), "Deck odd.png");
        // An unquoted ROM between a quoted launcher and a quoted option.
        let i = ident(1, true, "G", "\"/home/deck/Emulation/tools/launchers/retroarch.sh\"", "/home/deck/Emulation/roms/gba/Game.gba \"--fullscreen\"");
        assert_eq!(i.key, "rom:gba/game.gba");
        // Letters whose lowercase is longer don't shift the exe's position.
        let i = ident(1, true, "X", "\"/run/media/İİİ/Game/Game.exe\"", "");
        assert_eq!(i.exe, Some(("game.exe".into(), "game".into())));
    }

    #[test]
    fn copies_linked_deck_screenshots_once() {
        let lib = temp();
        let fan = lib.add_custom(&Game::new_custom("Fan Game".into(), None)).unwrap();
        let shot = |app: u64, file: &str| RemoteShot { app_id: app, file: file.into(), size: 3, mtime: 1_700_000_000 };
        let mut lib = lib;
        let st = steam(&mut lib, 100);
        lib.conn.execute("INSERT INTO deck_sessions (uid, device, app_id, name, key, start, end, game_id, session_id) VALUES ('a', 'd', 3000000001, 'Fan Game', 'exe:/x', 0, 600, ?1, 1), ('b', 'd', 1668510, 'Trails', 'steam:1668510', 0, 600, ?2, 2)", [fan, st]).unwrap();
        let root = std::env::temp_dir().join(format!("gamut-deckshots-{}", std::process::id()));
        // 3000000001 = 0xb2d05e01: its folder is 0xd05e01.
        let list = vec![shot(0xd05e01, "20241103123456_1.jpg"), shot(3000000001, "20241103123500_1.jpg"), shot(1668510, "20240101000000_1.jpg"), shot(77, "x.jpg")];
        let fetch = |s: &RemoteShot| if s.file.ends_with("3500_1.jpg") { bail!("gone") } else { Ok(b"jpg".to_vec()) };
        let got = copy_shots(&lib, "d", &list, &root, fetch).unwrap();
        // The Steam game's shot is Steam's to show; app 77 isn't linked.
        assert_eq!(got, ShotsPulled { listed: 4, copied: 1, unmatched: 1 });
        let dir = root.join("Fan Game");
        let file = dir.join("2024-11-03 12-34-56 Deck 1.jpg");
        let at = std::fs::metadata(&file).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(at, 1_700_000_000);
        // Deleted in Gamut: not fetched again; the failed one is tried again.
        std::fs::remove_file(&file).unwrap();
        let again = copy_shots(&lib, "d", &list, &root, |_| Ok(b"jpg".to_vec())).unwrap();
        assert_eq!(again.copied, 1);
        assert!(!file.exists() && dir.join("2024-11-03 12-35-00 Deck 1.jpg").exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(root);
        for (key, name, tool) in [
            ("vita:PCSE01274", "Persona 3: Dancing in Moonlight", false),
            ("name:moonlight", "Moonlight", true),
            ("name:x", "NVIDIA GeForce NOW", true),
            ("name:x", "Monster Hunter 3 Ultimate (Proton)", false),
            ("name:cemu", "Cemu", true),
            ("rom:wiiu/x", "Cemu", false),
            ("steam:228980", "Steamworks Common Redistributables", true),
        ] {
            assert_eq!(is_tool(key, name), tool, "{name}");
        }
    }

    #[test]
    fn only_home_network_addresses() {
        // Names count by what they resolve to; unknown names don't pass.
        for ok in ["192.168.0.20", "10.0.0.5", "localhost", "127.0.0.1", "fe80::1"] {
            assert!(local(ok, PORT), "{ok}");
        }
        for bad in ["8.8.8.8", "example.com", "deck.example.com", "no-such-host-gamut-test"] {
            assert!(!local(bad, PORT), "{bad}");
        }
        assert_eq!(with_port("192.168.0.20"), "192.168.0.20:47615");
        assert_eq!(with_port("steamdeck.local:1234"), "steamdeck.local:1234");
    }

    fn temp() -> Library {
        // A counter: parallel tests can read the same clock tick.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("gamut-deck-{}-{n}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        Library::open(&dir.join("t.db")).unwrap()
    }

    fn steam(lib: &mut Library, minutes: i64) -> i64 {
        let e = crate::db::SteamEntry { appid: 1668510, name: "Trails from Zero".into(), installed: true, install_dir: None, size: None, playtime_min: Some(minutes), last_played: 0 };
        // The first scan adds the game, the second sets its baseline.
        lib.sync_steam(&[e.clone()]).unwrap();
        lib.sync_steam(&[e]).unwrap();
        lib.all().unwrap().into_iter().find(|g| g.source == Source::Steam).unwrap().id
    }

    fn sess(id: &str, app: u64, shortcut: bool, name: &str, exe: &str, start: i64, mins: i64) -> Session {
        Session { seq: 0, id: id.into(), app_id: app, name: name.into(), shortcut, exe: exe.into(), launch: String::new(), start, end: start + mins * 60 }
    }

    fn kinds(lib: &Library, game: i64) -> Vec<(i64, i64)> {
        lib.game_sessions(game).unwrap().into_iter().map(|(_, m, k)| (m, k)).rev().collect()
    }

    #[test]
    fn same_names_on_other_systems_stay_apart() {
        let lib = temp();
        let rom = |sys: &str, f: &str| format!("\"/home/deck/Emulation/roms/{sys}/{f}\"");
        let list = [sess("t1", 3000000002, true, "Tetris", &rom("gb", "Tetris.gb"), 0, 30), sess("t2", 3000000003, true, "Tetris", &rom("nes", "Tetris.nes"), 5000, 30)];
        store(&lib, "d", &list, &HashMap::new()).unwrap();
        let p = approve(&lib, &[]).unwrap().pending;
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|p| p.also.is_empty()));
    }

    #[test]
    fn merging_a_custom_copy_into_steam_moves_deck_play() {
        let mut lib = temp();
        let st = steam(&mut lib, 100);
        let now = crate::now();
        lib.conn.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, 90, 1)", [st, now - 5400]).unwrap();
        let c = lib.add_custom(&Game::new_custom("Trails copy".into(), Some("C:/t.exe".into()))).unwrap();
        store(&lib, "d", &[sess("x", 3000000005, true, "Trails copy", "\"/run/media/deck/x/t.exe\"", now - 5400, 60)], &HashMap::new()).unwrap();
        link(&lib, "exe:/run/media/deck/x/t.exe", c).unwrap();
        assert_eq!(lib.get(c).unwrap().unwrap().playtime_min, 60);
        lib.move_launch(st, c).unwrap();
        // On the Steam game: Steam's rules (the scan's session gives up the Deck's 60), no copy of the minutes.
        assert_eq!(kinds(&lib, st), vec![(30, 1), (60, KIND)]);
        assert_eq!(lib.store_links(STORE).unwrap().get("exe:/run/media/deck/x/t.exe"), Some(&st));
        assert_eq!(lib.get(c).unwrap().unwrap().playtime_min, 0);
    }

    #[test]
    fn deck_play_replaces_the_steam_scans_rough_session() {
        let mut lib = temp();
        let g = steam(&mut lib, 100);
        let now = crate::now();
        lib.conn.execute("UPDATE steam_seen SET since = ?1", [now - 7200]).unwrap();
        // The scan saw 90 minutes of growth first; the Deck then reports 60 of them.
        lib.conn.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, 90, 1)", [g, now - 5400]).unwrap();
        store(&lib, "d", &[sess("a", 1668510, false, "Trails", "", now - 5400, 60)], &HashMap::new()).unwrap();
        let games = lib.all().unwrap();
        let plan = resolve(&lib, &games).unwrap();
        assert_eq!((plan.auto.len(), plan.auto[0].minutes, plan.pending.len()), (1, 60, 0));
        assert_eq!(kinds(&lib, g), vec![(30, 1), (60, KIND)]);
        // Deck first: the next scan's growth it explains isn't logged again.
        store(&lib, "d", &[sess("b", 1668510, false, "Trails", "", now - 600, 20)], &HashMap::new()).unwrap();
        resolve(&lib, &games).unwrap();
        let e = crate::db::SteamEntry { appid: 1668510, name: "Trails from Zero".into(), installed: true, install_dir: None, size: None, playtime_min: Some(125), last_played: 0 };
        lib.sync_steam(&[e]).unwrap();
        let k = kinds(&lib, g);
        assert_eq!(k.iter().filter(|s| s.1 == 1).map(|s| s.0).sum::<i64>(), 30 + 5, "{k:?}");
        assert_eq!(lib.all().unwrap().iter().find(|x| x.id == g).unwrap().playtime_min, 125);
    }

    #[test]
    fn roms_link_custom_games_and_ignore_undoes() {
        let lib = temp();
        let mut fr = Game::new_custom("Pokemon FireRed Version".into(), Some("D:\\Emu\\retroarch.exe".into()));
        fr.args = Some("-L cores\\mgba_libretro.dll \"D:\\Roms\\GBA\\Pokemon FireRed.gba\"".into());
        fr.id = lib.add_custom(&fr).unwrap();
        let other = Game::new_custom("Fan Game".into(), Some("C:\\x\\f.exe".into()));
        lib.add_custom(&other).unwrap();
        let rom = "\"/home/deck/Emulation/tools/launchers/retroarch.sh\" -L /mgba_libretro.so \"/home/deck/Emulation/roms/gba/Pokemon FireRed.gba\"";
        let list = [
            sess("1", 4256997365, true, "Pokémon FireRed Version", rom, 1000, 30),
            sess("2", 4256997365, true, "Pokémon FireRed Version", rom, 9000, 45),
            sess("3", 3000000001, true, "Pokemon Insurgence", "\"/run/media/deck/SD Card/g/Pokemon Insurgence/Game.exe\"", 5000, 50),
        ];
        assert_eq!(store(&lib, "d", &list, &HashMap::new()).unwrap(), 3);
        assert_eq!(store(&lib, "d", &list, &HashMap::new()).unwrap(), 0);
        let games = lib.all().unwrap();
        let before = games.iter().find(|g| g.id == fr.id).unwrap().playtime_min;
        // Held until approved; the preview changes nothing.
        assert!(!approved(&lib).unwrap());
        let shown = preview(&lib, &games).unwrap();
        assert_eq!((shown.auto.len(), shown.auto[0].minutes, shown.pending.len(), shown.sessions), (1, 75, 1, 3));
        assert_eq!(lib.all().unwrap().into_iter().find(|g| g.id == fr.id).unwrap().playtime_min, before);
        assert!(lib.store_links(STORE).unwrap().is_empty());
        let pending = approve(&lib, &games).unwrap().pending;
        assert!(approved(&lib).unwrap());
        let after = lib.all().unwrap().into_iter().find(|g| g.id == fr.id).unwrap();
        assert_eq!(after.playtime_min, before + 75);
        assert_eq!(after.last_played, 9000 + 45 * 60);
        assert_eq!(pending.len(), 1);
        assert_eq!((pending[0].name.as_str(), pending[0].platform.as_deref(), pending[0].minutes), ("Pokemon Insurgence", Some(PC), 50));
        // A Deck-only game: no launch, the Deck as its store, its time.
        let id = add_new(&lib, &pending[0]).unwrap();
        let g = lib.all().unwrap().into_iter().find(|g| g.id == id).unwrap();
        assert_eq!((g.store.as_deref(), g.installed, g.playtime_min), (Some(STORE), false, 50));
        assert!(crate::health::check(&lib.all().unwrap(), &Default::default()).iter().all(|i| !i.ids.contains(&id)));
        ignore(&lib, &pending[0].key).unwrap();
        assert_eq!(lib.all().unwrap().into_iter().find(|g| g.id == id).unwrap().playtime_min, 0);
        let all = lib.all().unwrap();
        assert!(resolve(&lib, &all).unwrap().pending.is_empty());
    }
}
