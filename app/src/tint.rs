//! Cover colors and gradients for the game page, and the accent's for Edit game. Docs: docs/themes.md.
use crate::theme::{self, CARD_HI};
use egui::{pos2, Color32, Context, CornerRadius, Rect, Rgba, Shape, Stroke, TextureHandle, Ui};
use std::cell::Cell;

/// How strong the tint is everywhere; 0 = none.
const STRENGTH: f32 = 1.0;
/// Surfaces stay dark enough for this contrast with their text, where there's dim text, or only bright.
const DIM_TEXT: f32 = 4.5;
const BRIGHT_TEXT: f32 = 7.0;

/// Rings of faint copies that make up the title's soft shadow: radius, copies and opacity.
/// After changing them, measure `NEAR_LETTERS` (in the tests) again.
const TITLE_SHADOW: [(f32, usize, u8); 4] = [(1.5, 8, 60), (3.0, 10, 32), (5.5, 12, 14), (9.0, 14, 7)];

// How much of the tint each surface gets, at its strongest end.
pub const STRIP: f32 = 0.5;
pub const TILE: f32 = 0.3;
pub const CARD_TOP: f32 = 0.14;
pub const BAR: f32 = 0.2;
pub const ITEM: f32 = 0.14;
pub const EDGE: f32 = 0.35;
pub const ROW: f32 = 0.1;
pub const HEADER: f32 = 0.35;
/// Outside game pages, card titles get a line this high, with this much of the card's color in it.
const LINE: f32 = 2.0;
const LINE_SOFT: f32 = 0.2;

/// The banner's art is this much taller than the banner, so it fades out behind the header.
pub const ART: f32 = 1.3;
/// Where on the art its fade starts (0 = top, 1 = bottom). Higher shows more of it, but fades out faster.
const FADE_FROM: f32 = 0.45;
/// How far below the art the page's color reaches.
const PAGE_FADE: f32 = 800.0;
/// Opacity of the grain over the banner's fade, at its strongest (of 255).
const GRAIN: f32 = 8.0;
const GRAIN_SIZE: usize = 256;

thread_local! {
    /// The tint and how far it has faded in, only while the game page draws itself.
    static TINT: Cell<Option<(Color32, f32)>> = const { Cell::new(None) };
    /// What gradients to the right end in, with `brand` only.
    static SECOND: Cell<Option<Color32>> = const { Cell::new(None) };
}

/// Draws with surfaces tinted by `color`. `fade` goes from 0 to 1.
pub fn scoped<R>(color: Color32, fade: f32, add: impl FnOnce() -> R) -> R {
    with(color, None, fade, add)
}

/// Draws with surfaces in Gamut's own colors: accent, with gradients to accent 2.
pub fn brand<R>(add: impl FnOnce() -> R) -> R {
    with(theme::ACCENT(), Some(theme::ACCENT_2()), 1.0, add)
}

fn with<R>(color: Color32, second: Option<Color32>, fade: f32, add: impl FnOnce() -> R) -> R {
    struct Restore(Option<(Color32, f32)>, Option<Color32>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TINT.set(self.0);
            SECOND.set(self.1);
        }
    }
    let tone = crate::palette::toned_down;
    let _restore = Restore(TINT.replace(Some((tone(color), fade))), SECOND.replace(second.map(tone)));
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
    (color.unwrap_or_else(no_cover), fade)
}

/// The page's color without a cover.
fn no_cover() -> Color32 {
    theme::BG().lerp_to_gamma(theme::ACCENT(), 0.3)
}

pub fn active() -> bool {
    TINT.get().is_some()
}

/// The page's color at its strongest, just below the banner.
fn page() -> Color32 {
    TINT.get().map_or(theme::BG(), |(c, fade)| theme::BG().lerp_to_gamma(c, fade * STRENGTH))
}

/// `base` with some of the tint, for bright text; unchanged without one.
pub fn mix(base: Color32, amount: f32) -> Color32 {
    TINT.get().map_or(base, |(c, fade)| blend(base, c, amount * fade * STRENGTH))
}

/// Where a gradient on `base` starts and ends. Without a second color, it ends in a little of the first.
pub fn ends(base: Color32, amount: f32) -> [Color32; 2] {
    [mix(base, amount), SECOND.get().map_or_else(|| mix(base, ITEM), |c| blend(base, c, amount))]
}

