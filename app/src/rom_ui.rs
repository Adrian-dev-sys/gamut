//! Emulators page of the scan popup: their settings, and a review of what a scan found (docs/emulators.md).
use crate::dialog;
use crate::editor::{self, field_ui, gap, row, scaled};
use crate::theme::{self, TEXT, TEXT_DIM};
use crossbeam_channel::Receiver;
use egui::{RichText, Ui};
use gamut_core::roms::{self, Emulator, Found, RomScan, State};
use gamut_core::scanner::key;
use gamut_core::Game;
use std::path::Path;

pub struct RomPage {
    pub settings: RomScan,
    busy: Option<Receiver<anyhow::Result<Done>>>,
    review: Option<Review>,
    error: Option<String>,
}

enum Done {
    Emulators(Vec<Emulator>),
    Games(Vec<Found>, Vec<String>),
}

struct Review {
    rows: Vec<Row>,
    /// Emulators that couldn't be scanned.
    problems: Vec<String>,
    known: usize,
    show_ignored: bool,
}

struct Row {
    f: Found,
    on: bool,
}

impl Row {
    fn new(f: Found) -> Row {
        let on = f.state != State::New || !f.ignored && !f.twin;
        let mut r = Row { f, on };
        // Removing a library entry is never pre-ticked.
        r.on &= !r.removes();
        r
    }

    fn picked(&self) -> bool {
        self.on && (self.f.state != State::New || !self.f.name.trim().is_empty())
    }

    fn removes(&self) -> bool {
        matches!(&self.f.state, State::Fix(x) if x.keep.is_some())
    }
}

impl Review {
    fn new(found: Vec<Found>, problems: Vec<String>) -> Review {
        let all = found.len();
        let rows: Vec<Row> = found.into_iter().filter(|f| f.state != State::Known).map(Row::new).collect();
        Review { known: all - rows.len(), rows, problems, show_ignored: false }
    }
}

/// What a scan's fix or link does to the library.
fn change(f: &Found) -> Option<(&str, String)> {
    let file = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().to_string();
    match &f.state {
        State::Link(_, name) => Some((name, format!("Starts {} in {}.", file(&f.path), f.emulator))),
        State::Fix(x) => {
            let text = match (&x.keep, &x.platform) {
                (Some((_, keep)), Some((old, new))) => format!(
                    "This is a {new} game. Your {new} entry \"{keep}\" will start it, and the {old} entry \"{}\" is removed. The game's file stays.",
                    x.name
                ),
                (_, Some((old, new))) => format!("Platform: {old} changes to {new}."),
                _ => format!("Starts an update now. Will start the game: {}", file(&f.path)),
            };
            Some((&x.name, text))
        }
        State::New | State::Known => None,
    }
}

impl RomPage {
    pub fn new(settings: RomScan) -> RomPage {
        RomPage { settings, busy: None, review: None, error: None }
    }

    pub fn reviewing(&self) -> bool {
        self.review.is_some()
    }

