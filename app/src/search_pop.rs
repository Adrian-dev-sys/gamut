//! Big screen search: a centered popup with an on-screen keyboard driven by the controller.
use crate::dialog;
use crate::editor::field_ui;
use crate::gamepad::Pad;
use crate::glyphs::Btn;
use crate::theme::{ACCENT, CARD};
use crate::ui::Nav;
use egui::text::{CCursor, CCursorRange};
use egui::{vec2, Color32, RichText, Stroke};

use crate::osk::ROWS;
/// Bottom row: label and the columns (of 10) it spans.
const SPECIAL: [(&str, usize, usize); 4] = [("Space", 0, 3), ("Delete", 3, 6), ("Clear", 6, 8), ("Done", 8, 10)];

#[derive(Default)]
pub struct SearchPop {
    row: usize,
    col: usize,
    /// The on-screen keys changed the text (or it just opened): typing goes on at its end.
    focus_field: bool,
}

enum Key {
    Char(char),
    Space,
    Delete,
    Clear,
    Done,
}

impl SearchPop {
    pub fn new() -> Self {
        SearchPop { row: 1, col: 0, focus_field: true }
    }

    fn key_at(&self, row: usize, col: usize) -> Key {
        if row < ROWS.len() {
            return Key::Char(ROWS[row].chars().nth(col).unwrap_or(' '));
        }
        match SPECIAL.iter().position(|s| col >= s.1 && col < s.2) {
            Some(0) => Key::Space,
            Some(1) => Key::Delete,
            Some(2) => Key::Clear,
            _ => Key::Done,
        }
    }

    /// Applies a key; true when the popup should close.
    fn press(k: Key, q: &mut String) -> bool {
        match k {
            Key::Char(c) => q.extend(c.to_lowercase()),
            Key::Space => q.push(' '),
            Key::Delete => {
                q.pop();
            }
            Key::Clear => q.clear(),
            Key::Done => return true,
        }
        false
    }

    /// Controller input; true when the popup should close.
    pub fn pad(&mut self, p: Pad, q: &mut String) -> bool {
        match p {
            Pad::Nav(Nav::Left) => self.col = (self.col + 9) % 10,
            Pad::Nav(Nav::Right) => self.col = (self.col + 1) % 10,
            Pad::Nav(Nav::Up) => self.row = (self.row + ROWS.len()) % (ROWS.len() + 1),
            Pad::Nav(Nav::Down) => self.row = (self.row + 1) % (ROWS.len() + 1),
            Pad::Confirm => {
                self.focus_field = true;
                return Self::press(self.key_at(self.row, self.col), q);
            }
            Pad::Favorite => {
                self.focus_field = true;
                q.pop();
            }
            Pad::Back | Pad::Search | Pad::Menu => return true,
            _ => {}
        }
        false
    }

    /// Draws the popup; true when it should close (✕, Done, Enter, Esc or a click outside).
    pub fn show(&mut self, ctx: &egui::Context, q: &mut String, count: &str) -> bool {
        let (mut open, mut done) = (true, false);
        // Shorter keys in low windows.
        let key_h = ((ctx.content_rect().height() - 330.0) / (ROWS.len() + 1) as f32).clamp(24.0, 46.0).floor();
        dialog::show(ctx, "search_pop", "Search", dialog::Size::Cards(680.0), false, &mut open, |ui| {
            dialog::header_note(ui, count);
            dialog::body(ui, "search_pop", false, true, |ui| {
                let edit = egui::TextEdit::singleline(q).id_salt("search_pop").font(egui::FontId::proportional(20.0)).hint_text("Type a name").desired_width(f32::INFINITY);
                let field = field_ui(ui, |ui| ui.add(edit));
                if std::mem::take(&mut self.focus_field) {
                    field.request_focus();
                    let mut state = egui::text_edit::TextEditState::load(ctx, field.id).unwrap_or_default();
                    state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(q.chars().count()))));
                    state.store(ctx, field.id);
                }
                done |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(6.0);
                done |= self.keys(ui, key_h, q);
            });
            dialog::footer_keys(ui, &[(Btn::South, "Type"), (Btn::West, "Delete"), (Btn::East, "Close")], |_| {});
        });
        done || !open
    }

    /// The on-screen keys; true when Done was clicked.
    fn keys(&mut self, ui: &mut egui::Ui, h: f32, q: &mut String) -> bool {
        let gap = 6.0;
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        let key_w = (ui.available_width() - 9.0 * gap) / 10.0;
        let mut pressed = None;
        let mut key = |ui: &mut egui::Ui, label: &str, w: f32, at: bool, k: Key| {
            let mut b = egui::Button::new(RichText::new(label).size(18.0)).sense(egui::Sense::CLICK);
            if at {
                b = b.fill(CARD().lerp_to_gamma(ACCENT(), 0.35)).stroke(Stroke::new(2.0, Color32::WHITE));
            }
            if ui.add_sized(vec2(w, h), b).clicked() {
                pressed = Some(k);
            }
        };
        for (r, row) in ROWS.iter().enumerate() {
            ui.horizontal(|ui| {
                for (c, ch) in row.chars().enumerate() {
                    key(ui, &ch.to_string(), key_w, (self.row, self.col) == (r, c), Key::Char(ch));
                }
            });
        }
        ui.horizontal(|ui| {
            for (label, from, to) in SPECIAL {
                let w = key_w * (to - from) as f32 + gap * (to - from - 1) as f32;
                let at = self.row == ROWS.len() && (from..to).contains(&self.col);
                key(ui, label, w, at, self.key_at(ROWS.len(), from));
            }
        });
        let Some(k) = pressed else { return false };
        // The click took the focus.
        self.focus_field = true;
        ui.ctx().request_repaint();
        Self::press(k, q)
    }
}

