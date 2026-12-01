//! Settings → Stores, and the review dialog that matches a store's games to the library before importing.
use super::*;
use crate::editor::{self, gap};
use gamut_core::stores::sync::{self, Decision, Match, Planned};
use gamut_core::stores::{battlenet, ea, epic, playstation, xbox_account, Account, Store};
use gamut_core::health;
use std::collections::HashMap;

const REVIEW: dialog::Size = dialog::Size::Full(vec2(800.0, 720.0));

pub(super) struct Review {
    store: Store,
    plan: Vec<Planned>,
    /// Doubts and new games: what to do with each (by store id).
    choice: HashMap<String, Decision>,
    /// Also offer subscription games (`Config::subscription_games`, saved by Import).
    plus: bool,
}

impl Review {
    pub(super) fn new(store: Store, plan: Vec<Planned>, plus: bool) -> Self {
        let choice = plan
            .iter()
            .filter_map(|p| match &p.m {
                Match::Doubt(c) => Some((p.game.id.clone(), Decision::Link(c[0]))),
                Match::New if p.is_clear() => Some((p.game.id.clone(), Decision::Import)),
                // Probably owned elsewhere: only imported when ticked.
                Match::New => Some((p.game.id.clone(), Decision::Skip)),
                _ => None,
            })
            .collect();
        Review { store, plan, choice, plus }
    }
}

/// What the Stores tab asks for.
pub(super) enum Ask {
    Review(Store),
    Several,
}

/// Games owned on several stores, to hide the copies the user doesn't want to see.
pub(super) struct Several {
    groups: Vec<Vec<i64>>,
    /// Store to keep for every game, awaiting confirmation.
    keep: Option<String>,
}

impl Several {
    pub(super) fn new(games: &[Game]) -> Self {
        Several { groups: health::several_stores(games), keep: None }
    }
}

/// What importing a store does, and the details.
fn about(store: Store) -> (&'static str, &'static str) {
    match store {
        Store::Gog => (
            "Adds the games you own from GOG Galaxy. Without Galaxy, only installed games are found.",
            "Games installed with GOG's own installers are found too. Install opens the game in GOG Galaxy.",
        ),
        Store::Epic => (
            "Installed games are always found. Sign in to add the games you own and their playtime.",
            "Games start and install through the Epic Games Launcher.",
        ),
        Store::Ubisoft => (
            "Adds the games in Ubisoft Connect's list on this PC; no sign-in needed. If you also have a game on Steam, the Ubisoft copy is hidden.",
            "The list only changes when you open Ubisoft Connect. Copies bought on other stores, such as Steam, are left out.\n\n\
             The Ubisoft copy is hidden once, unless it's the only installed one; show it again to keep both.\n\n\
             Games start and install through Ubisoft Connect.",
        ),
        Store::Ea => (
            "Adds the PC games you own and their playtime. Copies from Steam or Epic are left out.",
            "Review has an option for EA Play games. Games from a Playnite import are matched by EA's id.\n\n\
             Games start and install through the EA App.",
        ),
        Store::BattleNet => (
            "Installed games are always found. Read your games list to add the ones you own.",
            "Old CD-key games aren't included. Games from a Playnite import are matched by Battle.net's id.\n\n\
             Games start and install through Battle.net.",
        ),
        Store::Xbox => (
            "Installed games are always found. Sign in to add the PC and console games you've played and their playtime.",
            "Installed means with the Xbox app or the Microsoft Store. Xbox doesn't list games you own but never started.\n\n\
             Syncing adds new console games only once you've imported some in Review.\n\n\
             Install opens a game's Microsoft Store page; Game Pass games need an active subscription.",
        ),
        Store::PlayStation => (
            "Adds the games you've bought or played, and PS4 and PS5 playtime. They can't be started or installed on this PC.",
            "Review has an option for PlayStation Plus games. Games from a Playnite import are matched by Sony's id.\n\n\
             Syncing adds new games only once you've imported some in Review.",
        ),
    }
}

/// What a store's card shows.
#[derive(Clone, Default)]
struct Info {
    /// Imported before, so it can be kept in sync.
    on: bool,
    linked: usize,
    skipped: usize,
    busy: bool,
    /// Its sign-in window is open.
    waiting: bool,
    account: Option<Account>,
    /// Ubisoft Connect's list can't be read.
    encrypted: bool,
    /// When Battle.net's games were read.
    read: Option<i64>,
}

/// What a store's card asks for.
#[derive(Debug, PartialEq)]
enum Do {
    Review,
    StopSync,
    Unskip,
    /// Opens the store's sign-in window.
    Window,
    SignOut,
    /// Signs in with what was pasted.
    Paste,
    Open(String),
    /// Forgets Battle.net's games.
    Forget,
}

