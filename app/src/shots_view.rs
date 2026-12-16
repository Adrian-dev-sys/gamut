//! Screenshots: a game's tab (grouped by day), the all-games tab (grouped by game) and a full-size viewer.
//! The viewer also shows a game's gallery.
//! Thumbnails decode on worker threads, only for what's on screen.
use crate::stats_tab::fit;
use crate::theme::{self, CARD, CARD_HI, TEXT, TEXT_DIM};
use crate::thumbs::ThumbCache;
use crate::gallery::{Family, Gallery};
use crate::sharp::{self, Look};
use crate::{editor, tint};
use crossbeam_channel::{unbounded, Receiver, Sender};
use egui::{vec2, Align2, Color32, ColorImage, CornerRadius, FontId, Key, Rect, RichText, Sense, TextureHandle, Ui};
use gamut_core::gallery::List;
use gamut_core::screenshots::Shot;
use gamut_core::Game;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

const THUMB_W: u32 = 640;
/// How long full screen's controls stay after the mouse was last used.
const SHOW: f64 = 2.0;
/// The strip at the top with the text and buttons.
const STRIP: f32 = 64.0;

type Key2 = (PathBuf, u32);

pub struct ShotsView {
    pub all: Arc<Vec<Shot>>,
    /// Texture (None while loading) and the frame it was last drawn.
    tex: HashMap<Key2, (Option<TextureHandle>, u64)>,
    /// What to decode, and a preview file to use instead when it's at least that wide.
    req: Sender<(Key2, Option<PathBuf>)>,
    done: Receiver<(Key2, Option<ColorImage>)>,
    frame: u64,
    pub viewer: Option<Viewer>,
    pub gallery: Gallery,
    sharp: crate::sharp::Sharp,
    /// The Gallery row's images.
    tiles: crate::sharp::Sharp,
    controls: Controls,
    /// Whether the window was in full screen before the viewer changed that (undone when it closes).
    pub was_full: Option<bool>,
    pub filter: Filter,
    /// Scroll the all-games tab up next frame.
    to_top: bool,
}

/// The all-games tab's filters.
#[derive(Default, Clone, PartialEq)]
pub struct Filter {
    pub search: String,
    /// 0 all, 1 Gamut (F12), 2 Steam.
    pub source: u8,
    /// "" = any.
    pub platform: String,
    /// 0 all time, else the last N days.
    pub days: i64,
    /// 0 latest shot, 1 name, 2 most shots.
    pub sort: u8,
}

pub struct Viewer {
    /// Indices into `all`; empty for a gallery.
    list: Vec<usize>,
    pos: usize,
    /// Shows a game's gallery instead: its name and images.
    gallery: Option<(String, Arc<List>)>,
}

/// When the viewer's controls were last needed. Only full screen hides them.
#[derive(Default)]
struct Controls {
    used: Option<f64>,
    full: bool,
    mouse: Option<egui::Pos2>,
}

impl Controls {
    /// Whether to show them, and how long until they hide. Opening, entering full screen and the mouse show them.
    fn update(&mut self, full: bool, mouse: Option<egui::Pos2>, pressed: bool, now: f64) -> (bool, Option<f64>) {
        let moved = mouse.is_some() && mouse != self.mouse;
        if self.used.is_none() || full != self.full || moved || pressed {
            self.used = Some(now);
        }
        (self.full, self.mouse) = (full, mouse);
        let left = self.used.unwrap_or(now) + SHOW - now;
        if full { (left > 0.0, (left > 0.0).then_some(left)) } else { (true, None) }
    }
}

/// What a view asks the page to do.
pub enum Ask {
    OpenGame(i64),
}

impl ShotsView {
    pub fn new() -> Self {
        let (req, rx) = unbounded::<(Key2, Option<PathBuf>)>();
        let (tx, done) = unbounded();
        for _ in 0..3 {
            let (rx, tx) = (rx.clone(), tx.clone());
            std::thread::spawn(move || {
                for (k, preview) in rx {
                    // Steam's previews are 200 px wide: too small, so the full image is decoded then.
                    let src = preview.filter(|p| image::image_dimensions(p).is_ok_and(|(w, _)| w >= k.1)).unwrap_or_else(|| k.0.clone());
                    let img = crate::thumbs::load_large(&src, k.1);
                    if tx.send((k, img)).is_err() {
                        return;
                    }
                }
            });
        }
        ShotsView { all: Arc::new(Vec::new()), tex: HashMap::new(), req, done, frame: 0, viewer: None, gallery: Default::default(), sharp: Default::default(), tiles: Default::default(), controls: Default::default(), was_full: None, filter: Filter::default(), to_top: false }
    }

    /// New index; an open viewer keeps its shots (found by path).
    pub fn set_all(&mut self, all: Arc<Vec<Shot>>) {
        if let Some(vw) = self.viewer.take_if(|v| v.gallery.is_none()) {
            let at: HashMap<&PathBuf, usize> = all.iter().enumerate().map(|(i, s)| (&s.path, i)).collect();
            let cur = &self.all[vw.list[vw.pos]].path;
            let list: Vec<usize> = vw.list.iter().filter_map(|&i| at.get(&self.all[i].path).copied()).collect();
            let pos = at.get(cur).and_then(|c| list.iter().position(|i| i == c)).unwrap_or(vw.pos.min(list.len().saturating_sub(1)));
            self.viewer = (!list.is_empty()).then_some(Viewer { list, pos, gallery: None });
        }
        self.all = all;
    }

    /// Opens the viewer on these screenshots (found by path) at `pos`.
    pub fn open_paths(&mut self, paths: &[PathBuf], pos: usize) {
        let at: HashMap<&PathBuf, usize> = self.all.iter().enumerate().map(|(i, s)| (&s.path, i)).collect();
        let list: Vec<usize> = paths.iter().filter_map(|p| at.get(p).copied()).collect();
        let pos = paths.get(pos).and_then(|p| at.get(p)).and_then(|i| list.iter().position(|x| x == i)).unwrap_or(0);
        if !list.is_empty() {
            self.viewer = Some(Viewer { list, pos, gallery: None });
        }
    }

    pub fn count(&self, game: i64) -> usize {
        self.all.iter().filter(|s| s.game_id == game).count()
    }

    /// `game`'s newest `n` shots, newest first.
    pub fn recent(&self, game: i64, n: usize) -> Vec<Shot> {
        let mut v: Vec<Shot> = self.all.iter().filter(|s| s.game_id == game).cloned().collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.taken));
        v.truncate(n);
        v
    }

    /// Uploads finished decodes and drops textures unseen for a while.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        self.gallery.begin_frame();
        while let Ok((k, img)) = self.done.try_recv() {
            let opts = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
            let t = img.map(|i| ctx.load_texture(format!("shot:{}:{}", k.0.display(), k.1), i, opts));
            self.tex.insert(k, (t, self.frame));
            ctx.request_repaint();
        }
        let (f, many) = (self.frame, self.tex.len() > 300);
        self.tex.retain(|_, (t, seen)| t.is_none() || !many || f - *seen < 120);
    }

    fn texture(&mut self, path: &PathBuf, w: u32, preview: Option<&PathBuf>) -> Option<TextureHandle> {
        let k = (path.clone(), w);
        match self.tex.get_mut(&k) {
            Some((t, seen)) => {
                *seen = self.frame;
                t.clone()
            }
            None => {
                self.tex.insert(k.clone(), (None, self.frame));
                let _ = self.req.send((k, preview.cloned()));
                None
            }
        }
    }

    /// One thumbnail, cropped to fill `size`; clicked opens the viewer on `list` at `pos`.
    fn thumb(&mut self, ui: &mut Ui, size: egui::Vec2, list: &[usize], pos: usize) {
        let (rect, r) = ui.allocate_exact_size(size, Sense::click());
        self.draw_thumb(ui, rect, &r, list, pos);
    }

    fn draw_thumb(&mut self, ui: &mut Ui, rect: Rect, r: &egui::Response, list: &[usize], pos: usize) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let s = &self.all[list[pos]];
        let (path, preview) = (s.path.clone(), s.thumb.clone());
        paint_thumb(ui, rect, r, self.texture(&path, THUMB_W, preview.as_ref()));
        if r.clicked() {
            self.viewer = Some(Viewer { list: list.to_vec(), pos, gallery: None });
        }
    }
}

