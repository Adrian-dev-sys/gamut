//! Library health: games that can't start (no launcher, missing files) and likely duplicates.
use crate::model::{Game, Source};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Platforms not checked (e.g. consoles played on the real console).
    pub skip_platforms: Vec<String>,
    /// Issue keys the player dismissed (`Issue::key`).
    pub ignored: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    /// Installed custom game with nothing to start.
    NoLauncher,
    /// Imported as not installed, with nothing to start and no store to get it from.
    NotInstalled,
    ExeMissing(String),
    /// A file named in the launch arguments (usually a ROM).
    FileMissing(String),
    FolderMissing(String),
    /// The whole drive isn't there (unplugged disk); the files may be fine.
    DriveMissing(String),
    /// Same name on the same platform.
    Duplicate,
}

#[derive(Debug, Clone)]
pub struct Issue {
    /// Stable id for Ignore.
    pub key: String,
    pub ids: Vec<i64>,
    pub problem: Problem,
}

impl Problem {
    pub fn describe(&self) -> String {
        match self {
            Problem::NoLauncher => "No executable or link to start it".into(),
            Problem::NotInstalled => "Marked not installed, with nothing to start it".into(),
            Problem::ExeMissing(p) => format!("Executable not found: {p}"),
            Problem::FileMissing(p) => format!("File in the arguments not found: {p}"),
            Problem::FolderMissing(p) => format!("Folder not found: {p}"),
            Problem::DriveMissing(d) => format!("Drive {d} not found (disconnected?)"),
            Problem::Duplicate => "Same name or install folder on the same platform".into(),
        }
    }
}

/// The platform a game is checked under (Steam games have none set).
pub fn platform(g: &Game) -> &str {
    g.platform.as_deref().filter(|p| !p.trim().is_empty()).unwrap_or(if g.source == Source::Steam { "PC (Windows)" } else { "" })
}

pub fn check(games: &[Game], s: &Settings) -> Vec<Issue> {
    check_with(games, s, |p| p.exists())
}