/// The Stores tab.
pub(super) fn tab(ui: &mut Ui, s: &mut gamut_core::Config, lib: &gamut_core::Library, workers: &crate::workers::Workers, root: &std::path::Path, st: &mut SignInUi) -> Option<Ask> {
    let mut ask = None;
    for store in Store::ALL {
        let info = Info {
            on: s.stores.iter().any(|k| k == store.key()),
            linked: lib.store_links(store.name()).map(|l| l.len()).unwrap_or(0),
            skipped: lib.store_skipped(store.name()).map(|l| l.len()).unwrap_or(0),
            busy: workers.store_busy(store),
            waiting: st.waiting.contains(&store),
            account: st.account(store, root),
            encrypted: store == Store::Ubisoft && gamut_core::stores::ubisoft::encrypted(),
            read: if store == Store::BattleNet { *st.battlenet.get_or_insert_with(|| battlenet::last_read(root)) } else { None },
        };
        let pasted = if store == Store::Epic { &mut st.code } else { &mut st.npsso };
        for d in card(ui, store, &info, pasted) {
            match d {
                Do::Review => ask = Some(Ask::Review(store)),
                Do::StopSync => s.stores.retain(|k| k != store.key()),
                Do::Unskip => _ = lib.unskip_store(store.name()),
                Do::Window => {
                    workers.window_login(store);
                    st.waiting.push(store);
                }
                Do::SignOut => {
                    match store {
                        Store::Epic => epic::logout(root),
                        Store::Ea => ea::logout(root),
                        Store::PlayStation => playstation::logout(root),
                        _ => xbox_account::logout(root),
                    }
                    workers.read_dlc();
                    st.accounts.clear();
                }
                Do::Paste => workers.paste_login(store, std::mem::take(if store == Store::Epic { &mut st.code } else { &mut st.npsso })),
                Do::Open(url) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
                Do::Forget => {
                    battlenet::forget(root);
                    st.battlenet = None;
                }
            }
        }
        if !workers.store_busy(store) {
            st.waiting.retain(|w| *w != store);
        }
        gap(ui);
    }
    if several_card(ui) {
        ask = Some(Ask::Several);
    }
    ask
}

fn several_card(ui: &mut Ui) -> bool {
    theme::card(ui, "Games on several stores", |ui| {
        ui.label(theme::note("Optional: if you own a game on more than one store, hide the copies you don't want to see."));
        ui.button("Choose copies…").clicked()
    })
}

/// One store. `pasted` is the sign-in code being pasted, for Epic and PlayStation.
fn card(ui: &mut Ui, store: Store, i: &Info, pasted: &mut String) -> Vec<Do> {
    let mut out = Vec::new();
    theme::card(ui, store.name(), |ui| {
        let (about, more) = about(store);
        ui.label(theme::note(about));
        ui.label(RichText::new("More info").underline().color(theme::TEXT_DIM())).on_hover_text(more);
        if i.encrypted {
            ui.label(theme::note(
                "This version of Ubisoft Connect encrypts its games list, which Gamut can't read. Games from the last list \
                 Gamut saved keep working, but new purchases aren't found.",
            ));
        }
        match store {
            Store::Epic | Store::PlayStation => pasted_sign_in(ui, store, i, pasted, &mut out),
            Store::Xbox | Store::Ea => window_sign_in(ui, store, i, &mut out),
            Store::BattleNet => battlenet_games(ui, i, &mut out),
            Store::Gog | Store::Ubisoft => {}
        }
        // Their games are only known from the account.
        let ready = !matches!(store, Store::PlayStation | Store::Ea) || i.account.as_ref().is_some_and(|a| !a.expired);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let label = if i.on { "Review…" } else { "Import games…" };
            let import = ui.add_enabled(!i.busy && ready, egui::Button::new(label));
            let import = if ready { import } else { import.on_disabled_hover_text("Sign in first") };
            if import.on_hover_text("Shows what's new and what may already be in your library before anything changes").clicked() {
                out.push(Do::Review);
            }
            // Not while signing in: that has its own message.
            if i.busy && !i.waiting {
                ui.spinner();
            }
            if i.on {
                let mut keep = true;
                if ui.checkbox(&mut keep, "Keep in sync").on_hover_text("On start, hourly and with Refresh").changed() && !keep {
                    out.push(Do::StopSync);
                }
            }
            let mut status = format!("{} games linked", i.linked);
            if i.skipped > 0 {
                status += &format!(", {} not imported", i.skipped);
            }
            ui.label(RichText::new(status).color(TEXT_DIM()));
            if i.skipped > 0 && ui.button("Offer them again").clicked() {
                out.push(Do::Unskip);
            }
        });
    });
    out
}

#[derive(Default)]
pub(super) struct SignInUi {
    /// Epic authorization code being pasted.
    code: String,
    /// PlayStation's token being pasted.
    npsso: String,
    /// Each store's account and when it was read (a sync can find it expired).
    accounts: HashMap<&'static str, (std::time::Instant, Option<Account>)>,
    /// Stores whose sign-in window is open.
    waiting: Vec<Store>,
    /// When Battle.net's games were last read, once looked up.
    battlenet: Option<Option<i64>>,
}

impl SignInUi {
    fn account(&mut self, store: Store, root: &std::path::Path) -> Option<Account> {
        let read = || (std::time::Instant::now(), store.account(root));
        let e = self.accounts.entry(store.key()).or_insert_with(read);
        if e.0.elapsed().as_secs() >= 5 {
            *e = read();
        }
        e.1.clone()
    }
}

