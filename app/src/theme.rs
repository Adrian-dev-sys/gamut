//! Colors, type scale and small styling helpers shared by every view.
use crate::tint;
use egui::{Color32, Context, CornerRadius, FontId, Margin, RichText, Shadow, Stroke, TextStyle};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The palette: built-in colors, overridable from `theme.toml` (hot-reloaded).
const DEFAULTS: [(&str, Color32); 11] = [
    ("accent", Color32::from_rgb(110, 140, 255)),
    // Second gradient stop, used sparingly (logo, top bar edge).
    ("accent_2", Color32::from_rgb(176, 112, 255)),
    ("background", Color32::from_rgb(13, 15, 22)),
    ("panel", Color32::from_rgb(19, 22, 32)),
    ("card", Color32::from_rgb(30, 34, 48)),
    ("card_hover", Color32::from_rgb(40, 46, 64)),
    ("border", Color32::from_rgb(44, 50, 70)),
    ("text", Color32::from_rgb(228, 232, 242)),
    ("text_dim", Color32::from_rgb(146, 154, 178)),
    ("good", Color32::from_rgb(56, 180, 112)),
    ("danger", Color32::from_rgb(196, 64, 76)),
];

static PALETTE: [AtomicU32; 11] = [const { AtomicU32::new(0) }; 11];
/// Set once a palette is loaded (until then, the defaults).
static LOADED: AtomicBool = AtomicBool::new(false);

fn color(i: usize) -> Color32 {
    if !LOADED.load(Ordering::Relaxed) {
        return DEFAULTS[i].1;
    }
    let [r, g, b, a] = PALETTE[i].load(Ordering::Relaxed).to_be_bytes();
    Color32::from_rgba_premultiplied(r, g, b, a)
}