/// `check` with the file system abstracted for tests.
pub fn check_with(games: &[Game], s: &Settings, exists: impl Fn(&Path) -> bool) -> Vec<Issue> {
    let skip = |g: &Game| s.skip_platforms.iter().any(|p| p.eq_ignore_ascii_case(platform(g)));
    let mut out = Vec::new();
    let mut drives = BTreeMap::new();
    for g in games.iter().filter(|g| g.source == Source::Custom && !skip(g)) {
        let problem = if g.installed {
            missing(g, &exists, &mut drives)
        } else {
            // Store entries (PlayStation, Battle.net) are owned elsewhere; others came from a Playnite import.
            let no_exe = g.exe.as_deref().is_none_or(|e| e.trim().is_empty());
            (no_exe && store(g).is_empty()).then_some(Problem::NotInstalled)
        };
        if let Some(problem) = problem {
            out.push(Issue { key: format!("file:{}", g.id), ids: vec![g.id], problem });
        }
    }
    let mut groups: BTreeMap<(String, String), Vec<&Game>> = BTreeMap::new();
    // A hidden copy has been dealt with.
    for g in games.iter().filter(|g| !skip(g) && !g.hidden) {
        let name = name_key(&g.name);
        if !name.is_empty() {
            groups.entry((platform(g).to_lowercase(), name)).or_default().push(g);
        }
    }
    // "Alan Wake II" joins "Alan Wake 2"; the arabic name is the key, so ignored groups keep theirs.
    let roman: Vec<((String, String), String)> = groups
        .iter()
        .map(|(k, gs)| (k.clone(), numeral_key(&gs[0].name)))
        .filter(|(k, to)| k.1 != *to && groups.contains_key(&(k.0.clone(), to.clone())))
        .collect();
    for (from, to) in roman {
        if let Some(gs) = groups.remove(&from) {
            groups.entry((from.0, to)).or_default().extend(gs);
        }
    }
    // "Renai Karichaimashita: Koikari - Love For Hire" joins "Koikari - Love For Hire".
    let subs: Vec<((String, String), (String, String))> = groups
        .iter()
        .filter(|(_, gs)| gs.len() == 1)
        .filter_map(|((p, n), gs)| {
            let (_, sub) = gs[0].name.split_once(": ").or_else(|| gs[0].name.split_once(" - "))?;
            let to = (p.clone(), name_key(sub));
            (to.1.len() >= 8 && to != (p.clone(), n.clone()) && groups.contains_key(&to)).then(|| ((p.clone(), n.clone()), to))
        })
        .collect();
    for (from, to) in subs {
        if let Some(gs) = groups.remove(&from) {
            groups.entry(to).or_default().extend(gs);
        }
    }
    // A PC copy renamed by metadata still sits in a folder named after the other copy
    // ("Ouchi ni Kaeru…" in "Marshmallow All the Way Home"). Shared folders ("Binaries", "Half-Life 2") don't count.
    let folders = |k: &(String, String), gs: &Vec<&Game>| -> Vec<String> {
        let pc = k.0 == "pc (windows)";
        gs.iter().filter(|g| pc && g.source == Source::Custom).filter_map(|g| folder_key(g)).collect()
    };
    let named: BTreeMap<String, (String, String)> =
        groups.iter().flat_map(|(k, gs)| folders(k, gs).into_iter().filter(|f| *f == k.1).map(|f| (f, k.clone()))).collect();
    let mut merges = Vec::new();
    for (k, gs) in &groups {
        for f in folders(k, gs) {
            if let Some(to) = named.get(&f).filter(|to| *to != k) {
                merges.push((k.clone(), to.clone()));
            }
        }
    }
    for (from, to) in merges {
        if let Some(gs) = groups.remove(&from) {
            match groups.get_mut(&to) {
                Some(t) => t.extend(gs),
                None => {
                    groups.insert(from, gs);
                }
            }
        }
    }
    // A store-less entry whose exe is inside a store game's folder (added by a folder scan) joins that game.
    let owned: Vec<(&str, (String, String))> = groups
        .iter()
        .flat_map(|(k, gs)| gs.iter().map(move |g| (k, *g)))
        .filter(|(_, g)| g.source == Source::Custom && g.installed && !store(g).is_empty())
        .filter_map(|(k, g)| Some((g.install_dir.as_deref()?, k.clone())))
        .collect();
    let mut inside = Vec::new();
    for (k, gs) in groups.iter().filter(|(_, gs)| gs.iter().all(|g| g.source == Source::Custom && store(g).is_empty())) {
        let holds = |dir: &str| gs.iter().any(|g| is_inside(g.exe.as_deref().unwrap_or(""), dir));
        if let Some((_, to)) = owned.iter().find(|(dir, to)| to.0 == k.0 && holds(dir)) {
            inside.push((k.clone(), to.clone()));
        }
    }
    for (from, to) in inside {
        if let Some(gs) = groups.remove(&from) {
            groups.entry(to).or_default().extend(gs);
        }
    }
    for ((plat, name), gs) in groups.into_iter().filter(|(_, gs)| gs.len() > 1) {
        // Bought on several stores (Steam + GOG) isn't a problem (see `several_stores`); a store copy plus a scanned exe isn't.
        // Each Steam appid is its own product (GTA III 12100 and 12230); Steam re-adds removed ones every scan.
        let stores: Vec<String> = gs
            .iter()
            .map(|g| if g.source == Source::Steam { format!("steam:{}", g.source_id) } else { store(g).to_lowercase() })
            .collect();
        if stores.iter().all(|x| !x.is_empty()) && stores.iter().enumerate().all(|(i, x)| !stores[..i].contains(x)) {
            continue;
        }
        out.push(Issue { key: format!("dup:{plat}|{name}"), ids: gs.iter().map(|g| g.id).collect(), problem: Problem::Duplicate });
    }
    out.retain(|i| !s.ignored.contains(&i.key));
    out
}

/// PC and other games with copies from different stores, by name: same name, else same apart from edition words.
/// Hidden copies and copies without a store don't count.
pub fn several_stores(games: &[Game]) -> Vec<Vec<i64>> {
    type Groups<'a> = BTreeMap<(String, String), Vec<&'a Game>>;
    let mixed = |gs: &[&Game]| gs.iter().any(|g| store(g) != store(gs[0]));
    let mut same = Groups::new();
    for g in games.iter().filter(|g| !g.hidden && !store(g).is_empty()) {
        same.entry((platform(g).to_lowercase(), numeral_key(&g.name))).or_default().push(g);
    }
    let mut editions = Groups::new();
    for ((plat, _), gs) in same.iter().filter(|(_, gs)| gs.len() == 1) {
        editions.entry((plat.clone(), loose_key(&gs[0].name))).or_default().push(gs[0]);
    }
    // Two editions on one store are separate products, so each store counts once here.
    editions.retain(|_, gs| gs.iter().enumerate().all(|(i, g)| !gs[..i].iter().any(|x| store(x) == store(g))));
    let mut out: Vec<&Vec<&Game>> = same.values().chain(editions.values()).filter(|gs| !gs[0].name.trim().is_empty() && mixed(gs)).collect();
    out.sort_by_key(|gs| gs[0].name.to_lowercase());
    out.into_iter().map(|gs| gs.iter().map(|g| g.id).collect()).collect()
}

