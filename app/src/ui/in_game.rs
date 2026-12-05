//! The app's side of the in-game overlay (`crate::overlay`): opening it over the running game, controller
//! input while it's up, and what its buttons do.
use super::GamutApp;
use crate::overlay::{self, Act, AchInfo, Snap};
use gamut_core::{screenshots, Game, Source};

impl GamutApp {
    /// Every pass, also while the window is hidden.
    pub(super) fn overlay_tick(&mut self, ctx: &egui::Context) {
        let running = self.running();
        let now = gamut_core::now();
        self.seen_running.retain(|id, _| running.contains(id));
        for id in &running {
            self.seen_running.entry(*id).or_insert(now);
        }
        let open = self.overlay.lock().unwrap().open;
        if overlay::take_request() {
            if open {
                self.overlay_close(ctx);
            } else if !self.cfg.read().unwrap().no_overlay {
                self.overlay_open(ctx);
            }
            // The chord's own presses (L1, PS) mustn't reach the panel or the library.
            self.pad.try_iter().for_each(drop);
            return;
        }
        if !open {
            return;
        }
        let id = self.overlay.lock().unwrap().snap.id;
        if !running.contains(&id) {
            log::info!("overlay: the game exited");
            self.overlay_close(ctx);
            return;
        }
        let pads: Vec<_> = self.pad.try_iter().collect();
        if !pads.is_empty() {
            self.overlay.lock().unwrap().pad.extend(pads);
            ctx.request_repaint_of(overlay::id());
        }
        let acts = std::mem::take(&mut self.overlay.lock().unwrap().acts);
        for a in acts {
            self.overlay_act(ctx, a);
            if !self.overlay.lock().unwrap().open {
                break;
            }
        }
    }

    fn overlay_open(&mut self, ctx: &egui::Context) {
        let running = self.running();
        let front = gamut_core::screenshots::foreground();
        let games: Vec<Game> = self.games.iter().filter(|g| running.contains(&g.id)).cloned().collect();
        let in_front = front.as_ref().and_then(|(_, exe)| crate::shots::game_for(exe, &games, &running)).map(|g| g.id);
        let Some(g) = pick(&self.seen_running, in_front).and_then(|id| self.game(id)).cloned() else {
            log::info!("overlay: no game is running");
            return;
        };
        if overlay::exclusive_fullscreen() {
            log::info!("overlay: {} is in exclusive fullscreen", g.name);
            crate::popup::show(crate::popup::Popup {
                caption: "Overlay".into(),
                title: g.name.clone(),
                text: "Can't show over exclusive fullscreen. Use borderless or windowed in the game's settings.".into(),
                ..Default::default()
            });
            return;
        }
        let started = self.seen_running.get(&g.id).copied().unwrap_or_else(gamut_core::now);
        let snap = self.overlay_snap(&g, started);
        let pids = snap.pids.clone();
        self.overlay.lock().unwrap().reset(snap);
        // The game window, unless Gamut itself is in front.
        self.overlay_game = front.filter(|(_, exe)| !exe.ends_with("gamut.exe")).map(|(h, _)| h);
        let (h, c) = (self.overlay.clone(), ctx.clone());
        crate::volume::get(pids, move |v| {
            h.lock().unwrap().snap.volume = v;
            c.request_repaint_of(overlay::id());
        });
        log::info!("overlay: opening over {}", g.name);
        overlay::show(ctx, self.overlay_game);
    }

    fn overlay_snap(&self, g: &Game, started: i64) -> Snap {
        let now = gamut_core::now();
        let off = gamut_core::utc_offset();
        let midnight = (now + off).div_euclid(86_400) * 86_400 - off;
        let today_min = self.lib.sessions_since(midnight).unwrap_or_default().iter().filter(|s| s.0 == g.id).map(|s| s.2).sum();
        let list = crate::achievements::GameAch::load(&self.lib, g.id).list;
        let ach = (!list.is_empty()).then(|| ach_info(&list));
        let can_shot = g.source != Source::Steam;
        let shots = if can_shot { session_shots(g, &self.games, started) } else { 0 };
        let mut pids: Vec<u32> = gamut_core::procs::under(&gamut_core::procs::game_dirs(g)).into_iter().map(|(p, _)| p).collect();
        pids.extend(self.workers.sessions.lock().unwrap().get(&g.id).and_then(|s| s.pid()).filter(|p| !pids.contains(p)));
        Snap {
            id: g.id,
            name: g.name.clone(),
            started,
            total_min: g.playtime_min,
            today_min,
            ach,
            notes: g.notes.clone().unwrap_or_default(),
            shots,
            can_shot,
            hdr: gamut_core::hdr::enabled(),
            volume: None,
            pids,
        }
    }

