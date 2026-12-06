//! DLSS file updates in the app: worker jobs, the game page's DLSS card and the Settings tab (docs/dlss.md).
use crate::theme::{self, TEXT_DIM};
use crate::workers::{Event, Latest, Workers};
use egui::{RichText, Ui};
use gamut_core::dlss::{self, Done, Driver, Found, Kind, Ver};
use gamut_core::{Game, Library};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A game's DLSS files and what the driver does with them.
#[derive(Clone, Default, Debug)]
pub struct GameDlss {
    pub found: Vec<Found>,
    pub driver: Option<Driver>,
}

#[derive(Default)]
pub struct State {
    latest: (Option<Instant>, Latest),
    /// What's running, for the buttons ("Downloading…").
    pub busy: Option<String>,
    /// Scanned games; None while scanning.
    pub games: HashMap<i64, Option<GameDlss>>,
    /// The downloaded files' versions; None until read.
    pub have: Option<Vec<(Kind, Ver)>>,
    /// The library scan: (done, total) while it runs.
    pub scan: Option<(usize, usize)>,
    pub scanned: bool,
    /// The driver's settings for games without a profile of their own.
    pub global: Option<Option<Driver>>,
}

pub type Shared = Arc<Mutex<State>>;

/// Clears `busy` when the job ends, however it ends.
struct Busy(Shared, egui::Context);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.lock().unwrap().busy = None;
        self.1.request_repaint();
    }
}

fn scan_one(g: &Game) -> GameDlss {
    let found = dlss::scan(g);
    // The driver profile only matters when there's something to override.
    let driver = if found.is_empty() { None } else { dlss::game_exe(g).and_then(|e| dlss::driver(&e)) };
    GameDlss { found, driver }
}

fn have(cache: &Path) -> Vec<(Kind, Ver)> {
    dlss::cached(cache)
}

