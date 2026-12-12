//! Steam art that follows the publisher: after a Steam scan, a cover or banner is replaced when Steam's cached copy
//! changed, unless the user replaced Gamut's copy. Steam keeps the current art in `librarycache\<appid>\<hash>\`.
use crate::model::Source;
use crate::{images, Library, Paths};
use anyhow::Result;
use sha2::Digest;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Steam's file Gamut last followed (path, size, mtime) and the hash of the bytes Gamut stored then.
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    pub src: String,
    pub len: i64,
    pub mtime: i64,
    pub hash: String,
}

/// Newer Steam calls the portrait cover `library_capsule.jpg` (300x450 in the cache; the store has it at 600x900).
const COVERS: [&str; 2] = ["library_600x900.jpg", "library_capsule.jpg"];
const HERO: [&str; 1] = ["library_hero.jpg"];
/// Art written this long after the first Steam scan wasn't part of the first import (picked or fetched later).
const IMPORT_WINDOW: i64 = 3 * 86_400;

fn stat(p: &Path) -> Option<(PathBuf, i64, i64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((p.to_path_buf(), m.len() as i64, mtime(&m)?))
}

fn mtime(m: &std::fs::Metadata) -> Option<i64> {
    Some(m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// The newest of `names` in an app's cache folder: `<appid>\name` or `<appid>\<hash>\name`.
pub fn newest_of(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    let subdirs: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    std::iter::once(dir.to_path_buf()).chain(subdirs).flat_map(|d| names.iter().map(move |n| d.join(n))).filter_map(|p| stat(&p)).max_by_key(|s| s.2).map(|s| s.0)
}

pub fn newest(dir: &Path, file: &str) -> Option<PathBuf> {
    newest_of(dir, &[file])
}

fn hash(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Steam's current art exactly, when Steam keeps it in a hash folder: a cover from the store at 600x900
/// (`<appid>/<hash>/<name>_2x.jpg`; the cached one is 300x450 for `library_capsule`), a banner as cached.
/// The hash folder Steam keeps `cur` in, if any.
fn hash_dir(cur: &Path) -> Option<String> {
    cur.parent().and_then(Path::file_name).map(|h| h.to_string_lossy().into_owned()).filter(|h| h.len() >= 16 && h.chars().all(|c| c.is_ascii_hexdigit()))
}

fn current(app: u32, cur: &Path, cover: bool, fetch: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let h = hash_dir(cur)?;
    if !cover {
        return std::fs::read(cur).ok();
    }
    let url = format!("{}/{app}/{h}/{}_2x.jpg", crate::scrape::CDN, cur.file_stem()?.to_string_lossy());
    fetch(&url).filter(|b| images::dimensions(b).is_some())
}

/// Imported art that is Steam's old art: the store's plain URLs keep serving it after a change, so an import
/// (Playnite, Gamut's first fetch) may have brought it. Returns Steam's current art to store instead.
fn stale(app: u32, cur: &Path, cover: bool, stored: &[u8], fetch: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let now = current(app, cur, cover, fetch)?;
    let cached = std::fs::read(cur).ok();
    if stored == now.as_slice() || cached.as_deref() == Some(stored) {
        return None;
    }
    let plain: &[&str] = if cover { &["library_600x900_2x.jpg", "library_600x900.jpg"] } else { &["library_hero.jpg", "library_hero_2x.jpg"] };
    plain.iter().any(|n| fetch(&format!("{}/{app}/{n}", crate::scrape::CDN)).as_deref() == Some(stored)).then_some(now)
}

/// The art to store for Steam's file `cur`: `current`, else the cached file itself.
fn best(app: u32, cur: &Path, cover: bool, fetch: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<Vec<u8>> {
    match current(app, cur, cover, fetch) {
        Some(b) => Ok(b),
        None => Ok(std::fs::read(cur)?),
    }
}

/// Note hash for art that isn't Steam's (the user's own): not followed, looked at again when Steam's changes.
const USER: &str = "user";

/// Note changes, written in one short transaction after the downloads (never holding the database meanwhile).
enum Op {
    Set(i64, i32, Taken),
    Forget(i64, i32),
}

struct Ctx<'a> {
    lib: &'a Library,
    paths: &'a Paths,
    first_scan: Option<i64>,
    fetch: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    ops: std::cell::RefCell<Vec<Op>>,
}

impl Ctx<'_> {
    fn set(&self, id: i64, kind: i32, t: Taken) {
        self.ops.borrow_mut().push(Op::Set(id, kind, t));
    }
}

/// One kind of art (0 = cover, 1 = banner) of one game; true when it was replaced.
fn check(c: &Ctx, id: i64, app: u32, kind: i32, cur: &Path, stored: &Path) -> Result<bool> {
    let Some((src, len, mt)) = stat(cur) else { return Ok(false) };
    let src_s = src.to_string_lossy().into_owned();
    let Ok(meta) = std::fs::metadata(stored) else { return Ok(false) };
    let stored_hash = || -> Result<String> { Ok(hash(&std::fs::read(stored)?)) };
    let follows = match c.lib.steam_art(id, kind)? {
        Some(row) if row.src == src_s && row.len == len && row.mtime == mt => return Ok(false),
        // Replaced since Gamut stored it (the picker, a fill), or the user's art all along: it stays.
        Some(row) if row.hash == USER || stored_hash()? != row.hash => {
            c.ops.borrow_mut().push(Op::Forget(id, kind));
            return Ok(false);
        }
        Some(_) => true,
        None => {
            let bytes = std::fs::read(stored)?;
            let same = meta.len() as i64 == len && bytes == std::fs::read(&src)?;
            // Art from the first import (Steam's store, Playnite) counts as Steam's; later art may be the user's.
            let imported = c.first_scan.zip(mtime(&meta)).is_some_and(|(first, m)| m <= first + IMPORT_WINDOW);
            // Steam's current art from the store (a 600x900 cover where the cache has 300x450) is Steam's too.
            let now = (!same && !imported).then(|| current(app, &src, kind == 0, c.fetch)).flatten();
            let same = same || now.as_deref() == Some(bytes.as_slice());
            if !same && !imported && now.is_none() && kind == 0 && hash_dir(&src).is_some() {
                return Ok(false); // The store didn't answer: look again next scan.
            }
            if !same && !imported {
                c.set(id, kind, Taken { src: src_s, len, mtime: mt, hash: USER.into() });
                return Ok(false);
            }
            // Imported art may be Steam's old art (see `stale`); otherwise Steam's copy being newer means it changed since.
            if same {
                false
            } else if let Some(b) = stale(app, &src, kind == 0, &std::fs::read(stored)?, c.fetch) {
                return replace(c, id, kind, stored, &b, Taken { src: src_s, len, mtime: mt, hash: hash(&b) });
            } else {
                mtime(&meta).is_some_and(|m| mt > m)
            }
        }
    };
    if follows {
        let b = best(app, &src, kind == 0, c.fetch)?;
        return replace(c, id, kind, stored, &b, Taken { src: src_s, len, mtime: mt, hash: hash(&b) });
    }
    c.set(id, kind, Taken { src: src_s, len, mtime: mt, hash: stored_hash()? });
    Ok(false)
}

/// Stores `b` unless Gamut's copy already is it, and notes `t` (whose hash is `b`'s); true when replaced.
fn replace(c: &Ctx, id: i64, kind: i32, stored: &Path, b: &[u8], t: Taken) -> Result<bool> {
    let changed = hash(&std::fs::read(stored)?) != t.hash;
    if changed {
        if kind == 0 {
            images::store_cover(b, stored, &c.paths.thumb(id))?;
        } else {
            images::store_hero(b, stored)?;
        }
    }
    c.set(id, kind, t);
    Ok(changed)
}

/// Checks every Steam game against Steam's cache in `cache` (`appcache\librarycache`); returns (game, banner changed)
/// for each game whose art was replaced. `fetch` downloads (None on failure).
pub fn refresh(lib: &Library, paths: &Paths, cache: &Path, fetch: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<Vec<(i64, bool)>> {
    let c = Ctx { lib, paths, first_scan: lib.meta_value("steam_scan_first")?, fetch, ops: Default::default() };
    // Once: notes made from imported art that wasn't Steam's current copy get a second first look (with `current`).
    lib.atomic(|| {
        if lib.first_time("steam_art_recheck")? {
            for (id, kind, t) in lib.steam_art_all()? {
                if std::fs::read(&t.src).map(|b| hash(&b)).ok().as_ref() != Some(&t.hash) {
                    lib.forget_steam_art(id, kind)?;
                }
            }
        }
        Ok(())
    })?;
    let out = {
        let mut out = Vec::new();
        for g in lib.all()?.into_iter().filter(|g| g.source == Source::Steam) {
            let Some(app) = g.steam_appid() else { continue };
            let dir = cache.join(app.to_string());
            if !dir.is_dir() {
                continue;
            }
            let one = |kind: i32, names: &[&str], stored: PathBuf| match newest_of(&dir, names) {
                Some(cur) => check(&c, g.id, app, kind, &cur, &stored).unwrap_or_else(|e| {
                    log::warn!("Steam art of {}: {e:#}", g.name);
                    false
                }),
                None => false,
            };
            let cover = g.has_cover && one(0, &COVERS, paths.cover(g.id));
            let hero = g.has_hero && one(1, &HERO, paths.hero(g.id));
            if cover || hero {
                log::info!("Steam art of {} changed: {}", g.name, if cover && hero { "cover and banner" } else if cover { "cover" } else { "banner" });
                out.push((g.id, hero));
            }
        }
        out
    };
    // One commit: the first run notes a thousand games.
    let ops = c.ops.take();
    lib.atomic(|| {
        for op in &ops {
            match op {
                Op::Set(id, kind, t) => lib.set_steam_art(*id, *kind, t)?,
                Op::Forget(id, kind) => lib.forget_steam_art(*id, *kind)?,
            }
        }
        Ok(())
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::state;
    use std::time::{Duration, SystemTime};

    fn png(shade: u8) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(2, 3, image::Rgb([shade, shade, shade]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn write_aged(p: &Path, bytes: &[u8], age: u64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
        std::fs::File::options().write(true).open(p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
    }

    const H1: &str = "0123456789abcdef0123456789abcdef01234567";
    const H2: &str = "1123456789abcdef0123456789abcdef01234567";
    const H3: &str = "2123456789abcdef0123456789abcdef01234567";
    const DAY: u64 = 86_400;

    fn setup(name: &str, playtime: Option<i64>) -> (PathBuf, Paths, PathBuf, Library, i64) {
        let root = std::env::temp_dir().join(format!("gamut-steamart-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths::at(root.join("data")).unwrap();
        let mut lib = Library::open(&paths.db).unwrap();
        let e = crate::db::SteamEntry { appid: 10, name: "Some Game".into(), installed: true, install_dir: None, size: None, playtime_min: playtime, last_played: 0 };
        lib.sync_steam(&[e]).unwrap();
        let id = lib.all().unwrap()[0].id;
        lib.set_cover_state(id, true, Some(false), state::DONE).unwrap();
        (root.clone(), paths, root.join("librarycache"), lib, id)
    }

    #[test]
    fn follows_steam_until_the_user_replaces_it() {
        let (root, paths, cache, lib, id) = setup("follow", None);
        let none = |_: &str| None;
        // Gamut's cover is Steam's: noted, nothing to do.
        write_aged(&cache.join(format!(r"10\{H1}\library_600x900.jpg")), &png(10), 100);
        std::fs::write(paths.cover(id), png(10)).unwrap();
        assert!(refresh(&lib, &paths, &cache, &none).unwrap().is_empty());
        assert!(lib.steam_art(id, 0).unwrap().is_some());

        // The publisher changed it (newer Steam calls it library_capsule): the store's 600x900 is taken.
        write_aged(&cache.join(format!(r"10\{H2}\library_capsule.jpg")), &png(200), 10);
        let store = |u: &str| u.ends_with(&format!("/10/{H2}/library_capsule_2x.jpg")).then(|| png(201));
        assert_eq!(refresh(&lib, &paths, &cache, &store).unwrap(), [(id, false)]);
        assert_eq!(std::fs::read(paths.cover(id)).unwrap(), png(201));
        assert!(refresh(&lib, &paths, &cache, &none).unwrap().is_empty(), "nothing new");

        // The user picked their own: a later change on Steam leaves it alone.
        std::fs::write(paths.cover(id), png(50)).unwrap();
        write_aged(&cache.join(format!(r"10\{H3}\library_capsule.jpg")), &png(120), 0);
        assert!(refresh(&lib, &paths, &cache, &none).unwrap().is_empty());
        assert_eq!(std::fs::read(paths.cover(id)).unwrap(), png(50));
        assert!(lib.steam_art(id, 0).unwrap().is_none());

        // Banners follow the same way, in the older flat layout too.
        lib.set_cover_state(id, true, Some(true), state::DONE).unwrap();
        let hero = cache.join(r"10\library_hero.jpg");
        write_aged(&hero, &png(30), 50);
        std::fs::write(paths.hero(id), png(30)).unwrap();
        assert!(refresh(&lib, &paths, &cache, &none).unwrap().is_empty());
        write_aged(&hero, &png(90), 0);
        assert_eq!(refresh(&lib, &paths, &cache, &none).unwrap(), [(id, true)]);
        assert_eq!(std::fs::read(paths.hero(id)).unwrap(), png(90));
        drop(lib);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn imported_art_catches_up_later_art_is_left_alone() {
        // The first scan (with playtimes) was just now; Gamut's cover came with the import, 2 days ago at most.
        let (root, paths, cache, lib, id) = setup("import", Some(5));
        let none = |_: &str| None;
        write_aged(&paths.cover(id), &png(10), DAY);
        write_aged(&cache.join(format!(r"10\{H1}\library_capsule.jpg")), &png(200), 0);
        assert_eq!(refresh(&lib, &paths, &cache, &none).unwrap(), [(id, false)], "Steam's is newer: changed since the import");
        assert_eq!(std::fs::read(paths.cover(id)).unwrap(), png(200));

        // Art written after the import window that never matched Steam's: maybe picked, never touched.
        let (root2, paths2, cache2, lib2, id2) = setup("later", Some(5));
        let first = lib2.meta_value("steam_scan_first").unwrap().unwrap();
        // Move the first scan back so the cover counts as written well after it.
        lib2.set_meta_for_test("steam_scan_first", first - 10 * DAY as i64);
        std::fs::write(paths2.cover(id2), png(10)).unwrap();
        write_aged(&cache2.join(format!(r"10\{H1}\library_capsule.jpg")), &png(200), 0);
        assert!(refresh(&lib2, &paths2, &cache2, &none).unwrap().is_empty());
        assert_eq!(std::fs::read(paths2.cover(id2)).unwrap(), png(10));
        drop((lib, lib2));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn store_copy_without_a_note_still_follows() {
        // Gamut took the store's 600x900 (the cache has 300x450), then its note was dropped: still Steam's art.
        let (root, paths, cache, lib, id) = setup("storecopy", Some(5));
        let first = lib.meta_value("steam_scan_first").unwrap().unwrap();
        lib.set_meta_for_test("steam_scan_first", first - 10 * DAY as i64);
        write_aged(&cache.join(format!(r"10\{H1}\library_capsule.jpg")), &png(60), DAY);
        std::fs::write(paths.cover(id), png(61)).unwrap();
        let store = |u: &str| match u.rsplit_once("/10/").map(|x| x.1) {
            Some(p) if p == format!("{H1}/library_capsule_2x.jpg") => Some(png(61)),
            Some(p) if p == format!("{H2}/library_capsule_2x.jpg") => Some(png(91)),
            Some(p) if p == format!("{H3}/library_capsule_2x.jpg") => Some(png(96)),
            _ => None,
        };
        assert!(refresh(&lib, &paths, &cache, &store).unwrap().is_empty());
        assert_eq!(lib.steam_art(id, 0).unwrap().unwrap().hash, hash(&png(61)), "noted as Steam's");
        // The publisher changes it again: followed.
        write_aged(&cache.join(format!(r"10\{H2}\library_capsule.jpg")), &png(90), 0);
        assert_eq!(refresh(&lib, &paths, &cache, &store).unwrap(), [(id, false)]);
        assert_eq!(std::fs::read(paths.cover(id)).unwrap(), png(91));

        // The user's own art gets a "user" note: no store requests until Steam's art changes.
        std::fs::write(paths.cover(id), png(5)).unwrap();
        write_aged(&cache.join(format!(r"10\{H3}\library_capsule.jpg")), &png(95), 0);
        let asked = std::cell::Cell::new(0);
        let counting = |u: &str| {
            asked.set(asked.get() + 1);
            store(u)
        };
        assert!(refresh(&lib, &paths, &cache, &counting).unwrap().is_empty(), "replaced by the user: forgotten");
        assert!(refresh(&lib, &paths, &cache, &counting).unwrap().is_empty());
        assert_eq!(lib.steam_art(id, 0).unwrap().unwrap().hash, USER);
        let n = asked.get();
        assert!(refresh(&lib, &paths, &cache, &counting).unwrap().is_empty());
        assert_eq!(asked.get(), n, "no requests while nothing changed");
        assert_eq!(std::fs::read(paths.cover(id)).unwrap(), png(5));
        // Offline: Steam's store copy can't be checked, so no note is made (it isn't marked as the user's).
        lib.forget_steam_art(id, 0).unwrap();
        std::fs::write(paths.cover(id), png(91)).unwrap();
        let none = |_: &str| None;
        assert!(refresh(&lib, &paths, &cache, &none).unwrap().is_empty());
        assert!(lib.steam_art(id, 0).unwrap().is_none());
        assert!(refresh(&lib, &paths, &cache, &store).unwrap().is_empty());
        assert_eq!(lib.steam_art(id, 0).unwrap().unwrap().hash, USER, "png(91) isn't H3's store copy");
        drop(lib);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn imported_old_art_is_replaced_by_steams_current() {
        let (root, paths, cache, lib, id) = setup("stale", Some(5));
        let none = |_: &str| None;
        lib.set_cover_state(id, true, Some(true), state::DONE).unwrap();
        // Imported after Steam already had new art, but the import brought the old one (the store's plain URL):
        // Steam's current art (the store's 600x900 for the hash folder) replaces it; the banner as cached.
        write_aged(&cache.join(format!(r"10\{H2}\library_capsule.jpg")), &png(70), 5 * DAY);
        write_aged(&cache.join(format!(r"10\{H3}\library_hero.jpg")), &png(80), 5 * DAY);
        write_aged(&paths.cover(id), &png(10), DAY);
        write_aged(&paths.hero(id), &png(11), DAY);
        // The store: the current cover at the hash folder; the old art (Gamut's copies) at the plain URLs.
        let store = |u: &str| match u.rsplit_once("/10/").map(|x| x.1) {
            Some(p) if p == format!("{H2}/library_capsule_2x.jpg") => Some(png(71)),
            Some("library_600x900_2x.jpg") => Some(png(10)),
            Some("library_hero.jpg") => Some(png(11)),
            _ => None,
        };
        assert_eq!(refresh(&lib, &paths, &cache, &store).unwrap(), [(id, true)]);
        assert_eq!((std::fs::read(paths.cover(id)).unwrap(), std::fs::read(paths.hero(id)).unwrap()), (png(71), png(80)));
        assert!(refresh(&lib, &paths, &cache, &none).unwrap().is_empty(), "nothing new");

        // Imported art that isn't any of Steam's (Playnite's own pick, SteamGridDB) stays.
        let (root2, paths2, cache2, lib2, id2) = setup("stale-own", Some(5));
        write_aged(&cache2.join(format!(r"10\{H2}\library_capsule.jpg")), &png(70), 5 * DAY);
        write_aged(&paths2.cover(id2), &png(33), DAY);
        assert!(refresh(&lib2, &paths2, &cache2, &store).unwrap().is_empty());
        assert_eq!(std::fs::read(paths2.cover(id2)).unwrap(), png(33));
        drop((lib, lib2));
        let _ = std::fs::remove_dir_all(&root2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
