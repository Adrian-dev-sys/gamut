//! The app's side of the in-game overlay (`crate::overlay`): opening it over the running game, keeping its
//! screenshots current, and what its buttons ask the app to do.
use super::GamutApp;
use crate::overlay::{self, AchInfo, AchRow, Job, Slot, Snap};
use gamut_core::achievements::Achievement;
use gamut_core::steam_stats::Progress;
use gamut_core::Game;
use std::collections::HashMap;

impl GamutApp {
    /// Every pass, also while the window is hidden.
    pub(super) fn overlay_tick(&mut self, ctx: &egui::Context) {
        let running = self.running();
        let now = gamut_core::now();
        self.seen_running.retain(|id, _| running.contains(id));
        for id in &running {
            self.seen_running.entry(*id).or_insert(now);
        }
        let off = self.cfg.read().unwrap().no_overlay;
        overlay::set_armed(!off && !running.is_empty());
        if overlay::take_request() {
            if !overlay::is_open() && !off {
                self.overlay_open(ctx);
            }
            // The chord's own presses (L1, PS) mustn't reach the library.
            self.pad.try_iter().for_each(drop);
        }
        let open = {
            let mut sh = self.overlay.lock().unwrap();
            if sh.open && !running.contains(&sh.snap.id) {
                log::info!("overlay: the game exited");
                overlay::close(ctx, &mut sh, false);
            }
            // A screenshot taken from the panel (or F12) shows up on it.
            let id = sh.snap.id;
            if sh.open && self.shots.count(id) != sh.snap.shot_count {
                sh.set_shots(self.shots.recent(id, overlay::SHOTS), self.shots.count(id));
                let jobs = overlay::thumb_jobs(&sh.snap);
                overlay::load(&self.overlay, sh.generation, jobs);
                ctx.request_repaint_of(overlay::id());
            }
            sh.is_shown().then_some(id)
        };
        crate::page_images::open(ctx, "overlay", open);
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
        let (snap, list) = self.overlay_snap(&g, started);
        // The game window, unless Gamut itself is in front.
        let game = front.as_ref().filter(|(_, exe)| !exe.ends_with("gamut.exe")).map(|(h, _)| *h);
        let generation = {
            let mut sh = self.overlay.lock().unwrap();
            sh.reset(snap, game, overlay::foreground());
            sh.generation
        };
        let mut pics: Vec<(Slot, std::path::PathBuf, u32)> = [self.paths.icon(g.id), self.paths.thumb(g.id)].into_iter().find(|p| p.exists()).map(|p| (Slot::Icon, p, 128)).into_iter().collect();
        pics.extend(overlay::thumb_jobs(&self.overlay.lock().unwrap().snap));
        overlay::load(&self.overlay, generation, pics);
        let h = self.overlay.clone();
        crate::volume::get(move |v| {
            let mut sh = h.lock().unwrap();
            if sh.generation == generation {
                sh.snap.volume = v;
                ctx_repaint();
            }
        });
        // Achievement progress from Steam's stats files, off the UI thread.
        if let (Some(app), Some(steam), false) = (g.steam_appid(), gamut_core::steam::steam_path(), list.is_empty()) {
            let h = self.overlay.clone();
            std::thread::spawn(move || {
                let close = close_to_get(&list, &gamut_core::steam_stats::progress(&steam, app));
                let mut sh = h.lock().unwrap();
                if let (true, Some(a)) = (sh.generation == generation, sh.snap.ach.as_mut()) {
                    a.close = close;
                    ctx_repaint();
                }
            });
        }
        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        log::info!("overlay: opening over {} (Gamut {}; front: {:?})", g.name, if self.hidden { "in the tray" } else if minimized { "minimized" } else { "open" }, front.map(|f| f.1));
        overlay::show(game);
    }