macro_rules! colors {
    ($($name:ident = $i:expr),* $(,)?) => {
        $(#[allow(non_snake_case)] #[inline] pub fn $name() -> Color32 { color($i) })*
    };
}
/// Red for error text: `DANGER` is made for fills, and too faint as text on cards (4.5:1 needed).
#[allow(non_snake_case)]
pub fn DANGER_TEXT() -> Color32 {
    let to = if crate::tint::luminance(CARD_HI()) > 0.3 { Color32::BLACK } else { Color32::WHITE };
    crate::tint::until(DANGER(), to, CARD_HI(), 4.5)
}

colors!(ACCENT = 0, ACCENT_2 = 1, BG = 2, PANEL = 3, CARD = 4, CARD_HI = 5, BORDER = 6, TEXT = 7, TEXT_DIM = 8, GOOD = 9, DANGER = 10);

/// Dim layer behind every dialog.
pub const BACKDROP: Color32 = Color32::from_black_alpha(160);
/// Extra dim for a popup stacked on another (art picker over details).
pub const STACKED: Color32 = Color32::from_black_alpha(110);

/// Sizes and fonts from `theme.toml` (built-in values when unset).
#[derive(Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Style {
    corner_radius: Option<f32>,
    spacing: Option<f32>,
    text_size: Option<f32>,
    font: Option<String>,
    bold_font: Option<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ThemeFile {
    colors: std::collections::BTreeMap<String, String>,
    style: Style,
}

static STYLE: std::sync::RwLock<Option<Style>> = std::sync::RwLock::new(None);
/// Whether a bold font was loaded.
static BOLD: AtomicBool = AtomicBool::new(false);
/// Body text size, as f32 bits.
static BODY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(14.0_f32.to_bits());

pub fn file(root: &std::path::Path) -> std::path::PathBuf {
    root.join("theme.toml")
}

/// Reads `theme.toml` into the palette and style; no file = built-in theme. On error nothing changes.
pub fn load(path: &std::path::Path) -> Result<(), String> {
    let t: ThemeFile = match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("theme.toml: {}", e.message()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ThemeFile::default(),
        Err(e) => return Err(format!("theme.toml: {e}")),
    };
    let mut pal = DEFAULTS.map(|(_, c)| c);
    for (k, v) in &t.colors {
        let Some(i) = DEFAULTS.iter().position(|(n, _)| n == k) else {
            return Err(format!("theme.toml: unknown color \"{k}\""));
        };
        pal[i] = Color32::from_hex(v.trim()).map_err(|_| format!("theme.toml: {k} = \"{v}\" isn't a #rrggbb color"))?;
    }
    for f in [&t.style.font, &t.style.bold_font].into_iter().flatten().filter(|f| !f.is_empty()) {
        if !std::path::Path::new(f).is_file() {
            return Err(format!("theme.toml: font file not found: {f}"));
        }
        if read_font(Some(f), None).is_none() {
            return Err(format!("theme.toml: not a TTF/OTF font: {f}"));
        }
    }
    for (i, c) in pal.iter().enumerate() {
        PALETTE[i].store(u32::from_be_bytes(c.to_array()), Ordering::Relaxed);
    }
    LOADED.store(true, Ordering::Relaxed);
    *STYLE.write().unwrap() = Some(t.style);
    Ok(())
}

/// A theme file with the built-in values, to start editing from.
pub fn template() -> String {
    let mut s = String::from(
        "# Gamut theme. Saved changes apply right away; delete a line (or this file) for the built-in value.\n\
         # Colors are #rrggbb (or #rrggbbaa).\n[colors]\n",
    );
    for (name, c) in DEFAULTS {
        s += &format!("{name} = \"{}\"\n", c.to_hex().get(..7).unwrap_or_default());
    }
    s += "\n[style]\n\
          # Buttons and fields; windows get twice this.\ncorner_radius = 6\n\
          # Gaps and padding, as a multiple of the built-in ones.\nspacing = 1.0\n\
          # Body text size (titles and small text follow).\ntext_size = 14\n\
          # A .ttf/.otf file for all text, and one for bold titles; empty = Windows' fonts.\n\
          font = \"\"\nbold_font = \"\"\n";
    s
}

/// Bold text, or the regular font where no bold font is there.
pub fn bold(size: f32) -> FontId {
    if BOLD.load(Ordering::Relaxed) {
        FontId::new(size, egui::FontFamily::Name("bold".into()))
    } else {
        FontId::proportional(size)
    }
}

/// The font's bytes, if egui can parse them (it panics on a bad font).
fn read_font(path: Option<&str>, fallback: Option<&str>) -> Option<Vec<u8>> {
    let data = path.filter(|p| !p.is_empty()).or(fallback).and_then(|p| std::fs::read(p).ok())?;
    skrifa::FontRef::from_index(&data, 0).is_ok().then_some(data)
}

/// egui's fonts plus the theme's (first in line) and a bold family (Segoe UI Bold by default).
fn load_fonts(ctx: &Context, st: &Style) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(data) = read_font(st.font.as_deref(), None) {
        fonts.font_data.insert("custom".into(), std::sync::Arc::new(egui::FontData::from_owned(data)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "custom".into());
    }
    let bold = read_font(st.bold_font.as_deref(), Some(r"C:\Windows\Fonts\segoeuib.ttf"));
    BOLD.store(bold.is_some(), Ordering::Relaxed);
    if let Some(data) = bold {
        fonts.font_data.insert("bold".into(), std::sync::Arc::new(egui::FontData::from_owned(data)));
        // Glyphs it lacks fall back to the regular fonts.
        let mut fam = vec!["bold".to_string()];
        fam.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(egui::FontFamily::Name("bold".into()), fam);
    }
    ctx.set_fonts(fonts);
}

/// Watches `theme.toml` and re-applies it when it changes.
/// A thread checks the file once a second and wakes the UI, so edits show while Gamut sits idle.
pub struct Watcher {
    path: std::path::PathBuf,
    changed: std::sync::Arc<AtomicBool>,
}

impl Watcher {
    pub fn new(root: &std::path::Path, ctx: &Context) -> Self {
        let path = file(root);
        let changed = std::sync::Arc::new(AtomicBool::new(false));
        let (p, flag, ctx) = (path.clone(), changed.clone(), ctx.clone());
        std::thread::spawn(move || {
            let stamp = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            let mut last = stamp(&p);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let now = stamp(&p);
                if now != last {
                    last = now;
                    flag.store(true, Ordering::SeqCst);
                    ctx.request_repaint();
                }
            }
        });
        Watcher { path, changed }
    }

    /// Some after a reload (Err keeps the previous theme).
    pub fn poll(&mut self, ctx: &Context) -> Option<Result<(), String>> {
        if !self.changed.swap(false, Ordering::SeqCst) {
            return None;
        }
        let r = load(&self.path);
        if r.is_ok() {
            apply(ctx);
        }
        ctx.request_repaint();
        Some(r)
    }
}