/// A picture cropped to fill `rect` (None = not loaded yet).
fn paint_thumb(ui: &Ui, rect: Rect, r: &egui::Response, picture: Option<TextureHandle>) {
    let radius = CornerRadius::same(6);
    ui.painter().rect_filled(rect, radius, CARD_HI());
    if let Some(t) = picture {
        let [tw, th] = t.size().map(|v| v as f32);
        // Cover: crop the longer side.
        let (ia, ra) = (tw / th, rect.width() / rect.height());
        let uv = if ia > ra {
            let w = ra / ia;
            Rect::from_min_max(egui::pos2((1.0 - w) / 2.0, 0.0), egui::pos2((1.0 + w) / 2.0, 1.0))
        } else {
            let h = ia / ra;
            Rect::from_min_max(egui::pos2(0.0, (1.0 - h) / 2.0), egui::pos2(1.0, (1.0 + h) / 2.0))
        };
        egui::Image::new(&t).uv(uv).corner_radius(radius).paint_at(ui, rect);
    }
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if r.hovered() || r.has_focus() {
        ui.painter().rect_stroke(rect, radius, egui::Stroke::new(2.0, theme::ACCENT()), egui::StrokeKind::Inside);
    }
}

/// The About tab's pictures of the game: one row, or all of them. Only the ones in view are downloaded.
pub fn gallery(ui: &mut Ui, v: &mut ShotsView, family: &Family) {
    if v.gallery.show(family) {
        // Only one game's images stay in memory.
        v.tiles.clear();
        v.tex.retain(|(path, _), _| path.extension().is_none_or(|x| x != "img"));
    }
    let list = v.gallery.list();
    if list.is_none() && !v.gallery.searching() {
        return;
    }
    let images = list.as_ref().map_or(&[][..], |l| &l.images);
    let (n, cols) = (images.len(), ((ui.available_width() - 28.0) / 248.0).floor().clamp(2.0, 6.0) as usize);
    let shown = match n {
        0 => cols,
        _ if v.gallery.all => n,
        _ => n.min(cols),
    };
    let mut all = v.gallery.all;
    let label = if all { "Show less".to_string() } else { format!("Show all {n}") };
    let more = (n > cols).then_some(|ui: &mut Ui| all ^= ui.button(label).clicked());
    let (mut seen, mut tile) = (Vec::new(), None);
    theme::card_with(ui, "Gallery", more, |ui| {
        let ppp = ui.ctx().pixels_per_point();
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let w = (ui.available_width() - 8.0 * (cols - 1) as f32) / cols as f32;
        // Whole pixels: the images are made for exactly this many.
        let size = (vec2(w, w * 9.0 / 16.0) * ppp).floor() / ppp;
        for row in (0..shown).collect::<Vec<_>>().chunks(cols) {
            ui.horizontal(|ui| {
                for &pos in row {
                    let sense = if n > 0 { Sense::click() } else { Sense::hover() };
                    let (rect, r) = ui.allocate_exact_size(size, sense);
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let Some(image) = images.get(pos) else {
                        // Still looking for them.
                        ui.painter().rect_filled(rect, 6.0, CARD_HI());
                        continue;
                    };
                    let rect = sharp::place(rect, sharp::pixels(rect, ppp), ppp);
                    tile = Some(rect);
                    let file = v.gallery.file(&image.thumb);
                    let picture = file.as_ref().and_then(|f| v.tiles.get(f)).cloned();
                    seen.extend(file);
                    paint_thumb(ui, rect, &r, picture);
                    if r.clicked() {
                        v.viewer = Some(Viewer { list: Vec::new(), pos, gallery: list.clone().map(|l| (family.name.clone(), l)) });
                    }
                }
            });
        }
    });
    v.gallery.all = all;
    if let Some(tile) = tile {
        // Scrolling back doesn't load them again.
        let rest: Vec<PathBuf> = images.iter().filter_map(|i| v.gallery.ready(&i.thumb)).filter(|f| !seen.contains(f)).collect();
        seen.extend(rest);
        v.tiles.want(ui.ctx(), &seen, tile, Look::Tile);
    }
    ui.add_space(8.0);
}

fn tile_size(width: f32) -> (usize, egui::Vec2) {
    let cols = ((width + 8.0) / (240.0 + 8.0)).floor().max(1.0) as usize;
    let w = (width - 8.0 * (cols - 1) as f32) / cols as f32;
    (cols, vec2(w, (w * 9.0 / 16.0).round()))
}

fn day(taken: i64) -> i64 {
    gamut_core::local(taken).div_euclid(86_400)
}

/// The About tab's row of the newest screenshots (the viewer browses all of them).
/// Returns true when "All screenshots" is clicked.
pub fn strip(ui: &mut Ui, v: &mut ShotsView, game: &Game) -> bool {
    let list: Vec<usize> = (0..v.all.len()).filter(|&i| v.all[i].game_id == game.id).collect();
    if list.is_empty() {
        return false;
    }
    ui.add_space(8.0);
    theme::card(ui, "Screenshots", |ui| strip_tiles(ui, v, &list))
}

fn strip_tiles(ui: &mut Ui, v: &mut ShotsView, list: &[usize]) -> bool {
    // Bigger tiles than the Screenshots tab: one or two rows.
    let width = ui.available_width();
    let cols = ((width + 8.0) / (320.0 + 8.0)).floor().clamp(1.0, 4.0) as usize;
    let w = (width - 8.0 * (cols - 1) as f32) / cols as f32;
    let size = vec2(w, (w * 9.0 / 16.0).round());
    let shown = list.len().min(cols * 2);
    for row in (0..shown).collect::<Vec<_>>().chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for &p in row {
                v.thumb(ui, size, list, p);
            }
        });
    }
    ui.add_space(4.0);
    ui.button(format!("Show all {}", list.len())).clicked()
}

/// A game's screenshots, newest first, grouped by day.
pub fn game_tab(ui: &mut Ui, v: &mut ShotsView, game: &Game) {
    let list: Vec<usize> = (0..v.all.len()).filter(|&i| v.all[i].game_id == game.id).collect();
    if list.is_empty() {
        let key = if game.source == gamut_core::Source::Steam { "Steam's screenshot key" } else { "F12" };
        let text = format!("No screenshots yet. Press {key} while playing.");
        theme::card(ui, "Screenshots", |ui| ui.label(theme::note(&text)));
        return;
    }
    theme::card(ui, "Screenshots", |ui| shots_by_day(ui, v, &list));
}

fn shots_by_day(ui: &mut Ui, v: &mut ShotsView, list: &[usize]) {
    ui.horizontal(|ui| {
        let n = list.len();
        ui.label(format!("{n} screenshot{}", if n == 1 { "" } else { "s" }));
        if let Some(dir) = v.all[list[0]].path.parent().map(PathBuf::from) {
            if ui.button("Open folder").clicked() {
                let _ = open::that_detached(dir);
            }
        }
    });
    ui.add_space(8.0);
    let (cols, size) = tile_size(ui.available_width());
    let mut i = 0;
    while i < list.len() {
        let d = day(v.all[list[i]].taken);
        let end = (i..list.len()).find(|&j| day(v.all[list[j]].taken) != d).unwrap_or(list.len());
        ui.label(RichText::new(crate::util::date(d * 86_400)).color(TEXT_DIM()));
        ui.add_space(4.0);
        for row in (i..end).collect::<Vec<_>>().chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for &p in row {
                    v.thumb(ui, size, list, p);
                }
            });
            ui.add_space(8.0);
        }
        ui.add_space(6.0);
        i = end;
    }
}

/// The all-games tab's widest, centered: wider cards would be mostly empty with only a few shots.
const MAX_W: f32 = 1800.0;
/// A game's cover in its card's title.
const COVER: egui::Vec2 = vec2(40.0, 60.0);
/// Space inside a game's card, between cards, and between shots.
const PAD: f32 = 12.0;
const GAP: f32 = 16.0;
const BETWEEN: f32 = 8.0;

