//! Library health dialog: broken games and likely duplicates, checked off-thread.
use crate::dialog;
use crate::editor::gap;
use crate::theme::{self, ACCENT, TEXT, TEXT_DIM};
use crate::util;
use crossbeam_channel::Receiver;
use egui::{RichText, Ui};
use gamut_core::health::{self, Issue, Problem};
use gamut_core::{Game, Source};

pub struct HealthDialog {
    /// Working copy of the settings; saved when changed.
    pub settings: health::Settings,
    issues: Vec<Issue>,
    rx: Option<Receiver<Vec<Issue>>>,
    /// The library changed since the last check (re-run once other dialogs close).
    pub stale: bool,
    skip_input: String,
    /// "Keep only this" awaiting confirmation: issue key, kept game, move playtime.
    keep: Option<(String, i64, bool)>,
}

pub enum HealthOut {
    Edit(i64),
    Remove(i64),
    /// Remove the other copies of a duplicate; optionally add their playtime to the kept one.
    KeepOnly { keep: i64, remove: Vec<i64>, move_playtime: bool },
    /// Settings changed (ignore list, skipped platforms).
    Save,
    Close,
}

impl HealthDialog {
    pub fn new(mut settings: health::Settings, games: &[Game]) -> Self {
        // From when games on several stores were listed here.
        settings.ignored.retain(|k| !k.starts_with("stores:"));
        let mut d = HealthDialog { settings, issues: Vec::new(), rx: None, stale: false, skip_input: String::new(), keep: None };
        d.run(games);
        d
    }