/// Opacity of the accent behind selected text and buttons.
const SELECTED: f32 = 0.45;

pub fn apply(ctx: &Context) {
    let st = STYLE.read().unwrap().clone().unwrap_or_default();
    // Fonts rebuild the atlas: only when they change.
    static FONTS: std::sync::Mutex<Option<(Option<String>, Option<String>)>> = std::sync::Mutex::new(None);
    let want = Some((st.font.clone(), st.bold_font.clone()));
    if *FONTS.lock().unwrap() != want {
        load_fonts(ctx, &st);
        *FONTS.lock().unwrap() = want;
    }
    let r = st.corner_radius.unwrap_or(6.0).clamp(0.0, 30.0);
    let (sp, ts) = (st.spacing.unwrap_or(1.0).clamp(0.3, 3.0), st.text_size.unwrap_or(14.0).clamp(9.0, 30.0));
    let rad = |k: f32| CornerRadius::same((r * k).round() as u8);
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL();
    v.window_fill = PANEL();
    v.window_stroke = Stroke::new(1.0, BORDER());
    v.extreme_bg_color = BG().lerp_to_gamma(PANEL(), 0.5);
    v.faint_bg_color = CARD();
    v.code_bg_color = CARD();
    v.selection.bg_fill = ACCENT().gamma_multiply(SELECTED);
    v.selection.stroke = Stroke::new(1.0, ACCENT());
    v.hyperlink_color = ACCENT();
    v.window_corner_radius = rad(2.0);
    v.menu_corner_radius = rad(4.0 / 3.0);
    v.window_shadow = Shadow { offset: [0, 12], blur: 36, spread: 0, color: Color32::from_black_alpha(160) };
    v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(140) };

    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER());
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT());
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.corner_radius = rad(1.0);
        s.fg_stroke = Stroke::new(1.0, TEXT());
    }
    w.inactive.bg_fill = CARD();
    w.inactive.weak_bg_fill = CARD();
    w.hovered.bg_fill = CARD_HI();
    w.hovered.weak_bg_fill = CARD_HI();
    w.hovered.bg_stroke = Stroke::new(1.0, ACCENT().gamma_multiply(0.7));
    w.active.weak_bg_fill = ACCENT().gamma_multiply(0.35);
    w.active.bg_stroke = Stroke::new(1.0, ACCENT());
    w.open.weak_bg_fill = CARD_HI();
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    ctx.set_visuals(v);

    // One wheel notch scrolls ~100 px (egui's default of 40 feels sluggish for a cover grid).
    ctx.options_mut(|o| o.input_options.line_scroll_speed = 100.0);
    BODY.store(ts.to_bits(), Ordering::Relaxed);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(ts - 2.0)),
            (TextStyle::Body, FontId::proportional(ts)),
            (TextStyle::Button, FontId::proportional(ts)),
            (TextStyle::Heading, FontId::proportional(ts + 4.0)),
            (TextStyle::Monospace, FontId::monospace(ts - 1.0)),
        ]
        .into();
        s.spacing.button_padding = egui::vec2(12.0, 6.0) * sp;
        s.spacing.item_spacing = egui::vec2(8.0, 8.0) * sp;
        s.spacing.interact_size.y = 28.0;
        s.spacing.window_margin = Margin::same((18.0 * sp).round() as i8);
        s.spacing.menu_margin = Margin::same(8);
        s.spacing.combo_width = 150.0;
    });
}

/// Small uppercase label for section titles and field names.
/// Buttons/combos inside a CARD-filled panel: lighter fill and a visible border so they don't blend in.
pub fn raised_widgets(ui: &mut egui::Ui) {
    let w = &mut ui.visuals_mut().widgets;
    let edge = edge();
    let fill = tint::mix(CARD_HI(), tint::ITEM);
    (w.inactive.bg_fill, w.inactive.weak_bg_fill, w.inactive.bg_stroke) = (fill, fill, Stroke::new(1.0, edge));
    let hot = fill.lerp_to_gamma(TEXT_DIM(), 0.15);
    (w.hovered.bg_fill, w.hovered.weak_bg_fill) = (hot, hot);
    w.open.bg_stroke = Stroke::new(1.0, edge);
}

