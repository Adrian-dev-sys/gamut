//! Controller on Achievements, Statistics and Screenshots: where egui's focus starts, its outline, and scrolling.
use egui::{pos2, vec2, Color32, Context, Id, Rect, Sense, Stroke, StrokeKind, Ui};

/// How far a move that finds nothing scrolls.
pub(super) const STEP: f32 = 160.0;
/// Room left around a widget that's scrolled into view.
const ROOM: f32 = 40.0;

fn anchor() -> Id {
    Id::unique("page_anchor")
}

#[derive(Default)]
pub(super) struct PageFocus {
    /// Focus something next frame.
    pub(super) seek: bool,
    /// Pending scroll, down is positive.
    pub(super) scroll: f32,
    /// The last focused widget, to return to after a game or screenshot closes.
    last: Option<Id>,
    /// It was already scrolled into view.
    seen: Option<Id>,
    tried: bool,
}

impl PageFocus {
    /// Before a frame: true when it needs a Down key, to get from the anchor to the nearest widget.
    pub(super) fn step(&mut self, ctx: &Context) -> bool {
        if ctx.memory(|m| m.focused()) != Some(anchor()) {
            self.tried = false;
            return false;
        }
        if self.tried {
            // Nothing below: scroll instead.
            ctx.memory_mut(|m| m.surrender_focus(anchor()));
            self.scroll += STEP;
        }
        self.tried = !self.tried;
        self.tried
    }

    /// Before drawing a page.
    pub(super) fn before(&mut self, ui: &mut Ui) {
        let d = std::mem::take(&mut self.scroll);
        if d != 0.0 {
            ui.scroll_with_delta_animation(vec2(0.0, -d), egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        let seek = std::mem::take(&mut self.seek);
        if seek {
            let back = self.last.filter(|id| ui.ctx().read_response(*id).is_some_and(|r| r.interact_rect.is_positive()));
            ui.memory_mut(|m| m.request_focus(back.unwrap_or(anchor())));
            self.seen = None;
            ui.ctx().request_repaint();
        }
        // Widgets' ids aren't known here, so focus starts at the top middle and moves down.
        if ui.memory(|m| m.focused()) == Some(anchor()) {
            let at = ui.max_rect().center_top();
            ui.interact(Rect::from_min_size(pos2(at.x, at.y - 1.0), vec2(1.0, 1.0)), anchor(), Sense::focusable_noninteractive());
            ui.ctx().request_repaint();
        }
    }

    /// After drawing it: scrolls to the focused widget when it changes and outlines it.
    pub(super) fn after(&mut self, ctx: &Context) {
        let focused = ctx.memory(|m| m.focused()).filter(|id| *id != anchor());
        let Some(r) = focused.and_then(|id| ctx.read_response(id)) else { return };
        let (rect, shown) = (r.rect, r.interact_rect);
        self.last = focused;
        if std::mem::replace(&mut self.seen, focused) != focused {
            if rect.top() < shown.top() - 1.0 {
                self.scroll = rect.top() - shown.top() - ROOM;
            } else if rect.bottom() > shown.bottom() + 1.0 {
                self.scroll = rect.bottom() - shown.bottom() + ROOM;
            }
            ctx.request_repaint();
        }
        let p = ctx.layer_painter(r.layer_id).with_clip_rect(shown.expand(4.0));
        p.rect_stroke(rect.expand(1.0), 8.0, Stroke::new(2.5, Color32::WHITE), StrokeKind::Middle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key};

    struct Run {
        ctx: Context,
        focus: PageFocus,
        time: f64,
        offset: f32,
        ids: Vec<Id>,
        clicked: Option<usize>,
    }

    impl Run {
        /// A bar and a scrolling page of 60 rows with 2 buttons each.
        fn frame(&mut self, key: Option<Key>) {
            self.time += 0.05;
            let key = if self.focus.step(&self.ctx) { Some(Key::ArrowDown) } else { key };
            let events = key.into_iter().flat_map(|key| [true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() }));
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                time: Some(self.time),
                events: events.collect(),
                focused: true,
                ..Default::default()
            };
            let (focus, offset, ids, clicked) = (&mut self.focus, &mut self.offset, &mut self.ids, &mut self.clicked);
            let mut out = self.ctx.run_ui(input, |ui| {
                let _ = ui.button("In the bar");
                focus.before(ui);
                ids.clear();
                let area = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for i in 0..60 {
                        ui.horizontal(|ui| {
                            for j in 0..2 {
                                let r = ui.add_sized(vec2(180.0, 40.0), egui::Button::new("Item"));
                                ids.push(r.id);
                                if r.clicked() {
                                    *clicked = Some(i * 2 + j);
                                }
                            }
                        });
                    }
                });
                *offset = area.state.clamped_offset().y;
                focus.after(ui.ctx());
            });
            out.textures_delta.clear();
        }

        fn frames(&mut self) {
            (0..6).for_each(|_| self.frame(None));
        }

        fn press(&mut self, key: Key) {
            self.frame(Some(key));
            self.frames();
        }

        fn at(&self) -> Option<usize> {
            let f = self.ctx.memory(|m| m.focused())?;
            self.ids.iter().position(|id| *id == f)
        }
    }

    #[test]
    fn focus_moves_scrolls_and_returns() {
        let mut run = Run { ctx: Context::default(), focus: PageFocus::default(), time: 0.0, offset: 0.0, ids: Vec::new(), clicked: None };
        run.frames();
        assert_eq!(run.at(), None);
        // The first move lands on the page, not the bar.
        run.focus.seek = true;
        run.frames();
        let first = run.at().unwrap();
        assert!(first < 2, "{first}");
        for _ in 0..20 {
            run.press(Key::ArrowDown);
        }
        assert_eq!(run.at(), Some(first + 40));
        let r = run.ctx.read_response(run.ids[first + 40]).unwrap();
        assert!(run.offset > 500.0 && r.rect.height() - r.interact_rect.height() < 1.0, "{} {r:?}", run.offset);
        run.press(Key::Enter);
        assert_eq!(run.clicked, Some(first + 40));
        // After something covered the page, it picks up where it was.
        run.ctx.memory_mut(|m| m.surrender_focus(run.ids[first + 40]));
        run.frames();
        run.focus.seek = true;
        run.frames();
        assert_eq!(run.at(), Some(first + 40));
        // Scrolled away with the stick: it starts from what's on screen.
        let before = run.offset;
        run.focus.scroll = 600.0;
        run.frames();
        assert!((run.offset - before - 600.0).abs() < 1.0);
        run.ctx.memory_mut(|m| m.surrender_focus(run.ids[first + 40]));
        run.frames();
        run.focus.seek = true;
        run.frames();
        let r = run.ctx.read_response(run.ids[run.at().unwrap()]).unwrap();
        assert!(run.at() > Some(first + 40) && r.interact_rect.is_positive(), "{:?}", run.at());
        for _ in 0..40 {
            run.press(Key::ArrowUp);
        }
        assert!(run.offset < 50.0, "{}", run.offset);
    }
}