/// `mix` for surfaces with dim text and links.
pub fn mix_dim(base: Color32, amount: f32) -> Color32 {
    [theme::TEXT_DIM(), theme::ACCENT()].into_iter().fold(mix(base, amount), |c, text| readable(c, base, text, DIM_TEXT))
}

/// `mix` for outlines, which have no text on them.
pub fn line(base: Color32, amount: f32) -> Color32 {
    TINT.get().map_or(base, |(c, fade)| base.lerp_to_gamma(lightened(c, luminance(base)), amount * fade * STRENGTH))
}

/// `color`, moved towards `base` until `text` is readable on it, or as readable as on `base`.
fn readable(color: Color32, base: Color32, text: Color32, ratio: f32) -> Color32 {
    until(color, base, text, ratio.min(contrast(text, base)))
}

/// `base` with some of `color`, but only as much as leaves bright text readable.
pub fn blend(base: Color32, color: Color32, amount: f32) -> Color32 {
    // Darker colors don't darken surfaces, or they'd disappear on the page: only their hue counts.
    let target = lightened(color, luminance(base));
    readable(base.lerp_to_gamma(target, amount), base, theme::TEXT(), BRIGHT_TEXT)
}

/// `color`, lightened to at least that luminance.
fn lightened(color: Color32, min: f32) -> Color32 {
    (0..=40).map(|i| color.lerp_to_gamma(Color32::WHITE, i as f32 / 40.0)).find(|c| luminance(*c) >= min).unwrap_or(Color32::WHITE)
}

/// Hue, saturation and value from the sRGB channels, each 0 to 1. egui's `Hsva` is linear,
/// which crowds the warm hues together (orange is at 13 degrees instead of 30) and changes the saturation.
pub fn hsv(c: Color32) -> [f32; 3] {
    let [r, g, b, _] = c.to_array().map(|v| v as f32 / 255.0);
    egui::ecolor::hsv_from_rgb([r, g, b]).into()
}

