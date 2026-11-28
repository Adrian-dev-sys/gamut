//! Library health dialog: broken games and likely duplicates, checked off-thread.
use crate::theme::{self, ACCENT, TEXT_DIM};
use crate::ui::dialog_header;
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
    /// Store picked for "keep this store's copies" on every group, awaiting confirmation.
    keep_store: Option<String>,
}

pub enum HealthOut {
    Edit(i64),
    Remove(i64),
    /// Remove the other copies of a duplicate; optionally add their playtime to the kept one.
    KeepOnly { keep: i64, remove: Vec<i64>, move_playtime: bool },
    /// Hide these copies (other stores' ones); they stay in the library.
    Hide(Vec<i64>),
    /// Settings changed (ignore list, skipped platforms).
    Save,
    Close,
}

impl HealthDialog {
    pub fn new(settings: health::Settings, games: &[Game]) -> Self {
        let mut d = HealthDialog { settings, issues: Vec::new(), rx: None, stale: false, skip_input: String::new(), keep: None, keep_store: None };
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

    pub fn show(&mut self, ctx: &egui::Context, games: &[Game], platforms: &[(String, usize)]) -> Option<HealthOut> {
        if let Some(r) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.issues, self.rx) = (r, None);
        }
        if self.rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let (mut out, mut open) = (None, true);
        let screen = ctx.content_rect();
        let size = egui::vec2(820.0_f32.min(screen.width() - 80.0), 700.0_f32.min(screen.height() - 100.0));
        let resp = theme::dialog(ctx, "library_health", false, |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            dialog_header(ui, "Library health", &mut open);
            let issues = self.issues.clone();
            let (dups, rest): (Vec<&Issue>, Vec<&Issue>) = issues.iter().partition(|i| i.problem == Problem::Duplicate);
            let (stores, rest): (Vec<&Issue>, Vec<&Issue>) = rest.into_iter().partition(|i| i.problem == Problem::OtherStores);
            let (absent, broken): (Vec<&Issue>, Vec<&Issue>) = rest.into_iter().partition(|i| i.problem == Problem::NotInstalled);
            ui.horizontal(|ui| {
                ui.label(if self.rx.is_some() {
                    "Checking…".to_string()
                } else if self.issues.is_empty() {
                    "Nothing wrong found.".to_string()
                } else {
                    format!(
                        "{} can't start · {} possible duplicates · {} on several stores · {} not installed",
                        broken.len(),
                        dups.len(),
                        stores.len(),
                        absent.len()
                    )
                });
                if ui.add_enabled(self.rx.is_none(), egui::Button::new("Check again")).clicked() {
                    self.run(games);
                }
            });
            ui.collapsing("Settings", |ui| {
                ui.label("Don't check these platforms").on_hover_text("Games you play on the console itself, for example.");
                let before = self.settings.skip_platforms.clone();
                crate::editor::chips(ui, "health_skip", &mut self.settings.skip_platforms, &mut self.skip_input, platforms, "add a platform");
                if self.settings.skip_platforms != before {
                    out = Some(HealthOut::Save);
                }
                let n = self.settings.ignored.len();
                if n > 0 && ui.button(format!("Show {n} ignored again")).clicked() {
                    self.settings.ignored.clear();
                    out = Some(HealthOut::Save);
                }
            });
            ui.add_space(6.0);
            let mut ignore: Vec<String> = Vec::new();
            egui::ScrollArea::vertical().max_height(ui.available_height()).auto_shrink([false, false]).show(ui, |ui| {
                let find = |id: i64| games.iter().find(|g| g.id == id);
                let mut single = |ui: &mut Ui, list: &[&Issue]| {
                    for issue in list {
                        let Some(g) = issue.ids.first().and_then(|&id| find(id)) else { continue };
                        card(ui, |ui| {
                            ui.horizontal(|ui| {
                                title(ui, g);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                            });
                            ui.label(theme::hint(&issue.problem.describe()));
                        });
                    }
                };
                if !broken.is_empty() {
                    theme::section(ui, &format!("CAN'T START ({})", broken.len()));
                    ui.label(theme::hint("Nothing to launch, or the files moved. Edit to point at the new location, or Remove if it's gone for good."));
                    single(ui, &broken);
                    ui.add_space(8.0);
                }
                if !absent.is_empty() {
                    egui::CollapsingHeader::new(theme::caption(&format!("NOT INSTALLED ({})", absent.len()))).id_salt("health_absent").show(ui, |ui| {
                        ui.label(theme::hint(
                            "Imported as not installed, with nothing to start. Edit to add the exe if you have it, Remove it, or Ignore it to keep it as a wishlist/owned entry.",
                        ));
                        single(ui, &absent);
                    });
                    ui.add_space(8.0);
                }
                if !dups.is_empty() {
                    theme::section(ui, &format!("POSSIBLE DUPLICATES ({})", dups.len()));
                    ui.label(theme::hint(
                        "The same game was added more than once for one platform. Pick the copy to keep (the one marked \"suggested\" \
                         it can start and has the most playtime and details). \"Not a duplicate\" hides the group.",
                    ));
                    for issue in &dups {
                        let gs: Vec<&Game> = issue.ids.iter().filter_map(|&id| find(id)).collect();
                        if gs.len() < 2 {
                            continue;
                        }
                        let best = gs.iter().max_by_key(|g| keep_score(g)).map(|g| g.id);
                        let mut cancel = false;
                        card(ui, |ui| {
                            ui.horizontal(|ui| {
                                title(ui, gs[0]);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button("Not a duplicate").on_hover_text("Keep all copies and don't report them again").clicked() {
                                        ignore.push(issue.key.clone());
                                    }
                                });
                            });
                            for g in &gs {
                                ui.separator();
                                copy_row(ui, g, best == Some(g.id), &mut out, &issue.key, &mut self.keep);
                            }
                            if let Some((_, keep, mv)) = self.keep.as_mut().filter(|(k, ..)| *k == issue.key) {
                                let others: Vec<&Game> = gs.iter().copied().filter(|g| g.id != *keep).collect();
                                let gone = |g: &&&Game| g.source != Source::Steam;
                                let mins: i64 = others.iter().filter(gone).map(|g| g.playtime_min).sum();
                                ui.separator();
                                ui.label(format!(
                                    "Remove the other {} cop{} from the library? Their files aren't touched.",
                                    others.len(),
                                    if others.len() == 1 { "y" } else { "ies" }
                                ));
                                if others.iter().any(|g| g.source == Source::Steam) {
                                    ui.label(theme::hint("The Steam copy is hidden instead: Steam would add it back."));
                                }
                                if mins > 0 {
                                    ui.checkbox(mv, format!("Add their playtime ({}) to the kept copy", util::playtime(mins)));
                                }
                                ui.horizontal(|ui| {
                                    if ui.button(RichText::new("Remove the others").color(ACCENT())).clicked() {
                                        out = Some(HealthOut::KeepOnly { keep: *keep, remove: others.iter().map(|g| g.id).collect(), move_playtime: *mv && mins > 0 });
                                    }
                                    if ui.button("Cancel").clicked() {
                                        cancel = true;
                                    }
                                });
                            }
                            if cancel {
                                self.keep = None;
                            }
                        });
                    }
                    ui.add_space(8.0);
                }
                if !stores.is_empty() {
                    egui::CollapsingHeader::new(theme::caption(&format!("OWNED ON SEVERAL STORES ({})", stores.len())))
                        .id_salt("health_stores")
                        .default_open(true)
                        .show(ui, |ui| other_stores(ui, &stores, games, &mut self.keep_store, &mut ignore, &mut out));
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
        if !open || resp.should_close() {
            out = Some(HealthOut::Close);
        }
        out
    }
}

/// Games with one copy per store: hide the copies from the other stores, or keep them all.
fn other_stores(ui: &mut Ui, issues: &[&Issue], games: &[Game], keep_store: &mut Option<String>, ignore: &mut Vec<String>, out: &mut Option<HealthOut>) {
    let groups: Vec<(&Issue, Vec<&Game>)> = issues
        .iter()
        .map(|i| (*i, i.ids.iter().filter_map(|id| games.iter().find(|g| g.id == *id)).collect::<Vec<_>>()))
        .filter(|(_, gs)| gs.len() > 1)
        .collect();
    let others = |gs: &[&Game], keep: &str| -> Vec<i64> { gs.iter().filter(|g| health::store(g) != keep).map(|g| g.id).collect() };
    ui.label(theme::hint(
        "One copy per store, sometimes a different edition. Hidden copies stay in the library (Hidden filter) and nothing \
         is uninstalled. \"Keep all\" stops listing them.",
    ));
    let mut names: Vec<&str> = groups.iter().flat_map(|(_, gs)| gs.iter().map(|g| health::store(g))).collect();
    names.sort_unstable();
    names.dedup();
    ui.horizontal_wrapped(|ui| {
        ui.label("For every game here:");
        for s in &names {
            if ui.button(format!("Keep {s}")).on_hover_text(format!("Hide the other copies of games that have a {s} one")).clicked() {
                *keep_store = Some(s.to_string());
            }
        }
        if ui.button("Keep all").clicked() {
            ignore.extend(groups.iter().map(|(i, _)| i.key.clone()));
        }
    });
    if let Some(s) = keep_store.clone() {
        let ids: Vec<i64> = groups.iter().filter(|(_, gs)| gs.iter().any(|g| health::store(g) == s)).flat_map(|(_, gs)| others(gs, &s)).collect();
        let installed = ids.iter().filter(|id| games.iter().any(|g| g.id == **id && g.installed)).count();
        ui.horizontal(|ui| {
            let note = if installed > 0 { format!(" ({installed} installed)") } else { String::new() };
            ui.label(format!("Hide {} copies{note} that aren't from {s}?", ids.len()));
            if ui.add_enabled(!ids.is_empty(), egui::Button::new(RichText::new("Hide them").color(ACCENT()))).clicked() {
                *out = Some(HealthOut::Hide(ids));
                *keep_store = None;
            }
            if ui.button("Cancel").clicked() {
                *keep_store = None;
            }
        });
    }
    for (issue, gs) in &groups {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                title(ui, gs[0]);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Keep all").clicked() {
                        ignore.push(issue.key.clone());
                    }
                });
            });
            for g in gs {
                ui.horizontal(|ui| {
                    let s = health::store(g);
                    let state = if g.installed { ", installed" } else { "" };
                    let played = if g.playtime_min > 0 { format!(", {} played", util::playtime(g.playtime_min)) } else { String::new() };
                    ui.label(format!("{s}: {}", g.name));
                    ui.label(theme::hint(format!("{state}{played}").trim_start_matches(", ")));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(format!("Keep {s}")).on_hover_text("Hide the copies from other stores").clicked() {
                            *out = Some(HealthOut::Hide(others(gs, s)));
                        }
                    });
                });
            }
        });
    }
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.add_space(4.0);
}