/// Name for duplicate matching: letters and digits only, accents folded ("Pokémon" = "Pokemon").
pub(crate) fn name_key(name: &str) -> String {
    crate::scrape::normalize(name)
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// `name_key` with roman numerals as digits: "Alan Wake II" = "Alan Wake 2". X stays a letter ("Mega Man X" isn't 10).
pub fn numeral_key(name: &str) -> String {
    name_key(&words(name).join(" "))
}

/// `numeral_key` without edition words, for pointing out other editions only (never for linking).
pub fn loose_key(name: &str) -> String {
    const KINDS: [&str; 17] = [
        " windows", " windows 10", " windows 11", " pc",
        " definitive", " complete", " enhanced", " ultimate", " deluxe", " standard", " gold", " digital", " anniversary", " special",
        " goty", " game of the year", " directors cut",
    ];
    let mut name = words(name).join(" ");
    // Microsoft Store names: "Minecraft for Windows".
    if let Some(n) = [" for windows", " for windows 10", " for windows 11"].iter().find_map(|s| name.strip_suffix(s)).map(str::len) {
        name.truncate(n);
    }
    let mut t = name.as_str();
    // "<kind> edition" at the end, or one of the last three alone ("Fallout 3 GOTY").
    let kinds = match t.strip_suffix(" edition") {
        Some(rest) => {
            t = rest;
            &KINDS[..]
        }
        None => &KINDS[14..],
    };
    match kinds.iter().find_map(|k| t.strip_suffix(k)) {
        Some(rest) => t = rest,
        None => t = &name,
    }
    let k = name_key(t);
    if k.is_empty() { name_key(&name) } else { k }
}

pub(crate) fn words(name: &str) -> Vec<String> {
    name.replace(['™', '®'], " ")
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let w = w.to_lowercase();
            match w.as_str() {
                "ii" => "2".into(),
                "iii" => "3".into(),
                "iv" => "4".into(),
                "v" => "5".into(),
                "vi" => "6".into(),
                "vii" => "7".into(),
                "viii" => "8".into(),
                "ix" => "9".into(),
                _ => w,
            }
        })
        .collect()
}

/// The game's own folder name (install folder, else the exe's), when long enough to mean something.
fn folder_key(g: &Game) -> Option<String> {
    let dir = match g.install_dir.as_deref().filter(|d| drive(d).is_some()) {
        Some(d) => Path::new(d.trim_end_matches(['\\', '/'])).to_path_buf(),
        None => Path::new(g.exe.as_deref().filter(|e| drive(e).is_some())?).parent()?.to_path_buf(),
    };
    let k = name_key(&dir.file_name()?.to_string_lossy());
    (k.len() >= 8).then_some(k)
}

/// Whether a file is somewhere in `dir` (never for a drive root).
pub fn is_inside(file: &str, dir: &str) -> bool {
    let n = |p: &str| p.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let (f, d) = (n(file), n(dir));
    d.len() > 3 && f.strip_prefix(&d).is_some_and(|r| r.starts_with('\\'))
}

/// The store a game is owned on ("" = none).
pub fn store(g: &Game) -> &str {
    if g.source == Source::Steam { "Steam" } else { store_name(g.store.as_deref().unwrap_or("")) }
}

/// The EA App replaced Origin. Only the whole name counts ("Ys Origin" is a game).
pub fn ea_name(s: &str) -> &str {
    if ["origin", "ea app", "ea desktop"].iter().any(|x| s.trim().eq_ignore_ascii_case(x)) { "EA App" } else { s }
}

/// Renames Origin in comma-separated tags; None when nothing changes.
pub fn ea_tags(tags: &str) -> Option<String> {
    let list = || tags.split(',').map(str::trim).filter(|t| !t.is_empty());
    if list().all(|t| ea_name(t) == t) {
        return None;
    }
    let mut out: Vec<&str> = Vec::new();
    for t in list().map(ea_name) {
        if t != "EA App" || !out.contains(&t) {
            out.push(t);
        }
    }
    Some(out.join(", "))
}