/// "DLSS 3.7.10 → 310.9.16, FG 3.7.10 → 310.9.16".
fn describe(done: &[Done]) -> String {
    done.iter()
        .filter_map(|d| match d {
            Done::Updated { kind, from, to } => Some(format!("{} {} → {to}", kind.short(), from.map_or("?".into(), |v| v.to_string()))),
            Done::Kept { .. } => None,
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Runs before a launch (worker thread): updates the game's files when it should. Never fails the launch.
pub fn before_launch(g: &Game, s: &dlss::Settings, cache: &Path, state: &Shared, tx: &crossbeam_channel::Sender<Event>) {
    if let Err(why) = dlss::decide(g, s, true) {
        if s.auto_update || g.dlss.is_some() {
            log::info!("DLSS: skipping {}: {why}", g.name);
        }
        return;
    }
    let t = Instant::now();
    match dlss::update(g, cache) {
        Ok(done) => {
            log::info!("DLSS: checked {} in {} ms", g.name, t.elapsed().as_millis());
            for d in &done {
                if let Done::Kept { kind, why } = d {
                    log::info!("DLSS: {} {}: {why}", g.name, kind.short());
                }
            }
            let text = describe(&done);
            if !text.is_empty() {
                let _ = tx.send(Event::Info(format!("Updated {}'s {text}", g.name)));
                state.lock().unwrap().games.remove(&g.id);
            }
        }
        Err(e) => log::info!("DLSS: {}: {e:#}", g.name),
    }
}

impl Workers {
    pub fn dlss_cache(&self) -> std::path::PathBuf {
        self.paths.root.join("dlss")
    }

    /// The newest DLSS SDK release, looked up at most hourly (a minute after a failure).
    pub fn dlss_latest(&self) -> Latest {
        let mut st = self.dlss.lock().unwrap();
        let wait = if matches!(st.latest.1, Latest::Failed) { 60 } else { 3600 };
        if st.latest.0.is_none_or(|t| t.elapsed() > Duration::from_secs(wait)) {
            st.latest.0 = Some(Instant::now());
            let (h, ctx) = (self.dlss.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let found = dlss::latest().map(Latest::Version).unwrap_or_else(|e| {
                    log::warn!("DLSS update check failed: {e:#}");
                    Latest::Failed
                });
                h.lock().unwrap().latest.1 = found;
                ctx.request_repaint();
            });
        }
        st.latest.1.clone()
    }

    /// Reads the downloaded versions and the driver's global settings once, off the UI thread.
    pub fn dlss_info(&self) {
        let mut st = self.dlss.lock().unwrap();
        if st.have.is_some() {
            return;
        }
        st.have = Some(Vec::new());
        let (h, ctx, cache) = (self.dlss.clone(), self.ctx.clone(), self.dlss_cache());
        std::thread::spawn(move || {
            let v = have(&cache);
            // No such app: its settings are the global profile's.
            let global = dlss::driver(Path::new("gamut-no-such-game.exe"));
            let mut st = h.lock().unwrap();
            (st.have, st.global) = (Some(v), Some(global));
            ctx.request_repaint();
        });
    }

    /// Scans games' folders for DLSS files (one thread, in order).
    pub fn dlss_scan(&self, games: Vec<Game>, library: bool) {
        self.dlss_info();
        {
            let mut st = self.dlss.lock().unwrap();
            if library {
                if st.scan.is_some() {
                    return;
                }
                st.scan = Some((0, games.len()));
            }
            for g in &games {
                st.games.insert(g.id, None);
            }
        }
        let (h, ctx) = (self.dlss.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let t = Instant::now();
            for (i, g) in games.iter().enumerate() {
                let r = scan_one(g);
                let mut st = h.lock().unwrap();
                st.games.insert(g.id, Some(r));
                if library {
                    st.scan = Some((i + 1, games.len()));
                }
                drop(st);
                ctx.request_repaint();
            }
            if library {
                let mut st = h.lock().unwrap();
                (st.scan, st.scanned) = (None, true);
                log::info!("DLSS: scanned {} games in {:.1} s", games.len(), t.elapsed().as_secs_f32());
            }
            ctx.request_repaint();
        });
    }

    fn dlss_job(&self, what: &str) -> Option<Busy> {
        let mut st = self.dlss.lock().unwrap();
        if st.busy.is_some() {
            return None;
        }
        st.busy = Some(what.into());
        Some(Busy(self.dlss.clone(), self.ctx.clone()))
    }

    /// Downloads the newest DLSS SDK release's DLLs.
    pub fn dlss_download(&self) {
        let Some(busy) = self.dlss_job("Downloading…") else { return };
        let (cache, tx) = (self.dlss_cache(), self.tx.clone());
        std::thread::spawn(move || {
            match dlss::download(&cache) {
                Ok(v) => {
                    let mut st = busy.0.lock().unwrap();
                    (st.have, st.latest) = (Some(have(&cache)), (Some(Instant::now()), Latest::Version(v.clone())));
                    let _ = tx.send(Event::Info(format!("DLSS {v} is ready (DLSS, Ray Reconstruction, Frame Generation).")));
                }
                Err(e) => _ = tx.send(Event::Error(format!("DLSS download failed: {e:#}"))),
            }
            drop(busy);
        });
    }

    /// Updates the games' DLSS files, downloading the newest release first when there's a newer one.
    pub fn dlss_update(&self, games: Vec<Game>) {
        let Some(busy) = self.dlss_job("Updating…") else { return };
        let (cache, tx, s) = (self.dlss_cache(), self.tx.clone(), self.cfg.read().unwrap().dlss.clone());
        std::thread::spawn(move || {
            let current = dlss::version(&cache);
            let fresh = match dlss::latest() {
                Ok(v) => current.as_deref().is_none_or(|c| gamut_core::specialk::update::newer(&v, c)),
                Err(e) => {
                    log::warn!("DLSS update check failed: {e:#}");
                    current.is_none()
                }
            };
            if fresh {
                busy.0.lock().unwrap().busy = Some("Downloading…".into());
                if let Err(e) = dlss::download(&cache) {
                    let _ = tx.send(Event::Error(format!("DLSS download failed: {e:#}")));
                    return;
                }
                busy.0.lock().unwrap().have = Some(have(&cache));
            }
            let (mut games_done, mut files, mut skipped, mut failed) = (Vec::new(), 0, Vec::new(), Vec::new());
            for (i, g) in games.iter().enumerate() {
                busy.0.lock().unwrap().busy = Some(format!("Updating {} of {}…", i + 1, games.len()));
                busy.1.request_repaint();
                if let Err(why) = dlss::decide(g, &s, false) {
                    log::info!("DLSS: skipping {}: {why}", g.name);
                    skipped.push(g.name.clone());
                    continue;
                }
                match dlss::update(g, &cache) {
                    Ok(done) => {
                        for d in &done {
                            if let Done::Kept { kind, why } = d {
                                log::info!("DLSS: {} {}: {why}", g.name, kind.short());
                            }
                        }
                        let n = done.iter().filter(|d| matches!(d, Done::Updated { .. })).count();
                        if n > 0 {
                            files += n;
                            games_done.push((g.name.clone(), describe(&done)));
                        }
                    }
                    Err(e) => failed.push(format!("{}: {e:#}", g.name)),
                }
                let r = scan_one(g);
                busy.0.lock().unwrap().games.insert(g.id, Some(r));
            }
            let msg = match games_done.as_slice() {
                [] => "All DLSS files are current.".to_string(),
                [(name, what)] => format!("Updated {name}'s {what}"),
                v => format!("Updated {files} DLSS files in {} games.", v.len()),
            };
            let extra = if skipped.is_empty() || games.len() == 1 { String::new() } else { format!(" Skipped {} (anti-cheat or turned off).", skipped.len()) };
            let _ = tx.send(Event::Info(format!("{msg}{extra}")));
            if games.len() == 1 && !skipped.is_empty() {
                let _ = tx.send(Event::Error(format!("{} was skipped: anti-cheat, or updates are off for it (Edit → Launch).", games[0].name)));
            }
            for f in failed {
                let _ = tx.send(Event::Error(format!("DLSS update failed for {f}")));
            }
            drop(busy);
        });
    }

    /// Puts the game's own files back and turns updates off for it.
    pub fn dlss_restore(&self, g: Game) {
        let Some(busy) = self.dlss_job("Restoring…") else { return };
        let (tx, db) = (self.tx.clone(), self.paths.db.clone());
        std::thread::spawn(move || {
            match dlss::restore(&g) {
                Ok(n) => {
                    if let Err(e) = Library::open(&db).and_then(|l| l.set_dlss(g.id, Some(false))) {
                        log::warn!("DLSS: couldn't save the setting for {}: {e:#}", g.name);
                    }
                    let _ = tx.send(Event::GameUpdated(g.id));
                    let _ = tx.send(Event::Info(format!("Put back {n} of {}'s own DLSS files. Gamut leaves them alone from now on (Edit → Launch).", g.name)));
                }
                Err(e) => _ = tx.send(Event::Error(format!("Restoring {}'s DLSS files failed: {e:#}", g.name))),
            }
            let r = scan_one(&g);
            busy.0.lock().unwrap().games.insert(g.id, Some(r));
            drop(busy);
        });
    }
}

/// What the card and tab ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Update(Vec<i64>),
    Restore(i64),
    /// Per game: Some(false) keeps its own files.
    Set(i64, Option<bool>),
    ScanLibrary,
    Download,
}

