//! Background threads: Steam scan, cover + metadata scrapers, playtime tracking.
use gamut_core::stores::{sync::Planned, Store};
use crossbeam_channel::{unbounded, Receiver, Sender};
use egui::Context;
use gamut_core::{achievements, launch::{self, Launched}, specialk, steam, sync, Config, Game, Library, Paths};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub enum Event {
    LibraryChanged,
    GameUpdated(i64),
    /// A game about to start, and its discs when it has several.
    Discs(Box<Game>, Vec<(u32, String)>),
    /// A game Gamut started is up.
    Launched(i64),
    Error(String),
    Info(String),
    /// Cover and/or banner (true when the banner changed) stored for a game.
    ArtSaved(i64, bool),
    /// Steam's art changed for these games (true when the banner did) and Gamut's copy followed.
    SteamArt(Vec<(i64, bool)>),
    /// Playnite folder + dry-run report, or why it couldn't be read.
    PlaynitePreview(Result<(std::path::PathBuf, gamut_core::playnite::Summary), String>),
    /// Finished import summary (or error); covers changed for these ids.
    PlayniteImported(Result<String, String>),
    /// Achievement cache changed for this game.
    Achievements(i64),
    /// Fresh screenshot index (newest first).
    Shots(Arc<Vec<gamut_core::screenshots::Shot>>),
    /// Owned DLC by game id.
    Dlc(HashMap<i64, Vec<gamut_core::dlc::Dlc>>),
    /// F12 saved a screenshot of this game.
    ShotTaken,
    /// A store's games matched to the library, for the review dialog.
    StoreReview(Store, Result<Vec<Planned>, String>),
    SignedIn(Store, String),
    /// Owned games read in a sign-in window that doesn't stay signed in: how many.
    GamesRead(Store, usize),
    /// A Steam Deck pull: new sessions and the apps waiting for review; `quiet` for background pulls.
    Deck(Result<DeckSynced, String>, bool),
    /// The first import was applied (Import in the preview).
    DeckImported(Result<gamut_core::deck::Plan, String>),
    /// The Deck answered at this address with this pairing code (Connect in Settings).
    DeckConnected(Result<(String, String, gamut_core::deck::Info), String>),
}

/// What a Steam Deck pull found; the review list is read even when the Deck can't be reached.
pub struct DeckSynced {
    pub pulled: Result<gamut_core::deck::Pulled, String>,
    pub pending: Vec<gamut_core::deck::Pending>,
    /// The first import was accepted; until then pulls only fetch.
    pub approved: bool,
    /// Before that, on manual pulls: what importing would do.
    pub preview: Option<gamut_core::deck::Plan>,
    /// Screenshots of non-Steam games copied from the Deck.
    pub shots: gamut_core::deck::ShotsPulled,
}

pub struct Workers {
    pub rx: Receiver<Event>,
    pub(crate) tx: Sender<Event>,
    kick_cover: Sender<()>,
    kick_meta: Sender<()>,
    pub pending_cover: Arc<AtomicUsize>,
    pub pending_meta: Arc<AtomicUsize>,
    pub scanning: Arc<AtomicBool>,
    pub backing_up: Arc<AtomicBool>,
    /// A store is being read for its review.
    /// Stores being read or signed in to, by `Store as usize`.
    store_busy: [Arc<AtomicBool>; Store::ALL.len()],
    /// A Steam Deck pull is running.
    pub deck_busy: Arc<AtomicBool>,
    /// Playnite import progress: (images done, images total); total 0 while idle.
    pub importing: Arc<(AtomicUsize, AtomicUsize)>,
    /// Games Gamut started itself and whose process is still alive.
    pub running: Arc<Mutex<HashSet<i64>>>,
    /// The launch being tracked for each of those games, once it has started.
    pub sessions: Sessions,
    /// Steam's currently running app id (0 = none).
    pub steam_running: Arc<AtomicU32>,
    /// Steam apps Gamut asked Steam to start, until Steam reports them running (or 90 s pass).
    pub steam_starting: Arc<Mutex<HashMap<u32, Instant>>>,
    /// Games whose HowLongToBeat times are being fetched.
    pub hltb_busy: Arc<Mutex<HashSet<i64>>>,
    /// What the last Special K update check found; true while one installs.
    pub sk_update: Arc<Mutex<specialk::update::Status>>,
    pub sk_installing: Arc<AtomicBool>,
    /// When ReShade's newest version was last looked up, and what was found; true while it downloads.
    reshade_latest: Arc<Mutex<(Option<Instant>, Latest)>>,
    pub reshade_busy: Arc<AtomicBool>,
    /// Achievement fetch requests (game id; 0 = resume the background sweep).
    ach_tx: Sender<i64>,
    /// Refreshes one game's achievements from its store (0 = links or sign-ins may have changed).
    store_ach_tx: Sender<i64>,
    /// Games whose achievements are being fetched right now.
    pub ach_busy: Arc<Mutex<HashSet<i64>>>,
    /// Custom games with emulator achievement files: game id -> Steam appid.
    pub local_ach: Arc<std::sync::RwLock<HashMap<i64, u32>>>,
    pub(crate) cfg: Arc<RwLock<Config>>,
    pub(crate) paths: Paths,
    pub(crate) ctx: Context,
    /// DLSS file updates: scans, downloads, what's running.
    pub dlss: crate::dlss_ui::Shared,
    /// Apollo app list sync, and what its last run said.
    pub apollo: Sender<crate::apollo::Kick>,
    pub apollo_status: Arc<Mutex<String>>,
}

/// ReShade's newest version.
#[derive(Clone, Default)]
pub enum Latest {
    #[default]
    Checking,
    Failed,
    Version(String),
}

impl Workers {
    pub fn start(ctx: &Context, paths: Paths, cfg: Arc<RwLock<Config>>) -> Self {
        let (tx, rx) = unbounded();
        let (kick_cover, kc_rx) = unbounded();
        let (kick_meta, km_rx) = unbounded();
        let (ach_tx, ach_rx) = unbounded();
        let (store_ach_tx, store_ach_rx) = unbounded();
        let apollo_status: Arc<Mutex<String>> = Default::default();
        let apollo = crate::apollo::start(paths.clone(), cfg.clone(), apollo_status.clone(), tx.clone(), ctx.clone());
        let w = Workers {
            rx,
            tx,
            kick_cover,
            kick_meta,
            pending_cover: Default::default(),
            pending_meta: Default::default(),
            scanning: Default::default(),
            backing_up: Default::default(),
            store_busy: Default::default(),
            deck_busy: Default::default(),
            importing: Default::default(),
            running: Default::default(),
            sessions: Default::default(),
            steam_running: Default::default(),
            steam_starting: Default::default(),
            hltb_busy: Default::default(),
            sk_update: Default::default(),
            sk_installing: Default::default(),
            reshade_latest: Default::default(),
            reshade_busy: Default::default(),
            dlss: Default::default(),
            ach_tx,
            store_ach_tx,
            ach_busy: Default::default(),
            local_ach: Default::default(),
            apollo,
            apollo_status,
            cfg,
            paths,
            ctx: ctx.clone(),
        };
        let paths = w.paths.clone();
        std::thread::spawn(move || prune_orphan_art(&paths));
        w.spawn_scraper(kc_rx, w.pending_cover.clone(), false);
        w.spawn_scraper(km_rx, w.pending_meta.clone(), true);
        w.spawn_sk_update_check();
        w.spawn_fill_tags();
        w.spawn_achievements(ach_rx);
        w.spawn_store_achievements(store_ach_rx);
        let watch = UnlockWatch {
            paths: w.paths.clone(),
            cfg: w.cfg.clone(),
            running: w.running.clone(),
            local: w.local_ach.clone(),
            ach: w.ach_tx.clone(),
        };
        std::thread::spawn(move || watch.run());
        let watch = SteamUnlockWatch {
            paths: w.paths.clone(),
            cfg: w.cfg.clone(),
            steam: w.steam_running.clone(),
            tx: w.tx.clone(),
            ctx: w.ctx.clone(),
            ach: w.ach_tx.clone(),
        };
        std::thread::spawn(move || watch.run());
        w.spawn_backup_schedule();
        w.spawn_deck_schedule();
        {
            let (cfg, tx, ctx) = (w.cfg.clone(), w.tx.clone(), w.ctx.clone());
            crate::shots::start(w.paths.clone(), w.running.clone(), move || {
                let c = cfg.read().unwrap();
                (!c.no_screenshot_key, !c.no_screenshot_sound)
            }, move |_| {
                let _ = tx.send(Event::ShotTaken);
                ctx.request_repaint();
            });
        }
        crate::phonebox::start(w.paths.clone(), w.cfg.clone(), w.running.clone(), w.steam_running.clone());
        w.index_shots();
        w.read_dlc();
        let (steam, ctx, starting) = (w.steam_running.clone(), w.ctx.clone(), w.steam_starting.clone());
        let scanner = w.scanner();
        // Steam is the source of truth for Steam playtime: when any Steam game closes (started from Gamut or
        // Steam), rescan after 30 s and again after 3 min (the Web API can lag), plus hourly.
        let (mut scan_at, mut last_scan) = (Vec::<Instant>::new(), Instant::now());
        std::thread::spawn(move || loop {
            let named = steam::running_appid().unwrap_or(0);
            let id = shown_app(named);
            let was = steam.load(Ordering::Relaxed);
            if was != 0 && id != was {
                let now = Instant::now();
                scan_at = vec![now + Duration::from_secs(30), now + Duration::from_secs(180)];
            }
            let due = scan_at.first().is_some_and(|t| Instant::now() >= *t);
            if due || last_scan.elapsed() > Duration::from_secs(3600) {
                if due {
                    scan_at.remove(0);
                }
                last_scan = Instant::now();
                scanner.run(true);
            }
            {
                let mut st = starting.lock().unwrap();
                let n = st.len();
                st.retain(|&app, t| app != named && t.elapsed() < Duration::from_secs(90));
                if st.len() != n {
                    ctx.request_repaint();
                }
            }
            if steam.swap(id, Ordering::Relaxed) != id {
                ctx.request_repaint();
            }
            std::thread::sleep(Duration::from_secs(2));
        });
        w
    }

    /// Loops over games needing work; sleeps until kicked when nothing progresses.
    fn spawn_scraper(&self, kick: Receiver<()>, pending: Arc<AtomicUsize>, meta: bool) {
        let (paths, cfg, tx, ctx) = (self.paths.clone(), self.cfg.clone(), self.tx.clone(), self.ctx.clone());
        let kick_cover = self.kick_cover.clone();
        std::thread::spawn(move || {
            let lib = match Library::open(&paths.db) {
                Ok(l) => l,
                Err(e) => return log::error!("scraper db: {e}"),
            };
            // Games that keep failing are skipped until the next app start.
            let mut failures: std::collections::HashMap<i64, u32> = Default::default();
            loop {
                let list = if meta { lib.needing_meta() } else { lib.needing_cover() }.unwrap_or_default();
                pending.store(list.len(), Ordering::Relaxed);
                let mut ok = 0;
                for g in list {
                    if failures.get(&g.id).copied().unwrap_or(0) >= 3 {
                        pending.fetch_sub(1, Ordering::Relaxed);
                        continue;
                    }
                    let c = cfg.read().unwrap().clone();
                    let r = if meta { sync::fetch_meta(&lib, &c, &g) } else { sync::fetch_cover(&lib, &paths, &c, &g) };
                    match r {
                        Ok(_) => {
                            ok += 1;
                            let _ = tx.send(Event::GameUpdated(g.id));
                        }
                        Err(e) if e.to_string().contains("(401)") => {
                            // Bad key: tell the user and stop until settings change.
                            let _ = tx.send(Event::Error(format!("{e:#}")));
                            break;
                        }
                        Err(e) => {
                            *failures.entry(g.id).or_default() += 1;
                            log::warn!("{} {}: {e:#}", if meta { "meta" } else { "cover" }, g.name);
                            // Steam store rate limit: back off.
                            let wait = if e.to_string().contains("429") { 60 } else { 2 };
                            std::thread::sleep(Duration::from_secs(wait));
                        }
                    }
                    pending.fetch_sub(1, Ordering::Relaxed);
                    ctx.request_repaint();
                }
                pending.store(0, Ordering::Relaxed);
                ctx.request_repaint();
                if meta && ok > 0 {
                    let _ = kick_cover.send(());
                }
                if ok == 0 {
                    let _ = kick.recv_timeout(Duration::from_secs(600));
                    while kick.try_recv().is_ok() {}
                }
            }
        });
    }

