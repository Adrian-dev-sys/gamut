//! Matching a store's games to library rows, and applying the user's choices.
//! Rows are only ever linked by id (an earlier link, or the store link in a Playnite import);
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

/// What each store game is in the library. Games the user skipped are left out.
pub fn plan(lib: &Library, store: Store, games: &[StoreGame]) -> Result<Vec<Planned>> {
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
        let mut hits: Vec<i64> = free
            .iter()
            .filter(|(g, k)| (!n.is_empty() && *k == n) || g.folder().is_some_and(|f| same_dir(&f.to_string_lossy(), dir)))
            .map(|(g, _)| g.id)
            .collect();
        let launches = |g: &&&Game| store.launches(&sg.id, &format!("{} {}", g.exe.as_deref().unwrap_or(""), g.args.as_deref().unwrap_or("")));
        let m = if let Some(id) = links.get(&sg.id).filter(|id| exists(id)) {
            Match::Linked(*id)
        } else if let Some(g) = unlinked.iter().find(launches) {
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
        let mut also = Vec::new();
        if m == Match::New {
            let k = health::loose_key(&sg.name);
            also.extend(loose.iter().filter(|(_, x)| !k.is_empty() && *x == k).map(|(id, _)| *id));
        }
        out.push(Planned { game: sg.clone(), m, also });
    }
    Ok(out)
}

/// Applies the plan: linked and exact rows follow the store; `decide` answers doubts and new games
/// (None leaves them pending).
pub fn apply(lib: &mut Library, store: Store, plan: &[Planned], decide: impl Fn(&Planned) -> Option<Decision>) -> Result<Applied> {
    let mut out = Applied::default();
    for p in plan {
        let d = match &p.m {
            Match::Linked(id) | Match::Exact(id) => Some(Decision::Link(*id)),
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
                let g = lib.get(id)?.unwrap_or(g);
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
/// PC game without a store. (Links left on the removed row are skipped by `Library::delete`.)
pub fn take_over(lib: &Library, keep: i64, gone: i64) -> Result<()> {
    let (Some(k), Some(g)) = (lib.get(keep)?, lib.get(gone)?) else { return Ok(()) };
    let pc = k.platform.as_deref().is_none_or(|p| p.trim().is_empty() || p.contains("PC"));
    if k.source != Source::Custom || !health::store(&k).is_empty() || !pc {
        return Ok(());
    }
    for store in Store::ALL {
        let links = lib.store_links(store.name())?;
        if let Some((sid, _)) = links.iter().find(|(_, id)| **id == gone) {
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
    // Xbox games only start reliably through Windows, so a scanner's exe inside the package goes too.
    let packaged = store == Store::Xbox && sg.install_dir.as_deref().is_some_and(|d| health::is_inside(cur, d));
    let replaceable = cur.is_empty() || cur.contains("://") || packaged || !Path::new(cur).is_file();
    let uri = sg.open.clone().unwrap_or_else(|| store.open_uri(&sg.id));
    let launch = match (&sg.exe, replaceable) {
        (_, false) => None,
        (Some(exe), true) if sg.installed => Some((exe.as_str(), sg.args.as_deref(), sg.work_dir.as_deref())),
        (_, true) => Some((uri.as_str(), None, None)),
    };
    let installed = sg.installed || (g.installed && !replaceable);
    let mut changed = lib.set_store_state(g.id, store.name(), installed, sg.install_dir.as_deref().filter(|_| sg.installed), launch)?;
    if let Some(m) = sg.playtime_min.filter(|m| *m > g.playtime_min) {
        changed |= lib.raise_playtime(g.id, m)?;
    }
    Ok(changed)
}

/// Linked rows the scan no longer has (uninstalled while signed out, say) go back to Install,
/// unless they start with a working exe. Returns how many changed.
pub fn missing(lib: &Library, store: Store, games: &[StoreGame]) -> Result<usize> {
    let mut n = 0;
    for (sid, id) in lib.store_links(store.name())? {
        if games.iter().any(|g| store.same_id(&g.id, &sid)) {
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

/// Decisions given in the review dialog, by store game id.
pub fn decided(map: &HashMap<String, Decision>) -> impl Fn(&Planned) -> Option<Decision> + '_ {
    move |p| map.get(&p.game.id).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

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
