//! Draws Gamut Replay (`replay.rs`) in the Statistics tab, and saves its summary card as a PNG. Docs: docs/replay.md.
use crate::replay::{pct_text, Data, Replay, TopGame};
use crate::stats_tab::{card, date, empty, fit, hbars, hours, num, pair, plural, week, GAP, MONTHS};
use crate::theme::{self, ACCENT, CARD, CARD_HI, TEXT, TEXT_DIM};
use crate::thumbs::ThumbCache;
use crossbeam_channel::{unbounded, Receiver, Sender};
use egui::{pos2, vec2, Align2, Color32, ColorImage, FontId, Mesh, Rect, RichText, Sense, Shape, Stroke, TextureHandle, Ui};
use gamut_core::screenshots::Shot;
use gamut_core::{Game, Library, Paths};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Top games' colors after the accent, in this order; the rest is gray. Checked for color-blind separation on the card.
const SERIES: [Color32; 4] = [
    Color32::from_rgb(0xC9, 0x84, 0x28),
    Color32::from_rgb(0x22, 0xA1, 0xAC),
    Color32::from_rgb(0xD9, 0x66, 0x7A),
    Color32::from_rgb(0xA4, 0x87, 0xE8),
];

fn series_color(i: Option<usize>) -> Color32 {
    match i {
        Some(0) => ACCENT(),
        Some(i) => SERIES[(i - 1) % SERIES.len()],
        None => TEXT_DIM().gamma_multiply(0.45),
    }
}

/// Banners and screenshots, decoded off the UI thread.
struct Images {
    tex: HashMap<(PathBuf, u32), Option<TextureHandle>>,
    req: Sender<((PathBuf, u32), Option<PathBuf>)>,
    done: Receiver<((PathBuf, u32), Option<ColorImage>)>,
    /// Decodes that finished, readable or not.
    loaded: std::collections::HashSet<(PathBuf, u32)>,
    /// The frame each one was last asked for; widths unused for a while go (resize, other year).
    used: HashMap<(PathBuf, u32), u64>,
    frame: u64,
}

