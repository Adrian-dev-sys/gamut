//! Controller buttons, drawn like those of the controller in use.
use crate::theme::{self, TEXT_DIM};
use egui::{pos2, vec2, Align2, Color32, Context, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Xbox,
    PlayStation,
    Nintendo,
}

/// Buttons by where they are: the bottom one is A, Cross or Nintendo's B.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    South,
    East,
    West,
    North,
    /// Both.
    Shoulders,
    /// Both.
    Triggers,
    /// The right stick, pressed.
    Stick,
    /// Menu, Options or +.
    Menu,
    /// View, PS or -.
    View,
}

/// How tall they're made.
pub const H: f32 = 24.0;
const TEXT_SIZE: f32 = 14.0;
const GAP: f32 = 6.0;

// Like the controllers, so not from the theme.
const FACE: Color32 = Color32::from_rgb(20, 21, 28);
const RIM: Color32 = Color32::from_rgb(98, 102, 120);
const INK: Color32 = Color32::from_rgb(236, 238, 245);

/// Which controller's buttons to draw (`gamepad::look`).
pub fn set_look(ctx: &Context, look: Look) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("controller_look"), look));
}

pub fn look(ctx: &Context) -> Look {
    ctx.data(|d| d.get_temp(egui::Id::unique("controller_look"))).unwrap_or_default()
}

