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
    base_words(&g.name).1
        || health::words(&g.name).iter().any(|w| recomp(w))
        || tags.any(|t| {
            let t = health::words(t);
            t.iter().any(|w| recomp(w)) || matches!(t.join(" ").as_str(), "port" | "ports" | "pc port" | "pc ports")
        })
}

/// 0 = ready to play, 1 = can be installed, 2 = nothing to start.
fn tier(g: &Game) -> u8 {
    let start = g.source == Source::Steam || g.exe.as_deref().is_some_and(|e| !e.trim().is_empty());
    match (start, g.installed) {
        (false, _) => 2,
        (true, false) => 1,
        (true, true) => 0,
    }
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
    let mut w = all.clone();
    loop {
        let n = w.len();
        match w.last().map(String::as_str) {
            Some("port") if n > 2 && w[n - 2] == "pc" => w.truncate(n - 2),
            Some("pc") if n > 1 && (n < all.len() || recomp(&w[n - 2])) => w.truncate(n - 1),
            Some(x) if n > 1 && recomp(x) => w.truncate(n - 1),
            _ => break,
        }
    }
    port |= w.len() < all.len();
    (w, port)
}

/// What versions of a game have in common in their names.
pub fn key(name: &str) -> String {
    health::name_key(&base_words(name).0.join(" "))
}

/// Why a suggestion may be wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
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

/// Visible games with the same name, apart from `skips` (the user said they aren't versions).
pub fn suggest(games: &[Game], groups: &Groups, skips: &HashSet<(i64, String)>) -> Vec<Suggestion> {
    let of: HashMap<i64, i64> = groups.iter().flat_map(|(&id, g)| g.games.iter().map(move |&x| (x, id))).collect();
    let mut same: BTreeMap<String, Vec<&Game>> = BTreeMap::new();
    for g in games.iter().filter(|g| !g.hidden) {
        same.entry(key(&g.name)).or_default().push(g);
    }
    let mut out = Vec::new();
    for (key, gs) in same {
        if key.is_empty() || gs.len() < 2 {
            continue;
        }
        let skipped = |g: &Game| skips.contains(&(g.id, key.clone()));
        let in_groups: HashSet<i64> = gs.iter().filter_map(|g| of.get(&g.id).copied()).collect();
        // Already two groups: that's how the user wants it.
        let (group, list) = match in_groups.len() {
            0 if gs.iter().any(|g| !skipped(g)) => (None, gs),
            1 => {
                let id = *in_groups.iter().next().unwrap();
                let new: Vec<&Game> = gs.into_iter().filter(|g| !of.contains_key(&g.id) && !skipped(g)).collect();
                if new.is_empty() {
                    continue;
                }
                let have = games.iter().filter(|g| of.get(&g.id) == Some(&id));
                (Some(id), have.chain(new).collect())
            }
            _ => continue,
        };
        out.push(Suggestion { group, games: best_first(&list), doubt: doubt(&list), key });
    }
    out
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
        games[1].exe = Some("D:\\Emu\\ryujinx.exe".into());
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
        assert!(suggest(&games, &groups, &HashSet::new()).iter().all(|s| s.doubt.is_some()));
    }
}