pub fn caption(t: &str) -> RichText {
    RichText::new(t.to_uppercase()).size(11.0).color(TEXT_DIM()).extra_letter_spacing(0.8)
}

/// Text fields and dropdowns on cards: sunken, with a clear edge (3:1) and an accent one when focused.
/// It changes buttons too, so use `editor::field_ui` around each field.
pub fn field_style(ui: &mut egui::Ui) {
    let (fill, edge, focus) = field_colors();
    let (edge, focus) = (Stroke::new(1.0, edge), Stroke::new(2.0, focus));
    let v = ui.visuals_mut();
    v.text_edit_bg_color = Some(fill);
    v.selection.stroke = focus;
    let w = &mut v.widgets;
    for (s, fill, stroke) in [
        (&mut w.inactive, fill, edge),
        (&mut w.hovered, fill.lerp_to_gamma(TEXT_DIM(), 0.08), Stroke::new(1.0, focus.color)),
        (&mut w.active, fill, focus),
        (&mut w.open, fill, focus),
    ] {
        (s.bg_fill, s.weak_bg_fill, s.bg_stroke) = (fill, fill, stroke);
    }
}

/// A field's fill, edge and focused edge. The focused edge is also the color of its selected text.
fn field_colors() -> (Color32, Color32, Color32) {
    let fill = well();
    let edge = tint::legible(edge(), tint::mix_dim(CARD(), tint::CARD_TOP), 3.0);
    (fill, edge, tint::legible(ACCENT(), fill.lerp_to_gamma(ACCENT(), SELECTED), 4.5))
}

/// Secondary explanatory text.
pub fn hint(t: &str) -> RichText {
    RichText::new(t).size(12.5).color(TEXT_DIM())
}

/// The theme's body text size.
pub fn body() -> f32 {
    f32::from_bits(BODY.load(Ordering::Relaxed))
}

/// A completion status' color, for a dot next to its name. Unplayed and unknown ones are gray.
pub fn completion_color(status: &str) -> Color32 {
    match status.trim().to_lowercase().as_str() {
        "beaten" | "completed" => GOOD(),
        "playing" | "played" => ACCENT(),
        "on hold" | "plan to play" => ACCENT_2(),
        "abandoned" => DANGER(),
        _ => TEXT_DIM(),
    }
}

/// Edge of raised boxes: clearer than BORDER, which nearly disappears on cards.
pub fn edge() -> Color32 {
    tint::line(BORDER().lerp_to_gamma(TEXT_DIM(), 0.3), tint::EDGE)
}

/// Sunken areas inside cards, such as bar tracks and empty heatmap cells.
pub fn well() -> Color32 {
    CARD().lerp_to_gamma(BG(), 0.75)
}

pub fn card_shadow() -> Shadow {
    Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(130) }
}

/// Tabs or filters in a bar of their own, wrapping when there's little room.
pub fn toolbar<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fill = tint::mix(PANEL(), tint::BAR);
    let frame = egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, edge())).corner_radius(10).inner_margin(8).shadow(card_shadow());
    let bar = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        // Accent on accent is hard to read.
        ui.visuals_mut().selection.stroke.color = TEXT();
        ui.horizontal_wrapped(add).inner
    });
    bar.inner
}

/// One item in a list: raised, but without a shadow, as items sit close together.
pub fn item() -> egui::Frame {
    egui::Frame::new().fill(tint::mix(CARD(), tint::ITEM)).stroke(Stroke::new(1.0, edge())).corner_radius(8)
}

/// A raised box with a label over its value, and maybe a colored dot. Painted at its exact size, so a row of them can wrap.
pub fn tile(ui: &mut egui::Ui, label: &str, value: &str, dot: Option<Color32>) -> egui::Response {
    paint_tile(ui, label, value, dot, tint::mix(CARD_HI(), tint::TILE))
}

/// A `tile` lit in its dot's color.
pub fn tile_lit(ui: &mut egui::Ui, label: &str, value: &str, color: Color32) -> egui::Response {
    paint_tile(ui, label, value, Some(color), tint::blend(CARD_HI(), color, tint::TILE))
}

