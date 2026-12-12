//! Steam art that follows the publisher: after a Steam scan, a cover or banner Gamut took from Steam's
//! cache is replaced when Steam's copy changed, unless the stored file was replaced since (by the user).
use crate::model::Source;
use crate::{images, Library, Paths};
use anyhow::Result;
use sha2::Digest;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// What Gamut stored from Steam: Steam's file then (path, size, mtime) and the bytes' hash.
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    pub src: String,
    pub len: i64,
    pub mtime: i64,
    pub hash: String,
}

/// Steam's cached file: (path, size, mtime).
fn stat(p: &Path) -> Option<(PathBuf, i64, i64)> {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    Some((p.to_path_buf(), m.len() as i64, t))
}

/// The newest copy of `file` in an app's cache folder: `<appid>\file` or, in newer Steam, `<appid>\<hash>\file`.
pub fn newest(dir: &Path, file: &str) -> Option<PathBuf> {
    let flat = std::iter::once(dir.join(file));
    let nested = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path().join(file));
    flat.chain(nested).filter_map(|p| stat(&p)).max_by_key(|s| s.2).map(|s| s.0)
}

fn hash(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// One kind of art (0 = cover, 1 = banner) of one game; true when it was replaced.
fn check(lib: &Library, paths: &Paths, id: i64, kind: i32, cur: &Path, stored: &Path) -> Result<bool> {
    let Some((src, len, mtime)) = stat(cur) else { return Ok(false) };
    let src_s = src.to_string_lossy().into_owned();
    let stored_len = std::fs::metadata(stored).map(|m| m.len() as i64).ok();
    let row = lib.steam_art(id, kind)?;
    let Some(row) = row else {
        // First look: the stored file counts as Steam's only when it's the same bytes as Steam's copy.
        if stored_len == Some(len) {
            let b = std::fs::read(&src)?;
            if std::fs::read(stored)? == b {
                lib.set_steam_art(id, kind, &Taken { src: src_s, len, mtime, hash: hash(&b) })?;
            }
        }
        return Ok(false);
    };
    if row.src == src_s && row.len == len && row.mtime == mtime {
        return Ok(false);
    }
    // Replaced since Gamut stored it (the picker, a fill, an import): the user's art stays.
    if stored_len != Some(row.len) || hash(&std::fs::read(stored)?) != row.hash {
        lib.forget_steam_art(id, kind)?;
        return Ok(false);
    }
    let b = std::fs::read(&src)?;
    let h = hash(&b);
    let changed = h != row.hash;
    if changed {
        if kind == 0 {
            images::store_cover(&b, stored, &paths.thumb(id))?;
        } else {
            images::store_hero(&b, stored)?;
        }
    }
    lib.set_steam_art(id, kind, &Taken { src: src_s, len, mtime, hash: h })?;
    Ok(changed)
}

/// Checks every Steam game against Steam's cache in `cache` (`appcache\librarycache`); returns (game, banner changed)
/// for each game whose art was replaced.
pub fn refresh(lib: &Library, paths: &Paths, cache: &Path) -> Result<Vec<(i64, bool)>> {
    // One commit: the first run notes a thousand games.
    lib.batch(|| refresh_all(lib, paths, cache))
}

fn refresh_all(lib: &Library, paths: &Paths, cache: &Path) -> Result<Vec<(i64, bool)>> {
    let mut out = Vec::new();
    for g in lib.all()?.into_iter().filter(|g| g.source == Source::Steam) {
        let Some(app) = g.steam_appid() else { continue };
        let dir = cache.join(app.to_string());
        if !dir.is_dir() {
            continue;
        }
        let one = |kind: i32, file: &str, stored: PathBuf| match newest(&dir, file) {
            Some(cur) => check(lib, paths, g.id, kind, &cur, &stored).unwrap_or_else(|e| {
                log::warn!("Steam art of {}: {e:#}", g.name);
                false
            }),
            None => false,
        };
        let cover = g.has_cover && one(0, "library_600x900.jpg", paths.cover(g.id));
        let hero = g.has_hero && one(1, "library_hero.jpg", paths.hero(g.id));
        if cover || hero {
            log::info!("Steam art of {} changed: {}", g.name, if cover && hero { "cover and banner" } else if cover { "cover" } else { "banner" });
            out.push((g.id, hero));
        }
    }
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

    /// Steam's copy of the cover in `<appid>\<hash>\`, `age` seconds old.
    fn steam_copy(cache: &Path, hash: &str, bytes: &[u8], age: u64) {
        let d = cache.join("10").join(hash);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("library_600x900.jpg");
        std::fs::write(&p, bytes).unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
    }

    #[test]
    fn follows_steam_until_the_user_replaces_it() {
        let root = std::env::temp_dir().join(format!("gamut-steamart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths::at(root.join("data")).unwrap();
        let cache = root.join("librarycache");
        let mut lib = Library::open(&paths.db).unwrap();
        let e = crate::db::SteamEntry { appid: 10, name: "Some Game".into(), installed: true, install_dir: None, size: None, playtime_min: None, last_played: 0 };
        lib.sync_steam(&[e]).unwrap();
        let id = lib.all().unwrap()[0].id;
        lib.set_cover_state(id, true, Some(false), state::DONE).unwrap();

        // Gamut's cover is Steam's: noted, nothing to do.
        steam_copy(&cache, "aaa", &png(10), 100);
        std::fs::write(paths.cover(id), png(10)).unwrap();
        assert!(refresh(&lib, &paths, &cache).unwrap().is_empty());
        assert!(lib.steam_art(id, 0).unwrap().is_some());

        // The publisher changed it: Gamut follows, thumbnail included.
        steam_copy(&cache, "bbb", &png(200), 10);
        assert_eq!(refresh(&lib, &paths, &cache).unwrap(), [(id, false)]);
        assert_eq!(std::fs::read(paths.cover(id)).unwrap(), png(200));
        assert!(paths.thumb(id).exists());
        assert!(refresh(&lib, &paths, &cache).unwrap().is_empty(), "nothing new");

        // The user picked their own: a later change on Steam leaves it alone.
        std::fs::write(paths.cover(id), png(50)).unwrap();
        steam_copy(&cache, "ccc", &png(120), 0);
        assert!(refresh(&lib, &paths, &cache).unwrap().is_empty());
        assert_eq!(std::fs::read(paths.cover(id)).unwrap(), png(50));
        assert!(lib.steam_art(id, 0).unwrap().is_none());

        // Banners follow the same way, in the older flat layout too.
        lib.set_cover_state(id, true, Some(true), state::DONE).unwrap();
        let hero = cache.join("10").join("library_hero.jpg");
        std::fs::write(&hero, png(30)).unwrap();
        std::fs::File::options().write(true).open(&hero).unwrap().set_modified(SystemTime::now() - Duration::from_secs(50)).unwrap();
        std::fs::write(paths.hero(id), png(30)).unwrap();
        assert!(refresh(&lib, &paths, &cache).unwrap().is_empty());
        std::fs::write(&hero, png(90)).unwrap();
        assert_eq!(refresh(&lib, &paths, &cache).unwrap(), [(id, true)]);
        assert_eq!(std::fs::read(paths.hero(id)).unwrap(), png(90));
        drop(lib);
        let _ = std::fs::remove_dir_all(&root);
    }
}
