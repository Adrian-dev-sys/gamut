//! Scan popup. Emulators have their own page (`rom_ui`). Folder scanners: manage saved scanners, run one off-thread, then review what it found before adding.
use crate::dialog;
use crate::editor::{self, field_ui, gap, row, scaled};
use crate::rom_ui::RomPage;
use crate::theme::{self, TEXT_DIM};
use crossbeam_channel::Receiver;
use egui::{vec2, RichText, Ui};
use gamut_core::roms::{Found, RomScan};
use gamut_core::scanner::{self, Candidate, Scanner};
use gamut_core::Game;
use std::path::PathBuf;

pub struct ScanDialog {
    pub scanners: Vec<Scanner>,
    pub roms: RomPage,
    /// The emulators page is open.
    on_roms: bool,
    sel: usize,
    /// The scanner being run (index and settings bound at click) and its result.
    busy: Option<(usize, Scanner, Receiver<anyhow::Result<Vec<Candidate>>>)>,
    tag_input: String,
    review: Option<Review>,
    error: Option<String>,
}

struct Review {
    idx: usize,
    scanner: Scanner,
    rows: Vec<Row>,
    show_existing: bool,
    show_ignored: bool,
}

struct Row {
    c: Candidate,
    on: bool,
    name: String,
    exe: usize,
}

pub enum ScanOut {
    Open,
    /// Closed; save the scanners.
    Close,
    /// Add these (name, exe) with the scanner's platform/tags; the dialog closes.
    /// Name, exe, tags per picked game.
    Import(Scanner, Vec<(String, PathBuf, String)>),
    /// Give games already added from this scanner's folder its tags and tag rules.
    ApplyTags(Scanner),
    /// Make these changes from an emulator scan; the dialog closes.
    Roms(Vec<Found>),
}

impl ScanDialog {
    pub fn new(mut scanners: Vec<Scanner>, roms: RomScan) -> Self {
        if scanners.is_empty() {
            scanners.push(Scanner::default());
        }
        ScanDialog { scanners, roms: RomPage::new(roms), on_roms: false, sel: 0, busy: None, tag_input: String::new(), review: None, error: None }
    }