/// One name per store: the EA App replaced Origin, and Microsoft Store games are Xbox ones.
pub fn store_name(s: &str) -> &str {
    match ea_name(s.trim()) {
        s if ["xbox", "microsoft store", "xbox game pass"].iter().any(|x| s.eq_ignore_ascii_case(x)) => "Xbox",
        s => s,
    }
}

/// First missing thing needed to start `g`; drive roots are checked once each.
fn missing(g: &Game, exists: &impl Fn(&Path) -> bool, drives: &mut BTreeMap<String, bool>) -> Option<Problem> {
    let Some(exe) = g.exe.as_deref().map(str::trim).filter(|e| !e.is_empty()) else {
        return Some(Problem::NoLauncher);
    };
    let mut check = |p: &str, file: fn(String) -> Problem| -> Option<Problem> {
        let root = drive(p)?;
        if !*drives.entry(root.clone()).or_insert_with(|| exists(Path::new(&root))) {
            return Some(Problem::DriveMissing(root.trim_end_matches('\\').to_string()));
        }
        let path = Path::new(p);
        if exists(path) {
            return None;
        }
        match path.parent() {
            Some(d) if d.parent().is_some() && !exists(d) => Some(Problem::FolderMissing(d.display().to_string())),
            _ => Some(file(p.to_string())),
        }
    };
    // URLs (goggalaxy://), store names and Playnite {variables} aren't files to check.
    if let Some(p) = check(exe, Problem::ExeMissing) {
        return Some(p);
    }
    for a in quoted(g.args.as_deref().unwrap_or("")) {
        if let Some(p) = check(a, Problem::FileMissing) {
            return Some(p);
        }
    }
    None
}

/// "D:\" for an absolute local path without placeholders; None otherwise.
fn drive(p: &str) -> Option<String> {
    let b = p.as_bytes();
    let ok = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') && !p.contains(['{', '}', '%']);
    ok.then(|| format!("{}:\\", (b[0] as char).to_ascii_uppercase()))
}