impl Images {
    fn new(ctx: &egui::Context) -> Images {
        let (req, rx) = unbounded::<((PathBuf, u32), Option<PathBuf>)>();
        let (tx, done) = unbounded();
        for _ in 0..2 {
            let (rx, tx, ctx) = (rx.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                for (k, preview) in rx {
                    // A preview file only when it's wide enough.
                    let src = preview.filter(|p| image::image_dimensions(p).is_ok_and(|(w, _)| w >= k.1)).unwrap_or_else(|| k.0.clone());
                    let img = crate::thumbs::load_large(&src, k.1);
                    if tx.send((k, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Images { tex: HashMap::new(), req, done, loaded: Default::default(), used: HashMap::new(), frame: 0 }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        // Now and then: drop widths of an image that another width replaced over 2 s ago.
        if self.frame % 60 == 0 {
            let mut widths: HashMap<PathBuf, usize> = HashMap::new();
            for (p, _) in self.tex.keys() {
                *widths.entry(p.clone()).or_default() += 1;
            }
            let (frame, used) = (self.frame, &self.used);
            let stale = |k: &(PathBuf, u32)| widths.get(&k.0).is_some_and(|n| *n > 1) && used.get(k).is_none_or(|f| frame - f > 120);
            let gone: Vec<_> = self.tex.keys().filter(|k| stale(k)).cloned().collect();
            for k in gone {
                self.tex.remove(&k);
                self.loaded.remove(&k);
                self.used.remove(&k);
            }
        }
        while let Ok((k, img)) = self.done.try_recv() {
            let t = img.map(|i| ctx.load_texture(format!("replay:{}:{}", k.0.display(), k.1), i, egui::TextureOptions::LINEAR));
            self.loaded.insert(k.clone());
            self.tex.insert(k, t);
        }
    }

    /// Decoded and found unreadable.
    fn failed(&self, path: &std::path::Path, w: u32) -> bool {
        let k = (path.to_path_buf(), w);
        self.loaded.contains(&k) && self.tex.get(&k).is_some_and(Option::is_none)
    }

    fn get(&mut self, path: PathBuf, w: u32, preview: Option<PathBuf>) -> Option<TextureHandle> {
        let k = (path, w);
        self.used.insert(k.clone(), self.frame);
        if let Some(t) = self.tex.get(&k) {
            return t.clone();
        }
        self.tex.insert(k.clone(), None);
        let _ = self.req.send((k, preview));
        None
    }
}

#[derive(PartialEq)]
enum Capture {
    Idle,
    /// Bringing the card into view since this time; the card's rect last frame and how many frames it stayed there.
    Scroll(f64, Rect, u8),
    /// Screenshot asked for at this time.
    Waiting(f64),
}

/// How long saving may take before it's given up.
const CAPTURE_TIMEOUT: f64 = 6.0;

pub struct ReplayView {
    data: Data,
    pub r: Replay,
    canon: HashMap<i64, i64>,
    images: Images,
    card: Rect,
    capture: Capture,
    saved: Option<Result<PathBuf, String>>,
    saved_tx: Sender<Result<PathBuf, String>>,
    saved_rx: Receiver<Result<PathBuf, String>>,
    pub stale: bool,
    /// Screenshots to open in the viewer, and which one.
    pub view_shot: Option<(Vec<PathBuf>, usize)>,
    /// The played games as a grid (else a timeline), and the months (or `GRID`) shown in full.
    games_grid: bool,
    more: HashSet<usize>,
}

/// Today's local day and the unix → local function.
fn clock() -> (i64, &'static dyn Fn(i64) -> i64) {
    (crate::stats_tab::day_of(gamut_core::local(gamut_core::now())), &gamut_core::local)
}

impl ReplayView {
    pub fn load(ctx: &egui::Context, lib: &Library, games: &[Game], shots: &[Shot]) -> ReplayView {
        let (saved_tx, saved_rx) = unbounded();
        let mut v = ReplayView {
            data: Data::default(),
            r: Replay::default(),
            canon: HashMap::new(),
            images: Images::new(ctx),
            card: Rect::NOTHING,
            capture: Capture::Idle,
            saved: None,
            saved_tx,
            saved_rx,
            stale: false,
            view_shot: None,
            games_grid: false,
            more: HashSet::new(),
        };
        v.reload(lib, games, shots, None);
        v
    }

    /// Reads everything again; keeps the chosen year.
    pub fn reload(&mut self, lib: &Library, games: &[Game], shots: &[Shot], year: Option<i64>) {
        self.data = Data::load(lib, shots);
        let folds = gamut_core::versions::Folds::new(&lib.versions().unwrap_or_default(), games);
        self.canon = games.iter().filter_map(|g| folds.get(g.id).and_then(|f| f.games.first()).map(|m| (g.id, *m))).collect();
        self.set_year(year, games);
        self.stale = false;
    }

    fn set_year(&mut self, year: Option<i64>, games: &[Game]) {
        let (today, off) = clock();
        let canon = |id: i64| self.canon.get(&id).copied().unwrap_or(id);
        self.r = Replay::build(&self.data, games, &canon, year, today, off);
    }
}

/// The game page behind a click.
type Open = Option<i64>;

pub fn show(ui: &mut Ui, v: &mut ReplayView, games: &[Game], thumbs: &mut ThumbCache, paths: &Paths, open: &mut Open) {
    v.images.poll(ui.ctx());
    if let Ok(r) = v.saved_rx.try_recv() {
        v.saved = Some(r);
        v.capture = Capture::Idle;
    }
    let names: HashMap<i64, &Game> = games.iter().map(|g| (g.id, g)).collect();

    let mut year = v.r.year;
    header(ui, &v.r, &mut year);
    if year != v.r.year {
        v.set_year(Some(year), games);
        v.saved = None;
    }
    let r = &v.r;
    for n in &r.notes {
        ui.label(theme::note(n));
    }
    if r.locked {
        card(ui, &format!("Your {} Replay opens on 1 December", r.year), "", 0.0, |ui| {
            empty(ui, "Keep playing: your year in games is put together at the end of the year.");
        });
        return;
    }
    if r.nothing {
        card(ui, "Nothing to replay", "", 0.0, |ui| empty(ui, "No play or achievements were recorded this year. Play something and it shows up here."));
        return;
    }
    ui.add_space(6.0);

    // The share card, and saving it.
    let (rect, ready) = summary(ui, r, &names, &mut v.images, paths);
    v.card = rect;
    ui.horizontal(|ui| {
        let busy = v.capture != Capture::Idle;
        if ui.add_enabled(!busy, egui::Button::new("Save as image")).on_hover_text("Saves the card above as a PNG in Pictures\\Gamut\\Replay").clicked() {
            v.capture = Capture::Scroll(ui.ctx().input(|i| i.time), Rect::NOTHING, 0);
            v.saved = None;
            ui.scroll_to_rect(rect.expand(12.0), Some(egui::Align::Center));
        }
        match &v.saved {
            Some(Ok(p)) => {
                ui.label(RichText::new(format!("Saved {}", p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())).color(TEXT_DIM()));
                if ui.small_button("Show in folder").clicked() {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
                }
            }
            Some(Err(e)) => _ = ui.label(RichText::new(e).color(theme::DANGER())),
            None if busy => _ = ui.label(RichText::new("Saving…").color(TEXT_DIM())),
            None => {}
        }
    });
    let now = ui.ctx().input(|i| i.time);
    if let Capture::Scroll(since, last, still) = v.capture {
        // Shot once the card is wholly on screen, loaded, and has stopped moving (the scroll animates).
        let still = if last == rect { still.saturating_add(1) } else { 0 };
        v.capture = Capture::Scroll(since, rect, still);
        if rect.height() > ui.clip_rect().height() || now - since > CAPTURE_TIMEOUT {
            v.capture = Capture::Idle;
            v.saved = Some(Err("Couldn't fit the card on screen: make the window taller and try again.".into()));
        } else if ready && still >= 2 && ui.clip_rect().contains_rect(rect) {
            v.capture = Capture::Waiting(now);
            let (tx, ctx, ppp, year) = (v.saved_tx.clone(), ui.ctx().clone(), ui.ctx().pixels_per_point(), r.year);
            ui.ctx().request_screenshot(move |img| {
                std::thread::spawn(move || {
                    let _ = tx.send(save_png(&img.region(&rect, Some(ppp)), year));
                    ctx.request_repaint();
                });
            });
        } else if !ui.clip_rect().contains_rect(rect) {
            ui.scroll_to_rect(rect.expand(12.0), Some(egui::Align::Center));
        }
        ui.ctx().request_repaint();
    }
    if let Capture::Waiting(asked) = v.capture {
        if now - asked > CAPTURE_TIMEOUT {
            v.capture = Capture::Idle;
            v.saved = Some(Err("The screenshot didn't arrive; try again.".into()));
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
    ui.add_space(GAP);

    // Top games.
    if !r.top.is_empty() {
        section(ui, "Your top games", "Where most of your year went");
        for (i, t) in r.top.iter().enumerate() {
            if let Some(g) = names.get(&t.id) {
                top_game(ui, i, t, g, &mut v.images, paths, open);
            }
        }
    }

    // Every game played.
    if !r.played.is_empty() {
        let unknown = r.played.iter().filter(|p| p.no_time.is_some()).count();
        let about = if unknown > 0 {
            format!("{} with playtime, {} more without (\"?\")", plural((r.played.len() - unknown) as i64, "game"), unknown)
        } else {
            format!("{} in all", plural(r.played.len() as i64, "game"))
        };
        section(ui, &format!("Explore the games you played in {}", r.year), &about);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut v.games_grid, false, "Timeline");
            ui.selectable_value(&mut v.games_grid, true, "Grid");
        });
        ui.add_space(10.0);
        if v.games_grid {
            played_grid(ui, r, &names, thumbs, &mut v.more, open);
        } else {
            timeline(ui, r, &names, thumbs, &mut v.more, open);
        }
        ui.add_space(GAP);
    }

    // Months.
    card(ui, "Your playtime by month", &format!("{} in all; hover a month for its games", hours(r.minutes)), 0.0, |ui| {
        months(ui, r, &names);
    });

    // Habits and streak: only from recorded sessions.
    if r.recorded {
    pair(ui, "replay_when", ["When you play", "Your longest daily streak"], [if r.week_rough { "By weekday and hour; Steam's times are approximate" } else { "By weekday and hour" }, ""], |ui, i| {
        if i == 0 {
            if !r.habit.0.is_empty() {
                ui.label(RichText::new(&r.habit.0).font(theme::bold(theme::body() + 8.0)).color(TEXT()));
                ui.label(RichText::new(&r.habit.1).color(TEXT_DIM()));
                ui.add_space(8.0);
            }
            week(ui, &r.week);
        } else {
            match &r.streak {
                Some(s) => {
                    ui.label(RichText::new(plural(s.days, "day")).font(theme::bold(theme::body() + 14.0)).color(ACCENT()));
                    ui.label(RichText::new(format!("{} – {}, playing {}", date(s.first), date(s.first + s.days - 1), plural(s.games.len() as i64, "game"))).color(TEXT_DIM()));
                    ui.add_space(8.0);
                    let list: Vec<CardItem> = s.games.iter().map(|g| CardItem { id: *g, badge: String::new(), lines: Default::default() }).collect();
                    game_grid(ui, &list, &names, thumbs, open);
                }
                None => empty(ui, "No play recorded this year."),
            }
        }
    });
    }

    // Achievements.
    card(ui, "Achievements", "", 0.0, |ui| {
        let mut tiles = vec![
            crate::stats_tab::tile("Unlocked", num(r.unlocked as i64), String::new(), "Achievements unlocked this year"),
            crate::stats_tab::tile("Rare", num(r.rare as i64), "Fewer than 10% of players".into(), "Unlocked by fewer than 10% of players"),
            crate::stats_tab::tile("Sets completed", num(r.sets.len() as i64), String::new(), "Games with every achievement, the last one this year"),
        ];
        if let Some((d, n)) = r.best_day {
            tiles.push(crate::stats_tab::tile("Best day", num(n as i64), date(d), "Most achievements in one day"));
        }
        crate::stats_tab::tiles(ui, &tiles);
        if r.unlocked == 0 {
            return empty(ui, "None this year.");
        }
        ui.add_space(8.0);
        crate::stats_tab::columns(ui, 32.0, |ui, i| {
            if i == 0 {
                ui.label(RichText::new("Your rarest").strong());
                for a in &r.rarest {
                    let g = names.get(&a.game).map_or("", |g| g.name.as_str());
                    rare_row(ui, a, g, open);
                }
            } else {
                ui.label(RichText::new("Completed sets").strong());
                if r.sets.is_empty() {
                    ui.label(theme::note("None this year."));
                }
                let list: Vec<CardItem> = r.sets.iter().map(|(g, n, d)| CardItem { id: *g, badge: "100%".into(), lines: [plural(*n, "achievement"), date(*d)] }).collect();
                game_grid(ui, &list, &names, thumbs, open);
            }
        });
    });

    // What you play.
    pair(ui, "replay_what", ["New, recent and classic", "You are what you play"], ["By release year", "Genres you spent the most time in"], |ui, i| {
        if i == 0 {
            ages(ui, r);
        } else if r.genres.len() < 3 {
            empty(ui, "Not enough genres known yet.");
        } else {
            radar(ui, &r.genres);
        }
    });
    pair(ui, "replay_where", ["Platforms", "Stores"], ["Playtime this year", "Playtime this year"], |ui, i| {
        let rows = if i == 0 { &r.platforms } else { &r.stores };
        if rows.is_empty() {
            empty(ui, "Nothing played this year.");
        } else {
            hbars(ui, rows, rows[0].value, open);
        }
    });

    if let Some(d) = &r.deck {
        card(ui, "On the Steam Deck", "Recorded by Gamut Recorder", 0.0, |ui| {
            heading(ui, &format!("{} on the Deck · {} of your play this year", hours(d.minutes), crate::replay::pct_text(d.share)));
            ui.label(theme::note(&format!("{} on {}", plural(d.sessions as i64, "session"), plural(d.days as i64, "day"))));
            let list: Vec<CardItem> = d.games.iter().take(12).map(|(g, m)| CardItem { id: *g, badge: String::new(), lines: [hours(*m), String::new()] }).collect();
            game_grid(ui, &list, &names, thumbs, open);
        });
    }

    // Backlog.
    card(ui, "Your backlog", "", 0.0, |ui| {
        heading(ui, &format!("Finished this year: {}", r.finished.len()));
        if r.finished.is_empty() {
            ui.label(theme::note("No game was marked Beaten or Completed this year."));
        }
        let list: Vec<CardItem> = r
            .finished
            .iter()
            .map(|f| CardItem { id: f.id, badge: f.status.clone(), lines: [if f.approx { format!("~ {}", date(f.day)) } else { date(f.day) }, f.hltb.clone().unwrap_or_default()] })
            .collect();
        game_grid(ui, &list, &names, thumbs, open);
        if r.finished.iter().any(|f| f.approx) {
            ui.label(theme::note("~ Dated by the last play or unlock: Gamut didn't record status changes yet then."));
        }
        if !r.backlog.is_empty() {
            ui.add_space(14.0);
            heading(ui, &format!("Finally started: {}", plural(r.backlog.len() as i64, "game")));
            ui.label(theme::note("First played this year, owned since before"));
            let list: Vec<CardItem> = r.backlog.iter().map(|m| CardItem { id: m.id, badge: String::new(), lines: [m.text.clone(), String::new()] }).collect();
            game_grid(ui, &list, &names, thumbs, open);
        }
        if r.unplayed.0 > 0 {
            ui.add_space(14.0);
            heading(ui, &format!("Added this year, not played yet: {}", plural(r.unplayed.0 as i64, "game")));
            let list: Vec<CardItem> = r.unplayed.1.iter().map(|id| CardItem { id: *id, badge: String::new(), lines: Default::default() }).collect();
            game_grid(ui, &list, &names, thumbs, open);
        }
    });

    // Moments.
    let mut moments: Vec<MomentCard> = Vec::new();
    if let Some(b) = &r.biggest {
        moments.push(MomentCard { label: "BIGGEST SESSION", title: names.get(&b.id).map_or(String::new(), |g| g.name.clone()), text: b.text.clone(), game: b.id });
    }
    if let Some((name, m, gs)) = &r.series {
        moments.push(MomentCard { label: "SERIES OF THE YEAR", title: name.clone(), text: format!("{} across {}", hours(*m), plural(gs.len() as i64, "game")), game: gs[0] });
    }
    for m in &r.one_sitting {
        moments.push(MomentCard { label: "ONE AND DONE", title: names.get(&m.id).map_or(String::new(), |g| g.name.clone()), text: m.text.clone(), game: m.id });
    }
    for m in &r.returned {
        moments.push(MomentCard { label: "WELCOME BACK", title: names.get(&m.id).map_or(String::new(), |g| g.name.clone()), text: m.text.clone(), game: m.id });
    }
    if !moments.is_empty() {
        section(ui, "Moments", "");
        moment_cards(ui, &moments, &names, &mut v.images, paths, open);
    }

    // Screenshots.
    if !r.shots.is_empty() {
        card(ui, "Your year in screenshots", &format!("{} taken this year", plural(r.shot_count as i64, "screenshot")), 0.0, |ui| {
            if let Some(i) = collage(ui, &r.shots, &mut v.images, &names) {
                v.view_shot = Some((r.shots.iter().map(|s| s.path.clone()).collect(), i));
            }
        });
    }

    // Against last year.
    if !r.compare.is_empty() {
        card(ui, &format!("{} against {}", r.year, r.year - 1), "", 0.0, |ui| compare(ui, r));
    }

    ui.add_space(GAP);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(format!("Thanks for playing in {}.", r.year)).font(theme::bold(theme::body() + 10.0)).color(TEXT()));
        ui.label(RichText::new("Gamut Replay").color(TEXT_DIM()));
    });
}

/// Saves the card to `Pictures\Gamut\Replay\Gamut Replay <year>.png`.
fn save_png(img: &ColorImage, year: i64) -> Result<PathBuf, String> {
    let dir = gamut_core::screenshots::root().join("Replay");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    let path = dir.join(format!("Gamut Replay {year}.png"));
    let [w, h] = img.size;
    let rgba = image::RgbaImage::from_raw(w as u32, h as u32, img.as_raw().to_vec()).ok_or("Couldn't read the image")?;
    rgba.save(&path).map_err(|e| format!("Couldn't save it: {e}"))?;
    log::info!("replay: saved {}", path.display());
    Ok(path)
}

/// Big title and the year picker.
fn header(ui: &mut Ui, r: &Replay, year: &mut i64) {
    let h = 190.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    gradient(ui, rect, ACCENT().gamma_multiply(0.55), CARD(), 12.0);
    let p = ui.painter();
    p.text(rect.left_top() + vec2(28.0, 26.0), Align2::LEFT_TOP, "Your year in games", theme::bold(theme::body() + 6.0), ACCENT().lerp_to_gamma(Color32::WHITE, 0.55));
    p.text(rect.left_top() + vec2(26.0, 58.0), Align2::LEFT_TOP, format!("GAMUT REPLAY {}", r.year), theme::bold(64.0), Color32::WHITE);
    let sub = if r.minutes > 0.0 { format!("{} of play, {} games", hours(r.minutes), r.big.get(1).map_or("0".into(), |b| b.value.clone())) } else { String::new() };
    p.text(rect.left_top() + vec2(28.0, 140.0), Align2::LEFT_TOP, sub, FontId::proportional(theme::body() + 3.0), Color32::from_white_alpha(220));
    // Year picker on the right.
    let picker = Rect::from_min_size(rect.right_top() + vec2(-440.0, 20.0), vec2(420.0, 30.0));
    // A child Ui, so the parent's cursor stays below the header.
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(picker).layout(egui::Layout::right_to_left(egui::Align::Center)));
    for y in r.years.iter().take(6) {
        child.selectable_value(year, *y, y.to_string());
    }
    // Older years (from achievements) in a menu.
    if r.years.len() > 6 {
        let text = if r.years.iter().skip(6).any(|y| y == year) { year.to_string() } else { "Older".into() };
        egui::ComboBox::from_id_salt("replay_older_years").selected_text(text).width(80.0).show_ui(&mut child, |ui| {
            for y in r.years.iter().skip(6) {
                ui.selectable_value(year, *y, y.to_string());
            }
        });
    }
    ui.add_space(8.0);
}

