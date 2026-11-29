//! Ubisoft Connect: owned games from its local cache, installed games from the registry. Docs: docs/stores.md.
use super::StoreGame;
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub fn scan() -> Result<Vec<StoreGame>> {
    // Without the cache nothing is known for sure: folders alone can be DLC, or use another id.
    let cache = read_cache()?;
    let installed = in_folders(&folders(), Some(&cache));
    let games: HashMap<String, StoreGame> = cache.owned().into_iter().chain(installed).map(|g| (g.id.clone(), g)).collect();
    let mut v: Vec<StoreGame> = games.into_values().collect();
    v.sort_by_key(|g| g.name.to_lowercase());
    Ok(v)
}

/// For polling linked games; works without the cache.
pub fn installed() -> Vec<StoreGame> {
    let folders = folders();
    if folders.is_empty() {
        return Vec::new();
    }
    in_folders(&folders, read_cache().ok().as_ref())
}

/// One product of the `configurations` file: a game, a DLC, a pack...
#[derive(Debug, Default, PartialEq)]
struct Product {
    id: u64,
    install_id: u64,
    name: Option<String>,
    /// Starts through Ubisoft Connect, and isn't a DLC or another store's copy.
    game: bool,
    addons: Vec<u64>,
}

struct Cache {
    products: Vec<Product>,
    owned: HashSet<u64>,
}

impl Cache {
    fn owned(&self) -> Vec<StoreGame> {
        let games = self.products.iter().filter(|p| p.game && self.owned.contains(&p.id));
        games.filter_map(|p| Some(StoreGame { id: p.id.to_string(), name: p.name.clone()?, ..Default::default() })).collect()
    }
}

fn read_cache() -> Result<Cache> {
    let dir = cache_dirs().into_iter().find(|d| d.join(r"configuration\configurations").is_file());
    let dir = dir.context("Ubisoft Connect has no saved games list on this PC; open it and sign in first")?;
    let products = products(&std::fs::read(dir.join(r"configuration\configurations"))?).context("reading Ubisoft Connect's games list")?;
    // One file per account, named by its id (so never logged): the last one used.
    let files = std::fs::read_dir(dir.join("ownership")).ok().into_iter().flatten().flatten();
    let newest = files
        .filter_map(|f| f.metadata().ok().filter(|m| m.is_file()).map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), f.path())))
        .max_by_key(|(t, _)| *t);
    let (_, file) = newest.context("Ubisoft Connect hasn't saved which games you own; open it and sign in first")?;
    let owned = owned_ids(&std::fs::read(file)?).context("reading which games you own on Ubisoft Connect")?;
    Ok(Cache { products, owned })
}

/// Ubisoft Connect's caches; older versions kept it in the program's folder, where a stale one can stay.
fn cache_dirs() -> Vec<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Ubisoft Game Launcher\cache"));
    local.into_iter().chain(client_dir().map(|d| d.join("cache"))).collect()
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
        let by_install = || products.iter().find(|p| p.game && p.install_id == *key && cache.is_some_and(|c| c.owned.contains(&p.id)));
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
    }
    Ok(out)
}

/// A signature (u32 length + bytes), then the body's u32 length and the body: field 1 = owned product (1 = id).
fn owned_ids(b: &[u8]) -> Result<HashSet<u64>> {
    let len = |at: usize| Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
    let start = len(0).and_then(|n| n.checked_add(8)).context("it's cut short")?;
    let body = b.get(start..).context("it's cut short")?;
    if len(start - 4) != Some(body.len()) {
        bail!("its format has changed");
    }
    let mut out = HashSet::new();
    for f in fields(body)? {
        if let (1, Value::Bytes(p)) = f {
            out.extend(fields(p)?.into_iter().filter_map(|f| if let (1, Value::Int(id)) = f { Some(id) } else { None }));
        }
    }
    Ok(out)
}

enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

/// A protobuf message's fields (fixed-size numbers are left out).
fn fields(mut b: &[u8]) -> Result<Vec<(u64, Value<'_>)>> {
    fn take<'a>(b: &mut &'a [u8], n: u64) -> Result<&'a [u8]> {
        let n = usize::try_from(n)?;
        if n > b.len() {
            bail!("it's cut short");
        }
        let (v, rest) = b.split_at(n);
        *b = rest;
        Ok(v)
    }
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
    let (mut name, mut texts) = (None, HashMap::new());
    let (mut start, mut other, mut addons) = (false, false, Vec::new());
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
            ["root", "is_ulc", ""] => other |= ["yes", "true"].iter().any(|y| text(value).eq_ignore_ascii_case(y)),
            ["root", "addons", "id"] => addons.extend(text(value).parse::<u64>()),
            ["localizations", "default", k] if !k.is_empty() => {
                texts.insert(k, text(value));
            }
            _ => {}
        }
    }
    // The name can be a key of the texts; without its text it's no name.
    let key = |n: &str| ["l1", "name", "gamename"].iter().any(|k| n.eq_ignore_ascii_case(k));
    let name = name.and_then(|n| texts.remove(n.as_str()).or((!key(&n)).then_some(n)));
    let name = name.map(|n| n.replace(['™', '®', '©'], "").trim().to_string()).filter(|n| !n.is_empty());
    Product { name, game: start && !other, addons, ..Default::default() }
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
    use crate::stores::Store;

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

    fn ownership(ids: &[u64]) -> Vec<u8> {
        let body = [ids.iter().flat_map(|id| bytes(1, &[num(1, *id), num(2, 9999)].concat())).collect(), num(2, 8888)].concat();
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
        ];
        let owned = owned_ids(&ownership(&[1000, 1001, 1002, 1003, 1004, 1006, 1007, 1008, 300])).unwrap();
        Cache { products: products(&file.concat()).unwrap(), owned }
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
        let own = ownership(&[1000]);
        for n in 0..own.len() {
            assert!(owned_ids(&own[..n]).is_err(), "{n}");
        }
        assert!(owned_ids(&[0xff; 40]).is_err());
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
        for g in scan().unwrap() {
            println!("{g:?}");
        }
    }
}