/// The newest downloaded version of a kind.
fn have_of(have: &[(Kind, Ver)], k: Kind) -> Option<Ver> {
    have.iter().find(|h| h.0 == k).map(|h| h.1)
}

/// Files that an update would change.
pub fn updatable(info: &GameDlss, have: &[(Kind, Ver)]) -> usize {
    info.found.iter().filter(|f| have_of(have, f.kind).is_some_and(|v| dlss::keep_reason(f, v).is_none())).count()
}

/// Files in one line: "DLSS 3.7.10 · RR 3.7.10 · FG 3.7.10".
fn summary(found: &[Found]) -> String {
    let mut by: Vec<(Kind, Vec<String>)> = Vec::new();
    for f in found {
        let v = f.version.map_or("?".into(), |v| v.to_string());
        match by.iter_mut().find(|b| b.0 == f.kind) {
            Some(b) if !b.1.contains(&v) => b.1.push(v),
            Some(_) => {}
            None => by.push((f.kind, vec![v])),
        }
    }
    by.iter().map(|(k, v)| format!("{} {}", k.short(), v.join("/"))).collect::<Vec<_>>().join("  ·  ")
}

/// The driver's override in words; None when it doesn't override anything.
pub fn driver_line(d: &Driver) -> Option<String> {
    if d.overrides.is_empty() {
        return None;
    }
    let parts: Vec<String> = d.overrides.iter().map(|(k, v)| format!("{} {}", k.short(), v.map_or("(newest)".into(), |v| v.to_string()))).collect();
    let preset = d.sr_preset.as_deref().map(|p| if p == "recommended" { ", recommended preset".to_string() } else { format!(", preset {p}") }).unwrap_or_default();
    let whence = if d.global { "global setting" } else { "this game's profile" };
    Some(format!("NVIDIA's driver uses its own {}{preset} ({whence})", parts.join(", ")))
}