    /// Downloads and stores a game's cover and banner from these addresses. `before` is the cover state
    /// to restore when the cover fails (the caller marked it done so the cover worker stays away).
    /// Stores a cover file picked in Edit (decoding and resizing it can take a moment).
    pub fn store_cover_file(&self, id: i64, file: std::path::PathBuf) {
        use gamut_core::{images, model::state};
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = (|| {
                images::store_cover(&std::fs::read(&file)?, &paths.cover(id), &paths.thumb(id))?;
                Library::open(&paths.db)?.set_cover_state(id, true, None, state::DONE)
            })();
            let _ = tx.send(match r {
                Ok(()) => Event::GameUpdated(id),
                Err(e) => Event::Error(format!("Couldn't store the cover {}: {e:#}", file.display())),
            });
            ctx.request_repaint();
        });
    }

    pub fn store_art(&self, id: i64, cover: Option<String>, banner: Option<String>, before: i32) {
        use gamut_core::{http, images, model::state};
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let mut stored = (false, false);
            let r = (|| {
                let lib = Library::open(&paths.db)?;
                // Each image on its own: a missing cover doesn't cost the banner.
                let c = cover.as_ref().map(|u| -> anyhow::Result<()> {
                    images::store_cover(&http::get_bytes(u)?, &paths.cover(id), &paths.thumb(id))?;
                    lib.set_cover_state(id, true, None, state::DONE)?;
                    stored.0 = true;
                    Ok(())
                });
                let b = banner.as_ref().map(|u| -> anyhow::Result<()> {
                    images::store_hero(&http::get_bytes(u)?, &paths.hero(id))?;
                    let g = lib.get(id)?.ok_or_else(|| anyhow::anyhow!("the game is gone"))?;
                    lib.set_cover_state(id, g.has_cover, Some(true), g.cover_state)?;
                    stored.1 = true;
                    Ok(())
                });
                let r = match (c, b) {
                    (Some(Err(e)), _) => Err(e.context("cover")),
                    (_, Some(Err(e))) => Err(e.context("banner")),
                    _ => Ok(()),
                };
                if r.is_err() && !stored.0 && before != state::DONE {
                    if let Some(g) = lib.get(id)? {
                        lib.set_cover_state(id, g.has_cover, None, before)?;
                    }
                }
                r
            })();
            if stored.0 || stored.1 {
                let _ = tx.send(Event::ArtSaved(id, stored.1));
            }
            if let Err(e) = r {
                let _ = tx.send(Event::Error(format!("Couldn't store the JAST images: {e:#}")));
            }
            ctx.request_repaint();
        });
    }

    pub fn kick(&self) {
        let _ = self.kick_cover.send(());
        let _ = self.kick_meta.send(());
    }

    /// With working IGDB credentials not used before, requeues custom games with gaps so IGDB fills them.
    pub fn igdb_requeue(&self) {
        let cfg = self.cfg.read().unwrap().clone();
        if !gamut_core::igdb::configured(&cfg) {
            return;
        }
        let (paths, tx, kc, km) = (self.paths.clone(), self.tx.clone(), self.kick_cover.clone(), self.kick_meta.clone());
        std::thread::spawn(move || {
            let r = (|| -> anyhow::Result<usize> {
                let mut lib = Library::open(&paths.db)?;
                let creds = format!("{}\n{}", cfg.igdb_client_id.trim(), cfg.igdb_client_secret.trim());
                if lib.igdb_requeued(&creds)? {
                    return Ok(0);
                }
                gamut_core::igdb::check(&cfg)?;
                lib.igdb_requeue(&creds)
            })();
            match r {
                Ok(0) => {}
                Ok(n) => {
                    log::info!("IGDB connected: {n} games queued");
                    let _ = tx.send(Event::LibraryChanged);
                    let _ = kc.send(());
                    let _ = km.send(());
                }
                Err(e) => log::warn!("igdb requeue: {e:#}"),
            }
        });
    }

    /// Reads a Playnite library (default location when `dir` is None) and reports what an import would do.
    pub fn playnite_preview(&self, dir: Option<std::path::PathBuf>) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = (|| {
                let dir = match dir {
                    Some(d) => d,
                    None => gamut_core::playnite::default_dir()
                        .ok_or_else(|| anyhow::anyhow!("Couldn't find a Playnite library in %APPDATA%\\Playnite. Use \"Choose folder\" for a portable Playnite."))?,
                };
                let items = gamut_core::playnite::load(&dir)?;
                anyhow::Ok((dir, gamut_core::playnite::summarize(&items)))
            })();
            let _ = tx.send(Event::PlaynitePreview(r.map_err(|e| format!("{e:#}"))));
            ctx.request_repaint();
        });
    }

    pub fn playnite_import(&self, dir: std::path::PathBuf) {
        let progress = self.importing.clone();
        if progress.1.swap(1, Ordering::SeqCst) != 0 {
            return;
        }
        progress.0.store(0, Ordering::SeqCst);
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        let (kc, km) = (self.kick_cover.clone(), self.kick_meta.clone());
        std::thread::spawn(move || {
            let r = (|| {
                let items = gamut_core::playnite::load(&dir)?;
                let mut lib = Library::open(&paths.db)?;
                let tick = |done: usize, total: usize| {
                    progress.0.store(done, Ordering::Relaxed);
                    progress.1.store(total.max(1), Ordering::Relaxed);
                    if done % 25 == 0 {
                        ctx.request_repaint();
                    }
                };
                let st = gamut_core::playnite::import(&mut lib, &paths, &items, &tick)?;
                // Game Activity is optional: without it the import still counts.
                let played = gamut_core::playnite::activity(&dir).and_then(|l| lib.import_activity(&l));
                let played = played.map(|(n, _)| format!(" and {n} play sessions")).unwrap_or_default();
                anyhow::Ok(format!(
                    "Imported {} games from Playnite, with {} covers, {} backgrounds{played}.",
                    st.games, st.covers, st.backgrounds
                ))
            })();
            progress.1.store(0, Ordering::SeqCst);
            let _ = tx.send(Event::LibraryChanged);
            let _ = tx.send(Event::PlayniteImported(r.map_err(|e| format!("Playnite import failed: {e:#}"))));
            let _ = kc.send(());
            let _ = km.send(());
            ctx.request_repaint();
        });
    }

    /// Re-reads only game descriptions from Playnite (restores their images).
    pub fn playnite_descriptions(&self, dir: Option<std::path::PathBuf>) {
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        let _ = tx.send(Event::Info("Reading descriptions from Playnite…".into()));
        std::thread::spawn(move || {
            let r = (|| {
                let dir = dir.or_else(gamut_core::playnite::default_dir).ok_or_else(|| anyhow::anyhow!("Playnite folder not found"))?;
                let items = gamut_core::playnite::load(&dir)?;
                let mut lib = Library::open(&paths.db)?;
                gamut_core::playnite::refresh_descriptions(&mut lib, &items)
            })();
            match r {
                Ok((n, kept)) => {
                    let extra = if kept > 0 { format!(" Kept {kept} you edited in Gamut.") } else { String::new() };
                    log::info!("Playnite descriptions: {n} updated, {kept} kept (edited)");
                    let _ = tx.send(Event::LibraryChanged);
                    let _ = tx.send(Event::Info(format!("Updated {n} descriptions from Playnite.{extra}")));
                }
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("Reading Playnite descriptions failed: {e:#}")));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Re-reads links, notes, user score, sorting name, actions, scripts and icons from Playnite.
    pub fn playnite_extras(&self) {
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        let _ = tx.send(Event::Info("Reading links, notes and more from Playnite…".into()));
        std::thread::spawn(move || {
            let r = (|| {
                let dir = gamut_core::playnite::default_dir().ok_or_else(|| anyhow::anyhow!("Playnite folder not found"))?;
                let items = gamut_core::playnite::load(&dir)?;
                let mut lib = Library::open(&paths.db)?;
                gamut_core::playnite::import_extras(&mut lib, &paths, &items)
            })();
            match r {
                Ok(n) => {
                    let _ = tx.send(Event::LibraryChanged);
                    let _ = tx.send(Event::Info(format!("Brought over links, notes and more for {n} games. Values set in Gamut were kept.")));
                }
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("Reading from Playnite failed: {e:#}")));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Imports Playnite Game Activity's play sessions (history only; totals are left alone).
    pub fn playnite_activity(&self) {
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        let _ = tx.send(Event::Info("Reading play history from Playnite…".into()));
        std::thread::spawn(move || {
            let r = (|| {
                let dir = gamut_core::playnite::default_dir().ok_or_else(|| anyhow::anyhow!("Playnite folder not found"))?;
                let list = gamut_core::playnite::activity(&dir)?;
                Library::open(&paths.db)?.import_activity(&list)
            })();
            match r {
                Ok((n, games)) => {
                    log::info!("Game Activity: {n} sessions for {games} games");
                    let _ = tx.send(Event::LibraryChanged);
                    let _ = tx.send(Event::Info(format!("Imported {n} play sessions for {games} games. Playtime totals didn't change.")));
                }
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("Reading play history failed: {e:#}")));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Backs up now on a worker thread, with these settings or the saved ones.
    pub fn backup(&self, s: Option<gamut_core::backup::Settings>) {
        if self.backing_up.swap(true, Ordering::SeqCst) {
            return;
        }
        let s = s.unwrap_or_else(|| self.cfg.read().unwrap().backup.clone());
        let (paths, tx, ctx, busy) = (self.paths.clone(), self.tx.clone(), self.ctx.clone(), self.backing_up.clone());
        std::thread::spawn(move || run_backup(&paths, &s, &tx, &ctx, &busy, "Backup saved"));
    }

    /// Automatic backups: checked a minute after start, then hourly (Gamut may live in the tray for days).
    fn spawn_backup_schedule(&self) {
        let (paths, cfg, tx, ctx, busy) = (self.paths.clone(), self.cfg.clone(), self.tx.clone(), self.ctx.clone(), self.backing_up.clone());
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(60));
            let s = cfg.read().unwrap().backup.clone();
            let due = s.auto && !gamut_core::backup::pending(&paths) && gamut_core::backup::due(&gamut_core::backup::dir(&paths, &s), s.days);
            if due && !busy.swap(true, Ordering::SeqCst) {
                run_backup(&paths, &s, &tx, &ctx, &busy, "Automatic backup saved");
            }
            std::thread::sleep(Duration::from_secs(3600 - 60));
        });
    }

    pub fn store_busy(&self, store: Store) -> bool {
        self.store_busy[store as usize].load(Ordering::Relaxed)
    }

    /// Marks the store busy; None when it already is. The flag clears when the guard drops.
    fn start_store(&self, store: Store) -> Option<Busy> {
        let busy = &self.store_busy[store as usize];
        (!busy.swap(true, Ordering::SeqCst)).then(|| Busy(busy.clone()))
    }

    /// Pulls Steam Deck sessions and links what's certain; the rest comes back for review.
    pub fn deck_sync(&self, quiet: bool) {
        let (cfg, tx, ctx, busy, paths) = (self.cfg.clone(), self.tx.clone(), self.ctx.clone(), self.deck_busy.clone(), self.paths.clone());
        std::thread::spawn(move || deck_pull(&cfg, &tx, &ctx, &busy, &paths, quiet));
    }

    /// Applies the first import the user accepted in the preview; false while a pull runs.
    pub fn deck_import(&self) -> bool {
        let (paths, tx, ctx, busy) = (self.paths.clone(), self.tx.clone(), self.ctx.clone(), self.deck_busy.clone());
        if busy.swap(true, Ordering::SeqCst) {
            return false;
        }
        std::thread::spawn(move || {
            let r = Library::open(&paths.db).and_then(|lib| gamut_core::deck::approve(&lib, &lib.all()?));
            busy.store(false, Ordering::SeqCst);
            let _ = tx.send(Event::DeckImported(r.map_err(|e| format!("{e:#}"))));
            ctx.request_repaint();
        });
        true
    }

    /// Checks an address and pairing code against the Deck.
    pub fn deck_connect(&self, address: String, code: String) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let addr = gamut_core::deck::with_port(&address);
            let r = gamut_core::deck::Client::new(&addr, &code, Duration::from_secs(6)).and_then(|c| c.info());
            let _ = tx.send(Event::DeckConnected(r.map(|i| (addr, code, i)).map_err(|e| format!("{e:#}"))));
            ctx.request_repaint();
        });
    }

    /// Background pulls: a minute after start, then every 10 minutes (the Deck is often asleep).
    fn spawn_deck_schedule(&self) {
        let (cfg, tx, ctx, busy, paths) = (self.cfg.clone(), self.tx.clone(), self.ctx.clone(), self.deck_busy.clone(), self.paths.clone());
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(60));
            deck_pull(&cfg, &tx, &ctx, &busy, &paths, true);
            std::thread::sleep(Duration::from_secs(540));
        });
    }

    /// Reads a store and matches its games, for the review dialog.
    pub fn store_review(&self, store: Store) {
        let Some(busy) = self.start_store(store) else { return };
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = store.scan(&paths.root).and_then(|games| gamut_core::stores::sync::plan(&Library::open(&paths.db)?, store, &games));
            drop(busy);
            // A failed read says why itself.
            if r.is_ok() {
                sign_in_expired(store, &paths.root, &tx, true);
                if let Some(p) = store.account(&paths.root).and_then(|a| a.problem) {
                    let _ = tx.send(Event::Error(format!("{}: {p}", store.name())));
                }
            }
            let _ = tx.send(Event::StoreReview(store, r.map_err(|e| format!("{e:#}"))));
            ctx.request_repaint();
        });
    }

    /// Signs in to a store (Epic or PlayStation) with the code or token the user pasted.
    pub fn paste_login(&self, store: Store, pasted: String) {
        use gamut_core::stores::{epic, playstation};
        let Some(busy) = self.start_store(store) else { return };
        let (root, tx, ctx) = (self.paths.root.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = match store {
                Store::PlayStation => playstation::login(&root, &pasted),
                _ => epic::login(&root, &pasted),
            };
            drop(busy);
            let _ = tx.send(match r {
                Ok(name) => Event::SignedIn(store, name),
                Err(e) => Event::Error(format!("{} sign-in failed: {e:#}", store.name())),
            });
            ctx.request_repaint();
        });
    }

    /// Opens a store's sign-in window (Xbox, EA or Battle.net) and finishes the sign-in; closing the window does nothing.
    pub fn window_login(&self, store: Store) {
        use gamut_core::stores::{battlenet, ea, xbox_account};
        let Some(busy) = self.start_store(store) else { return };
        let (root, tx, ctx) = (self.paths.root.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let finish = |c: String| match store {
                Store::BattleNet => battlenet::save(&root, &c).map(|n| Event::GamesRead(store, n)),
                Store::Ea => ea::login(&root, &c).map(|name| Event::SignedIn(store, name)),
                _ => xbox_account::login(&root, &c).map(|name| Event::SignedIn(store, name)),
            };
            let r = crate::signin::ask(store).and_then(|code| code.map(finish).transpose());
            drop(busy);
            match r {
                Ok(Some(done)) => _ = tx.send(done),
                Ok(None) => {}
                Err(e) => _ = tx.send(Event::Error(format!("{} sign-in failed: {e:#}", store.name()))),
            }
            ctx.request_repaint();
        });
    }

    /// After Install was clicked for a store game: syncs that store every minute (up to 3 hours) until it's installed.
    pub fn watch_install(&self, g: &Game) {
        let Some(store) = g.store.as_deref().and_then(|s| Store::ALL.into_iter().find(|x| x.name() == s)) else { return };
        let (paths, tx, ctx, cfg, id) = (self.paths.clone(), self.tx.clone(), self.ctx.clone(), self.cfg.clone(), g.id);
        std::thread::spawn(move || {
            for _ in 0..180 {
                std::thread::sleep(Duration::from_secs(60));
                let Ok(lib) = Library::open(&paths.db) else { continue };
                let Ok(links) = lib.store_links(store.name()) else { continue };
                let Some(sid) = links.iter().find(|(_, g)| **g == id).map(|(s, _)| s.clone()) else { return };
                if store.installed(&paths.root).iter().any(|g| store.same_id(&g.id, &sid) && g.installed) {
                    drop(lib);
                    sync_store(&paths, store, &tx, false, &cfg);
                    ctx.request_repaint();
                    return;
                }
            }
        });
    }

    pub fn rescan(&self) {
        self.scanner().run(false);
    }

    /// Rebuilds the screenshot index from disk (Gamut's folder and Steam's).
    pub fn index_shots(&self) {
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let games = Library::open(&paths.db).and_then(|l| l.all()).unwrap_or_default();
            let _ = tx.send(Event::Shots(Arc::new(gamut_core::screenshots::index(&games))));
            ctx.request_repaint();
        });
    }

    /// Reads which DLC is owned, from Steam's, GOG Galaxy's and Gamut's own files.
    /// Signs out of a store on a worker: it waits for a token refresh in progress, which can take a while.
    pub fn sign_out(&self, store: Store) {
        use gamut_core::stores::{ea, epic, playstation, xbox_account};
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            match store {
                Store::Epic => epic::logout(&paths.root),
                Store::Ea => ea::logout(&paths.root),
                Store::PlayStation => playstation::logout(&paths.root),
                _ => xbox_account::logout(&paths.root),
            }
            send_dlc(&paths, &tx, &ctx);
        });
    }

    pub fn read_dlc(&self) {
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || send_dlc(&paths, &tx, &ctx));
    }

    fn scanner(&self) -> Scanner {
        Scanner {
            paths: self.paths.clone(),
            cfg: self.cfg.clone(),
            tx: self.tx.clone(),
            ctx: self.ctx.clone(),
            scanning: self.scanning.clone(),
            kicks: (self.kick_cover.clone(), self.kick_meta.clone(), self.ach_tx.clone()),
        }
    }
}