/// A vertical gradient filling a rounded-looking rect.
fn gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32, radius: f32) {
    ui.painter().rect_filled(rect, radius, bottom);
    let inner = rect.shrink2(vec2(0.0, radius));
    let mut m = Mesh::default();
    let i = m.vertices.len() as u32;
    m.colored_vertex(inner.left_top(), top);
    m.colored_vertex(inner.right_top(), top.gamma_multiply(0.6));
    m.colored_vertex(inner.right_bottom(), bottom);
    m.colored_vertex(inner.left_bottom(), bottom);
    m.add_triangle(i, i + 1, i + 2);
    m.add_triangle(i, i + 2, i + 3);
    ui.painter().rect_filled(Rect::from_min_max(rect.min, pos2(rect.right(), inner.top())), egui::CornerRadius { nw: radius as u8, ne: radius as u8, sw: 0, se: 0 }, top.lerp_to_gamma(top.gamma_multiply(0.6), 0.5));
    ui.painter().add(Shape::mesh(m));
}

fn section(ui: &mut Ui, title: &str, about: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).font(theme::bold(theme::body() + 10.0)).color(TEXT()));
    if !about.is_empty() {
        ui.label(RichText::new(about).color(TEXT_DIM()));
    }
    ui.add_space(4.0);
}

