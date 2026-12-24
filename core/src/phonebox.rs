//! PhoneBox (a phone dashboard agent on this PC): pushes the running game, playtime, recent games and new
//! achievements to its local webhook API. Loopback only; off by default.
use crate::achievements::Achievement;
use crate::db::Library;
use crate::model::Game;
use anyhow::Result;
use std::collections::HashMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

/// Pushed value keys.
pub const KEY_GAME: &str = "gamut-game";
pub const KEY_STATS: &str = "gamut-stats";
pub const KEY_HDR: &str = "hdr";
/// New unlocks for the phone's full-screen card; expires after `CARD_SECS`.
pub const KEY_ACHIEVEMENT: &str = "gamut-achievement";
/// Set late in a card shown while playing, so the phone returns to the game and not to its home page.
pub const KEY_BACK: &str = "gamut-back";
pub const CARD_SECS: u64 = 25;
/// Unlocks a card shows one after the other.
pub const CARD_ITEMS: usize = 3;
/// One value per recent game's cover (`gamut-cover-0` is the latest), so each can be sharp.
pub const KEY_COVER: &str = "gamut-cover-";
const RECENT: usize = 8;
/// PhoneBox refuses pushed values of 64 KB and more.
const MAX_BYTES: usize = 60_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// PhoneBox's local port.
    pub port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, port: 8765 }
    }
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(3)))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .into()
    })
}

/// Always this PC: the port is the only part that's configurable.
fn url(port: u16, path: &str) -> String {
    format!("http://127.0.0.1:{port}{path}")
}

fn check(r: ureq::http::Response<ureq::Body>) -> Result<()> {
    let s = r.status().as_u16();
    anyhow::ensure!((200..300).contains(&s), "PhoneBox answered {s}");
    Ok(())
}

pub fn push(port: u16, key: &str, value: &Value) -> Result<()> {
    check(agent().post(url(port, &format!("/api/push/{key}"))).send_json(value)?)
}

/// "on" / "off", the values PhoneBox's on/off keys read.
pub fn push_back(port: u16) -> Result<()> {
    push(port, KEY_BACK, &Value::Bool(true))
}

pub fn push_hdr(port: u16, on: bool) -> Result<()> {
    push(port, KEY_HDR, &json!(if on { "on" } else { "off" }))
}

pub fn remove(port: u16, key: &str) -> Result<()> {
    check(agent().delete(url(port, &format!("/api/push/{key}"))).call()?)
}

pub fn notify(port: u16, title: &str, text: &str) -> Result<()> {
    check(agent().post(url(port, "/api/notify")).send_json(note(title, text))?)
}

/// `wake` lights a dimmed phone (30 s).
fn note(title: &str, text: &str) -> Value {
    json!({ "title": title, "text": text, "level": "ok", "wake": true })
}

/// Shows new unlocks (game name, achievement; newest first): the full-screen card, then a note that wakes the phone.
pub fn announce(port: u16, unlocks: &[(String, Achievement)], at: i64) -> Result<()> {
    let Some((game, first)) = unlocks.first() else { return Ok(()) };
    let mut icon = |url: &str| crate::http::get_image(url).ok().and_then(|b| icon_uri(&b));
    push(port, &format!("{KEY_ACHIEVEMENT}?ttl={CARD_SECS}"), &card_value(unlocks, at, &mut icon))?;
    // A dimmed phone switches pages without a countdown: wake it once the card is up.
    std::thread::sleep(Duration::from_secs(3));
    match unlocks.len() {
        1 => notify(port, &format!("🏆 {}", first.name), game),
        n => notify(port, &format!("🏆 {n} achievements"), game),
    }
}

/// `gamut-achievement`: the first unlocks in full and how many more there are.
fn card_value(unlocks: &[(String, Achievement)], at: i64, icon: &mut dyn FnMut(&str) -> Option<String>) -> Value {
    let items: Vec<Value> = unlocks.iter().take(CARD_ITEMS)
        .map(|(game, a)| json!({ "game": game, "name": a.name, "description": a.description, "percent": a.percent,
            "icon": (!a.icon.is_empty()).then(|| icon(&a.icon)).flatten() }))
        .collect();
    let more = unlocks.len() - items.len();
    json!({ "value": items.first().map(|i| i["name"].clone()), "sub": "Achievement unlocked", "items": items, "more": more, "at": at })
}

