//! Ubisoft Connect: owned games from its local cache, installed games from the registry. Docs: docs/stores.md.
use super::{Store, StoreGame};
use crate::dlc::{self, Dlc};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// `data`: Gamut's data folder.
pub fn scan(data: &Path) -> Result<Vec<StoreGame>> {
    // Without any list nothing is known for sure: folders alone can be DLC, or use another id.
    let last = saved(data);
    let live = read_cache();
    if let (Err(e), Some(_)) = (&live, &last) {
        log::warn!("Ubisoft Connect's files not read, using the last list: {e:#}");
    }
    let cache = newest(live, last.clone())?;
    if last.as_ref() != Some(&cache) {
        if let Err(e) = std::fs::write(file(data), serde_json::to_string(&cache)?) {
            log::warn!("Ubisoft Connect's list not saved: {e:#}");
        }
    }
    if let Err(e) = dlc::save(data, Store::Ubisoft, &cache.dlc()) {
        log::warn!("Ubisoft Connect DLC not saved: {e:#}");
    }
    let installed = in_folders(&folders(), Some(&cache));
    let games: HashMap<String, StoreGame> = cache.owned().into_iter().chain(installed).map(|g| (g.id.clone(), g)).collect();
    let mut v: Vec<StoreGame> = games.into_values().collect();
    v.sort_by_key(|g| g.name.to_lowercase());
    Ok(v)
}

/// For polling linked games; works without any list.
pub fn installed(data: &Path) -> Vec<StoreGame> {
    let folders = folders();
    if folders.is_empty() {
        return Vec::new();
    }
    in_folders(&folders, newest(read_cache(), saved(data)).ok().as_ref())
}

/// Whether Ubisoft Connect now encrypts its list (since about version 13393), so new purchases aren't seen.
pub fn encrypted() -> bool {
    local_cache().is_some_and(|d| d.join(r"configuration\configurations.vdat").is_file())
}

fn file(data: &Path) -> PathBuf {
    data.join("ubisoft-games.json")
}

fn saved(data: &Path) -> Option<Cache> {
    serde_json::from_slice(&std::fs::read(file(data)).ok()?).ok()
}

/// What Ubisoft Connect has now, unless it can't be read or is an older leftover.
fn newest(live: Result<Cache>, saved: Option<Cache>) -> Result<Cache> {
    match (live, saved) {
        (Ok(l), Some(s)) if l.date < s.date => Ok(s),
        (Err(_), Some(s)) => Ok(s),
        (live, _) => live,
    }
}

/// One product of the `configurations` file: a game, a DLC, a pack...
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Product {
    id: u64,
    install_id: u64,
    name: Option<String>,
    /// Starts through Ubisoft Connect, and isn't a DLC or another store's copy.
    game: bool,
    /// A reward or an internal part, not something to list.
    hidden: bool,
    image: Option<String>,
    #[serde(skip)]
    addons: Vec<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Owned {
    kind: u64,
    /// Products that belong to it, owned or not.
    parts: Vec<u64>,
}

/// Also saved as `<data>\ubisoft-games.json`, for when Ubisoft's files can't be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Cache {
    /// When Ubisoft Connect last changed it (unix seconds).
    date: u64,
    products: Vec<Product>,
    owned: HashMap<u64, Owned>,
}

impl Cache {
    fn owned(&self) -> Vec<StoreGame> {
        let games = self.products.iter().filter(|p| p.game && self.owned.contains_key(&p.id));
        games.filter_map(|p| Some(StoreGame { id: p.id.to_string(), name: p.name.clone()?, ..Default::default() })).collect()
    }

    /// Owned add-ons and season passes by game id.
    fn dlc(&self) -> dlc::ByGame {
        let by_id: HashMap<u64, &Product> = self.products.iter().map(|p| (p.id, p)).collect();
        let part = |id: &u64| {
            let p = by_id.get(id).filter(|p| !p.game && !p.hidden)?;
            let image = p.image.as_ref().map(|i| format!("https://static3.cdn.ubi.com/orbit/uplay_launcher_3_0/assets/{i}"));
            let bought = self.owned.get(id).is_some_and(|o| matches!(o.kind, ADD_ON | SEASON_PASS));
            bought.then_some(Dlc { id: id.to_string(), name: p.name.clone()?, image, url: None })
        };
        let games = self.products.iter().filter(|p| p.game).filter_map(|p| Some((p.id, self.owned.get(&p.id)?)));
        games.map(|(id, o)| (id.to_string(), o.parts.iter().filter_map(part).collect::<Vec<_>>())).filter(|(_, v)| !v.is_empty()).collect()
    }
}