/// A green dot and who's signed in, or a red one once that expired.
fn account_status(ui: &mut Ui, a: &Account) {
    let (color, text) = if a.expired { (theme::DANGER(), "Sign-in expired for") } else { (theme::GOOD(), "Signed in as") };
    crate::keycheck::dot(ui, color);
    ui.label(format!("{text} {}", a.name));
}

/// Who's signed in to Xbox or EA and Sign out, or the button that opens the store's sign-in window.
fn window_sign_in(ui: &mut Ui, store: Store, i: &Info, out: &mut Vec<Do>) {
    let owner = if store == Store::Ea { "EA" } else { "Microsoft" };
    ui.horizontal_wrapped(|ui| {
        if let Some(a) = &i.account {
            account_status(ui, a);
        }
        if i.account.as_ref().is_none_or(|a| a.expired) && ui.add_enabled(!i.busy, egui::Button::new(format!("Sign in with {owner}…"))).clicked() {
            out.push(Do::Window);
        }
        if i.waiting {
            ui.label(RichText::new(format!("Finish in the {owner} window, or close it to cancel.")).color(TEXT_DIM()));
        }
        if i.account.is_some() && ui.button("Sign out").clicked() {
            out.push(Do::SignOut);
        }
    });
    if let Some(p) = i.account.as_ref().filter(|a| store == Store::Ea && !a.expired).and_then(|a| a.problem.as_ref()) {
        ui.label(theme::note(&format!("Last time, Gamut {p}")));
    }
    if i.account.is_none() && store == Store::Ea {
        ui.label(theme::note(
            "Opens EA's own sign-in page in a private window; Gamut never sees your password. If it offers to remember you, tick that so the \
             sign-in lasts longer. Gamut keeps the sign-in's cookies, encrypted for your Windows account. EA has no official way for \
             other apps to do this, so it could stop working.",
        ));
    } else if i.account.is_none() {
        ui.label(theme::note(
            "Opens Microsoft's own sign-in page in a private window; Gamut never sees your password. It uses Playnite's \
             app registration, so Microsoft may show that name. Gamut keeps a sign-in token, encrypted for your Windows account.",
        ));
    }
}

/// When Battle.net's games were read, and the button that opens its sign-in window to read them.
fn battlenet_games(ui: &mut Ui, i: &Info, out: &mut Vec<Do>) {
    ui.horizontal_wrapped(|ui| {
        if let Some(t) = i.read {
            ui.label(format!("Games read on {}", crate::util::date(t)));
        }
        let label = if i.read.is_some() { "Read again…" } else { "Sign in and read my games…" };
        let button = ui.add_enabled(!i.busy, egui::Button::new(label));
        if button.on_hover_text("Gamut doesn't keep the sign-in, so you sign in each time. Only needed after getting new games; installs are noticed without it.").clicked() {
            out.push(Do::Window);
        }
        if i.waiting {
            ui.label(RichText::new("Finish in the Battle.net window, or close it to cancel.").color(TEXT_DIM()));
        }
        if i.read.is_some() && ui.add_enabled(!i.busy, egui::Button::new("Forget")).on_hover_text("Games in your library stay").clicked() {
            out.push(Do::Forget);
        }
    });
    if i.read.is_none() {
        ui.label(theme::note(
            "Opens Blizzard's own sign-in page in a private window, reads your games list there and closes it. Gamut never sees your \
             password and doesn't keep the sign-in, so read again after getting new games.",
        ));
    }
}

/// Epic or PlayStation. Signed in: who, and sign out. Else: open the store's pages and paste what they show.
fn pasted_sign_in(ui: &mut Ui, store: Store, i: &Info, pasted: &mut String, out: &mut Vec<Do>) {
    if let Some(a) = &i.account {
        ui.horizontal_wrapped(|ui| {
            account_status(ui, a);
            if ui.button("Sign out").clicked() {
                out.push(Do::SignOut);
            }
        });
        if !a.expired {
            if let Some(p) = a.problem.as_ref().filter(|_| store == Store::PlayStation) {
                ui.label(theme::note(&format!("Last time, Gamut {p}")));
            }
            return;
        }
    }
    let epic = store == Store::Epic;
    ui.horizontal_wrapped(|ui| {
        let (hint, sign_in) = if epic {
            if ui.button("1. Open Epic sign-in").on_hover_text("Sign in on Epic's site; it then shows a page with an authorizationCode").clicked() {
                out.push(Do::Open(epic::login_url()));
            }
            ("2. Paste the authorizationCode (or the whole page)", "3. Sign in")
        } else {
            if ui.button("1. Open PlayStation").on_hover_text("Sign in on playstation.com in your browser").clicked() {
                out.push(Do::Open(playstation::SIGN_IN_URL.into()));
            }
            let page = ui.button("2. Show token").on_hover_text("In the same browser, once you're signed in: Sony's page with your npsso token");
            if page.clicked() {
                out.push(Do::Open(playstation::NPSSO_URL.into()));
            }
            ("3. Paste it (or the whole page)", "4. Sign in")
        };
        let w = editor::scaled(if epic { 350.0 } else { 230.0 }).min(ui.max_rect().width());
        editor::field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(pasted).password(!epic).hint_text(hint).desired_width(w)));
        if ui.add_enabled(!pasted.trim().is_empty() && !i.busy, egui::Button::new(sign_in)).clicked() {
            out.push(Do::Paste);
        }
    });
    ui.label(theme::note(if epic {
        "The code works once, for a few minutes. Gamut keeps a sign-in token, encrypted for your Windows account."
    } else {
        "That token is like a password for your PlayStation account: never share it. Gamut uses it once to sign in and doesn't save it; \
         it keeps its own sign-in token, encrypted for your Windows account. Sony needs a new sign-in about every two months."
    }));
}