/// An achievement icon as a JPEG data URI, small enough for `CARD_ITEMS` of them in one value.
fn icon_uri(bytes: &[u8]) -> Option<String> {
    let mut img = image::load_from_memory(bytes).ok()?;
    if img.width().max(img.height()) > 192 {
        img = img.resize(192, 192, image::imageops::FilterType::Triangle);
    }
    // JPEG has no transparency: put see-through icons on the card's dark tile.
    let mut tile = image::RgbaImage::from_pixel(img.width(), img.height(), image::Rgba([31, 41, 55, 255]));
    image::imageops::overlay(&mut tile, &img.to_rgba8(), 0, 0);
    let rgb = image::DynamicImage::ImageRgba8(tile).to_rgb8();
    [90, 75, 50].into_iter().filter_map(|q| jpeg_uri(&rgb, q)).find(|u| u.len() <= (MAX_BYTES - 3_000) / CARD_ITEMS)
}

fn jpeg_uri(img: &image::RgbImage, quality: u8) -> Option<String> {
    let mut jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, quality).encode_image(img).ok()?;
    Some(format!("data:image/jpeg;base64,{}", base64(&jpg)))
}

/// The running game: name, id, when it started (unix) and its cover.
pub fn game_value(g: &Game, started: i64, cover: Option<&str>) -> Value {
    json!({ "value": g.name, "sub": "Playing", "id": g.id, "started": started, "cover": cover })
}

/// Minutes played today and over the last 7 days (today included), local time.
pub fn played(sessions: &[(i64, i64, i64)], now: i64, offset: i64) -> (i64, i64) {
    let local = now + offset;
    let midnight = local - local.rem_euclid(86_400) - offset;
    let week = midnight - 6 * 86_400;
    let sum = |from: i64| sessions.iter().filter(|s| s.1 >= from).map(|s| s.2.max(0)).sum();
    (sum(midnight), sum(week))
}

/// Up to `n` visible games, most recently played first.
pub fn recent(games: &[Game], n: usize) -> Vec<&Game> {
    let mut list: Vec<&Game> = games.iter().filter(|g| !g.hidden && g.last_played > 0 && !g.is_helper()).collect();
    list.sort_by_key(|g| std::cmp::Reverse(g.last_played));
    list.truncate(n);
    list
}

/// `gamut-stats`: playtime, recent games and the latest unlocks (covers go in `gamut-cover-N`).
/// `unlocks`: (game name, achievement, unix time), newest first.
pub fn stats_value(today: i64, week: i64, recent: &[&Game], unlocks: &[(String, String, i64)]) -> Value {
    let games: Vec<Value> = recent.iter().map(|g| json!({ "id": g.id, "name": g.name, "last": g.last_played })).collect();
    let unlocks: Vec<Value> = unlocks.iter().map(|(game, name, at)| json!({ "game": game, "name": name, "at": at })).collect();
    json!({ "value": format_minutes(today), "sub": "today", "today": today, "week": week, "recent": games, "unlocks": unlocks })
}

/// Pushes `gamut-cover-N` for each game in `stats`' recent list and clears the slots past it.
pub fn push_covers(port: u16, stats: &Value, cover: &mut dyn FnMut(i64) -> Option<String>) -> Result<()> {
    let ids: Vec<i64> = stats["recent"].as_array().map_or(vec![], |r| r.iter().filter_map(|g| g["id"].as_i64()).collect());
    for i in 0..RECENT {
        match ids.get(i) {
            Some(&id) => push(port, &format!("{KEY_COVER}{i}"), &json!({ "id": id, "cover": cover(id) }))?,
            None => remove(port, &format!("{KEY_COVER}{i}"))?,
        }
    }
    Ok(())
}

/// `gamut-stats` from the library at `now` (unix).
pub fn stats(lib: &Library, now: i64) -> Result<Value> {
    let games = lib.all()?;
    let (today, week) = played(&lib.sessions_since(now - 8 * 86_400)?, now, crate::utc_offset());
    let names: HashMap<i64, &str> = games.iter().map(|g| (g.id, g.name.as_str())).collect();
    let unlocks: Vec<(String, String, i64)> =
        lib.unlocks_after(0, 5)?.into_iter().map(|(g, a)| (names.get(&g).copied().unwrap_or_default().to_string(), a.name, a.unlocked)).collect();
    Ok(stats_value(today, week, &recent(&games, RECENT), &unlocks))
}

pub fn format_minutes(m: i64) -> String {
    match m {
        ..=0 => "0m".into(),
        1..=59 => format!("{m}m"),
        _ => format!("{}h {:02}m", m / 60, m % 60),
    }
}

