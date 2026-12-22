//! Versions of one game (recomp, PC, emulated, console) shown as one tile. Display only: each keeps its own entry.
use crate::health;
use crate::model::{Game, Source};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

/// A saved group by its id. `main`: the version the user picked (a preference, see `Folds::new`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Group {
    pub main: Option<i64>,
    pub games: Vec<i64>,
}

pub type Groups = BTreeMap<i64, Group>;

/// What a version is, best main version first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Recomp,
    Pc,
    Emulated,
    Console,
}

pub fn kind(g: &Game) -> Kind {
    let platform = g.platform.as_deref().unwrap_or("").trim();
    if crate::roms::emulator(g).is_some() {
        Kind::Emulated
    } else if g.source == Source::Custom && !platform.is_empty() && !platform.contains("PC") {
        Kind::Console
    } else if health::store(g).is_empty() && is_port(g) {
        Kind::Recomp
    } else {
        Kind::Pc
    }
}

/// Whether a PC version is called a port rather than a recomp.
pub fn called_port(g: &Game) -> bool {
    let has = |s: &str| health::words(s).iter().any(|w| recomp(w));
    !has(&g.name) && health::words(&g.name).iter().any(|w| w == "port") || !has(&g.name) && !has(g.tags.as_deref().unwrap_or(""))
}

fn recomp(word: &str) -> bool {
    word.starts_with("recomp") || word.starts_with("decomp")
}

/// Recomps and ports, by name or tag.
fn is_port(g: &Game) -> bool {
    let mut tags = g.tags.as_deref().unwrap_or("").split(',');
    let name = health::words(&g.name);
    base_words(&g.name).1
        || name.iter().any(|w| recomp(w))
        || name.windows(2).any(|w| w == ["pc", "port"])
        || tags.any(|t| {
            let t = health::words(t);
            t.iter().any(|w| recomp(w)) || matches!(t.join(" ").as_str(), "port" | "ports" | "pc port" | "pc ports")
        })
}

/// 0 = ready to play, 1 = can be installed, 2 = nothing to start.
fn tier(g: &Game) -> u8 {
    let start = g.source == Source::Steam || g.exe.as_deref().is_some_and(|e| !e.trim().is_empty()) || g.default_action().is_some();
    // Not `installed`: entries with their own exe can start without it.
    match (start, g.needs_install()) {
        (false, _) => 2,
        (true, true) => 1,
        (true, false) => 0,
    }
}

/// Starts on this PC as it is (no install needed).
pub(crate) fn ready(g: &Game) -> bool {
    tier(g) == 0
}

/// Best main version first.
fn rank(g: &Game) -> (u8, Kind, String, i64) {
    (tier(g), kind(g), g.name.to_lowercase(), g.id)
}

/// Best main version first, by id.
pub fn best_first(games: &[&Game]) -> Vec<i64> {
    let mut v = games.to_vec();
    v.sort_by_cached_key(|g| rank(g));
    v.iter().map(|g| g.id).collect()
}

/// A game's numbers, or those of all its versions.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Total {
    pub playtime_min: i64,
    pub play_count: i64,
    pub last_played: i64,
    pub added: i64,
}

/// A group as it's shown: visible versions only, at least two.
#[derive(Debug, Clone, PartialEq)]
pub struct Fold {
    pub id: i64,
    /// The version Play starts first, then the best ones.
    pub games: Vec<i64>,
    pub total: Total,
    /// No version was played or has another status.
    pub unplayed: bool,
}

/// Visible games in a group, by id.
#[derive(Debug, Clone, Default)]
pub struct Folds {
    of: HashMap<i64, Rc<Fold>>,
    extra: usize,
}

impl Folds {
    /// The picked main is used unless it's hidden, or has nothing to start while another version does.
    pub fn new(groups: &Groups, games: &[Game]) -> Folds {
        let mut out = Folds::default();
        if groups.is_empty() {
            return out;
        }
        let ids: HashSet<i64> = groups.values().flat_map(|g| g.games.iter().copied()).collect();
        let visible: HashMap<i64, &Game> = games.iter().filter(|g| !g.hidden && ids.contains(&g.id)).map(|g| (g.id, g)).collect();
        for (&id, group) in groups {
            let gs: Vec<&Game> = group.games.iter().filter_map(|id| visible.get(id).copied()).collect();
            if gs.len() < 2 {
                continue;
            }
            let mut order = best_first(&gs);
            let startable = gs.iter().any(|g| tier(g) < 2);
            let main = gs.iter().find(|g| Some(g.id) == group.main && (tier(g) < 2 || !startable));
            if let Some(i) = main.and_then(|m| order.iter().position(|&x| x == m.id)) {
                order[..=i].rotate_right(1);
            }
            let fold = Rc::new(Fold {
                id,
                games: order,
                total: Total {
                    playtime_min: gs.iter().map(|g| g.playtime_min).sum(),
                    play_count: gs.iter().map(|g| g.play_count).sum(),
                    last_played: gs.iter().map(|g| g.last_played).max().unwrap_or(0),
                    added: gs.iter().map(|g| g.added).max().unwrap_or(0),
                },
                unplayed: gs.iter().all(|g| g.status().is_none_or(|s| s.eq_ignore_ascii_case("not played"))),
            });
            out.extra += gs.len() - 1;
            for g in gs {
                out.of.insert(g.id, fold.clone());
            }
        }
        out
    }