/// What a Steam library scan needs; cheap to clone into other threads.
#[derive(Clone)]
struct Scanner {
    paths: Paths,
    cfg: Arc<RwLock<Config>>,
    tx: Sender<Event>,
    ctx: Context,
    scanning: Arc<AtomicBool>,
    kicks: (Sender<()>, Sender<()>, Sender<i64>),
}

impl Scanner {
    /// Rescans in the background unless a scan is already running. `quiet` (automatic scans) logs
    /// problems instead of showing them, so being offline doesn't toast every hour.
    fn run(&self, quiet: bool) {
        if self.scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        let Scanner { paths, cfg, tx, ctx, scanning, kicks: (kc, km, ach) } = self.clone();
        std::thread::spawn(move || {
            let c = cfg.read().unwrap().clone();
            let r = steam::scan(&c).and_then(|(entries, warn)| {
                let mut lib = Library::open(&paths.db)?;
                let before = lib.steam_games()?.len();
                lib.sync_steam_running(&entries, steam::running_appid())?;
                let total = lib.steam_games()?.len();
                // Publishers update their art: follow it unless the user replaced Gamut's copy.
                if let Some(root) = steam::steam_path() {
                    match gamut_core::steam_art::refresh(&lib, &paths, &root.join(r"appcache\librarycache"), &|u| gamut_core::http::get_bytes_opt(u).ok().flatten()) {
                        Ok(v) if !v.is_empty() => {
                            let _ = tx.send(Event::SteamArt(v));
                        }
                        Ok(_) => {}
                        Err(e) => log::warn!("Steam art check: {e:#}"),
                    }
                }
                // Steam is the master list for its games' collections.
                let mut colls = None;
                if let Some(root) = steam::steam_path().filter(|_| !c.no_steam_collections) {
                    match gamut_core::steam_collections::sync(&mut lib, &root, &steam::steam_id(&c), &c.steam_collections_ignored) {
                        Ok(s) => colls = Some(s),
                        Err(e) => log::warn!("Steam collections: {e:#}"),
                    }
                }
                Ok((warn, total, total.saturating_sub(before), colls))
            });
            match r {
                Ok((warn, total, new, colls)) => {
                    let _ = tx.send(Event::LibraryChanged);
                    let changed = colls.as_ref().map_or(0, |s| s.changed + s.beaten + s.hidden);
                    // Automatic scans only speak up when something changed.
                    if !quiet || new > 0 || changed > 0 {
                        let mut m = format!("Steam scan done: {total} games");
                        if new > 0 {
                            m += &format!(", {new} new");
                        }
                        if let Some(s) = colls {
                            m += &format!(". {} collections synced from Steam", s.synced);
                            if s.changed > 0 {
                                m += &format!(" ({} updated)", s.changed);
                            }
                            if s.beaten > 0 {
                                m += &format!(". {} games from Steam's Finished marked Beaten", s.beaten);
                            }
                            if s.hidden > 0 {
                                m += &format!(". {} games hidden, as in Steam", s.hidden);
                            }
                        }
                        let _ = tx.send(Event::Info(format!("{m}.")));
                    }
                    match warn {
                        Some(w) if quiet => log::warn!("Steam library import: {w}"),
                        Some(w) => {
                            let _ = tx.send(Event::Info(format!("Steam library import: {w}")));
                        }
                        None => {}
                    }
                }
                Err(e) if quiet => log::warn!("Steam scan failed: {e:#}"),
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("Steam scan failed: {e:#}")));
                }
            }
            for s in c.stores.iter().filter_map(|k| Store::from_key(k)) {
                sync_store(&paths, s, &tx, quiet, &cfg);
            }
            // Once per run, after Steam and the stores, so games they know aren't added again.
            static FOLDERS_DONE: AtomicBool = AtomicBool::new(false);
            if !c.no_auto_scan && !FOLDERS_DONE.swap(true, Ordering::SeqCst) {
                scan_folders(&paths, &c, &tx);
            }
            scanning.store(false, Ordering::SeqCst);
            send_dlc(&paths, &tx, &ctx);
            sizes(&paths, &tx, &ctx);
            let _ = kc.send(());
            let _ = km.send(());
            let _ = ach.send(0);
            ctx.request_repaint();
        });
    }
}

/// Fills in sizes of installed games that have none (Steam's come from its manifests), one at a time.
fn sizes(paths: &Paths, tx: &Sender<Event>, ctx: &Context) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let (paths, tx, ctx) = (paths.clone(), tx.clone(), ctx.clone());
    std::thread::spawn(move || {
        let r = (|| -> anyhow::Result<usize> {
            let lib = Library::open(&paths.db)?;
            let ids = lib.without_size()?;
            if ids.is_empty() {
                return Ok(0);
            }
            let games = lib.all()?;
            let shared = gamut_core::shared_folders(&games);
            let mut n = 0;
            for g in games.iter().filter(|g| ids.contains(&g.id)) {
                if let Some(b) = gamut_core::game_size(g, &shared).filter(|b| *b > 0) {
                    lib.set_install_size(g.id, Some(b))?;
                    n += 1;
                }
            }
            Ok(n)
        })();
        match r {
            Ok(0) => {}
            Ok(n) => {
                log::info!("sizes: {n} games measured");
                let _ = tx.send(Event::LibraryChanged);
                ctx.request_repaint();
            }
            Err(e) => log::warn!("sizes: {e:#}"),
        }
        BUSY.store(false, Ordering::SeqCst);
    });
}

impl Workers {
    /// Queues an achievement refresh for one game (0 = resume the background sweep).
    pub fn achievements(&self, id: i64) {
        let _ = self.ach_tx.send(id);
    }

