//! "What to play?": a few random games that fit how long you want to play, from HowLongToBeat times.
use super::*;
use crate::dialog::{self, Look};
use gamut_core::hltb::Times;
use std::collections::HashMap;

/// Main-story length buckets (hours), with labels.
const LENGTHS: [(&str, f32, f32); 5] = [("Any length", 0.0, f32::MAX), ("Under 5 h", 0.0, 5.0), ("5–15 h", 5.0, 15.0), ("15–40 h", 15.0, 40.0), ("Over 40 h", 40.0, f32::MAX)];
const SHOWN: usize = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Progress {
    Any,
    NeverPlayed,
    NotFinished,
}

pub struct PlayPick {
    pub length: usize,
    pub installed: bool,
    pub progress: Progress,
    /// Games with no HowLongToBeat time yet count for any length.
    pub unknown: bool,
    times: HashMap<i64, Times>,
    picks: Vec<i64>,
    seed: u64,
}

/// Finished, or given up on: not suggested as "not finished".
fn finished(g: &Game) -> bool {
    matches!(g.completion.as_deref(), Some("Beaten" | "Completed" | "Abandoned"))
}

impl PlayPick {
    pub fn new(times: HashMap<i64, Times>) -> Self {
        let mut p = PlayPick { length: 0, installed: true, progress: Progress::NotFinished, unknown: true, times, picks: Vec::new(), seed: random() };
        p.seed |= 1;
        p
    }

    /// Hours of a game's main story; None when unknown.
    fn hours(&self, id: i64) -> Option<f32> {
        let t = self.times.get(&id).filter(|t| t.id > 0)?;
        let s = if t.main > 0 { t.main } else { t.plus.max(t.full) };
        (s > 0).then(|| s as f32 / 3600.0)
    }

    /// Games that fit the choices (indexes into `games`).
    pub fn candidates(&self, games: &[Game]) -> Vec<usize> {
        let (_, lo, hi) = LENGTHS[self.length];
        (0..games.len())
            .filter(|&i| {
                let g = &games[i];
                let progress = match self.progress {
                    Progress::Any => true,
                    Progress::NeverPlayed => g.playtime_min == 0 && !finished(g),
                    Progress::NotFinished => !finished(g),
                };
                let length = self.length == 0 || self.hours(g.id).map_or(self.unknown, |h| h >= lo && h < hi);
                !g.hidden && (!self.installed || g.installed) && progress && length
            })
            .collect()
    }

    /// New random picks.
    pub fn shuffle(&mut self, games: &[Game]) {
        let mut c = self.candidates(games);
        self.picks.clear();
        while !c.is_empty() && self.picks.len() < SHOWN {
            // xorshift: no extra crate.
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            let i = c.swap_remove((self.seed % c.len() as u64) as usize);
            self.picks.push(games[i].id);
        }
    }

    /// The dialog's body; returns (game, play it) when a cover or Play is clicked. `cover` gives a game's cover texture.
    fn ui(&mut self, ui: &mut Ui, games: &[Game], mut cover: impl FnMut(i64, bool) -> Option<egui::TextureHandle>) -> Option<(i64, bool)> {
        let before = (self.length, self.installed, self.progress, self.unknown);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for (i, (label, ..)) in LENGTHS.iter().enumerate() {
                ui.selectable_value(&mut self.length, i, *label);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.progress, Progress::NotFinished, "Not finished");
            ui.selectable_value(&mut self.progress, Progress::NeverPlayed, "Never played");
            ui.selectable_value(&mut self.progress, Progress::Any, "Any");
        });
        ui.checkbox(&mut self.installed, "Installed only");
        ui.add_enabled_ui(self.length != 0, |ui| ui.checkbox(&mut self.unknown, "Include games without a HowLongToBeat time"));
        if before != (self.length, self.installed, self.progress, self.unknown) {
            self.shuffle(games);
        }
        ui.add_space(8.0);
        let mut out = None;
        if self.picks.is_empty() {
            ui.label(theme::note("No game fits these choices."));
        }
        // Covers side by side: something to look at, not a list of names. Clicking one shows the game.
        let gap = 12.0;
        let w = ((ui.available_width() - gap * (SHOWN - 1) as f32) / SHOWN as f32).floor();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &id in &self.picks {
                let Some(g) = games.iter().find(|g| g.id == id) else { continue };
                ui.allocate_ui_with_layout(vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(w);
                    let (rect, r) = ui.allocate_exact_size(vec2(w, (w * 1.5).round()), Sense::click());
                    let p = ui.painter();
                    p.add(theme::card_shadow().as_shape(rect, 8));
                    match cover(id, g.has_cover) {
                        Some(t) => egui::Image::from_texture(&t).corner_radius(8).paint_at(ui, rect),
                        None => {
                            p.rect_filled(rect, 8.0, theme::well());
                            let text = egui::WidgetText::from(RichText::new(&g.name).color(TEXT_DIM())).into_galley(ui, Some(egui::TextWrapMode::Wrap), w - 20.0, egui::TextStyle::Body);
                            p.galley(rect.center() - text.size() / 2.0, text, TEXT_DIM());
                        }
                    }
                    if r.hovered() {
                        ui.painter().rect_stroke(rect, 8.0, egui::Stroke::new(2.0, ACCENT()), egui::StrokeKind::Inside);
                    }
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Show {}", g.name)).clicked() {
                        out = Some((id, false));
                    }
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(&g.name).strong().color(theme::TEXT())).wrap());
                    let mut facts = vec![self.hours(id).map_or("Length unknown".to_string(), |h| format!("About {} main story", gamut_core::hltb::hours((h * 3600.0) as i64)))];
                    if g.playtime_min > 0 {
                        facts.push(format!("played {}", util::playtime(g.playtime_min)));
                    }
                    if let Some(p) = &g.platform {
                        facts.push(p.clone());
                    }
                    ui.label(theme::note(&facts.join(" · ")));
                    if ui.button("Play").clicked() {
                        out = Some((id, true));
                    }
                });
            }
        });
        ui.add_space(8.0);
        let known = games.iter().filter(|g| !g.hidden && self.hours(g.id).is_some()).count();
        let all = games.iter().filter(|g| !g.hidden).count();
        ui.label(theme::note(&format!("HowLongToBeat times for {} of {} games; the rest are looked up in the background.", crate::stats_tab::num(known as i64), crate::stats_tab::num(all as i64))));
        out
    }
}