/// The game page's DLSS card; nothing for games without DLSS files.
pub fn card(ui: &mut Ui, g: &Game, info: &GameDlss, have: &[(Kind, Ver)], busy: Option<&str>, asks: &mut Vec<Ask>) {
    if info.found.is_empty() {
        return;
    }
    theme::card(ui, "DLSS", |ui| {
        ui.spacing_mut().item_spacing.y = 7.0;
        for k in Kind::ALL {
            let files: Vec<&Found> = info.found.iter().filter(|f| f.kind == k).collect();
            if files.is_empty() {
                continue;
            }
            let ver = summary(&files.iter().map(|f| (*f).clone()).collect::<Vec<_>>());
            let ver = ver.split_once(' ').map_or(ver.clone(), |v| v.1.to_string());
            let over = info.driver.as_ref().and_then(|d| d.version(k));
            let text = match over {
                Some(v) => format!("{ver}  →  driver {}", v.map_or("newest".into(), |v| v.to_string())),
                None => ver,
            };
            let paths = files.iter().map(|f| f.path.display().to_string()).collect::<Vec<_>>().join("\n");
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(k.label()).color(TEXT_DIM()));
                ui.label(text).on_hover_text(paths);
            });
        }
        if let Some(line) = info.driver.as_ref().and_then(driver_line) {
            ui.add_space(2.0);
            ui.label(theme::note(&line));
        }
        ui.add_space(4.0);
        let never = g.dlss == Some(false);
        let n = updatable(info, have);
        ui.horizontal_wrapped(|ui| {
            if let Some(b) = busy {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(theme::note(b));
            } else if n > 0 && !never {
                let to = Kind::ALL.iter().find_map(|k| have_of(have, *k)).map_or(String::new(), |v| format!(" to {v}"));
                if ui.button(format!("Update{to}")).on_hover_text("The game's own files are backed up first").clicked() {
                    asks.push(Ask::Update(vec![g.id]));
                }
            } else if have.is_empty() && !never {
                if ui.button("Update").on_hover_text("Downloads NVIDIA's newest DLSS files first").clicked() {
                    asks.push(Ask::Update(vec![g.id]));
                }
            }
            if busy.is_none() && info.found.iter().any(Found::restorable) && ui.button("Restore the game's files").clicked() {
                asks.push(Ask::Restore(g.id));
            }
        });
        let mut keep = never;
        if ui.checkbox(&mut keep, "Keep this game's own files").changed() {
            asks.push(Ask::Set(g.id, if keep { Some(false) } else { None }));
        }
    });
    ui.add_space(8.0);
}