impl GamutApp {
    pub(super) fn several_window(&mut self, ctx: &egui::Context) {
        let Some(w) = self.several.as_mut() else { return };
        let (hide, close) = several_popup(ctx, w, &self.games, self.settings.is_some());
        if let Some(ids) = hide {
            let r = ids.iter().try_for_each(|&id| self.lib.set_hidden(id, true));
            self.reload_all();
            self.several = Some(Several::new(&self.games));
            match r {
                Ok(()) => self.toasts.success(format!("Hid {} {}. The Hidden filter shows them.", ids.len(), if ids.len() == 1 { "game" } else { "games" })),
                Err(e) => self.toasts.error(format!("Hiding games failed: {e:#}")),
            }
        } else if close {
            self.several = None;
        }
    }

    /// Shows what the account owns; syncing stays off until that review is applied, so nothing imports unasked.
    pub(super) fn store_signed_in(&mut self, store: Store, name: String) {
        self.sign_in.accounts.clear();
        self.sign_in.waiting.retain(|s| *s != store);
        // The open game and the background check can use it now.
        (self.ach, self.ach_store) = (None, None);
        self.workers.achievements(0);
        self.toasts.success(format!("Signed in to {} as {name}. Reading your games…", store.name()));
        let key = store.key();
        let mut cfg = self.cfg.write().unwrap();
        if cfg.stores.iter().any(|k| k == key) {
            cfg.stores.retain(|k| k != key);
            if let Err(e) = cfg.save(&self.paths.config) {
                self.toasts.error(format!("Saving settings failed: {e:#}"));
            }
        }
        drop(cfg);
        if let Some(s) = self.settings.as_mut() {
            s.stores.retain(|k| k != key);
        }
        self.workers.store_review(store);
    }

    /// Unlike a sign-in, this can't change what syncs may import: the review shows what's new.
    pub(super) fn store_games_read(&mut self, store: Store, n: usize) {
        self.sign_in.battlenet = None;
        self.sign_in.waiting.retain(|s| *s != store);
        self.toasts.success(format!("Read {n} games from {}.", store.name()));
        self.workers.store_review(store);
    }

    pub(super) fn review_window(&mut self, ctx: &egui::Context) {
        let Some(r) = self.store_review.as_mut() else { return };
        let (apply, close) = review_popup(ctx, r, &self.games, self.settings.is_some());
        if apply {
            let mut r = self.store_review.take().unwrap();
            if !r.plus {
                r.plan.retain(|p| !p.can_leave_out());
            }
            let applied = sync::apply(&mut self.lib, r.store, &r.plan, sync::decided(&r.choice)).and_then(|a| {
                let chosen: Vec<String> = r.choice.iter().filter(|(_, d)| **d == Decision::Import).map(|(id, _)| id.clone()).collect();
                Ok((a, sync::steam_first(&self.lib, r.store, &chosen)?))
            });
            match applied {
                Ok((a, hid)) => {
                    if hid > 0 {
                        self.toasts.info(sync::hid_text(r.store, hid));
                    }
                    self.workers.achievements(0);
                    self.workers.read_dlc();
                    self.toasts.success(format!("{}: {} imported, {} updated, {} not imported.", r.store.name(), a.added, a.updated, a.skipped));
                    let mut cfg = self.cfg.write().unwrap();
                    let added = !cfg.stores.iter().any(|k| k == r.store.key());
                    if added {
                        cfg.stores.push(r.store.key().into());
                    }
                    if cfg.set_subscription_games(r.store, r.plus) | added {
                        if let Some(s) = self.settings.as_mut() {
                            (s.stores, s.psn_plus, s.ea_play) = (cfg.stores.clone(), cfg.psn_plus, cfg.ea_play);
                        }
                        if let Err(e) = cfg.save(&self.paths.config) {
                            self.toasts.error(format!("Saving settings failed: {e:#}"));
                        }
                    }
                    drop(cfg);
                    self.reload_all();
                    self.workers.kick();
                }
                Err(e) => self.toasts.error(format!("{} import failed: {e:#}", r.store.name())),
            }
        } else if close {
            self.store_review = None;
        }
        if self.store_review.is_none() && !self.reviews_next.is_empty() {
            self.workers.store_review(self.reviews_next.remove(0));
        }
    }
}