    /// Takes the result of a finished search or scan.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.busy else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(crossbeam_channel::TryRecvError::Empty) => return ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(_) => Err(anyhow::anyhow!("It stopped unexpectedly (see gamut.log).")),
        };
        self.busy = None;
        match r {
            Ok(Done::Emulators(v)) => {
                if v.is_empty() {
                    self.error = Some("No emulators Gamut knows were found in that folder.".into());
                }
                self.settings.emulators = v;
            }
            Ok(Done::Games(found, problems)) => self.review = Some(Review::new(found, problems)),
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> anyhow::Result<Done> + Send + 'static) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        (self.error, self.busy) = (None, Some(rx));
    }

    pub fn error_bar(&self, ui: &mut Ui) {
        if let Some(e) = &self.error {
            dialog::bar(ui, |ui| ui.colored_label(theme::DANGER_TEXT(), e));
        }
    }

    /// `games`: the library, copied only when something starts.
    pub fn fields(&mut self, ui: &mut Ui, games: impl FnOnce() -> Vec<Game>) {
        let mut find = false;
        let idle = self.busy.is_none();
        let s = &mut self.settings;
        theme::card(ui, "Emulators", |ui| {
            row(ui, "Folder", |ui| pick(ui, &mut s.dir, "D:\\Emulators", true));
            find = ui.add_enabled(idle && !s.dir.trim().is_empty(), egui::Button::new("Find emulators")).clicked();
            ui.label(theme::note(
                "Finds the emulators in that folder, set up like the ones your games already use. \
                 Emulators already listed keep their settings.",
            ));
            ui.add_enabled(s.reviewed, egui::Checkbox::new(&mut s.auto, "Add new games when Gamut starts"));
            ui.label(theme::note(if s.reviewed {
                "Only clearly new games. Nothing that's already in the library changes, and games you left unticked stay out."
            } else {
                "Review a scan first to turn this on."
            }));
        });
        for e in &mut s.emulators {
            gap(ui);
            let name = e.name().to_string();
            ui.push_id(&e.kind, |ui| {
                theme::card(ui, &name, |ui| {
                    ui.checkbox(&mut e.on, "Scan its games");
                    if e.on {
                        row(ui, "Exe", |ui| pick(ui, &mut e.exe, "", false));
                        row(ui, "Games folder", |ui| pick(ui, &mut e.games, "", true));
                        row(ui, "Arguments", |ui| {
                            let w = ui.available_width();
                            field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut e.args).hint_text("\"{rom}\"").desired_width(w)))
                                .on_hover_text("{rom}: the game's file. {id}: its title id. {core}: RetroArch's core.");
                        });
                    }
                });
            });
        }
        if find {
            let (dir, old, games) = (s.dir.trim().to_string(), s.emulators.clone(), games());
            self.start(ui.ctx(), move || Ok(Done::Emulators(roms::find_emulators(Path::new(&dir), &old, &games)?)));
        }
    }

    /// Returns whether Close was clicked.
    pub fn footer(&mut self, ui: &mut Ui, games: impl FnOnce() -> Vec<Game>) -> bool {
        dialog::footer(ui, "", |ui| {
            let idle = self.busy.is_none();
            let label = if idle { "Scan" } else { "Scanning…" };
            if dialog::main_button(ui, idle && self.settings.emulators.iter().any(|e| e.on), label).clicked() {
                let (s, games) = (self.settings.clone(), games());
                self.start(ui.ctx(), move || {
                    let (found, problems) = roms::scan(&s, &games);
                    Ok(Done::Games(found, problems))
                });
            }
            if !idle {
                ui.spinner();
            }
            dialog::button(ui, true, "Close").clicked()
        })
    }

    /// The picked changes once the review is confirmed.
    pub fn review(&mut self, ui: &mut Ui) -> Option<Vec<Found>> {
        match review(ui, self.review.as_mut()?)? {
            false => {
                self.review = None;
                None
            }
            true => {
                let rows = self.review.take()?.rows;
                let s = &mut self.settings;
                s.reviewed = true;
                // Unticked new games aren't offered again; fixes and links are.
                for w in rows.iter().filter(|w| w.f.state == State::New) {
                    let k = key(&w.f.path);
                    s.ignored.retain(|i| *i != k);
                    if !w.on {
                        s.ignored.push(k);
                    }
                }
                s.ignored.sort();
                Some(
                    rows.into_iter()
                        .filter(Row::picked)
                        .map(|w| Found { name: w.f.name.trim().to_string(), ..w.f })
                        .collect(),
                )
            }
        }
    }
}

/// A path with Browse.
fn pick(ui: &mut Ui, v: &mut String, hint: &str, folder: bool) {
    let w = (ui.available_width() - scaled(editor::BROWSE)).max(90.0);
    field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(w)));
    if ui.button("Browse…").clicked() {
        let d = rfd::FileDialog::new();
        if let Some(p) = if folder { d.pick_folder() } else { d.add_filter("Programs", &["exe"]).pick_file() } {
            *v = p.display().to_string();
        }
    }
}