/// `lit` is the color at the top; it fades into `CARD_HI`.
fn paint_tile(ui: &mut egui::Ui, label: &str, value: &str, dot: Option<Color32>, lit: Color32) -> egui::Response {
    const PAD: egui::Vec2 = egui::vec2(14.0, 9.0);
    let galley = |t: RichText| egui::WidgetText::from(t).into_galley(ui, Some(egui::TextWrapMode::Truncate), 260.0, TextStyle::Body);
    let legible = |c, ratio| if lit == CARD_HI() { c } else { tint::legible(c, lit, ratio) };
    let dim = legible(TEXT_DIM(), 4.5);
    let top = galley(RichText::new(label).size(body() - 1.0).color(dim));
    let text = galley(RichText::new(value).font(bold(body() + 2.0)).color(TEXT()));
    let indent = if dot.is_some() { 15.0 } else { 0.0 };
    let size = egui::vec2(top.size().x.max(text.size().x + indent), top.size().y + 3.0 + text.size().y) + PAD * 2.0;
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label}: {value}")));
    let p = ui.painter();
    p.add(card_shadow().as_shape(rect, 8));
    p.rect_filled(rect, 8.0, CARD_HI());
    if lit != CARD_HI() {
        p.add(tint::fade(ui.ctx(), rect, 8, lit, true));
    }
    p.rect_stroke(rect, 8.0, Stroke::new(1.0, edge()), egui::StrokeKind::Inside);
    let at = rect.min + PAD;
    let below = at + egui::vec2(indent, top.size().y + 3.0);
    if let Some(c) = dot.map(|c| legible(c, 3.0)) {
        p.circle_filled(egui::pos2(at.x + 4.5, below.y + text.size().y / 2.0), 4.5, c);
    }
    p.galley(at, top, dim);
    p.galley(below, text, TEXT());
    resp
}

/// A raised box with a title strip on top; its buttons stand out from it. Margins shrink in narrow columns.
pub fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card_with(ui, title, None::<fn(&mut egui::Ui)>, add)
}

/// A card with something at the right of its title, such as a button.
pub fn card_with<R>(ui: &mut egui::Ui, title: &str, side: Option<impl FnOnce(&mut egui::Ui)>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let frame = egui::Frame::new().fill(CARD()).stroke(Stroke::new(1.0, edge())).corner_radius(10).shadow(card_shadow());
    let pad = if ui.available_width() < 340.0 { 14 } else { 18 };
    // The title's background and the gradient go under the text once their sizes are known.
    let mut under = None;
    let content = |ui: &mut egui::Ui| {
        under = tint::active().then(|| ui.painter().add(egui::Shape::Noop));
        let title_bg = ui.painter().add(egui::Shape::Noop);
        let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing, egui::Vec2::ZERO);
        let top = CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 };
        let strip = egui::Frame::new().inner_margin(Margin::symmetric(pad, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = ui.label(RichText::new(title).font(bold(body() + 3.0)).color(TEXT()));
            if let Some(side) = side {
                // Placed over the title's row, so the strip stays as tall as on other cards.
                let row = title.rect.with_max_x(ui.max_rect().right()).expand2(egui::vec2(0.0, 6.0));
                let mut right = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
                raised_widgets(&mut right);
                side(&mut right);
            }
        });
        ui.painter().set(title_bg, tint::strip(ui.ctx(), strip.response.rect, top));
        let inner = egui::Frame::new().inner_margin(Margin::symmetric(pad, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = spacing;
            raised_widgets(ui);
            add(ui)
        });
        inner.inner
    };
    let shown = frame.show(ui, content);
    if let Some(idx) = under {
        let rect = shown.response.rect.shrink(1.0);
        ui.painter().set(idx, tint::fade(ui.ctx(), rect, 9, tint::mix_dim(CARD(), tint::CARD_TOP), true));
    }
    shown.inner
}

/// Longer explanations, such as in Settings: body size, with room between the lines.
pub fn note(t: &str) -> RichText {
    let size = body();
    RichText::new(t).size(size).line_height(Some((size * 1.45).round())).color(TEXT_DIM())
}

/// Horizontal two-color gradient fill.
pub fn hgradient(p: &egui::Painter, r: egui::Rect, left: Color32, right: Color32) {
    p.add(hmesh(r, left, right));
}