    /// `games`: the library, copied only when a scan starts.
    /// `platforms`/`tags`: the library's, for the pickers.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        games: impl Fn() -> Vec<Game>,
        platforms: &[(String, usize)],
        tags: &[(String, usize)],
    ) -> ScanOut {
        if let Some((idx, scanner, rx)) = &self.busy {
            if let Ok(r) = rx.try_recv() {
                let (idx, scanner) = (*idx, scanner.clone());
                self.busy = None;
                match r {
                    Ok(found) => {
                        let rows = found
                            .into_iter()
                            .map(|c| Row { on: !c.existing && !c.ignored, name: c.name.clone(), exe: 0, c })
                            .collect();
                        self.review = Some(Review { idx, scanner, rows, show_existing: false, show_ignored: false });
                    }
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        self.roms.poll(ctx);
        let mut out = ScanOut::Open;
        let mut open = true;
        let title = if self.review.is_some() || self.roms.reviewing() { "Review found games" } else { "Scan folders for games" };
        dialog::show(ctx, "Scanners", title, dialog::Size::Full(vec2(940.0, 800.0)), false, &mut open, |ui| {
            match self.review.as_mut() {
                Some(r) => {
                    match review(ui, r) {
                        Some(true) => {
                            let picked = r.rows.iter().filter(|w| w.on && !w.c.existing && !w.name.trim().is_empty()).map(|w| (w.name.trim().to_string(), w.c.exes[w.exe].clone(), w.c.tags.clone())).collect();
                            // Unticked new games aren't offered again; ticked ones leave the list.
                            if let Some(s) = self.scanners.get_mut(r.idx) {
                                for w in r.rows.iter().filter(|w| !w.c.existing) {
                                    let k = scanner::key(&w.c.folder);
                                    s.ignored.retain(|i| *i != k);
                                    if !w.on {
                                        s.ignored.push(k);
                                    }
                                }
                                s.ignored.sort();
                            }
                            out = ScanOut::Import(r.scanner.clone(), picked);
                        }
                        Some(false) => self.review = None,
                        None => {}
                    }
                }
                None if self.roms.reviewing() => {
                    if let Some(picked) = self.roms.review(ui) {
                        out = ScanOut::Roms(picked);
                    }
                }
                None => {
                    if let Some(o) = self.editor(ui, games, platforms, tags) {
                        out = o;
                    }
                }
            }
        });
        if !open {
            self.commit_tag_input();
            out = ScanOut::Close;
        }
        out
    }

    /// A tag typed but not confirmed with Enter still counts.
    fn commit_tag_input(&mut self) {
        let t = std::mem::take(&mut self.tag_input);
        let t = t.trim().trim_matches(',');
        if let Some(s) = self.scanners.get_mut(self.sel).filter(|_| !t.is_empty()) {
            if !s.tags.split(',').any(|x| x.trim().eq_ignore_ascii_case(t)) {
                s.tags = if s.tags.trim().is_empty() { t.to_string() } else { format!("{}, {t}", s.tags.trim()) };
            }
        }
    }

    /// Scanner list + the selected one's settings; returns Close or ApplyTags when clicked.
    fn editor(&mut self, ui: &mut Ui, games: impl Fn() -> Vec<Game>, platforms: &[(String, usize)], tags: &[(String, usize)]) -> Option<ScanOut> {
        let mut res = None;
        if self.on_roms {
            self.roms.error_bar(ui);
        } else if let Some(e) = &self.error {
            dialog::bar(ui, |ui| ui.colored_label(theme::DANGER_TEXT(), e));
        }
        dialog::body(ui, if self.on_roms { "emulators" } else { "scanner" }, true, true, |ui| {
            ui.horizontal_top(|ui| {
                let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 14.0);
                let (all, side) = (ui.available_width(), scaled(200.0));
                ui.vertical(|ui| {
                    ui.set_width(side);
                    ui.spacing_mut().item_spacing.x = gap;
                    theme::card(ui, "Scanners", |ui| self.list(ui));
                    editor::gap(ui);
                    theme::card(ui, "Emulators", |ui| {
                        if side_item(ui, self.on_roms, "Emulator games") {
                            self.commit_tag_input();
                            self.on_roms = true;
                        }
                    });
                });
                ui.vertical(|ui| {
                    ui.set_width(all - side - 14.0);
                    ui.spacing_mut().item_spacing.x = gap;
                    if self.on_roms {
                        self.roms.fields(ui, &games);
                    } else {
                        self.fields(ui, platforms, tags);
                    }
                });
            });
        });
        if self.on_roms {
            return self.roms.footer(ui, &games).then_some(ScanOut::Close);
        }
        dialog::footer(ui, "", |ui| {
            let busy = self.busy.is_some();
            let (sel, mut s) = (self.sel, self.scanners[self.sel].clone());
            s.nested = scanner::nested_dirs(&s.dir, &self.scanners);
            let can_tag = !s.dir.trim().is_empty() && (!s.tags.trim().is_empty() || s.tag_rules.contains('='));
            let label = if busy { "Scanning…" } else { "Scan" };
            if dialog::main_button(ui, !busy && !s.dir.trim().is_empty(), label).clicked() {
                self.error = None;
                self.commit_tag_input();
                s = Scanner { nested: s.nested, ..self.scanners[sel].clone() };
                let (tx, rx) = crossbeam_channel::bounded(1);
                let (games, ctx, bound) = (games(), ui.ctx().clone(), s.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(scanner::scan(&s, &scanner::known(&games)));
                    ctx.request_repaint();
                });
                self.busy = Some((sel, bound, rx));
            }
            if busy {
                ui.spinner();
            }
            if dialog::button(ui, true, "Close").clicked() {
                self.commit_tag_input();
                res = Some(ScanOut::Close);
            }
            if dialog::button(ui, can_tag, "Apply tags to added games").on_hover_text("Give the games already added from this folder this scanner's tags and tag rules.").clicked() {
                self.commit_tag_input();
                res = Some(ScanOut::ApplyTags(self.scanners[sel].clone()));
            }
        });
        res
    }
}

