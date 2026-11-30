//! The Achievements tab: progress across all games, and a list of them to sort and filter. Docs: docs/achievements.md.
use crate::achievements::{trophy_color, unlock_date, GOLD, ICON_TEX, RARE};
use crate::stats_tab::{self as stats, card, fit, plural, GAP};
use crate::theme::{self, ACCENT, CARD, TEXT, TEXT_DIM};
use crate::thumbs::ThumbCache;
use crate::{editor, tint, util};
use egui::emath::GuiRounding;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui};
use gamut_core::achievements::{Achievement, Progress, RARITY, TROPHIES};
use gamut_core::{health, Game, Library};
use std::collections::HashMap;

const RETRO: &str = "RetroAchievements";
/// Cover size on the game cards; thumbnails are decoded at exactly this many pixels.
const COVER: egui::Vec2 = vec2(64.0, 96.0);
/// Games shown in "Almost there" and "Latest perfect games".
const FEW: usize = 6;
/// From this completion (%) on, a game is almost there.
const NEAR: i64 = 60;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Overview,
    Games,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Status {
    Started,
    InProgress,
    Perfect,
    NotStarted,
    All,
}

const STATUSES: [(Status, &str); 5] = [
    (Status::Started, "Started"),
    (Status::InProgress, "In progress"),
    (Status::Perfect, "Perfect"),
    (Status::NotStarted, "Not started"),
    (Status::All, "All"),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    Completion,
    Recent,
    Left,
    Unlocked,
    Total,
    Rarest,
    Points,
    Playtime,
    Played,
    Name,
}

/// Each sort's name and its two directions, the usual one first.
const SORTS: [(Sort, &str, [&str; 2]); 10] = [
    (Sort::Completion, "Completion", ["Highest first", "Lowest first"]),
    (Sort::Recent, "Latest unlock", ["Newest first", "Oldest first"]),
    (Sort::Left, "Achievements left", ["Fewest first", "Most first"]),
    (Sort::Unlocked, "Achievements unlocked", ["Most first", "Fewest first"]),
    (Sort::Total, "Total achievements", ["Most first", "Fewest first"]),
    (Sort::Rarest, "Rarest unlock", ["Rarest first", "Most common first"]),
    (Sort::Points, "RetroAchievements points", ["Most first", "Fewest first"]),
    (Sort::Playtime, "Playtime", ["Most first", "Least first"]),
    (Sort::Played, "Last played", ["Newest first", "Oldest first"]),
    (Sort::Name, "Name", ["A to Z", "Z to A"]),
];

/// What the user chose; kept when the numbers are read again.
#[derive(Clone, PartialEq)]
struct View {
    tab: Tab,
    search: String,
    status: Status,
    /// Empty = all.
    store: String,
    sort: Sort,
    reverse: bool,
}

impl Default for View {
    fn default() -> Self {
        View { tab: Tab::Overview, search: String::new(), status: Status::Started, store: String::new(), sort: Sort::Completion, reverse: false }
    }
}

/// A game as its card shows it.
struct Entry {
    p: Progress,
    name: String,
    /// The store and the platform.
    about: String,
    store: String,
    has_cover: bool,
    playtime: i64,
    played: i64,
}

impl Entry {
    fn new(g: &Game, p: Progress) -> Self {
        // Only RetroAchievements has points.
        let store = if p.has_points { RETRO } else { health::store(g) };
        let about = [Some(store), g.platform.as_deref()].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let store = if store.is_empty() { "Other" } else { store }.to_string();
        Entry { p, name: g.name.clone(), about, store, has_cover: g.has_cover, playtime: g.playtime_min, played: g.last_played }
    }

    fn perfect(&self) -> bool {
        self.p.unlocked == self.p.total
    }

    /// Rounded down, so only perfect games have 100%, and started ones never have 0%.
    fn percent(&self) -> i64 {
        (self.p.unlocked * 100 / self.p.total.max(1)).max((self.p.unlocked > 0) as i64)
    }

    fn share(&self) -> f64 {
        self.p.unlocked as f64 / self.p.total.max(1) as f64
    }

    /// What `sort` goes by, with the usual direction's first game lowest. None goes last in both directions.
    fn key(&self, sort: Sort) -> Option<f64> {
        let p = &self.p;
        let most = |n: i64| Some(-(n as f64));
        let known = |n: i64, min: i64| (n >= min).then_some(-(n as f64));
        match sort {
            // With the same completion, more achievements come first.
            Sort::Completion => Some(-self.share() - p.unlocked as f64 * 1e-12),
            // 1 = an unknown time.
            Sort::Recent => known(p.last, 2),
            Sort::Left => (!self.perfect()).then_some((p.total - p.unlocked) as f64),
            Sort::Unlocked => most(p.unlocked),
            Sort::Total => most(p.total),
            Sort::Rarest => p.rarest.map(f64::from),
            Sort::Points => known(p.points, 1),
            Sort::Playtime => known(self.playtime, 1),
            Sort::Played => known(self.played, 1),
            // Entries are in this order already.
            Sort::Name => None,
        }
    }