/// Games with copies on several stores. Returns the copies to hide, and whether to close.
fn several_popup(ctx: &egui::Context, w: &mut Several, games: &[Game], stacked: bool) -> (Option<Vec<i64>>, bool) {
    let (mut open, mut hide) = (true, None::<Vec<i64>>);
    let find = |id: &i64| games.iter().find(|g| g.id == *id);
    let groups: Vec<Vec<&Game>> = w.groups.iter().map(|ids| ids.iter().filter_map(find).collect::<Vec<_>>()).filter(|gs| gs.len() > 1).collect();
    let others = |gs: &[&Game], keep: &str| -> Vec<i64> { gs.iter().filter(|g| health::store(g) != keep).map(|g| g.id).collect() };
    let size = if groups.is_empty() { dialog::Size::Text(540.0) } else { REVIEW };
    let resp = dialog::show(ctx, "several_stores", "Games on several stores", size, stacked, &mut open, |ui| {
        if groups.is_empty() {
            dialog::body(ui, "several", false, false, |ui| ui.label("No game has visible copies on more than one store."));
            return;
        }
        let mut names: Vec<&str> = groups.iter().flatten().map(|g| health::store(g)).collect();
        names.sort_unstable();
        names.dedup();
        dialog::bar(ui, |ui| {
            theme::toolbar(ui, |ui| {
                ui.label(format!("For all {} games:", groups.len()));
                for s in names {
                    if ui.button(format!("Keep {s}")).on_hover_text(format!("Hide the other copies of games that have a {s} one")).clicked() {
                        w.keep = Some(s.to_string());
                    }
                }
            });
            let Some(s) = w.keep.clone() else { return };
            theme::toolbar(ui, |ui| {
                let ids: Vec<i64> = groups.iter().filter(|gs| gs.iter().any(|g| health::store(g) == s)).flat_map(|gs| others(gs, &s)).collect();
                let installed = ids.iter().filter_map(find).filter(|g| g.installed).count();
                let note = if installed > 0 { format!(" ({installed} installed)") } else { String::new() };
                ui.label(format!("Hide {} copies{note} that aren't from {s}?", ids.len()));
                if tint::sized_button(ui, !ids.is_empty(), RichText::new("Hide them"), vec2(100.0, 28.0), ACCENT(), theme::ACCENT_2()).clicked() {
                    hide = Some(ids);
                }
                if ui.button("Cancel").clicked() {
                    w.keep = None;
                }
            });
        });
        dialog::body(ui, "several", true, false, |ui| {
            theme::card(ui, "Choose copies", |ui| {
                ui.label(theme::note(
                    "Sometimes a different edition. Hidden copies stay in the library (Hidden filter) and nothing is uninstalled. \
                     Games you leave alone keep all their copies.",
                ));
                for gs in &groups {
                    dialog::item(ui, |ui| {
                        for g in gs {
                            let s = health::store(g);
                            let mut info = s.to_string();
                            if g.installed {
                                info += " · installed";
                            }
                            if g.playtime_min > 0 {
                                info += &format!(" · {} played", util::playtime(g.playtime_min));
                            }
                            let text = |ui: &mut Ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(RichText::new(&g.name).color(theme::TEXT()));
                                    ui.label(theme::note(&info));
                                });
                            };
                            dialog::line(ui, text, |ui| {
                                if ui.button(format!("Keep {s}")).on_hover_text("Hide the copies from other stores").clicked() {
                                    hide = Some(others(gs, s));
                                }
                            });
                        }
                    });
                }
            });
        });
    });
    (hide, !open || resp.should_close())
}