impl GamutApp {
    pub(super) fn open_play_pick(&mut self) {
        let mut p = PlayPick::new(self.lib.hltb_all().unwrap_or_default());
        p.shuffle(&self.games);
        self.play_pick = Some(p);
    }

    pub(super) fn play_pick_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.play_pick.as_mut() else { return };
        let (games, thumbs) = (&self.games, &mut self.thumbs);
        let mut chosen = None;
        let buttons = [("Shuffle", Look::Main, ""), ("Close", Look::Plain, "")];
        let a = dialog::ask(ctx, "play_pick", "What to play?", false, "A few games that fit how long you want to play.", "", |ui| chosen = p.ui(ui, games, |id, has| thumbs.get(id, has).cloned()), &buttons);
        if a.clicked == Some(0) {
            p.shuffle(games);
        }
        if a.clicked == Some(1) || a.closed || chosen.is_some() {
            self.play_pick = None;
        }
        if let Some((id, play)) = chosen {
            let verb = if play { gamut_core::links::Verb::Play } else { gamut_core::links::Verb::Open };
            self.open_link(ctx, verb, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: i64, installed: bool, mins: i64, status: Option<&str>) -> Game {
        let mut g = Game::new_custom(format!("Game {id}"), None);
        (g.id, g.installed, g.playtime_min, g.completion) = (id, installed, mins, status.map(str::to_string));
        g
    }

    #[test]
    fn picks_fit_the_choices() {
        let games = vec![game(1, true, 0, None), game(2, true, 90, None), game(3, false, 0, None), game(4, true, 300, Some("Beaten")), game(5, true, 0, None)];
        let t = |main: i64| Times { id: 9, main: main * 3600, plus: 0, full: 0, fetched: 1 };
        let mut p = PlayPick::new(HashMap::from([(1, t(3)), (2, t(20)), (3, t(3)), (4, t(3))]));
        let ids = |p: &PlayPick| p.candidates(&games).into_iter().map(|i| games[i].id).collect::<Vec<_>>();
        assert_eq!(ids(&p), [1, 2, 5], "installed, not finished");
        p.progress = Progress::NeverPlayed;
        assert_eq!(ids(&p), [1, 5]);
        p.length = 1;
        assert_eq!(ids(&p), [1, 5], "no time yet: still in");
        p.unknown = false;
        assert_eq!(ids(&p), [1]);
        (p.progress, p.installed, p.length) = (Progress::Any, false, 3);
        assert_eq!(ids(&p), [2]);
        p.length = 0;
        p.shuffle(&games);
        assert_eq!(p.picks.len(), 3);
        assert!(p.picks.iter().all(|id| games.iter().any(|g| g.id == *id)));
        let mut sorted = p.picks.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 3, "no game twice");
    }

    #[test]
    fn choosing_a_length_reshuffles_and_play_answers() {
        let _colors = theme::COLORS.read();
        let games = vec![game(1, true, 0, None), game(2, true, 0, None)];
        let p = std::cell::RefCell::new(PlayPick::new(HashMap::from([(2, Times { id: 9, main: 3 * 3600, plus: 0, full: 0, fetched: 1 })])));
        p.borrow_mut().shuffle(&games);
        let out = std::cell::Cell::new(None);
        let mut run = crate::dialog::testing::Run::new(vec2(900.0, 900.0));
        let mut draw = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("pick")).show(ctx, |ui| {
                ui.set_width(600.0);
                if let Some(o) = p.borrow_mut().ui(ui, &games, |_, _| None) {
                    out.set(Some(o));
                }
            });
        };
        run.frames(&mut draw);
        assert_eq!(p.borrow().picks.len(), 2);
        p.borrow_mut().unknown = false;
        run.click("Under 5 h", &mut draw);
        run.frames(&mut draw);
        assert_eq!(p.borrow().picks, [2]);
        assert!(run.texts().iter().any(|t| t.0.starts_with("About 3h main story")));
        run.click("Play", &mut draw);
        assert_eq!(out.get(), Some((2, true)));
    }
}