    /// The card's second number: what it's sorted by, or how many are left.
    fn detail(&self, sort: Sort) -> String {
        let p = &self.p;
        let left = || if self.perfect() { "Perfect".into() } else { format!("{} left", stats::num(p.total - p.unlocked)) };
        match sort {
            Sort::Recent if p.last > 1 => unlock_date(p.last),
            Sort::Recent if p.last == 1 => "Unknown date".into(),
            Sort::Rarest => p.rarest.map_or("No rarity".into(), |r| format!("Rarest {}", share_text(r))),
            Sort::Points if p.points > 0 => format!("{} points", stats::num(p.points)),
            Sort::Playtime => stats::hours(self.playtime as f32),
            Sort::Played => util::date(self.played),
            _ => left(),
        }
    }
}

/// "0.4%"; stores round very small ones down to 0.
fn share_text(p: f32) -> String {
    if p < 0.05 { "under 0.1%".into() } else { format!("{p:.1}%") }
}

/// An unlocked achievement with its game's name.
type Unlock = (i64, String, Achievement);

/// Everything the tab shows, worked out when it's read, not while drawing.
pub struct Overview {
    /// By name.
    games: Vec<Entry>,
    /// Indexes into `games`: what the Games view shows, almost finished games, and perfect ones.
    shown: Vec<usize>,
    near: Vec<usize>,
    perfect: Vec<usize>,
    /// Each store's number of games.
    stores: Vec<(String, usize)>,
    recent: Vec<Unlock>,
    rarest: Vec<Unlock>,
    tiles: Vec<stats::Tile>,
    spread: Vec<stats::Bar>,
    rarity: Vec<stats::Bar>,
    by_store: Vec<stats::Row>,
    trophies: [i64; 4],
    points: i64,
    view: View,
    /// Scroll up next frame.
    to_top: bool,
    /// When the numbers were read (egui time), and whether newer ones exist.
    pub loaded: f64,
    pub dirty: bool,
}

impl Overview {
    pub fn load(lib: &Library, games: &[Game], now: f64) -> Self {
        let progress = lib.achievement_progress(gamut_core::now()).unwrap_or_default();
        let [recent, rarest] = [false, true].map(|rare| lib.unlocked_achievements(rare, FEW).unwrap_or_default());
        Overview::build(games, progress, recent, rarest, View::default(), now)
    }

    /// Reads the numbers again, keeping the view.
    pub fn refresh(&mut self, lib: &Library, games: &[Game], now: f64) {
        let view = std::mem::take(&mut self.view);
        *self = Overview::load(lib, games, now);
        self.set_view(view);
    }

    fn build(games: &[Game], progress: Vec<Progress>, recent: Vec<(i64, Achievement)>, rarest: Vec<(i64, Achievement)>, view: View, now: f64) -> Self {
        let by_id: HashMap<i64, &Game> = games.iter().filter(|g| !g.hidden).map(|g| (g.id, g)).collect();
        let mut found: Vec<(&Game, Progress)> = progress.into_iter().filter_map(|p| Some((*by_id.get(&p.game)?, p))).collect();
        found.sort_by_cached_key(|(g, _)| util::nat_key(crate::ui::sort_name(g)));
        let games: Vec<Entry> = found.into_iter().map(|(g, p)| Entry::new(g, p)).collect();
        let unlocks = |list: Vec<(i64, Achievement)>| list.into_iter().filter_map(|(id, a)| Some((id, by_id.get(&id)?.name.clone(), a))).collect();
        let pick = |keep: &dyn Fn(&Entry) -> bool, sort: Sort| {
            let mut v: Vec<usize> = (0..games.len()).filter(|&i| keep(&games[i])).collect();
            order(&games, &mut v, sort, false);
            v
        };
        let near = pick(&|e| !e.perfect() && e.percent() >= NEAR, Sort::Completion);
        let perfect = pick(&|e| e.perfect(), Sort::Recent);

        let started: Vec<&Entry> = games.iter().filter(|e| e.p.unlocked > 0).collect();
        let sum = |f: fn(&Progress) -> i64| games.iter().map(|e| f(&e.p)).sum::<i64>();
        let (unlocked, total) = (sum(|p| p.unlocked), sum(|p| p.total));
        let avg = started.iter().map(|e| e.share()).sum::<f64>() / started.len().max(1) as f64;
        let mut shares: Vec<i64> = started.iter().map(|e| e.percent()).collect();
        shares.sort_unstable();
        let median = shares.get(shares.len() / 2).copied().unwrap_or(0);
        let part = |n: usize, of: usize| format!("{}%", n * 100 / of.max(1));
        let rarity: Vec<i64> = (0..=RARITY.len()).map(|i| games.iter().map(|e| e.p.rarity[i]).sum()).collect();
        let (rare, known): (i64, i64) = (rarity[..3].iter().sum(), rarity.iter().sum());
        let tiles = vec![
            stats::tile("Unlocked", stats::num(unlocked), format!("of {} in these games", stats::num(total)), "Every game with achievements, also ones you haven't started."),
            stats::tile("Perfect games", stats::num(perfect.len() as i64), format!("{} of started games", part(perfect.len(), started.len())), "Games with every achievement unlocked."),
            stats::tile("Average completion", format!("{:.0}%", avg * 100.0), format!("Median {median}%"), "Games with at least one unlock."),
            stats::tile("Games started", stats::num(started.len() as i64), format!("of {} with achievements", stats::num(games.len() as i64)), "Games with at least one unlock."),
            stats::tile("Last 30 days", stats::num(sum(|p| p.recent)), format!("{} the 30 days before", stats::num(sum(|p| p.before))), "Achievements unlocked. Those with an unknown date aren't counted."),
            stats::tile("Rare unlocks", stats::num(rare), "Under 10% of players".into(), "Only achievements with a known rarity. Xbox and the EA App don't share theirs."),
        ];

        let labels = ["Under 25%", "25–49%", "50–74%", "75–99%", "Perfect"];
        let mut counts = [0i64; 5];
        for e in &started {
            counts[if e.perfect() { 4 } else { (e.percent() / 25) as usize }] += 1;
        }
        let spread = labels.iter().zip(counts).map(|(l, n)| stats::Bar { label: (*l).into(), value: n as f32, tip: format!("{l}\n{}", plural(n, "game")) }).collect();
        let labels = ["Under 1%", "1–5%", "5–10%", "10–25%", "25–50%", "Over 50%"];
        let bar = |(l, n): (&&str, &i64)| stats::Bar { label: (*l).into(), value: *n as f32, tip: format!("{l} of players\n{}", plural(*n, "achievement")) };
        let rarity = if known > 0 { labels.iter().zip(&rarity).map(bar).collect() } else { Vec::new() };

        let mut per_store: HashMap<&str, (usize, usize, i64)> = HashMap::new();
        for e in &games {
            let s = per_store.entry(&e.store).or_default();
            *s = (s.0 + 1, s.1 + (e.p.unlocked > 0) as usize, s.2 + e.p.unlocked);
        }
        let mut stores: Vec<(String, usize)> = per_store.iter().map(|(s, v)| (s.to_string(), v.0)).collect();
        stores.sort_by_key(|(s, _)| s.to_lowercase());
        let row = |(s, v): (&&str, &(usize, usize, i64))| stats::Row {
            label: s.to_string(),
            value: v.2 as f32,
            text: format!("{} in {}", stats::num(v.2), plural(v.1 as i64, "game")),
            game: None,
        };
        let mut by_store: Vec<stats::Row> = per_store.iter().filter(|(_, v)| v.2 > 0).map(row).collect();
        by_store.sort_by(|a, b| b.value.total_cmp(&a.value).then_with(|| a.label.cmp(&b.label)));
        let trophies = std::array::from_fn(|i| games.iter().map(|e| e.p.trophies[i]).sum());
        let points = sum(|p| p.points);

        let mut ov = Overview {
            recent: unlocks(recent),
            rarest: unlocks(rarest),
            shown: Vec::new(),
            games,
            near,
            perfect,
            stores,
            tiles,
            spread,
            rarity,
            by_store,
            trophies,
            points,
            view: View::default(),
            to_top: false,
            loaded: now,
            dirty: false,
        };
        ov.set_view(view);
        ov
    }