    pub fn run(&mut self, games: &[Game]) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let (games, s) = (games.to_vec(), self.settings.clone());
        // File checks can stall on a sleeping or network drive.
        std::thread::spawn(move || {
            let _ = tx.send(health::check(&games, &s));
        });
        (self.rx, self.stale) = (Some(rx), false);
    }

    /// `same`: whether the user grouped two games as versions of one, which aren't duplicates.
    pub fn show(&mut self, ctx: &egui::Context, games: &[Game], platforms: &[(String, usize)], same: &dyn Fn(i64, i64) -> bool) -> Option<HealthOut> {
        if let Some(r) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.issues, self.rx) = (r, None);
        }
        if self.rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let (mut out, mut open) = (None, true);
        let size = dialog::Size::Full(egui::vec2(860.0, 760.0));
        dialog::show(ctx, "library_health", "Library health", size, false, &mut open, |ui| {
            let mut issues = self.issues.clone();
            issues.retain(|i| i.problem != Problem::Duplicate || !i.ids.iter().all(|&id| same(id, i.ids[0])));
            let (dups, rest): (Vec<&Issue>, Vec<&Issue>) = issues.iter().partition(|i| i.problem == Problem::Duplicate);
            let (absent, broken): (Vec<&Issue>, Vec<&Issue>) = rest.into_iter().partition(|i| i.problem == Problem::NotInstalled);
            dialog::bar(ui, |ui| theme::toolbar(ui, |ui| {
                ui.label(if self.rx.is_some() {
                    "Checking…".to_string()
                } else if self.issues.is_empty() {
                    "Nothing wrong found.".to_string()
                } else {
                    format!("{} can't start · {} possible duplicates · {} not installed", broken.len(), dups.len(), absent.len())
                });
                if ui.add_enabled(self.rx.is_none(), egui::Button::new("Check again")).clicked() {
                    self.run(games);
                }
            }));
            let mut ignore: Vec<String> = Vec::new();
            dialog::body(ui, "health", true, false, |ui| {
                theme::card(ui, "Settings", |ui| {
                    ui.label(theme::note("Don't check these platforms (games you play on the console itself, for example):"));
                    let before = self.settings.skip_platforms.clone();
                    crate::editor::chips(ui, "health_skip", &mut self.settings.skip_platforms, &mut self.skip_input, platforms, "add a platform", true);
                    if self.settings.skip_platforms != before {
                        out = Some(HealthOut::Save);
                    }
                    let n = self.settings.ignored.len();
                    if n > 0 && ui.button(format!("Show {n} ignored again")).clicked() {
                        self.settings.ignored.clear();
                        out = Some(HealthOut::Save);
                    }
                });
                gap(ui);
                let find = |id: i64| games.iter().find(|g| g.id == id);
                let mut single = |ui: &mut Ui, list: &[&Issue]| {
                    for issue in list {
                        let Some(g) = issue.ids.first().and_then(|&id| find(id)) else { continue };
                        dialog::item(ui, |ui| {
                            dialog::line(ui, |ui| title(ui, g), |ui| {
                                // A disconnected drive fixes itself; nothing to dismiss.
                                if !matches!(issue.problem, Problem::DriveMissing(_))
                                    && ui.button("Ignore").on_hover_text("It's fine, don't report it again").clicked()
                                {
                                    ignore.push(issue.key.clone());
                                }
                                if ui.button("Remove…").clicked() {
                                    out = Some(HealthOut::Remove(g.id));
                                }
                                if ui.button("Edit…").clicked() {
                                    out = Some(HealthOut::Edit(g.id));
                                }
                            });
                            ui.label(theme::note(&issue.problem.describe()));
                        });
                    }
                };
                if !broken.is_empty() {
                    theme::card(ui, &format!("Can't start ({})", broken.len()), |ui| {
                        ui.label(theme::note("Nothing to launch, or the files moved. Edit to point at the new location, or Remove if it's gone for good."));
                        single(ui, &broken);
                    });
                    gap(ui);
                }
                if !absent.is_empty() {
                    theme::card(ui, &format!("Not installed ({})", absent.len()), |ui| {
                        ui.label(theme::note(
                            "Imported as not installed, with nothing to start. Edit to add the exe if you have it, Remove it, or Ignore it to keep it as a wishlist/owned entry.",
                        ));
                        egui::CollapsingHeader::new("Show them").id_salt("health_absent").show(ui, |ui| single(ui, &absent));
                    });
                    gap(ui);
                }
                if !dups.is_empty() {
                    theme::card(ui, &format!("Possible duplicates ({})", dups.len()), |ui| {
                        ui.label(theme::note(
                            "The same game was added more than once for one platform. Pick the copy to keep (the one marked \"suggested\" \
                             can start and has the most playtime and details). \"Not a duplicate\" hides the group.",
                        ));
                        for issue in &dups {
                            let gs: Vec<&Game> = issue.ids.iter().filter_map(|&id| find(id)).collect();
                            if gs.len() < 2 {
                                continue;
                            }
                            let best = gs.iter().max_by_key(|g| keep_score(g)).map(|g| g.id);
                            let mut cancel = false;
                            dialog::item(ui, |ui| {
                                dialog::line(ui, |ui| title(ui, gs[0]), |ui| {
                                    if ui.button("Not a duplicate").on_hover_text("Keep all copies and don't report them again").clicked() {
                                        ignore.push(issue.key.clone());
                                    }
                                });
                                for g in &gs {
                                    ui.separator();
                                    copy_row(ui, g, best == Some(g.id), &mut out, &issue.key, &mut self.keep);
                                }
                                if let Some((_, keep, mv)) = self.keep.as_mut().filter(|(k, id, _)| *k == issue.key && gs.iter().any(|g| g.id == *id)) {
                                    let others: Vec<&Game> = gs.iter().copied().filter(|g| g.id != *keep).collect();
                                    let gone = |g: &&&Game| g.source != Source::Steam;
                                    let mins: i64 = others.iter().filter(gone).map(|g| g.playtime_min).sum();
                                    ui.separator();
                                    ui.label(format!(
                                        "Remove the other {} cop{} from the library? Their game files aren't touched; save backups Gamut made of them are deleted.",
                                        others.len(),
                                        if others.len() == 1 { "y" } else { "ies" }
                                    ));
                                    if others.iter().any(|g| g.source == Source::Steam) {
                                        ui.label(theme::note("The Steam copy is hidden instead: Steam would add it back."));
                                    }
                                    if mins > 0 {
                                        ui.checkbox(mv, format!("Add their playtime ({}) to the kept copy", util::playtime(mins)));
                                    }
                                    ui.horizontal(|ui| {
                                        let remove = egui::Button::new(RichText::new("Remove the others").strong().color(egui::Color32::WHITE)).fill(theme::DANGER());
                                        if ui.add(remove).clicked() {
                                            out = Some(HealthOut::KeepOnly { keep: *keep, remove: others.iter().map(|g| g.id).collect(), move_playtime: *mv && mins > 0 });
                                        }
                                        if ui.button("Cancel").clicked() {
                                            cancel = true;
                                        }
                                    });
                                }
                            });
                            if cancel {
                                self.keep = None;
                            }
                        }
                    });
                }
            });
            if !ignore.is_empty() {
                self.issues.retain(|i| !ignore.contains(&i.key));
                self.settings.ignored.extend(ignore);
                out = Some(HealthOut::Save);
            }
        });
        if matches!(out, Some(HealthOut::KeepOnly { .. })) {
            self.keep = None;
        }
        if !open {
            out = Some(HealthOut::Close);
        }
        out
    }
}

