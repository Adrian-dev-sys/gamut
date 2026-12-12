//! Battle.net: owned games from the account page (read once in the sign-in window; the sign-in isn't kept),
//! installed ones from the launcher's `product.db`. Docs: docs/stores.md.
use super::ubisoft::{fields, Value as Field};
use super::StoreGame;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Sends to Blizzard's sign-in page, then back to the account page.
pub const LOGIN_URL: &str = "https://account.battle.net/oauth2/authorization/account-settings";
/// Run on the account page: "<status> <answer>", or "" on other pages.
pub const READ_GAMES: &str = "(() => { try {
    if (location.origin !== 'https://account.battle.net') return '';
    const x = new XMLHttpRequest();
    x.open('GET', '/api/games-and-subs', false);
    x.setRequestHeader('Accept', 'application/json');
    x.send();
    return x.status + ' ' + x.responseText;
} catch (e) { return '0 '; } })()";

struct Known {
    /// Playnite's id, also what the launcher starts.
    id: &'static str,
    /// The launcher's names for the product: the uid (also opens its page), and the product code.
    uid: &'static str,
    code: &'static str,
    name: &'static str,
}

const fn k(id: &'static str, uid: &'static str, code: &'static str, name: &'static str) -> Known {
    Known { id, uid, code, name }
}

/// From Playnite's and Lutris' lists. Other games work too, but aren't found when installed.
const KNOWN: [Known; 31] = [
    k("WoW", "wow", "wow", "World of Warcraft"),
    k("D3", "diablo3", "d3", "Diablo III"),
    k("S2", "s2", "s2", "StarCraft II"),
    k("S1", "s1", "s1", "StarCraft"),
    k("WTCG", "hs_beta", "hsb", "Hearthstone"),
    k("Hero", "heroes", "hero", "Heroes of the Storm"),
    k("Pro", "prometheus", "pro", "Overwatch 2"),
    k("VIPR", "viper", "viper", "Call of Duty: Black Ops 4"),
    k("ODIN", "odin", "odin", "Call of Duty: Modern Warfare"),
    k("W3", "w3", "w3", "Warcraft III: Reforged"),
    k("LAZR", "lazarus", "lazarus", "Call of Duty: Modern Warfare 2 Campaign Remastered"),
    k("ZEUS", "zeus", "zeus", "Call of Duty: Black Ops Cold War"),
    k("WLBY", "wlby", "wlby", "Crash Bandicoot 4: It's About Time"),
    k("OSI", "osi", "osi", "Diablo II: Resurrected"),
    k("RTRO", "rtro", "rtro", "Blizzard Arcade Collection"),
    k("FORE", "fore", "fore", "Call of Duty: Vanguard"),
    k("ANBS", "anbs", "anbs", "Diablo Immortal"),
    k("AUKS", "auks", "auks", "Call of Duty: Modern Warfare II"),
    k("PNTA", "pinta", "pinta", "Call of Duty: Modern Warfare III"),
    k("Fen", "fenris", "fenris", "Diablo IV"),
    k("D1", "d1", "d1", "Diablo"),
    k("W1", "w1", "w1", "Warcraft: Orcs & Humans"),
    k("W2", "w2", "w2bn", "Warcraft II: Battle.net Edition"),
    k("W1R", "w1r", "w1r", "Warcraft: Remastered"),
    k("W2R", "w2r", "w2r", "Warcraft II: Remastered"),
    k("GRY", "gryphon", "gryphon", "Warcraft Rumble"),
    k("ARIS", "aris", "aris", "Doom: The Dark Ages"),
    k("SCOR", "scorpio", "scorpio", "Sea of Thieves"),
    k("ARK", "arkansas", "arkansas", "The Outer Worlds 2"),
    k("LBRA", "libra", "libra", "Tony Hawk's Pro Skater 3 + 4"),
    k("AQUA", "aqua", "aqua", "Avowed"),
];

fn known(id: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.id.eq_ignore_ascii_case(id))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Owned {
    id: String,
    name: String,
}

/// The last list read, and when (unix seconds).
#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    read: i64,
    games: Vec<Owned>,
}

fn games_file(data: &Path) -> PathBuf {
    data.join("battlenet-games.json")
}

fn saved(data: &Path) -> Option<Saved> {
    serde_json::from_str(&std::fs::read_to_string(games_file(data)).ok()?).ok()
}