    fn set_view(&mut self, mut view: View) {
        // The chosen store's last game can go, and so can the points.
        if !self.stores.iter().any(|(s, _)| *s == view.store) {
            view.store.clear();
        }
        if view.sort == Sort::Points && self.points == 0 {
            (view.sort, view.reverse) = (Sort::Completion, false);
        }
        let q = view.search.trim().to_lowercase();
        let keep = |e: &Entry| {
            let status = match view.status {
                Status::Started => e.p.unlocked > 0,
                Status::InProgress => e.p.unlocked > 0 && !e.perfect(),
                Status::Perfect => e.perfect(),
                Status::NotStarted => e.p.unlocked == 0,
                Status::All => true,
            };
            status && (view.store.is_empty() || e.store == view.store) && (q.is_empty() || e.name.to_lowercase().contains(&q))
        };
        self.shown = (0..self.games.len()).filter(|&i| keep(&self.games[i])).collect();
        order(&self.games, &mut self.shown, view.sort, view.reverse);
        self.view = view;
    }
}

/// Sorts indexes into `games`. The same values stay by name.
fn order(games: &[Entry], list: &mut [usize], sort: Sort, reverse: bool) {
    if sort == Sort::Name {
        list.sort_unstable();
        if reverse {
            list.reverse();
        }
        return;
    }
    list.sort_by(|&a, &b| match (games[a].key(sort), games[b].key(sort)) {
        (Some(a), Some(b)) => if reverse { b.total_cmp(&a) } else { a.total_cmp(&b) },
        (a, b) => a.is_none().cmp(&b.is_none()),
    });
}

/// Draws the tab; returns a game the user clicked.
pub fn show(ui: &mut Ui, ov: &mut Overview, thumbs: &mut ThumbCache, busy: bool) -> Option<i64> {
    thumbs.set_width((COVER.x * ui.ctx().pixels_per_point()).round() as u32);
    if ov.games.is_empty() {
        empty(ui, busy);
        return None;
    }
    let (mut view, mut open) = (ov.view.clone(), None);
    // Each view keeps its own scroll position.
    let mut area = egui::ScrollArea::vertical().id_salt(("ach_tab", view.tab as u8)).auto_shrink([false, false]);
    if std::mem::take(&mut ov.to_top) {
        area = area.vertical_scroll_offset(0.0);
    }
    let out = area.show(ui, |ui| {
        page(ui, |ui| tint::brand(|| body(ui, ov, &mut view, thumbs, busy, &mut open)));
    });
    ov.to_top = theme::to_top_button(ui, out.inner_rect, out.state.clamped_offset().y);
    if ov.to_top {
        ui.ctx().request_repaint();
    }
    if view != ov.view {
        ov.set_view(view);
        ui.ctx().request_repaint();
    }
    open
}

