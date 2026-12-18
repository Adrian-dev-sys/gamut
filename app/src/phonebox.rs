//! Keeps PhoneBox up to date (see `gamut_core::phonebox`): the running game, playtime and recent games,
//! the HDR state, and a notification per new achievement. One thread, polling; failures only log.
use gamut_core::config::Config;
use gamut_core::db::Library;
use gamut_core::phonebox::{self as pb, KEY_GAME, KEY_STATS};
use gamut_core::{Paths, Source};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(2);
const STATS_EVERY: Duration = Duration::from_secs(300);
/// The achievements table has no index on unlock time: look less often.
const UNLOCKS_EVERY: Duration = Duration::from_secs(20);

static CHECK_UNLOCKS: AtomicBool = AtomicBool::new(false);

/// New unlocks were just saved: announce them at the next tick.
pub fn check_unlocks() {
    CHECK_UNLOCKS.store(true, Ordering::Relaxed);
}

pub fn start(paths: Paths, cfg: Arc<RwLock<Config>>, running: Arc<Mutex<HashSet<i64>>>, steam: Arc<AtomicU32>) {
    std::thread::spawn(move || Watch { paths, cfg, running, steam, st: State::default() }.run());
}

struct Watch {
    paths: Paths,
    cfg: Arc<RwLock<Config>>,
    running: Arc<Mutex<HashSet<i64>>>,
    steam: Arc<AtomicU32>,
    st: State,
}

#[derive(Default)]
struct State {
    /// What PhoneBox was last told; None until it took it.
    game: Option<Option<i64>>,
    hdr: Option<bool>,
    stats_at: Option<Instant>,
    /// Newest unlock already announced (None: not looked yet, so the backlog isn't announced).
    seen: Option<i64>,
    covers: HashMap<i64, Option<String>>,
    unlocks_at: Option<Instant>,
    /// When to send the phone back from an achievement card to the game.
    back_at: Option<Instant>,
    /// The Steam appid last looked up, and its game.
    steam_game: (u32, Option<i64>),
    on: bool,
}

impl Watch {
    fn run(mut self) {
        let mut lib = None;
        loop {
            std::thread::sleep(TICK);
            let s = self.cfg.read().unwrap().phonebox.clone();
            if !s.enabled {
                if self.st.on {
                    let _ = pb::remove(s.port, KEY_GAME);
                    let _ = pb::remove(s.port, pb::KEY_BACK);
                    self.st = State::default();
                }
                lib = None;
                continue;
            }
            self.st.on = true;
            if lib.is_none() {
                lib = Library::open(&self.paths.db).map_err(|e| log::warn!("PhoneBox: {e:#}")).ok();
            }
            let Some(l) = lib.as_ref() else { continue };
            self.game(l, s.port);
            self.hdr(s.port);
            if self.st.back_at.is_some_and(|t| Instant::now() >= t) {
                self.st.back_at = None;
                let _ = pb::push_back(s.port);
            }
            if CHECK_UNLOCKS.swap(false, Ordering::Relaxed) || self.st.unlocks_at.is_none_or(|t| t.elapsed() >= UNLOCKS_EVERY) {
                self.st.unlocks_at = Some(Instant::now());
                self.unlocks(l, s.port);
            }
            if self.st.stats_at.is_none_or(|t| t.elapsed() >= STATS_EVERY) {
                self.stats(l, s.port);
            }
        }
    }

    /// The game being played: one Gamut started, else the Steam game that's running.
    fn current(&mut self, l: &Library) -> Option<i64> {
        if let Some(id) = self.running.lock().unwrap().iter().min().copied() {
            return Some(id);
        }
        let app = self.steam.load(Ordering::Relaxed);
        if app != self.st.steam_game.0 {
            let id = (app != 0).then(|| l.all().ok()?.into_iter().find(|g| g.source == Source::Steam && g.steam_appid() == Some(app)).map(|g| g.id)).flatten();
            self.st.steam_game = (app, id);
        }
        self.st.steam_game.1
    }

    fn game(&mut self, l: &Library, port: u16) {
        let now = self.current(l);
        if self.st.game == Some(now) {
            return;
        }
        let r = match now.and_then(|id| l.get(id).ok().flatten()) {
            Some(g) => {
                let cover = self.cover(g.id);
                pb::push(port, KEY_GAME, &pb::game_value(&g, unix_now(), cover.as_deref()))
            }
            None => pb::remove(port, KEY_GAME),
        };
        match r {
            Ok(()) => {
                // Playtime is recorded once the game exits: refresh the stats then (and soon after).
                if self.st.game.is_some() {
                    self.st.stats_at = Instant::now().checked_sub(STATS_EVERY - Duration::from_secs(30));
                }
                self.st.game = Some(now);
                self.st.back_at = None;
                let _ = pb::remove(port, pb::KEY_BACK);
            }
            Err(e) => log::debug!("PhoneBox: {e:#}"),
        }
    }

    fn hdr(&mut self, port: u16) {
        let Some(on) = gamut_core::hdr::enabled() else { return };
        if self.st.hdr != Some(on) && pb::push_hdr(port, on).is_ok() {
            self.st.hdr = Some(on);
        }
    }

    fn unlocks(&mut self, l: &Library, port: u16) {
        let Ok(new) = l.unlocks_after(self.st.seen.unwrap_or(0), 20) else { return };
        let first = self.st.seen.is_none();
        if let Some(t) = new.first().map(|u| u.1.unlocked) {
            self.st.seen = Some(t);
        } else if first {
            self.st.seen = Some(unix_now());
        }
        if first || new.is_empty() {
            return;
        }
        let names = self.names(l, new.iter().map(|u| u.0));
        let new: Vec<_> = new.into_iter().map(|(g, a)| (names.get(&g).cloned().unwrap_or_default(), a)).collect();
        if matches!(self.st.game, Some(Some(_))) {
            // Off first, so setting it again near the card's end counts as new.
            let _ = pb::remove(port, pb::KEY_BACK);
            self.st.back_at = Some(Instant::now() + Duration::from_secs(pb::CARD_SECS - 10));
        }
        if let Err(e) = pb::announce(port, &new, unix_now()) {
            log::debug!("PhoneBox: {e:#}");
        }
        self.stats(l, port);
    }

    fn stats(&mut self, l: &Library, port: u16) {
        let v = match pb::stats(l, unix_now()) {
            Ok(v) => v,
            Err(e) => return log::warn!("PhoneBox stats: {e:#}"),
        };
        let pushed = pb::push(port, KEY_STATS, &v).and_then(|()| pb::push_covers(port, &v, &mut |id| self.cover(id)));
        match pushed {
            Ok(()) => self.st.stats_at = Some(Instant::now()),
            // PhoneBox isn't running: try again in a minute.
            Err(e) => {
                log::debug!("PhoneBox: {e:#}");
                self.st.stats_at = Instant::now().checked_sub(STATS_EVERY - Duration::from_secs(60));
            }
        }
    }

    fn cover(&mut self, id: i64) -> Option<String> {
        let path = self.paths.thumb(id);
        self.st.covers.entry(id).or_insert_with(|| pb::cover_uri(&path)).clone()
    }

    fn names(&self, l: &Library, ids: impl Iterator<Item = i64>) -> HashMap<i64, String> {
        ids.filter_map(|id| Some((id, l.get(id).ok()??.name))).collect()
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}
