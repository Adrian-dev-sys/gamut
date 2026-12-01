//! The frame around popups: a title strip, what scrolls, and a bar of buttons that's always visible.
use crate::glyphs::{self, Btn};
use crate::theme::{self, ACCENT, ACCENT_2, TEXT};
use crate::tint;
use egui::{pos2, vec2, Align, Color32, Context, CornerRadius, Id, Key, Layout, Margin, ModalResponse, Rect, Response, RichText, ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2};

pub const PAD: f32 = 18.0;
pub const HEADER: f32 = 56.0;
pub const FOOTER: f32 = 60.0;

#[derive(Clone, Copy)]
pub enum Size {
    /// This wide and as tall as its text, all on one card.
    Text(f32),
    /// This wide and as tall as its cards.
    Cards(f32),
    /// Always this big, for long lists.
    Full(Vec2),
}

/// A centered popup. `add` draws an optional `bar`, then a `body` or `list`, then an optional `footer`.
/// `stacked` dims what's behind it, for popups over another one. ✕, Esc and a click outside clear `open`.
pub fn show<R>(ctx: &Context, id: &str, title: &str, size: Size, stacked: bool, open: &mut bool, add: impl FnOnce(&mut Ui) -> R) -> ModalResponse<R> {
    let screen = ctx.content_rect().size();
    let (w, h, fill) = match size {
        Size::Text(w) => (w, None, theme::CARD()),
        Size::Cards(w) => (w, None, theme::BG()),
        Size::Full(s) => (s.x, Some(s.y), theme::BG()),
    };
    let width = w.min(screen.x - 80.0).floor();
    let dim = if stacked { theme::STACKED } else { Color32::TRANSPARENT };
    let r = theme::popup(ctx, Id::unique(id), frame(ctx, fill), dim, |ui| {
        ui.set_width(width);
        match h {
            Some(h) => {
                let h = h.min(screen.y - 60.0).floor();
                ui.set_min_height(h);
                ui.set_max_height(h);
            }
            None => ui.set_max_height(screen.y - 60.0),
        }
        // The parts touch; each sets its own spacing inside.
        ui.spacing_mut().item_spacing.y = 0.0;
        let (rect, _) = ui.allocate_exact_size(vec2(width, HEADER), Sense::hover());
        header(ui, rect, title, "Close (Esc)", open);
        add(ui)
    });
    if outside(&r) {
        *open = false;
    }
    r
}

/// The frame of every popup.
pub fn frame(ctx: &Context, fill: Color32) -> egui::Frame {
    let shadow = ctx.global_style().visuals.window_shadow;
    egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, theme::BORDER())).corner_radius(12).shadow(shadow)
}

/// The title strip in `rect`, with the ✕.
pub fn header(ui: &mut Ui, rect: Rect, title: &str, hint: &str, open: &mut bool) {
    let top = CornerRadius { nw: 11, ne: 11, sw: 0, se: 0 };
    ui.painter().add(tint::strip(ui.ctx(), rect, top));
    let x = Rect::from_center_size(pos2(rect.right() - PAD - 14.0, rect.center().y), Vec2::splat(28.0));
    let mut job = egui::text::LayoutJob::simple_singleline(title.into(), theme::bold(theme::body() + 6.0), TEXT());
    job.wrap = egui::text::TextWrapping::truncate_at_width(x.left() - rect.left() - PAD - 8.0);
    let title = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.left() + PAD, rect.center().y - title.size().y / 2.0), title, TEXT());
    // Not a scope: that would move what's drawn next up to the ✕.
    let r = theme::x_button(&mut ui.new_child(UiBuilder::new().max_rect(x)), 28.0);
    if r.on_hover_text(hint).clicked() || esc(ui) {
        *open = false;
    }
}

/// Text on the right of the title strip. Call it right after `show` opens, with a short title.
pub fn header_note(ui: &Ui, text: &str) {
    let at = pos2(ui.min_rect().right() - PAD - 42.0, ui.min_rect().top() + HEADER / 2.0);
    ui.painter().text(at, egui::Align2::RIGHT_CENTER, text, egui::FontId::proportional(theme::body()), theme::TEXT_DIM());
}

