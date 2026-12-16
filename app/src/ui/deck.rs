//! Settings → Stores → Steam Deck, and the review of Deck games that weren't matched on their own.
use super::*;
use crate::editor::{self, gap};
use gamut_core::deck::{self, Pending, Plan};
use std::collections::{HashMap, HashSet};

const REVIEW: dialog::Size = dialog::Size::Full(vec2(820.0, 720.0));
const RECORDER: &str = "https://github.com/Adrian-dev-sys/gamut-recorder";

#[derive(Default)]
pub(super) struct DeckUi {
    /// Apps waiting for review, from the last pull.
    pub(super) pending: Vec<Pending>,
    /// The last pull: when, and what it did or why it failed.
    pub(super) last: Option<(i64, String)>,
    pub(super) connecting: bool,
    pub(super) review: Option<Review>,
    /// Apps already announced, so a background pull mentions each once.
    told: HashSet<String>,
    /// Whether the first import was accepted; unknown until a pull.
    pub(super) approved: Option<bool>,
    /// What the first import would do, shown before anything is applied.
    pub(super) preview: Option<Plan>,
}

#[derive(Clone, PartialEq)]
enum Choice {
    Link(i64),
    /// Searching for the game to link.
    Search,
    New,
    Ignore,
    Later,
}

pub(super) struct Review {
    rows: Vec<Pending>,
    choice: HashMap<String, Choice>,
    search: HashMap<String, String>,
}

impl Review {
    fn new(rows: Vec<Pending>) -> Self {
        let choice = rows
            .iter()
            .map(|p| {
                let c = match (p.tool, p.guess) {
                    (true, _) => Choice::Ignore,
                    (_, Some(g)) => Choice::Link(g),
                    _ => Choice::New,
                };
                (p.key.clone(), c)
            })
            .collect();
        Review { rows, choice, search: HashMap::new() }
    }
}

pub(super) enum Ask {
    Connect,
    Sync,
    Review,
}

/// The Steam Deck card on the Stores tab.
pub(super) fn card(ui: &mut Ui, s: &mut deck::Settings, st: &DeckUi, busy: bool) -> Option<Ask> {
    let mut ask = None;
    theme::card(ui, "Steam Deck", |ui| {
        ui.label(theme::note("Adds play on your Steam Deck, custom games and emulators included, with the Gamut Recorder plugin for Decky Loader."));
        ui.label(RichText::new("More info").underline().color(theme::TEXT_DIM())).on_hover_text(
            "Install Gamut Recorder on the Deck; its panel shows the address and pairing code to enter here.\n\n\
             Gamut checks every 10 minutes while the Deck is awake on the same network, and finds it again when its address changes. \
             Play in Desktop Mode isn't recorded.\n\n\
             Steam games keep Steam's playtime; their Deck sessions replace Steam's rough ones. \
             Custom games get the Deck's time added. PlayTime plugin history is imported once.",
        );
        if ui.link("Get Gamut Recorder").clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(RECORDER));
        }
        ui.add_space(4.0);
        let w = editor::scaled(220.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Address");
            ui.add(egui::TextEdit::singleline(&mut s.address).hint_text("192.168.0.20 or steamdeck.local").desired_width(w));
            ui.label("Pairing code");
            ui.add(egui::TextEdit::singleline(&mut s.code).hint_text("ABCD-EFGH-JKLM").desired_width(editor::scaled(150.0)));
        });
        ui.horizontal_wrapped(|ui| {
            let ready = !s.address.trim().is_empty() && !s.code.trim().is_empty();
            if ui.add_enabled(ready && !st.connecting, egui::Button::new("Connect")).on_hover_text("Checks the address and code, then syncs").clicked() {
                ask = Some(Ask::Connect);
            }
            if s.is_set() && !s.device.is_empty() {
                let label = if st.approved == Some(false) { "Preview import…" } else { "Sync now" };
                if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                    ask = Some(Ask::Sync);
                }
                let n = st.pending.len();
                if n > 0 && ui.button(format!("Review {n} {}…", if n == 1 { "game" } else { "games" })).clicked() {
                    ask = Some(Ask::Review);
                }
            }
            if busy || st.connecting {
                ui.spinner();
            }
            if let Some((at, what)) = &st.last {
                ui.label(RichText::new(format!("{} · {what}", util::date(*at))).color(TEXT_DIM()));
            } else if !s.name.is_empty() {
                ui.label(RichText::new(format!("Paired with {}", s.name)).color(TEXT_DIM()));
            }
        });
    });
    ask
}

