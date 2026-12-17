//! PhoneBox (a phone dashboard agent on this PC): pushes the running game, playtime, recent games and new
//! achievements to its local webhook API. Loopback only; off by default.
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
pub fn push_hdr(port: u16, on: bool) -> Result<()> {
    push(port, KEY_HDR, &json!(if on { "on" } else { "off" }))
}

pub fn remove(port: u16, key: &str) -> Result<()> {
    check(agent().delete(url(port, &format!("/api/push/{key}"))).call()?)
}

pub fn notify(port: u16, title: &str, text: &str) -> Result<()> {
    check(agent().post(url(port, "/api/notify")).send_json(json!({ "title": title, "text": text, "level": "ok" }))?)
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
    let mut list: Vec<&Game> = games.iter().filter(|g| !g.hidden && g.last_played > 0).collect();
    list.sort_by_key(|g| std::cmp::Reverse(g.last_played));
    list.truncate(n);
    list
}

/// `gamut-stats`: playtime, recent games (with covers from `cover`) and the latest unlocks.
/// `unlocks`: (game name, achievement, unix time), newest first.
pub fn stats_value(today: i64, week: i64, recent: &[&Game], cover: &mut dyn FnMut(i64) -> Option<String>, unlocks: &[(String, String, i64)]) -> Value {
    let games: Vec<Value> = recent.iter().map(|g| json!({ "id": g.id, "name": g.name, "last": g.last_played, "cover": cover(g.id) })).collect();
    let unlocks: Vec<Value> = unlocks.iter().map(|(game, name, at)| json!({ "game": game, "name": name, "at": at })).collect();
    let mut v = json!({ "value": format_minutes(today), "sub": "today", "today": today, "week": week, "recent": games, "unlocks": unlocks });
    fit(&mut v);
    v
}

/// Drops covers from the end of the list until the value fits PhoneBox's limit.
fn fit(v: &mut Value) {
    let n = v["recent"].as_array().map_or(0, Vec::len);
    for i in (0..n).rev() {
        if v.to_string().len() <= MAX_BYTES {
            return;
        }
        v["recent"][i]["cover"] = Value::Null;
    }
}

/// `gamut-stats` from the library at `now` (unix).
pub fn stats(lib: &Library, now: i64, cover: &mut dyn FnMut(i64) -> Option<String>) -> Result<Value> {
    let games = lib.all()?;
    let (today, week) = played(&lib.sessions_since(now - 8 * 86_400)?, now, crate::utc_offset());
    let names: HashMap<i64, &str> = games.iter().map(|g| (g.id, g.name.as_str())).collect();
    let unlocks: Vec<(String, String, i64)> =
        lib.unlocks_after(0, 5)?.into_iter().map(|(g, n, t)| (names.get(&g).copied().unwrap_or_default().to_string(), n, t)).collect();
    Ok(stats_value(today, week, &recent(&games, 8), cover, &unlocks))
}

pub fn format_minutes(m: i64) -> String {
    match m {
        ..=0 => "0m".into(),
        1..=59 => format!("{m}m"),
        _ => format!("{}h {:02}m", m / 60, m % 60),
    }
}

/// A small JPEG data URI of a thumbnail, for the phone (pushed values carry no files).
pub fn cover_uri(thumb: &Path) -> Option<String> {
    let img = image::open(thumb).ok()?;
    let small = img.resize(90, 135, image::imageops::FilterType::Triangle).to_rgb8();
    let mut jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 60).encode_image(&small).ok()?;
    Some(format!("data:image/jpeg;base64,{}", base64(&jpg)))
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
    fn stats_value_carries_playtime_games_and_unlocks() {
        let games = [game(7, "Hades", 100, false)];
        let r = recent(&games, 8);
        let v = stats_value(75, 300, &r, &mut |id| Some(format!("c{id}")), &[("Hades".into(), "Escaped".into(), 99)]);
        assert_eq!(v["value"], "1h 15m");
        assert_eq!(v["week"], 300);
        assert_eq!(v["recent"][0]["cover"], "c7");
        assert_eq!(v["unlocks"][0]["name"], "Escaped");
    }

    #[test]
    fn covers_are_dropped_from_the_end_until_it_fits() {
        let games: Vec<Game> = (1..=8).map(|i| game(i, "g", 100 - i, false)).collect();
        let r = recent(&games, 8);
        let v = stats_value(0, 0, &r, &mut |_| Some("x".repeat(10_000)), &[]);
        assert!(v.to_string().len() <= MAX_BYTES);
        assert!(v["recent"][0]["cover"].is_string());
        assert!(v["recent"][7]["cover"].is_null());
    }

    #[test]
    fn urls_stay_on_this_pc() {
        assert_eq!(url(8765, "/api/push/x"), "http://127.0.0.1:8765/api/push/x");
    }
}