/// The heights of a card's title strip (its cover or its text, plus space) and its two lines of text.
fn head(ui: &Ui) -> (f32, [f32; 2]) {
    let lines = [theme::bold(theme::body() + 1.0), FontId::proportional(theme::body() - 1.0)].map(|f| ui.fonts_mut(|x| x.row_height(&f)));
    (COVER.y.max(lines[0] + lines[1] + 4.0) + 16.0, lines)
}

/// The width of the centered column, and the space on its left.
fn column(full: f32) -> (f32, f32) {
    let w = full.min(MAX_W);
    (w, ((full - w) / 2.0).floor())
}

/// Draws in the centered column.
fn centered(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let (w, left) = column(ui.available_width());
    let area = ui.available_rect_before_wrap();
    let area = Rect::from_min_size(area.min + vec2(left, 0.0), vec2(w, area.height()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), add);
}

fn filters(ui: &mut Ui, f: &mut Filter, platforms: &[&str]) {
    theme::toolbar(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        editor::field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut f.search).hint_text("Search games").desired_width(200.0)));
        let pick = |ui: &mut Ui, id: &str, w: f32, cur: &mut u8, opts: &[&str]| {
            editor::combo(ui, id, opts[*cur as usize], w, |ui| {
                for (i, o) in opts.iter().enumerate() {
                    ui.selectable_value(cur, i as u8, *o);
                }
            });
        };
        pick(ui, "shot_src", 130.0, &mut f.source, &["All sources", "Gamut (F12)", "Steam"]);
        let plat = if f.platform.is_empty() { "All platforms".to_string() } else { f.platform.clone() };
        editor::combo(ui, "shot_plat", &plat, 170.0, |ui| {
            ui.selectable_value(&mut f.platform, String::new(), "All platforms");
            for p in platforms {
                ui.selectable_value(&mut f.platform, p.to_string(), *p);
            }
        });
        let periods = [(0, "All time"), (7, "Last 7 days"), (30, "Last 30 days"), (365, "Last year")];
        let label = periods.iter().find(|p| p.0 == f.days).map_or("All time", |p| p.1);
        editor::combo(ui, "shot_days", label, 130.0, |ui| {
            for (d, l) in periods {
                ui.selectable_value(&mut f.days, d, l);
            }
        });
        pick(ui, "shot_sort", 150.0, &mut f.sort, &["Latest first", "By name", "Most screenshots"]);
        if *f != Filter::default() && ui.button("Clear").clicked() {
            *f = Filter::default();
        }
    });
}

/// Platforms of games with screenshots, and the one picked (its last screenshot may have been deleted).
fn platforms<'a>(v: &ShotsView, games: &'a [Game]) -> Vec<&'a str> {
    let with: HashSet<i64> = v.all.iter().map(|s| s.game_id).collect();
    let mut list: Vec<&str> = games
        .iter()
        .filter(|g| !g.hidden && with.contains(&g.id))
        .filter_map(|g| g.platform.as_deref())
        .chain(games.iter().filter_map(|g| g.platform.as_deref()).find(|p| *p == v.filter.platform))
        .collect();
    list.sort_unstable();
    list.dedup();
    list
}

/// Every game with screenshots, in a card each; only the cards and shots on screen are drawn.
pub fn overview(ui: &mut Ui, v: &mut ShotsView, games: &[Game], thumbs: &mut ThumbCache) -> Option<Ask> {
    thumbs.set_width((COVER.x * ui.ctx().pixels_per_point()).round() as u32);
    let platforms = platforms(v, games);
    theme::raised_widgets(ui);
    centered(ui, |ui| filters(ui, &mut v.filter, &platforms));
    let f = v.filter.clone();
    let since = if f.days > 0 { gamut_core::now() - f.days * 86_400 } else { i64::MIN };
    let words: Vec<String> = f.search.to_lowercase().split_whitespace().map(String::from).collect();
    let shown: HashMap<i64, &Game> = games
        .iter()
        .filter(|g| !g.hidden)
        .filter(|g| f.platform.is_empty() || g.platform.as_deref() == Some(f.platform.as_str()))
        .filter(|g| {
            let n = g.name.to_lowercase();
            words.iter().all(|w| n.contains(w.as_str()))
        })
        .map(|g| (g.id, g))
        .collect();
    let mut order: Vec<i64> = Vec::new();
    let mut by_game: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, s) in v.all.iter().enumerate() {
        if !shown.contains_key(&s.game_id) || s.taken < since || (f.source == 1 && s.steam) || (f.source == 2 && !s.steam) {
            continue;
        }
        by_game.entry(s.game_id).or_insert_with(|| {
            order.push(s.game_id);
            Vec::new()
        });
        by_game.get_mut(&s.game_id).unwrap().push(i);
    }
    match f.sort {
        1 => order.sort_by_cached_key(|id| shown[id].name.to_lowercase()),
        2 => order.sort_by_key(|id| std::cmp::Reverse(by_game[id].len())),
        _ => {}
    }
    let n: usize = by_game.values().map(Vec::len).sum();
    ui.add_space(4.0);
    if order.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(ui.available_width().min(640.0));
            if v.all.is_empty() {
                ui.label(RichText::new("No screenshots yet").font(theme::bold(theme::body() + 5.0)).color(TEXT()));
                ui.label(theme::note(KEYS));
            } else {
                ui.label(theme::note("No screenshots match."));
                if ui.button("Clear filters").clicked() {
                    v.filter = Filter::default();
                }
            }
        });
        return None;
    }
    let many = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    centered(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} in {}", many(n, "screenshot"), many(order.len(), "game")));
            ui.label(RichText::new(KEYS).color(TEXT_DIM()));
        });
    });
    ui.add_space(2.0);
    // The scroll area keeps the full width, so the sides scroll too.
    let (width, left) = column(ui.available_width());
    // Without room on the sides, the scrollbar needs some.
    let (width, left) = if left >= 16.0 { (width, left) } else { (width - 16.0, left + 4.0) };
    let inner = width - PAD * 2.0;
    let cols = ((inner + BETWEEN) / (260.0 + BETWEEN)).floor().max(1.0) as usize;
    let shot_w = (inner - BETWEEN * (cols - 1) as f32) / cols as f32;
    let step = vec2(shot_w, (shot_w * 9.0 / 16.0).round()) + egui::Vec2::splat(BETWEEN);
    let (head_h, lines) = head(ui);
    let heights: Vec<f32> = order.iter().map(|id| head_h + PAD * 2.0 + by_game[id].len().div_ceil(cols) as f32 * step.y - BETWEEN).collect();
    let total = heights.iter().map(|h| h + GAP).sum::<f32>();
    let mut ask = None;
    let mut area = egui::ScrollArea::vertical().auto_shrink(false);
    if std::mem::take(&mut v.to_top) {
        area = area.vertical_scroll_offset(0.0);
    }
    let out = area.show_viewport(ui, |ui, view| {
        ui.set_height(total);
        let origin = ui.min_rect().min + vec2(left, 2.0);
        let mut top = 0.0;
        for (&id, &h) in order.iter().zip(&heights) {
            let y = top;
            top += h + GAP;
            if top < view.min.y || y > view.max.y {
                continue;
            }
            let rect = Rect::from_min_size(origin + vec2(0.0, y), vec2(width, h));
            let list = &by_game[&id];
            let latest = crate::util::local_date(v.all[list[0]].taken);
            if card(ui, rect, head_h, lines, shown[&id], &format!("{} · latest {latest}", many(list.len(), "screenshot")), thumbs) {
                ask = Some(Ask::OpenGame(id));
            }
            let first = rect.min + vec2(PAD, head_h + PAD);
            for p in 0..list.len() {
                let shot = Rect::from_min_size(first + vec2((p % cols) as f32, (p / cols) as f32) * step, step - egui::Vec2::splat(BETWEEN));
                if ui.is_rect_visible(shot) {
                    let r = ui.interact(shot, ui.scope_id().with(("shot", &v.all[list[p]].path)), Sense::click());
                    v.draw_thumb(ui, shot, &r, list, p);
                }
            }
        }
    });
    v.to_top = theme::to_top_button(ui, out.inner_rect, out.state.clamped_offset().y);
    if v.to_top {
        ui.ctx().request_repaint();
    }
    ask
}

