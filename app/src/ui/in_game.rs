//! The app's side of the in-game overlay (`crate::overlay`): opening it over the running game, controller
//! input while it's up, and what its buttons do.
use super::GamutApp;
use crate::overlay::{self, AchInfo, Job, Snap};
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
        if overlay::take_request() {
            if !overlay::is_open() && !self.cfg.read().unwrap().no_overlay {
                self.overlay_open(ctx);
            }
            // The chord's own presses (L1, PS) mustn't reach the library.
            self.pad.try_iter().for_each(drop);
        }
        {
            let mut sh = self.overlay.lock().unwrap();
            if sh.open && !running.contains(&sh.snap.id) {
                log::info!("overlay: the game exited");
                overlay::close(ctx, &mut sh, false);
            }
        }
        let jobs = std::mem::take(&mut self.overlay.lock().unwrap().jobs);
        for j in jobs {
            match j {
                Job::SaveNotes(id, notes) => self.save_notes(id, &notes),
                Job::Stop(id, force) => {
                    if let Some(g) = self.game(id).cloned() {
                        self.stop_game(&g, force);
                    }
                }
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
        let now = gamut_core::now();
        let started = self.seen_running.get(&g.id).copied().unwrap_or(now);
        let snap = self.overlay_snap(&g, started);
        let pids = snap.pids.clone();
        // The game window, unless Gamut itself is in front.
        let game = front.as_ref().filter(|(_, exe)| !exe.ends_with("gamut.exe")).map(|(h, _)| *h);
        self.overlay.lock().unwrap().reset(snap, game);
        let (h, c) = (self.overlay.clone(), ctx.clone());
        crate::volume::get(pids, move |v| {
            h.lock().unwrap().snap.volume = v;
            c.request_repaint_of(overlay::id());
        });
        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        log::info!("overlay: opening over {} (Gamut {}; front: {:?})", g.name, if self.hidden { "in the tray" } else if minimized { "minimized" } else { "open" }, front.map(|f| f.1));
        overlay::show(ctx, game);
    }

    fn overlay_snap(&self, g: &Game, started: i64) -> Snap {
        let now = gamut_core::now();
        let off = gamut_core::utc_offset();
        let midnight = (now + off).div_euclid(86_400) * 86_400 - off;
        let today_min = self.lib.sessions_since(midnight).unwrap_or_default().iter().filter(|s| s.0 == g.id).map(|s| s.2).sum();
        let list = crate::achievements::GameAch::load(&self.lib, g.id).list;
        let ach = (!list.is_empty()).then(|| ach_info(&list));
        let can_shot = g.source != Source::Steam && !self.cfg.read().unwrap().no_screenshot_key;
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