/// The card that's saved as an image: big numbers, the top 5, the habit.
/// Also returns whether its covers have loaded.
fn summary(ui: &mut Ui, r: &Replay, names: &HashMap<i64, &Game>, images: &mut Images, paths: &Paths) -> (Rect, bool) {
    let w = ui.available_width().min(980.0);
    let h = (w * 0.56).max(420.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let ppp = ui.ctx().pixels_per_point();
    let rect = Rect::from_min_size(egui::emath::GuiRounding::round_to_pixels(rect.min, ppp), rect.size());
    gradient(ui, rect, ACCENT().gamma_multiply(0.42), theme::BG(), 14.0);
    // The year's most played game behind it, darkened so the numbers read.
    let mut ready = true;
    if let Some(g) = r.top.first().and_then(|t| names.get(&t.id)).filter(|g| g.has_hero || g.has_cover) {
        let path = if g.has_hero { paths.hero(g.id) } else { paths.cover(g.id) };
        match images.get(path.clone(), 1600, None) {
            Some(tex) => {
                paint_cropped(ui, &tex, rect, 14, 0.3);
                egui::Image::from_texture(&shade_tex(ui.ctx())).corner_radius(14).paint_at(ui, rect);
                ui.painter().rect_filled(rect, 14.0, Color32::from_black_alpha(70));
                egui::Image::from_texture(&fade_tex(ui.ctx())).corner_radius(14).paint_at(ui, rect);
            }
            None => ready &= images.failed(&path, 1600),
        }
    }
    ui.painter().rect_stroke(rect, 14.0, Stroke::new(1.0, theme::edge()), egui::StrokeKind::Inside);
    let p = ui.painter();
    let pad = 30.0;
    let left = rect.left() + pad;
    p.text(pos2(left, rect.top() + pad), Align2::LEFT_TOP, "GAMUT REPLAY", theme::bold(18.0), ACCENT().lerp_to_gamma(Color32::WHITE, 0.5));
    p.text(pos2(left, rect.top() + pad + 22.0), Align2::LEFT_TOP, r.year.to_string(), theme::bold(54.0), Color32::WHITE);
    // 3 × 2 numbers.
    let grid_top = rect.top() + pad + 96.0;
    let cell = vec2((w * 0.5 - pad) / 3.0, 74.0);
    for (i, b) in r.big.iter().enumerate() {
        let at = pos2(left + cell.x * (i % 3) as f32, grid_top + cell.y * (i / 3) as f32);
        let value = fit(ui, &b.value, theme::bold(30.0), Color32::WHITE, cell.x - 8.0);
        p.galley(at, value, Color32::WHITE);
        p.text(at + vec2(0.0, 36.0), Align2::LEFT_TOP, b.label, FontId::proportional(13.0), Color32::from_white_alpha(200));
        if !b.note.is_empty() {
            let note = fit(ui, &b.note, FontId::proportional(11.0), Color32::from_white_alpha(150), cell.x - 8.0);
            p.galley(at + vec2(0.0, 53.0), note, Color32::from_white_alpha(150));
        }
    }
    // Habit and top platform.
    let foot = rect.bottom() - pad - 40.0;
    if !r.habit.0.is_empty() {
        p.text(pos2(left, foot), Align2::LEFT_TOP, &r.habit.0, theme::bold(20.0), ACCENT().lerp_to_gamma(Color32::WHITE, 0.4));
    }
    if let Some(pl) = r.platforms.first() {
        p.text(pos2(left, foot + 26.0), Align2::LEFT_TOP, format!("Mostly on {}", pl.label), FontId::proportional(13.0), Color32::from_white_alpha(190));
    }
    // Top 5 covers on the right, the first bigger.
    let area = Rect::from_min_max(pos2(rect.center().x + 10.0, rect.top() + pad), pos2(rect.right() - pad, rect.bottom() - pad));
    p.text(area.left_top(), Align2::LEFT_TOP, "Top games", theme::bold(14.0), Color32::from_white_alpha(210));
    let cw = ((area.width() - 3.0 * 10.0) / 4.0).min(110.0);
    let big = vec2(cw * 2.0 + 10.0, (cw * 2.0 + 10.0) * 1.5).min(vec2(f32::MAX, area.height() - 30.0));
    let big = vec2(big.y / 1.5, big.y);
    let top = area.top() + 24.0;
    let mut slot = |i: usize, r0: Rect| {
        let Some(t) = r.top.get(i) else { return };
        let Some(g) = names.get(&t.id) else { return };
        // Decoded at the drawn size, so the saved image is sharp.
        let px = ((r0.width() * ui.ctx().pixels_per_point()) as u32).div_ceil(64) * 64;
        match g.has_cover.then(|| images.get(paths.cover(g.id), px, None)).flatten() {
            Some(tex) => egui::Image::from_texture(&tex).corner_radius(6).paint_at(ui, r0),
            None => {
                ready &= !g.has_cover || images.failed(&paths.cover(g.id), px);
                ui.painter().rect_filled(r0, 6.0, CARD_HI());
            }
        }
        let tag = Rect::from_min_size(r0.left_bottom() - vec2(0.0, 22.0), vec2(r0.width(), 22.0));
        ui.painter().rect_filled(tag, egui::CornerRadius { nw: 0, ne: 0, sw: 6, se: 6 }, Color32::from_black_alpha(170));
        ui.painter().text(tag.center(), Align2::CENTER_CENTER, format!("#{} · {}", i + 1, pct_text(t.share)), theme::bold(12.0), Color32::WHITE);
    };
    slot(0, Rect::from_min_size(pos2(area.left(), top), big));
    let small = vec2((area.right() - area.left() - big.x - 10.0 - 10.0) / 2.0, 0.0);
    let small = vec2(small.x.min((big.y - 10.0) / 2.0 / 1.5), 0.0);
    let small = vec2(small.x, small.x * 1.5);
    for i in 1..5 {
        let (c, row) = ((i - 1) % 2, (i - 1) / 2);
        let at = pos2(area.left() + big.x + 10.0 + (small.x + 10.0) * c as f32, top + (small.y + 10.0) * row as f32);
        slot(i, Rect::from_min_size(at, small));
    }
    if let Some(t) = r.top.first().and_then(|t| names.get(&t.id)) {
        let name = fit(ui, &t.name, theme::bold(16.0), Color32::WHITE, area.width());
        ui.painter().galley(pos2(area.left(), top + big.y + 8.0), name, Color32::WHITE);
    }
    (rect, ready)
}

/// One top game: its banner, numbers and months.
fn top_game(ui: &mut Ui, i: usize, t: &TopGame, g: &Game, images: &mut Images, paths: &Paths, open: &mut Open) {
    let h = if i == 0 { 300.0 } else { 230.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if !ui.is_rect_visible(rect) {
        ui.add_space(GAP - 8.0);
        return;
    }
    art(ui, images, paths, g, rect, 12);
    if resp.hovered() {
        ui.painter().rect_stroke(rect, 12.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Inside);
    }
    let p = ui.painter();
    let x = rect.left() + 28.0;
    p.text(pos2(x, rect.top() + 22.0), Align2::LEFT_TOP, format!("#{}", i + 1), theme::bold(22.0), ACCENT().lerp_to_gamma(Color32::WHITE, 0.3));
    let title = fit(ui, &g.name, theme::bold(if i == 0 { 40.0 } else { 32.0 }), Color32::WHITE, rect.width() * 0.62);
    let title_h = title.size().y;
    crate::tint::title_shadow(ui, pos2(x, rect.top() + 52.0), &title);
    ui.painter().galley(pos2(x, rect.top() + 52.0), title, Color32::WHITE);
    ui.painter().text(pos2(x, rect.top() + 58.0 + title_h), Align2::LEFT_TOP, &t.line, FontId::proportional(theme::body() + 2.0), Color32::from_white_alpha(225));
    // Numbers.
    let stats = [
        (pct_text(t.share), "of your playtime".to_string()),
        (if t.estimated > 0.0 { format!("~{}", hours(t.minutes)) } else { hours(t.minutes) }, if t.estimated > 0.0 { "played, estimated".to_string() } else { "played".into() }),
        (num(t.sessions as i64), "sessions".into()),
        (hours(t.longest as f32), "longest session".into()),
        (plural(t.streak, "day"), "streak".into()),
        (num(t.unlocks as i64), "achievements".into()),
    ];
    // Estimated play has no sessions to count.
    let skip = |l: &str| (l == "achievements" && t.unlocks == 0) || (t.sessions == 0 && matches!(l, "sessions" | "longest session" | "streak"));
    let y = rect.bottom() - 70.0;
    let mut sx = x;
    for (v, l) in stats.iter().filter(|s| !skip(&s.1)) {
        let vg = ui.painter().layout_no_wrap(v.clone(), theme::bold(24.0), Color32::WHITE);
        let lg = ui.painter().layout_no_wrap(l.clone(), FontId::proportional(12.0), Color32::from_white_alpha(200));
        let w = vg.size().x.max(lg.size().x);
        if sx + w > rect.center().x + 120.0 {
            break;
        }
        ui.painter().galley(pos2(sx, y), vg, Color32::WHITE);
        ui.painter().galley(pos2(sx, y + 30.0), lg, Color32::WHITE);
        sx += w + 30.0;
    }
    // Months on the right.
    let chart = Rect::from_min_max(pos2(rect.right() - 380.0, rect.bottom() - 120.0), pos2(rect.right() - 24.0, rect.bottom() - 34.0));
    if rect.width() > 900.0 {
        let p = ui.painter();
        let slot = chart.width() / 12.0;
        let peak = t.months.iter().copied().fold(0.0, f32::max).max(1.0);
        for (m, v) in t.months.iter().enumerate() {
            let cx = chart.left() + slot * (m as f32 + 0.5);
            let bh = if *v > 0.0 { (chart.height() * v / peak).max(3.0) } else { 2.0 };
            let col = if *v > 0.0 { ACCENT().lerp_to_gamma(Color32::WHITE, 0.15) } else { Color32::from_white_alpha(50) };
            p.rect_filled(Rect::from_min_max(pos2(cx - slot * 0.3, chart.bottom() - bh), pos2(cx + slot * 0.3, chart.bottom())), 2.0, col);
            p.text(pos2(cx, chart.bottom() + 4.0), Align2::CENTER_TOP, MONTHS[m], FontId::proportional(11.0), Color32::from_white_alpha(190));
        }
        p.text(chart.left_top() - vec2(0.0, 18.0), Align2::LEFT_TOP, format!("First played this year: {}", date(t.first_day)), FontId::proportional(12.0), Color32::from_white_alpha(200));
    }
    let tip = format!("{}\n{} · {} of your year\nClick to open", g.name, hours(t.minutes), pct_text(t.share));
    if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *open = Some(g.id);
    }
    ui.add_space(GAP - 8.0);
}

/// Stacked bars per month: the top games in their colors, the rest gray.
fn months(ui: &mut Ui, r: &Replay, names: &HashMap<i64, &Game>) {
    let small = FontId::proportional(theme::body() - 1.5);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 230.0), Sense::hover());
    let plot = Rect::from_min_max(rect.left_top() + vec2(10.0, 10.0), rect.right_bottom() - vec2(10.0, 24.0));
    let max = r.months.iter().map(|m| m.total).fold(0.0, f32::max).max(1.0);
    let slot = plot.width() / 12.0;
    let bw = (slot * 0.6).min(46.0);
    let mut tip = None;
    for (i, m) in r.months.iter().enumerate() {
        let cx = plot.left() + slot * (i as f32 + 0.5);
        let mut y = plot.bottom();
        for (k, v) in &m.parts {
            let h = plot.height() * v / max;
            // A 2 px gap between segments.
            let seg = Rect::from_min_max(pos2(cx - bw / 2.0, y - h + 1.0), pos2(cx + bw / 2.0, y - 1.0));
            if seg.height() > 0.5 {
                ui.painter().rect_filled(seg, 2.0, series_color(*k));
            }
            y -= h;
        }
        if m.total > 0.0 {
            ui.painter().text(pos2(cx, y - 4.0), Align2::CENTER_BOTTOM, hours(m.total), small.clone(), TEXT_DIM());
        }
        ui.painter().text(pos2(cx, plot.bottom() + 6.0), Align2::CENTER_TOP, MONTHS[i], small.clone(), TEXT_DIM());
        let col = Rect::from_min_max(pos2(cx - slot / 2.0, plot.top()), pos2(cx + slot / 2.0, plot.bottom()));
        if resp.hover_pos().is_some_and(|p| col.contains(p)) {
            tip = Some(m.tip.clone());
        }
    }
    if let Some(t) = tip {
        resp.on_hover_text_at_pointer(t);
    }
    // Legend.
    ui.horizontal_wrapped(|ui| {
        for (i, t) in r.top.iter().enumerate() {
            swatch(ui, series_color(Some(i)));
            ui.label(RichText::new(names.get(&t.id).map_or("", |g| g.name.as_str())).color(TEXT_DIM()));
            ui.add_space(8.0);
        }
        swatch(ui, series_color(None));
        ui.label(RichText::new("Other games").color(TEXT_DIM()));
    });
}