/// What a store's import would do. Returns whether to import, and whether to close.
fn review_popup(ctx: &egui::Context, r: &mut Review, games: &[Game], stacked: bool) -> (bool, bool) {
    let (mut close, mut open, mut apply) = (false, true, false);
    let name = |id: i64| games.iter().find(|g| g.id == id).map_or(format!("#{id}"), |g| match &g.platform {
        Some(p) if !p.starts_with("PC") => format!("{} ({p})", g.name),
        _ => g.name.clone(),
    });
    let full = |p: &Planned| p.game.platform.as_ref().map_or(p.game.name.clone(), |c| format!("{} ({c})", p.game.name));
    let (mut known, mut doubts, mut new, mut also) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (left_out, shown): (Vec<&Planned>, Vec<&Planned>) = r.plan.iter().partition(|p| !r.plus && p.can_leave_out());
    let plus_games = r.plan.iter().filter(|p| p.can_leave_out()).count();
    let mut leave_out = !r.plus;
    for p in shown.iter().copied() {
        match &p.m {
            Match::Linked(id) | Match::Exact(id) => known.push((p, *id)),
            Match::Doubt(_) => doubts.push(p),
            Match::New if p.is_clear() => new.push(p),
            Match::New => also.push(p),
        }
    }
    let choice = &mut r.choice;
    let title = format!("Import from {}", r.store.name());
    dialog::show(ctx, &title, &title, REVIEW, stacked, &mut open, |ui| {
        dialog::bar(ui, |ui| {
            theme::toolbar(ui, |ui| {
                ui.label(format!(
                    "{} games: {} already in your library, {} to check, {} you may have elsewhere, {} new.",
                    shown.len(),
                    known.len(),
                    doubts.len(),
                    also.len(),
                    new.len()
                ));
                if let Some(s) = r.store.subscription() {
                    ui.end_row();
                    ui.checkbox(&mut leave_out, format!("Leave out {s} games ({plus_games})"))
                        .on_hover_text(format!("Games you only have with {s}, not bought. Also applies to syncs. Games already in your library stay."));
                }
            });
        });
        dialog::body(ui, "review", true, true, |ui| {
            if !doubts.is_empty() {
                theme::card(ui, "May already be in your library", |ui| {
                    ui.label(theme::note("Same name or folder as a game you have. Pick what each one is."));
                    for p in &doubts {
                        let Match::Doubt(cands) = &p.m else { continue };
                        let c = choice.entry(p.game.id.clone()).or_insert(Decision::Link(cands[0]));
                        let text = |d: &Decision| match d {
                            Decision::Link(id) => format!("Same as {}", name(*id)),
                            Decision::Import => "Import as a new game".into(),
                            Decision::Skip => "Don't import".into(),
                        };
                        let w = (ui.available_width() * 0.5).min(editor::scaled(340.0));
                        dialog::line(ui, |ui| _ = ui.label(full(p)), |ui| {
                            editor::combo(ui, &format!("doubt {}", p.game.id), editor::combo_text(ui, &text(c), w), w, |ui| {
                                for d in cands.iter().map(|id| Decision::Link(*id)).chain([Decision::Import, Decision::Skip]) {
                                    let t = text(&d);
                                    ui.selectable_value(c, d, t);
                                }
                            });
                        });
                    }
                });
                gap(ui);
            }
            let all_or_none = |ui: &mut Ui, choice: &mut HashMap<String, Decision>, list: &[&Planned]| {
                ui.horizontal(|ui| {
                    for (text, d) in [("All", Decision::Import), ("None", Decision::Skip)] {
                        if ui.button(text).clicked() {
                            list.iter().for_each(|p| _ = choice.insert(p.game.id.clone(), d.clone()));
                        }
                    }
                });
            };
            if !also.is_empty() {
                theme::card(ui, &format!("You may have these elsewhere ({})", also.len()), |ui| {
                    ui.label(theme::note("Same game on another store, or another edition or version. Tick the ones you also want from this store."));
                    all_or_none(ui, choice, &also);
                    for p in &also {
                        let c = choice.entry(p.game.id.clone()).or_insert(Decision::Skip);
                        let mut on = *c == Decision::Import;
                        let rows: Vec<String> = p.also.iter().filter_map(|id| games.iter().find(|g| g.id == *id)).map(|g| format!("{} ({})", g.name, store_of(g))).collect();
                        let state = if p.game.installed { "  (installed)" } else { "" };
                        let why = if rows.is_empty() { "another version is in this list".into() } else { format!("you have {}", rows.join(", ")) };
                        if ui.checkbox(&mut on, format!("{}{state}  ·  {why}", full(p))).changed() {
                            *c = if on { Decision::Import } else { Decision::Skip };
                        }
                    }
                });
                gap(ui);
            }
            // PC games, then each console's.
            let mut groups: Vec<Option<&str>> = new.iter().map(|p| p.game.platform.as_deref()).collect();
            groups.sort();
            groups.dedup();
            for c in &groups {
                let new: Vec<&Planned> = new.iter().copied().filter(|p| p.game.platform.as_deref() == *c).collect();
                let title = c.map_or("New".to_string(), |c| format!("New: {c}"));
                theme::card(ui, &format!("{title} ({})", new.len()), |ui| {
                    if c.is_some() {
                        ui.label(theme::note("These can't be started or installed on this PC; they're added with their playtime."));
                    }
                    all_or_none(ui, choice, &new);
                    for p in &new {
                        let c = choice.entry(p.game.id.clone()).or_insert(Decision::Import);
                        let mut on = *c == Decision::Import;
                        let label = if p.game.installed { format!("{}  (installed)", p.game.name) } else { p.game.name.clone() };
                        if ui.checkbox(&mut on, label).changed() {
                            *c = if on { Decision::Import } else { Decision::Skip };
                        }
                    }
                });
                gap(ui);
            }
            if !new.is_empty() {
                ui.label(theme::note("Unticked games aren't imported or offered again (Settings → Stores can bring them back)."));
                gap(ui);
            }
            if left_out.is_empty() && known.is_empty() {
                return;
            }
            theme::card(ui, "Other games", |ui| {
                if !left_out.is_empty() {
                    egui::CollapsingHeader::new(format!("Left out: {} ({})", r.store.subscription().unwrap_or("Subscription"), left_out.len())).show(ui, |ui| {
                        ui.label(theme::note("If you own one of these (on disc, say), untick the option above and pick it from the list."));
                        left_out.iter().for_each(|p| _ = ui.label(full(p)));
                    });
                }
                if !known.is_empty() {
                    egui::CollapsingHeader::new(format!("Already in your library ({})", known.len())).show(ui, |ui| {
                        ui.label(theme::note("Linked by their store id: their installed state and launch follow the store from now on."));
                        for (p, id) in &known {
                            let lib_name = name(*id);
                            let same = sync::norm(&lib_name) == sync::norm(&p.game.name);
                            let label = if same { p.game.name.clone() } else { format!("{}  →  {lib_name}", p.game.name) };
                            ui.label(match r.store.subscription().filter(|_| p.game.subscription) {
                                Some(s) => format!("{label}  ·  {s}"),
                                None => label,
                            });
                        }
                    });
                }
            });
        });
        dialog::footer(ui, "Then kept in sync on start, hourly and with Refresh.", |ui| {
            apply = dialog::main_button(ui, true, "Import").clicked();
            close = dialog::button(ui, true, "Cancel").clicked();
        });
    });
    r.plus = !leave_out;
    (apply, close || !open)
}