/// A thumbnail as a JPEG data URI, as sharp as fits a pushed value: full size (300×450) first, then
/// lower quality, then smaller.
pub fn cover_uri(thumb: &Path) -> Option<String> {
    let img = image::open(thumb).ok()?;
    for w in [300, 220, 150, 100] {
        let small = img.resize(w, w * 3 / 2, image::imageops::FilterType::Triangle).to_rgb8();
        for q in [85, 75, 65, 55] {
            let uri = jpeg_uri(&small, q)?;
            if uri.len() <= MAX_BYTES - 200 {
                return Some(uri);
            }
        }
    }
    None
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: i64, name: &str, last: i64, hidden: bool) -> Game {
        let mut g = Game::new_custom(name.into(), None);
        (g.id, g.last_played, g.hidden) = (id, last, hidden);
        g
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn played_counts_from_local_midnight_and_the_last_seven_days() {
        // 2026-12-17 12:00 local in UTC+2: 10:00 UTC.
        let offset = 7200;
        let now = 1_797_501_600;
        let midnight = now - 12 * 3600;
        let sessions = [(1, midnight + 60, 30), (2, midnight - 60, 45), (3, midnight - 6 * 86_400, 20), (4, midnight - 7 * 86_400, 99)];
        assert_eq!(played(&sessions, now, offset), (30, 95));
    }

    #[test]
    fn recent_skips_hidden_and_unplayed_games() {
        let games = [game(1, "a", 5, false), game(2, "b", 9, false), game(3, "c", 0, false), game(4, "d", 20, true)];
        let ids: Vec<i64> = recent(&games, 8).iter().map(|g| g.id).collect();
        assert_eq!(ids, [2, 1]);
        assert_eq!(recent(&games, 1).len(), 1);
    }

    #[test]
    fn recent_skips_dsx() {
        let mut dsx = game(1, "DSX", 50, false);
        (dsx.source, dsx.source_id) = (crate::Source::Steam, "1812620".into());
        let games = [dsx, game(2, "b", 9, false)];
        assert_eq!(recent(&games, 8).iter().map(|g| g.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn stats_value_carries_playtime_games_and_unlocks() {
        let games = [game(7, "Hades", 100, false)];
        let r = recent(&games, 8);
        let v = stats_value(75, 300, &r, &[("Hades".into(), "Escaped".into(), 99)]);
        assert_eq!(v["value"], "1h 15m");
        assert_eq!(v["week"], 300);
        assert_eq!(v["recent"][0]["id"], 7);
        assert_eq!(v["unlocks"][0]["name"], "Escaped");
    }

    #[test]
    fn a_noisy_full_size_cover_still_fits_a_pushed_value() {
        let path = std::env::temp_dir().join(format!("gamut-pb-cover-{}.png", std::process::id()));
        let mut seed = 1u32;
        let img = image::RgbImage::from_fn(300, 450, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        });
        img.save(&path).unwrap();
        let uri = cover_uri(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(uri.len() <= MAX_BYTES && uri.starts_with("data:image/jpeg;base64,"));
    }

    #[test]
    fn notes_wake_a_dimmed_phone() {
        let n = note("🏆 Escaped", "Hades");
        assert_eq!((n["title"].as_str(), n["wake"].as_bool()), (Some("🏆 Escaped"), Some(true)));
    }

    #[test]
    fn card_shows_the_first_unlocks_and_counts_the_rest() {
        let ach = |n: &str, icon: &str| ("Hades".to_string(), Achievement { name: n.into(), description: "d".into(), icon: icon.into(), percent: Some(4.8), ..Default::default() });
        let v = card_value(&[ach("a", "u"), ach("b", ""), ach("c", "u"), ach("d", "u"), ach("e", "u")], 9, &mut |u| Some(format!("i{u}")));
        assert_eq!((v["items"].as_array().unwrap().len(), v["more"].as_u64()), (CARD_ITEMS, Some(2)));
        assert_eq!((v["items"][0]["icon"].as_str(), v["items"][0]["game"].as_str()), (Some("iu"), Some("Hades")));
        assert!(v["items"][1]["icon"].is_null());
    }

    #[test]
    fn three_noisy_icons_fit_one_pushed_value() {
        let mut seed = 1u32;
        let img = image::RgbaImage::from_fn(512, 512, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgba([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8, 128])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert!(icon_uri(png.get_ref()).is_none_or(|u| u.len() * CARD_ITEMS < MAX_BYTES));
        assert!(icon_uri(b"not an image").is_none());
    }

    #[test]
    fn urls_stay_on_this_pc() {
        assert_eq!(url(8765, "/api/push/x"), "http://127.0.0.1:8765/api/push/x");
    }
}