pub fn hmesh(r: egui::Rect, left: Color32, right: Color32) -> egui::Mesh {
    let mut m = egui::Mesh::default();
    m.colored_vertex(r.left_top(), left);
    m.colored_vertex(r.right_top(), right);
    m.colored_vertex(r.left_bottom(), left);
    m.colored_vertex(r.right_bottom(), right);
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 2, 3);
    m
}

/// "GAMUT" wordmark with each letter stepping from ACCENT to ACCENT_2.
pub fn logo(ui: &mut egui::Ui) {
    let text = "GAMUT";
    let mut job = egui::text::LayoutJob::default();
    let n = text.chars().count().max(2) - 1;
    for (i, ch) in text.chars().enumerate() {
        let color = ACCENT().lerp_to_gamma(ACCENT_2(), i as f32 / n as f32);
        job.append(
            &ch.to_string(),
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(19.0),
                color,
                extra_letter_spacing: 1.5,
                ..Default::default()
            },
        );
    }
    ui.label(job);
}

/// Modal that fades and slides in when it opens; the frame is drawn inside so it fades too. The dim layer itself is
/// [`paint_backdrop`], drawn outside the popup so it survives egui's invisible first (sizing) frame.
pub fn popup<R>(ctx: &Context, id: egui::Id, frame: egui::Frame, dim: Color32, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::ModalResponse<R> {
    let t = appear(ctx, id, 0.16);
    let area = no_fade(id).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 16.0 * (1.0 - t)));
    egui::Modal::new(id).area(area).frame(egui::Frame::NONE).backdrop_color(dim).show(ctx, |ui| {
        ui.multiply_opacity(t);
        frame.show(ui, add).inner
    })
}

/// 0→1 (eased) over `secs` from when `id` was first drawn after not being drawn; repaints meanwhile.
pub fn appear(ctx: &Context, id: egui::Id, secs: f64) -> f32 {
    let (now, pass) = (ctx.input(|i| i.time), ctx.cumulative_pass_nr());
    let start = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(id.with("appear"), || (now, pass));
        if e.1 + 2 < pass {
            e.0 = now;
        }
        e.1 = pass;
        e.0
    });
    let t = ((now - start) / secs).clamp(0.0, 1.0) as f32;
    if t < 1.0 {
        ctx.request_repaint();
    }
    egui::emath::easing::cubic_out(t)
}

/// Modal area without egui's fade-in: switching dialogs (details -> edit) would blink the backdrop.
pub fn no_fade(id: egui::Id) -> egui::Area {
    egui::Modal::default_area(id).fade_in(false)
}

/// Small ✕ drawn as two centered strokes (font glyphs sit off-center); highlights on hover.
pub fn x_at(ui: &mut egui::Ui, rect: egui::Rect, id: egui::Id) -> egui::Response {
    let r = ui.interact(rect, id, egui::Sense::CLICK); // not focusable: controller focus skips the ✕
    paint_x(ui, &r);
    r
}

/// [`x_at`] laid out as a square widget of `size`.
pub fn x_button(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (_, r) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::CLICK);
    paint_x(ui, &r);
    r
}

fn paint_x(ui: &egui::Ui, r: &egui::Response) {
    let c = r.rect.center();
    if r.hovered() {
        ui.painter().circle_filled(c, r.rect.width() / 2.0, CARD_HI());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let h = (r.rect.width() * 0.18).max(3.0);
    let st = Stroke::new(1.5, if r.hovered() { Color32::WHITE } else { TEXT_DIM() });
    ui.painter().line_segment([c + egui::vec2(-h, -h), c + egui::vec2(h, h)], st);
    ui.painter().line_segment([c + egui::vec2(-h, h), c + egui::vec2(h, -h)], st);
}

/// Dims the library under popups, on its own layer between the panels and the popups.
pub fn paint_backdrop(ctx: &Context) {
    let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("gamut_backdrop"));
    ctx.layer_painter(layer).rect_filled(ctx.content_rect(), 0.0, BACKDROP);
}

/// Round "back to top" button in a scroll area's corner once it's scrolled past ~1.5 screens; true when clicked.
/// A scroll area that jumps to its top after `to_top_after` saw the button clicked (state kept by `key`).
pub fn to_top_area(ui: &egui::Ui, area: egui::ScrollArea, key: impl std::hash::Hash + std::fmt::Debug) -> egui::ScrollArea {
    let id = egui::Id::unique("to_top_jump").with(key);
    if ui.data_mut(|d| d.remove_temp::<bool>(id)).unwrap_or(false) { area.vertical_scroll_offset(0.0) } else { area }
}