// Product types, named in github.com/UplayDB/Protobufs (ownership.proto).
const ADD_ON: u64 = 1;
const SEASON_PASS: u64 = 7;

fn read_cache() -> Result<Cache> {
    let list = |d: &PathBuf| d.join(r"configuration\configurations");
    let local = local_cache().filter(|d| list(d).is_file());
    if local.is_none() && encrypted() {
        bail!("this version of Ubisoft Connect encrypts its games list, which Gamut can't read");
    }
    // Older versions kept it in the program's folder, where a stale one can stay.
    let dir = local.or_else(|| client_dir().map(|d| d.join("cache")).filter(|d| list(d).is_file()));
    let dir = dir.context("Ubisoft Connect has no saved games list on this PC; open it and sign in first")?;
    let changed = std::fs::metadata(list(&dir))?.modified()?;
    let products = products(&std::fs::read(list(&dir))?).context("reading Ubisoft Connect's games list")?;
    // One file per account, named by its id (so never logged): the last one used.
    let files = std::fs::read_dir(dir.join("ownership")).ok().into_iter().flatten().flatten();
    let newest = files
        .filter_map(|f| f.metadata().ok().filter(|m| m.is_file()).map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), f.path())))
        .max_by_key(|(t, _)| *t);
    let (used, file) = newest.context("Ubisoft Connect hasn't saved which games you own; open it and sign in first")?;
    let owned = owned(&std::fs::read(file)?).context("reading which games you own on Ubisoft Connect")?;
    let date = changed.max(used).duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Ok(Cache { date, products, owned })
}

fn local_cache() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Ubisoft Game Launcher\cache"))
}

#[cfg(windows)]
fn client_dir() -> Option<PathBuf> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY};
    let k = winreg::RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(r"SOFTWARE\ubisoft\Launcher", KEY_READ | KEY_WOW64_32KEY).ok()?;
    k.get_value::<String, _>("InstallDir").ok().map(PathBuf::from)
}

/// (id, folder) of what Ubisoft Connect installed, or is installing.
#[cfg(windows)]
fn folders() -> Vec<(u64, PathBuf)> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let open = |view| winreg::RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(r"SOFTWARE\ubisoft\Launcher\Installs", KEY_READ | view).ok();
    let Some(root) = open(KEY_WOW64_32KEY).or_else(|| open(KEY_WOW64_64KEY)) else { return Vec::new() };
    let dir = |id: &str| root.open_subkey(id).ok()?.get_value::<String, _>("InstallDir").ok();
    root.enum_keys().flatten().filter_map(|k| Some((k.parse().ok()?, plain_dir(&dir(&k)?)?))).collect()
}

#[cfg(not(windows))]
fn client_dir() -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
fn folders() -> Vec<(u64, PathBuf)> {
    Vec::new()
}

/// The registry has `D:/Games/X/`.
fn plain_dir(dir: &str) -> Option<PathBuf> {
    let d = dir.trim().replace('/', "\\");
    let d = d.trim_end_matches('\\');
    (!d.is_empty()).then(|| PathBuf::from(d))
}

/// The finished installs among `folders`. Without a cache, every folder counts, named after it.
fn in_folders(folders: &[(u64, PathBuf)], cache: Option<&Cache>) -> Vec<StoreGame> {
    let products = cache.map(|c| c.products.as_slice()).unwrap_or_default();
    let mut out: Vec<StoreGame> = Vec::new();
    for (key, dir) in folders {
        // Steam's copies are registered here too.
        let steam = dir.components().any(|c| c.as_os_str().eq_ignore_ascii_case("steamapps"));
        if steam || !ready(dir) {
            continue;
        }
        let by_install = || products.iter().find(|p| p.game && p.install_id == *key && cache.is_some_and(|c| c.owned.contains_key(&p.id)));
        let direct = products.iter().find(|p| p.id == *key);
        let product = direct.filter(|p| p.game).or_else(by_install).or(direct);
        if product.is_some_and(|p| !p.game) {
            continue;
        }
        let id = product.map_or(*key, |p| p.id).to_string();
        let folder = || dir.file_name().map(|n| n.to_string_lossy().into_owned());
        let Some(name) = product.and_then(|p| p.name.clone()).or_else(folder) else { continue };
        if out.iter().all(|g| g.id != id) {
            let (exe, dir) = (format!("uplay://launch/{id}/0"), dir.display().to_string());
            out.push(StoreGame { id, name, installed: true, install_dir: Some(dir), exe: Some(exe), ..Default::default() });
        }
    }
    out
}