impl ScanDialog {
    /// The saved scanners, with New and Delete.
    fn list(&mut self, ui: &mut Ui) {
        for (i, s) in self.scanners.iter().enumerate() {
            let label = if s.name.trim().is_empty() { "(unnamed)" } else { s.name.as_str() };
            if side_item(ui, self.sel == i && !self.on_roms, label) {
                (self.sel, self.on_roms) = (i, false);
                self.error = None;
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("+ New").clicked() {
                self.scanners.push(Scanner { name: format!("Scanner {}", self.scanners.len() + 1), ..Default::default() });
                (self.sel, self.on_roms) = (self.scanners.len() - 1, false);
            }
            // Not while a scan runs: its results are saved to the scanner by position.
            if !self.on_roms && self.scanners.len() > 1 && self.busy.is_none() && ui.button("Delete").clicked() {
                self.scanners.remove(self.sel);
                self.sel = self.sel.min(self.scanners.len() - 1);
            }
        });
    }

    /// The selected scanner's settings.
    fn fields(&mut self, ui: &mut Ui, platforms: &[(String, usize)], tags: &[(String, usize)]) {
        let nested = scanner::nested_dirs(&self.scanners[self.sel].dir, &self.scanners);
        let own = |o: &&Scanner| nested.contains(&scanner::key(std::path::Path::new(o.dir.trim())).trim_end_matches('\\').to_string());
        let names: Vec<String> = self.scanners.iter().filter(own).map(|o| o.name.clone()).collect();
        let s = &mut self.scanners[self.sel];
        let line = |ui: &mut Ui, v: &mut String, hint: &str, room: f32| {
            let w = (ui.available_width() - scaled(room)).max(90.0);
            field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(w)));
        };
        let lines = |ui: &mut Ui, v: &mut String, hint: &str, rows: usize| {
            let w = ui.available_width();
            field_ui(ui, |ui| ui.add(egui::TextEdit::multiline(v).hint_text(hint).desired_rows(rows).desired_width(w)));
        };
        theme::card(ui, "Scanner", |ui| {
            row(ui, "Name", |ui| line(ui, &mut s.name, "", 0.0));
            row(ui, "Folder", |ui| {
                line(ui, &mut s.dir, "D:\\Games", editor::BROWSE);
                if ui.button("Browse…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        s.dir = p.display().to_string();
                    }
                }
            });
            row(ui, "File types", |ui| {
                let w = scaled(160.0);
                field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut s.extensions).hint_text("exe").desired_width(w)));
            });
            row(ui, "Platform", |ui| platform_pick(ui, &mut s.platform, platforms));
        });
        gap(ui);
        theme::card(ui, "Tags", |ui| {
            let mut list: Vec<String> = s.tags.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
            editor::chips(ui, "scan_tags", &mut list, &mut self.tag_input, tags, "Add tag…", true);
            s.tags = list.join(", ");
            ui.label(theme::note("Tag rules: extra tags for games whose folder name contains a word."));
            lines(ui, &mut s.tag_rules, "one per line: word in the folder name = tags\nrecomp = Recompilation\npc port = PC Port", 3);
        });
        gap(ui);
        theme::card(ui, "Scanning", |ui| {
            ui.label(theme::note("Exclude:"));
            lines(ui, &mut s.exclude, "one per line: a folder or file name, or a path\n*Demo*\nTools\\Mods", 4);
            let mut auto = !s.manual;
            if ui
                .checkbox(&mut auto, "Scan when Gamut starts")
                .on_hover_text("New games are added on their own, with the main file Gamut guesses. Games you left unticked here stay out.")
                .changed()
            {
                s.manual = !auto;
            }
            ui.label(theme::note(
                "Each folder inside counts as one game, however deep its files are; its main file is guessed \
                 (installers, redistributables and crash reporters are skipped). You review everything before it's added.",
            ));
            if !names.is_empty() {
                ui.label(theme::note(&format!("Skips folders with their own scanner: {}.", names.join(", "))));
            }
        });
    }
}