fn title(ui: &mut Ui, g: &Game) {
    ui.label(RichText::new(&g.name).strong().size(15.0));
    ui.label(RichText::new(health::platform(g)).color(TEXT_DIM()));
}

/// One copy of a duplicate: how it starts on the first line, where it came from and what it has below.
fn copy_row(ui: &mut Ui, g: &Game, suggested: bool, out: &mut Option<HealthOut>, key: &str, keep: &mut Option<(String, i64, bool)>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            let head = if suggested { format!("{}  (suggested)", launcher(g)) } else { launcher(g) };
            ui.label(if suggested { RichText::new(head).color(ACCENT()) } else { RichText::new(head) });
            ui.label(theme::hint(&details(g)));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Keep only this").clicked() {
                *keep = Some((key.to_string(), g.id, true));
            }
            if ui.button("Edit…").clicked() {
                *out = Some(HealthOut::Edit(g.id));
            }
        });
    });
}

/// "Steam", "Azahar · Fire Emblem Awakening.3ds", "…\Game\game.exe", "No launcher (GOG)".
fn launcher(g: &Game) -> String {
    if g.source == Source::Steam {
        return "Steam".into();
    }
    let Some(exe) = g.exe.as_deref().filter(|e| !e.trim().is_empty()) else {
        return match g.store.as_deref().filter(|s| !s.is_empty()) {
            Some(s) => format!("No launcher ({s})"),
            None => "No launcher".into(),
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
        g.store.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "Added in Gamut".into())
    };
    let played = if g.playtime_min > 0 { format!("{} played", util::playtime(g.playtime_min)) } else { "never played".into() };
    let cover = if g.has_cover { "has cover" } else { "no cover" };
    format!("{from} · added {} · {played} · {cover}", util::date(g.added))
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
