//! Cover colors and gradients for the game page. Docs: docs/themes.md.
use crate::theme::{self, CARD_HI};
use egui::{pos2, Color32, Context, CornerRadius, Rect, Rgba, Shape, Stroke, TextureHandle, Ui};
use std::cell::Cell;

/// How strong the tint is everywhere; 0 = none.
const STRENGTH: f32 = 1.0;
/// Every tint's luminance, so a yellow cover is no harder to read on than a blue one.
const LUMINANCE: f32 = 0.09;

// How much of the tint each surface gets, at its strongest end.
pub const PAGE: f32 = 0.5;
pub const STRIP: f32 = 0.6;
pub const TILE: f32 = 0.35;
pub const CARD_TOP: f32 = 0.16;
pub const BAR: f32 = 0.25;
pub const ITEM: f32 = 0.15;
pub const EDGE: f32 = 0.35;
pub const ROW: f32 = 0.1;

/// The banner's art is this much taller than the banner, so it fades out behind the header.
pub const ART: f32 = 1.3;
/// How far below the art the page's color reaches.
const PAGE_FADE: f32 = 800.0;
/// Opacity of the grain over the banner's fade, at its strongest (of 255).
const GRAIN: f32 = 8.0;
const GRAIN_SIZE: usize = 256;

thread_local! {
    /// The tint and how far it has faded in, only while the game page draws itself.
    static TINT: Cell<Option<(Color32, f32)>> = const { Cell::new(None) };
}

/// Draws with surfaces tinted by `color`. `fade` goes from 0 to 1.
pub fn scoped<R>(color: Color32, fade: f32, add: impl FnOnce() -> R) -> R {
    struct Restore(Option<(Color32, f32)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TINT.set(self.0);
        }
    }
    let _restore = Restore(TINT.replace(Some((deep(color), fade))));
    add()
}

/// A game's tint and how far it has faded in. `color` is its cover's, `has_cover` whether one is loaded or on its way.
pub fn cover(ctx: &Context, game: i64, color: Option<Color32>, has_cover: bool) -> (Color32, f32) {
    let key = egui::Id::unique("cover_tint").with(game);
    // Kept while a new cover loads, so the color doesn't jump.
    let color = color.or_else(|| ctx.data(|d| d.get_temp::<Color32>(key))).filter(|_| has_cover);
    if let Some(c) = color {
        ctx.data_mut(|d| d.insert_temp(key, c));
    }
    let fade = ctx.animate_bool_with_time(key.with("fade"), color.is_some() || !has_cover, 0.35);
    (color.unwrap_or(theme::ACCENT()), fade)
}

pub fn active() -> bool {
    TINT.get().is_some()
}

/// `base` with some of the tint; unchanged without one.
pub fn mix(base: Color32, amount: f32) -> Color32 {
    TINT.get().map_or(base, |(c, fade)| blend(base, c, (amount * fade * STRENGTH).clamp(0.0, 1.0)))
}

/// Mixes in some of a `deep` color. The theme's bluish surfaces would dull warm ones, so it brings the saturation back.
pub fn blend(base: Color32, deep: Color32, amount: f32) -> Color32 {
    let mixed = base.lerp_to_gamma(deep, amount);
    mixed.lerp_to_gamma(at_luminance(deep, luminance(mixed)), (amount * 1.3).min(1.0))
}

/// The color's hue at a fixed, dark luminance.
pub fn deep(color: Color32) -> Color32 {
    let [h, s, _] = hsv(color);
    let (h, s) = not_brown(h * 360.0).map_or((h, s.clamp(0.45, 0.58)), |hue| (hue / 360.0, 0.68));
    let [r, g, b] = egui::ecolor::rgb_from_hsv((h, s, 1.0)).map(|v| (v * 255.0).round() as u8);
    at_luminance(Color32::from_rgb(r, g, b), LUMINANCE)
}

/// Dark orange is brown, so it becomes an ember red, or gold when it's closer to yellow. None for other hues.
fn not_brown(hue: f32) -> Option<f32> {
    match hue {
        8.0..34.0 => Some(egui::remap(hue, 8.0..=34.0, 8.0..=12.0)),
        34.0..50.0 => Some(egui::remap(hue, 34.0..=50.0, 44.0..=50.0)),
        _ => None,
    }
}

/// Hue, saturation and value from the sRGB channels, each 0 to 1. egui's `Hsva` is linear,
/// which crowds the warm hues together (orange is at 13 degrees instead of 30) and changes the saturation.
pub fn hsv(c: Color32) -> [f32; 3] {
    let [r, g, b, _] = c.to_array().map(|v| v as f32 / 255.0);
    egui::ecolor::hsv_from_rgb([r, g, b]).into()
}