    pub fn get(&self, id: i64) -> Option<&Rc<Fold>> {
        self.of.get(&id)
    }

    /// What a game's tile counts: all its visible versions.
    pub fn total(&self, g: &Game) -> Total {
        let own = Total { playtime_min: g.playtime_min, play_count: g.play_count, last_played: g.last_played, added: g.added };
        self.get(g.id).map_or(own, |f| f.total)
    }

    pub fn same(&self, a: i64, b: i64) -> bool {
        a == b || self.get(a).zip(self.get(b)).is_some_and(|(a, b)| a.id == b.id)
    }

    /// How many fewer tiles there are than visible games.
    pub fn extra(&self) -> usize {
        self.extra
    }

    /// Keeps one version per group: the main one if it's in `view`, else the next best.
    /// `unplayed`: the view is for unplayed games, so groups with a played version are left out.
    pub fn fold(&self, games: &[Game], mut view: Vec<usize>, unplayed: bool) -> Vec<usize> {
        if self.of.is_empty() {
            return view;
        }
        let found: HashSet<i64> = view.iter().map(|&i| games[i].id).filter(|id| self.of.contains_key(id)).collect();
        view.retain(|&i| {
            let id = games[i].id;
            self.get(id).is_none_or(|f| f.games.iter().find(|x| found.contains(x)) == Some(&id) && (!unplayed || f.unplayed))
        });
        view
    }
}

/// The name's words without recomp and port suffixes, and whether there were any. Only whole words at the end
/// ("X Recompiled", "X PC Port") and brackets with such a word or an emulator's name are dropped.
fn base_words(name: &str) -> (Vec<String>, bool) {
    let mut port = false;
    let mut rest = String::new();
    let mut s = name;
    while let Some(a) = s.find(['(', '[']) {
        let close = if s[a..].starts_with('(') { ')' } else { ']' };
        let Some(b) = s[a..].find(close).map(|b| a + b) else { break };
        let inside = health::words(&s[a + 1..b]);
        let is_port = inside.iter().any(|w| recomp(w) || w == "port");
        let emulator = crate::roms::is_emulator(&inside.join(" "));
        if is_port || emulator {
            port |= is_port;
            rest.push_str(&s[..a]);
            rest.push(' ');
        } else {
            rest.push_str(&s[..=b]);
        }
        s = &s[b + 1..];
    }
    rest.push_str(s);
    let all = health::words(&rest);
    let w = cut_port(all.clone());
    port |= w.len() < all.len();
    (w, port)
}

/// Without recomp and port words at the end; one word always stays.
fn cut_port(mut w: Vec<String>) -> Vec<String> {
    let all = w.len();
    loop {
        let n = w.len();
        match w.last().map(String::as_str) {
            Some("port") if n > 2 && w[n - 2] == "pc" => w.truncate(n - 2),
            Some("pc") if n > 1 && (n < all || recomp(&w[n - 2])) => w.truncate(n - 1),
            Some(x) if n > 1 && recomp(x) => w.truncate(n - 1),
            _ => return w,
        }
    }
}

/// `cut_port`, also without formats ("3DS", "HD") and editions at the end, and for ports "64" and "Remake".
fn cut_format(mut w: Vec<String>, port: bool) -> Vec<String> {
    const EDITIONS: [&str; 11] =
        ["definitive", "complete", "enhanced", "ultimate", "deluxe", "standard", "gold", "digital", "anniversary", "special", "cut"];
    loop {
        w = cut_port(w);
        let n = w.len();
        let cut = match w.last().map(String::as_str) {
            Some("3d" | "3ds" | "ds" | "hd" | "dx" | "goty") => 1,
            Some("64" | "remake" | "remaster" | "remastered") if port => 1,
            Some("edition") if n > 2 && EDITIONS.contains(&w[n - 2].as_str()) => 2,
            Some("edition") if n > 5 && w[n - 5..n - 1] == ["game", "of", "the", "year"] => 5,
            Some("year") if n > 4 && w[n - 4..] == ["game", "of", "the", "year"] => 4,
            _ => 0,
        };
        if cut == 0 || cut >= n {
            return w;
        }
        w.truncate(n - cut);
    }
}

/// What comes before a ": " in two or more names ("The Saga of Stars"): too little to tell games apart.
fn series(games: &[&Game]) -> HashSet<Vec<String>> {
    let mut subtitles: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    for (a, b) in games.iter().filter_map(|g| g.name.split_once(": ")) {
        let a = health::words(a);
        if a.len() > 1 {
            subtitles.entry(a).or_default().insert(key(b));
        }
    }
    subtitles.into_iter().filter(|(_, s)| s.len() > 1).map(|(a, _)| a).collect()
}

/// Names a game may go by, as `key`s: the whole name, its last part ("X: Y", "X - Y"), brackets, and the name
/// without its series. Ports also go by their first parts ("Star Courier 64 PC port - Ship of Stars").
fn titles(g: &Game, port: bool, series: &HashSet<Vec<String>>) -> HashSet<String> {
    let mut parts = vec![health::words(&g.name), base_words(&g.name).0];
    for piece in g.name.split(['(', ')', '[', ']']) {
        let dashes: Vec<&str> = piece.split(" - ").flat_map(|p| p.split(" – ")).collect();
        let first = if port || dashes.len() == 1 { 0 } else { dashes.len() - 1 };
        for d in &dashes[first..] {
            parts.push(health::words(d));
            parts.push(health::words(d.rsplit(": ").next().unwrap_or(d)));
        }
    }
    for p in parts.clone() {
        for s in series {
            // "The Saga of Stars X", and "Stars X" for longer series names.
            let short = &s[s.len() - 1..];
            let rest = p.strip_prefix(&s[..]).or_else(|| p.strip_prefix(short).filter(|_| s.len() > 2));
            parts.extend(rest.map(<[String]>::to_vec));
        }
    }
    let cut = parts.iter().flat_map(|p| [cut_port(p.clone()), cut_format(p.clone(), port)]);
    cut.filter(|w| w.len() > 1 && !series.contains(w)).map(|w| health::name_key(&w.join(" "))).filter(|k| k.chars().count() >= 8).collect()
}

