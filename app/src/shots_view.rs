//! Screenshots: a game's tab (grouped by day), the all-games tab (grouped by game) and a full-size viewer.
//! Thumbnails decode on worker threads, only for what's on screen.
use crate::stats_tab::fit;
use crate::theme::{self, CARD, CARD_HI, TEXT, TEXT_DIM};
use crate::thumbs::ThumbCache;
use crate::{editor, tint};
use crossbeam_channel::{unbounded, Receiver, Sender};
use egui::{vec2, Align2, Color32, ColorImage, CornerRadius, FontId, Key, Rect, RichText, Sense, TextureHandle, Ui};
use gamut_core::screenshots::Shot;
use gamut_core::Game;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

const THUMB_W: u32 = 640;
const FULL_W: u32 = 3840;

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
    /// The viewer put the window in full screen (undone when it closes).
    full_screen: bool,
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
    /// Indices into `all`.
    list: Vec<usize>,
    pos: usize,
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
        ShotsView { all: Arc::new(Vec::new()), tex: HashMap::new(), req, done, frame: 0, viewer: None, full_screen: false, filter: Filter::default(), to_top: false }
    }

    /// New index; an open viewer keeps its shots (found by path).
    pub fn set_all(&mut self, all: Arc<Vec<Shot>>) {
        if let Some(vw) = self.viewer.take() {
            let at: HashMap<&PathBuf, usize> = all.iter().enumerate().map(|(i, s)| (&s.path, i)).collect();
            let cur = &self.all[vw.list[vw.pos]].path;
            let list: Vec<usize> = vw.list.iter().filter_map(|&i| at.get(&self.all[i].path).copied()).collect();
            let pos = at.get(cur).and_then(|c| list.iter().position(|i| i == c)).unwrap_or(vw.pos.min(list.len().saturating_sub(1)));
            self.viewer = (!list.is_empty()).then_some(Viewer { list, pos });
        }
        self.all = all;
    }

    pub fn count(&self, game: i64) -> usize {
        self.all.iter().filter(|s| s.game_id == game).count()
    }

    /// Uploads finished decodes and drops textures unseen for a while.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        while let Ok((k, img)) = self.done.try_recv() {
            let opts = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
            let t = img.map(|i| ctx.load_texture(format!("shot:{}:{}", k.0.display(), k.1), i, opts));
            self.tex.insert(k, (t, self.frame));
            ctx.request_repaint();
        }
        // Full-size images (tens of MB) go as soon as they're off screen; thumbnails past 300.
        let (f, many) = (self.frame, self.tex.len() > 300);
        self.tex.retain(|(_, w), (t, seen)| t.is_none() || f - *seen < if *w == FULL_W { 3 } else if many { 120 } else { u64::MAX });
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
        let radius = CornerRadius::same(6);
        ui.painter().rect_filled(rect, radius, CARD_HI());
        if let Some(t) = self.texture(&path, THUMB_W, preview.as_ref()) {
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
            ui.painter().rect_stroke(rect, radius, egui::Stroke::new(2.0, theme::ACCENT()), egui::StrokeKind::Inside);
        }
        if r.clicked() {
            self.viewer = Some(Viewer { list: list.to_vec(), pos });
        }
    }
}

fn tile_size(width: f32) -> (usize, egui::Vec2) {
    let cols = ((width + 8.0) / (240.0 + 8.0)).floor().max(1.0) as usize;
    let w = (width - 8.0 * (cols - 1) as f32) / cols as f32;
    (cols, vec2(w, (w * 9.0 / 16.0).round()))
}

fn day(taken: i64) -> i64 {
    (taken + gamut_core::utc_offset()).div_euclid(86_400)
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
            let latest = crate::util::date(v.all[list[0]].taken + gamut_core::utc_offset());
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

/// Full-size viewer over everything: ←/→ to browse, Esc to close. Runs before other key handling.
pub fn viewer(ctx: &egui::Context, v: &mut ShotsView, games: &[Game]) {
    let Some(vw) = v.viewer.as_ref() else { return };
    let (n, mut pos) = (vw.list.len(), vw.pos);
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
    let shot = v.all[vw.list[pos]].clone();
    let mut fs_toggle = None;
    let mut list = vw.list.clone();
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("shot_viewer")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let (rect, bg) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(235));
        let area = rect.shrink2(vec2(24.0, 64.0));
        // The thumbnail shows until the full image is decoded.
        let full = v.texture(&shot.path, FULL_W, None);
        let thumb = v.tex.get(&(shot.path.clone(), THUMB_W)).and_then(|x| x.0.clone());
        if let Some(t) = full.or(thumb) {
            let [tw, th] = t.size().map(|v| v as f32);
            let s = (area.width() / tw).min(area.height() / th);
            let r = Rect::from_center_size(area.center(), vec2(tw * s, th * s));
            egui::Image::new(&t).paint_at(ui, r);
        } else {
            ui.put(Rect::from_center_size(area.center(), vec2(30.0, 30.0)), egui::Spinner::new());
        }
        let name = games.iter().find(|g| g.id == shot.game_id).map_or("", |g| g.name.as_str());
        let when = crate::util::date(shot.taken + gamut_core::utc_offset());
        let secs = (shot.taken + gamut_core::utc_offset()).rem_euclid(86_400);
        let text = format!("{name}  ·  {when} {:02}:{:02}  ·  {} / {n}{}", secs / 3600, secs / 60 % 60, pos + 1, if shot.steam { "  ·  Steam" } else { "" });
        ui.painter().text(rect.min + vec2(24.0, 30.0), Align2::LEFT_CENTER, text, FontId::proportional(15.0), TEXT());
        let bar = Rect::from_min_size(egui::pos2(rect.right() - 520.0, rect.top() + 14.0), vec2(496.0, 32.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            if ui.button("Close").clicked() {
                close = true;
            }
            let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
            if ui.button(if full { "Exit full screen" } else { "Full screen" }).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                fs_toggle = Some(!full);
            }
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
        });
        // Arrows on the sides.
        for (go, at, label) in [(pos > 0, Align2::LEFT_CENTER, "‹"), (pos + 1 < n, Align2::RIGHT_CENTER, "›")] {
            if !go {
                continue;
            }
            let r = at.align_size_within_rect(vec2(56.0, 120.0), rect.shrink(8.0));
            let resp = ui.interact(r, ui.scope_id().with(label), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let c = if resp.hovered() { TEXT() } else { TEXT_DIM() };
            ui.painter().text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(54.0), c);
            if resp.clicked() {
                pos = if label == "‹" { pos - 1 } else { pos + 1 };
            }
        }
        if bg.clicked() && !area.contains(bg.interact_pointer_pos().unwrap_or_default()) {
            close = true;
        }
        // Preload the neighbours.
        for p in [pos.wrapping_sub(1), pos + 1] {
            if let Some(&i) = list.get(p) {
                let path = v.all[i].path.clone();
                let _ = v.texture(&path, FULL_W, None);
            }
        }
    });
    if del && !shot.steam {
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
    if let Some(on) = fs_toggle {
        v.full_screen = on;
    }
    if close && v.full_screen {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        v.full_screen = false;
    }
    v.viewer = (!close).then_some(Viewer { list, pos });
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