fn swatch(ui: &mut Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    ui.painter().rect_filled(r, 3.0, c);
}

/// A ring of new / recent / classic playtime with the shares beside it.
fn ages(ui: &mut Ui, r: &Replay) {
    let known: f32 = r.ages[..3].iter().sum();
    if known <= 0.0 {
        return empty(ui, "No release dates known for what you played.");
    }
    let labels = [
        (format!("New releases ({})", r.year), ACCENT()),
        (format!("Recent ({}–{})", r.year - 7, r.year - 1), SERIES[0]),
        (format!("Classics (before {})", r.year - 7), SERIES[1]),
    ];
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(170.0, 170.0), Sense::hover());
        let c = rect.center();
        let mut a = -std::f32::consts::FRAC_PI_2;
        for (i, v) in r.ages[..3].iter().enumerate() {
            let sweep = std::f32::consts::TAU * v / known;
            ring(ui, c, 78.0, 48.0, a, a + sweep, labels[i].1);
            a += sweep;
        }
        ui.vertical(|ui| {
            ui.add_space(20.0);
            for (i, (l, col)) in labels.iter().enumerate() {
                ui.horizontal(|ui| {
                    swatch(ui, *col);
                    ui.label(RichText::new(pct_text(r.ages[i] * 100.0 / known)).font(theme::bold(theme::body() + 6.0)));
                    ui.label(RichText::new(l).color(TEXT_DIM()));
                });
            }
            if r.ages[3] > 0.0 {
                ui.label(theme::note(&format!("{} in games with no release date", hours(r.ages[3]))));
            }
        });
    });
}

/// A thick arc from `a` to `b` (radians).
fn ring(ui: &Ui, c: egui::Pos2, outer: f32, inner: f32, a: f32, b: f32, color: Color32) {
    if b - a <= 0.0 {
        return;
    }
    let steps = ((b - a) * 40.0).ceil().max(2.0) as usize;
    let mut m = Mesh::default();
    for s in 0..=steps {
        let t = a + (b - a) * s as f32 / steps as f32;
        let d = vec2(t.cos(), t.sin());
        m.colored_vertex(c + d * outer, color);
        m.colored_vertex(c + d * inner, color);
        if s > 0 {
            let n = (s * 2) as u32;
            m.add_triangle(n - 2, n - 1, n);
            m.add_triangle(n - 1, n + 1, n);
        }
    }
    ui.painter().add(Shape::mesh(m));
}

/// Spider graph of up to 6 genres.
fn radar(ui: &mut Ui, genres: &[(String, f32)]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 260.0), Sense::hover());
    let c = rect.center();
    let rad = 90.0;
    let n = genres.len();
    let max = genres.iter().map(|g| g.1).fold(0.0, f32::max).max(1.0);
    let dir = |i: usize| {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / n as f32;
        vec2(a.cos(), a.sin())
    };
    let grid = TEXT_DIM().gamma_multiply(0.35);
    for k in 1..=3 {
        let pts: Vec<_> = (0..n).map(|i| c + dir(i) * rad * k as f32 / 3.0).collect();
        ui.painter().add(Shape::closed_line(pts, Stroke::new(1.0, grid)));
    }
    for i in 0..n {
        ui.painter().line_segment([c, c + dir(i) * rad], Stroke::new(1.0, grid));
    }
    let pts: Vec<_> = genres.iter().enumerate().map(|(i, g)| c + dir(i) * rad * (g.1 / max).max(0.06)).collect();
    // A star shape isn't convex: fan from the center.
    let fill = ACCENT().gamma_multiply(0.45);
    let mut m = Mesh::default();
    m.colored_vertex(c, fill);
    for p in &pts {
        m.colored_vertex(*p, fill);
    }
    for i in 0..n as u32 {
        m.add_triangle(0, 1 + i, 1 + (i + 1) % n as u32);
    }
    ui.painter().add(Shape::mesh(m));
    ui.painter().add(Shape::closed_line(pts, Stroke::new(2.0, ACCENT())));
    for (i, g) in genres.iter().enumerate() {
        let d = dir(i);
        let at = c + d * (rad + 14.0);
        let align = if d.x > 0.3 { Align2::LEFT_CENTER } else if d.x < -0.3 { Align2::RIGHT_CENTER } else if d.y < 0.0 { Align2::CENTER_BOTTOM } else { Align2::CENTER_TOP };
        ui.painter().text(at, align, format!("{} · {}", g.0, hours(g.1)), FontId::proportional(theme::body() - 1.0), TEXT());
    }
}