    fn overlay_close(&mut self, ctx: &egui::Context) {
        let (id, notes, before) = {
            let mut sh = self.overlay.lock().unwrap();
            sh.open = false;
            sh.pad.clear();
            (sh.snap.id, sh.snap.notes.clone(), sh.notes_before.clone())
        };
        if notes != before {
            self.save_notes(id, &notes);
        }
        overlay::hide(ctx, self.overlay_game.take());
    }

    fn save_notes(&mut self, id: i64, notes: &str) {
        let r = self.lib.get(id).and_then(|g| {
            let Some(mut g) = g else { return Ok(()) };
            g.notes = Some(notes.trim_end().to_string()).filter(|n| !n.is_empty());
            self.lib.update_user_fields(&g)
        });
        match r {
            Ok(()) => {
                log::info!("overlay: saved notes for game {id}");
                self.reload_one(id);
            }
            Err(e) => self.toasts.error(format!("Couldn't save the notes: {e:#}")),
        }
    }

    fn overlay_act(&mut self, ctx: &egui::Context, a: Act) {
        let (id, pids) = {
            let sh = self.overlay.lock().unwrap();
            (sh.snap.id, sh.snap.pids.clone())
        };
        match a {
            Act::Close => self.overlay_close(ctx),
            Act::Screenshot => {
                self.overlay_close(ctx);
                // Once the game is back in front.
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    crate::shots::trigger();
                });
            }
            Act::Hdr(on) => {
                std::thread::spawn(move || match gamut_core::hdr::set(on) {
                    Ok(_) => log::info!("overlay: HDR {}", if on { "on" } else { "off" }),
                    Err(e) => log::warn!("overlay: HDR switch failed: {e:#}"),
                });
            }
            Act::Volume(v) => crate::volume::set(pids, v),
            Act::CloseGame | Act::ForceClose => {
                self.overlay_close(ctx);
                if let Some(g) = self.game(id).cloned() {
                    self.stop_game(&g, a == Act::ForceClose);
                }
            }
        }
    }
}

/// The game in front if it's running, else the one started last.
fn pick(seen: &std::collections::HashMap<i64, i64>, in_front: Option<i64>) -> Option<i64> {
    in_front.filter(|id| seen.contains_key(id)).or_else(|| seen.iter().max_by_key(|(id, t)| (**t, **id)).map(|(id, _)| *id))
}

fn ach_info(list: &[gamut_core::achievements::Achievement]) -> AchInfo {
    let mut got: Vec<_> = list.iter().filter(|a| a.unlocked > 0).collect();
    got.sort_by_key(|a| std::cmp::Reverse(a.unlocked));
    let mut next: Vec<_> = list.iter().filter(|a| a.unlocked == 0 && !a.hidden).collect();
    next.sort_by(|a, b| b.percent.unwrap_or(0.0).total_cmp(&a.percent.unwrap_or(0.0)));
    AchInfo {
        got: got.len(),
        total: list.len(),
        recent: got.iter().take(3).map(|a| (a.name.clone(), a.description.clone())).collect(),
        next: next.iter().take(3).map(|a| (a.name.clone(), a.description.clone(), a.percent)).collect(),
    }
}

/// Gamut's screenshots of `g` taken since `since`.
fn session_shots(g: &Game, games: &[Game], since: i64) -> usize {
    let dir = screenshots::root().join(screenshots::folder_name(g, games));
    let since = std::time::UNIX_EPOCH + std::time::Duration::from_secs(since.max(0) as u64);
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("webp")))
        .filter(|e| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t >= since))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gamut_core::achievements::Achievement;
    use std::collections::HashMap;

    #[test]
    fn picks_the_game_in_front_else_the_newest() {
        let seen = HashMap::from([(1, 100), (2, 300)]);
        assert_eq!(pick(&seen, Some(1)), Some(1));
        assert_eq!(pick(&seen, Some(9)), Some(2), "not running");
        assert_eq!(pick(&seen, None), Some(2));
        assert_eq!(pick(&HashMap::new(), None), None);
    }

    #[test]
    fn achievement_summary() {
        let a = |name: &str, unlocked: i64, percent: f32, hidden: bool| Achievement {
            name: name.into(),
            unlocked,
            percent: Some(percent),
            hidden,
            ..Default::default()
        };
        let list = [a("Old", 10, 90.0, false), a("New", 20, 50.0, false), a("Rare", 0, 2.0, false), a("Common", 0, 70.0, false), a("Secret", 0, 99.0, true)];
        let i = ach_info(&list);
        assert_eq!((i.got, i.total), (2, 5));
        assert_eq!(i.recent[0].0, "New");
        assert_eq!(i.next.iter().map(|n| n.0.as_str()).collect::<Vec<_>>(), ["Common", "Rare"]);
    }
}