fn title(ui: &mut Ui, g: &Game) {
    ui.label(RichText::new(&g.name).font(theme::bold(theme::body() + 1.0)).color(TEXT()));
    ui.label(RichText::new(health::platform(g)).color(TEXT_DIM()));
}

/// One copy of a duplicate: how it starts on the first line, where it came from and what it has below.
fn copy_row(ui: &mut Ui, g: &Game, suggested: bool, out: &mut Option<HealthOut>, key: &str, keep: &mut Option<(String, i64, bool)>) {
    let head = if suggested { format!("{}  (suggested)", launcher(g)) } else { launcher(g) };
    let head = if suggested { RichText::new(head).color(ACCENT()) } else { RichText::new(head) };
    dialog::line(ui, |ui| _ = ui.label(head), |ui| {
        if ui.button("Keep only this").clicked() {
            *keep = Some((key.to_string(), g.id, true));
        }
        if ui.button("Edit…").clicked() {
            *out = Some(HealthOut::Edit(g.id));
        }
    });
    ui.label(theme::note(&details(g)));
}

/// "Steam", "Azahar · Fire Emblem Awakening.3ds", "…\Game\game.exe", "No launcher (GOG)".
fn launcher(g: &Game) -> String {
    if g.source == Source::Steam {
        return "Steam".into();
    }
    let Some(exe) = g.exe.as_deref().filter(|e| !e.trim().is_empty()) else {
        return match health::store(g) {
            "" => "No launcher".into(),
            s => format!("No launcher ({s})"),
        };
    };
    let file = |p: &str| std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string());
    // Emulators: the ROM tells copies apart, not the shared emulator exe.
    let rom = g.args.as_deref().unwrap_or("").split('"').skip(1).step_by(2).find(|a| a.contains(['\\', '/'])).map(file);
    let stem = std::path::Path::new(exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    match rom {
        Some(r) => format!("{stem} · {r}"),
        None => short(exe),
    }
}

fn details(g: &Game) -> String {
    let from = if g.playnite_id.is_some() {
        "Playnite import".to_string()
    } else {
        Some(health::store(g)).filter(|s| !s.is_empty()).unwrap_or("Added in Gamut").to_string()
    };
    let played = match g.playtime_min {
        0 if g.last_played > 0 => "no playtime recorded".into(),
        0 => "never played".into(),
        m => format!("{} played", util::playtime(m)),
    };
    let cover = if g.has_cover { "has cover" } else { "no cover" };
    format!("{from} · added {} · {played} · {cover}", util::date(gamut_core::local(g.added)))
}

/// Higher = better copy to keep: can start, played, has art and details, added earlier.
fn keep_score(g: &Game) -> (bool, i64, bool, bool, i64) {
    let starts = g.source == Source::Steam || g.exe.as_deref().is_some_and(|e| !e.trim().is_empty());
    (starts, g.playtime_min, g.has_cover, g.description.is_some(), -g.added)
}

/// The last two path parts ("…\Hades\Hades.exe").
fn short(p: &str) -> String {
    let parts: Vec<&str> = p.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    if parts.len() <= 2 { p.to_string() } else { format!("…\\{}", parts[parts.len() - 2..].join("\\")) }
}