/// An entry of the list on the left; true when clicked.
fn side_item(ui: &mut Ui, on: bool, label: &str) -> bool {
    ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
        // Accent on accent is hard to read.
        ui.visuals_mut().selection.stroke.color = theme::TEXT();
        let text = (RichText::new(label), egui::Atom::grow());
        ui.add(egui::Button::selectable(on, text).gap(0.0).truncate()).clicked()
    })
    .inner
}

/// Platform dropdown: none, the library's platforms, and PC (Windows).
fn platform_pick(ui: &mut Ui, v: &mut String, platforms: &[(String, usize)]) {
    let mut all: Vec<&str> = vec!["PC (Windows)"];
    all.extend(platforms.iter().map(|(p, _)| p.as_str()).filter(|p| *p != "PC (Windows)"));
    let w = ui.available_width().min(scaled(260.0));
    let shown = if v.is_empty() { "— (none)".to_string() } else { v.clone() };
    editor::combo(ui, "scan_platform", &shown, w, |ui| {
        ui.selectable_value(v, String::new(), "— (none)");
        for p in all {
            ui.selectable_value(v, p.to_string(), p);
        }
    });
}

/// One found game: its name, main file, and what else is known.
fn found_row(ui: &mut Ui, i: usize, w: &mut Row) {
    ui.horizontal(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        ui.add_enabled(!w.c.existing, egui::Checkbox::without_text(&mut w.on));
        let all = ui.available_width();
        let name = egui::TextEdit::singleline(&mut w.name).desired_width(all * 0.4);
        ui.add_enabled_ui(!w.c.existing, |ui| field_ui(ui, |ui| ui.add(name)));
        let rel = |p: &PathBuf| p.strip_prefix(&w.c.folder).ok().filter(|r| !r.as_os_str().is_empty()).unwrap_or(p).display().to_string();
        let file = rel(&w.c.exes[w.exe]);
        let file_w = all * 0.36;
        if w.c.exes.len() > 1 && !w.c.existing {
            editor::combo(ui, &format!("scan_exe {i}"), editor::combo_text(ui, &file, file_w), file_w, |ui| {
                for (k, e) in w.c.exes.iter().enumerate() {
                    ui.selectable_value(&mut w.exe, k, rel(e));
                }
            });
        } else {
            let size = vec2(file_w, ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_width(file_w);
                ui.label(RichText::new(file).color(TEXT_DIM()));
            });
        }
        let state = if w.c.existing { "In library" } else if w.c.ignored { "Skipped before" } else { "" };
        let more = [state, w.c.tags.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        if !more.is_empty() {
            ui.label(theme::note(&more));
        }
    });
}

/// The found-games table. Some(true) = add the ticked ones, Some(false) = back.
fn review(ui: &mut Ui, r: &mut Review) -> Option<bool> {
    let mut res = None;
    let existing = r.rows.iter().filter(|w| w.c.existing).count();
    let ignored = r.rows.iter().filter(|w| w.c.ignored && !w.c.existing).count();
    let new = r.rows.len() - existing - ignored;
    dialog::bar(ui, |ui| theme::toolbar(ui, |ui| {
        ui.label(RichText::new(format!("{new} new in {}", r.scanner.dir)).color(TEXT_DIM()));
        ui.end_row();
        if ui.button("Select all").clicked() {
            r.rows.iter_mut().filter(|w| !w.c.existing).for_each(|w| w.on = true);
        }
        if ui.button("Select none").clicked() {
            r.rows.iter_mut().for_each(|w| w.on = false);
        }
        if existing > 0 {
            ui.checkbox(&mut r.show_existing, format!("Show {existing} already in the library"));
        }
        if ignored > 0 {
            ui.checkbox(&mut r.show_ignored, format!("Show {ignored} skipped before"))
                .on_hover_text("Games you left unticked last time. Tick one to add it after all.");
        }
    }));
    dialog::body(ui, "scan_review", true, true, |ui| theme::card(ui, "Games", |ui| {
        if new == 0 && !r.show_existing {
            ui.label(theme::note("Nothing new here. Everything found is already in the library."));
        }
        for (i, w) in r.rows.iter_mut().enumerate() {
            if w.c.existing && !r.show_existing || w.c.ignored && !w.c.existing && !r.show_ignored {
                continue;
            }
            found_row(ui, i, w);
        }
    }));
    dialog::footer(ui, "Unticked games won't be offered again. Details and covers are fetched after adding.", |ui| {
        let n = r.rows.iter().filter(|w| w.on && !w.c.existing && !w.name.trim().is_empty()).count();
        if dialog::main_button(ui, n > 0, &format!("Add {n} games")).clicked() {
            res = Some(true);
        }
        if dialog::button(ui, true, "Back").clicked() {
            res = Some(false);
        }
    });
    res
}