/// A fix or link: the entry, and what changes.
fn change_row(ui: &mut Ui, w: &mut Row) {
    let Some((name, text)) = change(&w.f) else { return };
    let (name, removes) = (name.to_string(), w.removes());
    dialog::item(ui, |ui| {
        ui.checkbox(&mut w.on, RichText::new(name).color(TEXT()));
        ui.label(theme::note(&text));
        if removes {
            ui.label(RichText::new("Removes an entry").color(theme::DANGER_TEXT()));
        }
    });
}

/// A new game: its name, platform and emulator.
fn new_row(ui: &mut Ui, w: &mut Row) {
    ui.horizontal(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        ui.add(egui::Checkbox::without_text(&mut w.on));
        let all = ui.available_width();
        field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut w.f.name).desired_width(all * 0.5)));
        let state = if w.f.ignored {
            "Skipped before"
        } else if w.f.twin {
            "Same name in library"
        } else {
            ""
        };
        let info = [state, &w.f.platform, &w.f.emulator].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        ui.label(RichText::new(info).color(TEXT_DIM())).on_hover_text(w.f.path.display().to_string());
    });
}

/// Some(true) = apply the ticked ones, Some(false) = back.
fn review(ui: &mut Ui, r: &mut Review) -> Option<bool> {
    let mut res = None;
    let count = |f: &dyn Fn(&Row) -> bool| r.rows.iter().filter(|w| f(w)).count();
    let new = count(&|w| w.f.state == State::New && !w.f.ignored);
    let ignored = count(&|w| w.f.state == State::New && w.f.ignored);
    let fixes = count(&|w| matches!(w.f.state, State::Fix(_)));
    let links = count(&|w| matches!(w.f.state, State::Link(..)));
    let show_ignored = r.show_ignored;
    let shown = move |w: &Row| !w.f.ignored || show_ignored || w.f.state != State::New;
    dialog::bar(ui, |ui| {
        theme::toolbar(ui, |ui| {
            ui.label(RichText::new(format!("{new} new, {} changes, {} already set up", fixes + links, r.known)).color(TEXT_DIM()));
            ui.end_row();
            if ui.button("Select all").clicked() {
                r.rows.iter_mut().filter(|w| shown(w)).for_each(|w| w.on = true);
            }
            if ui.button("Select none").clicked() {
                r.rows.iter_mut().for_each(|w| w.on = false);
            }
            if ignored > 0 {
                ui.checkbox(&mut r.show_ignored, format!("Show {ignored} skipped before"))
                    .on_hover_text("Games you left unticked last time. Tick one to add it after all.");
            }
        });
        for p in &r.problems {
            ui.colored_label(theme::DANGER_TEXT(), p);
        }
    });
    dialog::body(ui, "rom_review", true, true, |ui| {
        if fixes > 0 {
            theme::card(ui, "Fix", |ui| {
                ui.label(theme::note("Entries on the wrong platform, or that start an update instead of the game."));
                r.rows.iter_mut().filter(|w| matches!(w.f.state, State::Fix(_))).for_each(|w| change_row(ui, w));
            });
            gap(ui);
        }
        if links > 0 {
            theme::card(ui, "Set up existing entries", |ui| {
                ui.label(theme::note("Already in the library, but with nothing to start. They keep everything else."));
                r.rows.iter_mut().filter(|w| matches!(w.f.state, State::Link(..))).for_each(|w| change_row(ui, w));
            });
            gap(ui);
        }
        theme::card(ui, "New games", |ui| {
            if new == 0 && !show_ignored {
                ui.label(theme::note("Nothing new here."));
            }
            for (i, w) in r.rows.iter_mut().enumerate().filter(|(_, w)| w.f.state == State::New && shown(w)) {
                ui.push_id(i, |ui| new_row(ui, w));
            }
        });
    });
    let removed = r.rows.iter().filter(|w| w.on && w.removes()).count();
    let note = match removed {
        0 => "Unticked new games won't be offered again.".to_string(),
        1 => "1 duplicate entry is removed from the library. No game files are deleted.".to_string(),
        n => format!("{n} duplicate entries are removed from the library. No game files are deleted."),
    };
    dialog::footer(ui, &note, |ui| {
        let n = r.rows.iter().filter(|w| w.picked()).count();
        let label = match n {
            0 => "Done".to_string(),
            1 => "Apply 1 change".to_string(),
            n => format!("Apply {n} changes"),
        };
        if dialog::main_button(ui, true, &label).clicked() {
            res = Some(true);
        }
        if dialog::button(ui, true, "Back").clicked() {
            res = Some(false);
        }
    });
    res
}