fn empty(ui: &mut Ui, busy: bool) {
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        ui.set_max_width(ui.available_width().min(640.0));
        ui.label(RichText::new("No achievements yet").font(theme::bold(theme::body() + 5.0)).color(TEXT()));
        ui.add_space(6.0);
        ui.label(theme::note(
            "Add a Steam Web API key or a RetroAchievements login in Settings, or import games from GOG, Xbox, PlayStation or the EA App there. \
             Games are checked in the background.",
        ));
        if busy {
            ui.add_space(10.0);
            ui.add(egui::Spinner::new());
        }
    });
}

/// Centers `add` in a column at most 1200 px wide, so wide windows don't stretch rows apart.
pub fn page(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let full = ui.available_width();
    let w = full.min(1200.0) - 16.0;
    ui.horizontal_top(|ui| {
        ui.add_space(((full - w) / 2.0).max(0.0));
        ui.allocate_ui_with_layout(vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(w);
            add(ui);
        });
    });
}

fn body(ui: &mut Ui, ov: &Overview, view: &mut View, thumbs: &mut ThumbCache, busy: bool, open: &mut Option<i64>) {
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.add_space(10.0);
    let tab = view.tab;
    theme::toolbar(ui, |ui| {
        for (t, label) in [(Tab::Overview, "Overview"), (Tab::Games, "Games")] {
            ui.selectable_value(&mut view.tab, t, RichText::new(label).size(theme::body() + 1.0));
        }
        if busy {
            ui.add(egui::Spinner::new().size(14.0)).on_hover_text("Checking achievements…");
        }
    });
    ui.add_space(GAP - 8.0);
    match tab {
        Tab::Overview => overview(ui, ov, view, thumbs, open),
        Tab::Games => games(ui, ov, view, thumbs, open),
    }
    ui.add_space(28.0);
}

fn overview(ui: &mut Ui, ov: &Overview, view: &mut View, thumbs: &mut ThumbCache, open: &mut Option<i64>) {
    stats::tiles(ui, &ov.tiles);
    let about = ["In all your games", "Xbox and the EA App don't share rarity"];
    stats::pair(ui, "unlocks", ["Latest unlocks", "Rarest unlocks"], about, |ui, i| {
        let list = if i == 0 { &ov.recent } else { &ov.rarest };
        if list.is_empty() {
            stats::empty(ui, if i == 0 { "Nothing unlocked yet." } else { "No unlocks with a known rarity yet." });
        }
        ui.spacing_mut().item_spacing.y = 8.0;
        for (id, game, a) in list {
            if unlock_row(ui, a, game, i == 1) {
                *open = Some(*id);
            }
        }
    });
    for (title, about, list, status, sort) in [
        ("Almost there", "60% or more unlocked, the closest first", &ov.near, Status::InProgress, Sort::Completion),
        ("Latest perfect games", "By their newest unlock", &ov.perfect, Status::Perfect, Sort::Recent),
    ] {
        if list.is_empty() {
            continue;
        }
        card(ui, title, about, 0.0, |ui| {
            grid(ui, ov, &list[..list.len().min(FEW)], sort, thumbs, open);
            if list.len() > FEW {
                ui.add_space(6.0);
                let label = if status == Status::Perfect { format!("Show all {}", list.len()) } else { "Show all games in progress".into() };
                if ui.button(label).clicked() {
                    *view = View { tab: Tab::Games, status, sort, ..View::default() };
                }
            }
        });
    }
    stats::pair(ui, "spread", ["How far you get", "How rare your unlocks are"], ["Started games by completion", "By share of players who have them"], |ui, i| {
        let bars = if i == 0 { &ov.spread } else { &ov.rarity };
        if bars.iter().all(|b| b.value == 0.0) {
            stats::empty(ui, if i == 0 { "No games started yet." } else { "No unlocks with a known rarity yet." });
        } else {
            stats::column_chart(ui, if i == 0 { "spread" } else { "rarity" }, bars, false);
        }
    });
    let (trophies, points) = (ov.trophies.iter().any(|&n| n > 0), ov.points > 0);
    let by_store = |ui: &mut Ui, open: &mut Option<i64>| stats::ranking(ui, &ov.by_store, "Nothing unlocked yet.", open);
    let title = match (trophies, points) {
        (true, true) => "Trophies and points",
        (true, false) => "PlayStation trophies",
        (false, true) => RETRO,
        _ => {
            card(ui, "Unlocks by store", "", 0.0, |ui| by_store(ui, open));
            return;
        }
    };
    stats::pair(ui, "stores", ["Unlocks by store", title], ["", ""], |ui, i| {
        if i == 0 {
            return by_store(ui, open);
        }
        for (t, n) in TROPHIES.into_iter().zip(ov.trophies).filter(|_| trophies) {
            count_row(ui, &format!("{} trophies", crate::achievements::capital(t)), n, trophy_color(t));
        }
        if points {
            count_row(ui, "RetroAchievements points", ov.points, ACCENT());
        }
    });
}