    /// The panel's contents, and the game's achievements (for the progress lookup).
    fn overlay_snap(&self, g: &Game, started: i64) -> (Snap, Vec<Achievement>) {
        let now = gamut_core::now();
        let off = gamut_core::utc_offset();
        let midnight = (now + off).div_euclid(86_400) * 86_400 - off;
        let today_min = self.lib.sessions_since(midnight).unwrap_or_default().iter().filter(|s| s.0 == g.id).map(|s| s.2).sum();
        let list = crate::achievements::GameAch::load(&self.lib, g.id).list;
        let snap = Snap {
            id: g.id,
            name: g.name.clone(),
            started,
            total_min: g.playtime_min,
            today_min,
            ach: (!list.is_empty()).then(|| ach_info(&list)),
            notes: g.notes.clone().unwrap_or_default(),
            tint: self.thumbs.page_color(g.id),
            shots: self.shots.recent(g.id, overlay::SHOTS),
            shot_count: self.shots.count(g.id),
            volume: None,
        };
        (snap, list)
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

fn ctx_repaint() {
    overlay::send_repaint();
}

/// The game in front if it's running, else the one started last.
fn pick(seen: &HashMap<i64, i64>, in_front: Option<i64>) -> Option<i64> {
    in_front.filter(|id| seen.contains_key(id)).or_else(|| seen.iter().max_by_key(|(id, t)| (**t, **id)).map(|(id, _)| *id))
}

fn row(a: &Achievement, locked: bool) -> AchRow {
    let icon = if locked && !a.icon_locked.is_empty() { &a.icon_locked } else { &a.icon };
    AchRow { name: a.name.clone(), description: a.description.clone(), icon: icon.clone(), percent: a.percent, progress: None }
}

fn ach_info(list: &[Achievement]) -> AchInfo {
    let mut got: Vec<_> = list.iter().filter(|a| a.unlocked > 0).collect();
    got.sort_by_key(|a| std::cmp::Reverse(a.unlocked));
    let mut common: Vec<_> = list.iter().filter(|a| a.unlocked == 0 && !a.hidden).collect();
    common.sort_by(|a, b| b.percent.unwrap_or(0.0).total_cmp(&a.percent.unwrap_or(0.0)));
    AchInfo {
        got: got.len(),
        total: list.len(),
        recent: got.iter().take(3).map(|a| row(a, false)).collect(),
        close: Vec::new(),
        common: common.iter().take(3).map(|a| row(a, true)).collect(),
    }
}

/// Locked achievements with some progress, furthest along first.
fn close_to_get(list: &[Achievement], progress: &HashMap<String, Progress>) -> Vec<AchRow> {
    let mut v: Vec<(f32, AchRow)> = list
        .iter()
        .filter(|a| a.unlocked == 0 && !a.hidden)
        .filter_map(|a| {
            let p = progress.get(&a.key).filter(|p| p.value > 0.0 && p.value < p.max)?;
            Some((p.value / p.max, AchRow { progress: Some((p.value, p.max)), ..row(a, true) }))
        })
        .collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.into_iter().take(3).map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_game_in_front_else_the_newest() {
        let seen = HashMap::from([(1, 100), (2, 300)]);
        assert_eq!(pick(&seen, Some(1)), Some(1));
        assert_eq!(pick(&seen, Some(9)), Some(2), "not running");
        assert_eq!(pick(&seen, None), Some(2));
        assert_eq!(pick(&HashMap::new(), None), None);
    }

    fn a(name: &str, unlocked: i64, percent: f32, hidden: bool) -> Achievement {
        Achievement { key: name.to_uppercase(), name: name.into(), unlocked, percent: Some(percent), hidden, icon: format!("http://x/{name}.jpg"), icon_locked: format!("http://x/{name}_gray.jpg"), ..Default::default() }
    }

    #[test]
    fn achievement_summary() {
        let list = [a("Old", 10, 90.0, false), a("New", 20, 50.0, false), a("Rare", 0, 2.0, false), a("Common", 0, 70.0, false), a("Secret", 0, 99.0, true)];
        let i = ach_info(&list);
        assert_eq!((i.got, i.total), (2, 5));
        assert_eq!(i.recent[0].name, "New");
        assert_eq!(i.recent[0].icon, "http://x/New.jpg");
        assert_eq!(i.common.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Common", "Rare"]);
        assert_eq!(i.common[0].icon, "http://x/Common_gray.jpg", "locked ones show the gray icon");
    }

    #[test]
    fn close_ones_are_furthest_along() {
        let list = [a("Kills", 0, 5.0, false), a("Miles", 0, 5.0, false), a("Done", 10, 5.0, false), a("Zero", 0, 5.0, false)];
        let p = |value, max| Progress { value, max };
        let progress = HashMap::from([("KILLS".into(), p(45.0, 100.0)), ("MILES".into(), p(9.0, 10.0)), ("DONE".into(), p(5.0, 10.0)), ("ZERO".into(), p(0.0, 10.0))]);
        let c = close_to_get(&list, &progress);
        assert_eq!(c.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Miles", "Kills"]);
        assert_eq!(c[0].progress, Some((9.0, 10.0)));
    }
}