/// Every store: `full` is signed in (some expired) with everything showing, otherwise new.
#[cfg(test)]
pub(super) fn sample(ui: &mut Ui, full: bool) {
    for store in Store::ALL {
        let problem = Some("couldn't read all of the games: the store's server said something long that has to wrap".into());
        let account = Account { name: "SomeoneWithALongName".into(), expired: matches!(store, Store::Xbox | Store::Epic), problem };
        let i = Info { on: true, linked: 1234, skipped: 56, busy: true, waiting: store == Store::BattleNet, account: Some(account), encrypted: store == Store::Ubisoft, read: Some(1_790_000_000) };
        let i = if full { i } else { Info::default() };
        let _ = card(ui, store, &i, &mut String::new());
        gap(ui);
    }
    let _ = several_card(ui);
}

#[cfg(test)]
fn sample_review() -> (Review, Vec<Game>) {
    use dialog::testing::LONG;
    let games: Vec<Game> = (1..=6)
        .map(|id| {
            let mut g = Game::new_custom(if id % 2 == 0 { LONG.into() } else { format!("Mine {id}") }, None);
            (g.id, g.playtime_min, g.store) = (id, 500, Some(["GOG", "Epic", "Steam"][id as usize % 3].into()));
            g
        })
        .collect();
    let planned = |n: usize, m: Match| Planned {
        game: gamut_core::stores::StoreGame {
            id: format!("id{n}"),
            name: if n % 4 == 0 { format!("{LONG} {n}") } else { format!("Game {n}") },
            installed: n % 3 == 0,
            platform: (n >= 30).then(|| "PlayStation 5".into()),
            ..Default::default()
        },
        m,
        also: Vec::new(),
        twin: false,
    };
    let mut plan: Vec<Planned> = vec![planned(1, Match::Doubt(vec![1, 2])), planned(4, Match::Doubt(vec![2])), planned(5, Match::Linked(5))];
    plan.extend([6, 8].map(|n| Planned { also: vec![2, 3], ..planned(n, Match::New) }));
    plan.extend((20..40).map(|n| planned(n, Match::New)));
    (Review::new(Store::PlayStation, plan, true), games)
}

#[cfg(test)]
pub(super) fn samples() -> dialog::testing::Samples {
    let (mut r, games) = sample_review();
    let copies = games.clone();
    let mut several = Several { groups: vec![vec![1, 2, 3], vec![4, 5]], keep: Some("GOG".into()) };
    vec![
        ("review", "Import from PlayStation".into(), Box::new(move |ctx| _ = review_popup(ctx, &mut r, &games, true))),
        ("several", "several_stores".into(), Box::new(move |ctx| _ = several_popup(ctx, &mut several, &copies, true))),
        ("several none", "several_stores".into(), Box::new(|ctx| _ = several_popup(ctx, &mut Several::new(&[]), &[], true))),
    ]
}

#[cfg(test)]
mod popup_tests {
    use super::*;
    use dialog::testing::Run;

    #[test]
    fn review_changes_only_what_is_clicked() {
        let _colors = theme::COLORS.read();
        let click = |text: &str| {
            let (mut r, games) = sample_review();
            if text == "None" {
                // Only the last console's card, so its button is the one on screen.
                r.plan.drain(..21);
            }
            let mut got = (false, false);
            let mut run = Run::new(vec2(1280.0, 800.0));
            let mut draw = |ctx: &egui::Context| got = review_popup(ctx, &mut r, &games, false);
            run.frames(&mut draw);
            run.click(text, &mut draw);
            let n = |d: Decision| r.choice.values().filter(|x| **x == d).count();
            (got, n(Decision::Import), n(Decision::Skip), r.plus)
        };
        assert_eq!(click("Import"), ((true, false), 20, 2, true));
        assert_eq!(click("Cancel"), ((false, true), 20, 2, true));
        assert_eq!(click("None"), ((false, false), 16, 6, true));
        assert!(!click("Leave out PlayStation Plus games (0)").3);
    }

    #[test]
    fn several_hides_the_other_copies() {
        let _colors = theme::COLORS.read();
        let games = sample_review().1;
        let click = |keep: Option<&str>, text: &str| {
            let mut w = Several { groups: vec![vec![1, 2, 3]], keep: keep.map(Into::into) };
            let mut got = (None, false);
            let mut run = Run::new(vec2(1280.0, 800.0));
            let mut draw = |ctx: &egui::Context| got = several_popup(ctx, &mut w, &games, false);
            run.frames(&mut draw);
            run.click(text, &mut draw);
            (got, w.keep)
        };
        // Game 1 is Epic's, 2 Steam's and 3 GOG's; the last button with the text is the game's own.
        assert_eq!(click(None, "Keep GOG"), ((Some(vec![1, 2]), false), None));
        assert_eq!(click(Some("Epic"), "Hide them").0, (Some(vec![2, 3]), false));
        assert_eq!(click(Some("Epic"), "Cancel"), ((None, false), None));
    }
}