/// When the owned games were last read.
pub fn last_read(data: &Path) -> Option<i64> {
    saved(data).map(|s| s.read)
}

/// Forgets the owned games; those in the library stay.
pub fn forget(data: &Path) {
    let _ = std::fs::remove_file(games_file(data));
}

/// Whether a page is on the account site, where the games can be read. `Some(true)` = the sign-in ends here.
pub fn account_page(url: &str) -> Option<bool> {
    let rest = url.strip_prefix("https://account.battle.net")?;
    let rest = rest.strip_prefix(":443").unwrap_or(rest);
    let path = rest.split(['?', '#']).next().unwrap_or("");
    (path.is_empty() || path.starts_with('/')).then(|| matches!(path.trim_end_matches('/'), "" | "/overview"))
}

/// What `READ_GAMES` gave (as JSON text): only each game's id number, name and status are kept.
pub fn pick_games(result: &str) -> Result<String, String> {
    let text = serde_json::from_str::<String>(result).unwrap_or_default();
    let (status, body) = text.split_once(' ').unwrap_or(("0", ""));
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let list = v["gameAccounts"].as_array().filter(|_| status == "200");
    let list = list.ok_or_else(|| format!("Blizzard's page didn't give the games list (HTTP {status})"))?;
    let keep = |g: &Value| json!({ "titleId": g["titleId"], "localizedGameName": g["localizedGameName"], "gameAccountStatus": g["gameAccountStatus"] });
    Ok(Value::from(list.iter().map(keep).collect::<Vec<_>>()).to_string())
}

/// Saves the games the sign-in window read. Returns how many there are.
pub fn save(data: &Path, list: &str) -> Result<usize> {
    let games = parse_owned(&serde_json::from_str(list)?)?;
    let n = games.len();
    // Swapped in whole: a crash mid-write never loses the list.
    let (file, text) = (games_file(data), serde_json::to_string(&Saved { read: crate::now(), games })?);
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &file)).context("saving the games list")?;
    Ok(n)
}

/// A title id is its code's letters as a number (17459 = "D3"); three old games have another id.
fn product_id(title: u64) -> Option<String> {
    let bytes = u32::try_from(title).ok()?.to_be_bytes();
    let code: String = bytes.iter().skip_while(|b| **b == 0).map(|b| char::from(*b)).collect();
    let code = match code.as_str() {
        "DRTL" => "D1".into(),
        "WAR1" => "W1".into(),
        "W2BN" => "W2".into(),
        _ => code,
    };
    is_code(&code).then_some(code)
}