    /// Fetches requested games first; when idle, works through played games never fetched or played since.
    fn spawn_achievements(&self, rx: Receiver<i64>) {
        use crossbeam_channel::RecvTimeoutError;
        let (paths, cfg, tx, ctx, busy, local) =
            (self.paths.clone(), self.cfg.clone(), self.tx.clone(), self.ctx.clone(), self.ach_busy.clone(), self.local_ach.clone());
        let store_tx = self.store_ach_tx.clone();
        std::thread::spawn(move || {
            let Ok(mut lib) = Library::open(&paths.db) else { return };
            // Which custom games have emulator achievement files; redone when the sweep resumes after a scan.
            let find_local = |lib: &Library| {
                let names = gamut_core::local_ach::names(&paths.root.join("local-ach.json"), &gamut_core::local_ach::appids());
                let m: HashMap<i64, u32> = lib
                    .all()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|g| Some((g.id, gamut_core::local_ach::appid_for(g, &names)?)))
                    .collect();
                log::info!("local achievements: {} games", m.len());
                *local.write().unwrap() = m;
                ctx.request_repaint();
            };
            find_local(&lib);
            // Let the startup scan and art go first.
            let mut sweep_at = Instant::now() + Duration::from_secs(30);
            const LATER: Duration = Duration::from_secs(30 * 60);
            let mut denied = 0;
            loop {
                let req = rx.recv_timeout(sweep_at.saturating_duration_since(Instant::now()));
                let c = cfg.read().unwrap().clone();
                let (key, sid) = (c.steam_api_key.trim().to_string(), steam::steam_id(&c));
                let ra = (c.ra_user.trim().to_string(), c.ra_api_key.trim().to_string());
                let (steam_ok, ra_ok) = (!key.is_empty() && !sid.is_empty(), !ra.0.is_empty() && !ra.1.is_empty());
                let (id, asked) = match req {
                    Ok(0) => {
                        find_local(&lib);
                        let _ = store_tx.send(0);
                        sweep_at = sweep_at.min(Instant::now() + Duration::from_secs(5));
                        continue;
                    }
                    Ok(id) => (id, true),
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => match local_due(&lib, &local.read().unwrap()).map(Ok).unwrap_or_else(|| lib.achievements_due(steam_ok, ra_ok)) {
                        Ok(Some(g)) => (g.id, false),
                        _ => {
                            sweep_at = Instant::now() + LATER;
                            continue;
                        }
                    },
                };
                let Ok(Some(g)) = lib.get(id) else { continue };
                let local_app = local.read().unwrap().get(&id).copied();
                if let Some(app) = local_app {
                    busy.lock().unwrap().insert(id);
                    ctx.request_repaint();
                    let r = gamut_core::local_ach::fetch(&key, app).and_then(|f| lib.save_achievements(id, &f));
                    busy.lock().unwrap().remove(&id);
                    if let Err(e) = r {
                        log::warn!("Local achievements for {} failed: {e:#}", g.name);
                        let _ = lib.save_achievement_error(id, &format!("{e:#}"));
                    }
                    let _ = tx.send(Event::Achievements(id));
                    ctx.request_repaint();
                    continue;
                }
                if lib.store_achievement_games(Some(id)).is_ok_and(|v| !v.is_empty()) {
                    let _ = store_tx.send(id);
                    continue;
                }
                let steam_app = g.steam_appid().filter(|_| g.source == gamut_core::Source::Steam);
                if g.source == gamut_core::Source::Steam && steam_app.is_none() {
                    // Recorded so the sweep doesn't pick it again right away.
                    let _ = lib.save_achievement_error(id, "no Steam app id");
                    continue;
                }
                if !(steam_app.is_some() && steam_ok || g.source == gamut_core::Source::Custom && ra_ok) {
                    continue;
                }
                busy.lock().unwrap().insert(id);
                ctx.request_repaint();
                let r = match steam_app {
                    Some(app) => fetch_steam_achievements(&mut lib, id, app, &key, &sid),
                    None => fetch_retro_achievements(&mut lib, &g, asked, &ra.0, &ra.1, &paths.root.join("ra"), &tx),
                };
                busy.lock().unwrap().remove(&id);
                match r {
                    Ok(()) => denied = 0,
                    Err(e) if e.to_string() == achievements::PRIVATE => {
                        let _ = lib.save_achievement_error(id, achievements::PRIVATE);
                        // Steam says this for unowned games too; only a run of them means a private profile.
                        denied += 1;
                        if denied >= 8 {
                            log::warn!("Steam refuses achievements; profile game details are probably private");
                            sweep_at = Instant::now() + Duration::from_secs(86400 * 365);
                        }
                    }
                    Err(e) => {
                        log::warn!("Achievements for {} failed: {e:#}", g.name);
                        // Saved either way so one failing game can't hold up the sweep; opening it retries.
                        let _ = lib.save_achievement_error(id, &format!("{e:#}"));
                        if !asked {
                            sweep_at = Instant::now() + Duration::from_secs(600);
                        }
                    }
                }
                let _ = tx.send(Event::Achievements(id));
                ctx.request_repaint();
            }
        });
    }

    /// Store achievements: asked games first, then (at start and every 6 h) the games whose unlocks changed in their store.
    /// Its own thread, so a store that fails never holds up Steam or RetroAchievements.
    fn spawn_store_achievements(&self, rx: Receiver<i64>) {
        use crossbeam_channel::RecvTimeoutError;
        use gamut_core::stores::achievements::{access, trouble, Access, Trouble};
        let (root, db, tx, ctx) = (self.paths.root.clone(), self.paths.db.clone(), self.tx.clone(), self.ctx.clone());
        let (busy, local) = (self.ach_busy.clone(), self.local_ach.clone());
        std::thread::spawn(move || {
            let Ok(mut lib) = Library::open(&db) else { return };
            const RETRY: Duration = Duration::from_secs(30 * 60);
            let ready = |s: Store| access(s, &root) == Access::Ready;
            let games = |lib: &Library| {
                let mut v = lib.store_achievement_games(None).unwrap_or_default();
                let local = local.read().unwrap();
                v.retain(|g| !local.contains_key(&g.game) && ready(g.store));
                v
            };
            let links = |lib: &Library| games(lib).into_iter().map(|g| (g.game, g.store_ids)).collect::<Vec<_>>();
            let mut readers = StoreReaders::default();
            let mut queue = std::collections::VecDeque::new();
            let mut seen = Vec::new();
            // Games that failed go last, so they can't keep others from being read.
            let mut bad = HashSet::new();
            let mut failed = [0; Store::ALL.len()];
            let mut pass_at = Instant::now() + Duration::from_secs(45);
            loop {
                let wait = if queue.is_empty() { pass_at.saturating_duration_since(Instant::now()) } else { Duration::ZERO };
                let (id, queued) = match rx.recv_timeout(wait) {
                    Ok(0) => {
                        if queue.is_empty() && links(&lib) != seen {
                            pass_at = pass_at.min(Instant::now() + Duration::from_secs(10));
                        }
                        continue;
                    }
                    Ok(id) => (id, None),
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => match queue.pop_front() {
                        Some((id, ids, stamps)) => (id, Some((ids, stamps))),
                        None => {
                            pass_at = Instant::now() + Duration::from_secs(6 * 3600);
                            seen = links(&lib);
                            failed = Default::default();
                            let all = games(&lib);
                            for store in Store::ALL {
                                let mine: Vec<_> = all.iter().filter(|g| g.store == store).collect();
                                if mine.is_empty() {
                                    continue;
                                }
                                let ids: Vec<String> = mine.iter().flat_map(|g| g.store_ids.clone()).collect();
                                match readers.get(store, &root, Duration::ZERO).and_then(|r| r.stamps(&ids)) {
                                    Ok(stamps) => {
                                        let (mut found, before) = (0, queue.len());
                                        for g in &mine {
                                            let own = own_stamps(g, &stamps);
                                            found += usize::from(!own.is_empty());
                                            if !own.is_empty() && g.stamp.as_ref() != Some(&full_stamp(g, &own)) {
                                                queue.push_back((g.game, g.store_ids.clone(), own));
                                            }
                                        }
                                        let n = queue.len() - before;
                                        log::info!("{} achievements: {} games, {found} known to the store, {n} to read", store.name(), mine.len());
                                    }
                                    Err(e) => {
                                        log::warn!("{} achievements not checked: {e:#}", store.name());
                                        readers.forget(store);
                                        sign_in_expired(store, &root, &tx, false);
                                        if trouble(&e) == Trouble::Offline {
                                            pass_at = pass_at.min(Instant::now() + RETRY);
                                        }
                                    }
                                }
                            }
                            queue.make_contiguous().sort_by_key(|q| bad.contains(&q.0));
                            bad.clear();
                            continue;
                        }
                    },
                };
                // The links or sign-ins may have changed since it was asked for or queued.
                let Some(g) = lib.store_achievement_games(Some(id)).ok().and_then(|mut v| v.pop()) else { continue };
                if queued.as_ref().is_some_and(|(ids, _)| *ids != g.store_ids) {
                    continue;
                }
                let asked = queued.is_none();
                if ready(g.store) {
                    busy.lock().unwrap().insert(id);
                    ctx.request_repaint();
                    let r = fetch_store_achievements(&mut lib, &g, queued.map(|q| q.1), &mut readers, &root);
                    busy.lock().unwrap().remove(&id);
                    let n = &mut failed[g.store as usize];
                    match r {
                        Ok(()) => *n = 0,
                        Err(e) => {
                            log::warn!("{} achievements of game {id} failed: {e:#}", g.store.name());
                            let t = trouble(&e);
                            *n = if t == Trouble::Maybe { *n + 1 } else { 0 };
                            // No session left means it couldn't be opened.
                            let stop = !readers.has(g.store) || matches!(t, Trouble::Offline | Trouble::Store) || *n >= 5;
                            if stop {
                                readers.forget(g.store);
                                sign_in_expired(g.store, &root, &tx, false);
                            }
                            // Only for the page that asked: the next pass tries the others again.
                            if asked && ready(g.store) {
                                let _ = lib.save_achievement_error(id, &format!("{e:#}"));
                            } else if !asked {
                                bad.insert(id);
                                if stop {
                                    log::warn!("{} achievements stopped until the next check", g.store.name());
                                    let theirs: HashSet<i64> = lib
                                        .store_achievement_games(None)
                                        .unwrap_or_default()
                                        .into_iter()
                                        .filter(|x| x.store == g.store)
                                        .map(|x| x.game)
                                        .collect();
                                    queue.retain(|q| !theirs.contains(&q.0));
                                    if t == Trouble::Offline {
                                        pass_at = pass_at.min(Instant::now() + RETRY);
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = tx.send(Event::Achievements(id));
                ctx.request_repaint();
            }
        });
    }

    /// Starts a game on a worker thread: HDR, ReShade and Special K first, then the game.
    pub fn play(&self, g: Game) -> anyhow::Result<()> {
        self.play_as(g, None)
    }

    /// Plays a game through one of its extra actions.
    pub fn play_action(&self, g: Game, a: &gamut_core::model::PlayAction) -> anyhow::Result<()> {
        self.play_as(g.with_action(a), Some(g))
    }

    /// `own`: the game itself when `g` is one of its actions.
    fn play_as(&self, g: Game, own: Option<Game>) -> anyhow::Result<()> {
        let (sk, rs, before_all, after_all, saves) = {
            let c = self.cfg.read().unwrap();
            (c.specialk.clone(), c.reshade.clone(), c.script_before_all.clone(), c.script_after_all.clone(), c.saves.clone())
        };
        // Save folder backups around the game (not for Install clicks).
        let save_dir = g.save_dir.as_deref().map(std::path::PathBuf::from).filter(|_| saves.enabled && g.installed);
        // Install clicks don't run scripts.
        let (before_all, after_all) = if g.installed { (before_all, after_all) } else { Default::default() };
        // Its store's launcher, when starting the game may open it and it isn't open yet.
        let store = gamut_core::health::store(&g).to_string();
        let close = self.cfg.read().unwrap().close_launchers && gamut_core::launchers::has_launcher(&store);
        if g.installed {
            if let (gamut_core::Source::Steam, Some(app)) = (g.source, g.steam_appid()) {
                self.steam_starting.lock().unwrap().insert(app, Instant::now());
            }
        }
        let t = Tracker {
            paths: self.paths.clone(),
            tx: self.tx.clone(),
            ctx: self.ctx.clone(),
            running: self.running.clone(),
            sessions: self.sessions.clone(),
            ach: self.ach_tx.clone(),
        };
        let cache = self.reshade_cache();
        let (dlss, dlss_cache, dlss_state) = (self.cfg.read().unwrap().dlss.clone(), self.dlss_cache(), self.dlss.clone());
        // Counts as running while it starts, so a second click doesn't launch twice.
        t.running.lock().unwrap().insert(g.id);
        std::thread::spawn(move || {
            // Whether its launcher is open already: reading every process is too slow for the UI thread.
            let launcher = (close && gamut_core::launchers::pids(&store, &gamut_core::procs::all()).is_empty()).then_some(store);
            let hdr = if g.auto_hdr && g.installed {
                gamut_core::hdr::Guard::acquire()
                    .map_err(|e| {
                        let _ = t.tx.send(Event::Error(format!("Couldn't turn HDR on: {e:#}")));
                    })
                    .ok()
            } else {
                None
            };
            let display = match g.display_mode().filter(|_| g.installed) {
                Some(m) => gamut_core::display::Guard::apply(&m)
                    .map_err(|e| {
                        let _ = t.tx.send(Event::Error(format!("Couldn't change the display mode: {e:#}")));
                    })
                    .ok()
                    .flatten(),
                None => None,
            };
            // Checked here, not on the UI thread: the folder may be on a sleeping drive.
            let save_dir = save_dir.filter(|d| d.is_dir());
            if let Some(d) = &save_dir {
                save_backup(&t.paths, &g, d, "before", &saves, &t.tx);
            }
            if let Err(e) = gamut_core::scripts::before(&g, &before_all, Duration::from_secs(120)) {
                let _ = t.tx.send(Event::Error(format!("{e:#}")));
            }
            crate::dlss_ui::before_launch(&g, &dlss, &dlss_cache, &dlss_state, &t.tx);
            with_reshade(own.as_ref().map_or(&g, |o| gamut_core::reshade::target(o, &g)), &rs, &cache, &t.tx);
            let guard = with_specialk(&g, &sk, &t.tx);
            match launch::launch_with(&g, &specialk::game_env(&sk, &g)) {
                Ok(l) => {
                    let _ = t.tx.send(Event::Launched(g.id));
                    match Library::open(&t.paths.db).and_then(|lib| lib.count_launch(g.id)) {
                        Ok(()) => {
                            let _ = t.tx.send(Event::GameUpdated(g.id));
                        }
                        Err(e) => log::warn!("couldn't count the launch of {}: {e:#}", g.name),
                    }
                    t.track(&g, l, guard, (hdr, display, gamut_core::scripts::After::new(&g, &after_all).then(after_backup(&t.paths, &g, save_dir.clone(), &saves, &t.tx))), launcher)
                }
                Err(e) => {
                    t.running.lock().unwrap().remove(&g.id);
                    let _ = t.tx.send(Event::Error(format!("Couldn't start {}: {e:#}", g.name)));
                }
            }
            t.ctx.request_repaint();
        });
        Ok(())
    }

    /// Looks for a game's other discs before it starts. `others`: games whose own disc isn't offered.
    pub fn find_discs(&self, g: Game, others: Vec<Game>) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let discs = gamut_core::roms::discs(&g, &others);
            let _ = tx.send(Event::Discs(Box::new(g), discs));
            ctx.request_repaint();
        });
    }

    /// Looks up the save folder on PCGamingWiki, keeps it and opens it.
    /// Starts a program from the Tools menu; failures show as a toast.
    pub fn start_tool(&self, t: gamut_core::config::Tool) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            if let Err(e) = crate::tools::start(&t) {
                let _ = tx.send(Event::Error(format!("{e:#}")));
                ctx.request_repaint();
            }
        });
    }

    pub fn find_saves(&self, g: Game) {
        let (paths, tx, ctx) = (self.paths.clone(), self.tx.clone(), self.ctx.clone());
        let _ = tx.send(Event::Info(format!("Looking up where {} keeps its saves…", g.name)));
        std::thread::spawn(move || {
            match gamut_core::pcgw::find_save_dir(&g) {
                Ok(Some(d)) => {
                    let r = Library::open(&paths.db).and_then(|lib| lib.set_save_dir(g.id, &d.display().to_string()));
                    if let Err(e) = r {
                        log::warn!("saving the save folder of {} failed: {e:#}", g.name);
                    }
                    let _ = open::that_detached(&d);
                    let _ = tx.send(Event::GameUpdated(g.id));
                }
                Ok(None) => {
                    let _ = tx.send(Event::Error(format!(
                        "PCGamingWiki lists save locations for {}, but none exist on this PC. Set it in Edit → Launch.",
                        g.name
                    )));
                }
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("Couldn't find {}'s saves on PCGamingWiki ({e:#}). Set it in Edit → Launch.", g.name)));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Fetches HowLongToBeat times for a game into the cache (one request per game at a time).
    pub fn hltb(&self, id: i64, name: String) {
        if !self.hltb_busy.lock().unwrap().insert(id) {
            return;
        }
        let (paths, tx, ctx, busy) = (self.paths.clone(), self.tx.clone(), self.ctx.clone(), self.hltb_busy.clone());
        std::thread::spawn(move || {
            let r = gamut_core::hltb::lookup(&name).and_then(|t| Library::open(&paths.db)?.set_hltb(id, &t));
            match r {
                Ok(()) => {
                    let _ = tx.send(Event::GameUpdated(id));
                }
                Err(e) => log::warn!("HowLongToBeat lookup for {name} failed: {e:#}"),
            }
            busy.lock().unwrap().remove(&id);
            ctx.request_repaint();
        });
    }

    /// Looks up HowLongToBeat times for every game that never had them, slowly, in the background.
    /// Stops for this run after 3 failures in a row or when the site refuses us; resumes next start.
    pub fn hltb_bulk(&self) {
        let (paths, busy, running, steam) = (self.paths.clone(), self.hltb_busy.clone(), self.running.clone(), self.steam_running.clone());
        std::thread::spawn(move || {
            // Let startup's own work go first.
            std::thread::sleep(Duration::from_secs(60));
            let Ok(lib) = Library::open(&paths.db) else { return };
            let todo = lib.without_hltb().unwrap_or_default();
            if todo.is_empty() {
                return;
            }
            log::info!("HowLongToBeat: looking up {} games", todo.len());
            let (mut done, mut fails) = (0, 0);
            for (id, name) in todo {
                // Not while a game runs: its network and disk come first.
                while !running.lock().unwrap().is_empty() || steam.load(Ordering::Relaxed) != 0 {
                    std::thread::sleep(Duration::from_secs(30));
                }
                // The game page may be looking it up right now.
                if !busy.lock().unwrap().insert(id) {
                    continue;
                }
                let r = gamut_core::hltb::lookup(&name).and_then(|t| lib.set_hltb(id, &t));
                busy.lock().unwrap().remove(&id);
                match r {
                    Ok(()) => (done, fails) = (done + 1, 0),
                    Err(e) => {
                        fails += 1;
                        log::warn!("HowLongToBeat lookup for {name} failed: {e:#}");
                        if gamut_core::hltb::is_blocked(&e) || fails >= 3 {
                            log::warn!("HowLongToBeat: stopping after {done} games; the rest next time");
                            return;
                        }
                    }
                }
            }
            log::info!("HowLongToBeat: looked up {done} games");
        });
    }

    /// Where the downloaded ReShade and shader packages live.
    pub fn reshade_cache(&self) -> std::path::PathBuf {
        self.paths.root.join("reshade")
    }

    /// ReShade's newest version, as far as known. Looked up again after an hour, or a minute if that failed.
    pub fn reshade_latest(&self) -> Latest {
        let mut slot = self.reshade_latest.lock().unwrap();
        let wait = if matches!(slot.1, Latest::Failed) { 60 } else { 3600 };
        if slot.0.is_none_or(|t| t.elapsed() > Duration::from_secs(wait)) {
            slot.0 = Some(Instant::now());
            let (shared, ctx) = (self.reshade_latest.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let found = gamut_core::reshade::latest().map(Latest::Version).unwrap_or_else(|e| {
                    log::warn!("ReShade update check failed: {e:#}");
                    Latest::Failed
                });
                shared.lock().unwrap().1 = found;
                ctx.request_repaint();
            });
        }
        slot.1.clone()
    }

    /// Downloads (or with `force`, re-downloads) ReShade and its shaders.
    pub fn reshade_download(&self, force: bool) {
        if self.reshade_busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let (cache, tx, ctx) = (self.reshade_cache(), self.tx.clone(), self.ctx.clone());
        let (latest, busy) = (self.reshade_latest.clone(), Busy(self.reshade_busy.clone()));
        let _ = tx.send(Event::Info("Downloading ReShade…".into()));
        std::thread::spawn(move || {
            match gamut_core::reshade::download(&cache, force) {
                Ok(v) => {
                    *latest.lock().unwrap() = (Some(Instant::now()), Latest::Version(v.clone()));
                    let _ = tx.send(Event::Info(format!("ReShade {v} is ready (Standard effects + SweetFX).")));
                }
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("ReShade download failed: {e:#}")));
                }
            }
            drop(busy);
            ctx.request_repaint();
        });
    }
}