#[cfg(test)]
fn sample() -> (HealthDialog, Vec<Game>) {
    let games: Vec<Game> = (1..=12)
        .map(|id| {
            let mut g = Game::new_custom(if id % 2 == 0 { crate::dialog::testing::LONG.into() } else { format!("Game {id}") }, Some("D:\\Some folder\\A game's own folder\\Game.exe".into()));
            (g.id, g.playtime_min) = (id, id * 100);
            g
        })
        .collect();
    let issue = |ids: Vec<i64>, problem: Problem| Issue { key: format!("{ids:?}"), ids, problem };
    let issues = vec![
        issue(vec![1], Problem::ExeMissing("D:\\Games\\A long folder name\\Another long folder name\\Yet another one\\Game.exe".into())),
        issue(vec![2], Problem::DriveMissing("E:".into())),
        issue(vec![3], Problem::NotInstalled),
        issue(vec![4, 5, 6], Problem::Duplicate),
        issue(vec![7, 8], Problem::Duplicate),
    ];
    let settings = health::Settings { ignored: vec!["x".into()], skip_platforms: vec!["Nintendo Switch".into()], ..Default::default() };
    let keep = Some(("[4, 5, 6]".to_string(), 4, true));
    (HealthDialog { settings, issues, rx: None, stale: false, skip_input: String::new(), keep }, games)
}

#[cfg(test)]
pub fn samples() -> crate::dialog::testing::Samples {
    let (mut d, games) = sample();
    vec![("health", "library_health".into(), Box::new(move |ctx| _ = d.show(ctx, &games, &[], &|_, _| false)))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::testing::Run;

    /// What clicking `text` returns, and the popup after it.
    fn after(text: &str) -> (HealthOut, HealthDialog) {
        let _colors = theme::COLORS.read();
        let (mut d, games) = sample();
        let mut out = Vec::new();
        let mut run = Run::new(egui::vec2(1280.0, 900.0));
        let duplicate = ["Remove the", "Not a", "Keep"].iter().any(|t| text.starts_with(t));
        d.issues = if duplicate { vec![d.issues.remove(3)] } else { vec![d.issues.remove(0)] };
        let mut draw = |ctx: &egui::Context| out.extend(d.show(ctx, &games, &[], &|_, _| false));
        run.frames(&mut draw);
        if duplicate {
            let at = egui::pos2(640.0, 450.0);
            (0..5).for_each(|_| run.scroll(at, -200.0, &mut draw));
            run.frames(&mut draw);
        }
        run.click(text, &mut draw);
        assert!(out.len() <= 1);
        (out.pop().unwrap_or(HealthOut::Close), d)
    }

    #[test]
    fn grouped_versions_arent_duplicates() {
        let _colors = theme::COLORS.read();
        for grouped in [false, true] {
            let (mut d, games) = sample();
            d.issues = vec![d.issues.remove(3)];
            let mut run = Run::new(egui::vec2(1280.0, 900.0));
            let mut draw = |ctx: &egui::Context| _ = d.show(ctx, &games, &[], &|_, _| grouped);
            run.frames(&mut draw);
            (0..5).for_each(|_| run.scroll(egui::pos2(640.0, 450.0), -200.0, &mut draw));
            run.frames(&mut draw);
            let shown = run.texts().iter().any(|t| t.0 == "Not a duplicate");
            assert_eq!(shown, !grouped);
        }
    }

    #[test]
    fn buttons_ask_for_the_right_thing() {
        assert!(matches!(after("Edit…").0, HealthOut::Edit(1)));
        assert!(matches!(after("Remove…").0, HealthOut::Remove(1)));
        let (out, d) = after("Ignore");
        assert!(matches!(out, HealthOut::Save) && d.issues.is_empty() && d.settings.ignored.len() == 2);
        assert!(matches!(after("Show 1 ignored again"), (HealthOut::Save, d) if d.settings.ignored.is_empty()));
        assert!(matches!(after("Not a duplicate").0, HealthOut::Save));
        let (out, d) = after("Remove the others");
        assert!(matches!(out, HealthOut::KeepOnly { keep: 4, remove, move_playtime: true } if remove == [5, 6]));
        assert!(d.keep.is_none());
        assert!(matches!(after("Keep only this").1.keep, Some((_, 6, true))));
    }
}