/// More names than this with a title in common: it's too general.
const MAX_SHARED: usize = 6;

/// Games linked by similar names: a port by any of its titles, or names that only differ in format or edition
/// on other platforms. Returns each game's set (an index into `gs`); one name is always one set.
fn similar(gs: &[&Game]) -> Vec<usize> {
    fn root(set: &[usize], mut i: usize) -> usize {
        while set[i] != i {
            i = set[i];
        }
        i
    }
    let mut set: Vec<usize> = (0..gs.len()).collect();
    let join = |set: &mut [usize], a: usize, b: usize| {
        let (a, b) = (root(set, a), root(set, b));
        set[a.max(b)] = a.min(b);
    };
    let keys: Vec<String> = gs.iter().map(|g| key(&g.name)).collect();
    let mut same: HashMap<&str, usize> = HashMap::new();
    for (i, k) in keys.iter().enumerate().filter(|(_, k)| !k.is_empty()) {
        join(&mut set, *same.entry(k).or_insert(i), i);
    }
    let mut formats: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, g) in gs.iter().enumerate() {
        formats.entry(health::name_key(&cut_format(base_words(&g.name).0, false).join(" "))).or_default().push(i);
    }
    for (_, list) in formats.iter().filter(|(k, _)| !k.is_empty()) {
        for (n, &a) in list.iter().enumerate() {
            for &b in list[..n].iter().filter(|&&b| health::platform(gs[a]) != health::platform(gs[b])) {
                join(&mut set, a, b);
            }
        }
    }
    let series = series(gs);
    let mut by_title: HashMap<String, (bool, Vec<usize>)> = HashMap::new();
    for (i, g) in gs.iter().enumerate() {
        let port = kind(g) == Kind::Recomp;
        for t in titles(g, port, &series) {
            let e = by_title.entry(t).or_default();
            e.0 |= port;
            e.1.push(i);
        }
    }
    for (_, list) in by_title.values().filter(|(port, _)| *port) {
        if list.iter().map(|&i| &keys[i]).collect::<HashSet<_>>().len() <= MAX_SHARED {
            list.iter().for_each(|&i| join(&mut set, list[0], i));
        }
    }
    (0..gs.len()).map(|i| root(&set, i)).collect()
}

/// What versions of a game have in common in their names.
pub fn key(name: &str) -> String {
    health::name_key(&base_words(name).0.join(" "))
}

/// Skip key of suggestions with similar names: the game isn't in any of them. Real keys are letters and digits.
pub const SIMILAR: &str = "~";

/// Why a suggestion may be wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    /// The names are similar, not the same.
    Names,
    /// Two versions on the same platform and store.
    Same,
    /// Released this many years apart (a remake?).
    Years(i32),
}

/// Games that may be versions of each other, best main version first.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub key: String,
    /// The group they'd join; its games are in `games` too.
    pub group: Option<i64>,
    pub games: Vec<i64>,
    pub doubt: Option<Doubt>,
}

/// Years apart from which a game may be a remake.
const REMAKE_YEARS: i32 = 8;

/// Visible games with the same name, then those with similar names, apart from `skips` (the user said they aren't
/// versions). A game is in one suggestion at most.
pub fn suggest(games: &[Game], groups: &Groups, skips: &HashSet<(i64, String)>) -> Vec<Suggestion> {
    let of: HashMap<i64, i64> = groups.iter().flat_map(|(&id, g)| g.games.iter().map(move |&x| (x, id))).collect();
    let mut same: BTreeMap<String, Vec<&Game>> = BTreeMap::new();
    for g in games.iter().filter(|g| !g.hidden) {
        same.entry(key(&g.name)).or_default().push(g);
    }
    let offer = |key: &str, gs: Vec<&Game>, why: Option<Doubt>| -> Option<Suggestion> {
        if key.is_empty() || gs.len() < 2 {
            return None;
        }
        let skip = if why.is_some() { SIMILAR } else { key };
        let skipped = |g: &Game| skips.contains(&(g.id, skip.to_string()));
        let in_groups: HashSet<i64> = gs.iter().filter_map(|g| of.get(&g.id).copied()).collect();
        // Already two groups: that's how the user wants it.
        let (group, list) = match in_groups.len() {
            0 if gs.iter().any(|g| !skipped(g)) => (None, gs),
            1 => {
                let id = *in_groups.iter().next().unwrap();
                let have: Vec<&Game> = games.iter().filter(|g| of.get(&g.id) == Some(&id)).collect();
                // Kept out of this group under its own name: similar names don't bring it back.
                let kept_out = |g: &Game| {
                    let k = self::key(&g.name);
                    have.iter().any(|h| self::key(&h.name) == k) && skips.contains(&(g.id, k))
                };
                let new: Vec<&Game> = gs.into_iter().filter(|g| !of.contains_key(&g.id) && !skipped(g) && !kept_out(g)).collect();
                if new.is_empty() {
                    return None;
                }
                (Some(id), [have, new].concat())
            }
            _ => return None,
        };
        Some(Suggestion { group, games: best_first(&list), doubt: why.or_else(|| doubt(&list)), key: key.to_string() })
    };
    let mut out: Vec<Suggestion> = same.iter().filter_map(|(key, gs)| offer(key, gs.clone(), None)).collect();

    let visible: Vec<&Game> = games.iter().filter(|g| !g.hidden).collect();
    let mut sets: BTreeMap<usize, Vec<&Game>> = BTreeMap::new();
    for (g, set) in visible.iter().zip(similar(&visible)) {
        sets.entry(set).or_default().push(g);
    }
    for (first, gs) in sets {
        // One name only: that was looked at above.
        if gs.iter().all(|g| key(&g.name) == key(&gs[0].name)) {
            continue;
        }
        let Some(s) = offer(&format!("{SIMILAR}{}", key(&visible[first].name)), gs, Some(Doubt::Names)) else { continue };
        let has = |o: &Suggestion| o.games.iter().any(|id| s.games.contains(id));
        // A sure one comes first; similar names are offered for its group afterwards. Doubtful ones become part of this.
        if out.iter().any(|o| has(o) && o.doubt.is_none()) {
            continue;
        }
        out.retain(|o| !has(o));
        out.push(s);
    }
    out
}