/// The year's screenshots: one big with two beside it, then rows of three. Returns the one clicked.
fn collage(ui: &mut Ui, shots: &[Shot], images: &mut Images, names: &HashMap<i64, &Game>) -> Option<usize> {
    let gap = 10.0;
    let avail = ui.available_width();
    let mut clicked = None;
    let mut rest = 0;
    if shots.len() >= 3 && avail > 560.0 {
        let big_w = ((avail - gap) * 2.0 / 3.0).floor();
        let h = big_w * 9.0 / 16.0;
        let (block, _) = ui.allocate_exact_size(vec2(avail, h), Sense::hover());
        let side = Rect::from_min_max(pos2(block.left() + big_w + gap, block.top()), block.right_bottom());
        let half = (h - gap) / 2.0;
        let rects = [
            Rect::from_min_size(block.min, vec2(big_w, h)),
            Rect::from_min_size(side.min, vec2(side.width(), half)),
            Rect::from_min_size(side.min + vec2(0.0, half + gap), vec2(side.width(), half)),
        ];
        for (i, r) in rects.into_iter().enumerate() {
            if shot_tile(ui, r, &shots[i], i == 0, images, names) {
                clicked = Some(i);
            }
        }
        ui.add_space(gap - ui.spacing().item_spacing.y);
        rest = 3;
    }
    let cols = if avail > 560.0 { 3 } else { 2 };
    let w = ((avail - gap * (cols - 1) as f32) / cols as f32).floor();
    for (row, chunk) in shots[rest..].chunks(cols).enumerate() {
        let (block, _) = ui.allocate_exact_size(vec2(avail, w * 9.0 / 16.0), Sense::hover());
        for (c, s) in chunk.iter().enumerate() {
            let r = Rect::from_min_size(block.min + vec2((w + gap) * c as f32, 0.0), vec2(w, block.height()));
            if shot_tile(ui, r, s, false, images, names) {
                clicked = Some(rest + row * cols + c);
            }
        }
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
    clicked
}

/// One screenshot, cropped to fill, with its game and date on a dark fade. True when clicked.
fn shot_tile(ui: &mut Ui, r: Rect, s: &Shot, big: bool, images: &mut Images, names: &HashMap<i64, &Game>) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(("replay_shot", &s.path)), Sense::click());
    if !ui.is_rect_visible(r) {
        return false;
    }
    let px = ((r.width() * ui.ctx().pixels_per_point()) as u32).div_ceil(240) * 240;
    match images.get(s.path.clone(), px, s.thumb.clone()) {
        Some(t) => paint_cropped(ui, &t, r, 8, 0.5),
        None => _ = ui.painter().rect_filled(r, 8.0, CARD_HI()),
    }
    let cap = Rect::from_min_max(pos2(r.left(), r.bottom() - r.height().min(if big { 120.0 } else { 70.0 })), r.right_bottom());
    egui::Image::from_texture(&fade_tex(ui.ctx())).corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 }).paint_at(ui, cap);
    let name = names.get(&s.game_id).map_or("", |g| g.name.as_str());
    let title = fit(ui, name, theme::bold(if big { 18.0 } else { 13.0 }), Color32::WHITE, r.width() - 24.0);
    let y = r.bottom() - 12.0 - title.size().y - 16.0;
    ui.painter().galley(pos2(r.left() + 12.0, y), title, Color32::WHITE);
    ui.painter().text(pos2(r.left() + 12.0, r.bottom() - 12.0), Align2::LEFT_BOTTOM, crate::util::date(s.taken), FontId::proportional(11.0), Color32::from_white_alpha(200));
    if resp.hovered() {
        ui.painter().rect_stroke(r, 8.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Inside);
    }
    resp.on_hover_text("Open in the viewer").on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Paints `tex` filling `r`, cropped; `y` places the crop (0 top, 0.5 middle).
fn paint_cropped(ui: &Ui, tex: &TextureHandle, r: Rect, radius: u8, y: f32) {
    let (iw, ih) = (tex.size()[0] as f32, tex.size()[1] as f32);
    let scale = (r.width() / iw).max(r.height() / ih);
    let (uw, uh) = (r.width() / (iw * scale), r.height() / (ih * scale));
    let uv = Rect::from_min_size(pos2((1.0 - uw) / 2.0, (1.0 - uh) * y), vec2(uw, uh));
    egui::Image::from_texture(tex).uv(uv).corner_radius(radius).paint_at(ui, r);
}

/// A 1-pixel ramp, cached: black from `from` to `to` alpha along x (or y).
fn ramp(ctx: &egui::Context, name: &'static str, vertical: bool, alpha: impl Fn(f32) -> f32) -> TextureHandle {
    let id = egui::Id::unique(name);
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return t;
    }
    let px: Vec<Color32> = (0..256).map(|i| Color32::from_black_alpha(alpha(i as f32 / 255.0).round() as u8)).collect();
    let t = ctx.load_texture(name, ColorImage::new(if vertical { [1, 256] } else { [256, 1] }, px), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// Dark on the left (where the text is), light on the right.
fn shade_tex(ctx: &egui::Context) -> TextureHandle {
    ramp(ctx, "replay_shade", false, |t| if t < 0.5 { egui::lerp(220.0..=125.0, t * 2.0) } else { egui::lerp(125.0..=45.0, (t - 0.5) * 2.0) })
}

/// Clear at the top, dark at the bottom (captions).
fn fade_tex(ctx: &egui::Context) -> TextureHandle {
    ramp(ctx, "replay_fade", true, |t| 200.0 * t * t)
}

/// A game's banner (or cover) filling `rect`, with the shade over it; one decode size for every use.
fn art(ui: &Ui, images: &mut Images, paths: &Paths, g: &Game, rect: Rect, radius: u8) {
    ui.painter().rect_filled(rect, radius as f32, CARD_HI());
    if g.has_hero || g.has_cover {
        let path = if g.has_hero { paths.hero(g.id) } else { paths.cover(g.id) };
        if let Some(tex) = images.get(path, 1600, None) {
            paint_cropped(ui, &tex, rect, radius, 0.3);
        }
    }
    egui::Image::from_texture(&shade_tex(ui.ctx())).corner_radius(radius).paint_at(ui, rect);
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::bold(theme::body() + 4.0)).color(TEXT()));
    ui.add_space(6.0);
}

/// A game in a grid: its cover with a badge, then its name and two lines.
struct CardItem {
    id: i64,
    badge: String,
    lines: [String; 2],
}