#[cfg(test)]
fn sample() -> ScanDialog {
    let one = Scanner { name: "My games".into(), dir: "D:\\Games".into(), tags: "PC, Recompilation, A longer tag than most".into(), tag_rules: "a = b".into(), ..Default::default() };
    let two = Scanner { name: crate::dialog::testing::LONG.into(), dir: "D:\\Games\\Two".into(), ..Default::default() };
    ScanDialog::new(vec![one, two], Default::default())
}

#[cfg(test)]
fn sample_roms(roms: RomPage) -> ScanDialog {
    ScanDialog { roms, on_roms: true, ..sample() }
}

#[cfg(test)]
fn sample_review() -> ScanDialog {
    let mut d = sample();
    let found = |i: usize| {
        let folder = PathBuf::from(format!("D:\\Games\\Folder {i}"));
        let exes = (0..1 + i % 2).map(|k| folder.join(crate::dialog::testing::LONG).join(format!("Game{k}.exe"))).collect();
        let tags = if i % 3 == 0 { "Recompilation, PC Port, A longer tag than most".into() } else { String::new() };
        Candidate { folder, name: format!("Game {i}"), exes, existing: i == 1, ignored: i == 2, tags }
    };
    let rows = (0..30).map(found).map(|c| Row { on: !c.existing && !c.ignored, name: c.name.clone(), exe: 0, c }).collect();
    d.review = Some(Review { idx: 0, scanner: d.scanners[0].clone(), rows, show_existing: true, show_ignored: true });
    d
}