/// The first import: what links on its own and how much time it adds. Returns (import, close).
fn preview_popup(ctx: &egui::Context, plan: &Plan, games: &[Game], stacked: bool) -> (bool, bool) {
    let (mut close, mut open, mut import) = (false, true, false);
    let game = |id: i64| games.iter().find(|g| g.id == id);
    let (steam, custom): (Vec<_>, Vec<_>) = plan.auto.iter().partition(|a| game(a.game).is_some_and(|g| g.source == Source::Steam));
    let sum = |l: &[&deck::Auto]| l.iter().map(|a| a.minutes).sum::<i64>();
    dialog::show(ctx, "deck_preview", "Import from the Steam Deck", REVIEW, stacked, &mut open, |ui| {
        dialog::bar(ui, |ui| {
            theme::toolbar(ui, |ui| {
                let since = plan.since.map(|t| format!(" since {}", util::date(t))).unwrap_or_default();
                ui.label(format!(
                    "{} sessions{since}. {} apps match games you have; {} are left to review after the import. Nothing is changed until you import.",
                    plan.sessions,
                    plan.auto.len(),
                    plan.pending.len()
                ));
            });
        });
        dialog::body(ui, "deck_preview", true, true, |ui| {
            for (title, note, list, adds) in [
                (
                    format!("Custom games ({}, +{})", custom.len(), util::playtime(sum(&custom))),
                    "The Deck's time is added to their playtime, and its sessions show in Statistics.",
                    &custom,
                    true,
                ),
                (
                    format!("Steam games ({}, {})", steam.len(), util::playtime(sum(&steam))),
                    "Playtime stays Steam's. The Deck's sessions replace the rough ones Gamut logged from Steam's total.",
                    &steam,
                    false,
                ),
            ] {
                if list.is_empty() {
                    continue;
                }
                theme::card(ui, &title, |ui| {
                    ui.label(theme::note(note));
                    for a in list.iter() {
                        let g = game(a.game);
                        let to = g.map_or(format!("#{}", a.game), |g| g.name.clone());
                        let now = g.map(|g| format!(" (now {})", util::playtime(g.playtime_min))).filter(|_| adds).unwrap_or_default();
                        dialog::line(
                            ui,
                            |ui| {
                                ui.label(format!("{} → {to}", a.name));
                            },
                            |ui| {
                                ui.label(RichText::new(format!("{}, {} sessions{now}", util::playtime(a.minutes), a.sessions)).color(TEXT_DIM()));
                            },
                        );
                    }
                });
                gap(ui);
            }
        });
        dialog::footer(ui, "A backup is your undo: Settings → Backups.", |ui| {
            import = dialog::main_button(ui, plan.sessions > 0, "Import").clicked();
            close = dialog::button(ui, true, "Not now").clicked();
        });
    });
    (import, close || !open)
}

fn about(p: &Pending) -> String {
    let mut t = vec![];
    if let Some(pl) = &p.platform {
        t.push(pl.clone());
    } else if p.key.starts_with("steam:") {
        t.push("Steam".into());
    }
    t.push(format!("{} played", util::playtime(p.minutes)));
    t.push(format!("{} {}", p.sessions, if p.sessions == 1 { "session" } else { "sessions" }));
    t.push(format!("last {}", util::date(p.last)));
    t.join(" · ")
}