/// Covers in rows, as many per row as fit.
fn game_grid(ui: &mut Ui, list: &[CardItem], names: &HashMap<i64, &Game>, thumbs: &mut ThumbCache, open: &mut Open) {
    const W: f32 = 124.0;
    let gap = 16.0;
    let b = theme::body();
    let per = (((ui.available_width() + gap) / (W + gap)).floor() as usize).max(1);
    let lines = list.iter().map(|c| c.lines.iter().filter(|l| !l.is_empty()).count()).max().unwrap_or(0);
    let h = W * 1.5 + 8.0 + b + 4.0 + lines as f32 * (b + 2.0) + 6.0;
    let ppp = ui.ctx().pixels_per_point();
    for row in list.chunks(per) {
        let (block, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        if !ui.is_rect_visible(block) {
            continue;
        }
        for (i, c) in row.iter().enumerate() {
            let Some(g) = names.get(&c.id) else { continue };
            let r = Rect::from_min_size(block.min + vec2((W + gap) * i as f32, 0.0), vec2(W, h));
            let resp = ui.interact(r, ui.scope_id().with(("replay_card", c.id, &c.lines[0])), Sense::click());
            let px = (W * ppp).round();
            let cover = Rect::from_min_size(egui::emath::GuiRounding::round_to_pixels(r.min, ppp), vec2(px, (px * 1.5).round()) / ppp);
            match thumbs.get(g.id, g.has_cover) {
                Some(t) => egui::Image::from_texture(t).corner_radius(6).paint_at(ui, cover),
                None => _ = ui.painter().rect_filled(cover, 6.0, CARD_HI()),
            }
            if !c.badge.is_empty() {
                let tag = Rect::from_min_size(cover.left_bottom() - vec2(0.0, 22.0), vec2(cover.width(), 22.0));
                ui.painter().rect_filled(tag, egui::CornerRadius { nw: 0, ne: 0, sw: 6, se: 6 }, Color32::from_black_alpha(185));
                ui.painter().text(tag.center(), Align2::CENTER_CENTER, &c.badge, theme::bold(12.0), Color32::WHITE);
            }
            if resp.hovered() {
                ui.painter().rect_stroke(cover, 6.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Outside);
            }
            let mut y = cover.bottom() + 8.0;
            let name = fit(ui, &g.name, theme::bold(b), TEXT(), W);
            let nh = name.size().y;
            ui.painter().galley(pos2(r.left(), y), name, TEXT());
            y += nh + 2.0;
            for l in c.lines.iter().filter(|l| !l.is_empty()) {
                let gl = fit(ui, l, FontId::proportional(b - 1.5), TEXT_DIM(), W);
                let lh = gl.size().y;
                ui.painter().galley(pos2(r.left(), y), gl, TEXT_DIM());
                y += lh + 2.0;
            }
            let tip = std::iter::once(g.name.as_str()).chain(std::iter::once(c.badge.as_str())).chain(c.lines.iter().map(String::as_str)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
            if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *open = Some(c.id);
            }
        }
    }
}

struct MomentCard {
    label: &'static str,
    title: String,
    text: String,
    game: i64,
}

/// Moments as banner cards, up to three per row.
fn moment_cards(ui: &mut Ui, list: &[MomentCard], names: &HashMap<i64, &Game>, images: &mut Images, paths: &Paths, open: &mut Open) {
    let gap = GAP;
    let avail = ui.available_width();
    let cols = if avail > 1000.0 { 3 } else if avail > 600.0 { 2 } else { 1 };
    let w = ((avail - gap * (cols - 1) as f32) / cols as f32).floor();
    let h = 180.0;
    for chunk in list.chunks(cols) {
        let (block, _) = ui.allocate_exact_size(vec2(avail, h), Sense::hover());
        for (c, m) in chunk.iter().enumerate() {
            let r = Rect::from_min_size(block.min + vec2((w + gap) * c as f32, 0.0), vec2(w, h));
            let resp = ui.interact(r, ui.scope_id().with(("replay_moment", m.label, m.game)), Sense::click());
            if !ui.is_rect_visible(r) {
                continue;
            }
            if let Some(g) = names.get(&m.game) {
                art(ui, images, paths, g, r, 12);
            }
            let x = r.left() + 20.0;
            ui.painter().text(pos2(x, r.top() + 18.0), Align2::LEFT_TOP, m.label, theme::bold(12.0), ACCENT().lerp_to_gamma(Color32::WHITE, 0.45));
            let title = fit(ui, &m.title, theme::bold(22.0), Color32::WHITE, w - 40.0);
            crate::tint::title_shadow(ui, pos2(x, r.bottom() - 66.0), &title);
            ui.painter().galley(pos2(x, r.bottom() - 66.0), title, Color32::WHITE);
            let text = fit(ui, &m.text, FontId::proportional(theme::body() + 1.0), Color32::from_white_alpha(225), w - 40.0);
            ui.painter().galley(pos2(x, r.bottom() - 34.0), text, Color32::WHITE);
            if resp.hovered() {
                ui.painter().rect_stroke(r, 12.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Inside);
            }
            if resp.on_hover_text(format!("{}\n{}", m.title, m.text)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *open = Some(m.game);
            }
        }
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
}

/// How many tiles a month (or the grid) shows before "Show more".
const MONTH_TILES: usize = 8;
const GRID_TILES: usize = 24;
/// `more` key for the grid.
const GRID: usize = usize::MAX;
const MONTHS_LONG: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Months down a dotted line, alternating sides when there's room, each with its games.
fn timeline(ui: &mut Ui, r: &Replay, names: &HashMap<i64, &Game>, thumbs: &mut ThumbCache, more: &mut HashSet<usize>, open: &mut Open) {
    let avail = ui.available_width();
    let two = avail >= 900.0;
    let left = ui.cursor().left();
    let line_x = if two { left + (avail / 2.0).round() } else { left + 8.0 };
    let side_w = if two { avail / 2.0 - 28.0 } else { avail - 36.0 };
    let top = ui.cursor().top();
    let line_col = ACCENT().lerp_to_gamma(Color32::WHITE, 0.25);
    for (k, (m, list)) in r.timeline.iter().enumerate() {
        let right = !two || k % 2 == 0;
        let x0 = if right { line_x + 22.0 } else { line_x - 22.0 - side_w };
        // Month name, underlined, with a tick to the line.
        let (row, _) = ui.allocate_exact_size(vec2(avail, 34.0), Sense::hover());
        let label = ui.painter().layout_no_wrap(MONTHS_LONG[*m].to_uppercase(), theme::bold(theme::body() + 3.0), TEXT());
        let lw = label.size().x;
        let lx = if right { x0 } else { x0 + side_w - lw };
        let ly = row.top() + 4.0;
        ui.painter().line_segment([pos2(lx, ly + label.size().y + 3.0), pos2(lx + lw, ly + label.size().y + 3.0)], Stroke::new(2.0, line_col));
        let tick_y = ly + label.size().y + 3.0;
        ui.painter().line_segment([pos2(line_x, tick_y), pos2(if right { lx } else { lx + lw }, tick_y)], Stroke::new(1.0, line_col.gamma_multiply(0.5)));
        ui.painter().galley(pos2(lx, ly), label, TEXT());
        let shown = if more.contains(m) { list.len() } else { list.len().min(MONTH_TILES) };
        tiles(ui, *m, &list[..shown], x0, side_w, 4, !right, r.year, names, thumbs, open);
        if list.len() > MONTH_TILES {
            let (b, _) = ui.allocate_exact_size(vec2(avail, 32.0), Sense::hover());
            let text = if more.contains(m) { "Show less".to_string() } else { format!("Show {} more", list.len() - MONTH_TILES) };
            let at = Rect::from_center_size(pos2(x0 + side_w / 2.0, b.center().y), vec2(130.0, 28.0));
            if ui.put(at, egui::Button::new(text)).clicked() && !more.remove(m) {
                more.insert(*m);
            }
        }
        ui.add_space(14.0);
    }
    // The line, dotted, behind it all.
    let bottom = ui.cursor().top();
    let mut y = top;
    while y < bottom {
        ui.painter().circle_filled(pos2(line_x, y), 1.6, line_col);
        y += 7.0;
    }
}

/// Every game played this year, most played first.
fn played_grid(ui: &mut Ui, r: &Replay, names: &HashMap<i64, &Game>, thumbs: &mut ThumbCache, more: &mut HashSet<usize>, open: &mut Open) {
    let avail = ui.available_width();
    let cols = ((avail + 10.0) / 160.0).floor().max(2.0) as usize;
    let shown = if more.contains(&GRID) { r.played.len() } else { r.played.len().min(GRID_TILES) };
    tiles(ui, GRID, &r.played[..shown], ui.cursor().left(), avail, cols, false, r.year, names, thumbs, open);
    if r.played.len() > GRID_TILES {
        let text = if more.contains(&GRID) { "Show less".to_string() } else { format!("Show {} more", r.played.len() - GRID_TILES) };
        ui.vertical_centered(|ui| {
            if ui.button(text).clicked() && !more.remove(&GRID) {
                more.insert(GRID);
            }
        });
    }
}

/// Covers in rows of `cols` within `x0..x0 + w` (right-aligned for the timeline's left side): a tag when first played
/// this year and the share at the bottom.
#[allow(clippy::too_many_arguments)]
fn tiles(ui: &mut Ui, salt: usize, list: &[crate::replay::Played], x0: f32, w: f32, cols: usize, align_right: bool, year: i64, names: &HashMap<i64, &Game>, thumbs: &mut ThumbCache, open: &mut Open) {
    let gap = 8.0;
    let ppp = ui.ctx().pixels_per_point();
    let tw = ((w - gap * (cols - 1) as f32) / cols as f32).min(190.0).floor();
    let th = (tw * 1.5).round();
    let avail = ui.available_width();
    for (ci, chunk) in list.chunks(cols).enumerate() {
        let (row, _) = ui.allocate_exact_size(vec2(avail, th + gap), Sense::hover());
        if !ui.is_rect_visible(row) {
            continue;
        }
        // The left side's short rows hug the line.
        let start = if align_right { x0 + w - (tw + gap) * chunk.len() as f32 + gap } else { x0 };
        for (i, p) in chunk.iter().enumerate() {
            let Some(g) = names.get(&p.id) else { continue };
            let r = Rect::from_min_size(egui::emath::GuiRounding::round_to_pixels(pos2(start + (tw + gap) * i as f32, row.top()), ppp), vec2(tw, th));
            let resp = ui.interact(r, ui.scope_id().with(("replay_played", salt, ci * cols + i)), Sense::click());
            match thumbs.get(g.id, g.has_cover) {
                Some(t) => egui::Image::from_texture(t).corner_radius(4).paint_at(ui, r),
                None => {
                    ui.painter().rect_filled(r, 4.0, CARD_HI());
                    let name = fit(ui, &g.name, theme::bold(13.0), TEXT_DIM(), r.width() - 12.0);
                    ui.painter().galley(r.center() - name.size() / 2.0, name, TEXT_DIM());
                }
            }
            if p.new {
                let t = ui.painter().layout_no_wrap(format!("FIRST PLAYED IN {year}"), theme::bold(10.0), Color32::WHITE);
                let tag = Rect::from_center_size(pos2(r.center().x, r.top() + 2.0 + 9.0), vec2((t.size().x + 14.0).min(r.width() - 6.0), 18.0));
                ui.painter().rect_filled(tag, 2.0, ACCENT());
                ui.painter().galley(tag.center() - t.size() / 2.0, t, Color32::WHITE);
            }
            let share = if p.no_time.is_some() {
                "?".to_string()
            } else if p.estimated {
                format!("~{}", pct_text(p.share))
            } else {
                pct_text(p.share)
            };
            let t = ui.painter().layout_no_wrap(share, theme::bold(12.5), Color32::from_gray(25));
            let pill = Rect::from_center_size(pos2(r.center().x, r.bottom() - 6.0 - 10.0), t.size() + vec2(14.0, 6.0));
            ui.painter().rect_filled(pill, 4.0, Color32::from_white_alpha(235));
            ui.painter().galley(pill.center() - t.size() / 2.0, t, Color32::from_gray(25));
            if resp.hovered() {
                ui.painter().rect_stroke(r, 4.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Outside);
            }
            let est = if p.estimated { " (estimated)" } else { "" };
            let tip = match p.no_time {
                Some(d) => format!("{}\nPlayed by {}; Gamut has no playtime for it this year", g.name, date(d)),
                None => format!("{}\n{}{est} · {}", g.name, hours(p.minutes), pct_text(p.share)),
            };
            if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *open = Some(p.id);
            }
        }
    }
}

/// A rare achievement: its icon, name, how rare, the game and the day.
fn rare_row(ui: &mut Ui, a: &crate::replay::Rare, game: &str, open: &mut Open) {
    const ICON: f32 = 44.0;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ICON + 8.0), Sense::click());
    if !ui.is_rect_visible(r) {
        return;
    }
    if resp.hovered() {
        ui.painter().rect_filled(r, 6.0, CARD().lerp_to_gamma(CARD_HI(), 0.5));
    }
    let icon = Rect::from_min_size(r.min + vec2(4.0, 4.0), vec2(ICON, ICON));
    if a.icon.starts_with("http") {
        crate::page_images::keep(ui.ctx(), "achievements", &a.icon);
        egui::Image::new(a.icon.as_str()).corner_radius(6).texture_options(crate::achievements::ICON_TEX).paint_at(ui, icon);
    } else {
        ui.painter().rect_filled(icon, 6.0, theme::well());
    }
    let x = icon.right() + 12.0;
    let w = r.right() - x - 8.0;
    let name = fit(ui, &a.name, theme::bold(theme::body()), TEXT(), w);
    ui.painter().galley(pos2(x, icon.top() + 2.0), name, TEXT());
    let note = fit(ui, &format!("{:.1}% of players · {game} · {}", a.percent, date(a.day)), FontId::proportional(theme::body() - 1.5), TEXT_DIM(), w);
    ui.painter().galley(pos2(x, icon.bottom() - note.size().y - 2.0), note, TEXT_DIM());
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *open = Some(a.game);
    }
}