/// What's on a round button.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Letter(&'static str, Color32),
    Cross,
    Circle,
    Square,
    Triangle,
    Lines,
    Windows,
    Plus,
    Minus,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Round(Mark),
    /// A tall, narrow button with three lines.
    Options,
    /// A shoulder button; on the left?
    Shoulder(&'static str, bool),
    Trigger(&'static str),
    /// A stick, with an arrow when its name doesn't say it's pressed.
    Stick(&'static str, bool),
}

fn parts(btn: Btn, look: Look) -> Vec<Part> {
    use Look::*;
    use Mark::*;
    let mark = match (btn, look) {
        (Btn::South, Xbox) => Letter("A", Color32::from_rgb(112, 200, 80)),
        (Btn::East, Xbox) => Letter("B", Color32::from_rgb(240, 84, 76)),
        (Btn::West, Xbox) => Letter("X", Color32::from_rgb(76, 156, 250)),
        (Btn::North, Xbox) => Letter("Y", Color32::from_rgb(248, 200, 56)),
        (Btn::South, PlayStation) => Cross,
        (Btn::East, PlayStation) => Circle,
        (Btn::West, PlayStation) => Square,
        (Btn::North, PlayStation) => Triangle,
        (Btn::South, Nintendo) => Letter("B", INK),
        (Btn::East, Nintendo) => Letter("A", INK),
        (Btn::West, Nintendo) => Letter("Y", INK),
        (Btn::North, Nintendo) => Letter("X", INK),
        (Btn::Shoulders, _) => {
            let (l, r) = [("LB", "RB"), ("L1", "R1"), ("L", "R")][look as usize];
            return vec![Part::Shoulder(l, true), Part::Shoulder(r, false)];
        }
        (Btn::Triggers, _) => {
            let (l, r) = [("LT", "RT"), ("L2", "R2"), ("ZL", "ZR")][look as usize];
            return vec![Part::Trigger(l), Part::Trigger(r)];
        }
        (Btn::Stick, _) => return vec![Part::Stick(["RS", "R3", "R"][look as usize], look != PlayStation)],
        (Btn::Menu, PlayStation) => return vec![Part::Options],
        (Btn::Menu, Xbox) => Lines,
        (Btn::Menu, Nintendo) => Plus,
        (Btn::View, Xbox) => Windows,
        (Btn::View, PlayStation) => Letter("PS", INK),
        (Btn::View, Nintendo) => Minus,
    };
    vec![Part::Round(mark)]
}

fn part_width(p: &Part) -> f32 {
    match p {
        Part::Round(_) | Part::Stick(..) => 24.0,
        Part::Options => 16.0,
        Part::Shoulder(..) => 32.0,
        Part::Trigger(_) => 28.0,
    }
}

/// How wide a button is when it's `h` tall.
pub fn width(btn: Btn, look: Look, h: f32) -> f32 {
    let parts = parts(btn, look);
    (parts.iter().map(part_width).sum::<f32>() + 3.0 * (parts.len() - 1) as f32) * h / H
}

/// Draws a button from its left middle.
pub fn paint(p: &Painter, at: Pos2, btn: Btn, look: Look, h: f32) {
    let mut x = at.x;
    for part in parts(btn, look) {
        let w = part_width(&part) * h / H;
        paint_part(p, pos2(x + w / 2.0, at.y), &part, h / H);
        x += w + 3.0 * h / H;
    }
}

/// `u`: the size of a point at the usual height.
fn paint_part(p: &Painter, c: Pos2, part: &Part, u: f32) {
    let rim = Stroke::new(1.0, RIM);
    let at = |x: f32, y: f32| c + vec2(x, y) * u;
    let label = |t: &str, size: f32, color: Color32| p.text(c, Align2::CENTER_CENTER, t, theme::bold(size * u), color);
    let lines = |w: f32| [-3.5, 0.0, 3.5].into_iter().for_each(|y| _ = p.line_segment([at(-w, y), at(w, y)], Stroke::new(1.5 * u, INK)));
    let body = |w: f32, h: f32, [nw, ne, sw, se]: [f32; 4]| {
        let r = |r: f32| (r * u).round() as u8;
        p.rect(Rect::from_center_size(c, vec2(w, h) * u), CornerRadius { nw: r(nw), ne: r(ne), sw: r(sw), se: r(se) }, FACE, rim, StrokeKind::Inside);
    };
    match *part {
        Part::Round(mark) => {
            p.circle(c, 11.5 * u, FACE, rim);
            let pen = |r, g, b| Stroke::new(2.0 * u, Color32::from_rgb(r, g, b));
            let ink = Stroke::new(2.0 * u, INK);
            match mark {
                Mark::Letter(t, color) => _ = label(t, if t.len() > 1 { 10.5 } else { 14.5 }, color),
                Mark::Cross => {
                    let pen = pen(128, 178, 240);
                    p.line_segment([at(-4.6, -4.6), at(4.6, 4.6)], pen);
                    p.line_segment([at(-4.6, 4.6), at(4.6, -4.6)], pen);
                }
                Mark::Circle => _ = p.circle_stroke(c, 5.4 * u, pen(246, 104, 108)),
                Mark::Square => _ = p.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0) * u), 0.0, pen(222, 146, 206), StrokeKind::Middle),
                Mark::Triangle => _ = p.add(Shape::closed_line(vec![at(0.0, -6.2), at(5.8, 3.8), at(-5.8, 3.8)], pen(74, 206, 170))),
                Mark::Lines => lines(5.0),
                Mark::Windows => {
                    let pen = Stroke::new(1.4 * u, INK);
                    let square = |x: f32, y: f32| Rect::from_center_size(at(x, y), vec2(7.0, 6.0) * u);
                    p.rect(square(-1.8, -1.6), 1.0, FACE, pen, StrokeKind::Middle);
                    p.rect(square(1.8, 1.6), 1.0, FACE, pen, StrokeKind::Middle);
                }
                Mark::Plus => {
                    p.line_segment([at(-5.0, 0.0), at(5.0, 0.0)], ink);
                    p.line_segment([at(0.0, -5.0), at(0.0, 5.0)], ink);
                }
                Mark::Minus => _ = p.line_segment([at(-5.0, 0.0), at(5.0, 0.0)], ink),
            }
        }
        Part::Options => {
            body(14.0, 23.0, [7.0; 4]);
            lines(3.0);
        }
        Part::Shoulder(t, left) => {
            body(32.0, 19.0, if left { [10.0, 4.0, 4.0, 4.0] } else { [4.0, 10.0, 4.0, 4.0] });
            label(t, 12.0, INK);
        }
        Part::Trigger(t) => {
            body(28.0, 23.0, [11.0, 11.0, 4.0, 4.0]);
            label(t, 12.0, INK);
        }
        Part::Stick(t, arrow) => {
            p.circle(c, 11.5 * u, FACE, rim);
            p.circle_stroke(c, 8.8 * u, rim);
            label(t, if t.len() > 1 { 9.5 } else { 11.0 }, INK);
            if arrow {
                p.add(Shape::convex_polygon(vec![at(-4.0, -12.0), at(4.0, -12.0), at(0.0, -7.5)], INK, Stroke::NONE));
            }
        }
    }
}

/// Buttons and what they do, on one line around `center`.
pub fn paint_hints(p: &Painter, center: Pos2, h: f32, size: f32, hints: &[(Btn, &str)]) {
    let look = look(p.ctx());
    let hints: Vec<_> = hints.iter().map(|(b, t)| (*b, p.layout_no_wrap(t.to_string(), FontId::proportional(size), TEXT_DIM()))).collect();
    let between = 14.0;
    let w: f32 = hints.iter().map(|(b, t)| width(*b, look, h) + GAP + t.size().x + between).sum::<f32>() - between;
    let mut x = center.x - w / 2.0;
    for (b, text) in hints {
        paint(p, pos2(x, center.y), b, look, h);
        x += width(b, look, h) + GAP;
        let w = text.size().x;
        p.galley(pos2(x, center.y - text.size().y / 2.0), text, TEXT_DIM());
        x += w + between;
    }
}

/// A button and what it does, as a widget.
pub fn hint(ui: &mut Ui, btn: Btn, what: &str) {
    let text = ui.painter().layout_no_wrap(what.into(), FontId::proportional(TEXT_SIZE), TEXT_DIM());
    let w = width(btn, look(ui.ctx()), H);
    let (rect, _) = ui.allocate_exact_size(vec2(w + GAP + text.size().x + 10.0, H), Sense::hover());
    paint(ui.painter(), rect.left_center(), btn, look(ui.ctx()), H);
    ui.painter().galley(pos2(rect.left() + w + GAP, rect.center().y - text.size().y / 2.0), text, TEXT_DIM());
}