/// Esc was pressed, for this popup: it's on top, and no dropdown is open (that closes first).
pub fn esc(ui: &Ui) -> bool {
    let top = ui.memory(|m| m.top_modal_layer()) == Some(ui.layer_id());
    top && !egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Escape))
}

/// Holding Esc counts once, or it would close what's under the top popup too. Call it first each frame.
pub fn esc_once(ctx: &Context) {
    ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { key: Key::Escape, repeat: true, .. })));
}

/// A click outside this popup, which closes it. Not one that closes a dropdown, brings Gamut to the
/// front, or ends the double-click that opened the popup. Call it every frame.
pub fn outside<R>(r: &ModalResponse<R>) -> bool {
    let ctx = &r.response.ctx;
    let (time, focused, pressed) = ctx.input(|i| (i.time, i.events.contains(&egui::Event::WindowFocused(true)), i.pointer.any_pressed()));
    // When Gamut came to the front, and whether the last press did that.
    let id = Id::unique("came_to_front");
    let (mut at, mut front) = ctx.data_mut(|d| d.get_temp(id)).unwrap_or((f64::MIN, false));
    if focused {
        at = time;
    }
    if pressed {
        front = time - at < 0.3;
    }
    ctx.data_mut(|d| d.insert_temp(id, (at, front)));
    let click = &r.backdrop_response;
    click.clicked() && !click.double_clicked() && !click.triple_clicked() && !r.any_popup_open && !front
}

fn spaced(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = ui.ctx().global_style().spacing.item_spacing.y;
}

/// Controls that stay above what scrolls.
pub fn bar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = Margin { left: PAD as i8, right: PAD as i8, top: 12, bottom: 0 };
    let shown = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.set_width(ui.available_width());
        spaced(ui);
        theme::raised_widgets(ui);
        add(ui)
    });
    shown.inner
}

/// What scrolls, with the footer's height left free if there is one. `fill`: takes all the height left.
pub fn body<R>(ui: &mut Ui, salt: &str, fill: bool, foot: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let area = area(ui, salt, foot).auto_shrink([false, !fill]);
    let shown = area.show(ui, |ui| {
        let r = egui::Frame::new().inner_margin(Margin { left: PAD as i8, right: PAD as i8, top: 14, bottom: 14 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            spaced(ui);
            theme::raised_widgets(ui);
            add(ui)
        });
        follow_focus(ui);
        r.inner
    });
    shown.inner
}

/// The scroll area of `body`, to draw only a long list's visible rows.
pub fn area(ui: &Ui, salt: &str, foot: bool) -> ScrollArea {
    let h = ui.available_height() - if foot { FOOTER } else { 0.0 };
    ScrollArea::vertical().id_salt(("dialog", salt)).max_height(h.max(40.0)).min_scrolled_height(40.0)
}

/// In a scroll area: keeps the focused widget in view as the focus moves, which egui doesn't do.
pub fn follow_focus(ui: &mut Ui) {
    let id = ui.scope_id().with("followed");
    let focused = ui.memory(|m| m.focused());
    if ui.data_mut(|d| d.get_temp::<Option<Id>>(id)).flatten() == focused {
        return;
    }
    ui.data_mut(|d| d.insert_temp(id, focused));
    let Some(r) = focused.and_then(|id| ui.ctx().read_response(id)).filter(|r| r.layer_id == ui.layer_id()) else { return };
    // Only what the scroll area cuts off; the bar and the footer never are.
    if r.interact_rect.height() + 1.0 < r.rect.height() {
        ui.scroll_to_rect(r.rect.expand2(vec2(0.0, 20.0)), None);
    }
}

/// The background of the buttons' bar.
pub fn paint_footer(ui: &Ui, rect: Rect) {
    let bottom = CornerRadius { nw: 0, ne: 0, sw: 11, se: 11 };
    ui.painter().rect_filled(rect, bottom, theme::PANEL());
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, theme::edge()));
}

/// The bar of buttons, with an optional note on its left. They keep the order they're added in
/// (a popup opened with a controller starts on its first widget).
pub fn footer<R>(ui: &mut Ui, note: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let left = |ui: &mut Ui| _ = ui.add(egui::Label::new(theme::note(note)).wrap());
    footer_with(ui, |ui| if !note.is_empty() { left(ui) }, add)
}