#[cfg(test)]
pub fn samples() -> dialog::testing::Samples {
    let (mut pop, mut q) = (SearchPop::new(), String::from("star"));
    vec![("search", "search_pop".into(), Box::new(move |ctx| _ = pop.show(ctx, &mut q, "1,128 of 12,950 games")))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::testing::Run;
    use egui::Event;

    #[test]
    fn keys_and_typing_mix() {
        let _colors = crate::theme::COLORS.read();
        let (mut pop, mut q, mut closed) = (SearchPop::new(), String::from("st"), false);
        let mut run = Run::new(vec2(1422.0, 800.0));
        macro_rules! draw {
            () => { &mut |ctx: &egui::Context| closed |= pop.show(ctx, &mut q, "3 games") };
        }
        run.frames(draw!());
        assert!(run.texts().iter().any(|t| t.0 == "3 games"));
        run.frame(vec![Event::Text("a".into())], draw!());
        assert_eq!(q, "sta", "opens ready to type, after the old search");
        // The controller's cursor starts on Q; one down is A.
        pop.pad(Pad::Nav(Nav::Down), &mut q);
        pop.pad(Pad::Confirm, &mut q);
        run.frames(draw!());
        run.frame(vec![Event::Text("b".into())], draw!());
        assert_eq!(q, "staab");
        run.click("P", draw!());
        run.frames(draw!());
        run.frame(vec![Event::Text("c".into())], draw!());
        assert_eq!(q, "staabpc");
        pop.pad(Pad::Favorite, &mut q);
        run.frames(draw!());
        run.click("Space", draw!());
        // The first one: the hints have one too.
        let delete = run.texts().iter().find(|t| t.0 == "Delete").unwrap().1.center();
        run.click_at(delete, draw!());
        assert_eq!(q, "staabp");
        run.click("Clear", draw!());
        assert!(q.is_empty() && !closed);
        run.click("Done", draw!());
        assert!(closed);
    }

    #[test]
    fn keys_fit_low_windows() {
        let _colors = crate::theme::COLORS.read();
        let mut run = Run::new(vec2(720.0, 480.0));
        let (mut pop, mut q) = (SearchPop::new(), String::new());
        run.frames(&mut |ctx| _ = pop.show(ctx, &mut q, ""));
        let at = |t: &str| run.texts().into_iter().find(|x| x.0 == t).unwrap_or_else(|| panic!("no {t}")).1;
        let footer = at("Close").center().y - dialog::FOOTER / 2.0;
        assert!(footer - at("Done").center().y > 25.0, "the last row is cut off");
    }

    #[test]
    fn ways_to_close() {
        let _colors = crate::theme::COLORS.read();
        for how in 0..3 {
            let (mut pop, mut q, mut closed) = (SearchPop::new(), String::new(), false);
            let mut run = Run::new(vec2(1422.0, 800.0));
            let mut draw = |ctx: &egui::Context| closed |= pop.show(ctx, &mut q, "");
            run.frames(&mut draw);
            match how {
                0 => run.key(egui::Key::Escape, &mut draw),
                1 => run.key(egui::Key::Enter, &mut draw),
                _ => run.click_at(egui::pos2(10.0, 10.0), &mut draw),
            }
            run.frames(&mut draw);
            assert!(closed, "{how}");
        }
        for p in [Pad::Back, Pad::Search, Pad::Menu] {
            assert!(SearchPop::new().pad(p, &mut String::new()));
        }
    }
}