const KEYS: &str = "Press F12 or PS/Guide + R1 in non-Steam games, and Steam's screenshot key in Steam games.";

/// A game's card, with its name as the title (like `theme::card`, but at a known size); true when the title is clicked.
fn card(ui: &mut Ui, rect: Rect, head_h: f32, lines: [f32; 2], game: &Game, about: &str, thumbs: &mut ThumbCache) -> bool {
    let name = game.name.as_str();
    let strip = Rect::from_min_size(rect.min, vec2(rect.width(), head_h));
    let r = ui.interact(strip, ui.scope_id().with(("shots_of", game.id)), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name}, {about}")));
    let hot = r.hovered() || r.has_focus();
    let w = strip.width() - PAD * 3.0 - COVER.x;
    let title = fit(ui, name, theme::bold(theme::body() + 1.0), if hot { tint::ink(theme::ACCENT(), CARD_HI()) } else { TEXT() }, w);
    let about = fit(ui, about, FontId::proportional(theme::body() - 1.0), TEXT_DIM(), w);
    let p = ui.painter();
    p.add(theme::card_shadow().as_shape(rect, 10));
    p.rect_filled(rect, 10.0, CARD());
    p.add(tint::strip(ui.ctx(), strip.shrink2(vec2(1.0, 0.0)), CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 }));
    p.rect_stroke(rect, 10.0, egui::Stroke::new(1.0, theme::edge()), egui::StrokeKind::Inside);
    // Pixel-aligned at the decoded size, so the texture maps 1:1.
    let ppp = ui.ctx().pixels_per_point();
    let px = (COVER.x * ppp).round();
    let cover = strip.min + vec2(PAD, (head_h - COVER.y) / 2.0 - 1.0);
    let cover = Rect::from_min_size(egui::emath::GuiRounding::round_to_pixels(cover, ppp), vec2(px, (px * 1.5).round()) / ppp);
    match thumbs.get(game.id, game.has_cover) {
        Some(t) => egui::Image::from_texture(t).corner_radius(4).paint_at(ui, cover),
        None => _ = p.rect_filled(cover, 4.0, theme::well()),
    }
    let at = strip.min + vec2(PAD * 2.0 + COVER.x, (head_h - lines[0] - lines[1] - 2.0) / 2.0 - 1.0);
    p.galley(at, title, TEXT());
    p.galley(at + vec2(0.0, lines[0] + 2.0), about, TEXT_DIM());
    r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Open {name}")).clicked()
}

/// Full-size viewer over everything: ←/→ to browse, F for full screen, Esc to close. Runs before other key handling.
/// In full screen the image gets the whole screen, with controls on top that hide while the mouse is still.
pub fn viewer(ctx: &egui::Context, v: &mut ShotsView, games: &[Game]) {
    let Some(vw) = v.viewer.as_ref() else {
        v.sharp.clear();
        v.controls = Controls::default();
        return;
    };
    let gallery = vw.gallery.clone();
    let (n, mut pos) = (gallery.as_ref().map_or(vw.list.len(), |g| g.1.images.len()), vw.pos);
    let (mut close, left, right, mut del) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::Escape),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowRight),
            i.consume_key(egui::Modifiers::NONE, Key::Delete),
        )
    });
    if left && pos > 0 {
        pos -= 1;
    }
    if right && pos + 1 < n {
        pos += 1;
    }
    // None in a gallery: its images can't be deleted or opened.
    let shot = vw.list.get(pos).filter(|_| gallery.is_none()).map(|&i| v.all[i].clone());
    // Not Ctrl+F (search), and holding F counts once.
    let f_key = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::F, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none());
    let mut fs_flip = ctx.input(|i| i.events.iter().any(f_key));
    let mut list = vw.list.clone();
    let screen = ctx.content_rect();
    let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
    let (mouse, pressed, now) = ctx.input(|i| {
        let used = |e: &egui::Event| match e {
            egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } => true,
            egui::Event::Key { key, pressed, .. } => *key == Key::Tab && *pressed,
            _ => false,
        };
        (i.pointer.latest_pos(), i.events.iter().any(used), i.time)
    });
    let (shown, wait) = v.controls.update(full, mouse, pressed, now);
    if let Some(s) = wait {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(s));
    }
    let fade = if full { ctx.animate_bool_with_time(egui::Id::unique("shot_viewer_controls"), shown, 0.25) } else { 1.0 };
    let ppp = ctx.pixels_per_point();
    egui::Area::new(egui::Id::unique("shot_viewer")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let (rect, bg) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(if full { 255 } else { 235 }));
        let area = if full { rect } else { rect.shrink2(vec2(24.0, STRIP)) };
        let mut image = area;
        // This shot, then its neighbours.
        let near = [Some(pos), pos.checked_sub(1), Some(pos + 1)];
        let mut paths: Vec<PathBuf> = near.iter().flatten().filter_map(|p| list.get(*p)).map(|&i| v.all[i].path.clone()).collect();
        let mut small = shot.as_ref().map(|s| s.path.clone());
        let mut lost = false;
        if let Some((_, l)) = &gallery {
            // Only this one is downloaded, not its neighbours.
            let i = &l.images[pos];
            paths = v.gallery.file(&i.full).into_iter().collect();
            small = v.gallery.file(&i.thumb);
            lost = v.gallery.failed(&i.full);
            if let Some(f) = &small {
                v.texture(f, THUMB_W, None);
            }
        }
        v.sharp.want(ui.ctx(), &paths, area, if gallery.is_some() { Look::Gallery } else { Look::Plain });
        // Until it's ready: the image made for the last size, else the thumbnail.
        let thumb = small.and_then(|p| v.tex.get(&(p, THUMB_W))).and_then(|x| x.0.as_ref());
        let sharp = if gallery.is_some() { paths.first() } else { shot.as_ref().map(|s| &s.path) };
        if let Some(t) = sharp.and_then(|p| v.sharp.get(p)).or(thumb) {
            let size = sharp::fit(t.size().map(|v| v as u32), sharp::pixels(area, ppp));
            let r = sharp::place(area, size, ppp);
            ui.painter().add(sharp::shape(t, r));
            image = r;
        } else if lost {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, "Couldn't load this image", FontId::proportional(15.0), TEXT_DIM());
        } else {
            egui::Spinner::new().paint_at(ui, Rect::from_center_size(area.center(), vec2(30.0, 30.0)));
        }
        // Opacity is only for looks: hidden buttons aren't added at all, and fading ones are disabled.
        let mut over = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        over.set_opacity(fade);
        if full {
            let mut shade = egui::Mesh::default();
            let (l, r, top, low) = (rect.left(), rect.right(), rect.top(), rect.top() + STRIP * 2.0);
            for (x, y, a) in [(l, top, 200), (r, top, 200), (l, low, 0), (r, low, 0)] {
                shade.colored_vertex(egui::pos2(x, y), Color32::from_black_alpha(a));
            }
            shade.add_triangle(0, 1, 2);
            shade.add_triangle(1, 2, 3);
            over.painter().add(shade);
        }
        let mut text = String::new();
        if let Some((name, l)) = &gallery {
            text = format!("{name}  ·  {} / {n}  ·  from {}", pos + 1, l.source);
        }
        if let Some(shot) = &shot {
            let name = games.iter().find(|g| g.id == shot.game_id).map_or("", |g| g.name.as_str());
            let when = crate::util::local_date(shot.taken);
            let secs = gamut_core::local(shot.taken).rem_euclid(86_400);
            text = format!("{name}  ·  {when} {:02}:{:02}  ·  {} / {n}{}", secs / 3600, secs / 60 % 60, pos + 1, if shot.steam { "  ·  Steam" } else { "" });
        }
        over.painter().text(rect.min + vec2(24.0, 30.0), Align2::LEFT_CENTER, text, FontId::proportional(15.0), TEXT());
        let bar = Rect::from_min_size(egui::pos2(rect.right() - 520.0, rect.top() + 14.0), vec2(496.0, 32.0));
        let buttons = egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::right_to_left(egui::Align::Center));
        let mut add_buttons = |ui: &mut Ui| {
            if !shown {
                ui.disable();
            }
            if ui.button("Close").clicked() {
                close = true;
            }
            fs_flip |= ui.button(if full { "Exit full screen" } else { "Full screen" }).on_hover_text("F").clicked();
            let Some(shot) = &shot else { return };
            if ui.button("Show in folder").clicked() {
                show_in_folder(&shot.path);
            }
            if ui.button("Open").clicked() {
                let _ = open::that_detached(&shot.path);
            }
            // Steam's shots stay Steam's: it re-syncs them from the cloud.
            let b = ui.add_enabled(!shot.steam, egui::Button::new("Delete"));
            let b = if shot.steam { b.on_disabled_hover_text("Delete Steam screenshots in Steam") } else { b.on_hover_text("Moves it to the Recycle Bin (Del)") };
            del |= b.clicked();
        };
        if fade > 0.0 {
            over.scope_builder(buttons, &mut add_buttons);
        }
        // Arrows on the sides: they work while hidden, so a click there never closes the viewer.
        for (go, at, label) in [(pos > 0, Align2::LEFT_CENTER, "‹"), (pos + 1 < n, Align2::RIGHT_CENTER, "›")] {
            if !go {
                continue;
            }
            let r = at.align_size_within_rect(vec2(56.0, 120.0), rect.shrink(8.0));
            let resp = ui.interact(r, ui.scope_id().with(label), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let c = if full || resp.hovered() { TEXT() } else { TEXT_DIM() };
            if full {
                over.painter().rect_filled(r, 10.0, Color32::from_black_alpha(if resp.hovered() { 200 } else { 130 }));
            }
            over.painter().text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(54.0), c);
            if resp.clicked() {
                pos = if label == "‹" { pos - 1 } else { pos + 1 };
            }
        }
        if !shown {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        if bg.clicked() && !image.contains(bg.interact_pointer_pos().unwrap_or_default()) {
            close = true;
        }
    });
    if let Some(shot) = shot.filter(|s| del && !s.steam) {
        match recycle(&shot) {
            Ok(()) => {
                let gone = list.remove(pos);
                let mut all = (*v.all).clone();
                all.remove(gone);
                v.all = Arc::new(all);
                list.iter_mut().filter(|i| **i > gone).for_each(|i| *i -= 1);
                close |= list.is_empty();
                pos = pos.min(list.len().saturating_sub(1));
            }
            Err(e) => log::warn!("deleting {}: {e:#}", shot.path.display()),
        }
    }
    if fs_flip {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        // Back to how it was: nothing to undo.
        v.was_full = (v.was_full != Some(!full)).then_some(full);
    }
    v.viewer = (!close).then_some(Viewer { list, pos, gallery });
    if close {
        if let Some(was) = v.was_full.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(was));
        }
        v.sharp.clear();
        v.controls = Controls::default();
    }
}