/// As many hints as fit, each whole.
pub fn hints(ui: &mut Ui, hints: &[(Btn, &str)]) {
    for (btn, what) in hints {
        let text = ui.painter().layout_no_wrap(what.to_string(), FontId::proportional(TEXT_SIZE), TEXT_DIM()).size().x;
        if width(*btn, look(ui.ctx()), H) + GAP + text > ui.available_width() {
            break;
        }
        hint(ui, *btn, what);
    }
}

/// A clickable button that says which controller button does the same. `end` goes after that.
pub fn button<'a>(ui: &mut Ui, text: impl egui::IntoAtoms<'a>, btn: Btn, end: Option<egui::Atom<'a>>, min: f32) -> Response {
    let (look, h) = (look(ui.ctx()), 20.0);
    let id = egui::IdSalt::new("glyph");
    let mut atoms = text.into_atoms();
    let w = width(btn, look, h);
    atoms.push_right(egui::Atom::custom(id, vec2(w, h)));
    if let Some(end) = end {
        atoms.push_right(end);
    }
    let r = egui::Button::new(atoms).min_size(vec2(if min > 0.0 { min + w + GAP } else { 0.0 }, 0.0)).atom_ui(ui);
    if let Some(rect) = r.rect(id) {
        paint(ui.painter(), rect.left_center(), btn, look, h);
    }
    r.response
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOKS: [Look; 3] = [Look::Xbox, Look::PlayStation, Look::Nintendo];
    const ALL: [Btn; 9] = [Btn::South, Btn::East, Btn::West, Btn::North, Btn::Shoulders, Btn::Triggers, Btn::Stick, Btn::Menu, Btn::View];

    #[test]
    fn buttons_match_the_controller() {
        let letters = |look| ALL[..4].iter().flat_map(|b| parts(*b, look)).map(|p| match p {
            Part::Round(Mark::Letter(t, _)) => t,
            Part::Round(Mark::Cross) => "cross",
            Part::Round(Mark::Circle) => "circle",
            Part::Round(Mark::Square) => "square",
            Part::Round(Mark::Triangle) => "triangle",
            p => panic!("{p:?}"),
        }).collect::<Vec<_>>();
        assert_eq!(letters(Look::Xbox), ["A", "B", "X", "Y"]);
        assert_eq!(letters(Look::PlayStation), ["cross", "circle", "square", "triangle"]);
        assert_eq!(letters(Look::Nintendo), ["B", "A", "Y", "X"], "the other way around");
        let first = |b, l| parts(b, l)[0];
        assert_eq!(LOOKS.map(|l| first(Btn::Shoulders, l)), ["LB", "L1", "L"].map(|t| Part::Shoulder(t, true)));
        assert_eq!(LOOKS.map(|l| first(Btn::Triggers, l)), ["LT", "L2", "ZL"].map(Part::Trigger));
        for look in LOOKS {
            for (i, a) in ALL.iter().enumerate() {
                assert!(ALL[..i].iter().all(|b| parts(*a, look) != parts(*b, look)), "{a:?} on {look:?} isn't unique");
            }
        }
    }

    #[test]
    fn buttons_keep_room_at_the_end() {
        let _colors = theme::COLORS.read();
        let mut widths = [0.0; 2];
        crate::dialog::testing::Run::new(vec2(600.0, 200.0)).frames(&mut |ctx| {
            egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| {
                widths = [0.0, 150.0].map(|min| button(ui, "Filters", Btn::Stick, Some(egui::Atom::grow()), min).rect.width());
            });
        });
        assert!(widths[0] < 120.0 && widths[1] >= 150.0 + width(Btn::Stick, Look::Xbox, 20.0), "{widths:?}");
    }

    /// Everything that's drawn stays in the space it takes.
    #[test]
    fn buttons_stay_in_their_space() {
        let _colors = theme::COLORS.read();
        for look in LOOKS {
            for btn in ALL {
                for h in [H, 20.0] {
                    let mut run = crate::dialog::testing::Run::new(vec2(200.0, 100.0));
                    let w = width(btn, look, h);
                    run.frames(&mut |ctx| paint(&ctx.debug_painter(), pos2(50.0, 50.0), btn, look, h));
                    let space = Rect::from_min_size(pos2(50.0, 50.0 - h / 2.0), vec2(w, h)).expand(1.0);
                    assert!(!run.shapes.is_empty());
                    for s in &run.shapes {
                        let r = s.shape.visual_bounding_rect();
                        assert!(!r.is_positive() || space.contains_rect(r), "{btn:?} on {look:?}: {r:?} not in {space:?}");
                    }
                }
            }
        }
    }
}