/// One row of the Settings list.
pub struct Row {
    pub id: i64,
    pub name: String,
    pub files: String,
    pub update: bool,
    pub restore: bool,
    pub never: bool,
}

/// What the Settings tab shows besides the settings.
pub struct View {
    pub version: Option<String>,
    pub latest: Latest,
    pub busy: Option<String>,
    pub global: Option<String>,
    pub scan: Option<(usize, usize)>,
    pub scanned: bool,
    pub rows: Vec<Row>,
}

impl View {
    pub fn new(w: &Workers, games: &[Game]) -> View {
        w.dlss_info();
        let latest = w.dlss_latest();
        let st = w.dlss.lock().unwrap();
        let have = st.have.clone().unwrap_or_default();
        let mut rows: Vec<Row> = games
            .iter()
            .filter_map(|g| {
                let info = st.games.get(&g.id)?.as_ref().filter(|i| !i.found.is_empty())?;
                Some(Row {
                    id: g.id,
                    name: g.name.clone(),
                    files: summary(&info.found),
                    update: updatable(info, &have) > 0 && g.dlss != Some(false),
                    restore: info.found.iter().any(Found::restorable),
                    never: g.dlss == Some(false),
                })
            })
            .collect();
        rows.sort_by_key(|r| r.name.to_lowercase());
        View {
            version: gamut_core::dlss::version(&w.dlss_cache()),
            latest,
            busy: st.busy.clone(),
            global: st.global.clone().flatten().as_ref().and_then(driver_line),
            scan: st.scan,
            scanned: st.scanned,
            rows,
        }
    }
}

/// The Settings tab.
pub fn tab(ui: &mut Ui, s: &mut dlss::Settings, v: &View, asks: &mut Vec<Ask>) {
    theme::card(ui, "DLSS files", |ui| {
        let r = ui.checkbox(&mut s.auto_update, "Update DLSS, Ray Reconstruction and Frame Generation files before a game starts");
        // Launches only use what's downloaded, so turning it on gets the files.
        if r.changed() && s.auto_update && v.version.is_none() && v.busy.is_none() {
            asks.push(Ask::Download);
        }
        ui.checkbox(&mut s.skip_anticheat, "Skip games with EasyAntiCheat or BattlEye");
        ui.label(theme::note(
            "From NVIDIA's DLSS SDK on GitHub, only if signed by NVIDIA. The game's own files are backed up (DLSS Swapper's \
             backups count too); Restore is on the game's page. Newer files and first-generation DLSS are left alone.",
        ));
    });
    crate::editor::gap(ui);
    theme::card(ui, "Version", |ui| {
        let update = match (&v.version, &v.latest) {
            (Some(have), Latest::Version(l)) if gamut_core::specialk::update::newer(l, have) => Some(l.clone()),
            (None, Latest::Version(l)) => Some(l.clone()),
            _ => None,
        };
        ui.horizontal_wrapped(|ui| match (&v.version, &v.latest) {
            (None, Latest::Version(l)) => _ = ui.label(format!("Not downloaded yet. Newest: {l}.")),
            (None, _) => _ = ui.label(theme::note("Not downloaded yet.")),
            (Some(have), Latest::Version(_)) => {
                crate::keycheck::dot(ui, if update.is_some() { theme::ACCENT() } else { theme::GOOD() });
                ui.label(match &update {
                    Some(l) => format!("DLSS {l} is available (you have {have})."),
                    None => format!("DLSS {have} is up to date."),
                });
            }
            (Some(have), Latest::Checking) => {
                ui.label(format!("Downloaded: DLSS {have}"));
                ui.add(egui::Spinner::new().size(12.0));
            }
            (Some(have), Latest::Failed) => {
                ui.label(format!("Downloaded: DLSS {have}"));
                ui.label(theme::note("Couldn't check for a newer version."));
            }
        });
        let label = match (&v.busy, &update) {
            (Some(b), _) => b.clone(),
            (None, Some(l)) => format!("Download {l}"),
            (None, None) => "Download again".into(),
        };
        if ui.add_enabled(v.busy.is_none(), egui::Button::new(label)).on_hover_text("About 115 MB").clicked() {
            asks.push(Ask::Download);
        }
        if let Some(g) = &v.global {
            ui.add_space(4.0);
            ui.label(theme::note(&format!("{g}. Swapped files still count when that's turned off, or for games the driver skips.")));
        }
    });
    crate::editor::gap(ui);
    theme::card(ui, "Games with DLSS", |ui| {
        ui.horizontal_wrapped(|ui| {
            match v.scan {
                Some((d, t)) => {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(theme::note(&format!("Looking through game folders… {d} / {t}")));
                }
                None => {
                    if ui.button(if v.scanned { "Look again" } else { "Find games with DLSS" }).clicked() {
                        asks.push(Ask::ScanLibrary);
                    }
                }
            }
            let ids: Vec<i64> = v.rows.iter().filter(|r| r.update).map(|r| r.id).collect();
            if !ids.is_empty() && ui.add_enabled(v.busy.is_none(), egui::Button::new(format!("Update all ({})", ids.len()))).clicked() {
                asks.push(Ask::Update(ids));
            }
        });
        if v.scanned && v.rows.is_empty() {
            ui.label(theme::note("No installed game has DLSS files."));
        }
        for r in &v.rows {
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&r.name).strong());
                    let state = if r.never { "  ·  keeps its own files" } else if r.update { "" } else { "  ·  current" };
                    ui.label(theme::note(&format!("{}{state}", r.files)));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if r.restore && ui.add_enabled(v.busy.is_none(), egui::Button::new("Restore")).clicked() {
                        asks.push(Ask::Restore(r.id));
                    }
                    if r.update && ui.add_enabled(v.busy.is_none(), egui::Button::new("Update")).clicked() {
                        asks.push(Ask::Update(vec![r.id]));
                    }
                });
            });
        }
    });
}