/// Sends a Gamut shot and its preview to the Recycle Bin.
fn recycle(shot: &Shot) -> anyhow::Result<()> {
    let mut files = vec![shot.path.clone()];
    files.extend(shot.thumb.clone());
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::*;
        // Double-null-terminated list of paths.
        let mut from: Vec<u16> = files.iter().flat_map(|f| f.as_os_str().encode_wide().chain([0])).collect();
        from.push(0);
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: windows::core::PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
            ..Default::default()
        };
        // SAFETY: `from` outlives the call.
        let r = unsafe { SHFileOperationW(&mut op) };
        anyhow::ensure!(r == 0 && !op.fAnyOperationsAborted.as_bool(), "Recycle Bin refused (code {r})");
    }
    #[cfg(not(windows))]
    for f in files {
        std::fs::remove_file(f)?;
    }
    Ok(())
}

/// Explorer with the file selected (`/select,"path"` must reach it unquoted as a whole).
fn show_in_folder(path: &std::path::Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }
    #[cfg(not(windows))]
    let _ = open::that_detached(path.parent().unwrap_or(path));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Shape};

    fn view(counts: &[usize]) -> (ShotsView, Vec<Game>) {
        let long = "A name that is so long it has to be cut off, wherever it happens to be shown";
        let games = (0..counts.len()).map(|i| Game { id: i as i64, platform: Some(long.into()), ..Game::new_custom([long, "Short"][i % 2].into(), None) }).collect();
        let shot = |game: usize, n: usize| Shot { game_id: game as i64, path: format!("{game}-{n}").into(), thumb: None, taken: 1_790_000_000, steam: false };
        let mut v = ShotsView::new();
        v.all = Arc::new(counts.iter().enumerate().flat_map(|(g, n)| (0..*n).map(move |i| shot(g, i))).collect());
        (v, games)
    }

    /// The viewer alone, on real image files.
    struct Open {
        ctx: egui::Context,
        v: ShotsView,
        games: Vec<Game>,
        full: bool,
        ppp: f32,
        /// Physical pixels.
        screen: [u32; 2],
        now: f64,
        dir: PathBuf,
        shapes: Vec<egui::epaint::ClippedShape>,
        /// Textures uploaded so far, by id.
        up: HashMap<egui::TextureId, egui::epaint::ImageDelta>,
        cursor: egui::CursorIcon,
        commands: Vec<egui::ViewportCommand>,
    }

    impl Open {
        fn new(name: &str, full: bool, ppp: f32, screen: [u32; 2], images: &[[u32; 2]]) -> Self {
            let dir = std::env::temp_dir().join(format!("gamut-viewer-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (mut v, games) = view(&[images.len()]);
            let mut all = (*v.all).clone();
            for (i, (shot, [w, h])) in all.iter_mut().zip(images).enumerate() {
                shot.path = dir.join(format!("{i}.png"));
                // Fine detail, different in each image.
                let px = |x: u32, y: u32| image::Rgb([(x * 37 + y * 91) as u8, (x * y) as u8 ^ 85, i as u8 * 60]);
                image::RgbImage::from_fn(*w, *h, px).save(&shot.path).unwrap();
            }
            v.all = Arc::new(all);
            v.viewer = Some(Viewer { list: (0..images.len()).collect(), pos: 0, gallery: None });
            let ctx = egui::Context::default();
            Open { ctx, v, games, full, ppp, screen, now: 1.0, dir, shapes: vec![], up: HashMap::new(), cursor: Default::default(), commands: vec![] }
        }

        fn points(&self) -> Rect {
            Rect::from_min_size(pos2(0.0, 0.0), vec2(self.screen[0] as f32, self.screen[1] as f32) / self.ppp)
        }

        fn frame(&mut self, step: f64, events: Vec<egui::Event>) {
            self.now += step;
            let mut input = egui::RawInput { screen_rect: Some(self.points()), time: Some(self.now), events, max_texture_side: Some(8192), ..Default::default() };
            let vp = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            (vp.fullscreen, vp.native_pixels_per_point) = (Some(self.full), Some(self.ppp));
            let (v, games) = (&mut self.v, &self.games);
            let mut out = self.ctx.run_ui(input, |ui| viewer(&ui.ctx().clone(), v, games));
            for (id, d) in out.textures_delta.set.drain() {
                self.up.extend(d.into_iter().last().map(|d| (id, d)));
            }
            out.textures_delta.clear();
            self.cursor = out.platform_output.cursor_icon;
            self.commands = out.viewport_output.remove(&egui::ViewportId::ROOT).map(|o| o.commands).unwrap_or_default();
            self.shapes = out.shapes;
        }

        fn key(&mut self, key: Key) {
            self.frame(0.05, vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        }

        fn move_to(&mut self, at: egui::Pos2) {
            self.frame(0.05, vec![egui::Event::PointerMoved(at)]);
        }

        /// Presses and lets go without moving the mouse.
        fn click(&mut self, at: egui::Pos2) {
            for pressed in [true, false] {
                self.frame(0.05, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
        }

        /// Waits for the worker threads until the image shown has this size.
        fn wait_for(&mut self, size: [usize; 2]) {
            // Past the fade when the viewer opens.
            (0..5).for_each(|_| self.frame(0.1, vec![]));
            let start = std::time::Instant::now();
            loop {
                self.frame(0.01, vec![]);
                if self.image().is_some_and(|(t, _)| self.up[&t].image.size() == size) {
                    return;
                }
                assert!(start.elapsed().as_secs() < 60, "no {size:?} image");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        fn meshes(&self) -> impl Iterator<Item = &egui::Mesh> {
            self.shapes.iter().filter_map(|c| if let Shape::Mesh(m) = &c.shape { Some(&**m) } else { None })
        }

        /// The image's texture and where it's drawn.
        fn image(&self) -> Option<(egui::TextureId, Rect)> {
            let m = self.meshes().find(|m| m.texture_id != egui::TextureId::default())?;
            assert!(m.vertices.len() == 4 && m.vertices.iter().all(|v| v.color == Color32::WHITE));
            assert!(m.vertices[0].uv == pos2(0.0, 0.0) && m.vertices[3].uv == pos2(1.0, 1.0));
            Some((m.texture_id, m.calc_bounds()))
        }

        /// A button that's shown.
        fn button(&self, label: &str) -> Option<Rect> {
            self.shapes.iter().find_map(|c| match &c.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                _ => None,
            })
        }

        fn pos(&self) -> Option<usize> {
            self.v.viewer.as_ref().map(|v| v.pos)
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn full_screen_shows_a_screen_sized_shot_pixel_for_pixel() {
        let _colors = theme::COLORS.read();
        for ppp in [1.0, 1.35] {
            let mut o = Open::new(&format!("exact-{ppp}"), true, ppp, [688, 288], &[[688, 288], [917, 384]]);
            o.wait_for([688, 288]);
            let (id, r) = o.image().unwrap();
            assert!(r.min.to_vec2().length() < 0.001 && (r.size() * ppp - vec2(688.0, 288.0)).length() < 0.01, "{r:?}");
            let d = &o.up[&id];
            assert!(d.options.mipmap_mode.is_none() && d.pos.is_none());
            let egui::ImageData::Color(shown) = &d.image;
            let file = image::open(o.dir.join("0.png")).unwrap().into_rgb8();
            assert!(shown.pixels.iter().zip(file.pixels()).all(|(a, b)| [a.r(), a.g(), a.b(), a.a()] == [b[0], b[1], b[2], 255]));
            // Larger than the screen: resized to fill it exactly.
            o.key(Key::ArrowRight);
            o.wait_for([688, 288]);
            assert!(o.image().unwrap().0 != id && o.pos() == Some(1));
        }
    }

    #[test]
    fn a_window_shows_the_old_size_until_the_new_one_is_ready() {
        let _colors = theme::COLORS.read();
        let mut o = Open::new("resize", false, 1.25, [1000, 800], &[[1600, 900]]);
        // 24 and 64 points of margin on each side.
        o.wait_for([940, 529]);
        let first = o.image().unwrap();
        let start = first.1.min.to_vec2() * 1.25;
        assert!((start - start.round()).length() < 0.01, "{start:?}");
        o.screen = [1300, 800];
        for _ in 0..5 {
            o.frame(0.01, vec![]);
            let now = o.image().unwrap();
            assert!(now.0 == first.0 && now.1.width() > first.1.width(), "{now:?}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        o.frame(0.2, vec![]);
        o.wait_for([1138, 640]);
        assert!(o.image().unwrap().0 != first.0);
        // A minimized window asks for nothing.
        let before = o.image().unwrap().0;
        o.screen = [10, 10];
        for _ in 0..20 {
            o.frame(0.1, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(o.image().unwrap().0 == before);
        // Closing frees every image.
        o.screen = [1300, 800];
        o.key(Key::Escape);
        assert!(o.v.viewer.is_none() && o.v.sharp.get(&o.v.all[0].path).is_none());
    }

    #[test]
    fn full_screen_controls_hide_while_the_mouse_is_still() {
        let _colors = theme::COLORS.read();
        let mut o = Open::new("hide", true, 1.0, [1280, 720], &[[128, 72], [128, 72], [128, 36]]);
        o.wait_for([1280, 720]);
        o.move_to(pos2(640.0, 400.0));
        o.frame(0.1, vec![]);
        let delete = o.button("Delete").unwrap().center();
        assert!(o.cursor != egui::CursorIcon::None);
        let idle = |o: &mut Open| {
            for _ in 0..30 {
                o.frame(0.1, vec![]);
            }
            assert!(o.button("Delete").is_none() && o.button("Close").is_none() && o.cursor == egui::CursorIcon::None);
        };
        idle(&mut o);
        // Browsing with the keyboard or a controller doesn't bring them back.
        o.key(Key::ArrowRight);
        assert!(o.pos() == Some(1) && o.button("Close").is_none());
        // Moving the mouse does. A still mouse on a button doesn't keep them: it's there after "Full screen".
        o.move_to(delete);
        o.frame(0.1, vec![]);
        assert!(o.button("Delete").is_some() && o.cursor != egui::CursorIcon::None);
        idle(&mut o);
        o.move_to(pos2(1240.0, 360.0));
        idle(&mut o);
        // A hidden arrow still works, and shows the controls.
        o.click(pos2(1240.0, 360.0));
        o.frame(0.1, vec![]);
        assert!(o.pos() == Some(2) && o.button("Close").is_some());
        // So does Tab, to reach them without a mouse.
        idle(&mut o);
        o.key(Key::Tab);
        o.frame(0.1, vec![]);
        assert!(o.button("Close").is_some());
        // Windowed: they never hide.
        o.full = false;
        for _ in 0..30 {
            o.frame(0.1, vec![]);
        }
        assert!(o.button("Delete").is_some() && o.cursor != egui::CursorIcon::None);
        // Back in full screen: shown at first.
        o.full = true;
        for _ in 0..8 {
            o.frame(0.1, vec![]);
        }
        assert!(o.button("Delete").is_some());
        idle(&mut o);
    }

    #[test]
    fn f_toggles_full_screen() {
        let _colors = theme::COLORS.read();
        let mut o = Open::new("f-key", false, 1.0, [1280, 720], &[[128, 72]]);
        o.frame(0.1, vec![]);
        let press = |o: &mut Open, pressed, modifiers| {
            o.frame(0.1, vec![egui::Event::Key { key: Key::F, physical_key: None, pressed, repeat: false, modifiers }]);
            o.commands.iter().filter(|c| matches!(c, egui::ViewportCommand::Fullscreen(_))).cloned().collect::<Vec<_>>()
        };
        for on in [true, false] {
            assert_eq!(press(&mut o, true, egui::Modifiers::NONE), [egui::ViewportCommand::Fullscreen(on)]);
            assert!(o.v.was_full == on.then_some(false) && o.pos() == Some(0));
            o.full = on;
            // Held down, then let go.
            assert!(press(&mut o, true, egui::Modifiers::NONE).is_empty());
            assert!(press(&mut o, false, egui::Modifiers::NONE).is_empty());
        }
        assert!(press(&mut o, true, egui::Modifiers::COMMAND).is_empty() && o.v.was_full.is_none());

        // Big screen is already in full screen: closing the viewer leaves it there, however often F was pressed.
        for (presses, undo) in [(0, vec![]), (1, vec![egui::ViewportCommand::Fullscreen(true)]), (2, vec![])] {
            let mut o = Open::new("f-key-big", true, 1.0, [1280, 720], &[[128, 72]]);
            o.frame(0.1, vec![]);
            for _ in 0..presses {
                press(&mut o, true, egui::Modifiers::NONE);
                o.full = !o.full;
                press(&mut o, false, egui::Modifiers::NONE);
            }
            o.key(Key::Escape);
            let sent: Vec<_> = o.commands.iter().filter(|c| matches!(c, egui::ViewportCommand::Fullscreen(_))).cloned().collect();
            assert!(o.pos().is_none() && sent == undo, "{presses}: {sent:?}");
        }
    }

    #[test]
    fn hidden_buttons_cannot_be_used() {
        let _colors = theme::COLORS.read();
        let mut o = Open::new("hidden", true, 1.0, [1280, 720], &[[128, 72]]);
        o.wait_for([1280, 720]);
        o.move_to(pos2(640.0, 400.0));
        o.frame(0.1, vec![]);
        let close = o.button("Close").unwrap().center();
        for _ in 0..30 {
            o.frame(0.1, vec![]);
        }
        // A touch lands on the hidden button without any movement first. (Not Delete: a bug would recycle the file.)
        o.click(close);
        assert!(o.pos() == Some(0));
        o.frame(0.1, vec![]);
        o.click(close);
        assert!(o.pos().is_none());
    }

    #[test]
    fn clicks_off_the_image_close_the_viewer() {
        let _colors = theme::COLORS.read();
        // (full screen, where, closes): 1280x640 of image in a 1280x720 screen.
        for (full, at, closes) in [
            (true, pos2(640.0, 400.0), false),
            (true, pos2(640.0, 45.0), false),
            (true, pos2(640.0, 710.0), true),
            (false, pos2(640.0, 400.0), false),
            (false, pos2(640.0, 75.0), false),
            (false, pos2(640.0, 710.0), true),
        ] {
            let mut o = Open::new("outside", full, 1.0, [1280, 720], &[[128, 64]]);
            o.v.was_full = full.then_some(false);
            let w = if full { [1280, 640] } else { [1184, 592] };
            o.wait_for(w);
            o.move_to(at);
            o.click(at);
            assert_eq!(o.v.viewer.is_none(), closes, "full screen: {full}, at {at:?}");
            // Leaves full screen if the viewer turned it on.
            let left = o.commands.iter().any(|c| *c == egui::ViewportCommand::Fullscreen(false));
            assert!(left == (full && closes) && o.v.was_full.is_some() == (full && !closes));
        }
    }

    fn pictures(n: usize) -> Vec<(gamut_core::gallery::Image, Option<[PathBuf; 2]>)> {
        (0..n).map(|i| (gamut_core::gallery::Image { thumb: format!("t{i}"), full: format!("f{i}") }, None)).collect()
    }

    fn family() -> Family {
        Family::new([&Game::new_custom("Foo".into(), None)]).unwrap()
    }

    #[test]
    fn gallery_shows_one_row_and_loads_whats_in_view() {
        let fam = family();
        let mut v = ShotsView::new();
        // 1000 wide: 3 in a row. Only 400 points are visible.
        let mut run = crate::dialog::testing::Run::new(vec2(1000.0, 400.0));
        let mut height = 0.0;
        macro_rules! draw {
            () => {
                &mut |ctx: &egui::Context| {
                    v.begin_frame(ctx);
                    let area = egui::Area::new(egui::Id::unique("gallery")).fixed_pos(pos2(0.0, 0.0)).constrain(false);
                    area.show(ctx, |ui| {
                        ui.set_width(1000.0);
                        ui.set_clip_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 400.0)));
                        gallery(ui, &mut v, &fam);
                        height = ui.min_rect().height();
                    });
                }
            };
        }
        let labels = |run: &crate::dialog::testing::Run| run.texts().into_iter().map(|t| t.0).collect::<Vec<_>>();
        // Nothing known, and nothing being looked for: no card.
        run.frames(draw!());
        assert!(labels(&run).is_empty());
        let empty = height;
        // Looking: a row of empty boxes as tall as the images, so nothing moves when they come.
        v.gallery = Gallery::sample(&fam, &[], true);
        run.frames(draw!());
        assert_eq!(labels(&run), ["Gallery"]);
        let row = height;
        assert!(row > empty + 150.0);
        assert!(v.gallery.wanted().is_empty());

        v.gallery = Gallery::sample(&fam, &pictures(3), false);
        run.frames(draw!());
        assert_eq!((labels(&run), height), (vec!["Gallery".to_string()], row), "all of them fit");
        v.gallery = Gallery::sample(&fam, &pictures(12), false);
        run.frames(draw!());
        assert_eq!((labels(&run), height), (vec!["Gallery".to_string(), "Show all 12".into()], row));
        assert_eq!(v.gallery.wanted(), ["t0", "t1", "t2"], "small ones, in the first row");
        run.click("Show all 12", draw!());
        run.frames(draw!());
        assert!(v.gallery.all && labels(&run).contains(&"Show less".to_string()) && height > row * 3.0);
        assert_eq!(v.gallery.wanted(), ["t0", "t1", "t2", "t3", "t4", "t5"], "two rows are in view");
        run.click("Show less", draw!());
        run.frames(draw!());
        assert_eq!((v.gallery.all, height), (false, row));

        run.click_at(pos2(500.0, 120.0), draw!());
        let vw = v.viewer.as_ref().unwrap();
        assert_eq!((vw.pos, vw.gallery.as_ref().map(|g| g.0.as_str())), (1, Some("Foo")));
        assert!(v.gallery.wanted().iter().all(|u| u.starts_with('t')));
    }

    #[test]
    fn gallery_images_are_dropped_with_the_game() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gamut-gallery-tex-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // As downloaded: a JPEG, whatever its name says.
        let files: Vec<PathBuf> = (0..4).map(|i| dir.join(format!("{i}.img"))).collect();
        for f in &files {
            image::RgbImage::new(600, 338).save_with_format(f, image::ImageFormat::Jpeg).unwrap();
        }
        let file = files[0].clone();
        let mut v = ShotsView::new();
        let fam = family();
        let images: Vec<_> = pictures(4).into_iter().zip(&files).map(|(p, f)| (p.0, Some([f.clone(), f.clone()]))).collect();
        let shot = (dir.join("own.png"), THUMB_W);
        v.tex.insert(shot.clone(), (None, 0));
        // The viewer's preview of a gallery image.
        let preview = (file.clone(), THUMB_W);
        v.tex.insert(preview.clone(), (None, 0));
        let mut run = crate::dialog::testing::Run::new(vec2(1000.0, 400.0));
        let mut draw = |v: &mut ShotsView, fam: &Family| {
            run.frames(&mut |ctx: &egui::Context| {
                v.begin_frame(ctx);
                egui::Area::new(egui::Id::unique("gallery")).show(ctx, |ui| {
                    ui.set_width(1000.0);
                    // Only the first row is in view.
                    ui.set_clip_rect(Rect::from_min_size(ui.min_rect().min, vec2(1000.0, 150.0)));
                    gallery(ui, v, fam);
                });
            });
        };
        // A change to the same game keeps the preview.
        v.gallery = Gallery::sample(&fam, &images, false);
        v.gallery.reset();
        draw(&mut v, &fam);
        assert!(v.tex.contains_key(&preview));

        v.gallery = Gallery::sample(&fam, &images, false);
        v.gallery.all = true;
        for _ in 0..1000 {
            draw(&mut v, &fam);
            if files.iter().all(|f| v.tiles.get(f).is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Made for exactly the pixels it covers: a third of the row.
        let [w, h] = v.tiles.get(&file).unwrap().size();
        assert!((300..330).contains(&w) && h.abs_diff(w * 9 / 16) <= 1, "{w} x {h}");
        assert!(v.tiles.get(&files[3]).is_some(), "out of view, but already downloaded");
        assert_eq!(v.tiles.asked, Some(Look::Tile));
        draw(&mut v, &Family::new([&Game { id: 7, ..Game::new_custom("Bar".into(), None) }]).unwrap());
        assert!(v.tiles.get(&file).is_none() && !v.tex.contains_key(&preview) && v.tex.contains_key(&shot), "screenshots stay");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gallery_in_the_viewer_deletes_nothing() {
        let mut o = Open::new("gallery", false, 1.0, [1600, 900], &[[800, 450], [640, 360]]);
        let files: Vec<PathBuf> = o.v.all.iter().map(|s| s.path.clone()).collect();
        let images: Vec<_> = pictures(3).into_iter().enumerate().map(|(i, p)| (p.0, (i == 1).then(|| [files[1].clone(), files[0].clone()]))).collect();
        o.v.gallery = Gallery::sample(&family(), &images, false);
        let list = o.v.gallery.list().unwrap();
        o.v.viewer = Some(Viewer { list: vec![], pos: 0, gallery: Some(("Foo".into(), list)) });
        (0..5).for_each(|_| o.frame(0.1, vec![]));
        // Only this image, not its neighbours.
        assert_eq!(o.v.gallery.wanted(), ["f0", "t0"]);
        assert_eq!(o.v.sharp.asked, Some(Look::Gallery));
        assert!(o.button("Foo  ·  1 / 3  ·  from Steam").is_some() && o.image().is_none());
        for label in ["Delete", "Open", "Show in folder"] {
            assert!(o.button(label).is_none(), "{label}");
        }
        assert!(o.button("Full screen").is_some() && o.button("Close").is_some());
        o.key(Key::ArrowLeft);
        o.key(Key::ArrowRight);
        // The full image, once it's decoded.
        let [w, h] = sharp::fit([800, 450], [1600 - 48, 900 - 2 * STRIP as u32]);
        o.wait_for([w as usize, h as usize]);
        o.key(Key::Delete);
        o.frame(0.1, vec![]);
        assert!(o.v.all.len() == 2 && files.iter().all(|f| f.exists()));
        // New screenshots don't change what's shown.
        o.v.set_all(Arc::new(vec![]));
        assert_eq!(o.pos(), Some(1));
        for _ in 0..3 {
            o.key(Key::ArrowRight);
        }
        assert_eq!(o.pos(), Some(2));
        o.v.gallery.fail("f2");
        o.v.gallery.begin_frame();
        (0..3).for_each(|_| o.frame(0.1, vec![]));
        assert!(o.button("Couldn't load this image").is_some());
        o.key(Key::Escape);
        assert!(o.v.viewer.is_none() && files.iter().all(|f| f.exists()));
    }

    #[test]
    fn cards_hold_their_title_and_shots() {
        let _colors = theme::COLORS.read();
        let dir = std::env::temp_dir().join(format!("gamut-shots-ui-{}", std::process::id()));
        let counts = [1, 2, 13, 1, 1];
        for (w, per_row) in [(360.0, 1), (700.0, 2), (1280.0, 4), (1800.0, 6), (3440.0, 6)] {
            let ctx = egui::Context::default();
            let (mut v, games) = view(&counts);
            let mut thumbs = ThumbCache::new(&ctx, gamut_core::Paths::at(dir.clone()).unwrap(), 0);
            let mut shapes = Vec::new();
            for i in 0..3 {
                let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 20_000.0));
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(i as f64), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    _ = overview(ui, &mut v, &games, &mut thumbs);
                });
                out.textures_delta.clear();
                shapes = out.shapes;
            }
            // Cards are outlined; shots are filled squares with a radius of 6.
            let (mut cards, mut shots, mut titles): (Vec<Rect>, Vec<Rect>, Vec<Rect>) = Default::default();
            for c in &shapes {
                let r = match &c.shape {
                    Shape::Text(t) if !t.galley.text().trim().is_empty() => t.visual_bounding_rect(),
                    Shape::Rect(r) if r.blur_width == 0.0 => r.rect,
                    _ => continue,
                };
                assert!(r.left() >= 0.0 && r.right() <= w + 1.0, "at {w}: {:?}", c.shape);
                match &c.shape {
                    Shape::Rect(s) if s.corner_radius == CornerRadius::same(10) && s.fill == CARD() => cards.push(r),
                    Shape::Rect(s) if s.corner_radius == CornerRadius::same(6) && s.fill == CARD_HI() && r.height() > 100.0 => shots.push(r),
                    Shape::Text(t) if t.galley.text().contains("· latest") => titles.push(r),
                    _ => {}
                }
            }
            assert_eq!((cards.len(), shots.len(), titles.len()), (5, 18, 5), "at {w}");
            for c in &cards {
                // Centered, or next to the scrollbar.
                let (left, width) = if w > MAX_W { ((w - MAX_W) / 2.0, MAX_W) } else { (4.0, w - 16.0) };
                assert_eq!((c.left(), c.width()), (left, width), "at {w}");
            }
            let big = cards.iter().max_by(|a, b| a.height().total_cmp(&b.height())).unwrap();
            let top = shots.iter().filter(|s| big.contains_rect(**s)).map(|s| s.top()).fold(f32::MAX, f32::min);
            assert_eq!(shots.iter().filter(|s| s.top() == top).count(), per_row, "at {w}");
            for (i, a) in cards.iter().enumerate() {
                assert!(cards[i + 1..].iter().all(|b| !a.y_range().intersects(b.y_range())), "cards side by side at {w}");
            }
            for (r, what) in shots.iter().map(|r| (r, "shot")).chain(titles.iter().map(|r| (r, "title"))) {
                assert!(cards.iter().any(|c| c.contains_rect(*r)), "a {what} outside its card at {w}: {r:?}");
            }
            for (i, a) in shots.iter().enumerate() {
                assert!(titles.iter().chain(&shots[i + 1..]).all(|b| !a.intersects(*b)), "shots overlap at {w}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clickable_things_show_a_hand() {
        let _colors = theme::COLORS.read();
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("gamut-shots-hand-{}", std::process::id()));
        let mut thumbs = ThumbCache::new(&ctx, gamut_core::Paths::at(dir.clone()).unwrap(), 0);
        let (mut v, games) = view(&[2]);
        let mut t = 0.0;
        let mut frame = |at: egui::Pos2| {
            t += 1.0;
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 900.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(t), events: vec![egui::Event::PointerMoved(at)], ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| _ = overview(ui, &mut v, &games, &mut thumbs));
            out.textures_delta.clear();
            out
        };
        frame(pos2(1.0, 1.0));
        let out = frame(pos2(1.0, 1.0));
        assert_eq!(out.platform_output.cursor_icon, egui::CursorIcon::Default);
        let text = |want: &str| {
            out.shapes.iter().find_map(|c| match &c.shape {
                Shape::Text(t) if t.galley.text().contains(want) => Some(t.visual_bounding_rect().center()),
                _ => None,
            })
        };
        let shot = out.shapes.iter().find_map(|c| match &c.shape {
            Shape::Rect(s) if s.corner_radius == CornerRadius::same(6) && s.fill == CARD_HI() && s.rect.height() > 100.0 => Some(s.rect.center()),
            _ => None,
        });
        for (what, at) in [("shot", shot), ("title", text("· latest")), ("dropdown", text("All sources"))] {
            let at = at.unwrap_or_else(|| panic!("no {what}"));
            frame(at);
            assert_eq!(frame(at).platform_output.cursor_icon, egui::CursorIcon::PointingHand, "{what}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn platforms_have_screenshots() {
        let (mut v, mut games) = view(&[1, 0, 2, 1]);
        for (g, p) in games.iter_mut().zip(["PC", "Switch", "PS2", "Hidden"]) {
            g.platform = Some(p.into());
        }
        games[3].hidden = true;
        assert_eq!(platforms(&v, &games), ["PC", "PS2"]);
        // Other filters don't matter, and the picked one stays.
        v.filter = Filter { search: "zzz".into(), platform: "Switch".into(), ..Filter::default() };
        assert_eq!(platforms(&v, &games), ["PC", "PS2", "Switch"]);
    }

    #[test]
    fn says_why_its_empty() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("gamut-shots-empty-{}", std::process::id()));
        let mut thumbs = ThumbCache::new(&ctx, gamut_core::Paths::at(dir.clone()).unwrap(), 0);
        let mut texts = |v: &mut ShotsView, games: &[Game]| {
            let mut found = Vec::new();
            for _ in 0..2 {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| _ = overview(ui, v, games, &mut thumbs));
                out.textures_delta.clear();
                found = out.shapes.iter().filter_map(|c| if let Shape::Text(t) = &c.shape { Some(t.galley.text().to_string()) } else { None }).collect();
            }
            found
        };
        let (mut v, games) = view(&[]);
        assert!(texts(&mut v, &games).iter().any(|t| t == "No screenshots yet"));
        let (mut v, games) = view(&[2]);
        v.filter.search = "zzz".into();
        assert!(texts(&mut v, &games).iter().any(|t| t == "Clear filters"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