/// Returns whether to apply, and whether to close.
fn review_popup(ctx: &egui::Context, r: &mut Review, games: &[Game], stacked: bool) -> (bool, bool) {
    let (mut close, mut open, mut apply) = (false, true, false);
    let name = |id: i64| {
        games.iter().find(|g| g.id == id).map_or(format!("#{id}"), |g| match gamut_core::health::platform(g) {
            "" => g.name.clone(),
            p => format!("{} ({p})", g.name),
        })
    };
    let (mut guessed, mut new, mut tools) = (Vec::new(), Vec::new(), Vec::new());
    for p in &r.rows {
        match (p.tool, p.guess) {
            (true, _) => tools.push(p),
            (_, Some(_)) => guessed.push(p),
            _ => new.push(p),
        }
    }
    let (choice, search) = (&mut r.choice, &mut r.search);
    dialog::show(ctx, "deck_review", "Steam Deck games", REVIEW, stacked, &mut open, |ui| {
        dialog::bar(ui, |ui| {
            theme::toolbar(ui, |ui| {
                ui.label(format!(
                    "{} apps played on the Deck: {} may already be in your library, {} aren't, {} look like tools.",
                    guessed.len() + new.len() + tools.len(),
                    guessed.len(),
                    new.len(),
                    tools.len()
                ));
            });
        });
        dialog::body(ui, "deck_review", true, true, |ui| {
            for (title, note, list) in [
                ("May already be in your library", "Same name as a game you have. Pick what each one is.", &guessed),
                ("Not in your library", "Added as games you play on the Deck, with their time (no launch on this PC), or link them to a game you have.", &new),
                ("Tools and launchers", "Emulators started on their own, streaming apps and Steam tools. Ignored ones aren't asked about again.", &tools),
            ] {
                if list.is_empty() {
                    continue;
                }
                theme::card(ui, &format!("{title} ({})", list.len()), |ui| {
                    ui.label(theme::note(note));
                    for p in list.iter() {
                        row(ui, p, choice, search, games, &name);
                    }
                });
                gap(ui);
            }
        });
        dialog::footer(ui, "Decided apps aren't asked about again; links can be changed by reviewing later.", |ui| {
            apply = dialog::main_button(ui, true, "Apply").clicked();
            close = dialog::button(ui, true, "Cancel").clicked();
        });
    });
    (apply, close || !open)
}

fn row(ui: &mut Ui, p: &Pending, choice: &mut HashMap<String, Choice>, search: &mut HashMap<String, String>, games: &[Game], name: &dyn Fn(i64) -> String) {
    let c = choice.entry(p.key.clone()).or_insert(Choice::Later);
    let text = |c: &Choice| match c {
        Choice::Link(id) => format!("Same as {}", name(*id)),
        Choice::Search => "Same as another game…".into(),
        Choice::New => "Add as a new game".into(),
        Choice::Ignore => "Ignore".into(),
        Choice::Later => "Decide later".into(),
    };
    dialog::item(ui, |ui| {
        let label = if p.name.is_empty() { format!("Unknown app {}", p.app_id) } else { p.name.clone() };
        let w = (ui.available_width() * 0.5).min(editor::scaled(360.0));
        dialog::line(
            ui,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(&label).color(theme::TEXT()));
                    ui.label(theme::note(&about(p))).on_hover_text(&p.cmd);
                });
            },
            |ui| {
                editor::combo(ui, &format!("deck {}", p.key), editor::combo_text(ui, &text(c), w), w, |ui| {
                    let mut opts: Vec<Choice> = p.guess.map(Choice::Link).into_iter().collect();
                    if let Choice::Link(id) = c {
                        if Some(*id) != p.guess {
                            opts.push(Choice::Link(*id));
                        }
                    }
                    opts.extend([Choice::Search, Choice::New, Choice::Ignore, Choice::Later]);
                    for o in opts {
                        let t = text(&o);
                        ui.selectable_value(c, o, t);
                    }
                });
            },
        );
        if *c != Choice::Search {
            return;
        }
        let q = search.entry(p.key.clone()).or_insert_with(|| p.name.clone());
        ui.add(egui::TextEdit::singleline(q).hint_text("Search your library").desired_width(editor::scaled(320.0)));
        let k = util::fold_text(q.trim());
        if k.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for g in games.iter().filter(|g| util::fold_text(&g.name).contains(&k)).take(8) {
                if ui.button(name(g.id)).clicked() {
                    *c = Choice::Link(g.id);
                }
            }
        });
    });
}

impl GamutApp {
    pub(super) fn deck_ask(&mut self, ask: Ask) {
        match ask {
            Ask::Connect => {
                let Some(s) = self.settings.as_ref() else { return };
                self.deck.connecting = true;
                self.workers.deck_connect(s.deck.address.clone(), s.deck.code.clone());
            }
            Ask::Sync => self.workers.deck_sync(false),
            Ask::Review => self.deck.review = Some(Review::new(self.deck.pending.clone())),
        }
    }

    /// Saves the Deck's address, code and identity at once (no Save needed), keeping other unsaved edits.
    fn save_deck(&mut self, f: impl Fn(&mut deck::Settings)) {
        let mut cfg = self.cfg.write().unwrap();
        f(&mut cfg.deck);
        if let Err(e) = cfg.save(&self.paths.config) {
            self.toasts.error(format!("Saving settings failed: {e:#}"));
        }
        drop(cfg);
        if let Some(s) = self.settings.as_mut() {
            f(&mut s.deck);
        }
    }