/// Product ids end up in a command line, so only plain ones count.
fn is_code(s: &str) -> bool {
    (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn parse_owned(v: &Value) -> Result<Vec<Owned>> {
    let (mut games, mut left_out, mut status) = (Vec::<Owned>::new(), 0, BTreeMap::<&str, usize>::new());
    for g in v.as_array().context("no games list")? {
        *status.entry(g["gameAccountStatus"].as_str().unwrap_or("?")).or_default() += 1;
        let id = g["titleId"].as_u64().and_then(product_id);
        let name = g["localizedGameName"].as_str().map(|n| n.replace(['™', '®', '©'], "").replace('\u{a0}', " ").trim().to_string());
        let name = id.as_deref().and_then(known).map(|k| k.name.to_string()).or(name).filter(|n| !n.is_empty());
        let (Some(id), Some(name)) = (id, name) else {
            left_out += 1;
            continue;
        };
        // Several WoW accounts, for one, are the same game.
        if games.iter().all(|x| !x.id.eq_ignore_ascii_case(&id)) {
            games.push(Owned { id, name });
        }
    }
    let new: Vec<&str> = games.iter().filter(|g| known(&g.id).is_none()).map(|g| g.id.as_str()).collect();
    log::info!("Battle.net account: {} games (statuses {status:?}, not in Gamut's list {new:?}), {left_out} left out without id or name", games.len());
    Ok(games)
}

/// Owned games of the last list, and installed ones.
pub fn scan(data: &Path) -> Result<Vec<StoreGame>> {
    Ok(merge(saved(data).unwrap_or_default().games, read_installed()?))
}

pub fn installed(_data: &Path) -> Vec<StoreGame> {
    let found = read_installed().unwrap_or_else(|e| {
        log::warn!("Battle.net's installed games not read: {e:#}");
        Vec::new()
    });
    merge(Vec::new(), found)
}

fn merge(owned: Vec<Owned>, installed: Vec<(&'static Known, PathBuf)>) -> Vec<StoreGame> {
    let mut out: Vec<StoreGame> = owned.into_iter().map(|o| StoreGame { open: Some(link(&o.id)), id: o.id, name: o.name, ..Default::default() }).collect();
    for (k, dir) in installed {
        let game = StoreGame {
            id: k.id.into(),
            name: k.name.into(),
            installed: true,
            install_dir: Some(dir.display().to_string()),
            exe: Some(link(k.id)),
            open: Some(link(k.id)),
            ..Default::default()
        };
        match out.iter_mut().find(|g| g.id.eq_ignore_ascii_case(k.id)) {
            Some(g) => *g = game,
            None => out.push(game),
        }
    }
    out.sort_by_key(|g| g.name.to_lowercase());
    out
}

/// No file means no launcher, so nothing is installed; one that can't be read is an error.
fn read_installed() -> Result<Vec<(&'static Known, PathBuf)>> {
    let base = std::env::var_os("ProgramData").map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
    let file = base.join(r"Battle.net\Agent\product.db");
    match std::fs::read(&file) {
        Ok(b) => {
            let mut found = parse_products(&b).context("reading Battle.net's product.db")?;
            found.retain(|(_, dir)| dir.is_dir());
            Ok(found)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).context("opening Battle.net's product.db"),
    }
}

/// Installed (or already playable) games: product (1) → uid (1), code (2), settings (3) → folder (1),
/// state (4) → base state (1) → installed (1), playable (2). Test versions have other codes.
fn parse_products(db: &[u8]) -> Result<Vec<(&'static Known, PathBuf)>> {
    let mut out: Vec<(&Known, PathBuf)> = Vec::new();
    for product in subs(db, 1)? {
        let text = |n| anyhow::Ok(subs(product, n)?.first().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default());
        let (uid, code) = (text(1)?, text(2)?);
        let Some(k) = KNOWN.iter().find(|k| k.uid.eq_ignore_ascii_case(&uid) || k.code.eq_ignore_ascii_case(&code)) else { continue };
        let mut ready = false;
        for state in subs(product, 4)? {
            for base in subs(state, 1)? {
                ready |= fields(base)?.iter().any(|f| matches!(f, (1 | 2, Field::Int(n)) if *n != 0));
            }
        }
        let mut dir = String::new();
        for settings in subs(product, 3)? {
            dir = subs(settings, 1)?.first().map(|b| String::from_utf8_lossy(b).replace('/', "\\")).unwrap_or_default();
        }
        let dir = dir.trim_end_matches('\\');
        if ready && !dir.is_empty() && out.iter().all(|(x, _)| x.id != k.id) {
            out.push((k, dir.into()));
        }
    }
    Ok(out)
}

/// A message's sub-messages (or texts) with this field number.
fn subs(b: &[u8], n: u64) -> Result<Vec<&[u8]>> {
    let pick = |f| match f {
        (i, Field::Bytes(b)) if i == n => Some(b),
        _ => None,
    };
    Ok(fields(b)?.into_iter().filter_map(pick).collect())
}

/// What rows start with. Gamut turns it into the launcher's own commands (`start`).
pub fn link(id: &str) -> String {
    format!("battlenet://{id}")
}

/// The product id of such a link.
pub fn link_id(link: &str) -> Option<&str> {
    let (scheme, id) = link.trim().split_once("://")?;
    let id = id.trim_end_matches('/');
    (scheme.eq_ignore_ascii_case("battlenet") && is_code(id)).then_some(id)
}

pub fn launches(id: &str, launch: &str) -> bool {
    let id = id.to_lowercase();
    link_id(launch).is_some_and(|l| l.eq_ignore_ascii_case(&id)) || launch.to_lowercase().contains(&format!("--exec=\"launch {id}\""))
}

/// Starts an installed game, or opens its page in the launcher to install it (as Playnite does both).
/// Never waits: the launcher ignores a start until it's ready, so that happens in the background.
pub fn start(id: &str, installed: bool) -> Result<()> {
    if !is_code(id) {
        bail!("not a Battle.net game: {id}");
    }
    let exe = client().context("Battle.net needs to be installed")?;
    if !installed {
        let page = known(id).map(|k| format!("--game={}", k.uid));
        run(&exe, page.as_deref())?;
        return Ok(());
    }
    let launch = format!("--exec=\"launch {id}\"");
    if processes(&exe) > 0 {
        return run(&exe, Some(&launch));
    }
    run(&exe, None)?;
    std::thread::spawn(move || {
        let since = Instant::now();
        while processes(&exe) < 5 && since.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_secs(1));
        }
        std::thread::sleep(Duration::from_secs(5));
        if let Err(e) = run(&exe, Some(&launch)) {
            log::warn!("Battle.net game not started: {e:#}");
        }
    });
    Ok(())
}

fn run(exe: &Path, arg: Option<&str>) -> Result<()> {
    let mut cmd = Command::new(exe);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    if let Some(a) = arg {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(a);
    }
    #[cfg(not(windows))]
    cmd.args(arg);
    cmd.spawn().context("starting Battle.net")?;
    Ok(())
}

/// The launcher's processes; it's ready with five or more (Playnite's rule).
fn processes(exe: &Path) -> usize {
    let dirs: Vec<PathBuf> = exe.parent().map(Path::to_path_buf).into_iter().collect();
    crate::procs::under(&dirs).iter().filter(|(_, p)| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case("Battle.net.exe"))).count()
}