/// A colored dot, what it counts, and the count.
fn count_row(ui: &mut Ui, label: &str, n: i64, color: Color32) {
    let b = theme::body();
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), b + 16.0), Sense::hover());
    let value = fit(ui, &stats::num(n), theme::bold(b), TEXT(), r.width() * 0.5);
    let label_w = r.width() - value.size().x - 32.0;
    let text = fit(ui, label, FontId::proportional(b), TEXT(), label_w);
    let (p, cy) = (ui.painter(), r.center().y);
    p.circle_filled(pos2(r.left() + 5.0, cy), 5.0, tint::ink(color, CARD()));
    p.galley(pos2(r.left() + 20.0, cy - text.size().y / 2.0), text, TEXT());
    p.galley(pos2(r.right() - value.size().x, cy - value.size().y / 2.0), value, TEXT());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label}: {n}")));
}

fn games(ui: &mut Ui, ov: &Overview, view: &mut View, thumbs: &mut ThumbCache, open: &mut Option<i64>) {
    let sort = view.sort;
    theme::raised_widgets(ui);
    theme::toolbar(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let search = egui::TextEdit::singleline(&mut view.search).desired_width(200.0).hint_text("Search these games");
        editor::field_ui(ui, |ui| ui.add(search));
        for (s, label) in STATUSES {
            ui.selectable_value(&mut view.status, s, label);
        }
        let store = if view.store.is_empty() { "All stores".to_string() } else { view.store.clone() };
        editor::combo(ui, "ach_store", &store, 170.0, |ui| {
            ui.selectable_value(&mut view.store, String::new(), "All stores");
            for (s, n) in &ov.stores {
                ui.selectable_value(&mut view.store, s.clone(), format!("{s}  ({n})"));
            }
        });
        let (_, name, ways) = SORTS[SORTS.iter().position(|s| s.0 == sort).unwrap_or(0)];
        editor::combo(ui, "ach_sort", name, 200.0, |ui| {
            for (s, label, _) in SORTS.iter().filter(|s| s.0 != Sort::Points || ov.points > 0) {
                if ui.selectable_label(view.sort == *s, *label).clicked() && view.sort != *s {
                    (view.sort, view.reverse) = (*s, false);
                }
            }
        });
        if ui.button(ways[view.reverse as usize]).on_hover_text("Click to turn the order around").clicked() {
            view.reverse = !view.reverse;
        }
    });
    ui.add_space(4.0);
    if ov.shown.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(theme::note("No games match."));
            if ui.button("Clear filters").clicked() {
                *view = View { tab: Tab::Games, status: Status::All, sort, reverse: view.reverse, ..View::default() };
            }
        });
        return;
    }
    ui.label(RichText::new(plural(ov.shown.len() as i64, "game")).color(TEXT_DIM()));
    grid(ui, ov, &ov.shown, sort, thumbs, open);
}

/// Game cards in one to three equal columns.
fn grid(ui: &mut Ui, ov: &Overview, list: &[usize], sort: Sort, thumbs: &mut ThumbCache, open: &mut Option<i64>) {
    const SPACE: f32 = 12.0;
    let avail = ui.available_width();
    let cols = ((avail + SPACE) / (330.0 + SPACE)).floor().clamp(1.0, 3.0) as usize;
    let w = (avail - SPACE * (cols - 1) as f32) / cols as f32;
    ui.spacing_mut().item_spacing = vec2(SPACE, SPACE);
    for row in list.chunks(cols) {
        ui.horizontal(|ui| {
            for &i in row {
                if game_card(ui, &ov.games[i], w, sort, thumbs) {
                    *open = Some(ov.games[i].p.game);
                }
            }
        });
    }
}

/// A raised box that can be clicked; its outline shows the mouse and the keyboard.
fn raised(ui: &Ui, rect: Rect, resp: &egui::Response) -> Color32 {
    let hot = resp.hovered() || resp.has_focus();
    let fill = tint::mix(CARD(), tint::ITEM);
    let fill = if hot { fill.lerp_to_gamma(TEXT_DIM(), 0.1) } else { fill };
    let line = if hot { Stroke::new(1.5, ACCENT()) } else { Stroke::new(1.0, theme::edge()) };
    ui.painter().rect(rect, 8.0, fill, line, egui::StrokeKind::Inside);
    fill
}