#[cfg(test)]
pub fn sample(review: bool) -> RomPage {
    use crate::dialog::testing::LONG;
    let emulator = |kind: &str, on: bool| Emulator {
        kind: kind.into(),
        on,
        exe: format!("D:\\Emulators\\{kind}\\{kind}.exe"),
        games: "D:\\Emulators\\roms".into(),
        args: "--exec=\"{rom}\" --batch --config \"Some.Long.Setting=True\"".into(),
    };
    let mut page = RomPage::new(RomScan {
        dir: "D:\\Emulators".into(),
        emulators: vec![emulator("dolphin", true), emulator("eden", false), emulator("lichii", true)],
        ..Default::default()
    });
    if review {
        let (gc, wii) = ("Nintendo GameCube".to_string(), "Nintendo Wii".to_string());
        let found = |i: usize, name: &str, state: State| Found {
            emulator: "Lichii / Eglantine".into(),
            path: format!("D:\\Emulators\\roms\\{i}\\{LONG}.iso").into(),
            name: name.into(),
            platform: wii.clone(),
            launch: roms::Launch { exe: "D:\\e.exe".into(), args: "\"{rom}\"".into(), work_dir: None },
            state,
            ignored: i == 11,
            twin: i == 12,
        };
        let fix = |name: &str| roms::Fix { game: 1, name: name.into(), old_args: String::new(), args: None, platform: None, keep: None };
        let both = Some((gc, wii.clone()));
        let mut v = vec![
            found(0, "", State::Fix(roms::Fix { platform: both.clone(), ..fix("Wrong platform") })),
            found(1, "", State::Fix(roms::Fix { platform: both, keep: Some((2, LONG.into())), ..fix(LONG) })),
            found(2, "", State::Fix(roms::Fix { args: Some("x".into()), ..fix("Starts an update") })),
            found(3, "", State::Link(3, LONG.into())),
            found(4, "Known", State::Known),
        ];
        v.extend((10..30).map(|i| found(i, if i == 13 { LONG } else { "New game" }, State::New)));
        let problem = "PPSSPP: its games folder wasn't found.".to_string();
        page.review = Some(Review::new(v, vec![problem]));
    }
    page
}

#[cfg(test)]
pub fn sample_failed() -> RomPage {
    let mut p = sample(false);
    p.error = Some("That folder can't be read, and the reason is long enough that it has to wrap onto a second line in a small window".into());
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_say_what_happens() {
        let page = sample(true);
        let rows = &page.review.as_ref().unwrap().rows;
        let text = |i: usize| change(&rows[i].f).unwrap().1;
        assert_eq!(text(0), "Platform: Nintendo GameCube changes to Nintendo Wii.");
        assert!(text(1).contains("Nintendo GameCube entry") && text(1).contains("is removed"));
        assert!(text(2).starts_with("Starts an update now.") && text(3).contains("in Lichii / Eglantine"));
        assert!(change(&rows[4].f).is_none());
        assert_eq!(rows.iter().map(Row::removes).filter(|r| *r).count(), 1);
    }
}