impl Workers {
    /// Gives games without tags some, a minute after start (once per game; see `sync::fill_tags`).
    fn spawn_fill_tags(&self) {
        let (paths, cfg, tx) = (self.paths.clone(), self.cfg.clone(), self.tx.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(60));
            let r = Library::open(&paths.db).and_then(|lib| {
                let games = lib.all()?;
                let c = cfg.read().unwrap().clone();
                gamut_core::sync::fill_tags(&lib, &c, &games, &|| false)
            });
            match r {
                Ok(0) => {}
                Ok(n) => {
                    log::info!("tags filled for {n} games");
                    let _ = tx.send(Event::LibraryChanged);
                    let _ = tx.send(Event::Info(format!("Added tags to {n} games that had none (Steam's player tags, IGDB's themes and modes).")));
                }
                Err(e) => log::warn!("filling tags: {e:#}"),
            }
        });
    }

    /// Checks SK's update feed at start, every 6 hours (30 minutes after a failure), and when the channel changes.
    fn spawn_sk_update_check(&self) {
        use specialk::update::Status;
        let (cfg, tx, ctx, slot) = (self.cfg.clone(), self.tx.clone(), self.ctx.clone(), self.sk_update.clone());
        std::thread::spawn(move || {
            let mut last: Option<(Instant, String)> = None;
            let mut told = String::new();
            let mut wait = Duration::ZERO;
            loop {
                let sk = cfg.read().unwrap().specialk.clone();
                let due = last.as_ref().is_none_or(|(t, ch)| *ch != sk.channel || t.elapsed() > wait);
                if let (true, true, Some(dir)) = (sk.check_updates, due, specialk::install_dir(&sk.path)) {
                    let same = last.as_ref().is_some_and(|(_, ch)| *ch == sk.channel);
                    last = Some((Instant::now(), sk.channel.clone()));
                    wait = Duration::from_secs(6 * 3600);
                    match specialk::update::check(&dir, &sk.channel) {
                        Ok(u) => {
                            if let Status::Available(u) = &u {
                                if told != u.latest {
                                    told = u.latest.clone();
                                    log::info!("Special K update available: {} -> {}", u.current, u.latest);
                                    let _ = tx.send(Event::Info(format!(
                                        "Special K {} is available (you have {}). Install it from Settings → Special K.",
                                        u.latest, u.current
                                    )));
                                }
                            }
                            *slot.lock().unwrap() = u;
                            ctx.request_repaint();
                        }
                        Err(e) => {
                            log::warn!("Special K update check failed: {e:#}");
                            wait = Duration::from_secs(1800);
                            // An update it already found for this channel can still be installed.
                            let mut s = slot.lock().unwrap();
                            if !same || !matches!(*s, Status::Available(_)) {
                                *s = Status::Failed;
                            }
                            ctx.request_repaint();
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(300));
            }
        });
    }

    /// Downloads, verifies and runs the Special K installer.
    pub fn install_sk_update(&self) {
        use specialk::update::Status;
        let Status::Available(u) = self.sk_update.lock().unwrap().clone() else { return };
        let sk = self.cfg.read().unwrap().specialk.clone();
        let Some(dir) = specialk::install_dir(&sk.path) else { return };
        if self.sk_installing.swap(true, Ordering::SeqCst) {
            return;
        }
        let (tx, ctx, slot, busy) = (self.tx.clone(), self.ctx.clone(), self.sk_update.clone(), Busy(self.sk_installing.clone()));
        std::thread::spawn(move || {
            match specialk::update::install(&dir, &u) {
                Ok(()) => {
                    let now = specialk::update::installed_version(&dir).unwrap_or_default();
                    log::info!("Special K updated to {now}");
                    let done = !specialk::update::newer(&u.latest, &now);
                    *slot.lock().unwrap() = if done { Status::Latest { current: now.clone(), channel: sk.channel } } else { Status::Unknown };
                    let _ = tx.send(Event::Info(format!("Special K updated ({now}).")));
                }
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("Special K update failed: {e:#}")));
                }
            }
            drop(busy);
            ctx.request_repaint();
        });
    }
}

/// Tracked launches by game id.
type Sessions = Arc<Mutex<HashMap<i64, Arc<launch::Session>>>>;

/// What a launch needs to record playtime when the game exits.
struct Tracker {
    paths: Paths,
    tx: Sender<Event>,
    ctx: Context,
    running: Arc<Mutex<HashSet<i64>>>,
    sessions: Sessions,
    ach: Sender<i64>,
}


/// Watches every Steam emulator unlock file, however its game was started, and pops up new unlocks.
struct UnlockWatch {
    paths: Paths,
    cfg: Arc<RwLock<Config>>,
    running: Arc<Mutex<HashSet<i64>>>,
    local: Arc<std::sync::RwLock<HashMap<i64, u32>>>,
    ach: Sender<i64>,
}

impl UnlockWatch {
    fn run(self) {
        use gamut_core::local_ach;
        let read = |app| -> HashMap<String, i64> { local_ach::unlocks(app).unwrap_or_default().into_iter().map(|(k, t)| (k.to_lowercase(), t)).collect() };
        // File time and every key seen per appid. Keys are only added: a file read while it's written can look empty.
        let mut seen: HashMap<u32, (Option<std::time::SystemTime>, HashSet<String>)> =
            local_ach::appids().into_iter().map(|app| (app, (local_ach::modified(app), read(app).into_keys().collect()))).collect();
        for tick in 1u32.. {
            std::thread::sleep(Duration::from_secs(2));
            // A game's first unlock creates its file.
            if tick % 5 == 0 {
                for app in local_ach::appids() {
                    seen.entry(app).or_default();
                }
            }
            for (&app, (stamp, keys)) in &mut seen {
                let now = local_ach::modified(app);
                if now == *stamp {
                    continue;
                }
                *stamp = now;
                let all = read(app);
                let new = local_ach::fresh(keys, &all, gamut_core::now());
                let changed = all.keys().any(|k| !keys.contains(k));
                keys.extend(all.keys().cloned());
                if changed {
                    self.unlocked(app, &new, &all);
                }
            }
        }
    }