pub fn luminance(c: Color32) -> f32 {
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

/// The background of a card's title. Outside game pages it's plain, with a thin line below it that goes from
/// accent to accent 2: a gradient behind every title was too much.
pub fn strip(ctx: &Context, rect: Rect, radius: CornerRadius) -> Shape {
    if active() && SECOND.get().is_none() {
        let [from, to] = ends(CARD_HI(), STRIP);
        return Shape::Vec(vec![Shape::rect_filled(rect, radius, to), fade(ctx, rect, radius, from, false)]);
    }
    let [from, to] = [theme::ACCENT(), theme::ACCENT_2()].map(|c| c.lerp_to_gamma(theme::CARD(), LINE_SOFT));
    // A mesh, as egui draws thin rectangles as lines in one color.
    let line = theme::hmesh(rect.with_min_y(rect.bottom() - LINE), from, to);
    Shape::Vec(vec![Shape::rect_filled(rect, radius, CARD_HI()), line.into()])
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
    let page = page();
    let below = Rect::from_min_size(art.left_bottom(), egui::vec2(art.width(), PAGE_FADE));
    let fade = art.with_min_y(egui::lerp(art.y_range(), FADE_FROM));
    rows(ui, fade, None, |t| Color32::TRANSPARENT.lerp_to_gamma(page, ease(t)));
    rows(ui, below, None, |t| page.lerp_to_gamma(theme::BG(), ease(t)));
    let grainy = fade.with_max_y(art.bottom() + art.height() * 0.5);
    rows(ui, grainy, Some(grain(ui.ctx())), |t| Color32::from_white_alpha((GRAIN * (t * std::f32::consts::PI).sin()).round() as u8));
}

/// A soft shadow in the shape of the title's letters, for banners that are light behind it.
pub fn title_shadow(ui: &Ui, pos: egui::Pos2, title: &std::sync::Arc<egui::Galley>) {
    for (radius, copies, alpha) in TITLE_SHADOW {
        for i in 0..copies {
            let at = pos + egui::vec2(0.0, 1.0) + radius * egui::Vec2::angled(std::f32::consts::TAU * i as f32 / copies as f32);
            ui.painter().galley_with_override_text_color(at, title.clone(), Color32::from_black_alpha(alpha));
        }
    }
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
    sized_button(ui, enabled, egui::RichText::new(text).size(17.0), egui::vec2(150.0, 38.0), from, to)
}

/// `main_button` in another size.
pub fn sized_button(ui: &mut Ui, enabled: bool, text: egui::RichText, size: egui::Vec2, from: Color32, to: Color32) -> egui::Response {
    let bg = ui.painter().add(Shape::Noop);
    let button = egui::Button::new(text.strong().color(Color32::WHITE)).fill(Color32::TRANSPARENT).min_size(size);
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

    /// How much the title's shadow darkens the pixels next to its letters, at least: 95% of them in a render.
    const NEAR_LETTERS: f32 = 0.42;

    #[test]
    fn nothing_changes_without_a_tint() {
        let _colors = theme::COLORS.read();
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
    fn pages_keep_the_covers_color() {
        let _colors = theme::COLORS.read();
        let page_of = |c: [u8; 3]| scoped(Color32::from_rgb(c[0], c[1], c[2]), 1.0, page);
        // Dark colors stay as they are.
        for c in [[27, 27, 26], [0, 0, 0], [73, 40, 47], [49, 40, 31], [10, 28, 29]] {
            assert_eq!(page_of(c), Color32::from_rgb(c[0], c[1], c[2]));
        }
        // Bright ones are darker, but keep their hue.
        for c in [[149, 58, 152], [202, 205, 136], [216, 197, 170], [255, 206, 20], [153, 244, 248], [133, 108, 110], [40, 60, 240]] {
            let (got, want) = (crate::palette::lab(page_of(c)), crate::palette::lab(Color32::from_rgb(c[0], c[1], c[2])));
            let hue = |c: crate::palette::Lab| c[2].atan2(c[1]).to_degrees();
            let off = (hue(got) - hue(want) + 540.0).rem_euclid(360.0) - 180.0;
            assert!(got[0] < want[0] && off.abs() < 4.0, "{c:?}: {got:?}, {off} degrees off");
        }
        assert_eq!(page(), BG(), "no tint");
        assert_eq!(scoped(Color32::RED, 0.0, page), BG(), "not faded in yet");
        assert!(luminance(scoped(Color32::BLACK, 1.0, || mix(CARD_HI(), STRIP))) >= luminance(CARD_HI()) - 0.002, "black doesn't darken cards");
    }

    #[test]
    fn untinted_tiles_keep_their_dots() {
        let _colors = theme::COLORS.read();
        let mut out = Context::default().run_ui(Default::default(), |ui| _ = theme::tile(ui, "Label", "Value", Some(DANGER())));
        out.textures_delta.clear();
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::Circle(c) if c.fill == DANGER())));
    }

    #[test]
    fn covers_fade_in_and_textures_are_reused() {
        let _colors = theme::COLORS.read();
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
        assert_eq!(first, (no_cover(), 0.0), "no tint until the cover has loaded");
        assert_ne!(down, right);
        let fades: Vec<_> = (1..60).map(|i| frame(i as f64 / 60.0, Some(Color32::RED), true)).collect();
        assert!(fades.iter().all(|f| f.0 .0 == Color32::RED && (f.1, f.2) == (down, right)));
        assert!(fades.iter().any(|f| f.0 .1 > 0.0 && f.0 .1 < 1.0) && fades[58].0 .1 == 1.0);
        assert_eq!(frame(1.1, None, true).0, (Color32::RED, 1.0), "kept while a new cover loads");
        assert_eq!(frame(1.2, None, false).0, (no_cover(), 1.0), "no cover");
        assert!(grains.iter().all(|g| *g == grains[0]));
    }

    #[test]
    fn every_cover_color_stays_readable() {
        let _colors = theme::COLORS.read();
        // Every kind of color: 24 hues at several saturations and brightnesses, with grays, black and white.
        let all = (0..24).flat_map(|h| (0..=4).flat_map(move |s| (0..=5).map(move |v| [h as f32 / 24.0, s as f32 / 4.0, v as f32 / 5.0])));
        for [h, s, v] in all {
            let [r, g, b] = egui::ecolor::rgb_from_hsv((h, s, v)).map(|v| (v * 255.0).round() as u8);
            let color = Color32::from_rgb(r, g, b);
            scoped(color, 1.0, || {
                let check = |what: &str, text: Color32, bg: Color32, min: f32| {
                    let got = contrast(text, bg);
                    assert!(got >= min, "{what} on {bg:?} for {color:?}: {got:.2}");
                };
                let card = mix_dim(CARD(), CARD_TOP);
                check("labels", TEXT_DIM(), card, 4.5);
                check("links", ACCENT(), card, 4.5);
                check("description", Color32::from_rgb(196, 202, 214), card, 7.0);
                check("titles", TEXT(), mix(CARD_HI(), STRIP), 7.0);
                check("tabs", TEXT(), mix(PANEL(), BAR), 7.0);
                check("buttons", TEXT(), mix(CARD_HI(), ITEM), 7.0);
                check("title", Color32::WHITE, page(), 3.0);
                for row in [CARD_HI(), CARD().lerp_to_gamma(theme::well(), 0.45)] {
                    check("session rows", TEXT_DIM(), mix_dim(row, ROW), 4.5);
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
    fn own_colors_go_from_accent_to_accent_2() {
        let _colors = theme::COLORS.read();
        let plain = scoped(ACCENT(), 1.0, || ends(CARD_HI(), STRIP));
        brand(|| {
            for (base, amount) in [(CARD_HI(), STRIP), (PANEL(), HEADER)] {
                let [from, to] = ends(base, amount);
                assert!(hsv(to)[0] > hsv(from)[0] + 0.05, "blue, then purple");
                for bg in [from, to] {
                    assert!(contrast(TEXT(), bg) >= 7.0 && contrast(legible(TEXT_DIM(), bg, 4.5), bg) >= 4.5, "{bg:?}");
                }
            }
            assert_eq!(scoped(ACCENT(), 1.0, || ends(CARD_HI(), STRIP)), plain, "a page inside has no second color");
        });
        assert_eq!(scoped(ACCENT(), 1.0, || ends(CARD_HI(), STRIP)), plain, "nor one after it");
        assert_eq!(plain[1], scoped(ACCENT(), 1.0, || mix(CARD_HI(), ITEM)));
    }

    #[test]
    fn card_titles_are_plain_with_a_line_in_our_own_colors() {
        let _colors = theme::COLORS.read();
        let ctx = Context::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(200.0, 40.0));
        let parts = || match strip(&ctx, rect, CornerRadius::ZERO) {
            Shape::Vec(v) => v,
            s => vec![s],
        };
        let fill = |s: &Shape| if let Shape::Rect(r) = s { Some((r.fill, r.brush.is_some())) } else { None };
        let page = scoped(ACCENT(), 1.0, parts);
        assert_eq!(fill(&page[0]), Some((scoped(ACCENT(), 1.0, || mix(CARD_HI(), ITEM)), false)));
        assert!(fill(&page[1]).is_some_and(|f| f.1), "game pages keep their gradient");
        // Edit game, and pages without a tint.
        for own in [brand(parts), parts()] {
            assert_eq!(fill(&own[0]), Some((CARD_HI(), false)));
            let Shape::Mesh(line) = &own[1] else { panic!("no line") };
            assert_eq!(line.calc_bounds(), rect.with_min_y(38.0));
            assert!(hsv(line.vertices[1].color)[0] > hsv(line.vertices[0].color)[0] + 0.05, "blue, then purple");
            assert!(line.vertices.iter().all(|v| contrast(v.color, CARD_HI()) >= 3.0));
        }
    }

    #[test]
    fn title_is_readable_on_a_white_banner() {
        let _colors = theme::COLORS.read();
        assert_eq!([0.0, 0.5, 1.0].map(ease), [0.0, 0.5, 1.0]);
        // Large text needs 3:1. On white banners, that includes its shadow.
        scoped(Color32::WHITE, 1.0, || {
            // The last line and the one above it.
            for (h, up) in [200.0, 380.0, 700.0].into_iter().flat_map(|h| [(h, 30.0), (h, 70.0)]) {
                let t = egui::remap_clamp((h - up) / (h * ART), FADE_FROM..=1.0, 0.0..=1.0);
                let bg = Color32::WHITE.lerp_to_gamma(page(), ease(t));
                let got = contrast(Color32::WHITE, bg.lerp_to_gamma(Color32::BLACK, NEAR_LETTERS));
                assert!(got >= 3.0, "{h}, {up}: {got}");
            }
        });
    }

    #[test]
    fn buttons_and_badges_are_readable() {
        let _colors = theme::COLORS.read();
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