/// A made-up view for the layout tests.
#[cfg(test)]
pub fn sample(full: bool) -> View {
    View {
        version: full.then(|| "310.4.0".into()),
        latest: Latest::Version("310.9.16".into()),
        busy: None,
        global: full.then(|| "NVIDIA's driver uses its own DLSS 310.9.16, recommended preset (global setting)".into()),
        scan: (!full).then_some((3, 40)),
        scanned: full,
        rows: (0..if full { 3 } else { 0 })
            .map(|i| Row { id: i, name: format!("Made-up Game {i}"), files: "DLSS 3.7.10  ·  FG 3.7.10".into(), update: i != 1, restore: i == 2, never: i == 1 })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(kind: Kind, v: &str) -> Found {
        Found { kind, path: format!("{v}.dll").into(), version: Ver::parse(v), marker: None, backup: false, swapper: false }
    }

    #[test]
    fn summaries_and_counts() {
        let info = GameDlss { found: vec![f(Kind::Sr, "3.7.10"), f(Kind::Sr, "3.7.10"), f(Kind::Fg, "310.9.16"), f(Kind::Sr, "1.0.13")], driver: None };
        assert_eq!(summary(&info.found), "DLSS 3.7.10/1.0.13  ·  FG 310.9.16");
        let have = [(Kind::Sr, Ver::parse("310.9.16").unwrap()), (Kind::Fg, Ver::parse("310.9.16").unwrap())];
        assert_eq!(updatable(&info, &have), 2, "not the current FG or DLSS 1");
        let d = Driver { overrides: vec![(Kind::Sr, Ver::parse("310.9.16"))], sr_preset: Some("K".into()), rr_preset: None, global: true };
        assert_eq!(driver_line(&d).unwrap(), "NVIDIA's driver uses its own DLSS 310.9.16, preset K (global setting)");
        assert_eq!(driver_line(&Driver::default()), None);
    }
}