/// Keeps a game out of suggestions with its name and with similar ones.
pub fn skip_keys(g: &Game) -> Vec<(i64, String)> {
    vec![(g.id, key(&g.name)), (g.id, SIMILAR.to_string())]
}

impl Suggestion {
    /// Keeps a game that was left out of it from coming back.
    pub fn skip(&self, g: &Game) -> Vec<(i64, String)> {
        // Its own name too, or it's offered again for the group the others are in.
        if self.doubt == Some(Doubt::Names) { skip_keys(g) } else { vec![(g.id, self.key.clone())] }
    }
}

fn doubt(gs: &[&Game]) -> Option<Doubt> {
    let place = |g: &Game| (kind(g), health::platform(g).to_lowercase(), health::store(g).to_lowercase());
    if gs.iter().enumerate().any(|(i, g)| gs[..i].iter().any(|x| place(x) == place(g))) {
        return Some(Doubt::Same);
    }
    let years = gs.iter().filter(|g| kind(g) != Kind::Recomp).filter_map(|g| year(g));
    let (a, b) = years.fold((i32::MAX, i32::MIN), |(a, b), y| (a.min(y), b.max(y)));
    (b > a && b - a >= REMAKE_YEARS).then(|| Doubt::Years(b - a))
}

/// The first four-digit year in the release date.
pub fn year(g: &Game) -> Option<i32> {
    let d = g.release_date.as_deref()?;
    d.split(|c: char| !c.is_ascii_digit()).filter(|p| p.len() == 4).find_map(|p| p.parse().ok()).filter(|y| (1950..2100).contains(y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: i64, name: &str, platform: &str) -> Game {
        let mut g = Game::new_custom(name.into(), Some(format!("D:\\G\\{id}\\game.exe")));
        (g.id, g.platform, g.installed) = (id, Some(platform.into()).filter(|p: &String| !p.is_empty()), true);
        g
    }

    fn rom(id: i64, name: &str, platform: &str) -> Game {
        let mut g = game(id, name, platform);
        (g.exe, g.args) = (Some("D:\\Emu\\ryujinx.exe".into()), Some("\"D:\\Emu\\a.nsp\"".into()));
        g
    }

    fn groups(list: &[(i64, Option<i64>, &[i64])]) -> Groups {
        list.iter().map(|(id, main, games)| (*id, Group { main: *main, games: games.to_vec() })).collect()
    }

    #[test]
    fn keys_drop_only_port_suffixes() {
        for n in [
            "Star Courier", "STAR COURIER™", "Star Courier Recomp", "Star Courier (PC Recomp)", "Star Courier: Recompiled", "Star Courier PC Port",
            "Star Courier (PC Port, Big Wind)", "Star Courier [Decompilation]", "Star Courier Recomp PC", "Star Courier (ShadPS4)", "Stár Courier",
        ] {
            assert_eq!(key(n), "starcourier", "{n}");
        }
        assert_eq!(key("Star Courier II"), key("Star Courier 2 Recomp"));
        for (a, b) in [
            ("Star Courier (2005)", "Star Courier"), ("Star Courier Remastered", "Star Courier"), ("Star Port", "Star"), ("Big Star Port", "Big"), ("Portal", ""),
            ("Port Royale", "Royale"), ("Star PC", "Star"), ("Recomp Star", "Star"), ("Star Courier [Director's Cut]", "Star Courier"),
        ] {
            assert_ne!(key(a), key(b), "{a}");
        }
        assert_eq!(key("Recompiled"), "recompiled");
        assert_eq!(key("PC Port"), "pcport");
        assert_eq!(key("Moon (Deluxe) Run (PC Port)"), key("Moon (Deluxe) Run"));
        assert_eq!(key("Moon (PC Port"), "moon", "unclosed bracket");
    }

    #[test]
    fn kinds() {
        assert_eq!(kind(&game(1, "Star (PC Recomp)", "")), Kind::Recomp);
        assert_eq!(kind(&game(1, "Star Port", "PC (Windows)")), Kind::Pc);
        let mut g = game(1, "Star", "PC (Windows)");
        assert_eq!(kind(&g), Kind::Pc);
        g.tags = Some("Action, Recompilation".into());
        assert_eq!((kind(&g), called_port(&g)), (Kind::Recomp, false));
        g.tags = Some("PC Port".into());
        assert_eq!((kind(&g), called_port(&g)), (Kind::Recomp, true));
        g.store = Some("GOG".into());
        assert_eq!(kind(&g), Kind::Pc, "store games aren't ports");
        assert!(called_port(&game(1, "Star PC Port", "")));
        assert!(!called_port(&game(1, "Star Recompiled", "")));
        g.tags = Some("Portable, Support".into());
        g.store = None;
        assert_eq!(kind(&g), Kind::Pc);
        assert_eq!(kind(&rom(1, "Star", "Nintendo Switch")), Kind::Emulated);
        let mut ps4 = rom(1, "Star (ShadPS4)", "PC (Windows)");
        ps4.exe = Some("D:\\Emu\\shadPS4.exe".into());
        assert_eq!(kind(&ps4), Kind::Emulated, "by its exe, whatever the platform says");
        let mut owned = game(1, "Star", "Sony PlayStation 4");
        owned.exe = None;
        assert_eq!(kind(&owned), Kind::Console);
        owned.source = Source::Steam;
        assert_eq!(kind(&owned), Kind::Pc);
    }

    #[test]
    fn best_version_first() {
        let recomp = game(1, "Star Recomp", "");
        let pc = game(2, "Star", "PC (Windows)");
        let emu = rom(3, "Star", "Nintendo Switch");
        let mut console = game(4, "Star", "Nintendo Switch 2");
        (console.exe, console.installed) = (None, false);
        assert_eq!(best_first(&[&console, &emu, &pc, &recomp]), [1, 2, 3, 4]);
        let mut gone = recomp.clone();
        gone.exe = None;
        assert_eq!(best_first(&[&gone, &emu, &pc]), [2, 3, 1], "can't be started");
        let mut steam = pc.clone();
        (steam.source, steam.installed, steam.exe) = (Source::Steam, false, None);
        assert_eq!(best_first(&[&steam, &emu, &console]), [3, 2, 4], "ready, then installable, then nothing to start");
        let mut unmarked = recomp.clone();
        unmarked.installed = false;
        assert_eq!(best_first(&[&emu, &unmarked]), [1, 3], "its own exe starts it, whatever its installed mark says");
        unmarked.exe = Some("goggalaxy://openGameView/1".into());
        assert_eq!(best_first(&[&emu, &unmarked]), [3, 1], "a store link only installs it");
    }

    #[test]
    fn folds_to_the_main_or_best_match() {
        let mut games = vec![game(1, "Star Recomp", ""), rom(2, "Star", "Nintendo Switch 2"), game(3, "Other", ""), rom(4, "Star", "Nintendo Switch")];
        let gr = groups(&[(7, Some(2), &[1, 2, 4])]);
        let f = Folds::new(&gr, &games);
        assert_eq!(f.get(1).unwrap().games, [2, 1, 4], "the picked one, then best first");
        assert_eq!(f.extra(), 2);
        assert!(f.same(1, 4) && f.same(3, 3) && !f.same(1, 3));
        assert_eq!(f.fold(&games, vec![3, 2, 1, 0], false), [2, 1]);
        assert_eq!(f.fold(&games, vec![3, 2], false), [3, 2], "the version that matched");
        assert_eq!(f.fold(&games, vec![3, 0], false), [0], "the better of the two that matched");
        assert_eq!(f.get(4).unwrap().games.len(), 3, "a filter doesn't change what's in a group");

        // The pick comes back once it's visible and can be started again.
        games[1].hidden = true;
        let h = Folds::new(&gr, &games);
        assert_eq!(h.get(1).unwrap().games, [1, 4]);
        assert!(h.get(2).is_none());
        assert_eq!(h.fold(&games, vec![1], false), [1], "hidden games aren't folded");
        games[1].hidden = false;
        games[1].exe = None;
        assert_eq!(Folds::new(&gr, &games).get(1).unwrap().games[0], 1);
        games[1].exe = Some("store://game".into());
        games[1].installed = false;
        assert_eq!(Folds::new(&gr, &games).get(1).unwrap().games[0], 2, "it can still be installed");
        games.iter_mut().for_each(|g| g.exe = None);
        assert_eq!(Folds::new(&gr, &games).get(1).unwrap().games[0], 2, "none can be started");

        games[0].hidden = true;
        games[3].hidden = true;
        let one = Folds::new(&gr, &games);
        assert!(one.get(2).is_none() && one.extra() == 0, "one visible version is an ordinary game");
        assert_eq!(Folds::new(&groups(&[(1, Some(99), &[2, 99])]), &games).extra(), 0, "gone from the library");
    }

    #[test]
    fn totals_and_unplayed() {
        let mut games = vec![game(1, "Star Recomp", ""), rom(2, "Star", "Nintendo Switch 2"), game(3, "Star", "")];
        let gr = groups(&[(1, None, &[1, 2])]);
        let f = Folds::new(&gr, &games);
        assert!(f.get(1).unwrap().unplayed);
        assert_eq!(f.fold(&games, vec![0, 1, 2], true), [0, 2]);
        (games[0].playtime_min, games[0].play_count, games[0].last_played, games[0].added) = (60, 2, 500, 10);
        (games[1].playtime_min, games[1].play_count, games[1].last_played, games[1].added) = (30, 1, 900, 5);
        let f = Folds::new(&gr, &games);
        let t = Total { playtime_min: 90, play_count: 3, last_played: 900, added: 10 };
        let own = Total { added: games[2].added, ..Default::default() };
        assert_eq!((f.total(&games[1]), f.total(&games[2]), f.get(2).unwrap().unplayed), (t, own, false));
        (games[0].playtime_min, games[0].last_played) = (0, 0);
        let f = Folds::new(&gr, &games);
        assert_eq!(f.fold(&games, vec![0, 2], true), [2], "its other version was played");
        assert_eq!(f.fold(&games, vec![0, 2], false), [0, 2]);
        (games[1].playtime_min, games[1].last_played) = (0, 0);
        games[1].completion = Some("Plan to Play".into());
        assert!(!Folds::new(&gr, &games).get(1).unwrap().unplayed);
        games[1].completion = Some("Not Played".into());
        assert!(Folds::new(&gr, &games).get(1).unwrap().unplayed);
    }

    #[test]
    fn suggestions() {
        let mut games = vec![
            rom(1, "Star Courier", "Nintendo Switch 2"),
            game(2, "Star Courier Recomp", ""),
            game(3, "Moon Diner", ""),
            rom(4, "Moon Diner", "Nintendo Switch"),
            game(5, "Alone", ""),
            game(6, "!!!", ""),
            game(7, "???", ""),
        ];
        let no = HashSet::new();
        let s = suggest(&games, &Groups::new(), &no);
        let short = |s: &[Suggestion]| s.iter().map(|s| (s.key.clone(), s.group, s.games.clone())).collect::<Vec<_>>();
        assert_eq!(short(&s), [("moondiner".into(), None, vec![3, 4]), ("starcourier".into(), None, vec![2, 1])]);
        assert!(s.iter().all(|s| s.doubt.is_none()));

        // Grouped ones are gone; a new version is offered for the group, with what's in it.
        let gr = groups(&[(9, None, &[1, 2, 5])]);
        assert_eq!(short(&suggest(&games, &gr, &no)), [("moondiner".into(), None, vec![3, 4])]);
        games.push(rom(8, "Star Courier", "Nintendo Switch"));
        assert_eq!(short(&suggest(&games, &gr, &no))[1], ("starcourier".into(), Some(9), vec![2, 5, 1, 8]));
        let skip: HashSet<_> = [(8, "starcourier".to_string()), (3, "moondiner".into()), (4, "moondiner".into())].into();
        assert!(suggest(&games, &gr, &skip).is_empty());
        games.push(game(10, "Moon Diner Recompiled", ""));
        assert_eq!(short(&suggest(&games, &gr, &skip)), [("moondiner".into(), None, vec![10, 3, 4])], "a new game brings it back");
        let two = groups(&[(1, None, &[1, 5]), (2, None, &[2, 6])]);
        assert!(!suggest(&games, &two, &no).iter().any(|s| s.key == "starcourier"), "two groups already");
        games.iter_mut().for_each(|g| g.hidden = g.id != 1);
        assert!(suggest(&games, &Groups::new(), &no).is_empty());
    }

    /// Ids of the suggestions with similar names, sorted.
    fn similar_ids(games: &[Game], groups: &Groups, skips: &[i64]) -> Vec<(Option<i64>, Vec<i64>)> {
        let skips = skips.iter().map(|&id| (id, SIMILAR.to_string())).collect();
        let all = suggest(games, groups, &skips);
        let mut seen = HashSet::new();
        assert!(all.iter().flat_map(|s| &s.games).all(|id| seen.insert(*id)), "in two suggestions: {all:?}");
        let list = all.into_iter().filter(|s| s.doubt == Some(Doubt::Names));
        list.map(|s| (s.group, { let mut v = s.games; v.sort(); v })).collect()
    }

    fn saga() -> Vec<Game> {
        vec![
            rom(1, "The Saga of Stars: Flute of Tides", "Nintendo 64"),
            rom(2, "The Saga of Stars Flute of Tides", "Nintendo Switch 2"),
            rom(3, "The Saga of Stars: Flute of Tides 3DS", "Nintendo 3DS"),
            game(4, "Flute of Tides 64 PC port - Ship of Gulls", "PC (Windows)"),
            game(5, "Ship of Gulls (Flute of Tides)", "PC (Windows)"),
            rom(6, "The Saga of Stars: Moon Mirror", "Nintendo 64"),
            rom(7, "The Saga of Stars", "Nintendo Entertainment System"),
            game(8, "Stars A Road to Dawn PC port", "PC (Windows)"),
            rom(9, "The Saga of Stars: A Road to Dawn", "Nintendo SNES"),
            game(10, "The Saga of Stars: Moon Mirror Recomp - Haze", "PC (Windows)"),
        ]
    }

    #[test]
    fn similar_names() {
        let games = saga();
        let none = Groups::new();
        // 1 and 2 have one name and are sure, so their other versions wait for their group.
        assert_eq!(similar_ids(&games, &none, &[]), [(None, vec![6, 10]), (None, vec![8, 9])]);
        let gr = groups(&[(1, None, &[1, 2])]);
        assert_eq!(similar_ids(&games, &gr, &[]), [(Some(1), vec![1, 2, 3, 4, 5]), (None, vec![6, 10]), (None, vec![8, 9])]);
        assert_eq!(similar_ids(&games, &gr, &[4, 5, 8])[0], (Some(1), vec![1, 2, 3]));
        assert!(!similar_ids(&games, &gr, &[3, 4, 5, 8, 9]).iter().any(|s| s.1.contains(&1) || s.1.contains(&8)));
        let two = groups(&[(1, None, &[1, 2]), (2, None, &[4, 5])]);
        assert!(!similar_ids(&games, &two, &[]).iter().any(|s| s.1.contains(&3)), "two groups already");

        // A doubtful pair, or one that was skipped for its name, is part of the bigger suggestion.
        let mut old = saga();
        old[0].release_date = Some("1998".into());
        old[1].release_date = Some("2026".into());
        assert_eq!(similar_ids(&old, &none, &[])[0], (None, vec![1, 2, 3, 4, 5]));
        let skips: HashSet<_> = [1, 2].map(|id| (id, key(&games[0].name))).into();
        let s = suggest(&games, &none, &skips);
        let s = s.iter().find(|s| s.games.contains(&1)).unwrap();
        assert_eq!((s.games.len(), s.doubt), (5, Some(Doubt::Names)));
        assert_eq!(s.skip(&games[1]), [(2, key(&games[1].name)), (2, "~".to_string())]);
        // 2 is left out, or they're all "Not the same": no suggestion has it again, whatever its kind.
        let mut left: HashSet<_> = s.skip(&games[1]).into_iter().collect();
        let gr = groups(&[(1, None, &[1, 3, 4, 5])]);
        assert!(!suggest(&old, &gr, &left).iter().any(|s| s.games.contains(&2)));
        assert!(!suggest(&games, &gr, &left).iter().any(|s| s.games.contains(&2)));
        left.extend(games[..5].iter().flat_map(|g| s.skip(g)));
        assert!(!suggest(&old, &none, &left).iter().any(|s| s.games.iter().any(|id| *id <= 5)));
        let sure = suggest(&games, &none, &HashSet::new());
        assert_eq!(sure.iter().find(|s| s.games.contains(&1)).map(|s| s.skip(&games[0])), Some(vec![(1, key(&games[0].name))]));
        let gr = groups(&[(1, None, &[1, 4])]);
        let s = suggest(&games, &gr, &[(2, key(&games[1].name))].into());
        let s = s.iter().find(|s| s.group == Some(1)).unwrap();
        assert!(s.games.len() == 4 && !s.games.contains(&2), "2 was kept out of the group before: {s:?}");
        old.iter_mut().for_each(|g| g.hidden = true);
        assert!(similar_ids(&old, &none, &[]).is_empty());
    }

    #[test]
    fn different_games_arent_similar() {
        let mut games = vec![
            game(1, "Paper Comet PC port", "PC (Windows)"),
            rom(2, "Super Paper Comet", "Nintendo Wii"),
            rom(3, "Paper Comet: Splash", "Nintendo Wii U"),
            game(4, "Gloom 64", "PC (Windows)"),
            rom(5, "Gloom", "Sony PlayStation 4"),
            rom(6, "Last Story VII", "Sony PlayStation"),
            rom(7, "Last Story VII Remake", "Sony PlayStation 5"),
            game(8, "Bear Band Recompiled", "PC (Windows)"),
            rom(9, "Bear Band: Nuts", "Microsoft Xbox 360"),
            game(10, "Comet (Dusk) PC port", "PC (Windows)"),
            rom(11, "Dusk", "Nintendo Wii"),
            rom(12, "Road - Bear Band Live", "Nintendo Wii"),
            rom(13, "Bear Band - Live", "Nintendo Wii"),
        ];
        assert_eq!(similar_ids(&games, &Groups::new(), &[]), []);
        // Only when neither is a port, or it would be a title of its own.
        games = vec![game(1, "Star Rider 64", "PC (Windows)"), rom(2, "Star Rider", "Nintendo SNES"), rom(3, "Space: Star Rider", "Nintendo Wii")];
        assert_eq!(similar_ids(&games, &Groups::new(), &[]), []);
        games[0].name = "Star Rider 64 PC port".into();
        assert_eq!(similar_ids(&games, &Groups::new(), &[]), [(None, vec![1, 2, 3])]);

        // Titles with one word or few letters, and series names.
        let found = |port: &str, rest: &[&str]| {
            let mut games = vec![game(1, port, "PC (Windows)")];
            games.extend(rest.iter().zip(2..).map(|(n, id)| rom(id, n, "Nintendo Wii")));
            similar_ids(&games, &Groups::new(), &[]).into_iter().flat_map(|s| s.1).collect::<Vec<_>>()
        };
        assert_eq!(found("Comet (Moonlighters) PC port", &["Moonlighters"]), Vec::<i64>::new());
        assert_eq!(found("Comet (Go Far) PC port", &["Go Far"]), Vec::<i64>::new());
        assert_eq!(found("Comet (Twin Harbors) PC port", &["Twin Harbors", "Twin Harbors: Dawn"]), [1, 2], "one name isn't a series");
        assert_eq!(found("Comet (Twin Harbors) PC port", &["Twin Harbors", "Twin Harbors: Dawn", "Twin Harbors: Dusk"]), Vec::<i64>::new());
        assert_eq!(found("Twin Harbors PC port - Comet", &["Twin Harbors", "Twin Harbors"]), [1, 2, 3]);

        // A title that too many names have.
        games = (2..10).map(|i| rom(i, &format!("Game {i}: Final Chapter"), "Nintendo Wii")).collect();
        games.push(game(1, "Final Chapter Recomp", "PC (Windows)"));
        assert_eq!(similar_ids(&games, &Groups::new(), &[]), []);
        games.drain(..4);
        assert_eq!(similar_ids(&games, &Groups::new(), &[]).len(), 1);
    }

    #[test]
    fn editions_match_on_other_platforms() {
        let pair = |a: &str, b: &str, platform: &str| !similar_ids(&[game(1, a, "PC (Windows)"), rom(2, b, platform)], &Groups::new(), &[]).is_empty();
        for b in [
            "Star Courier: Complete Edition", "Star Courier - Game of the Year Edition", "Star Courier GOTY", "Star Courier: Game of the Year",
            "Star Courier HD", "Star Courier 3D", "Star Courier DX Definitive Edition",
        ] {
            assert!(pair("Star Courier", b, "Sony PlayStation 5"), "{b}");
            assert!(!pair("Star Courier", b, "PC (Windows)"), "{b} on one platform");
        }
        for b in ["Star Courier Remastered", "Star Courier Remake", "Star Courier 64", "Star Courier First Edition", "Star Courier 2 HD"] {
            assert!(!pair("Star Courier", b, "Sony PlayStation 5"), "{b}");
        }
        assert!(pair("Star", "Star HD", "Nintendo Wii U"));
        // One name stays together, also on one platform.
        let three = [game(1, "Star", "PC (Windows)"), game(2, "Star", "PC (Windows)"), rom(3, "Star HD", "Nintendo Wii U")];
        assert_eq!(similar_ids(&three, &Groups::new(), &[]), [(None, vec![1, 2, 3])]);
        assert_eq!(similar(&[&rom(1, "X", "PC (Windows)"), &rom(2, "X", "PC (Windows)")]), [0, 0]);
        assert_eq!(cut_format(vec!["hd".into()], true), ["hd"]);
    }

    #[test]
    fn doubtful_suggestions() {
        let check = |a: &Game, b: &Game| doubt(&[a, b]);
        let (a, mut b) = (game(1, "Star", "PC (Windows)"), game(2, "Star", "PC (Windows)"));
        assert_eq!(check(&a, &b), Some(Doubt::Same));
        b.store = Some("GOG".into());
        assert_eq!(check(&a, &b), None);
        let mut old = rom(1, "Star", "Nintendo 64");
        old.release_date = Some("2002-11-04".into());
        b.release_date = Some("12 Apr, 2016".into());
        assert_eq!(check(&old, &b), Some(Doubt::Years(14)));
        b.release_date = Some("2008".into());
        assert_eq!(check(&old, &b), None);
        let mut recomp = game(3, "Star Recomp", "");
        recomp.release_date = Some("2026-01-02".into());
        assert_eq!(check(&old, &recomp), None, "recomps are always newer");
        assert_eq!(year(&recomp), Some(2026));
        recomp.release_date = Some("Coming soon 9999".into());
        assert_eq!(year(&recomp), None);
    }

    /// What would be suggested: `GAMUT_TEST_DB=<copy> cargo test -p gamut-core -- --ignored versions_dry_run --nocapture`
    /// `GAMUT_TEST_APPLY=1` also groups them **in that copy**, except the doubtful ones.
    #[test]
    #[ignore]
    fn versions_dry_run() {
        let mut lib = crate::db::Library::open(std::path::Path::new(&std::env::var("GAMUT_TEST_DB").unwrap())).unwrap();
        let games = lib.all().unwrap();
        let t = std::time::Instant::now();
        let s = suggest(&games, &lib.versions().unwrap(), &lib.version_skips().unwrap());
        println!("{} suggestions, {} doubtful, {} ms", s.len(), s.iter().filter(|s| s.doubt.is_some()).count(), t.elapsed().as_millis());
        for s in &s {
            println!("{} {:?}", s.key, s.doubt);
            for g in s.games.iter().filter_map(|id| games.iter().find(|g| g.id == *id)) {
                println!("    {:?} {} | {} | {} | {:?} | {:?} {} min", kind(g), tier(g), g.name, health::platform(g), crate::roms::emulator(g).or(g.store.clone()), year(g), g.playtime_min);
            }
        }
        if std::env::var("GAMUT_TEST_APPLY").is_err() {
            return;
        }
        for s in s.iter().filter(|s| s.doubt.is_none()) {
            lib.set_versions(s.group, None, &s.games).unwrap();
        }
        let groups = lib.versions().unwrap();
        let folds = Folds::new(&groups, &games);
        let view = folds.fold(&games, (0..games.len()).filter(|&i| !games[i].hidden).collect(), false);
        println!("{} groups, {} tiles, {} fewer", groups.len(), view.len(), folds.extra());
        assert_eq!(view.len() + folds.extra(), games.iter().filter(|g| !g.hidden).count());
        assert_eq!(format!("{games:?}"), format!("{:?}", lib.all().unwrap()), "no game changed");
        assert!(suggest(&games, &groups, &lib.version_skips().unwrap()).iter().all(|s| s.doubt.is_some()));
    }
}