/// Battle.net.exe, from the program Windows opens `battlenet://` links with.
#[cfg(windows)]
fn client() -> Option<PathBuf> {
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT).open_subkey(r"battlenet\shell\open\command").ok()?;
    client_exe(&key.get_value::<String, _>("").ok()?).filter(|p| p.is_file())
}

#[cfg(not(windows))]
fn client() -> Option<PathBuf> {
    None
}

/// The launcher in a command like `"C:\…\Battle.net.exe" --uri="%1"`.
fn client_exe(command: &str) -> Option<PathBuf> {
    let path = PathBuf::from(command.trim().strip_prefix('"')?.split('"').next()?);
    path.file_name().is_some_and(|f| f.eq_ignore_ascii_case("Battle.net.exe")).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_account_page() {
        for u in ["https://account.battle.net", "https://account.battle.net/", "https://account.battle.net:443/overview?x=1", "https://account.battle.net/overview#a"] {
            assert_eq!(account_page(u), Some(true), "{u}");
        }
        assert_eq!(account_page("https://account.battle.net/creation/completion"), Some(false));
        for u in ["https://eu.account.battle.net/login/en-us/", "https://account.battle.net.evil.test/", "https://account.battle.net:8443/", "https://account.battle.net@evil.test/", "http://account.battle.net/"] {
            assert_eq!(account_page(u), None, "{u}");
        }
    }

    #[test]
    fn reads_the_owned_games() {
        let game = |title: Value, name: &str| json!({"titleId": title, "localizedGameName": name, "gameAccountStatus": "Good", "gameAccountName": "private"});
        let body = json!({"gameAccounts": [
            game(json!(17459), "Diablo® III"),
            game(json!(5730135), "WoW1"),
            game(json!(5730135), "WoW2"),
            game(json!(1146246220), "Diablo"),
            // Not in the list: named by the account.
            game(json!(0x4e455731), "New™ Game"),
            game(json!(1), "No code"),
            game(Value::Null, "No id"),
            game(json!(0x4e455732), ""),
        ]});
        let result = |s: String| serde_json::to_string(&s).unwrap();
        let list = pick_games(&result(format!("200 {body}"))).unwrap();
        assert!(!list.contains("private") && !list.contains('\n'));
        let got: Vec<_> = parse_owned(&serde_json::from_str(&list).unwrap()).unwrap().into_iter().map(|g| (g.id, g.name)).collect();
        let want = [("D3", "Diablo III"), ("WoW", "World of Warcraft"), ("D1", "Diablo"), ("NEW1", "New Game")];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
        for bad in [result(format!("401 {body}")), result("200 <html>".into()), result("200 {}".into()), result(String::new()), "null".into()] {
            assert!(pick_games(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn title_ids_are_codes() {
        // Playnite's numbers; its Modern Warfare III one is a mistake (Modern Warfare II's).
        let ids = [(21298, "S2"), (1465140039, "WTCG"), (1214607983, "Hero"), (5272175, "Pro"), (5198665, "OSI"), (4613486, "Fen"), (1096108883, "AUKS"), (1347310657, "PNTA"), (1463898673, "W1"), (1462911566, "W2")];
        for (title, id) in ids {
            assert_eq!(product_id(title).as_deref(), Some(id));
            assert!(known(id).is_some_and(|k| k.id == id));
        }
        assert_eq!((product_id(0), product_id(0x2022_2022), product_id(u64::MAX)), (None, None, None));
    }

    /// A protobuf field: text or a message.
    fn f(n: u8, v: &[u8]) -> Vec<u8> {
        [&[n << 3 | 2, v.len() as u8], v].concat()
    }

    #[test]
    fn finds_installed_games() {
        let product = |uid: &str, code: &str, dir: &str, state: [u8; 4]| {
            f(1, &[f(1, uid.as_bytes()), f(2, code.as_bytes()), f(3, &f(1, dir.as_bytes())), f(4, &f(1, &state))].concat())
        };
        let (on, off) = ([8, 1, 16, 1], [8, 0, 16, 0]);
        let db = [
            product("battle.net", "bna", "C:/Battle.net", on),
            product("diablo3_engb", "d3", "D:/Games/Diablo III/", on),
            product("fenris", "fenris", "D:/Games/D4", [8, 0, 16, 1]),
            product("prometheus", "pro", "D:/Games/OW", off),
            product("prometheus_test", "prot", "D:/Games/OW Test", on),
            product("wow_classic", "wow_classic", "D:/Games/WoW", on),
            product("w1r", "w1r", "D:/Games/W1R", on),
            product("osi", "osi", "", on),
        ]
        .concat();
        let found = parse_products(&db).unwrap();
        let got: Vec<_> = found.iter().map(|(k, d)| (k.id, d.to_str().unwrap())).collect();
        assert_eq!(got, [("D3", r"D:\Games\Diablo III"), ("Fen", r"D:\Games\D4"), ("W1R", r"D:\Games\W1R")]);
        assert!(parse_products(&db[..db.len() - 3]).is_err());

        let owned = |id: &str, name: &str| Owned { id: id.into(), name: name.into() };
        let games = merge(vec![owned("D3", "Diablo III"), owned("Pro", "Overwatch 2")], found);
        let got: Vec<_> = games.iter().map(|g| (g.id.as_str(), g.installed, g.exe.as_deref())).collect();
        assert_eq!(got, [("D3", true, Some("battlenet://D3")), ("Fen", true, Some("battlenet://Fen")), ("Pro", false, None), ("W1R", true, Some("battlenet://W1R"))]);
        assert_eq!(games[2].open.as_deref(), Some("battlenet://Pro"));
    }

    #[test]
    fn reads_links_and_commands() {
        assert_eq!((link_id("battlenet://WTCG"), link_id("BattleNet://Pro/")), (Some("WTCG"), Some("Pro")));
        for bad in ["battlenet://", "battlenet://a b", "battlenet://D3\" --x", "steam://D3", "D3"] {
            assert_eq!(link_id(bad), None, "{bad}");
        }
        assert!(launches("D3", "battlenet://D3 ") && launches("WTCG", r#"C:\Battle.net.exe --exec="launch wtcg""#));
        assert!(!launches("W1", "battlenet://W1R") && !launches("D3", r"D:\D3\game.exe "));
        assert!(start("a b", true).is_err());
        assert_eq!(client_exe(r#""C:\Program Files (x86)\Battle.net\Battle.net.exe" --uri="%1""#), Some(r"C:\Program Files (x86)\Battle.net\Battle.net.exe".into()));
        assert_eq!((client_exe(r#""C:\x\other.exe" "%1""#), client_exe("")), (None, None));
    }

    #[test]
    fn the_list_is_unambiguous() {
        for (i, a) in KNOWN.iter().enumerate() {
            assert!(is_code(a.id));
            assert!(KNOWN[i + 1..].iter().all(|b| !a.id.eq_ignore_ascii_case(b.id) && a.uid != b.uid && a.code != b.code && a.uid != b.code && a.code != b.uid), "{}", a.id);
        }
    }
}