/// `uplay_install.state` starts with 0x0A once a game is installed (as GOG's Ubisoft plugin checks); old games may have none.
fn ready(dir: &Path) -> bool {
    match std::fs::read(dir.join("uplay_install.state")) {
        Ok(b) => b.first() == Some(&0x0A),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound && dir.is_dir(),
    }
}

/// Protobuf: field 1 = product (1 = id, 2 = install id, 3 = YAML).
fn products(b: &[u8]) -> Result<Vec<Product>> {
    let mut out = Vec::new();
    for f in fields(b)? {
        let (1, Value::Bytes(p)) = f else { continue };
        let (mut id, mut install_id, mut yaml) = (0, 0, &[][..]);
        for f in fields(p)? {
            match f {
                (1, Value::Int(n)) => id = n,
                (2, Value::Int(n)) => install_id = n,
                (3, Value::Bytes(y)) => yaml = y,
                _ => {}
            }
        }
        if id != 0 && !yaml.is_empty() {
            out.push(Product { id, install_id, ..product(&String::from_utf8_lossy(yaml)) });
        }
    }
    if out.is_empty() {
        bail!("it's empty or has changed");
    }
    let addons: HashSet<u64> = out.iter().flat_map(|p| p.addons.iter().copied().filter(|a| *a != p.id)).collect();
    for p in &mut out {
        p.game &= !addons.contains(&p.id);
        // Not saved, so a saved list equals the one read.
        p.addons.clear();
    }
    Ok(out)
}

/// A signature (u32 length + bytes), then the body's u32 length and the body: field 1 = owned product
/// (1 = id, 6 = type, 8 = its parts).
fn owned(b: &[u8]) -> Result<HashMap<u64, Owned>> {
    let len = |at: usize| Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
    let start = len(0).and_then(|n| n.checked_add(8)).context("it's cut short")?;
    let body = b.get(start..).context("it's cut short")?;
    if len(start - 4) != Some(body.len()) {
        bail!("its format has changed");
    }
    let mut out = HashMap::new();
    for f in fields(body)? {
        let (1, Value::Bytes(p)) = f else { continue };
        let (mut id, mut o) = (0, Owned::default());
        for f in fields(p)? {
            match f {
                (1, Value::Int(n)) => id = n,
                (6, Value::Int(n)) => o.kind = n,
                (8, Value::Int(n)) => o.parts.push(n),
                // Packed.
                (8, Value::Bytes(mut b)) => {
                    while !b.is_empty() {
                        o.parts.push(int(&mut b)?);
                    }
                }
                _ => {}
            }
        }
        if id != 0 {
            out.insert(id, o);
        }
    }
    Ok(out)
}

pub(super) enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

fn take<'a>(b: &mut &'a [u8], n: u64) -> Result<&'a [u8]> {
    let n = usize::try_from(n)?;
    if n > b.len() {
        bail!("it's cut short");
    }
    let (v, rest) = b.split_at(n);
    *b = rest;
    Ok(v)
}

/// A protobuf varint.
fn int(b: &mut &[u8]) -> Result<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let c = take(b, 1)?[0];
        n |= u64::from(c & 0x7f) << shift;
        if c < 0x80 {
            return Ok(n);
        }
    }
    bail!("bad number")
}

/// A protobuf message's fields (fixed-size numbers are left out).
pub(super) fn fields(mut b: &[u8]) -> Result<Vec<(u64, Value<'_>)>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = int(&mut b)?;
        match tag & 7 {
            0 => out.push((tag >> 3, Value::Int(int(&mut b)?))),
            1 => drop(take(&mut b, 8)?),
            2 => {
                let n = int(&mut b)?;
                out.push((tag >> 3, Value::Bytes(take(&mut b, n)?)));
            }
            5 => drop(take(&mut b, 4)?),
            t => bail!("unknown field type {t}"),
        }
    }
    Ok(out)
}