#[cfg(test)]
mod card_tests {
    use super::*;

    /// What clicking `text` on the card asks for.
    fn click(store: Store, i: &Info, text: &str) -> Vec<Do> {
        let (ctx, mut pasted, mut out, mut at) = (egui::Context::default(), "code".to_string(), Vec::new(), None);
        theme::apply(&ctx);
        for n in 0..6 {
            let pos: egui::Pos2 = at.unwrap_or_default();
            let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let events = match n {
                3 => vec![egui::Event::PointerMoved(pos)],
                4 => vec![press(true)],
                5 => vec![press(false)],
                _ => Vec::new(),
            };
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0));
            let mut got = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(n as f64 * 0.1), events, ..Default::default() }, |ui| out.extend(card(ui, store, i, &mut pasted)));
            got.textures_delta.clear();
            at = got.shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
                _ => None,
            });
            assert!(at.is_some(), "no {text} for {}", store.name());
        }
        out
    }

    /// The dots on a store's card, by color.
    fn dots(store: Store, account: Option<Account>) -> Vec<egui::Color32> {
        let (ctx, i) = (egui::Context::default(), Info { on: true, account, read: Some(1_790_000_000), ..Default::default() });
        theme::apply(&ctx);
        let screen = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0)));
        let mut out = Vec::new();
        for _ in 0..3 {
            let mut got = ctx.run_ui(egui::RawInput { screen_rect: screen, ..Default::default() }, |ui| _ = card(ui, store, &i, &mut String::new()));
            got.textures_delta.clear();
            out = got.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == "● " => Some(t.galley.job.sections[0].format.color),
                _ => None,
            }).collect();
        }
        out
    }

    #[test]
    fn only_kept_sign_ins_have_a_dot() {
        let _colors = theme::COLORS.read();
        let account = |expired| Some(Account { name: "Someone".into(), expired, problem: None });
        for store in Store::ALL {
            let keeps = !matches!(store, Store::Gog | Store::Ubisoft | Store::BattleNet);
            assert_eq!(dots(store, None), []);
            assert_eq!(dots(store, account(false)), if keeps { vec![theme::GOOD()] } else { vec![] });
            assert_eq!(dots(store, account(true)), if keeps { vec![theme::DANGER()] } else { vec![] });
        }
    }

    #[test]
    fn buttons_ask_for_the_right_thing() {
        let _colors = theme::COLORS.read();
        let new = Info::default();
        let account = |expired| Info { on: true, skipped: 2, account: Some(Account { name: "Someone".into(), expired, problem: None }), ..Default::default() };
        for store in Store::ALL {
            // PlayStation's and EA's games need a sign-in first.
            let needs = matches!(store, Store::PlayStation | Store::Ea);
            assert_eq!(click(store, &new, "Import games…"), if needs { vec![] } else { vec![Do::Review] });
            let i = account(false);
            assert_eq!(click(store, &i, "Review…"), [Do::Review]);
            assert_eq!(click(store, &i, "Keep in sync"), [Do::StopSync]);
            assert_eq!(click(store, &i, "Offer them again"), [Do::Unskip]);
            assert_eq!(click(store, &Info { busy: true, ..i }, "Review…"), []);
            if !matches!(store, Store::Gog | Store::Ubisoft | Store::BattleNet) {
                assert_eq!(click(store, &account(true), "Sign out"), [Do::SignOut]);
            }
        }
        assert_eq!(click(Store::PlayStation, &account(true), "Review…"), []);
        assert_eq!(click(Store::Xbox, &new, "Sign in with Microsoft…"), [Do::Window]);
        assert_eq!(click(Store::Ea, &account(true), "Sign in with EA…"), [Do::Window]);
        assert_eq!(click(Store::Epic, &new, "1. Open Epic sign-in"), [Do::Open(epic::login_url())]);
        assert_eq!(click(Store::Epic, &new, "3. Sign in"), [Do::Paste]);
        assert_eq!(click(Store::PlayStation, &new, "1. Open PlayStation"), [Do::Open(playstation::SIGN_IN_URL.into())]);
        assert_eq!(click(Store::PlayStation, &new, "2. Show token"), [Do::Open(playstation::NPSSO_URL.into())]);
        assert_eq!(click(Store::PlayStation, &new, "4. Sign in"), [Do::Paste]);
        assert_eq!(click(Store::BattleNet, &new, "Sign in and read my games…"), [Do::Window]);
        let read = Info { read: Some(1_790_000_000), ..Default::default() };
        assert_eq!(click(Store::BattleNet, &read, "Read again…"), [Do::Window]);
        assert_eq!(click(Store::BattleNet, &read, "Forget"), [Do::Forget]);
    }
}