/// The double-quoted parts of an argument string.
fn quoted(args: &str) -> impl Iterator<Item = &str> {
    args.split('"').skip(1).step_by(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: i64, name: &str, platform: &str, exe: Option<&str>, args: Option<&str>) -> Game {
        let mut g = Game::new_custom(name.into(), exe.map(Into::into));
        (g.id, g.platform, g.args) = (id, Some(platform.into()), args.map(Into::into));
        g
    }

    #[test]
    fn finds_problems() {
        let on_disk = ["C:\\", "D:\\", "D:\\G\\Celeste\\Celeste.exe", "D:\\Emu\\ryujinx.exe", "D:\\Emu", "D:\\G"];
        let exists = |p: &Path| on_disk.iter().any(|d| Path::new(d) == p);
        let mut uninstalled = game(9, "Bloodborne", "Sony PlayStation 4", None, None);
        (uninstalled.installed, uninstalled.store) = (false, Some("PlayStation".into()));
        let mut koikari = game(12, "Renai Karichaimashita: Koikari - Love For Hire", "PC (Windows)", None, None);
        koikari.installed = false;
        let mut steam = game(10, "Celeste", "", None, None);
        steam.source = Source::Steam;
        let games = vec![
            game(1, "Celeste", "PC (Windows)", Some("D:\\G\\Celeste\\Celeste.exe"), None),
            game(2, "Hades", "PC (Windows)", Some("D:\\G\\Hades\\Hades.exe"), None),
            game(3, "Zelda", "Nintendo Switch", Some("D:\\Emu\\ryujinx.exe"), Some("--fullscreen \"D:\\Emu\\roms\\zelda.nsp\"")),
            game(4, "Old", "PC (Windows)", Some("E:\\Old\\old.exe"), None),
            game(5, "Leap", "PC (Windows)", Some("goggalaxy://openGameView/1"), None),
            game(6, "Empty", "PC (Windows)", None, None),
            game(7, "Gone", "PC (Windows)", Some("D:\\G\\Gone.exe"), None),
            game(8, "Zelda", "Nintendo Switch", Some("D:\\Emu\\ryujinx.exe"), Some("\"D:\\Emu\\zelda2.nsp\"")),
            uninstalled,
            steam,
            koikari,
            game(13, "Koikari - Love For Hire", "PC (Windows)", Some("D:\\G\\koikari.exe"), None),
            game(14, "Pokémon Violet", "Nintendo Switch", None, None),
            game(15, "Pokemon Violet", "Nintendo Switch", None, None),
            {
                let mut g = game(16, "Marshmallow All the Way Home", "PC (Windows)", None, None);
                (g.installed, g.install_dir) = (false, Some("D:\\Old\\Marshmallow All the Way Home".into()));
                g
            },
            game(17, "Ouchi ni Kaeru made ga Mashimaro Desu", "PC (Windows)", Some("D:\\G\\Marshmallow All the Way Home\\m.exe"), None),
        ];
        let s = Settings::default();
        let got: Vec<(Vec<i64>, Problem)> = check_with(&games, &s, exists).into_iter().map(|i| (i.ids, i.problem)).collect();
        assert_eq!(
            got,
            [
                (vec![2], Problem::FolderMissing("D:\\G\\Hades".into())),
                (vec![3], Problem::FolderMissing("D:\\Emu\\roms".into())),
                (vec![4], Problem::DriveMissing("E:".into())),
                (vec![6], Problem::NoLauncher),
                (vec![7], Problem::ExeMissing("D:\\G\\Gone.exe".into())),
                (vec![8], Problem::FileMissing("D:\\Emu\\zelda2.nsp".into())),
                (vec![12], Problem::NotInstalled),
                (vec![13], Problem::ExeMissing("D:\\G\\koikari.exe".into())),
                (vec![14], Problem::NoLauncher),
                (vec![15], Problem::NoLauncher),
                (vec![16], Problem::NotInstalled),
                (vec![17], Problem::FolderMissing("D:\\G\\Marshmallow All the Way Home".into())),
                (vec![14, 15], Problem::Duplicate),
                (vec![3, 8], Problem::Duplicate),
                (vec![1, 10], Problem::Duplicate),
                (vec![13, 12], Problem::Duplicate),
                (vec![16, 17], Problem::Duplicate),
            ]
        );
        let s = Settings { skip_platforms: vec!["nintendo switch".into()], ignored: vec!["file:6".into(), "dup:pc (windows)|celeste".into()] };
        let ids: Vec<Vec<i64>> = check_with(&games[..9], &s, exists).into_iter().map(|i| i.ids).collect();
        assert_eq!(ids, [vec![2], vec![4], vec![7]]);
        // Different stores of one game aren't a problem.
        let mut gog = game(11, "Celeste", "PC (Windows)", Some("goggalaxy://x"), None);
        gog.store = Some("GOG".into());
        let mut steam2 = games[9].clone();
        (steam2.id, steam2.source_id) = (12, "12100".into());
        let two = [games[9].clone(), steam2];
        assert!(check_with(&two, &Settings::default(), exists).is_empty());
        let all = [two[0].clone(), gog.clone(), two[1].clone()];
        assert!(check_with(&all, &Settings::default(), exists).is_empty());
        assert!(several_stores(&two).is_empty());
        let mut pair = [two[0].clone(), gog];
        pair[0].platform = Some("PC (Windows)".into());
        assert_eq!(several_stores(&pair), [[10, 11]]);
        pair[1].hidden = true;
        assert!(several_stores(&pair).is_empty());
    }

    #[test]
    fn numerals_and_editions() {
        assert_eq!(numeral_key("Alan Wake II"), numeral_key("ALAN WAKE® 2"));
        assert_ne!(numeral_key("Mega Man X"), numeral_key("Mega Man 10"));
        for (a, b) in [
            ("Dishonored - Definitive Edition", "Dishonored"),
            ("Tomb Raider GAME OF THE YEAR EDITION", "Tomb Raider"),
            ("Control Ultimate Edition", "Control"),
            ("Fallout 3 GOTY", "Fallout III"),
            ("Death Stranding Director's Cut", "DEATH STRANDING"),
        ] {
            assert_eq!(loose_key(a), loose_key(b), "{a}");
        }
        assert_eq!(loose_key("Minecraft for Windows 10"), loose_key("Minecraft"));
        assert_eq!(loose_key("Age of Empires: Windows Edition"), loose_key("Age of Empires"));
        assert_ne!(loose_key("Windows"), "");
        assert_ne!(loose_key("Gold Rush"), loose_key("Rush"));
        assert_ne!(loose_key("The Outer Worlds: Spacer's Choice Edition"), loose_key("The Outer Worlds"));
        assert!(!loose_key("Ultimate Edition").is_empty());

        let store_game = |id, name: &str, store: &str| {
            let mut g = game(id, name, "PC (Windows)", Some("x://y"), None);
            g.store = (!store.is_empty()).then(|| store.into());
            g
        };
        let mut steam = store_game(3, "Dishonored", "");
        steam.source = Source::Steam;
        let crowns = [store_game(5, "The Lost Crown", "Steam"), store_game(6, "Prince of Persia: The Lost Crown", "Ubisoft Connect")];
        assert!(check_with(&crowns, &Settings::default(), |_| true).is_empty() && several_stores(&crowns).is_empty());
        // A scanned copy of a store game: its exe is in that game's folder.
        let mut mc = store_game(9, "Minecraft", "Microsoft Store");
        mc.install_dir = Some(r"D:\Games\Minecraft for Windows\Content".into());
        let scanned = game(10, "Minecraft for Windows", "PC (Windows)", Some(r"D:\Games\Minecraft for Windows\Content\mc.exe"), None);
        let got = check_with(&[mc.clone(), scanned], &Settings::default(), |_| true);
        assert_eq!((got.len(), &got[0].ids, store(&mc)), (1, &vec![9, 10], "Xbox"));
        assert!(!is_inside(r"D:\Games2\x.exe", r"D:\Games") && !is_inside(r"D:\x.exe", r"D:\"));
        // A ROM next to the console copy: `sync::take_over` can merge them from here.
        let x360 = |id, exe: Option<&str>, store: Option<&str>| {
            let mut g = game(id, "Forza 2", "Microsoft Xbox 360", exe, exe.map(|_| r#""D:\f.xex""#));
            (g.installed, g.store) = (exe.is_some(), store.map(Into::into));
            g
        };
        let (rom, owned) = (x360(20, Some(r"D:\Xenia\xenia_canary.exe"), None), x360(21, None, Some("Xbox")));
        assert_eq!((rom.emulator().as_deref(), owned.emulator()), (Some("Xenia"), None));
        let dups = |v: &[Game]| check_with(v, &Settings::default(), |_| true).iter().filter(|i| i.problem == Problem::Duplicate).count();
        assert_eq!(dups(&[rom, owned]), 1);
        let named = |exe: &str| game(24, "x", "Sony PlayStation 2", Some(exe), Some("-x")).emulator();
        assert_eq!(named(r"D:\PCSX2\pcsx2-qt.exe").as_deref(), Some("PCSX2"));
        assert_eq!(named("D:/Cemu Reshade.exe").as_deref(), Some("Cemu"));
        assert!(named("x://y").is_none() && game(25, "x", "PC (Windows)", Some("a.exe"), Some("-x")).emulator().is_none());
        // Origin is the EA App: one store, so two copies there are duplicates.
        let ea = [store_game(7, "Dead Space", "Origin"), store_game(8, "Dead Space", "EA app")];
        assert_eq!((store(&ea[0]), store(&ea[1])), ("EA App", "EA App"));
        assert_eq!((store_name(" ORIGIN "), ea_name("Ys Origin"), store_name("GOG")), ("EA App", "Ys Origin", "GOG"));
        assert_eq!(ea_tags("RPG, origin, Origin Story, EA app").as_deref(), Some("RPG, EA App, Origin Story"));
        assert_eq!((ea_tags("Origin Story, EA App"), ea_tags("")), (None, None));
        assert!(several_stores(&ea).is_empty());
        assert_eq!(check_with(&ea, &Settings::default(), |_| true)[0].problem, Problem::Duplicate);
        let games = [store_game(1, "Alan Wake II", ""), store_game(2, "Alan Wake 2", "Epic"), steam, store_game(4, "Dishonored - Definitive Edition", "Epic")];
        let got: Vec<_> = check_with(&games, &Settings::default(), |_| true).into_iter().map(|i| (i.ids, i.problem)).collect();
        assert_eq!(got, [(vec![2, 1], Problem::Duplicate)]);
        assert_eq!(several_stores(&games), [[3, 4]]);
    }

    /// Lists games on several stores: `GAMUT_TEST_DB=<copy of library.db> cargo test -p gamut-core -- --ignored several_dry_run --nocapture`
    #[test]
    #[ignore]
    fn several_dry_run() {
        let games = crate::Library::open(Path::new(&std::env::var("GAMUT_TEST_DB").unwrap())).unwrap().all().unwrap();
        let groups = several_stores(&games);
        println!("{} groups", groups.len());
        for ids in groups {
            let names: Vec<_> = ids.iter().filter_map(|id| games.iter().find(|g| g.id == *id)).map(|g| format!("{} ({})", g.name, store(g))).collect();
            println!("  {}", names.join(" | "));
        }
    }
}
