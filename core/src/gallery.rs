//! What a game looks like: image lists from JAST, Steam and IGDB, and a size-capped image cache. Docs: docs/gallery.md.
use crate::{igdb, jast, scrape, sync, Config, Game, Library, Source};
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Images kept on disk; the ones unseen for longest go first.
pub const CAP: u64 = 300 << 20;
const DAY: i64 = 86_400;
/// How IGDB calls the platform of Steam's games.
const PC: &str = "PC (Windows)";

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Image {
    /// Addresses: small (about 600 px wide) and full size.
    pub thumb: String,
    pub full: String,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct List {
    /// "JAST", "Steam" or "IGDB".
    pub source: String,
    pub images: Vec<Image>,
    /// What it was found for: another name, match and so on needs a new list.
    pub key: String,
    pub until: i64,
}

impl List {
    pub fn fresh(&self) -> bool {
        crate::now() < self.until
    }
}

pub fn dir(root: &Path) -> PathBuf {
    root.join("gallery")
}

static CLEARED: AtomicU64 = AtomicU64::new(0);

/// Changes whenever the folder was cleared, so nothing counts on its files any more.
pub fn cleared() -> u64 {
    CLEARED.load(Ordering::Relaxed)
}

pub(crate) fn set_cleared() {
    CLEARED.fetch_add(1, Ordering::Relaxed);
}

// ---------- finding them ----------

/// Where to look, in order.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// The JAST Store product the user picked; always first.
    Jast,
    /// The game's own Steam app, or the one its Steam link names.
    Steam(u32),
    /// A Steam game of that name, from the same year.
    SteamName,
    Igdb,
    /// The same title on another platform, if there's only one (or one from that year).
    IgdbAnywhere,
}

fn steps(g: &Game, igdb_id: Option<i64>) -> Vec<Step> {
    let link = g.links().iter().find_map(|l| steam_link(&l.url)).map(Step::Steam);
    let mut v: Vec<Step> = g.steam_appid().map(Step::Steam).into_iter().collect();
    if sync::console(g) || igdb_id.is_some_and(|i| i > 0) {
        v.push(Step::Igdb);
    }
    v.extend(link);
    // Not a Steam game: its own IGDB entry before a Steam game that only shares the name.
    if v.is_empty() && g.source == Source::Custom {
        v.extend([Step::Igdb, Step::SteamName]);
    }
    for s in [Step::Igdb, Step::IgdbAnywhere] {
        if !v.contains(&s) {
            v.push(s);
        }
    }
    v
}