/// This year and last, side by side, with a bar for the change.
fn compare(ui: &mut Ui, r: &Replay) {
    egui::Grid::new("replay_compare").num_columns(4).spacing(vec2(28.0, 10.0)).show(ui, |ui| {
        ui.label(RichText::new("").strong());
        ui.label(RichText::new(r.year.to_string()).strong());
        ui.label(RichText::new((r.year - 1).to_string()).color(TEXT_DIM()));
        ui.label("");
        ui.end_row();
        for (what, now, last, ratio) in &r.compare {
            ui.label(RichText::new(*what).color(TEXT_DIM()));
            ui.label(RichText::new(now).font(theme::bold(theme::body() + 3.0)));
            ui.label(RichText::new(last).color(TEXT_DIM()));
            let text = if *ratio <= 0.0 {
                String::new()
            } else if *ratio >= 1.0 {
                format!("▲ {}%", ((ratio - 1.0) * 100.0).round() as i64)
            } else {
                format!("▼ {}%", ((1.0 - ratio) * 100.0).round() as i64)
            };
            let color = if *ratio >= 1.0 { theme::GOOD() } else { TEXT_DIM() };
            ui.label(RichText::new(text).color(color));
            ui.end_row();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::tests::at;

    #[test]
    fn two_widths_of_one_image_live_together() {
        let ctx = egui::Context::default();
        let mut im = Images::new(&ctx);
        let p = PathBuf::from("missing.png");
        im.get(p.clone(), 1600, None);
        im.get(p.clone(), 256, None);
        for _ in 0..300 {
            im.poll(&ctx);
            im.get(p.clone(), 256, None);
            if im.frame < 100 {
                im.get(p.clone(), 1600, None);
            }
        }
        assert!(im.tex.contains_key(&(p.clone(), 256)));
        assert!(!im.tex.contains_key(&(p, 1600)), "an unused width goes");
    }

    #[test]
    fn draws_a_full_year() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("gamut-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = Paths::at(dir.clone()).unwrap();
        let mut thumbs = ThumbCache::new(&ctx, paths.clone(), 0);
        let mut games: Vec<Game> = (1..12).map(|i| {
            let mut g = Game::new_custom(format!("Game {i} with a long name that gets cut off"), None);
            (g.id, g.playtime_min, g.genres, g.series) = (i, i * 100, Some(["RPG", "Action", "Puzzle", "Horror"][i as usize % 4].into()), Some("Saga".into()));
            g.release_date = Some(format!("{}", 2000 + i * 2));
            g
        }).collect();
        games[0].completion = Some("Beaten".into());
        let data = Data {
            sessions: (1..12).flat_map(|i| (0..i).map(move |k| (i, at(2026, (k % 12 + 1) as usize, 3 + k, 21), 40 + k * 5, [0, 1, gamut_core::deck::KIND][k as usize % 3]))).collect(),
            unlocks: (1..6).map(|i| (i, format!("Ach {i}"), at(2026, 4, i, 10), Some(i as f64 * 3.0), String::new())).collect(),
            sets: vec![(2, 10, at(2026, 5, 1, 0))],
            status: vec![(1, "Beaten".into(), at(2026, 6, 1, 0), String::new(), false)],
            status_since: Some(at(2025, 1, 1, 0)),
            since: Some(at(2024, 1, 1, 0)),
            shots: (0..7).map(|i| Shot { game_id: 1 + i % 3, path: dir.join(format!("{i}.png")), thumb: None, taken: at(2026, 3 + i as usize, 2, 12), steam: false }).collect(),
            ..Default::default()
        };
        let (saved_tx, saved_rx) = unbounded();
        let mut v = ReplayView { data, r: Replay::default(), canon: HashMap::new(), images: Images::new(&ctx), card: Rect::NOTHING, capture: Capture::Idle, saved: None, saved_tx, saved_rx, stale: false, view_shot: None, games_grid: false, more: HashSet::new() };
        v.r = Replay::build(&v.data, &games, &|i| i, Some(2026), at(2026, 12, 16, 0) / DAY_SECS, &|t| t);
        assert_eq!(v.r.top.len(), 5);
        assert_eq!(v.r.shots.len(), 7);
        for (i, w) in [300.0, 800.0, 1200.0, 1900.0, 1200.0].into_iter().enumerate() {
            v.games_grid = i == 4;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 9000.0))), ..Default::default() };
            let mut open = None;
            ctx.run_ui(input, |ui| show(ui, &mut v, &games, &mut thumbs, &paths, &mut open)).textures_delta.clear();
        }
        // Saving: waits for the card to settle, asks for a screenshot, gives up when none arrives (headless).
        v.capture = Capture::Scroll(0.0, Rect::NOTHING, 0);
        let mut frame = |t: f64, v: &mut ReplayView| {
            let input = egui::RawInput { time: Some(t), screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 900.0))), ..Default::default() };
            let mut open = None;
            ctx.run_ui(input, |ui| _ = egui::ScrollArea::vertical().show(ui, |ui| show(ui, v, &games, &mut thumbs, &paths, &mut open))).textures_delta.clear();
        };
        for i in 0..6 {
            frame(i as f64 * 0.1, &mut v);
        }
        assert!(matches!(v.capture, Capture::Waiting(_)));
        frame(10.0, &mut v);
        assert!(v.capture == Capture::Idle && matches!(v.saved, Some(Err(_))));
        games.clear();
        let _ = std::fs::remove_dir_all(dir);
    }

    const DAY_SECS: i64 = 86_400;
}