    fn unlocked(&self, app: u32, new: &[String], all: &HashMap<String, i64>) {
        use gamut_core::local_ach;
        let Ok(lib) = Library::open(&self.paths.db) else { return };
        let linked = || self.local.read().unwrap().iter().filter(|(_, a)| **a == app).map(|(id, _)| *id).collect::<Vec<_>>();
        let names = local_ach::names(&self.paths.root.join("local-ach.json"), &[app]);
        let mut ids = linked();
        if ids.is_empty() {
            // Its file is new: find its game now.
            let found: Vec<i64> = lib.all().unwrap_or_default().iter().filter(|g| local_ach::appid_for(g, &names).is_some()).map(|g| g.id).collect();
            self.local.write().unwrap().extend(found.iter().map(|id| (*id, app)));
            ids = linked();
        }
        let (popup, sound, key) = {
            let c = self.cfg.read().unwrap();
            (!c.no_ach_popup, !c.no_ach_sound, c.steam_api_key.trim().to_string())
        };
        if popup && !new.is_empty() {
            let has_all = |l: &[achievements::Achievement]| new.iter().all(|k| l.iter().any(|a| a.key.to_lowercase() == *k));
            let cached = ids.iter().filter_map(|id| lib.achievements(*id).ok()).find(|l| has_all(l));
            let list = cached.unwrap_or_else(|| match local_ach::fetch(&key, app) {
                Ok(achievements::Fetched::List { items, .. }) => items,
                Ok(_) => Vec::new(),
                Err(e) => {
                    log::warn!("achievement names for app {app}: {e:#}");
                    Vec::new()
                }
            });
            // Copies of a game share the file: name the one that's running.
            let running = self.running.lock().unwrap().clone();
            let id = ids.iter().find(|i| running.contains(i)).or(ids.first());
            let game = id.and_then(|i| lib.get(*i).ok()?).map(|g| g.name).or_else(|| names.get(&app).cloned()).unwrap_or_default();
            let all_done = list.iter().filter(|a| all.contains_key(&a.key.to_lowercase())).count();
            for (i, k) in new.iter().enumerate() {
                let a = list.iter().find(|a| a.key.to_lowercase() == *k);
                let icon = a
                    .filter(|a| !a.icon.is_empty())
                    .and_then(|a| gamut_core::http::get_image(&a.icon).ok())
                    .and_then(|b| gamut_core::images::decode_bytes(&b, 256).ok())
                    .map(|i| (i.pixels, i.width, i.height));
                let title = a.map_or(k.clone(), |a| a.name.clone());
                log::info!("achievement unlocked in {game}: {title}");
                crate::popup::show(crate::popup::Popup {
                    caption: "Achievement unlocked".into(),
                    title,
                    text: a.map(|a| a.description.clone()).unwrap_or_default(),
                    icon,
                    unlock: Some(crate::popup::Unlock {
                        game: game.clone(),
                        // Several at once count up.
                        done: (all_done + i + 1).saturating_sub(new.len()),
                        total: list.len(),
                        percent: a.and_then(|a| a.percent),
                        sound,
                    }),
                });
            }
        }
        for id in ids {
            let _ = self.ach.send(id);
        }
    }
}

/// Saves unlocks of the Steam games run since Gamut started as Steam writes them to its stats file. Steam shows its own popup.
struct SteamUnlockWatch {
    paths: Paths,
    cfg: Arc<RwLock<Config>>,
    steam: Arc<AtomicU32>,
    tx: Sender<Event>,
    ctx: Context,
    ach: Sender<i64>,
}

impl SteamUnlockWatch {
    fn run(self) {
        // Every app Steam named this run, with the file time last handled. Kept once it names another:
        // a helper (DSX's) can take the spot while the game still runs.
        let mut seen: HashMap<u32, Option<std::time::SystemTime>> = HashMap::new();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let app = self.steam.load(Ordering::Relaxed);
            if app != 0 {
                seen.entry(app).or_default();
            }
            if seen.is_empty() {
                continue;
            }
            let sid = steam::steam_id(&self.cfg.read().unwrap());
            let Some(dir) = steam::steam_path() else { continue };
            for (&app, done) in &mut seen {
                let file = gamut_core::steam_stats::user_file(&dir, &sid, app);
                let Some(at) = file.and_then(|f| std::fs::metadata(f).ok()?.modified().ok()) else { continue };
                if *done == Some(at) {
                    continue;
                }
                // Half written or a busy library: try again.
                let Some(times) = recent_steam_unlocks(&sid, app) else { continue };
                match self.save(app, &times) {
                    Ok(()) => *done = Some(at),
                    Err(e) => log::warn!("Steam unlocks of app {app} not saved: {e:#}"),
                }
            }
        }
    }

    fn save(&self, app: u32, times: &HashMap<String, i64>) -> anyhow::Result<()> {
        if times.is_empty() {
            return Ok(());
        }
        let mut lib = Library::open(&self.paths.db)?;
        let Some(id) = lib.all()?.into_iter().find(|g| g.source == gamut_core::Source::Steam && g.steam_appid() == Some(app)).map(|g| g.id) else { return Ok(()) };
        let list = lib.achievements(id)?;
        if times.keys().any(|k| !list.iter().any(|a| a.key.eq_ignore_ascii_case(k))) {
            // Never fetched, or the game got new achievements: the fetch adds these unlocks too.
            let _ = self.ach.send(id);
        }
        let n = lib.add_unlocks(id, times)?;
        if n > 0 {
            log::info!("{n} new Steam unlock(s) in app {app}");
            crate::phonebox::check_unlocks();
            let _ = self.tx.send(Event::Achievements(id));
            self.ctx.request_repaint();
        }
        Ok(())
    }
}

/// The last day's unlocks from Steam's local stats file; older ones are left to the Web API.
fn recent_steam_unlocks(sid: &str, app: u32) -> Option<HashMap<String, i64>> {
    let mut m = gamut_core::steam_stats::unlocks(&steam::steam_path()?, sid, app)?;
    m.retain(|_, t| *t > gamut_core::now() - 86_400);
    Some(m)
}

/// A custom game with local achievements that was never fetched or was played since.
fn local_due(lib: &Library, local: &HashMap<i64, u32>) -> Option<Option<Game>> {
    local.keys().find_map(|&id| {
        let g = lib.get(id).ok()??;
        let st = lib.achievement_state(id).ok()?;
        st.is_none_or(|s| g.last_played > s.fetched).then_some(Some(g))
    })
}

fn send_dlc(paths: &Paths, tx: &Sender<Event>, ctx: &Context) {
    static LAST: Mutex<Option<gamut_core::dlc::Reader>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    match Library::open(&paths.db).and_then(|lib| gamut_core::dlc::all(last.get_or_insert_default(), &lib, &paths.root)) {
        Ok(m) => {
            log::info!("DLC: {} owned, for {} games", m.values().map(Vec::len).sum::<usize>(), m.len());
            let _ = tx.send(Event::Dlc(m));
            ctx.request_repaint();
        }
        Err(e) => log::warn!("DLC not read: {e:#}"),
    }
}