    pub(super) fn deck_connected(&mut self, r: Result<(String, String, deck::Info), String>) {
        self.deck.connecting = false;
        match r {
            Ok((address, code, info)) => {
                self.save_deck(|d| {
                    (d.address, d.code, d.device, d.name) = (address.clone(), code.clone(), info.device.clone(), info.name.clone());
                });
                self.toasts.success(format!("Connected to {}. Reading its play sessions…", if info.name.is_empty() { "the Steam Deck" } else { &info.name }));
                self.workers.deck_sync(false);
            }
            Err(e) => self.toasts.error(format!("Couldn't reach the Steam Deck: {e}. Is it awake, with Gamut Recorder installed, on the same network?")),
        }
    }

    pub(super) fn deck_synced(&mut self, r: Result<crate::workers::DeckSynced, String>, quiet: bool) {
        let mut d = match r {
            Ok(d) => d,
            Err(e) => {
                self.deck.last = Some((gamut_core::now(), "sync failed".into()));
                self.toasts.error(format!("Steam Deck: {e}"));
                return;
            }
        };
        self.deck.approved = Some(d.approved);
        if let Some(plan) = d.preview.take() {
            self.deck.preview = Some(plan);
        }
        let p = match &d.pulled {
            Ok(p) => p,
            Err(e) => {
                // An asleep Deck is normal for background pulls; the review list is fresh anyway.
                if !quiet {
                    self.deck.last = Some((gamut_core::now(), "not reachable".into()));
                    self.toasts.error(format!("Couldn't reach the Steam Deck: {e}"));
                }
                self.deck.pending = d.pending;
                return;
            }
        };
        let cur = self.cfg.read().unwrap().deck.clone();
        if (cur.address != p.address || cur.name != p.name || cur.device != p.device) && !p.device.is_empty() {
            let (a, n, dev) = (p.address.clone(), p.name.clone(), p.device.clone());
            self.save_deck(|s| (s.address, s.name, s.device) = (a.clone(), n.clone(), dev.clone()));
        }
        if !d.approved {
            // Fetched only: the preview window (on manual pulls) says what importing would do.
            self.deck.last = Some((gamut_core::now(), "waiting for the first import".into()));
            return;
        }
        let fresh: Vec<&Pending> = d.pending.iter().filter(|x| !x.tool && !self.deck.told.contains(&x.key)).collect();
        let waiting = d.pending.len();
        if !quiet || (!fresh.is_empty() && p.new > 0) {
            let mut m = format!("Steam Deck: {} new {}", p.new, if p.new == 1 { "session" } else { "sessions" });
            if waiting > 0 {
                m += &format!(", {waiting} {} to review in Settings → Stores", if waiting == 1 { "game" } else { "games" });
            }
            self.toasts.info(format!("{m}."));
        }
        self.deck.told.extend(d.pending.iter().map(|x| x.key.clone()));
        self.deck.last = Some((gamut_core::now(), format!("{} new sessions", p.new)));
        let new = p.new;
        self.deck.pending = d.pending;
        let sh = &d.shots;
        if sh.copied > 0 {
            self.toasts.info(format!("Steam Deck: {} new {}.", sh.copied, if sh.copied == 1 { "screenshot" } else { "screenshots" }));
            self.workers.index_shots();
        } else if !quiet && sh.unmatched > 0 && sh.listed == sh.unmatched {
            self.toasts.info(format!("Steam Deck: {} screenshots aren't of a game linked here, so they weren't copied.", sh.unmatched));
        }
        if new > 0 {
            self.sessions = None;
            self.reload_all();
        }
    }

    pub(super) fn deck_imported(&mut self, r: Result<Plan, String>) {
        match r {
            Ok(plan) => {
                let n: usize = plan.auto.iter().map(|a| a.sessions).sum();
                let waiting = plan.pending.len();
                self.toasts.success(format!(
                    "Steam Deck: {n} sessions imported for {} apps{}.",
                    plan.auto.len(),
                    if waiting > 0 { format!(", {waiting} to review") } else { String::new() }
                ));
                self.deck.approved = Some(true);
                self.deck.last = Some((gamut_core::now(), format!("{n} sessions imported")));
                self.deck.told.extend(plan.pending.iter().map(|x| x.key.clone()));
                self.deck.pending = plan.pending;
                if waiting > 0 {
                    self.deck.review = Some(Review::new(self.deck.pending.clone()));
                }
                self.sessions = None;
                self.reload_all();
            }
            Err(e) => self.toasts.error(format!("Steam Deck import failed: {e}")),
        }
    }