/// The go-to-top button for a scroll area made with `to_top_area` and the same `key`.
pub fn to_top_after<R>(ui: &mut egui::Ui, out: &egui::scroll_area::ScrollAreaOutput<R>, key: impl std::hash::Hash + std::fmt::Debug) {
    if to_top_button(ui, out.inner_rect, out.state.clamped_offset().y) {
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("to_top_jump").with(key), true));
        ui.ctx().request_repaint();
    }
}

pub fn to_top_button(ui: &mut egui::Ui, view: egui::Rect, offset: f32) -> bool {
    if offset < view.height() * 1.5 {
        return false;
    }
    let c = egui::pos2(view.right() - 42.0, view.bottom() - 38.0);
    let b = egui::Rect::from_center_size(c, egui::vec2(46.0, 46.0));
    let r = ui.interact(b, ui.scope_id().with("to_top"), egui::Sense::click()).on_hover_text("Back to top");
    let p = ui.painter();
    p.circle_filled(c + egui::vec2(0.0, 3.0), 23.0, Color32::from_black_alpha(90));
    p.circle(c, 22.0, if r.hovered() { ACCENT() } else { CARD_HI() }, Stroke::new(1.0, BORDER()));
    let s = Stroke::new(2.5, TEXT());
    p.line_segment([c + egui::vec2(-8.0, 3.0), c + egui::vec2(0.0, -5.0)], s);
    p.line_segment([c + egui::vec2(8.0, 3.0), c + egui::vec2(0.0, -5.0)], s);
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r.clicked()
}

/// Tests run in parallel: those that check colors read-lock this, and the one that changes them write-locks it.
#[cfg(test)]
pub static COLORS: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_loads_and_errors_keep_the_theme() {
        let _colors = COLORS.write();
        let dir = std::env::temp_dir().join(format!("gamut-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = file(&dir);
        std::fs::write(&f, template()).unwrap();
        load(&f).unwrap();
        assert_eq!(ACCENT(), DEFAULTS[0].1);
        std::fs::write(&f, "[colors]\naccent = \"#ff0000\"\n").unwrap();
        load(&f).unwrap();
        assert_eq!(ACCENT(), Color32::from_rgb(255, 0, 0));
        assert_eq!(TEXT(), DEFAULTS[7].1);
        for bad in ["[colors]\naccent = \"red\"\n", "[colors]\nacent = \"#fff\"\n", "[style]\nfont = \"Z:/nope.ttf\"\n"] {
            std::fs::write(&f, bad).unwrap();
            assert!(load(&f).is_err(), "{bad}");
            assert_eq!(ACCENT(), Color32::from_rgb(255, 0, 0));
        }
        std::fs::remove_file(&f).unwrap();
        load(&f).unwrap();
        assert_eq!(ACCENT(), DEFAULTS[0].1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fields_stand_out_on_cards() {
        let _colors = COLORS.read();
        let (fill, edge, focus) = field_colors();
        for bg in [CARD(), fill, CARD().lerp_to_gamma(well(), 0.45)] {
            assert!(tint::contrast(edge, bg) >= 3.0 && tint::contrast(focus, bg) >= 3.0, "{bg:?}");
        }
        let hover = fill.lerp_to_gamma(TEXT_DIM(), 0.08);
        let hint = hover.lerp_to_gamma(TEXT(), egui::Visuals::dark().weak_text_alpha);
        assert!(tint::contrast(TEXT(), hover) >= 7.0 && tint::contrast(hint, hover) >= 4.5);
        assert!(tint::contrast(focus, fill.lerp_to_gamma(ACCENT(), SELECTED)) >= 4.5, "selected text");
    }
}

#[cfg(test)]
mod danger_tests {
    use super::*;

    #[test]
    fn error_text_is_readable_on_every_surface() {
        for bg in [BG(), PANEL(), CARD(), CARD_HI()] {
            assert!(crate::tint::contrast(DANGER_TEXT(), bg) >= 4.5, "{bg:?}");
        }
        // Still red.
        let c = DANGER_TEXT();
        assert!(c.r() > c.g() + 60 && c.r() > c.b() + 60, "{c:?}");
    }
}