/// Open store sessions, with when and for which account they were opened.
#[derive(Default)]
struct StoreReaders(HashMap<&'static str, (Instant, Option<String>, gamut_core::stores::achievements::Reader)>);

impl StoreReaders {
    /// A session at most `age` old (always of the account signed in now).
    fn get(&mut self, store: Store, root: &std::path::Path, age: Duration) -> anyhow::Result<&gamut_core::stores::achievements::Reader> {
        let name = account_name(store, root);
        if self.0.get(store.key()).is_none_or(|r| r.0.elapsed() >= age || r.1 != name) {
            self.forget(store);
            let r = gamut_core::stores::achievements::Reader::open(store, root)?;
            self.0.insert(store.key(), (Instant::now(), name, r));
        }
        Ok(&self.0[store.key()].2)
    }

    fn has(&self, store: Store) -> bool {
        self.0.contains_key(store.key())
    }

    fn forget(&mut self, store: Store) {
        self.0.remove(store.key());
    }
}

fn account_name(store: Store, root: &std::path::Path) -> Option<String> {
    store.account(root).map(|a| a.name)
}

/// The game's (id, stamp) pairs, for its ids the store knows something about.
fn own_stamps(g: &gamut_core::db::StoreAch, all: &HashMap<String, String>) -> Vec<(String, String)> {
    g.store_ids.iter().filter_map(|id| Some((id.clone(), all.get(id)?.clone()))).collect()
}

/// Starts with the store games it's for, so a game linked to others is read again.
fn full_stamp(g: &gamut_core::db::StoreAch, own: &[(String, String)]) -> String {
    let stamps: Vec<String> = own.iter().map(|(id, s)| format!("{id}={s}")).collect();
    format!("{}:{} {}", g.store.key(), g.store_ids.join(","), stamps.join("|"))
}

/// `own`: from the pass that queued the game, else asked for. Stamps are always older than the list, so changes in between are read again.
fn fetch_store_achievements(
    lib: &mut Library,
    g: &gamut_core::db::StoreAch,
    own: Option<Vec<(String, String)>>,
    readers: &mut StoreReaders,
    root: &std::path::Path,
) -> anyhow::Result<()> {
    // Galaxy's database is local: a page asks for what it has now.
    let age = if own.is_none() && g.store == Store::Gog { Duration::ZERO } else { Duration::from_secs(600) };
    let name = account_name(g.store, root);
    let r = readers.get(g.store, root, age)?;
    let own = match own {
        Some(o) => o,
        None => own_stamps(g, &r.stamps(&g.store_ids)?),
    };
    let f = if own.is_empty() {
        r.fetch(&g.store_ids[0])?
    } else {
        gamut_core::stores::achievements::best(own.iter().map(|(id, _)| r.fetch(id)).collect::<anyhow::Result<_>>()?)
    };
    if account_name(g.store, root) != name {
        anyhow::bail!("the {} account changed meanwhile", g.store.name());
    }
    // This store had a list for this game before: more likely a bad answer.
    let had = g.stamp.as_ref().is_some_and(|s| s.starts_with(&full_stamp(g, &[]))) && !lib.achievements(g.game)?.is_empty();
    if had && matches!(f, achievements::Fetched::None) {
        anyhow::bail!("{} sent an empty list", g.store.name());
    }
    lib.save_achievements(g.game, &f)?;
    if !own.is_empty() {
        lib.set_achievement_stamp(g.game, &full_stamp(g, &own))?;
    }
    Ok(())
}

fn fetch_steam_achievements(lib: &mut Library, id: i64, app: u32, key: &str, sid: &str) -> anyhow::Result<()> {
    let stale = gamut_core::now() - 7 * 86400;
    let full = lib.achievement_state(id)?.is_none_or(|s| s.schema_at < stale);
    if !lib.save_achievements(id, &achievements::steam(key, sid, app, full)?)? {
        lib.save_achievements(id, &achievements::steam(key, sid, app, true)?)?;
    }
    // The Web API can lag behind Steam's own file.
    if let Some(times) = recent_steam_unlocks(sid, app).filter(|t| !t.is_empty()) {
        lib.add_unlocks(id, &times)?;
    }
    Ok(())
}

/// Looks the game up on RetroAchievements if needed, then fetches progress when it's matched
/// and was asked for or played.
fn fetch_retro_achievements(
    lib: &mut Library,
    g: &Game,
    asked: bool,
    user: &str,
    key: &str,
    cache: &std::path::Path,
    tx: &Sender<Event>,
) -> anyhow::Result<()> {
    use gamut_core::retro;
    let mut ra = g.ra_id;
    if ra.is_none() || asked && ra.is_some_and(|r| r <= 0) {
        let consoles = retro::consoles(key, cache)?;
        let found = match g.platform.as_deref().and_then(|p| retro::console_for(p, &consoles)) {
            None => retro::UNSUPPORTED,
            Some(c) => match retro::games(key, c, cache)? {
                // Systems RA lists but has no sets for yet (Wii U, 3DS, PS3).
                list if list.is_empty() => retro::UNSUPPORTED,
                list => retro::find(&g.name, &list).unwrap_or(retro::NOT_FOUND),
            },
        };
        lib.set_ra_id(g.id, found)?;
        // The first sweep looks up hundreds of games; only reload ones the page shows or that matched.
        if asked || ra != Some(found) && found > 0 {
            let _ = tx.send(Event::GameUpdated(g.id));
        }
        ra = Some(found);
    }
    let played = g.playtime_min > 0 || g.last_played > 0;
    match ra {
        Some(r) if r > 0 && (asked || played) => {
            lib.save_achievements(g.id, &retro::progress(user, key, r)?)?;
        }
        _ => {}
    }
    Ok(())
}

/// SK's service handle plus how to release it; None when SK isn't used for this launch.
type SkGuard = Option<(specialk::Guard, Option<specialk::InjectionSignal>, String)>;

/// Installs ReShade into the game when it should have it. Problems are reported, never fatal.
fn with_reshade(g: &Game, rs: &gamut_core::reshade::Settings, cache: &std::path::Path, tx: &Sender<Event>) {
    use gamut_core::reshade::{self, Outcome};
    if let Err(why) = reshade::decide(g, rs) {
        if rs.enabled || g.reshade.is_some() {
            log::info!("ReShade: skipping {}: {why}", g.name);
        }
        return;
    }
    match reshade::install(g, cache) {
        Ok(Outcome::Installed(p)) => {
            let _ = tx.send(Event::Info(format!("ReShade installed into {} ({}). Press Home in game to open it.", g.name, p.display())));
        }
        Ok(Outcome::Skipped(why)) => log::info!("ReShade: skipping {}: {why}", g.name),
        Ok(Outcome::AlreadyInstalled) => {}
        Err(e) => {
            let _ = tx.send(Event::Error(format!("Installing ReShade into {} failed: {e:#}", g.name)));
        }
    }
}

/// Starts Special K's service if this game should get it. Problems are reported, never fatal.
fn with_specialk(g: &Game, sk: &specialk::Settings, tx: &Sender<Event>) -> SkGuard {
    if let Some(dir) = specialk::install_dir(&sk.path) {
        specialk::exclude(&dir, g);
    }
    if let Err(why) = specialk::decide(g, sk) {
        log::info!("Special K: skipping {}: {why}", g.name);
        return None;
    }
    let Some(dir) = specialk::install_dir(&sk.path) else {
        let _ = tx.send(Event::Error("Special K wasn't found. Install it, or set its folder in Settings.".into()));
        return None;
    };
    // Created before the game starts so SK can signal it.
    let signal = specialk::InjectionSignal::new();
    match specialk::acquire(&dir) {
        Ok(guard) => {
            specialk::prepare(&dir, sk, g);
            log::info!("Special K: injecting into {} (stop: {})", g.name, sk.stop);
            Some((guard, signal, sk.stop.clone()))
        }
        Err(e) => {
            let _ = tx.send(Event::Error(format!("Special K service failed to start: {e:#}")));
            None
        }
    }
}

/// Releases the SK service per the stop setting; "exit" falls back to injection for launches
/// Gamut can't follow (Steam, URLs).
fn release_specialk(sk: SkGuard, name: String, exited: bool) {
    let Some((guard, signal, stop)) = sk else { return };
    match stop.as_str() {
        "never" => std::mem::forget(guard),
        "exit" if exited => drop(guard),
        _ => {
            std::thread::spawn(move || {
                let injected = signal.is_some_and(|s| s.wait(Duration::from_secs(300)));
                if injected {
                    log::info!("Special K: injected into {name}");
                } else {
                    log::warn!("Special K: no injection reported for {name} within 5 minutes; stopping the service");
                }
                drop(guard);
            });
        }
    }
}

/// Backs up a game's save folder; a problem is a toast once per game per run, then only logged.
fn save_backup(paths: &gamut_core::Paths, g: &Game, dir: &std::path::Path, label: &str, s: &gamut_core::saves::Settings, tx: &Sender<Event>) {
    static TOLD: Mutex<Option<HashSet<i64>>> = Mutex::new(None);
    match gamut_core::saves::backup(paths, g.id, dir, label, s) {
        Ok(Some(p)) => log::info!("backed up the saves of {} ({label}): {}", g.name, p.display()),
        Ok(None) => {}
        Err(e) => {
            log::warn!("couldn't back up the saves of {}: {e:#}", g.name);
            if TOLD.lock().unwrap().get_or_insert_with(HashSet::new).insert(g.id) {
                let _ = tx.send(Event::Error(format!("Couldn't back up the saves of {}: {e:#}", g.name)));
            }
        }
    }
}

fn after_backup(paths: &gamut_core::Paths, g: &Game, dir: Option<std::path::PathBuf>, s: &gamut_core::saves::Settings, tx: &Sender<Event>) -> Option<Box<dyn FnOnce() + Send>> {
    let (paths, g, s, tx) = (paths.clone(), g.clone(), s.clone(), tx.clone());
    let dir = dir?;
    Some(Box::new(move || save_backup(&paths, &g, &dir, "after", &s, &tx)))
}

impl Tracker {
    /// Adds the session's playtime when a tracked game exits, and releases Special K and HDR.
    /// `hdr` also holds the display mode and the "after" script; all are released when the game exits.
    /// `launcher`: the store whose launcher to close after the game.
    fn track(&self, g: &Game, launched: Launched, sk: SkGuard, hdr: (Option<gamut_core::hdr::Guard>, Option<gamut_core::display::Guard>, gamut_core::scripts::After), launcher: Option<String>) {
        let (id, name) = (g.id, g.name.clone());
        let exit_stop = sk.as_ref().is_some_and(|s| s.2 == "exit");
        let Launched::Tracked(handle, session) = launched else {
            self.running.lock().unwrap().remove(&id);
            release_specialk(sk, name, false);
            // Steam playtime comes from Steam; custom shortcuts/URLs are timed by watching their folder.
            let custom = g.source == gamut_core::Source::Custom && !gamut_core::procs::game_dirs(g).is_empty();
            if hdr.0.is_some() || hdr.1.is_some() || hdr.2.is_some() || custom || g.source == gamut_core::Source::Steam {
                let (g, ach, paths, tx, ctx, running) =
                    (g.clone(), self.ach.clone(), self.paths.clone(), self.tx.clone(), self.ctx.clone(), self.running.clone());
                std::thread::spawn(move || {
                    let dir = custom.then(|| paths.root.join("playing"));
                    // Running again once it's seen, so a second Play can't time the same session twice.
                    let mut mine = false;
                    let played = wait_exit(&g, dir, &mut || mine = running.lock().unwrap().insert(g.id));
                    if mine {
                        running.lock().unwrap().remove(&g.id);
                        ctx.request_repaint();
                    }
                    drop(hdr);
                    close_launcher_later(launcher, running);
                    if let (true, true, Some((start, mins, cp))) = (custom, mine, played) {
                        if record_playtime(&paths, &tx, &ctx, g.id, mins, start) {
                            cp.into_iter().for_each(|c| c.done());
                        }
                    }
                    std::thread::sleep(Duration::from_secs(15));
                    let _ = ach.send(g.id);
                });
            }
            return;
        };
        let (paths, tx, ctx, running) = (self.paths.clone(), self.tx.clone(), self.ctx.clone(), self.running.clone());
        let (ach, sessions) = (self.ach.clone(), self.sessions.clone());
        sessions.lock().unwrap().insert(id, session);
        let sk = if exit_stop {
            sk
        } else {
            release_specialk(sk, name.clone(), false);
            None
        };
        let ticker = Ticker::start(&paths.root.join("playing"), id, TICK);
        std::thread::spawn(move || {
            let r = handle.join();
            let cp = ticker.stop();
            release_specialk(sk, name, true);
            drop(hdr);
            // Only here, after the releases: the game can be started again once it's no longer running.
            sessions.lock().unwrap().remove(&id);
            running.lock().unwrap().remove(&id);
            ctx.request_repaint();
            close_launcher_later(launcher, running.clone());
            match r {
                Ok(Some((mins, start))) => {
                    if record_playtime(&paths, &tx, &ctx, id, mins, start) {
                        cp.done();
                    }
                }
                // Never started: nothing was played.
                _ => cp.done(),
            }
            std::thread::sleep(Duration::from_secs(15));
            let _ = ach.send(id);
        });
    }
}

/// A minute after the game exits (cloud saves sync meanwhile), closes the store launcher its start opened,
/// unless Gamut is running a game again.
fn close_launcher_later(store: Option<String>, running: Arc<Mutex<HashSet<i64>>>) {
    let Some(store) = store else { return };
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        if !running.lock().unwrap().is_empty() {
            return;
        }
        let pids = gamut_core::launchers::pids(&store, &gamut_core::procs::all());
        if pids.is_empty() {
            return;
        }
        gamut_core::procs::close(&pids);
        std::thread::sleep(Duration::from_secs(5));
        // Most launchers only go to the tray when their window closes.
        let left: Vec<u32> = gamut_core::launchers::pids(&store, &gamut_core::procs::all()).into_iter().filter(|p| pids.contains(p)).collect();
        let n = gamut_core::procs::kill(&left);
        log::info!("closed {store}'s launcher after its game ({} process(es), {n} ended)", pids.len());
    });
}

fn record_playtime(paths: &Paths, tx: &Sender<Event>, ctx: &Context, id: i64, mins: i64, start: i64) -> bool {
    match Library::open(&paths.db).and_then(|lib| lib.add_playtime(id, mins, start)) {
        Ok(()) => {
            let _ = tx.send(Event::GameUpdated(id));
            ctx.request_repaint();
            true
        }
        Err(e) => {
            log::warn!("couldn't save playtime for game {id}: {e:#}");
            false
        }
    }
}

/// A busy flag that clears when dropped, also when the job panics.
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// How often the time so far of a running game is saved.
const TICK: Duration = Duration::from_secs(60);

/// Saves a running game's minutes every `every`, so a quit or crash keeps them (`playing::leftovers`).
pub struct Ticker {
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    cp: Option<gamut_core::playing::Checkpoint>,
}

impl Ticker {
    pub fn start(dir: &std::path::Path, id: i64, every: Duration) -> Ticker {
        Self::start_with(dir, id, every, gamut_core::playing::minutes)
    }

    fn start_with(dir: &std::path::Path, id: i64, every: Duration, mins: fn(Duration) -> i64) -> Ticker {
        let (stop, rx) = std::sync::mpsc::channel::<()>();
        let (t0, start) = (gamut_core::playing::Awake::now(), gamut_core::now());
        let cp = gamut_core::playing::Checkpoint::new(dir, id, start);
        let writer = gamut_core::playing::Checkpoint::new(dir, id, start);
        let thread = std::thread::spawn(move || {
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(every) {
                writer.save(mins(t0.elapsed()));
            }
        });
        Ticker { stop: Some(stop), thread: Some(thread), cp: Some(cp) }
    }

    /// Stops saving; the checkpoint stays until `done`.
    pub fn stop(mut self) -> gamut_core::playing::Checkpoint {
        self.halt();
        self.cp.take().expect("checkpoint")
    }

    fn halt(&mut self) {
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.halt();
    }
}

/// Adds the sessions a quit or crash cut short; the files go once they're in the library.
pub fn recover_playtime(paths: &Paths, lib: &Library) {
    for (id, mins, start, file) in gamut_core::playing::leftovers(&paths.root.join("playing")) {
        match lib.add_playtime(id, mins, start) {
            Ok(()) => {
                log::info!("added {mins} min of an unfinished session of game {id}");
                let _ = std::fs::remove_file(&file);
            }
            Err(e) => log::warn!("couldn't add an unfinished session of game {id}: {e:#}"),
        }
    }
}