/// Reads only the needed keys (Playnite's rules), by indentation.
fn product(yaml: &str) -> Product {
    let (mut name, mut thumb, mut texts) = (None, None, HashMap::new());
    let (mut start, mut other, mut hidden, mut addons) = (false, false, false, Vec::new());
    let is = |v: &str, words: [&str; 2]| words.iter().any(|w| text(v).eq_ignore_ascii_case(w));
    let mut path: Vec<(usize, &str)> = Vec::new();
    for line in yaml.lines() {
        let mut t = line.trim_start();
        // A list item's keys are deeper than its dash, so a list can sit right under its key.
        while let Some(rest) = t.strip_prefix("- ") {
            let dash = line.len() - t.len();
            while path.last().is_some_and(|(i, _)| *i > dash) {
                path.pop();
            }
            t = rest.trim_start();
        }
        let (Some((key, value)), false) = (t.split_once(':'), t.starts_with('#')) else { continue };
        if !value.is_empty() && !value.starts_with(char::is_whitespace) {
            continue;
        }
        let indent = line.len() - t.len();
        while path.last().is_some_and(|(i, _)| *i >= indent) {
            path.pop();
        }
        path.push((indent, key.trim_end()));
        let mut keys = [""; 3];
        if path.len() > keys.len() {
            continue;
        }
        keys.iter_mut().zip(&path).for_each(|(k, p)| *k = p.1);
        match keys {
            ["root", "name", ""] => name = Some(text(value)),
            ["root", "start_game", ""] => start = true,
            ["root", "third_party_platform", ""] => other = true,
            ["root", "is_ulc", ""] if is(value, ["yes", "true"]) => (other, hidden) = (true, true),
            ["root", "is_visible", ""] => hidden |= is(value, ["no", "false"]),
            ["root", "thumb_image", ""] => thumb = Some(text(value)),
            ["root", "addons", "id"] => addons.extend(text(value).parse::<u64>()),
            ["localizations", "default", k] if !k.is_empty() => {
                texts.insert(k, text(value));
            }
            _ => {}
        }
    }
    // Names and images can be keys of the texts ("l1", "GAMENAME", "RELATED_GAMENAME_1"); without its text it's no name.
    let key = |n: &str| {
        let slot = n.strip_prefix('l').is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
        let caps = n.contains('_') && n.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        slot || caps || ["name", "gamename"].iter().any(|k| n.eq_ignore_ascii_case(k))
    };
    let image = thumb.map(|t| texts.get(t.as_str()).cloned().unwrap_or(t));
    let image = image.filter(|i| i.contains('.') && i.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)));
    let name = name.and_then(|n| texts.remove(n.as_str()).or((!key(&n)).then_some(n)));
    let name = name.map(|n| n.replace(['™', '®', '©'], "").trim().to_string()).filter(|n| !n.is_empty());
    Product { name, game: start && !other, hidden, image, addons, ..Default::default() }
}

/// A one-line YAML value.
fn text(v: &str) -> String {
    let v = v.trim();
    if v.starts_with('"') {
        return serde_json::from_str(v).unwrap_or_else(|_| v.trim_matches('"').into());
    }
    match v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        Some(v) => v.replace("''", "'"),
        None => v.split(" #").next().unwrap_or("").trim_end().into(),
    }
}