    pub(super) fn deck_preview_window(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.deck.preview.as_ref() else { return };
        let (import, close) = preview_popup(ctx, plan, &self.games, self.settings.is_some());
        if import {
            if self.workers.deck_import() {
                self.deck.preview = None;
            } else {
                self.toasts.info("Still reading from the Steam Deck. Try again in a moment.");
            }
        } else if close {
            self.deck.preview = None;
        }
    }

    pub(super) fn deck_review_window(&mut self, ctx: &egui::Context) {
        let Some(r) = self.deck.review.as_mut() else { return };
        let (apply, close) = review_popup(ctx, r, &self.games, self.settings.is_some());
        if apply {
            let r = self.deck.review.take().unwrap();
            let (mut linked, mut added, mut ignored, mut art) = (0, 0, 0, Vec::new());
            let mut done = HashSet::new();
            let res: anyhow::Result<()> = r.rows.iter().try_for_each(|p| {
                match r.choice.get(&p.key) {
                    Some(Choice::Link(id)) => {
                        p.keys().try_for_each(|k| deck::link(&self.lib, k, *id))?;
                        linked += 1;
                    }
                    Some(Choice::New) => {
                        let id = deck::add_new(&self.lib, p)?;
                        if !p.key.starts_with("steam:") {
                            art.push((id, p.app_id));
                        }
                        added += 1;
                    }
                    Some(Choice::Ignore) => {
                        p.keys().try_for_each(|k| deck::ignore(&self.lib, k))?;
                        ignored += 1;
                    }
                    _ => return Ok(()),
                }
                done.insert(p.key.clone());
                Ok(())
            });
            self.deck.pending.retain(|p| !done.contains(&p.key));
            for (id, app) in art {
                self.workers.deck_art(id, app);
            }
            match res {
                Ok(()) => self.toasts.success(format!("Steam Deck: {linked} linked, {added} added, {ignored} ignored.")),
                Err(e) => self.toasts.error(format!("Steam Deck review failed: {e:#}")),
            }
            self.sessions = None;
            self.reload_all();
            self.workers.kick();
        } else if close {
            self.deck.review = None;
        }
    }
}

#[cfg(test)]
pub(super) fn sample(ui: &mut Ui) {
    let mut s = deck::Settings { address: "192.168.0.20:47615".into(), code: "AAAA-BBBB-CCCC".into(), device: "x".into(), name: "steamdeck".into() };
    let mut st = DeckUi { last: Some((1_790_000_000, "3 new sessions".into())), ..Default::default() };
    st.pending = sample_rows();
    let _ = card(ui, &mut s, &st, true);
}

#[cfg(test)]
fn sample_rows() -> Vec<Pending> {
    let p = |key: &str, name: &str, guess: Option<i64>, tool: bool| Pending {
        key: key.into(),
        name: name.into(),
        app_id: 3_000_000_000,
        platform: Some(deck::PC.into()),
        cmd: "\"/run/media/deck/SD Card/g/Game.exe\"".into(),
        minutes: 125,
        sessions: 3,
        last: 1_790_000_000,
        guess,
        tool,
        also: Vec::new(),
    };
    vec![p("a", "Pokemon Insurgence", None, false), p("b", dialog::testing::LONG, Some(1), false), p("c", "Moonlight", None, true)]
}

#[cfg(test)]
pub(super) fn sample_preview(ctx: &egui::Context) {
    let mut games = vec![Game::new_custom("Fire Emblem: The Blazing Blade".into(), None), Game::new_custom(dialog::testing::LONG.into(), None)];
    games[1].id = 2;
    games[1].source = Source::Steam;
    let auto = |name: &str, game: i64| deck::Auto { name: name.into(), game, minutes: 795, sessions: 40 };
    let plan = Plan { auto: vec![auto("FE7", 0), auto(dialog::testing::LONG, 2)], pending: sample_rows(), sessions: 1453, since: Some(1_700_000_000) };
    let _ = preview_popup(ctx, &plan, &games, false);
}

#[cfg(test)]
pub(super) fn sample_review(ctx: &egui::Context) {
    let games = vec![Game::new_custom("Mine".into(), None)];
    let mut r = Review::new(sample_rows());
    r.choice.insert("a".into(), Choice::Search);
    let _ = review_popup(ctx, &mut r, &games, false);
}