fn steam_link(url: &str) -> Option<u32> {
    let rest = url.split_once("store.steampowered.com/app/")?.1;
    rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// The images for `games`: the game, then its other versions. The first with any wins.
/// None of them failing to load is ever taken for "no images".
fn search(games: &[Entry], mut look: impl FnMut(&Game, Step) -> Result<Vec<Image>>) -> Result<List> {
    let mut failed = None;
    for (g, igdb_id, jast) in games {
        for step in jast.as_ref().map(|_| Step::Jast).into_iter().chain(steps(g, *igdb_id)) {
            match look(g, step) {
                Ok(images) if !images.is_empty() => {
                    let source = match step {
                        Step::Jast => "JAST",
                        Step::Steam(_) | Step::SteamName => "Steam",
                        _ => "IGDB",
                    };
                    // A better source may work tomorrow.
                    let days = if failed.is_some() { 1 } else { 30 };
                    return Ok(List { source: source.into(), images, until: crate::now() + days * DAY, ..Default::default() });
                }
                Ok(_) => {}
                Err(e) => {
                    log::warn!("gallery of {} ({step:?}): {e:#}", g.name);
                    failed.get_or_insert(e);
                }
            }
        }
    }
    failed.map_or_else(|| Ok(List { until: crate::now() + 7 * DAY, ..Default::default() }), Err)
}

fn look(lib: &Library, cfg: &Config, g: &Game, step: Step) -> Result<Vec<Image>> {
    let year = g.release_date.as_deref().and_then(sync::release_year);
    let steam = |id| Ok::<_, anyhow::Error>(scrape::steam_details(id)?);
    let use_igdb = igdb::configured(cfg);
    let found = match step {
        Step::Jast => {
            let Some(code) = lib.jast_code(g.id)? else { return Ok(Vec::new()) };
            let shots = jast::product(&code)?.map(|p| p.art.shots).unwrap_or_default();
            return Ok(shots.into_iter().map(|u| Image { thumb: u.clone(), full: u }).collect());
        }
        Step::Steam(id) => return Ok(steam(id)?.map(|d| d.screenshots).unwrap_or_default()),
        Step::SteamName => {
            let Some(d) = scrape::steam_search(&g.name)?.map(steam).transpose()?.flatten() else { return Ok(Vec::new()) };
            let same = same_year(year, d.meta.release_date.as_deref().and_then(sync::release_year));
            return Ok(if same { d.screenshots } else { Vec::new() });
        }
        _ if !use_igdb => None,
        // Steam games keep no match of their own, unless the user picked one.
        Step::Igdb if g.source == Source::Steam => match lib.igdb_id(g.id)?.filter(|i| *i > 0) {
            Some(id) => igdb::game(cfg, id)?,
            None => sync::igdb_search(cfg, g, Some(PC), igdb::best)?,
        },
        Step::Igdb => sync::igdb_entry(lib, cfg, g)?,
        Step::IgdbAnywhere => sync::igdb_search(cfg, g, None, |name, _, year, games| igdb::exact(name, year, games))?,
    };
    Ok(found.map(|f| f.screenshots.iter().filter_map(|i| igdb_image(i)).collect()).unwrap_or_default())
}

/// Remakes share titles, so both years have to be close when they're known.
fn same_year(a: Option<i32>, b: Option<i32>) -> bool {
    a.zip(b).is_none_or(|(a, b)| (a - b).abs() <= 1)
}

fn igdb_image(id: &str) -> Option<Image> {
    let ok = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    ok.then(|| Image { thumb: igdb::thumb_url(id, false), full: igdb::hero_url(id) })
}

/// Steam's, IGDB's and JAST's image servers, over HTTPS.
pub(crate) fn allowed(url: &str) -> bool {
    let rest = url.strip_prefix("https://").unwrap_or("");
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host == "images.igdb.com" || host.ends_with(".steamstatic.com") && !host.contains(['@', ':', '\\']) || rest.starts_with("app.jaststore.com/media/image/")
}

// ---------- saved lists ----------

/// A game with its IGDB match and JAST pick.
type Entry = (Game, Option<i64>, Option<String>);

/// The game and its other versions, for `cached` and `fetch`.
fn load(lib: &Library, ids: &[i64]) -> Result<Vec<Entry>> {
    ids.iter().filter_map(|id| lib.get(*id).transpose()).map(|g| g.and_then(|g| Ok((lib.igdb_id(g.id)?, lib.jast_code(g.id)?, g))).map(|(i, j, g)| (g, i, j))).collect()
}

/// Everything a search depends on.
fn key(cfg: &Config, games: &[Entry]) -> String {
    let one = |(g, i, j): &Entry| (g.source.clone(), g.source_id.clone(), g.name.clone(), g.platform.clone(), g.release_date.clone(), g.links.clone(), *i, j.clone());
    format!("{} {:?}", igdb::configured(cfg), games.iter().map(one).collect::<Vec<_>>())
}

fn list_file(dir: &Path, id: i64) -> PathBuf {
    dir.join("lists").join(format!("{id}.json"))
}

/// The saved list of `ids[0]`, if it still fits. It may need a new search (`List::fresh`).
pub fn cached(dir: &Path, lib: &Library, cfg: &Config, ids: &[i64]) -> Option<List> {
    let text = std::fs::read(list_file(dir, *ids.first()?)).ok()?;
    let list: List = serde_json::from_slice(&text).ok()?;
    (list.key == key(cfg, &load(lib, ids).ok()?)).then_some(list)
}

/// Looks for images online and saves the list, also when there are none.
pub fn fetch(dir: &Path, lib: &Library, cfg: &Config, ids: &[i64]) -> Result<List> {
    let list = search(&load(lib, ids)?, |g, step| look(lib, cfg, g, step))?;
    save(dir, lib, cfg, ids, list)
}

/// Saves `ids[0]`'s list, without images from other servers.
pub fn save(dir: &Path, lib: &Library, cfg: &Config, ids: &[i64], mut list: List) -> Result<List> {
    // The search may have saved an IGDB match.
    let games = load(lib, ids)?;
    list.key = key(cfg, &games);
    list.images.retain(|i| allowed(&i.thumb) && allowed(&i.full));
    let (g, ..) = games.first().context("the game is gone")?;
    log::info!("gallery of {}: {} images{}", g.name, list.images.len(), if list.images.is_empty() { "".into() } else { format!(" from {}", list.source) });
    let file = list_file(dir, ids[0]);
    std::fs::create_dir_all(file.parent().context("no folder")?)?;
    write(&file, &serde_json::to_vec(&list)?)?;
    Ok(list)
}

/// Never leaves half a file under its real name.
fn write(file: &Path, bytes: &[u8]) -> Result<()> {
    static N: AtomicU64 = AtomicU64::new(0);
    let part = file.with_extension(format!("part{}", N.fetch_add(1, Ordering::Relaxed)));
    let done = std::fs::write(&part, bytes).and_then(|_| std::fs::rename(&part, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    Ok(done?)
}

// ---------- images ----------

/// Where an image is kept, whether it's there or not.
pub fn file(dir: &Path, url: &str) -> PathBuf {
    use sha2::Digest;
    let hash: String = sha2::Sha256::digest(url).iter().take(16).map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hash}.img"))
}

/// The image's file, downloaded if it isn't there. Using it makes it the newest.
pub fn image(dir: &Path, url: &str) -> Result<PathBuf> {
    let path = file(dir, url);
    if let Ok(f) = std::fs::File::options().write(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
        return Ok(path);
    }
    anyhow::ensure!(allowed(url), "not an image server Gamut uses");
    store(dir, &path, &crate::http::get_bytes(url)?)?;
    Ok(path)
}

/// The decoder fills what's missing from a JPEG with gray: its end marker has to follow the last scan's start.
fn whole(bytes: &[u8]) -> bool {
    let last = |marker: [u8; 2]| bytes.windows(2).rposition(|w| w == marker);
    !bytes.starts_with(&[0xff, 0xd8]) || last([0xff, 0xd9]) > last([0xff, 0xda])
}

fn store(dir: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    image::load_from_memory(bytes).context("not a readable image")?;
    anyhow::ensure!(whole(bytes), "the image is cut off");
    std::fs::create_dir_all(dir)?;
    write(path, bytes)
}

/// Deletes the images unseen for longest once there's more than `cap`, except `keep`.
pub fn prune(dir: &Path, cap: u64, keep: &HashSet<PathBuf>) -> usize {
    let mut files = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Some(m) = e.metadata().ok().filter(|m| m.is_file()) else { continue };
        let (path, at) = (e.path(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        if path.extension().is_some_and(|x| x == "img") {
            files.push((at, m.len(), path));
        } else if at.elapsed().is_ok_and(|t| t > Duration::from_secs(3600)) {
            // Left by a download that was cut off.
            let _ = std::fs::remove_file(path);
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= cap {
        return 0;
    }
    files.sort();
    let mut gone = 0;
    for (_, size, path) in files {
        // A bit more, so not every download has to delete something.
        if total <= cap / 10 * 9 {
            break;
        }
        if !keep.contains(&path) && std::fs::remove_file(&path).is_ok() {
            (total, gone) = (total - size, gone + 1);
        }
    }
    log::info!("gallery: {gone} old images deleted");
    gone
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str, platform: &str) -> Game {
        Game { platform: Some(platform.into()), ..Game::new_custom(name.into(), None) }
    }

    fn img(n: &str) -> Image {
        igdb_image(n).unwrap()
    }

    fn temp(name: &str) -> PathBuf {
        let n = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gamut-gallery-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn looks_in_order() {
        use Step::*;
        let steam = Game { source: Source::Steam, source_id: "77".into(), ..game("A", PC) };
        assert_eq!(steps(&steam, None), [Steam(77), Igdb, IgdbAnywhere]);
        let matched = Game { source_id: "5".into(), ..game("A", PC) };
        assert_eq!(steps(&matched, None), [Steam(5), Igdb, IgdbAnywhere]);
        let pc = game("A", PC);
        assert_eq!(steps(&pc, None), [Igdb, SteamName, IgdbAnywhere]);
        assert_eq!(steps(&pc, Some(0)), [Igdb, SteamName, IgdbAnywhere]);
        // Picked by the user, or matched strictly.
        assert_eq!(steps(&pc, Some(9)), [Igdb, IgdbAnywhere]);
        let links = r#"[{"name":"Site","url":"https://example.com"},{"name":"Steam","url":"https://store.steampowered.com/app/123/A/"}]"#;
        let linked = |g: Game| Game { links: Some(links.into()), ..g };
        assert_eq!(steps(&linked(pc), None), [Steam(123), Igdb, IgdbAnywhere]);
        // A console game's Steam version may be a remake, so it's only tried after its own.
        assert_eq!(steps(&linked(game("A", "Sony PlayStation 2")), None), [Igdb, Steam(123), IgdbAnywhere]);
        // A name alone could be a remake too.
        assert_eq!(steps(&game("A", "Sony PlayStation 2"), None), [Igdb, IgdbAnywhere]);
        assert_eq!((steam_link("https://store.steampowered.com/app/x"), steam_link("https://example.com/app/5")), (None, None));
        assert!(same_year(Some(2001), Some(2002)) && same_year(None, Some(1990)) && !same_year(Some(2001), Some(2019)));
    }

    #[test]
    fn the_first_images_win_and_errors_arent_none() {
        let games = [(game("Port", PC), None, None), (game("Original", "Nintendo Switch"), None, Some("mu001".into()))];
        let mut tried = Vec::new();
        let l = search(&games, |g, s| {
            tried.push((g.name.clone(), s));
            Ok(if g.name == "Original" && s != Step::Jast { vec![img("a")] } else { vec![] })
        })
        .unwrap();
        assert_eq!((l.source.as_str(), &l.images[..]), ("IGDB", &[img("a")][..]));
        let names: Vec<_> = tried.iter().map(|t| (t.0.as_str(), t.1)).collect();
        assert_eq!(names, [("Port", Step::Igdb), ("Port", Step::SteamName), ("Port", Step::IgdbAnywhere), ("Original", Step::Jast), ("Original", Step::Igdb)]);
        assert!(l.until > crate::now() + 29 * DAY);

        let none = search(&games, |_, _| Ok(vec![])).unwrap();
        assert!(none.images.is_empty() && none.fresh() && none.until < crate::now() + 8 * DAY);
        let offline = search(&games, |_, s| if s == Step::SteamName { anyhow::bail!("offline") } else { Ok(vec![]) });
        assert!(offline.is_err());
        // Another source still helps, but not for long.
        let l = search(&games, |_, s| if s == Step::Igdb { anyhow::bail!("offline") } else { Ok(vec![img("b")]) }).unwrap();
        assert!(l.fresh() && l.until <= crate::now() + DAY);
    }

    #[test]
    fn lists_are_kept_until_the_game_changes() {
        let dir = temp("lists");
        let lib = Library::open(&dir.join("library.db")).unwrap();
        let (a, b) = (lib.add_custom(&game("Foo", PC)).unwrap(), lib.add_custom(&game("Foo", "Nintendo Switch")).unwrap());
        let cfg = Config::default();
        assert_eq!(cached(&dir, &lib, &cfg, &[a]), None);
        let bad = Image { thumb: "http://images.igdb.com/a".into(), full: "https://images.igdb.com/a".into() };
        let list = List { source: "IGDB".into(), images: vec![img("a"), bad], until: crate::now() + 9, ..Default::default() };
        let saved = save(&dir, &lib, &cfg, &[a], list.clone()).unwrap();
        assert_eq!(saved.images, [img("a")]);
        assert_eq!(cached(&dir, &lib, &cfg, &[a]).as_ref(), Some(&saved));
        assert_eq!(cached(&dir, &lib, &cfg, &[b]), None);
        // Another version, an IGDB match, keys for IGDB or another name could all change what's found.
        assert_eq!(cached(&dir, &lib, &cfg, &[a, b]), None);
        let keys = Config { igdb_client_id: "x".into(), igdb_client_secret: "y".into(), ..Config::default() };
        assert_eq!(cached(&dir, &lib, &keys, &[a]), None);
        lib.set_igdb_id(a, 5).unwrap();
        assert_eq!(cached(&dir, &lib, &cfg, &[a]), None);
        save(&dir, &lib, &cfg, &[a], list.clone()).unwrap();
        lib.set_jast_code(a, "mu001").unwrap();
        assert_eq!(cached(&dir, &lib, &cfg, &[a]), None);
        save(&dir, &lib, &cfg, &[a], list.clone()).unwrap();
        assert!(cached(&dir, &lib, &cfg, &[a]).is_some());
        let g = Game { name: "Bar".into(), ..lib.get(a).unwrap().unwrap() };
        lib.update_user_fields(&g).unwrap();
        assert_eq!(cached(&dir, &lib, &cfg, &[a]), None);
        // Too old, but still something to show.
        save(&dir, &lib, &cfg, &[b], List { until: 1, ..list }).unwrap();
        assert!(!cached(&dir, &lib, &cfg, &[b]).unwrap().fresh());
        assert!(save(&dir, &lib, &cfg, &[999], List::default()).is_err());
        drop(lib);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_known_servers() {
        for ok in [&img("sc_1").thumb, &img("sc1").full, "https://shared.akamai.steamstatic.com/a.jpg?t=1", "https://app.jaststore.com/media/image/aa/b.png"] {
            assert!(allowed(ok), "{ok}");
        }
        for bad in [
            "http://images.igdb.com/a.jpg",
            "https://steamstatic.com.example.com/a",
            "https://example.com/.steamstatic.com",
            "https://example.com?.steamstatic.com",
            "https://user@x.steamstatic.com/a",
            "https://evilsteamstatic.com/a",
            "https://app.jaststore.com/api/v2/shop/products",
            "https://app.jaststore.com.example.com/media/image/a.jpg",
            "file:///c:/a.jpg",
            "",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
        assert!(igdb_image("a/../b").is_none() && igdb_image("").is_none());
    }

    #[test]
    fn keeps_readable_images_only() {
        let dir = temp("store");
        let sub = dir.join("gallery");
        let mut jpg = std::io::Cursor::new(Vec::new());
        let noise = image::RgbImage::from_fn(200, 100, |x, y| image::Rgb([(x * y * 7) as u8, (x * 31) as u8, (y * 57) as u8]));
        noise.write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        let url = "https://images.igdb.com/x.jpg";
        let path = file(&sub, url);
        assert!(store(&sub, &path, b"<html>busy</html>").is_err() && !path.exists());
        for len in [40, jpg.get_ref().len() / 2] {
            assert!(store(&sub, &path, &jpg.get_ref()[..len]).is_err() && !path.exists(), "cut off at {len}");
        }
        store(&sub, &path, jpg.get_ref()).unwrap();
        assert_eq!(std::fs::read_dir(&sub).unwrap().count(), 1, "nothing else left behind");
        // Already there: no download, and it's the newest again.
        let old = SystemTime::now() - Duration::from_secs(9999);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        assert_eq!(image(&sub, url).unwrap(), path);
        assert!(std::fs::metadata(&path).unwrap().modified().unwrap() > old + Duration::from_secs(9000));
        assert!(image(&sub, "https://example.com/y.jpg").unwrap_err().to_string().contains("server"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deletes_the_oldest_images_past_the_cap() {
        let dir = temp("prune");
        std::fs::create_dir_all(dir.join("lists")).unwrap();
        std::fs::write(dir.join("lists").join("1.json"), [0; 500]).unwrap();
        let put = |name: &str, age: u64| {
            let p = dir.join(name);
            std::fs::write(&p, [0; 100]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
            p
        };
        let img: Vec<PathBuf> = (0..10).map(|i| put(&format!("{i}.img"), 10_000 - i * 100)).collect();
        let (cut_off, running) = (put("a.part1", 4000), put("b.part2", 5));
        let keep = HashSet::from([img[0].clone()]);
        assert_eq!(prune(&dir, 1000, &keep), 0);
        assert!(!cut_off.exists() && running.exists());
        // Down to 90% of the cap: 5 of the 10 go, the oldest first, but not the one in use.
        assert_eq!(prune(&dir, 600, &keep), 5);
        let left: Vec<usize> = (0..10).filter(|i| img[*i].exists()).collect();
        assert_eq!(left, [0, 6, 7, 8, 9]);
        assert!(dir.join("lists").join("1.json").exists());
        assert_eq!(prune(&dir.join("missing"), 1, &keep), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a Steam game has: `GAMUT_TEST_APP=<appid> cargo test -p gamut-core --lib -- --ignored gallery_live --nocapture`
    #[test]
    #[ignore]
    fn gallery_live() {
        let id = std::env::var("GAMUT_TEST_APP").unwrap().parse().unwrap();
        for i in scrape::steam_details(id).unwrap().unwrap().screenshots {
            println!("{} {} {}", allowed(&i.thumb) && allowed(&i.full), i.thumb, i.full);
        }
    }
}
