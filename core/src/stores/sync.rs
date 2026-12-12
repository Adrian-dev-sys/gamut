//! Matching a store's games to library rows, and applying the user's choices.
//! Rows are only ever linked by id (an earlier link, the store link in a Playnite import, or Playnite's id for it);
//! same name or same folder is a doubt for the user, never merged on its own.
use super::{Store, StoreGame};
use crate::{health, Game, Library, Source};
use anyhow::Result;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum Match {
    /// Linked before.
    Linked(i64),
    /// Not linked yet, but the row starts this store game (e.g. imported from Playnite).
    Exact(i64),
    /// Same name or same folder as these rows: the user decides.
    Doubt(Vec<i64>),
    New,
}

#[derive(Debug, Clone)]
pub struct Planned {
    pub game: StoreGame,
    pub m: Match,
    /// For new games: rows that look like this game elsewhere (Steam, another store, another edition).
    pub also: Vec<i64>,
    /// A new console game named like another new one on that console (its version for another region, say).
    pub twin: bool,
}

impl Planned {
    /// New, and nothing in the library or the same list looks like it: safe to import.
    pub fn is_clear(&self) -> bool {
        self.m == Match::New && self.also.is_empty() && !self.twin
    }

    /// A subscription game (PlayStation Plus, EA Play) that isn't in the library yet, so it can be left out.
    /// Ones already there keep following the store.
    pub fn can_leave_out(&self) -> bool {
        self.game.subscription && matches!(self.m, Match::New | Match::Doubt(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decision {
    /// It's this library row.
    Link(i64),
    Import,
    Skip,
}

#[derive(Debug, Default, PartialEq)]
pub struct Applied {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
    /// Doubts and new games left for the user.
    pub pending: usize,
}

/// Letters and digits only, lowercase: "DREDGE™" == "Dredge".
pub fn norm(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn same_dir(a: &str, b: &str) -> bool {
    let n = |p: &str| p.trim().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    !a.trim().is_empty() && n(a) == n(b)
}

fn console(platform: &str) -> &str {
    let p = platform.trim();
    p.strip_prefix("Microsoft ").or_else(|| p.strip_prefix("Sony ")).unwrap_or(p)
}

fn on_console(g: &Game, platform: &str) -> bool {
    g.platform.as_deref().unwrap_or("").split(',').any(|p| console(p).eq_ignore_ascii_case(console(platform)))
}

/// A name without its console at the end: "Banjo-Kazooie Xbox 360", "Halo 3 (Xbox 360)".
fn plain_name<'a>(name: &'a str, platform: &str) -> &'a str {
    let n = name.trim().trim_end_matches(')');
    let end = n.len().saturating_sub(console(platform).len());
    match (n.get(..end), n.get(end..)) {
        (Some(rest), Some(p)) if p.eq_ignore_ascii_case(console(platform)) && rest.ends_with([' ', '(']) => rest.trim_end_matches([' ', '(', '-']),
        _ => name,
    }
}

/// Whether the user took any console game from the review (skipping them all isn't a yes); until then syncs leave them out.
pub fn consoles_wanted(lib: &Library, store: Store) -> Result<bool> {
    Ok(lib.store_links(store.name())?.keys().any(|id| store.console_id(id)))
}

/// What each store game is in the library. Games the user skipped are left out.
pub fn plan(lib: &Library, store: Store, games: &[StoreGame]) -> Result<Vec<Planned>> {
    plan_with(lib, store, games, &playnite_ids(lib, store, games)?)
}

/// Playnite's ids for this store's games, read only while one could still be linked by them.
fn playnite_ids(lib: &Library, store: Store, games: &[StoreGame]) -> Result<HashMap<String, String>> {
    let none = HashMap::new();
    let (Some(plugin), Some(dir)) = (store.playnite_plugin(), crate::playnite::default_dir()) else { return Ok(none) };
    let (links, skipped) = (lib.store_links(store.name())?, lib.store_skipped(store.name())?);
    let linked: std::collections::HashSet<i64> = links.values().copied().collect();
    let open = games.iter().any(|g| !links.contains_key(&g.id) && !skipped.contains(&g.id));
    let rows = || anyhow::Ok(lib.all()?.iter().any(|g| g.playnite_id.is_some() && !linked.contains(&g.id) && health::store(g) == store.name()));
    if !open || !rows()? {
        return Ok(none);
    }
    // Without them (Playnite is open, say) names still match, as doubts.
    Ok(crate::playnite::store_ids(&dir, plugin).unwrap_or_else(|e| {
        log::warn!("{}: Playnite's ids not read: {e:#}", store.name());
        none
    }))
}

/// `playnite`: Playnite's id → the store's id, see `playnite::store_ids`.
fn plan_with(lib: &Library, store: Store, games: &[StoreGame], playnite: &HashMap<String, String>) -> Result<Vec<Planned>> {
    let links = lib.store_links(store.name())?;
    let skipped = lib.store_skipped(store.name())?;
    let all = lib.all()?;
    let linked: std::collections::HashSet<i64> = links.values().copied().collect();
    let unlinked: Vec<&Game> = all.iter().filter(|g| g.source == Source::Custom && !linked.contains(&g.id)).collect();
    // Linking turns a row into this store's, so Steam, other stores' and console rows are never offered for it.
    let pc = |g: &Game| g.platform.as_deref().is_none_or(|p| p.trim().is_empty() || p.contains("PC"));
    let free: Vec<(&Game, String)> = unlinked
        .iter()
        .filter(|g| pc(g) && matches!(health::store(g), s if s.is_empty() || s == store.name()))
        .map(|g| (*g, health::numeral_key(&g.name)))
        .collect();
    let loose: Vec<(i64, String)> = all.iter().filter(|g| pc(g) && !linked.contains(&g.id)).map(|g| (g.id, health::loose_key(&g.name))).collect();
    let exists = |id: &i64| all.iter().any(|g| g.id == *id);
    let from_playnite = |g: &Game, sid: &str| {
        let id = g.playnite_id.as_ref().and_then(|p| playnite.get(&p.to_lowercase()));
        id.is_some_and(|id| store.same_id(id, sid)) && health::store(g) == store.name()
    };
    let mut new_names = std::collections::HashSet::new();
    let mut out = Vec::new();
    for sg in games {
        // Same game, other spelling of its id: keep the one it's saved under.
        let saved = links.keys().chain(&skipped).find(|id| store.same_id(id, &sg.id));
        let sg = &StoreGame { id: saved.unwrap_or(&sg.id).clone(), ..sg.clone() };
        if skipped.contains(&sg.id) {
            continue;
        }
        let n = health::numeral_key(&sg.name);
        let dir = sg.install_dir.as_deref().unwrap_or("");
        let mut hits: Vec<i64> = match &sg.platform {
            None => free
                .iter()
                .filter(|(g, k)| (!n.is_empty() && *k == n) || g.folder().is_some_and(|f| same_dir(&f.to_string_lossy(), dir)))
                .map(|(g, _)| g.id)
                .collect(),
            // Console games only match rows of the same console, such as emulator ones.
            Some(p) => unlinked
                .iter()
                .filter(|g| on_console(g, p) && matches!(health::store(g), s if s.is_empty() || s == store.name()))
                .filter(|g| !n.is_empty() && health::numeral_key(plain_name(&g.name, p)) == n)
                .map(|g| g.id)
                .collect(),
        };
        let launches = |g: &&&Game| store.launches(&sg.id, &format!("{} {}", g.exe.as_deref().unwrap_or(""), g.args.as_deref().unwrap_or("")));
        let m = if let Some(id) = links.get(&sg.id).filter(|id| exists(id)) {
            Match::Linked(*id)
        } else if let Some(g) = unlinked.iter().find(|g| from_playnite(g, &sg.id)).or_else(|| unlinked.iter().find(launches)) {
            Match::Exact(g.id)
        } else if let Some(g) = unlinked.iter().find(|g| store.owns_dir(&sg.id, g.install_dir.as_deref().unwrap_or(""))) {
            // An old import of it, maybe next to a scanned copy: then the user picks.
            hits.retain(|id| *id != g.id);
            if hits.is_empty() {
                Match::Exact(g.id)
            } else {
                hits.insert(0, g.id);
                Match::Doubt(hits)
            }
        } else if hits.is_empty() {
            Match::New
        } else {
            Match::Doubt(hits)
        };
        let (mut also, mut twin) = (Vec::new(), false);
        if m == Match::New {
            let k = health::loose_key(&sg.name);
            match &sg.platform {
                None => also.extend(loose.iter().filter(|(_, x)| !k.is_empty() && *x == k).map(|(id, _)| *id)),
                Some(p) => {
                    // Linked rows too: a console game can have several ids (one per region).
                    let rows = all.iter().filter(|g| on_console(g, p));
                    also.extend(rows.filter(|g| !k.is_empty() && health::loose_key(plain_name(&g.name, p)) == k).map(|g| g.id));
                    twin = !k.is_empty() && !new_names.insert((p.clone(), k));
                }
            }
        }
        out.push(Planned { game: sg.clone(), m, also, twin });
    }
    Ok(out)
}

/// Applies the plan: linked and exact rows follow the store; `decide` answers doubts and new games
/// (None leaves them pending).
pub fn apply(lib: &mut Library, store: Store, plan: &[Planned], decide: impl Fn(&Planned) -> Option<Decision>) -> Result<Applied> {
    let mut out = Applied::default();
    // A sync may have linked some meanwhile (the plan can be older than the library).
    let links = lib.store_links(store.name())?;
    for p in plan {
        let d = match (&p.m, links.get(&p.game.id)) {
            (Match::Linked(id) | Match::Exact(id), _) => Some(Decision::Link(*id)),
            (_, Some(&id)) if matches!(decide(p), Some(Decision::Import)) => Some(Decision::Link(id)),
            _ => decide(p),
        };
        match d {
            Some(Decision::Link(id)) => {
                let Some(g) = lib.get(id)? else { continue };
                lib.link_store(store.name(), &p.game.id, id)?;
                out.updated += follow(lib, store, &g, &p.game)? as usize;
            }
            Some(Decision::Import) => {
                let mut g = Game::new_custom(p.game.name.clone(), None);
                g.installed = false;
                let id = lib.add_custom(&g)?;
                lib.link_store(store.name(), &p.game.id, id)?;
                let mut g = lib.get(id)?.unwrap_or(g);
                if p.game.platform.is_some() {
                    g.platform = p.game.platform.clone();
                    lib.update_user_fields(&g)?;
                }
                follow(lib, store, &Game { exe: None, ..g }, &p.game)?;
                out.added += 1;
            }
            Some(Decision::Skip) => {
                lib.skip_store_game(store.name(), &p.game.id)?;
                out.skipped += 1;
            }
            None => out.pending += 1,
        }
    }
    Ok(out)
}

/// Before removing a duplicate: the kept row takes over its store link, installed state and launch when it's a
/// PC game (or one of the same console) without a store, and its place among its versions. (Links left on the removed row are skipped by `Library::delete`.)
pub fn take_over(lib: &Library, keep: i64, gone: i64) -> Result<()> {
    let (Some(k), Some(g)) = (lib.get(keep)?, lib.get(gone)?) else { return Ok(()) };
    lib.move_version(keep, gone)?;
    let pc = k.platform.as_deref().is_none_or(|p| p.trim().is_empty() || p.contains("PC"));
    if k.source != Source::Custom || !health::store(&k).is_empty() {
        return Ok(());
    }
    for store in Store::ALL {
        let links = lib.store_links(store.name())?;
        if let Some((sid, _)) = links.iter().find(|(_, id)| **id == gone) {
            let platform = g.platform.clone().filter(|_| store.console_id(sid));
            if !platform.as_deref().map_or(pc, |p| on_console(&k, p)) {
                return Ok(());
            }
            lib.link_store(store.name(), sid, keep)?;
            let link = g.exe.clone().filter(|e| !g.installed && e.contains("://"));
            let sg = StoreGame {
                id: sid.clone(),
                name: g.name,
                installed: g.installed,
                install_dir: g.install_dir,
                exe: g.exe.filter(|_| g.installed),
                args: g.args,
                work_dir: g.work_dir,
                open: link,
                playtime_min: None,
                last_played: None,
                platform,
                subscription: false,
            };
            follow(lib, store, &k, &sg)?;
            return Ok(());
        }
    }
    Ok(())
}

/// Sets the row's installed state and folder from the store. A working exe of the user's (not empty, a link
/// or a missing file) keeps its launch and stays installed, so custom setups survive.
fn follow(lib: &Library, store: Store, g: &Game, sg: &StoreGame) -> Result<bool> {
    let cur = g.exe.as_deref().unwrap_or("").trim();
    if store.console_id(&sg.id) {
        // Only the store, playtime and last played date: how it starts (an emulator, say) is the user's.
        let changed = lib.set_store_state(g.id, store.name(), g.installed && !cur.is_empty(), None, None)?;
        return Ok(changed | raise(lib, g, sg)?);
    }
    // Xbox games only start reliably through Windows, so a scanner's exe inside the package goes too.
    let packaged = store == Store::Xbox && sg.install_dir.as_deref().is_some_and(|d| health::is_inside(cur, d));
    let replaceable = cur.is_empty() || cur.contains("://") || packaged || gone(cur);
    let uri = sg.open.clone().unwrap_or_else(|| store.open_uri(&sg.id));
    let launch = match (&sg.exe, replaceable) {
        (_, false) => None,
        (Some(exe), true) if sg.installed => Some((exe.as_str(), sg.args.as_deref(), sg.work_dir.as_deref())),
        (_, true) => Some((uri.as_str(), None, None)),
    };
    let installed = sg.installed || (g.installed && !replaceable);
    let changed = lib.set_store_state(g.id, store.name(), installed, sg.install_dir.as_deref().filter(|_| sg.installed), launch)?;
    Ok(changed | raise(lib, g, sg)?)
}

/// The exe is missing, and not just on a drive that isn't connected right now.
fn gone(exe: &str) -> bool {
    let p = Path::new(exe);
    !p.is_file() && (!p.is_absolute() || p.ancestors().last().is_some_and(Path::is_dir))
}

/// Playtime and the last played date only go up.
fn raise(lib: &Library, g: &Game, sg: &StoreGame) -> Result<bool> {
    let more = sg.playtime_min.filter(|m| *m > g.playtime_min).map_or(Ok(false), |m| lib.raise_playtime(g.id, m))?;
    let later = sg.last_played.filter(|t| *t > g.last_played).map_or(Ok(false), |t| lib.raise_last_played(g.id, t))?;
    Ok(more | later)
}

/// Linked rows the scan no longer has (uninstalled while signed out, say) go back to Install,
/// unless they start with a working exe. Returns how many changed.
pub fn missing(lib: &Library, store: Store, games: &[StoreGame]) -> Result<usize> {
    let mut n = 0;
    for (sid, id) in lib.store_links(store.name())? {
        if store.console_id(&sid) || games.iter().any(|g| store.same_id(&g.id, &sid)) {
            continue;
        }
        let Some(g) = lib.get(id)?.filter(|g| g.installed) else { continue };
        if g.exe.as_deref().is_some_and(|e| Path::new(e.trim()).is_file()) {
            continue;
        }
        n += follow(lib, store, &g, &StoreGame { id: sid, ..Default::default() })? as usize;
    }
    Ok(n)
}

/// Visible PC games on Steam by name (editions stay apart), and whether one is installed.
fn on_steam(lib: &Library) -> Result<HashMap<String, bool>> {
    let mut out = HashMap::new();
    for g in lib.all()? {
        let pc = g.platform.as_deref().is_none_or(|p| p.trim().is_empty() || p.contains("PC"));
        let key = health::numeral_key(&g.name);
        if pc && !g.hidden && health::store(&g) == "Steam" && !key.is_empty() {
            *out.entry(key).or_default() |= g.installed;
        }
    }
    Ok(out)
}

/// Ubisoft Connect only: new games that are also on Steam, which syncs leave alone (the review still offers them).
pub fn leave_to_steam(lib: &Library, store: Store, plan: &mut Vec<Planned>) -> Result<()> {
    if store == Store::Ubisoft {
        let steam = on_steam(lib)?;
        plan.retain(|p| p.m != Match::New || !steam.contains_key(&health::numeral_key(&p.game.name)));
    }
    Ok(())
}

/// Ubisoft Connect only: hides copies of games that are also on Steam, but not the only installed copy. Once per
/// game, so one shown again stays; `chosen` (store ids the user just imported) stay too. Returns how many it hid.
pub fn steam_first(lib: &Library, store: Store, chosen: &[String]) -> Result<usize> {
    if store != Store::Ubisoft {
        return Ok(0);
    }
    let (steam, mut n) = (on_steam(lib)?, 0);
    for (sid, id) in lib.store_links(store.name())? {
        let Some(g) = lib.get(id)? else { continue };
        let Some(&installed) = steam.get(&health::numeral_key(&g.name)) else { continue };
        let keep = g.hidden || chosen.contains(&sid);
        if !keep && g.installed && !installed {
            continue;
        }
        if lib.first_time(&format!("steam_first:{}:{sid}", store.key()))? && !keep {
            lib.set_hidden(id, true)?;
            n += 1;
        }
    }
    Ok(n)
}

pub fn hid_text(store: Store, n: usize) -> String {
    let what = if n == 1 { "1 game" } else { &format!("{n} games") };
    format!("{}: hid {what} you also have on Steam (see the Hidden filter).", store.name())
}

/// Decisions given in the review dialog, by store game id.
pub fn decided(map: &HashMap<String, Decision>) -> impl Fn(&Planned) -> Option<Decision> + '_ {
    move |p| map.get(&p.game.id).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_exe_on_a_disconnected_drive_is_kept() {
        let tmp = std::env::temp_dir();
        assert!(gone(&tmp.join("gamut-no-such.exe").display().to_string()));
        assert!(gone("game.exe"));
        if let Some(d) = ('Q'..='Z').map(|c| format!("{c}:\\")).find(|d| !Path::new(d).exists()) {
            assert!(!gone(&format!("{d}Games\\x.exe")));
        }
    }

    #[test]
    fn steam_comes_before_ubisoft() {
        let (mut lib, dir) = tmp_lib("steam-first");
        let steam = |lib: &mut Library, name: &str, installed: bool| {
            let mut g = Game::new_custom(name.into(), None);
            g.installed = installed;
            let id = lib.add_custom(&g).unwrap();
            lib.set_store_state(id, "Steam", installed, None, None).unwrap();
            id
        };
        for (name, installed) in [("Watch_Dogs® 2", false), ("Chosen", false), ("Played Here", false), ("Both", true), ("Game Deluxe Edition", false)] {
            steam(&mut lib, name, installed);
        }
        let sg = |id: &str, name: &str, installed: bool| StoreGame {
            id: id.into(),
            name: name.into(),
            installed,
            exe: installed.then(|| format!("uplay://launch/{id}/0")),
            ..Default::default()
        };
        let games = [sg("1", "WATCH_DOGS 2", false), sg("2", "Chosen", false), sg("3", "Played Here", true), sg("4", "Both", true), sg("5", "Game", false)];

        // A sync neither imports new ones that are on Steam nor reports them; other editions wait for the review.
        let mut p = plan(&lib, Store::Ubisoft, &games).unwrap();
        assert!(p.iter().all(|p| !p.is_clear()));
        leave_to_steam(&lib, Store::Ubisoft, &mut p).unwrap();
        assert_eq!(p.iter().map(|p| p.game.id.as_str()).collect::<Vec<_>>(), ["5"]);

        // As if imported earlier, then found on Steam.
        let p = plan(&lib, Store::Ubisoft, &games).unwrap();
        apply(&mut lib, Store::Ubisoft, &p, |_| Some(Decision::Import)).unwrap();
        let links = lib.store_links(Store::Ubisoft.name()).unwrap();
        let hidden = |lib: &Library| {
            let mut v: Vec<&str> = links.iter().filter(|(_, id)| lib.get(**id).unwrap().unwrap().hidden).map(|(s, _)| s.as_str()).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(steam_first(&lib, Store::Ubisoft, &["2".into()]).unwrap(), 2);
        assert_eq!(hidden(&lib), ["1", "4"]);
        // Shown again by the user: stays, and so does the chosen one.
        lib.set_hidden(links["1"], false).unwrap();
        assert_eq!(steam_first(&lib, Store::Ubisoft, &[]).unwrap(), 0);
        // No longer the only installed copy.
        lib.set_store_state(links["3"], Store::Ubisoft.name(), false, None, None).unwrap();
        assert_eq!(steam_first(&lib, Store::Ubisoft, &[]).unwrap(), 1);
        assert_eq!(hidden(&lib), ["3", "4"]);
        assert_eq!(steam_first(&lib, Store::Gog, &[]).unwrap(), 0);
        assert!(lib.all().unwrap().iter().filter(|g| health::store(g) == "Steam").all(|g| !g.hidden));
        drop(lib);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn tmp_lib(name: &str) -> (Library, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("gamut-stores-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Library::open(&dir.join("t.db")).unwrap(), dir)
    }

    fn sg(id: &str, name: &str) -> StoreGame {
        StoreGame { id: id.into(), name: name.into(), ..Default::default() }
    }

    #[test]
    fn plans_links_doubts_and_new() {
        let (mut lib, dir) = tmp_lib("plan");
        // A Playnite-imported GOG row (link in its launch), a same-name row, an unrelated one.
        let pn = lib.add_custom(&Game::new_custom("Dredge".into(), Some("goggalaxy://openGameView/17".into()))).unwrap();
        let same = lib.add_custom(&Game::new_custom("SOMA™".into(), Some(r"D:\x\soma.exe".into()))).unwrap();
        lib.add_custom(&Game::new_custom("Other".into(), Some("goggalaxy://openGameView/170".into()))).unwrap();
        let games = [sg("17", "DREDGE"), sg("18", "SOMA"), sg("19", "MDK")];
        let p = plan(&lib, Store::Gog, &games).unwrap();
        let ms: Vec<_> = p.iter().map(|p| p.m.clone()).collect();
        assert_eq!(ms, [Match::Exact(pn), Match::Doubt(vec![same]), Match::New]);

        // Nothing decided: only the exact one is applied (to not installed, with the Galaxy link).
        let r = apply(&mut lib, Store::Gog, &p, |_| None).unwrap();
        assert_eq!(r, Applied { added: 0, updated: 1, skipped: 0, pending: 2 });
        let g = lib.get(pn).unwrap().unwrap();
        assert_eq!((g.installed, g.store.as_deref(), g.exe.as_deref()), (false, Some("GOG"), Some("goggalaxy://openGameView/17")));

        // Decide: SOMA is the existing row (its working exe stays), MDK skipped.
        let dec: HashMap<String, Decision> = [("18".to_string(), Decision::Link(same)), ("19".to_string(), Decision::Skip)].into();
        apply(&mut lib, Store::Gog, &p, decided(&dec)).unwrap();
        let again = plan(&lib, Store::Gog, &games).unwrap();
        assert_eq!(again.iter().map(|p| p.m.clone()).collect::<Vec<_>>(), [Match::Linked(pn), Match::Linked(same)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_and_follows_install() {
        let (mut lib, dir) = tmp_lib("import");
        let exe = dir.join("game.exe");
        std::fs::write(&exe, b"").unwrap();
        let mut g = sg("5", "MDK");
        let p = plan(&lib, Store::Gog, &[g.clone()]).unwrap();
        apply(&mut lib, Store::Gog, &p, |_| Some(Decision::Import)).unwrap();
        let id = lib.store_links("GOG").unwrap()["5"];
        let row = lib.get(id).unwrap().unwrap();
        assert_eq!((row.installed, row.exe.as_deref()), (false, Some("goggalaxy://openGameView/5")));
        // Installed in Galaxy: the next sync points it at the exe.
        (g.installed, g.exe, g.install_dir) = (true, Some(exe.display().to_string()), Some(dir.display().to_string()));
        let p = plan(&lib, Store::Gog, &[g]).unwrap();
        assert_eq!(apply(&mut lib, Store::Gog, &p, |_| None).unwrap().updated, 1);
        let row = lib.get(id).unwrap().unwrap();
        assert_eq!((row.installed, row.exe), (true, Some(exe.display().to_string())));
        // Gone from the scan: kept while its exe works, else back to Install.
        assert_eq!(missing(&lib, Store::Gog, &[]).unwrap(), 0);
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(missing(&lib, Store::Gog, &[]).unwrap(), 1);
        let row = lib.get(id).unwrap().unwrap();
        assert!(row.needs_install() && row.install_dir.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn steam_stores_and_consoles_are_only_pointed_out() {
        let (lib, dir) = tmp_lib("also");
        let add = |name: &str, store: &str, platform: &str| {
            let mut g = Game::new_custom(name.into(), None);
            g.platform = (!platform.is_empty()).then(|| platform.into());
            g.id = lib.add_custom(&g).unwrap();
            lib.update_user_fields(&g).unwrap();
            let id = g.id;
            if !store.is_empty() {
                lib.set_store_state(id, store, false, None, None).unwrap();
            }
            id
        };
        let plain = add("Alan Wake II", "", "");
        let gog = add("Dishonored", "GOG", "PC (Windows)");
        add("Hades", "", "Nintendo Switch");
        let games = [sg("a", "Alan Wake 2"), sg("d", "Dishonored - Definitive Edition"), sg("h", "Hades")];
        let p = plan(&lib, Store::Epic, &games).unwrap();
        let got: Vec<_> = p.iter().map(|p| (p.m.clone(), p.also.clone())).collect();
        assert_eq!(got, [(Match::Doubt(vec![plain]), vec![]), (Match::New, vec![gog]), (Match::New, vec![])]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn xbox_rows_match_by_package() {
        let (mut lib, dir) = tmp_lib("xbox");
        let mut g = Game::new_custom("Minecraft".into(), None);
        g.id = lib.add_custom(&g).unwrap();
        // A Playnite import: "Microsoft Store", no launch, an old version's folder.
        let old = r"C:\Program Files\WindowsApps\Microsoft.MinecraftUWP_1.21.0.0_x64__8wekyb3d8bbwe";
        lib.set_store_state(g.id, "Microsoft Store", false, Some(old), Some(("", None, None))).unwrap();
        let (id, exe) = ("Microsoft.MinecraftUWP_8wekyb3d8bbwe", r"shell:AppsFolder\Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game");
        let content = dir.join("Minecraft for Windows").join("Content");
        std::fs::create_dir_all(&content).unwrap();
        let real = content.join("Minecraft.Windows.exe");
        std::fs::write(&real, b"").unwrap();
        let mc = StoreGame { installed: true, exe: Some(exe.into()), install_dir: Some(content.display().to_string()), ..sg(id, "Minecraft for Windows") };
        let p = plan(&lib, Store::Xbox, std::slice::from_ref(&mc)).unwrap();
        assert_eq!(p[0].m, Match::Exact(g.id));
        assert!(Store::Xbox.launches(id, exe) && !Store::Xbox.launches("Microsoft.Minecraft_8wekyb3d8bbwe", exe));
        apply(&mut lib, Store::Xbox, &p, |_| None).unwrap();
        let row = lib.get(g.id).unwrap().unwrap();
        assert_eq!((row.installed, row.exe.as_deref(), row.store.as_deref()), (true, Some(exe), Some("Xbox")));
        lib.delete(g.id).unwrap();
        lib.unskip_store("Xbox").unwrap();

        // With a scanned copy too, the user picks; its exe inside the package gives way to the app launch.
        g.id = lib.add_custom(&g).unwrap();
        lib.set_store_state(g.id, "Microsoft Store", false, Some(old), Some(("", None, None))).unwrap();
        let scanned = lib.add_custom(&Game::new_custom("Minecraft for Windows".into(), Some(real.display().to_string()))).unwrap();
        let p = plan(&lib, Store::Xbox, std::slice::from_ref(&mc)).unwrap();
        assert_eq!(p[0].m, Match::Doubt(vec![g.id, scanned]));
        apply(&mut lib, Store::Xbox, &p, |_| Some(Decision::Link(scanned))).unwrap();
        let row = lib.get(scanned).unwrap().unwrap();
        assert_eq!((row.installed, row.exe.as_deref()), (true, Some(exe)));
        g.id = scanned;
        // Another spelling of the id is still the same game.
        let odd = StoreGame { id: id.to_uppercase(), ..mc.clone() };
        let p = plan(&lib, Store::Xbox, std::slice::from_ref(&odd)).unwrap();
        assert_eq!((&p[0].m, p[0].game.id.as_str()), (&Match::Linked(scanned), id));
        assert_eq!(missing(&lib, Store::Xbox, &[odd]).unwrap(), 0);
        // Uninstalled: back to Install, through the Store.
        assert_eq!(missing(&lib, Store::Xbox, &[]).unwrap(), 1);
        let row = lib.get(g.id).unwrap().unwrap();
        assert!(row.needs_install() && row.exe.is_some_and(|e| e.starts_with("ms-windows-store://")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn console_games_keep_their_own_launch() {
        let (mut lib, dir) = tmp_lib("console");
        let x360 = "Microsoft Xbox 360";
        let add = |name: &str, exe: Option<&str>, platform: &str| {
            let mut g = Game::new_custom(name.into(), exe.map(String::from));
            g.platform = Some(platform.into());
            g.id = lib.add_custom(&g).unwrap();
            lib.update_user_fields(&g).unwrap();
            g.id
        };
        // The emulator's drive can be unplugged: its path must survive.
        let xenia = r"Q:\gone\xenia.exe";
        let forza = add("Forza Motorsport 2", Some(xenia), x360);
        let banjo = add("Banjo-Kazooie Xbox 360", None, x360);
        let halo = add("Halo 3 (Xbox 360)", None, x360);
        add("Minecraft", None, "PC (Windows)");
        let game = |id: &str, name: &str| StoreGame { platform: Some(x360.into()), playtime_min: Some(60), ..sg(id, name) };
        let games = [
            game("CONSOLE_1", "Forza Motorsport 2"),
            game("CONSOLE_2", "Banjo-Kazooie"),
            game("CONSOLE_3", "Halo 3"),
            game("CONSOLE_4", "Minecraft"),
            game("CONSOLE_5", "Forza Motorsport 2 Deluxe Edition"),
        ];
        let p = plan(&lib, Store::Xbox, &games).unwrap();
        let got: Vec<_> = p.iter().map(|p| (p.m.clone(), p.also.clone())).collect();
        let doubt = |id| (Match::Doubt(vec![id]), vec![]);
        assert_eq!(got, [doubt(forza), doubt(banjo), doubt(halo), (Match::New, vec![]), (Match::New, vec![forza])]);

        lib.skip_store_game("Xbox", "CONSOLE_9").unwrap();
        assert!(!consoles_wanted(&lib, Store::Xbox).unwrap());
        apply(&mut lib, Store::Xbox, &p[..4], |p| Some(if let Match::Doubt(v) = &p.m { Decision::Link(v[0]) } else { Decision::Import })).unwrap();
        assert!(consoles_wanted(&lib, Store::Xbox).unwrap());
        let links = lib.store_links("Xbox").unwrap();
        let row = |id| lib.get(id).unwrap().unwrap();
        let f = row(forza);
        assert_eq!((f.installed, f.exe.as_deref(), f.store.as_deref(), f.playtime_min), (true, Some(xenia), Some("Xbox"), 60));
        let m = row(links["CONSOLE_4"]);
        assert_eq!((m.installed, m.exe.as_deref(), m.platform.as_deref()), (false, None, Some(x360)));
        assert!(!m.needs_install() && !row(banjo).needs_install());
        // Signed out: nothing changes.
        assert_eq!(missing(&lib, Store::Xbox, &[]).unwrap(), 0);
        assert_eq!(row(forza).exe.as_deref(), Some(xenia));
        // A console link never moves to a PC row.
        let pc = lib.add_custom(&Game::new_custom("Minecraft".into(), None)).unwrap();
        lib.set_versions(None, Some(links["CONSOLE_4"]), &[links["CONSOLE_4"], forza]).unwrap();
        take_over(&lib, pc, links["CONSOLE_4"]).unwrap();
        let g = lib.versions().unwrap().into_values().next().unwrap();
        assert_eq!((g.main, g.games.contains(&pc), g.games.contains(&links["CONSOLE_4"])), (Some(pc), true, false), "takes its place among the versions");
        assert_eq!(lib.store_links("Xbox").unwrap()["CONSOLE_4"], links["CONSOLE_4"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn playnite_ids_link_console_rows() {
        let (mut lib, dir) = tmp_lib("psn");
        let (ps4, ps5) = ("Sony PlayStation 4", "Sony PlayStation 5");
        let add = |name: &str, platform: &str, pid: &str, exe: Option<&str>| {
            let mut g = Game::new_custom(name.into(), exe.map(String::from));
            (g.platform, g.store, g.playnite_id) = (Some(platform.into()), Some("PlayStation".into()), Some(pid.into()));
            (g.installed, g.playtime_min) = (exe.is_some(), 100);
            g
        };
        // Same name on both consoles, a renamed row, one with the id but another store, and one Playnite has no id for.
        let mut moved = add("Moved", ps4, "D", None);
        moved.store = Some("Epic".into());
        let rows = [add("Stray", ps5, "A", None), add("Stray", ps4, "B", None), add("My name", ps4, "C", None), moved, add("Bloodborne", ps4, "E", None)];
        lib.import_playnite(&rows).unwrap();
        let id = |pid: &str| lib.all().unwrap().iter().find(|g| g.playnite_id.as_deref() == Some(pid)).unwrap().id;
        let known: HashMap<String, String> = [("a", "PPSA1"), ("b", "CUSA1"), ("c", "CUSA2"), ("d", "CUSA3")].map(|(a, b)| (a.into(), b.into())).into();
        let game = |id: &str, name: &str, p: &str, min| StoreGame { platform: Some(p.into()), playtime_min: min, ..sg(id, name) };
        let games = [
            game("CUSA1", "Stray", ps4, Some(50)),
            game("PPSA1", "Stray", ps5, Some(500)),
            game("CUSA2", "Control", ps4, None),
            game("CUSA3", "Moved", ps4, None),
            game("CUSA4", "Bloodborne", ps4, None),
            game("CUSA5", "Journey", ps4, None),
            game("CUSA6", "JOURNEY", ps4, None),
            game("PPSA6", "Journey", ps5, None),
        ];
        let p = plan_with(&lib, Store::PlayStation, &games, &known).unwrap();
        let got: Vec<_> = p.iter().map(|p| (p.m.clone(), p.is_clear())).collect();
        let exact = |pid| (Match::Exact(id(pid)), false);
        let moved = p[3].m == Match::New && p[3].also == [id("D")];
        assert!(moved, "{:?}", p[3]);
        assert_eq!(got[..3], [exact("B"), exact("A"), exact("C")]);
        assert_eq!(got[4..], [(Match::Doubt(vec![id("E")]), false), (Match::New, true), (Match::New, false), (Match::New, true)]);
        // Without Playnite: same name on the same console, for the user to check.
        let q = plan_with(&lib, Store::PlayStation, &games[..3], &HashMap::new()).unwrap();
        assert_eq!(q.iter().map(|p| p.m.clone()).collect::<Vec<_>>(), [Match::Doubt(vec![id("B")]), Match::Doubt(vec![id("A")]), Match::New]);

        // PlayStation Plus: only games that aren't linked or matched by id can be left out.
        let plus: Vec<StoreGame> = games.iter().map(|g| StoreGame { subscription: true, ..g.clone() }).collect();
        let left: Vec<_> = plan_with(&lib, Store::PlayStation, &plus, &known).unwrap().iter().map(|p| p.can_leave_out()).collect();
        assert_eq!(left, [false, false, false, true, true, true, true, true]);
        assert!(p.iter().all(|p| !p.can_leave_out()));

        let ids = (id("A"), id("B"), id("C"));
        apply(&mut lib, Store::PlayStation, &p, |p| p.is_clear().then_some(Decision::Import)).unwrap();
        let row = |id| lib.get(id).unwrap().unwrap();
        // Playtime only goes up, and names stay the user's.
        assert_eq!((row(ids.0).playtime_min, row(ids.1).playtime_min, row(ids.2).name.as_str()), (500, 100, "My name"));
        assert!(!row(ids.0).installed && row(ids.0).exe.is_none() && !row(ids.0).needs_install());
        assert!(consoles_wanted(&lib, Store::PlayStation).unwrap());
        // The other region's version now has the imported one as a look-alike.
        let links = lib.store_links("PlayStation").unwrap();
        let again = plan_with(&lib, Store::PlayStation, &games[6..7], &known).unwrap();
        assert_eq!((again[0].m.clone(), again[0].also.clone()), (Match::New, vec![links["CUSA5"]]));
        assert_eq!(missing(&lib, Store::PlayStation, &[]).unwrap(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn last_played_only_moves_forward() {
        let dir = std::env::temp_dir().join(format!("gamut-played-{}-{}", std::process::id(), crate::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("library.db")).unwrap();
        let ps5 = "Sony PlayStation 5";
        let mut emu = Game::new_custom("Emulated".into(), Some("emu.exe".into()));
        (emu.platform, emu.args) = (Some(ps5.into()), Some("rom".into()));
        let emu = lib.add_custom(&emu).unwrap();
        // Two regions of the same game, and a PC game.
        for id in ["PPSA1", "PPSA2"] {
            lib.link_store("PlayStation", id, emu).unwrap();
        }
        let pc = lib.add_custom(&Game::new_custom("On PC".into(), None)).unwrap();
        lib.link_store("Xbox", "Pc_x", pc).unwrap();
        let mut sync = |store, id: &str, played, min| {
            let platform = (store == Store::PlayStation).then(|| ps5.to_string());
            let g = StoreGame { last_played: played, playtime_min: min, platform, ..sg(id, "Any") };
            let p = plan(&lib, store, &[g]).unwrap();
            let n = apply(&mut lib, store, &p, |_| None).unwrap().updated;
            let id = if store == Store::Xbox { pc } else { emu };
            let g = lib.get(id).unwrap().unwrap();
            (n, g.last_played, g.playtime_min)
        };
        let ps = Store::PlayStation;
        sync(ps, "PPSA1", None, Some(100));
        // A new date alone is a change, so the library reloads; an older or missing one isn't.
        assert_eq!(sync(ps, "PPSA1", Some(5000), None), (1, 5000, 100));
        assert_eq!(sync(ps, "PPSA2", Some(4000), None), (0, 5000, 100));
        assert_eq!(sync(ps, "PPSA1", None, Some(50)), (0, 5000, 100));
        assert_eq!(sync(ps, "PPSA2", Some(6000), Some(200)), (1, 6000, 200));
        sync(Store::Xbox, "Pc_x", None, None);
        assert_eq!(sync(Store::Xbox, "Pc_x", Some(7000), None), (1, 7000, 0));
        // Both ids in one sync, the older date last.
        let g = |id: &str, t| StoreGame { last_played: Some(t), platform: Some(ps5.into()), ..sg(id, "Any") };
        let p = plan(&lib, ps, &[g("PPSA1", 9000), g("PPSA2", 8000), g("PPSA3", 9999)]).unwrap();
        apply(&mut lib, ps, &p, |_| None).unwrap();
        let e = lib.get(emu).unwrap().unwrap();
        assert_eq!((e.last_played, e.exe.as_deref(), e.args.as_deref(), e.play_count), (9000, Some("emu.exe"), Some("rom"), 0));
        assert!(lib.raise_last_played(emu, 9001).unwrap() && !lib.raise_last_played(emu, 9000).unwrap(), "a stale copy can't move it back");
        // An imported game starts with its date.
        let p = plan(&lib, ps, &[g("PPSA4", 3000)]).unwrap();
        apply(&mut lib, ps, &p, |_| Some(Decision::Import)).unwrap();
        let id = lib.store_links("PlayStation").unwrap()["PPSA4"];
        assert_eq!(lib.get(id).unwrap().unwrap().last_played, 3000);
        drop(lib);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ignores_odd_played_dates() {
        let at = |s: &str| super::super::played_at(&s.into());
        assert_eq!(at("2020-01-02T03:04:05.0388342Z"), Some(1577934245));
        for s in ["", "2020", "0001-01-01T00:00:00Z", "1753-01-01T00:00:00Z", "1999-12-31T23:59:59Z", "2999-01-01T00:00:00Z"] {
            assert_eq!(at(s), None, "{s}");
        }
        assert_eq!(super::super::played_at(&serde_json::Value::Null), None);
    }

    /// Dry run of the Xbox import: `GAMUT_TEST_DB=<copy of library.db> cargo test -p gamut-core -- --ignored xbox_dry_run --nocapture`
    #[test]
    #[ignore]
    fn xbox_dry_run() {
        let lib = Library::open(Path::new(&std::env::var("GAMUT_TEST_DB").unwrap())).unwrap();
        // GAMUT_TEST_DATA: a folder with an xbox-games.json and an xbox.json without a token (no requests).
        let data = std::env::var("GAMUT_TEST_DATA").unwrap_or_default();
        for p in plan(&lib, Store::Xbox, &Store::Xbox.scan(Path::new(&data)).unwrap()).unwrap() {
            let names: Vec<_> = match &p.m {
                Match::Linked(id) | Match::Exact(id) => vec![*id],
                Match::Doubt(v) => v.clone(),
                Match::New => p.also.clone(),
            };
            let names: Vec<_> = names.iter().filter_map(|id| lib.get(*id).unwrap()).map(|g| format!("{} {} [{}]", g.id, g.name, health::store(&g))).collect();
            println!("{:?} {} {names:?}", p.m, p.game.name);
        }
    }

    #[test]
    fn removed_copies_stay_removed() {
        let (mut lib, dir) = tmp_lib("removed");
        let mut games = [sg("a", "Alan Wake 2"), sg("b", "Control")];
        games[0].open = Some("com.epicgames.launcher://apps/a".into());
        let p = plan(&lib, Store::Epic, &games).unwrap();
        apply(&mut lib, Store::Epic, &p, |_| Some(Decision::Import)).unwrap();
        let links = lib.store_links("Epic").unwrap();
        let keep = lib.add_custom(&Game::new_custom("Alan Wake II".into(), None)).unwrap();

        // The kept row becomes the Epic game.
        take_over(&lib, keep, links["a"]).unwrap();
        lib.delete(links["a"]).unwrap();
        let g = lib.get(keep).unwrap().unwrap();
        assert_eq!((g.store.as_deref(), g.exe.as_deref()), (Some("Epic"), games[0].open.as_deref()));
        // Plainly removed: skipped from then on.
        lib.delete(links["b"]).unwrap();
        let p = plan(&lib, Store::Epic, &games).unwrap();
        assert_eq!(p.iter().map(|p| p.m.clone()).collect::<Vec<_>>(), [Match::Linked(keep)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Dry run against a copy of a real library: `GAMUT_TEST_DB=C:/t/ach/lib.db cargo test -p gamut-core -- --ignored gog_dry_run --nocapture`
    #[test]
    #[ignore]
    fn gog_dry_run() {
        let lib = Library::open(Path::new(&std::env::var("GAMUT_TEST_DB").unwrap())).unwrap();
        let games = Store::Gog.scan(Path::new(".")).unwrap();
        let p = plan(&lib, Store::Gog, &games).unwrap();
        let count = |f: fn(&Match) -> bool| p.iter().filter(|p| f(&p.m)).count();
        println!("{} GOG games: linked {}, exact {}, doubts {}, new {}", p.len(), count(|m| matches!(m, Match::Linked(_))),
            count(|m| matches!(m, Match::Exact(_))), count(|m| matches!(m, Match::Doubt(_))), count(|m| *m == Match::New));
        for x in p.iter().filter(|p| !matches!(p.m, Match::Exact(_) | Match::Linked(_))) {
            println!("  {:?} {}", x.m, x.game.name);
        }
        for x in p.iter().filter(|p| p.game.installed) {
            println!("  installed: {} {:?} {:?}", x.game.name, x.game.exe, x.game.args);
        }
    }
}