#[cfg(test)]
pub fn samples() -> crate::dialog::testing::Samples {
    let draw = |mut d: ScanDialog| Box::new(move |ctx: &egui::Context| _ = d.show(ctx, Vec::new, &[], &[])) as Box<dyn FnMut(&egui::Context)>;
    let mut failed = sample();
    failed.error = Some("That folder can't be read, and the reason is long enough that it has to wrap onto a second line in a small window".into());
    let all = [
        ("scanners", sample()),
        ("scanners error", failed),
        ("found games", sample_review()),
        ("emulators", sample_roms(crate::rom_ui::sample(false))),
        ("emulators error", sample_roms(crate::rom_ui::sample_failed())),
        ("emulator games", sample_roms(crate::rom_ui::sample(true))),
    ];
    all.into_iter().map(|(name, d)| (name, "Scanners".into(), draw(d))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::testing::Run;

    /// What clicking `text` (or Esc) returns, and the popup after it.
    fn after(mut d: ScanDialog, text: Option<&str>) -> (Vec<ScanOut>, ScanDialog) {
        let _colors = theme::COLORS.read();
        let mut out = Vec::new();
        let mut run = Run::new(vec2(1280.0, 900.0));
        let mut draw = |ctx: &egui::Context| match d.show(ctx, Vec::new, &[], &[]) {
            ScanOut::Open => {}
            o => out.push(o),
        };
        run.frames(&mut draw);
        match text {
            Some(t) => run.click(t, &mut draw),
            None => run.key(egui::Key::Escape, &mut draw),
        }
        (out, d)
    }

    #[test]
    fn closing_keeps_a_typed_tag() {
        for text in [Some("Close"), None] {
            let mut d = sample();
            d.tag_input = "Typed".into();
            let (out, d) = after(d, text);
            assert!(matches!(out[..], [ScanOut::Close]));
            assert!(d.scanners[0].tags.ends_with(", Typed"));
        }
        let mut d = sample();
        d.tag_input = "Typed".into();
        let (out, _) = after(d, Some("Apply tags to added games"));
        assert!(matches!(&out[..], [ScanOut::ApplyTags(s)] if s.tags.ends_with(", Typed")));
    }

    #[test]
    fn emulators_have_their_own_page() {
        let mut d = sample();
        d.tag_input = "Typed".into();
        let (_, d) = after(d, Some("Emulator games"));
        assert!(d.on_roms && d.scanners[0].tags.ends_with(", Typed"));
        // Deleting a scanner isn't offered there; picking one goes back.
        assert!(!after(sample_roms(crate::rom_ui::sample(false)), Some("My games")).1.on_roms);
        assert!(!after(sample_roms(crate::rom_ui::sample(false)), Some("+ New")).1.on_roms);
        let (out, _) = after(sample_roms(crate::rom_ui::sample(false)), Some("Close"));
        assert!(matches!(out[..], [ScanOut::Close]));
    }

    #[test]
    fn emulator_review_returns_only_what_was_ticked() {
        use gamut_core::roms::State;
        let review = || sample_roms(crate::rom_ui::sample(true));
        // 3 fixes less the one that removes an entry (never pre-ticked), 1 link, 20 new games less one skipped
        // before and one with a namesake.
        let (out, d) = after(review(), Some("Apply 21 changes"));
        let [ScanOut::Roms(picked)] = &out[..] else { panic!() };
        assert_eq!(picked.iter().filter(|f| f.state == State::New).count(), 18);
        assert!(d.roms.settings.reviewed && !d.roms.reviewing());
        assert_eq!(d.roms.settings.ignored.len(), 2, "only new games are skipped");
        // Nothing ticked: still reviewed, and fixes come back next time.
        let (_, none) = after(review(), Some("Select none"));
        let (out, d) = after(none, Some("Done"));
        assert!(matches!(&out[..], [ScanOut::Roms(p)] if p.is_empty()));
        assert!(d.roms.settings.reviewed && d.roms.settings.ignored.len() == 20);
        // Back and Esc change nothing.
        let (out, d) = after(review(), Some("Back"));
        assert!(out.is_empty() && !d.roms.reviewing() && !d.roms.settings.reviewed);
        let (out, d) = after(review(), None);
        assert!(matches!(out[..], [ScanOut::Close]) && !d.roms.settings.reviewed && d.roms.settings.ignored.is_empty());
    }

    #[test]
    fn list_buttons_pick_add_and_delete() {
        assert_eq!(after(sample(), Some("+ New")).1.scanners.len(), 3);
        assert_eq!(after(sample(), Some("Delete")).1.scanners.len(), 1);
    }

    #[test]
    fn review_adds_ticked_games_and_skips_the_rest() {
        let mut d = sample_review();
        d.review.as_mut().unwrap().rows[3].on = false;
        let (out, d) = after(d, Some("Add 27 games"));
        let [ScanOut::Import(s, picked)] = &out[..] else { panic!() };
        assert_eq!((s.name.as_str(), picked.len(), picked[0].0.as_str()), ("My games", 27, "Game 0"));
        assert_eq!(d.scanners[0].ignored.len(), 2);
        assert!(after(sample_review(), Some("Back")).1.review.is_none());
        let on = |d: &ScanDialog| d.review.as_ref().unwrap().rows.iter().filter(|w| w.on).count();
        assert_eq!(on(&after(sample_review(), Some("Select none")).1), 0);
        assert_eq!(on(&after(sample_review(), Some("Select all")).1), 29);
    }
}