/// Whether a lowercase launch (a Playnite import, a Ubisoft shortcut) is this game's link.
pub fn launches(id: &str, launch: &str) -> bool {
    ["launch", "install"].iter().any(|verb| {
        let link = format!("uplay://{verb}/{id}");
        launch.match_indices(&link).any(|(i, m)| !launch[i + m.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
    })
}

/// Opens Ubisoft Connect's install window (the link Playnite uses).
pub fn install_link(id: &str) -> String {
    format!("uplay://install/{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(mut n: u64) -> Vec<u8> {
        let mut v = Vec::new();
        while n > 0x7f {
            v.push(n as u8 | 0x80);
            n >>= 7;
        }
        v.push(n as u8);
        v
    }

    fn num(field: u64, n: u64) -> Vec<u8> {
        [int(field << 3), int(n)].concat()
    }

    fn bytes(field: u64, b: &[u8]) -> Vec<u8> {
        [int(field << 3 | 2), int(b.len() as u64), b.to_vec()].concat()
    }

    fn entry(id: u64, install_id: u64, yaml: &str) -> Vec<u8> {
        bytes(1, &[num(1, id), num(2, install_id), bytes(3, yaml.as_bytes())].concat())
    }

    /// (id, type, parts)
    fn ownership(products: &[(u64, u64, &[u64])]) -> Vec<u8> {
        let one = |(id, kind, parts): &(u64, u64, &[u64])| {
            let parts: Vec<u8> = parts.iter().flat_map(|p| num(8, *p)).collect();
            bytes(1, &[num(1, *id), num(2, 9999), num(6, *kind), parts].concat())
        };
        let body = [products.iter().flat_map(one).collect(), num(2, 8888)].concat();
        [&4u32.to_le_bytes()[..], b"sign", &(body.len() as u32).to_le_bytes(), &body].concat()
    }

    const GAME: &str = "version: 2.0\r\nroot:\r\n  name: l1\r\n  start_game:\r\n    online:\r\n      name: no\r\n  addons:\r\n    - id: 300\r\n\
                        localizations:\r\n  default:\r\n    l1: Some Game®\r\n  fr-FR:\r\n    l1: Un jeu\r\n";

    fn cache() -> Cache {
        let plain = |name: &str, more: &str| format!("root:\n  name: {name}\n  start_game:\n    online:\n{more}");
        let file = [
            entry(1000, 0, GAME),
            entry(1001, 1001, &plain("\"Third Party\"", "  third_party_platform:\n    name: Steam\n")),
            entry(1002, 1002, &plain("'It''s a Reward'", "  is_ulc: yes\n")),
            entry(1003, 1003, &plain("'It''s: a Game™' ", "  is_ulc: no\n")),
            entry(1004, 1004, "root:\n  name: A DLC\n"),
            entry(1005, 1005, &plain("Not Owned", "")),
            entry(1006, 1006, &plain("GAMENAME", "localizations:\n  fr-FR:\n    GAMENAME: Un jeu\n")),
            entry(1007, 77, &plain("\"Other \\\"Id\\\"\" ", "")),
            entry(300, 300, &plain("Add-on", "")),
            entry(1008, 1008, ""),
            entry(2000, 0, "root:\n  name: l1\n  thumb_image: l2\n  is_visible: yes\nlocalizations:\n  default:\n    l1: Story®\n    l2: ab12.jpg\n"),
            entry(2001, 0, "root:\n  name: Pass\n  thumb_image: ../x.jpg\n"),
            entry(2002, 0, "root:\n  name: Reward\n  is_ulc: yes\n"),
            entry(2003, 0, "root:\n  name: Part\n  is_visible: no\n"),
            entry(2004, 0, "root:\n  name: Not owned\n"),
            entry(2005, 0, "root:\n  name: RELATED_NAME_5\n"),
            entry(2006, 0, "root:\n  name: Coins\n"),
        ];
        let mut own: Vec<(u64, u64, &[u64])> = vec![(1000, 0, &[2000, 2001, 2002, 2003, 2004, 2005, 2006, 1003])];
        own.extend([1001, 1002, 1003, 1004, 1006, 1007, 1008].map(|id| (id, 0, &[][..])));
        own.extend([(300, 1), (2000, 1), (2001, 7), (2002, 1), (2003, 1), (2005, 1), (2006, 8)].map(|(id, kind)| (id, kind, &[][..])));
        Cache { date: 5, products: products(&file.concat()).unwrap(), owned: owned(&ownership(&own)).unwrap() }
    }

    #[test]
    fn owned_dlc_only() {
        let m = cache().dlc();
        let got: Vec<_> = m["1000"].iter().map(|d| (d.id.as_str(), d.name.as_str(), d.image.as_deref().and_then(|i| i.rsplit('/').next()))).collect();
        assert_eq!(got, [("2000", "Story", Some("ab12.jpg")), ("2001", "Pass", None)]);
        assert_eq!(m.len(), 1);
        // The parts can also come packed.
        let own = [num(1, 7), bytes(8, &[int(5), int(300)].concat())].concat();
        let body = bytes(1, &own);
        let file = [&0u32.to_le_bytes()[..], &(body.len() as u32).to_le_bytes(), &body].concat();
        assert_eq!(owned(&file).unwrap()[&7].parts, [5, 300]);
    }

    #[test]
    fn keeps_the_last_good_list() {
        let dir = std::env::temp_dir().join(format!("gamut-ubisoft-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(saved(&dir).is_none());
        let c = cache();
        std::fs::write(file(&dir), serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(saved(&dir), Some(c.clone()));
        std::fs::write(file(&dir), "{").unwrap();
        assert!(saved(&dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();

        let at = |date| Cache { date, ..c.clone() };
        let pick = |live: Result<Cache>, saved| newest(live, saved).map(|c| c.date).ok();
        assert_eq!(pick(Ok(at(9)), Some(at(5))), Some(9));
        assert_eq!(pick(Ok(at(3)), Some(at(5))), Some(5));
        assert_eq!(pick(Ok(at(3)), None), Some(3));
        assert_eq!(pick(Err(anyhow::anyhow!("x")), Some(at(5))), Some(5));
        assert_eq!(pick(Err(anyhow::anyhow!("x")), None), None);
    }

    #[test]
    fn owned_games_only() {
        let mut v: Vec<(String, String)> = cache().owned().into_iter().map(|g| (g.id, g.name)).collect();
        v.sort();
        let want = [("1000", "Some Game"), ("1003", "It's: a Game"), ("1007", "Other \"Id\"")];
        assert_eq!(v, want.map(|(a, b)| (a.to_string(), b.to_string())));
    }

    #[test]
    fn lists_under_their_key_and_comments() {
        let p = product("root:\n  # name: no\n  addons:\n  - id: 5\n    x: 1\n  -   id: 6\n  name: Plain # comment\n  start_game:\n");
        assert_eq!((p.addons, p.name.as_deref(), p.game), (vec![5, 6], Some("Plain"), true));
    }

    #[test]
    fn broken_files_are_errors() {
        let own = ownership(&[(1000, 0, &[5])]);
        for n in 0..own.len() {
            assert!(owned(&own[..n]).is_err(), "{n}");
        }
        assert!(owned(&[0xff; 40]).is_err());
        let file = entry(1000, 0, GAME);
        for n in 0..file.len() {
            assert!(products(&file[..n]).is_err(), "{n}");
        }
        assert!(fields(&[0xff; 12]).is_err());
    }

    #[test]
    fn installed_folders() {
        let root = std::env::temp_dir().join(format!("gamut-ubisoft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = |name: &str, state: Option<&[u8]>| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            state.iter().for_each(|s| std::fs::write(d.join("uplay_install.state"), s).unwrap());
            d
        };
        let folders = [
            (1000, dir("Game", Some(&[0x0A, 1]))),
            (1003, dir("Downloading", Some(&[0x08, 1]))),
            (1005, dir("Old", None)),
            (77, dir("By install id", None)),
            (1001, dir("Third party", None)),
            (300, dir("Add-on", None)),
            (4242, dir("Unknown", None)),
            (4243, dir(r"steamapps\common\Copy", None)),
            (4244, root.join("gone")),
        ];
        let names = |c: Option<&Cache>| in_folders(&folders, c).into_iter().map(|g| (g.id, g.name)).collect::<Vec<_>>();
        let want = [("1000", "Some Game"), ("1005", "Not Owned"), ("1007", "Other \"Id\""), ("4242", "Unknown")];
        assert_eq!(names(Some(&cache())), want.map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(names(None).len(), 6);
        let g = &in_folders(&folders, None)[0];
        assert_eq!((g.installed, g.exe.as_deref(), g.install_dir.as_deref()), (true, Some("uplay://launch/1000/0"), folders[0].1.to_str()));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(plain_dir("D:/Games/X/"), Some(PathBuf::from(r"D:\Games\X")));
        assert_eq!(plain_dir(" "), None);
    }

    #[test]
    fn links() {
        let is = |id: &str, l: &str| Store::Ubisoft.launches(id, l);
        assert!(is("54", "uplay://launch/54/0 ") && is("54", "Uplay://Launch/54") && is("54", "uplay://install/54 "));
        assert!(!is("5", "uplay://launch/54/0") && !is("54", "uplay://launch/541/0") && !is("0", "uplay://launch/54/0"));
    }

    /// Prints what this PC's Ubisoft Connect has: `cargo test -p gamut-core -- --ignored ubisoft_local --nocapture`
    #[test]
    #[ignore]
    fn ubisoft_local() {
        // Nothing is saved.
        let c = read_cache().unwrap();
        println!("{:#?}\n{:#?}", c.owned(), c.dlc());
    }
}