/// The same hue and saturation at another luminance.
fn at_luminance(color: Color32, target: f32) -> Color32 {
    let mut rgb = [color.r(), color.g(), color.b()].map(f32::from);
    let now = |rgb: [f32; 3]| rgb.map(|v| v.round() as u8);
    for _ in 0..3 {
        let [r, g, b] = now(rgb);
        let k = (target / luminance(Color32::from_rgb(r, g, b)).max(0.0001)).powf(1.0 / 2.2);
        rgb = rgb.map(|v| v * k);
    }
    let [r, g, b] = now(rgb);
    Color32::from_rgb(r, g, b)
}

fn luminance(c: Color32) -> f32 {
    let c = Rgba::from(c);
    0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
}

/// WCAG contrast of two opaque colors.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// `color`, moved towards `to` only until it has that contrast with `bg`.
fn until(color: Color32, to: Color32, bg: Color32, ratio: f32) -> Color32 {
    (0..=20).map(|i| color.lerp_to_gamma(to, i as f32 / 20.0)).find(|c| contrast(*c, bg) >= ratio).unwrap_or(to)
}

/// `color`, lightened if needed to be seen on a dark `bg` (4.5 for text, 3 for marks).
pub fn legible(color: Color32, bg: Color32, ratio: f32) -> Color32 {
    until(color, Color32::WHITE, bg, ratio)
}

/// Text color for a tinted `bg`; unchanged without a tint.
pub fn ink(color: Color32, bg: Color32) -> Color32 {
    if active() { legible(color, bg, 4.5) } else { color }
}

/// `color`, darkened if needed for white text, also when hovered.
fn solid(color: Color32) -> Color32 {
    until(color, Color32::BLACK, Color32::WHITE, 5.4)
}

/// Paints `color` over `rect`, fading out downwards or to the right. Unlike a mesh, it can have round corners.
pub fn fade(ctx: &Context, rect: Rect, radius: impl Into<CornerRadius>, color: Color32, down: bool) -> Shape {
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    egui::epaint::RectShape::filled(rect, radius, color).with_texture(ramp(ctx, down).id(), uv).into()
}

/// White that fades out. One texture per direction, kept with the context.
fn ramp(ctx: &Context, down: bool) -> TextureHandle {
    let id = egui::Id::unique("tint_ramp").with(down);
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return t;
    }
    let pixels = (0..=255u8).rev().map(Color32::from_white_alpha).collect();
    let image = egui::ColorImage::new(if down { [1, 256] } else { [256, 1] }, pixels);
    let t = ctx.load_texture("tint_ramp", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// Fades the banner's `art` into the page's color, and that into the normal background, with fine grain on top.
pub fn banner_fade(ui: &Ui, art: Rect) {
    let page = mix(theme::BG(), PAGE);
    let below = Rect::from_min_size(art.left_bottom(), egui::vec2(art.width(), PAGE_FADE));
    rows(ui, art, None, |t| Color32::TRANSPARENT.lerp_to_gamma(page, ease(t)));
    rows(ui, below, None, |t| page.lerp_to_gamma(theme::BG(), ease(t)));
    let grainy = Rect::from_min_size(art.min, art.size() * egui::vec2(1.0, 1.5));
    rows(ui, grainy, Some(grain(ui.ctx())), |t| Color32::from_white_alpha((GRAIN * (t * std::f32::consts::PI).sin()).round() as u8));
}

/// Starts and ends slowly, so neither end of a fade shows as a line.
fn ease(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Fills `rect` with `color` from its top (0) to its bottom (1), times a texture repeated at its own size.
fn rows(ui: &Ui, rect: Rect, texture: Option<TextureHandle>, color: impl Fn(f32) -> Color32) {
    const ROWS: u32 = 32;
    let mut mesh = texture.as_ref().map_or_else(egui::Mesh::default, |t| egui::Mesh::with_texture(t.id()));
    for i in 0..=ROWS {
        let t = i as f32 / ROWS as f32;
        let y = egui::lerp(rect.y_range(), t);
        for x in [rect.left(), rect.right()] {
            let pos = pos2(x, y);
            let uv = texture.as_ref().map_or(egui::epaint::WHITE_UV, |t| ((pos - rect.min) / t.size_vec2()).to_pos2());
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: color(t) });
        }
        if i > 0 {
            let k = i * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    ui.painter().add(mesh);
}

/// Light and dark specks, kept with the context.
fn grain(ctx: &Context) -> TextureHandle {
    let id = egui::Id::unique("tint_grain");
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return t;
    }
    let mut seed = 1u32;
    let speck = |_| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let [_, light, alpha, _] = seed.to_le_bytes();
        if light & 1 == 1 { Color32::from_white_alpha(alpha) } else { Color32::from_black_alpha(alpha) }
    };
    let pixels = (0..GRAIN_SIZE * GRAIN_SIZE).map(speck).collect();
    let image = egui::ColorImage::new([GRAIN_SIZE; 2], pixels);
    let t = ctx.load_texture("tint_grain", image, egui::TextureOptions::LINEAR_REPEAT);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// A large button with a gradient. Still an egui button, so focus and the controller work as usual.
pub fn main_button(ui: &mut Ui, enabled: bool, text: &str, from: Color32, to: Color32) -> egui::Response {
    let bg = ui.painter().add(Shape::Noop);
    let text = egui::RichText::new(text).size(17.0).strong().color(Color32::WHITE);
    let button = egui::Button::new(text).fill(Color32::TRANSPARENT).min_size(egui::vec2(150.0, 38.0));
    let r = ui.add_enabled(enabled, button);
    let radius = ui.visuals().widgets.inactive.corner_radius;
    let shape = if enabled {
        let hot = if r.hovered() { 0.08 } else { 0.0 };
        let [from, to] = [from, to].map(|c| solid(c).lerp_to_gamma(Color32::WHITE, hot));
        Shape::Vec(vec![Shape::rect_filled(r.rect, radius, to), fade(ui.ctx(), r.rect, radius, from, false)])
    } else {
        Shape::rect_filled(r.rect, radius, CARD_HI())
    };
    ui.painter().set(bg, shape);
    r
}

/// A number on a background of its color.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    let (fill, text_color) = badge_colors(color);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), theme::bold(theme::body()), text_color);
    let (rect, r) = ui.allocate_exact_size(galley.size() + egui::vec2(18.0, 4.0), egui::Sense::hover());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    let edge = Stroke::new(1.0, theme::CARD().lerp_to_gamma(color, 0.6));
    ui.painter().rect(rect, 5.0, fill, edge, egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, text_color);
}