/// The bar of buttons, with the controller's buttons on its left, as many as fit.
pub fn footer_keys<R>(ui: &mut Ui, keys: &[(Btn, &str)], add: impl FnOnce(&mut Ui) -> R) -> R {
    footer_with(ui, |ui| glyphs::hints(ui, keys), add)
}

fn footer_with<R>(ui: &mut Ui, left: impl FnOnce(&mut Ui), add: impl FnOnce(&mut Ui) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOTER), Sense::hover());
    paint_footer(ui, rect);
    let inner = rect.shrink2(vec2(PAD, 0.0));
    // On the right, so it needs last frame's width.
    let id = ui.scope_id().with("footer_width");
    let last: f32 = ui.data_mut(|d| d.get_temp(id)).unwrap_or(0.0);
    let at = Rect::from_min_size(pos2((inner.right() - last).max(inner.left()), inner.top()), inner.size());
    let buttons = ui.scope_builder(UiBuilder::new().max_rect(at).layout(Layout::left_to_right(Align::Center)), |ui| {
        theme::raised_widgets(ui);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        add(ui)
    });
    let w = buttons.response.rect.width();
    if (w - last).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, w));
        ui.ctx().request_discard("footer width");
    }
    let rest = inner.with_max_x(inner.right() - w - 14.0);
    left(&mut ui.new_child(UiBuilder::new().max_rect(rest).layout(Layout::left_to_right(Align::Center))));
    buttons.inner
}

pub fn button(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    ui.add_enabled(enabled, egui::Button::new(text).min_size(vec2(90.0, 36.0)))
}

/// The main button; at most one per popup.
pub fn main_button(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    tint::sized_button(ui, enabled, RichText::new(text).size(theme::body() + 1.0), vec2(120.0, 36.0), ACCENT(), ACCENT_2())
}

/// For what can't be undone.
pub fn danger_button(ui: &mut Ui, text: &str) -> Response {
    let text = RichText::new(text).strong().color(Color32::WHITE);
    ui.add(egui::Button::new(text).fill(theme::DANGER()).min_size(vec2(90.0, 36.0)))
}

/// A line with buttons on its right; the text on its left is cut if it doesn't fit.
pub fn line(ui: &mut Ui, text: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            buttons(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                text(ui);
            });
        });
    });
}

/// A box in a card, for each item of a short list.
pub fn item<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let shown = egui::Frame::new().fill(theme::well()).stroke(Stroke::new(1.0, theme::edge())).corner_radius(8).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    shown.inner
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Plain,
    Main,
    Danger,
}

/// What happened to an `ask` popup.
#[derive(Default)]
pub struct Answer {
    /// The button that was clicked.
    pub clicked: Option<usize>,
    /// ✕, Esc or a click outside.
    pub closed: bool,
}

/// A short question. `buttons`: text, look and hover text, in their order; `extra` goes under the text.
#[allow(clippy::too_many_arguments)]
pub fn ask(ctx: &Context, id: &str, title: &str, stacked: bool, text: &str, note: &str, extra: impl FnOnce(&mut Ui), buttons: &[(&str, Look, &str)]) -> Answer {
    let (mut open, mut clicked) = (true, None);
    show(ctx, id, title, Size::Text(540.0), stacked, &mut open, |ui| {
        body(ui, id, false, true, |ui| {
            let line = (theme::body() * 1.45).round();
            ui.label(RichText::new(text).size(theme::body() + 1.0).line_height(Some(line + 1.0)).color(TEXT()));
            if !note.is_empty() {
                ui.label(theme::note(note));
            }
            extra(ui);
        });
        footer(ui, "", |ui| {
            for (i, (text, look, hover)) in buttons.iter().enumerate() {
                let r = match look {
                    Look::Plain => button(ui, true, text),
                    Look::Main => main_button(ui, true, text),
                    Look::Danger => danger_button(ui, text),
                };
                let r = if hover.is_empty() { r } else { r.on_hover_text(*hover) };
                if r.clicked() {
                    clicked = Some(i);
                }
            }
        });
    });
    Answer { clicked, closed: !open }
}

/// Draws popups without a window, for tests.
#[cfg(test)]
pub mod testing {
    use super::*;
    use egui::{Event, Shape};