/// A game's cover, name and progress; true when clicked.
fn game_card(ui: &mut Ui, e: &Entry, w: f32, sort: Sort, thumbs: &mut ThumbCache) -> bool {
    const PAD: f32 = 10.0;
    let b = theme::body();
    let lines = b * 3.0 + 45.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, COVER.y.max(lines) + PAD * 2.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let bg = raised(ui, rect, &resp);
    // Pixel-aligned at the decoded size, so the texture maps 1:1.
    let ppp = ui.ctx().pixels_per_point();
    let px = (COVER.x * ppp).round();
    let cover = Rect::from_min_size((rect.min + vec2(PAD, PAD)).round_to_pixels(ppp), vec2(px, (px * 1.5).round()) / ppp);
    match thumbs.get(e.p.game, e.has_cover) {
        Some(t) => egui::Image::from_texture(t).corner_radius(5).paint_at(ui, cover),
        None => _ = ui.painter().rect_filled(cover, 5.0, theme::well()),
    }
    let (done, percent) = (e.perfect(), e.percent());
    let (left, right) = (cover.right() + 14.0, rect.right() - 14.0);
    let dim = tint::ink(TEXT_DIM(), bg);
    let name = fit(ui, &e.name, theme::bold(b + 0.5), TEXT(), right - left);
    let about = fit(ui, &e.about, FontId::proportional(b - 1.0), dim, right - left);
    let y = rect.top() + PAD + 2.0;
    let below = y + name.size().y + 2.0;
    ui.painter().galley(pos2(left, y), name, TEXT());
    ui.painter().galley(pos2(left, below), about, dim);

    let detail = fit(ui, &e.detail(sort), FontId::proportional(b - 1.0), dim, (right - left) * 0.5);
    let count = format!("{} / {}  ·  {percent}%", stats::num(e.p.unlocked), stats::num(e.p.total));
    let count = fit(ui, &count, theme::bold(b - 0.5), TEXT(), right - left - detail.size().x - 10.0);
    let bottom = rect.bottom() - PAD - 2.0;
    let bar = Rect::from_min_max(pos2(left, bottom - count.size().y - 14.0), pos2(right, bottom - count.size().y - 6.0));
    let p = ui.painter();
    p.rect_filled(bar, 4.0, theme::well());
    if e.p.unlocked > 0 {
        let fill = Rect::from_min_size(bar.min, vec2((bar.width() * e.share() as f32).max(8.0), bar.height()));
        p.rect_filled(fill, 4.0, if done { GOLD } else { ACCENT() });
    }
    p.galley(pos2(right - detail.size().x, bottom - detail.size().y), detail, dim);
    p.galley(pos2(left, bottom - count.size().y), count, TEXT());
    let text = format!("{}: {} of {} achievements, {percent}%", e.name, e.p.unlocked, e.p.total);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
    let tip = format!("{}\n{}\n{} of {} unlocked", e.name, e.about, stats::num(e.p.unlocked), stats::num(e.p.total));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

/// One unlocked achievement with its game; true when clicked.
fn unlock_row(ui: &mut Ui, a: &Achievement, game: &str, rare: bool) -> bool {
    const ICON: f32 = 64.0;
    let b = theme::body();
    let h = ICON.max(b * 3.0 + 20.0) + 16.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let bg = raised(ui, rect, &resp);
    let icon = Rect::from_min_size(rect.min + vec2(8.0, (h - ICON) / 2.0), vec2(ICON, ICON));
    if a.icon.starts_with("http") {
        egui::Image::new(a.icon.as_str()).corner_radius(6).texture_options(ICON_TEX).paint_at(ui, icon);
    } else {
        ui.painter().rect_filled(icon, 6.0, theme::well());
    }
    let (x, dim) = (icon.right() + 12.0, tint::ink(TEXT_DIM(), bg));
    let w = rect.right() - x - 10.0;
    let date = unlock_date(a.unlocked);
    let last = match a.percent.filter(|_| rare) {
        Some(p) => format!("{} of players", share_text(p)),
        None if a.trophy.is_empty() => date.clone(),
        None => format!("{} · {date}", crate::achievements::capital(&a.trophy)),
    };
    let color = if rare && a.percent.is_some_and(|p| p < RARE) { tint::ink(GOLD, bg) } else { dim };
    let lines = [(&*a.name, theme::bold(b), TEXT()), (game, FontId::proportional(b - 1.0), dim), (&*last, FontId::proportional(b - 1.0), color)];
    let lines = lines.map(|(text, font, color)| (fit(ui, text, font, color, w), color));
    let mut y = rect.center().y - (lines.iter().map(|l| l.0.size().y).sum::<f32>() + 4.0) / 2.0;
    for (g, color) in lines {
        let next = y + g.size().y + 2.0;
        ui.painter().galley(pos2(x, y), g, color);
        y = next;
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}, {game}, {last}", a.name)));
    let tip = [a.name.as_str(), &a.description, game, &date].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Shape;

    const DAY: i64 = 86_400;

    fn game(id: i64, name: &str) -> Game {
        Game { id, platform: Some("PC (Windows)".into()), ..Game::new_custom(name.into(), None) }
    }

    fn progress(game: i64, unlocked: i64, total: i64, last: i64) -> Progress {
        Progress { game, unlocked, total, last, ..Default::default() }
    }

    fn sample() -> (Vec<Game>, Vec<Progress>) {
        let games = vec![
            Game { playtime_min: 600, last_played: 50 * DAY, store: Some("Steam".into()), ..game(1, "Beta 10") },
            Game { playtime_min: 60, store: Some("Xbox".into()), ..game(2, "Beta 2") },
            Game { sort_name: Some("Alpha".into()), ..game(3, "The Alpha") },
            Game { store: Some("Steam".into()), ..game(4, "Delta") },
            Game { hidden: true, ..game(5, "Secret") },
            game(6, "No achievements"),
        ];
        let progress = vec![
            Progress { rarest: Some(2.0), rarity: [0, 1, 0, 0, 0, 2], recent: 2, before: 1, ..progress(1, 199, 200, 50 * DAY) },
            progress(2, 4, 4, 1),
            Progress { points: 30, has_points: true, rarest: Some(0.0), rarity: [1, 0, 0, 0, 0, 0], ..progress(3, 1, 500, 40 * DAY) },
            progress(4, 0, 30, 0),
            Progress { recent: 99, ..progress(5, 10, 10, 60 * DAY) },
            // Deleted.
            progress(77, 1, 1, 60 * DAY),
        ];
        (games, progress)
    }

    fn build(view: View) -> Overview {
        let (games, progress) = sample();
        let unlock = |id, name: &str| (id, Achievement { name: name.into(), unlocked: 1, ..Default::default() });
        Overview::build(&games, progress, vec![unlock(1, "a"), unlock(5, "b")], vec![], view, 0.0)
    }

    fn shown(ov: &Overview) -> Vec<i64> {
        ov.shown.iter().map(|&i| ov.games[i].p.game).collect()
    }

    #[test]
    fn adds_up_visible_games() {
        let ov = build(View::default());
        let values: Vec<(&str, &str)> = ov.tiles.iter().map(|t| (t.value.as_str(), t.note.as_str())).collect();
        assert_eq!(values, [
            ("204", "of 734 in these games"),
            ("1", "33% of started games"),
            ("67%", "Median 99%"),
            ("3", "of 4 with achievements"),
            ("2", "1 the 30 days before"),
            ("2", "Under 10% of players"),
        ]);
        let bars = |b: &[stats::Bar]| b.iter().map(|b| b.value as i64).collect::<Vec<_>>();
        assert_eq!(bars(&ov.spread), [1, 0, 0, 1, 1], "199 of 200 isn't perfect");
        assert_eq!(bars(&ov.rarity), [1, 1, 0, 0, 0, 2]);
        let rows: Vec<_> = ov.by_store.iter().map(|r| (r.label.as_str(), r.text.as_str())).collect();
        assert_eq!(rows, [("Steam", "199 in 1 game"), ("Xbox", "4 in 1 game"), (RETRO, "1 in 1 game")]);
        assert_eq!(ov.stores.iter().map(|s| (s.0.as_str(), s.1)).collect::<Vec<_>>(), [(RETRO, 1), ("Steam", 2), ("Xbox", 1)]);
        assert_eq!(ov.recent.iter().map(|r| (r.0, r.1.as_str())).collect::<Vec<_>>(), [(1, "Beta 10")]);
        assert_eq!((ov.points, ov.near.len(), ov.perfect.len()), (30, 1, 1));
        assert_eq!([0, 1, 2, 3].map(|i| ov.games[i].percent()), [1, 100, 99, 0]);
        assert_eq!([0.0, 0.04, 0.05, 12.34].map(share_text), ["under 0.1%", "under 0.1%", "0.1%", "12.3%"]);
    }

    #[test]
    fn sorts_both_ways_with_unknown_values_last() {
        let sorted = |sort, reverse| shown(&build(View { status: Status::All, sort, reverse, ..View::default() }));
        for (sort, usual, reversed) in [
            (Sort::Completion, [2, 1, 3, 4], [4, 3, 1, 2]),
            (Sort::Recent, [1, 3, 2, 4], [3, 1, 2, 4]),
            (Sort::Left, [1, 4, 3, 2], [3, 4, 1, 2]),
            (Sort::Unlocked, [1, 2, 3, 4], [4, 3, 2, 1]),
            (Sort::Total, [3, 1, 4, 2], [2, 4, 1, 3]),
            (Sort::Rarest, [3, 1, 2, 4], [1, 3, 2, 4]),
            (Sort::Points, [3, 2, 1, 4], [3, 2, 1, 4]),
            (Sort::Playtime, [1, 2, 3, 4], [2, 1, 3, 4]),
            (Sort::Played, [1, 3, 2, 4], [1, 3, 2, 4]),
            (Sort::Name, [3, 2, 1, 4], [4, 1, 2, 3]),
        ] {
            assert_eq!((sorted(sort, false), sorted(sort, true)), (usual.to_vec(), reversed.to_vec()), "{sort:?}");
        }
        let ov = build(View::default());
        let detail = |sort| [0, 1, 2, 3].map(|i| ov.games[i].detail(sort));
        assert_eq!(detail(Sort::Completion), ["499 left", "Perfect", "1 left", "30 left"]);
        assert_eq!(detail(Sort::Recent), ["10/02/1970", "Unknown date", "20/02/1970", "30 left"]);
        assert_eq!(detail(Sort::Rarest), ["Rarest under 0.1%", "No rarity", "Rarest 2.0%", "No rarity"]);
    }

    #[test]
    fn filters_and_keeps_them() {
        let with = |view| shown(&build(view));
        let status = |status| with(View { status, ..View::default() });
        assert_eq!(STATUSES.map(|s| status(s.0)), [vec![2, 1, 3], vec![1, 3], vec![2], vec![4], vec![2, 1, 3, 4]]);
        assert_eq!(with(View { search: " beta ".into(), ..View::default() }), [2, 1]);
        assert_eq!(with(View { store: "Steam".into(), status: Status::All, ..View::default() }), [1, 4]);
        assert!(with(View { search: "beta".into(), status: Status::NotStarted, ..View::default() }).is_empty());

        let dir = std::env::temp_dir().join(format!("gamut-ach-tab-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let id = lib.add_custom(&Game::new_custom("Beta".into(), None)).unwrap();
        let items = vec![Achievement { key: "k".into(), unlocked: 5, points: 5, ..Default::default() }];
        assert!(lib.save_achievements(id, &gamut_core::achievements::Fetched::List { items, full: true }).unwrap());
        let games = lib.all().unwrap();
        let view = View { tab: Tab::Games, search: "b".into(), status: Status::Perfect, store: RETRO.into(), sort: Sort::Points, reverse: true };
        let mut ov = build(view.clone());
        ov.dirty = true;
        ov.refresh(&lib, &games, 9.0);
        assert!(ov.view == view && !ov.dirty && ov.loaded == 9.0);
        assert_eq!(shown(&ov), [id]);
        // A store and points that are gone.
        ov.refresh(&lib, &[], 10.0);
        assert!(ov.view == View { store: String::new(), sort: Sort::Completion, reverse: false, ..view });
        drop(lib);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The shapes after a few frames, so paired cards have their height.
    fn draw(ctx: &egui::Context, ov: &mut Overview, thumbs: &mut ThumbCache, w: f32, busy: bool) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = Vec::new();
        for i in 0..4 {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 12_000.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(i as f64), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| _ = show(ui, ov, thumbs, busy));
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        shapes
    }

    #[test]
    fn fits_every_width() {
        let _colors = theme::COLORS.read();
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("gamut-ach-fit-{}", std::process::id()));
        let mut thumbs = ThumbCache::new(&ctx, gamut_core::Paths::at(dir.clone()).unwrap(), 0);
        let long = "A name that is so long it has to be cut off, wherever it happens to be shown";
        let games: Vec<Game> = (1..30).map(|i| Game { store: Some(["Xbox", long][i as usize % 2].into()), ..game(i, long) }).collect();
        let full = || {
            let list = |i| Progress {
                points: 123_456, has_points: i == 3, rarest: Some(0.0), rarity: [4000; 6], trophies: [9999; 4],
                ..progress(i, 1000 + i * 100, if i > 20 { 1000 + i * 100 } else { 4000 }, i)
            };
            let unlock = |i| (i, Achievement { name: long.into(), unlocked: i, percent: Some(0.1), trophy: "platinum".into(), ..Default::default() });
            let unlocks = || (1..7).map(unlock).collect::<Vec<_>>();
            Overview::build(&games, (1..30).map(list).collect(), unlocks(), unlocks(), View::default(), 0.0)
        };
        let none = || Overview::build(&games, vec![], vec![], vec![], View::default(), 0.0);
        let locked = || Overview::build(&games, vec![progress(1, 0, 5, 0)], vec![], vec![], View::default(), 0.0);
        for w in [360.0, 700.0, 1000.0, 1280.0, 1920.0] {
            for (mut ov, what) in [(full(), "full"), (none(), "none"), (locked(), "locked")] {
                for (tab, sort, status) in [
                    (Tab::Overview, Sort::Completion, Status::Started),
                    (Tab::Games, Sort::Points, Status::All),
                    (Tab::Games, Sort::Rarest, Status::Perfect),
                ] {
                    ov.set_view(View { tab, sort, status, ..View::default() });
                    let shapes = draw(&ctx, &mut ov, &mut thumbs, w, true);
                    for c in &shapes {
                        let r = match &c.shape {
                            Shape::Text(t) if !t.galley.text().trim().is_empty() => t.visual_bounding_rect(),
                            Shape::Rect(r) if r.blur_width == 0.0 => r.rect,
                            _ => continue,
                        };
                        assert!(r.left() >= -1.0 && r.right() <= w + 1.0, "{what} {tab:?} {sort:?} at {w}: {:?}", c.shape);
                    }
                    let texts = || shapes.iter().filter_map(|c| if let Shape::Text(t) = &c.shape { Some(t.galley.text()) } else { None });
                    let expect = match (what, tab) {
                        ("none", _) => "No achievements yet",
                        ("full", Tab::Overview) => "Trophies and points",
                        (_, Tab::Overview) => "Unlocks by store",
                        ("full", _) => "29 games",
                        _ => "Clear filters",
                    };
                    let perfect = (tab, status) == (Tab::Games, Status::Perfect);
                    let expect = match what {
                        "full" if perfect => "9 games",
                        "locked" if tab == Tab::Games && !perfect => "1 game",
                        _ => expect,
                    };
                    assert!(texts().any(|t| t == expect), "{what} {tab:?} {status:?} at {w}: {expect}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn numbers_and_bars_stand_out() {
        let _colors = theme::COLORS.read();
        tint::brand(|| {
            let bg = tint::mix(CARD(), tint::ITEM);
            for bg in [bg, bg.lerp_to_gamma(TEXT_DIM(), 0.1)] {
                assert!(tint::contrast(TEXT(), bg) >= 7.0);
                assert!([TEXT_DIM(), GOLD].into_iter().all(|c| tint::contrast(tint::ink(c, bg), bg) >= 4.5));
            }
            assert!([ACCENT(), GOLD].into_iter().all(|c| tint::contrast(c, theme::well()) >= 3.0));
            assert!(TROPHIES.into_iter().all(|t| tint::contrast(tint::ink(trophy_color(t), CARD()), CARD()) >= 3.0));
        });
    }
}