/// Waits until a game Gamut can't track directly (Steam, shortcuts) has started and exited again.
/// Returns (start unix, minutes played, checkpoint to clear), or None if it never seemed to start.
/// `started` runs once the game is seen running.
fn wait_exit(g: &Game, dir: Option<std::path::PathBuf>, started: &mut dyn FnMut()) -> Option<(i64, i64, Option<gamut_core::playing::Checkpoint>)> {
    let dirs = gamut_core::procs::game_dirs(g);
    let in_dirs = || !gamut_core::procs::under(&dirs).is_empty();
    let app = g.steam_appid().filter(|_| g.source == gamut_core::Source::Steam);
    let running = || app.map_or_else(in_dirs, |a| steam::running_appid() == Some(a));
    let start = Instant::now();
    while !running() {
        if start.elapsed() > Duration::from_secs(600) {
            log::warn!("{} didn't seem to start within 10 minutes", g.name);
            return None;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    started();
    let (t0, start_unix) = (gamut_core::playing::Awake::now(), gamut_core::now());
    let ticker = dir.map(|d| Ticker::start(&d, g.id, TICK));
    while still_running(app, steam::running_appid, in_dirs) {
        std::thread::sleep(Duration::from_secs(3));
    }
    log::info!("{} exited", g.name);
    Some((start_unix, gamut_core::playing::minutes(t0.elapsed()), ticker.map(Ticker::stop)))
}

/// The app to show as running (0: none): a helper's background work isn't a game.
fn shown_app(named: u32) -> u32 {
    if steam::is_helper(named) { 0 } else { named }
}

/// Steam names one running app, and another (DSX's achievement helper) can take the spot mid-game:
/// a Steam game has only exited once its processes are gone too.
fn still_running(app: Option<u32>, steam_app: impl Fn() -> Option<u32>, in_dirs: impl Fn() -> bool) -> bool {
    app.is_some_and(|a| steam_app() == Some(a)) || in_dirs()
}

/// Deletes art whose game no longer exists, so a reused id never shows another game's cover.
fn prune_orphan_art(paths: &Paths) {
    let started = std::time::SystemTime::now();
    let Ok(games) = Library::open(&paths.db).and_then(|l| l.all()) else { return };
    if games.is_empty() {
        return;
    }
    let ids: HashSet<i64> = games.iter().map(|g| g.id).collect();
    for dir in [&paths.covers, &paths.heroes, &paths.thumbs] {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let id = p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<i64>().ok());
            // Files newer than the id snapshot may belong to a game added meanwhile.
            let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < started);
            if old && id.is_some_and(|id| !ids.contains(&id)) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

/// Makes a backup and reports it; clears `busy` when done.
fn run_backup(paths: &Paths, s: &gamut_core::backup::Settings, tx: &Sender<Event>, ctx: &Context, busy: &AtomicBool, done: &str) {
    let r = gamut_core::backup::create(paths, s);
    busy.store(false, Ordering::SeqCst);
    let _ = tx.send(match r {
        Ok(c) => {
            let name = c.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let art = if c.art_copied > 0 { format!(" ({} art files copied)", c.art_copied) } else { String::new() };
            Event::Info(format!("{done}: {name}{art}."))
        }
        Err(e) => Event::Error(format!("Backup failed: {e:#}")),
    });
    ctx.request_repaint();
}

/// Syncs a store: links follow it; while its sync is on, new games are imported. Doubts wait for the user.
/// A Deck-only game's art from its shortcut (custom grid images), when it has any.
fn deck_art(lib: &Library, c: &gamut_core::deck::Client, paths: &Paths, id: i64, app_id: u64) -> anyhow::Result<()> {
    use gamut_core::{images, model::state};
    if let Some(b) = c.art(app_id, "cover")? {
        images::store_cover(&b, &paths.cover(id), &paths.thumb(id))?;
        lib.set_cover_state(id, true, None, state::DONE)?;
    }
    if let Some(b) = c.art(app_id, "hero")? {
        images::store_hero(&b, &paths.hero(id))?;
        let g = lib.get(id)?.ok_or_else(|| anyhow::anyhow!("the game is gone"))?;
        lib.set_cover_state(id, g.has_cover, Some(true), g.cover_state)?;
    }
    gamut_core::deck::art_done(lib, id)
}

/// One Steam Deck pull and match; background ones (`quiet`) only log failures, as the Deck is often asleep.
fn deck_pull(cfg: &RwLock<Config>, tx: &Sender<Event>, ctx: &Context, busy: &AtomicBool, paths: &Paths, quiet: bool) {
    let s = cfg.read().unwrap().deck.clone();
    if !s.is_set() || busy.swap(true, Ordering::SeqCst) {
        return;
    }
    // Searching the network for a moved Deck: on manual pulls, else at most hourly (counted when it ran).
    static SEARCHED: Mutex<Option<Instant>> = Mutex::new(None);
    let search = !quiet || SEARCHED.lock().unwrap().is_none_or(|t| t.elapsed() > Duration::from_secs(3600));
    let r = (|| {
        let lib = Library::open(&paths.db)?;
        let pulled = gamut_core::deck::pull(&lib, &s, search).map_err(|e| format!("{e:#}"));
        if let Err(e) = &pulled {
            log::debug!("Steam Deck pull: {e}");
        }
        // The search runs only when the saved address and host name failed.
        let moved = pulled.as_ref().is_ok_and(|p| p.address != gamut_core::deck::with_port(&s.address));
        if search && (pulled.is_err() || moved) {
            *SEARCHED.lock().unwrap() = Some(Instant::now());
        }
        let games = lib.all()?;
        let approved = gamut_core::deck::approved(&lib)?;
        let (pending, preview) = match (approved, quiet) {
            (true, _) => (gamut_core::deck::resolve(&lib, &games)?.pending, None),
            (false, false) => (Vec::new(), Some(gamut_core::deck::preview(&lib, &games)?)),
            (false, true) => (Vec::new(), None),
        };
        // A Deck with no history yet has nothing to preview (known only when the pull worked).
        if pulled.is_ok() && preview.as_ref().is_some_and(|p| p.sessions == 0) {
            let plan = gamut_core::deck::approve(&lib, &games)?;
            return anyhow::Ok(DeckSynced { pulled, pending: plan.pending, approved: true, preview: None, shots: Default::default() });
        }
        // Screenshots follow the links, so only once sessions are imported.
        let mut shots = Default::default();
        if let (true, Ok(p)) = (approved, &pulled) {
            let got = gamut_core::deck::Client::new(&p.address, &s.code, Duration::from_secs(60)).and_then(|c| gamut_core::deck::pull_shots(&lib, &c, &p.device));
            match got {
                Ok(n) => shots = n,
                Err(e) => log::warn!("Steam Deck screenshots: {e:#}"),
            }
            // Art of games added from review, tried while the Deck is reachable.
            let c = gamut_core::deck::Client::new(&p.address, &s.code, Duration::from_secs(20));
            for (id, app) in gamut_core::deck::art_wanted(&lib).unwrap_or_default() {
                match c.as_ref().map_err(|e| anyhow::anyhow!("{e:#}")).and_then(|c| deck_art(&lib, c, paths, id, app)) {
                    Ok(()) => _ = tx.send(Event::GameUpdated(id)),
                    Err(e) => log::warn!("Steam Deck art for {id}: {e:#}"),
                }
            }
        }
        anyhow::Ok(DeckSynced { pulled, pending, approved, preview, shots })
    })();
    busy.store(false, Ordering::SeqCst);
    let _ = tx.send(Event::Deck(r.map_err(|e| format!("{e:#}")), quiet));
    ctx.request_repaint();
}

fn sync_store(paths: &Paths, store: Store, tx: &Sender<Event>, quiet: bool, cfg: &RwLock<Config>) {
    use gamut_core::stores::sync::{self, Decision, Match};
    let scan = store.scan(&paths.root);
    let expired = sign_in_expired(store, &paths.root, tx, !quiet);
    let r = scan.and_then(|mut games| {
        // Checked after the scan: an Epic sign-in meanwhile turns it off until its games are reviewed.
        let on = cfg.read().unwrap().stores.iter().any(|k| k == store.key());
        let mut lib = Library::open(&paths.db)?;
        // Console games wait until the user takes some from the review.
        if !sync::consoles_wanted(&lib, store)? {
            games.retain(|g| g.platform.is_none());
        }
        let mut plan = sync::plan(&lib, store, &games)?;
        if !cfg.read().unwrap().subscription_games(store) {
            plan.retain(|p| !p.can_leave_out());
            // Without all lists, new games could be subscription ones: they wait for a full read.
            if store.account(&paths.root).is_some_and(|a| a.problem.is_some()) {
                plan.retain(|p| p.m != Match::New);
            }
        }
        sync::leave_to_steam(&lib, store, &mut plan)?;
        let mut a = sync::apply(&mut lib, store, &plan, |p| (on && p.is_clear()).then_some(Decision::Import))?;
        a.pending = if on { a.pending } else { 0 };
        a.updated += sync::missing(&lib, store, &games)?;
        let hid = sync::steam_first(&lib, store, &[])?;
        Ok((a, hid))
    });
    match r {
        Ok((a, hid)) => {
            if hid > 0 {
                let _ = tx.send(Event::Info(sync::hid_text(store, hid)));
            }
            if a.added + a.updated + hid > 0 {
                let _ = tx.send(Event::LibraryChanged);
            }
            if !quiet || a.added + a.updated + a.pending > 0 {
                let mut m = format!("{} sync: {} new, {} updated", store.name(), a.added, a.updated);
                if a.pending > 0 {
                    m += &format!("; {} may already be in your library: Settings → Stores → Review", a.pending);
                }
                let _ = tx.send(Event::Info(format!("{m}.")));
            }
        }
        Err(e) if quiet || expired => log::warn!("{} sync failed: {e:#}", store.name()),
        Err(e) => {
            let _ = tx.send(Event::Error(format!("{} sync failed: {e:#}", store.name())));
        }
    }
}

/// Tells the user when the store's sign-in expired: once per run, or every time with `always`. Returns whether it has.
fn sign_in_expired(store: Store, data: &std::path::Path, tx: &Sender<Event>, always: bool) -> bool {
    static TOLD: [AtomicBool; Store::ALL.len()] = [const { AtomicBool::new(false) }; Store::ALL.len()];
    let expired = store.account(data).is_some_and(|a| a.expired);
    let told = TOLD[store as usize].swap(expired, Ordering::SeqCst);
    if expired && (always || !told) {
        // An error toast stays until it's dismissed.
        let _ = tx.send(Event::Error(format!("Your {} sign-in expired. Sign in again in Settings → Stores.", store.name())));
    }
    expired
}

/// Startup scan: adds new games from the automatic folder scanners and the emulator scan, and says which.
fn scan_folders(paths: &Paths, c: &Config, tx: &Sender<Event>) {
    let r = Library::open(&paths.db).and_then(|mut lib| {
        let mut known = gamut_core::scanner::known(&lib.all()?);
        let mut names = Vec::new();
        for (s, rows) in gamut_core::scanner::auto_scan(&c.scanners, &mut known) {
            lib.add_scanned(&rows, &s.platform)?;
            log::info!("scanner \"{}\" (startup): added {} games from {}", s.name, rows.len(), s.dir);
            names.extend(rows.into_iter().map(|r| r.0));
        }
        if c.roms.auto && c.roms.reviewed {
            let found = gamut_core::roms::auto_scan(&c.roms, &lib.all()?);
            if gamut_core::roms::apply(&mut lib, &found)?.added > 0 {
                names.extend(found.into_iter().map(|f| f.name));
            }
        }
        anyhow::Ok(names)
    });
    match r {
        Ok(names) if !names.is_empty() => {
            let _ = tx.send(Event::LibraryChanged);
            let shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if names.len() > 5 { format!(" and {} more", names.len() - 5) } else { String::new() };
            let _ = tx.send(Event::Info(format!("Scan added {} games: {shown}{more}.", names.len())));
        }
        Ok(_) => {}
        Err(e) => log::warn!("startup folder scan failed: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsx_alone_isnt_a_running_game() {
        assert_eq!((shown_app(1812620), shown_app(2246340), shown_app(0)), (0, 2246340, 0));
    }

    #[test]
    fn another_steam_app_doesnt_end_the_game() {
        let (wilds, dsx) = (2246340, 1812620);
        assert!(still_running(Some(wilds), || Some(wilds), || false));
        // DSX's helper takes the spot, then Steam names nothing: the game's process is still there.
        assert!(still_running(Some(wilds), || Some(dsx), || true));
        assert!(still_running(Some(wilds), || None, || true));
        assert!(!still_running(Some(wilds), || None, || false));
        assert!(!still_running(Some(wilds), || Some(dsx), || false));
        // Not a Steam game: only its processes count.
        assert!(still_running(None, || None, || true));
        assert!(!still_running(None, || Some(dsx), || false));
    }

    #[test]
    fn busy_clears_after_a_panic() {
        let flag = Arc::new(AtomicBool::new(true));
        let b = Busy(flag.clone());
        let _ = std::thread::spawn(move || {
            let _b = b;
            panic!("job failed");
        })
        .join();
        assert!(!flag.load(Ordering::SeqCst));
    }

    #[test]
    fn ticker_saves_time_so_far_until_done() {
        let dir = std::env::temp_dir().join(format!("gamut-ticker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Two games at once keep separate files.
        let ms = |d: Duration| d.as_millis() as i64;
        let (a, b) = (Ticker::start_with(&dir, 1, Duration::from_millis(10), ms), Ticker::start_with(&dir, 2, Duration::from_millis(10), |_| 7));
        // Wait for the saves instead of a fixed sleep: CI runners can be slow.
        let t = std::time::Instant::now();
        while t.elapsed() < Duration::from_secs(5) && gamut_core::playing::leftovers(&dir).iter().find(|x| x.0 == 1).is_none_or(|x| x.1 < 30) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let (a, b) = (a.stop(), b.stop());
        let left = gamut_core::playing::leftovers(&dir);
        assert_eq!(left.iter().map(|x| x.0).collect::<Vec<_>>(), vec![1, 2]);
        assert!(left[0].1 >= 30, "{}", left[0].1);
        assert_eq!(left[1].1, 7);
        // Stopped: no more writes.
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(gamut_core::playing::leftovers(&dir)[0].1, left[0].1);
        // Under a minute rounds to 0, which is never written.
        let c = Ticker::start(&dir, 3, Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(30));
        c.stop().done();
        a.done();
        assert_eq!(gamut_core::playing::leftovers(&dir).len(), 1);
        b.done();
        assert!(gamut_core::playing::leftovers(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