    /// Popups with made-up data: name, area id, and what draws them.
    pub type Samples = Vec<(&'static str, String, Box<dyn FnMut(&Context)>)>;

    pub const LONG: &str = "A game with quite a long name that has to be cut in narrow windows: The Definitive Anniversary Edition";

    pub struct Run {
        pub ctx: Context,
        pub screen: Vec2,
        time: f64,
        /// Seconds between frames.
        pub step: f64,
        pub shapes: Vec<egui::epaint::ClippedShape>,
    }

    impl Run {
        pub fn new(screen: Vec2) -> Run {
            let ctx = Context::default();
            theme::apply(&ctx);
            Run { ctx, screen, time: 0.0, step: 0.2, shapes: Vec::new() }
        }

        pub fn frame(&mut self, events: Vec<Event>, draw: &mut dyn FnMut(&Context)) {
            self.time += self.step;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.screen)), time: Some(self.time), events, focused: true, ..Default::default() };
            let mut out = self.ctx.run_ui(input, |ui| {
                esc_once(ui.ctx());
                draw(ui.ctx())
            });
            out.textures_delta.clear();
            self.shapes = out.shapes;
        }

        pub fn frames(&mut self, draw: &mut dyn FnMut(&Context)) {
            (0..5).for_each(|_| self.frame(Vec::new(), draw));
        }

        pub fn texts(&self) -> Vec<(String, Rect)> {
            let text = |c: &egui::epaint::ClippedShape| match &c.shape {
                Shape::Text(t) if !t.galley.text().trim().is_empty() => Some((t.galley.text().to_string(), t.visual_bounding_rect().intersect(c.clip_rect))),
                _ => None,
            };
            self.shapes.iter().filter_map(text).filter(|t| t.1.is_positive()).collect()
        }

        /// The color of the last thing drawn with this text.
        pub fn color(&self, text: &str) -> Option<egui::Color32> {
            let color = |t: &egui::epaint::TextShape| match t.galley.job.sections.first().map(|s| s.format.color) {
                Some(c) if c != egui::Color32::PLACEHOLDER => c,
                _ => t.fallback_color,
            };
            self.shapes.iter().rev().find_map(|c| match &c.shape {
                Shape::Text(t) if t.galley.text() == text => Some(t.override_text_color.unwrap_or_else(|| color(t))),
                _ => None,
            })
        }

        /// Clicks the last thing drawn with this text.
        pub fn click(&mut self, text: &str, draw: &mut dyn FnMut(&Context)) {
            let texts = self.texts();
            let pos = texts.iter().rev().find(|t| t.0 == text).unwrap_or_else(|| panic!("no {text} in {texts:?}")).1.center();
            self.click_at(pos, draw);
        }

        pub fn click_at(&mut self, pos: egui::Pos2, draw: &mut dyn FnMut(&Context)) {
            self.frame(vec![Event::PointerMoved(pos)], draw);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }], draw);
            }
        }

        pub fn key(&mut self, key: Key, draw: &mut dyn FnMut(&Context)) {
            let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            self.frame(vec![event(true), event(false)], draw);
        }

        pub fn scroll(&mut self, at: egui::Pos2, y: f32, draw: &mut dyn FnMut(&Context)) {
            let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, y), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() };
            self.frame(vec![Event::PointerMoved(at), wheel], draw);
        }

        /// The text in the focused widget.
        pub fn focused(&self) -> Option<String> {
            let r = self.ctx.memory(|m| m.focused()).and_then(|id| self.ctx.read_response(id))?;
            self.texts().into_iter().rev().find(|t| r.rect.contains(t.1.center())).map(|t| t.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    const SCREENS: [Vec2; 5] = [vec2(720.0, 480.0), vec2(1137.0, 640.0), vec2(1280.0, 720.0), vec2(1422.0, 800.0), vec2(1920.0, 1080.0)];

    fn samples() -> Samples {
        let mut all = crate::ui::popup_samples();
        all.extend(crate::scan_ui::samples());
        all.extend(crate::health_ui::samples());
        all.extend(crate::picker::samples());
        all.extend(crate::achievements::samples());
        all.extend(crate::search_pop::samples());
        all
    }

    #[test]
    fn every_popup_fits() {
        let _colors = theme::COLORS.read();
        for screen in SCREENS {
            for (name, id, mut draw) in samples() {
                let draw = draw.as_mut();
                let mut run = Run::new(screen);
                run.frames(draw);
                let rect = |run: &Run| run.ctx.memory(|m| m.area_rect(Id::unique(&id))).unwrap_or_else(|| panic!("no {id}"));
                let first = rect(&run);
                let top = run.texts().into_iter().filter(|t| t.1.top() > first.top() + HEADER - 4.0).map(|t| t.1.top()).fold(f32::MAX, f32::min);
                assert!(top > first.top() + HEADER + 10.0, "{name} in {screen:?}: {top} is too close to the title");
                let at = format!("{name} in {screen:?}");
                assert!(first.width() <= screen.x - 77.0 && first.height() <= screen.y - 57.0, "{at}: {first:?}");
                let no_footer = ["health", "covers", "banners", "icons", "ra", "several", "search"].iter().any(|n| name.starts_with(n));
                for _ in 0..25 {
                    run.scroll(first.center(), -120.0, draw);
                    let rect = rect(&run);
                    assert!((rect.size() - first.size()).length() < 1.0, "{at}: {first:?} became {rect:?}");
                    let footer = run.texts().iter().any(|t| (t.1.center().y - rect.bottom() + FOOTER / 2.0).abs() < 4.0 && t.1.right() > rect.right() - 130.0);
                    assert!(footer || no_footer, "{at}: no buttons");
                    for (text, r) in run.texts() {
                        assert!(r.left() >= rect.left() + PAD - 2.0 && r.right() <= rect.right() - PAD + 2.0, "{at}: {text} {r:?} in {rect:?}");
                        assert!(rect.expand(1.0).contains_rect(r), "{at}: {text} {r:?} in {rect:?}");
                    }
                    for c in &run.shapes {
                        // Not shadows, the dimmed background, the popup, its header and footer, or the scroll bar.
                        if let egui::Shape::Rect(s) = &c.shape && s.blur_width == 0.0 && (s.fill.a() > 0 || s.stroke.width > 0.0) && (16.0..rect.width() - 4.0).contains(&s.rect.width()) {
                            assert!(s.rect.left() >= rect.left() + PAD - 1.0 && s.rect.right() <= rect.right() - PAD + 3.0, "{at}: {s:?} in {rect:?}");
                        }
                    }
                }
            }
        }
    }

    /// What a controller starts on: a popup it opens gets one Tab.
    #[test]
    fn first_focus() {
        let _colors = theme::COLORS.read();
        let want = [
            ("playnite", "Import"),
            ("playnite sure", "Yes, overwrite"),
            ("scanners", "My games"),
            ("found games", "Select all"),
            ("emulator games", "Select all"),
            ("health", "Check again"),
            ("covers", "Close"),
            ("review", "Leave out PlayStation Plus games (0)"),
            ("several", "Keep Epic"),
            ("question", "Cancel"),
            ("hooks", "Cancel"),
            ("discs", "Disc 1"),
            ("versions", "Suggestions  4"),
            ("group", "Take out"),
        ];
        let mut seen = 0;
        for (name, _, mut draw) in samples() {
            let Some((_, first)) = want.iter().find(|w| w.0 == name) else { continue };
            let mut run = Run::new(vec2(1280.0, 900.0));
            run.frames(draw.as_mut());
            run.key(Key::Tab, draw.as_mut());
            run.frames(draw.as_mut());
            assert_eq!(run.focused().as_deref(), Some(*first), "{name}");
            seen += 1;
        }
        assert_eq!(seen, want.len());
    }

    #[test]
    fn controller_hints_fit() {
        let _colors = theme::COLORS.read();
        for (width, all) in [(700.0, true), (400.0, false)] {
            let mut run = Run::new(vec2(1280.0, 720.0));
            run.frames(&mut |ctx| {
                show(ctx, "hints", "Title", Size::Cards(width), false, &mut true, |ui| {
                    header_note(ui, "12 games");
                    footer_keys(ui, &[(Btn::South, "Pick"), (Btn::East, "Close"), (Btn::Shoulders, "Another section")], |ui| _ = button(ui, true, "Done"));
                });
            });
            let at = |t: &str| run.texts().into_iter().find(|x| x.0 == t).map(|x| x.1);
            let (title, note, done) = (at("Title").unwrap(), at("12 games").unwrap(), at("Done").unwrap());
            assert!((title.center().y - note.center().y).abs() < 8.0 && note.left() > title.right(), "{title:?} {note:?}");
            assert_eq!(at("Another section").is_some(), all);
            assert_eq!(at("LB").is_some(), all, "never half of one");
            assert!((at("A").unwrap().center().y - done.center().y).abs() < 3.0);
        }
    }

    #[test]
    fn questions_keep_their_buttons_order() {
        let _colors = theme::COLORS.read();
        let buttons = [("First", Look::Danger, ""), ("Second", Look::Main, "Hover"), ("Third", Look::Plain, "")];
        let screen = vec2(1280.0, 720.0);
        for (i, (text, ..)) in buttons.iter().enumerate() {
            let mut got = Answer::default();
            let mut run = Run::new(screen);
            let mut draw = |ctx: &Context| got = ask(ctx, "ask", "Title", false, "Text?", "Note", |_| {}, &buttons);
            run.frames(&mut draw);
            let at = |t: &str| run.texts().iter().find(|x| x.0 == t).unwrap().1.left();
            assert!(at("First") < at("Second") && at("Second") < at("Third"));
            run.click(text, &mut draw);
            assert_eq!((got.clicked, got.closed), (Some(i), false));
        }
        let mut got = Answer::default();
        let mut run = Run::new(screen);
        let mut draw = |ctx: &Context| got = ask(ctx, "ask", "Title", false, "Text?", "", |_| {}, &buttons);
        run.frames(&mut draw);
        run.key(Key::Tab, &mut draw);
        run.frames(&mut draw);
        assert_eq!(run.focused().as_deref(), Some("First"));
        run.key(Key::Enter, &mut draw);
        assert_eq!(got.clicked, Some(0));
        let mut closed = false;
        let mut draw = |ctx: &Context| closed |= ask(ctx, "ask", "Title", false, "Text?", "", |_| {}, &buttons).closed;
        let mut run = Run::new(screen);
        run.frames(&mut draw);
        run.key(Key::Escape, &mut draw);
        assert!(closed);
    }

    const OUT: egui::Pos2 = pos2(5.0, 5.0);

    /// Esc or a click outside closes one popup, the last one opened, in whichever order they're drawn.
    #[test]
    fn closes_only_the_top_popup() {
        let _colors = theme::COLORS.read();
        for (first, click, held) in [(true, true, false), (true, false, false), (false, true, false), (false, false, false), (true, false, true), (false, false, true)] {
            let (mut under, mut over) = (true, false);
            let mut run = Run::new(vec2(1280.0, 720.0));
            let frames = |run: &mut Run, under: &mut bool, over: &mut bool, close: bool| {
                let mut draw = |ctx: &Context| {
                    let mut draw_over = |ctx: &Context| {
                        if *over {
                            let a = ask(ctx, "over", "Over", true, "Text", "", |_| {}, &[("OK", Look::Plain, "")]);
                            *over = !a.closed;
                        }
                    };
                    if first {
                        draw_over(ctx);
                    }
                    if *under {
                        show(ctx, "under", "Under", Size::Full(vec2(700.0, 600.0)), false, under, |_| {});
                    }
                    if !first {
                        draw_over(ctx);
                    }
                };
                if close && click {
                    run.click_at(OUT, &mut draw);
                } else if close && held {
                    let esc = |pressed| egui::Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
                    // egui marks the later ones as repeats.
                    (0..8).for_each(|_| run.frame(vec![esc(true)], &mut draw));
                    run.frame(vec![esc(false)], &mut draw);
                } else if close {
                    run.key(Key::Escape, &mut draw);
                }
                run.frames(&mut draw);
            };
            frames(&mut run, &mut under, &mut over, false);
            over = true;
            frames(&mut run, &mut under, &mut over, false);
            frames(&mut run, &mut under, &mut over, true);
            assert_eq!((under, over), (true, false), "{first} {click} {held}");
            frames(&mut run, &mut under, &mut over, true);
            assert_eq!((under, over), (false, false), "{first} {click}");
        }
    }

    #[test]
    fn a_dropdown_closes_first() {
        let _colors = theme::COLORS.read();
        [true, false].into_iter().for_each(dropdown_first);
    }

    fn dropdown_first(click: bool) {
        let mut run = Run::new(vec2(1280.0, 720.0));
        let mut open = true;
        let mut draw = |ctx: &Context| {
            show(ctx, "combo", "Combo", Size::Full(vec2(500.0, 400.0)), false, &mut open, |ui| {
                body(ui, "combo", true, false, |ui| crate::editor::combo(ui, "c", "Pick", 200.0, |ui| _ = ui.button("Item")));
            });
            if !open {
                ctx.data_mut(|d| d.insert_temp(Id::unique("closed"), true));
            }
        };
        let closed = |run: &Run| run.ctx.data(|d| d.get_temp::<bool>(Id::unique("closed"))).is_some();
        run.frames(&mut draw);
        run.click("Pick", &mut draw);
        run.frames(&mut draw);
        assert!(run.texts().iter().any(|t| t.0 == "Item"));
        for last in [false, true] {
            if click {
                run.click_at(OUT, &mut draw);
            } else {
                run.key(Key::Escape, &mut draw);
            }
            run.frames(&mut draw);
            assert!(!run.texts().iter().any(|t| t.0 == "Item") && closed(&run) == last, "{click} {last}");
        }
    }

    #[test]
    fn some_clicks_outside_dont_close() {
        let _colors = theme::COLORS.read();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut open = true;
        let mut draw = |ctx: &Context| {
            show(ctx, "p", "P", Size::Full(vec2(500.0, 400.0)), false, &mut open, |_| {});
            ctx.data_mut(|d| d.insert_temp(Id::unique("open"), open));
        };
        let is_open = |run: &Run| run.ctx.data(|d| d.get_temp::<bool>(Id::unique("open"))).unwrap();
        let mut run = Run::new(vec2(1280.0, 720.0));
        // The first click opens the popup.
        run.step = 0.02;
        run.frame(vec![egui::Event::PointerMoved(OUT), button(OUT, true), button(OUT, false)], &mut |_| {});
        run.frames(&mut draw);
        run.frame(vec![button(OUT, true)], &mut draw);
        run.frame(vec![button(OUT, false)], &mut draw);
        assert!(is_open(&run), "a double-click");
        run.step = 0.2;
        (0..3).for_each(|_| run.frames(&mut draw));
        run.frame(vec![egui::Event::WindowFocused(true), button(OUT, true)], &mut draw);
        run.frame(vec![button(OUT, false)], &mut draw);
        assert!(is_open(&run), "back to Gamut");
        (0..3).for_each(|_| run.frames(&mut draw));
        // Like when selecting text.
        let inside = pos2(640.0, 400.0);
        run.frame(vec![egui::Event::PointerMoved(inside)], &mut draw);
        run.frame(vec![button(inside, true)], &mut draw);
        run.frame(vec![egui::Event::PointerMoved(OUT)], &mut draw);
        run.frame(vec![button(OUT, false)], &mut draw);
        assert!(is_open(&run), "a drag from inside");
        (0..3).for_each(|_| run.frames(&mut draw));
        run.click_at(OUT, &mut draw);
        assert!(!is_open(&run));
    }

    /// Tab goes through a long list without losing sight of what's focused.
    #[test]
    fn scrolls_to_the_focus() {
        let _colors = theme::COLORS.read();
        let mut run = Run::new(vec2(1280.0, 720.0));
        let mut draw = |ctx: &Context| {
            let mut open = true;
            show(ctx, "long", "Long", Size::Full(vec2(500.0, 400.0)), false, &mut open, |ui| {
                body(ui, "long", true, true, |ui| (0..40).for_each(|i| _ = ui.button(format!("Item {i}"))));
                footer(ui, "", |ui| button(ui, true, "Close"));
            });
        };
        run.frames(&mut draw);
        for i in (0..40).chain([40]) {
            run.key(Key::Tab, &mut draw);
            (0..6).for_each(|_| run.frames(&mut draw));
            let want = if i == 40 { "Close".to_string() } else { format!("Item {i}") };
            assert_eq!(run.focused(), Some(want));
            let r = run.ctx.memory(|m| m.focused()).and_then(|id| run.ctx.read_response(id)).unwrap();
            assert!(r.rect.height() - r.interact_rect.height() < 1.0, "{i}: {r:?}");
        }
        // The last one is in the footer, so the list stays where it was.
        assert!(run.texts().iter().any(|t| t.0 == "Item 39"));
    }
}