fn badge_colors(color: Color32) -> (Color32, Color32) {
    let fill = theme::CARD().lerp_to_gamma(color, 0.25);
    (fill, legible(color, fill, 5.5))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ACCENT, ACCENT_2, BG, CARD, DANGER, GOOD, PANEL, TEXT, TEXT_DIM};

    #[test]
    fn nothing_changes_without_a_tint() {
        for c in [BG(), PANEL(), CARD(), CARD_HI()] {
            assert_eq!((mix(c, 1.0), ink(TEXT_DIM(), c)), (c, TEXT_DIM()));
        }
        let edge = theme::edge();
        scoped(Color32::RED, 1.0, || {
            assert_ne!(theme::edge(), edge);
            scoped(Color32::GREEN, 0.0, || assert_eq!(mix(CARD(), 1.0), CARD(), "not faded in yet"));
            assert_ne!(mix(CARD(), 1.0), CARD());
        });
        assert!(std::panic::catch_unwind(|| scoped(Color32::RED, 1.0, || panic!("expected"))).is_err());
        assert_eq!(theme::edge(), edge, "also after a panic");
    }

    #[test]
    fn tints_keep_their_color() {
        for h in 0..72 {
            let [r, g, b] = egui::ecolor::rgb_from_hsv((h as f32 / 72.0, 0.65, 0.93)).map(|v| (v * 255.0) as u8);
            let color = Color32::from_rgb(r, g, b);
            assert!((luminance(deep(color)) - LUMINANCE).abs() < 0.006, "{color:?}: {}", luminance(deep(color)));
            let [hue, s, _] = hsv(scoped(color, 1.0, || mix(BG(), PAGE)));
            assert!(s > 0.45, "{color:?} is dull: {s}");
            assert!(!(20.0..38.0).contains(&(hue * 360.0)), "{color:?} is brown: {}", hue * 360.0);
        }
        assert_eq!(blend(BG(), deep(Color32::RED), 0.0), BG());
        assert!((hsv(Color32::from_rgb(255, 128, 0))[0] * 360.0 - 30.0).abs() < 1.0);
    }

    #[test]
    fn untinted_tiles_keep_their_dots() {
        let mut out = Context::default().run_ui(Default::default(), |ui| _ = theme::tile(ui, "Label", "Value", Some(DANGER())));
        out.textures_delta.clear();
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::Circle(c) if c.fill == DANGER())));
    }

    #[test]
    fn covers_fade_in_and_textures_are_reused() {
        let ctx = Context::default();
        let mut grains = vec![];
        let mut frame = |time: f64, color: Option<Color32>, has_cover: bool| {
            let mut got = None;
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                banner_fade(ui, Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(300.0, 200.0)));
                got = Some((cover(ui.ctx(), 1, color, has_cover), ramp(ui.ctx(), true).id(), ramp(ui.ctx(), false).id()));
                grains.push(grain(ui.ctx()).id());
            });
            out.textures_delta.clear();
            got.unwrap()
        };
        let (first, down, right) = frame(0.0, None, true);
        assert_eq!(first, (ACCENT(), 0.0), "no tint until the cover has loaded");
        assert_ne!(down, right);
        let fades: Vec<_> = (1..60).map(|i| frame(i as f64 / 60.0, Some(Color32::RED), true)).collect();
        assert!(fades.iter().all(|f| f.0 .0 == Color32::RED && (f.1, f.2) == (down, right)));
        assert!(fades.iter().any(|f| f.0 .1 > 0.0 && f.0 .1 < 1.0) && fades[58].0 .1 == 1.0);
        assert_eq!(frame(1.1, None, true).0, (Color32::RED, 1.0), "kept while a new cover loads");
        assert_eq!(frame(1.2, None, false).0, (ACCENT(), 1.0), "no cover");
        assert!(grains.iter().all(|g| *g == grains[0]));
    }

    #[test]
    fn every_cover_color_stays_readable() {
        let hues = (0..36).flat_map(|h| [0.45, 0.9].map(|s| Color32::from(egui::ecolor::Hsva::new(h as f32 / 36.0, s, 0.85, 1.0))));
        for color in hues.chain([ACCENT(), Color32::WHITE, Color32::BLACK]) {
            scoped(color, 1.0, || {
                let check = |what: &str, text: Color32, bg: Color32, min: f32| {
                    let got = contrast(text, bg);
                    assert!(got >= min, "{what} on {bg:?} for {color:?}: {got:.2}");
                };
                let card = mix(CARD(), CARD_TOP);
                check("labels", TEXT_DIM(), card, 4.5);
                check("links", ACCENT(), card, 4.5);
                check("description", Color32::from_rgb(196, 202, 214), card, 7.0);
                check("titles", TEXT(), mix(CARD_HI(), STRIP), 7.0);
                check("tabs", TEXT(), mix(PANEL(), BAR), 7.0);
                check("buttons", TEXT(), mix(CARD_HI(), ITEM), 7.0);
                check("page text", TEXT_DIM(), mix(BG(), PAGE), 4.5);
                for row in [CARD_HI(), CARD().lerp_to_gamma(theme::well(), 0.45)] {
                    check("session rows", TEXT_DIM(), mix(row, ROW), 4.5);
                }
                for bg in [mix(CARD_HI(), TILE), mix(CARD_HI(), ITEM), mix(CARD(), ITEM)] {
                    check("values", TEXT(), bg, 7.0);
                    for c in [TEXT_DIM(), GOOD(), crate::achievements::GOLD] {
                        check("small text", ink(c, bg), bg, 4.5);
                    }
                    for t in ["platinum", "gold", "silver", "bronze"] {
                        check(t, ink(crate::achievements::trophy_color(t), bg), bg, 4.5);
                    }
                    for c in [GOOD(), DANGER(), ACCENT(), ACCENT_2(), TEXT_DIM()] {
                        check("dots", legible(c, bg, 3.0), bg, 3.0);
                    }
                }
            });
        }
    }

    #[test]
    fn title_is_readable_on_a_white_banner() {
        assert_eq!([0.0, 0.5, 1.0].map(ease), [0.0, 0.5, 1.0]);
        scoped(Color32::YELLOW, 1.0, || {
            let page = mix(BG(), PAGE);
            for h in [200.0, 380.0, 700.0] {
                // `y` below the banner's top. The title is large text, which needs 3:1.
                let at = |y: f32| contrast(Color32::WHITE, Color32::WHITE.lerp_to_gamma(page, ease(y / (h * ART))));
                assert!(at(h - 50.0) >= 3.0, "title, {h}: {}", at(h - 50.0));
                assert!(at(h) >= 4.5, "below the banner, {h}: {}", at(h));
            }
        });
    }

    #[test]
    fn buttons_and_badges_are_readable() {
        for c in [ACCENT(), ACCENT_2(), GOOD(), Color32::YELLOW] {
            let hot = solid(c).lerp_to_gamma(Color32::WHITE, 0.08);
            assert!(contrast(Color32::WHITE, hot) >= 4.5, "{c:?}");
        }
        for c in [GOOD(), crate::achievements::GOLD, DANGER()] {
            let (fill, text) = badge_colors(c);
            assert!(contrast(text, fill) >= 4.5, "{c:?}");
        }
    }
}
