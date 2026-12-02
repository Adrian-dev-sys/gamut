//! "Edit N games…" from the selection bar: status, tags and platform for all of them at once.
use super::*;
use crate::editor;
use crate::stats_tab::num;

/// Empty fields are left as they are.
#[derive(Default)]
pub(super) struct BulkEdit {
    pub ids: Vec<i64>,
    status: String,
    add: Vec<String>,
    remove: Vec<String>,
    platform: String,
    queries: [String; 3],
    /// Tags the selected games have, for Remove.
    theirs: Vec<(String, usize)>,
}

const LEAVE: &str = "Leave as it is";

impl BulkEdit {
    pub fn new(ids: Vec<i64>, games: &[Game]) -> Self {
        let mut m: std::collections::BTreeMap<String, (String, usize)> = Default::default();
        for g in games.iter().filter(|g| ids.contains(&g.id)) {
            for t in split_list(&g.tags) {
                m.entry(t.to_lowercase()).or_insert_with(|| (t.to_string(), 0)).1 += 1;
            }
        }
        BulkEdit { ids, theirs: m.into_values().collect(), ..Default::default() }
    }

    pub fn changes(&self) -> bool {
        !(self.status.is_empty() && self.add.is_empty() && self.remove.is_empty() && self.platform.is_empty())
    }

    /// Changes one game; true if anything differs.
    pub fn apply(&self, g: &mut Game) -> bool {
        let before = (g.completion.clone(), g.tags.clone(), g.platform.clone());
        if !self.status.is_empty() {
            g.completion = Some(self.status.clone());
        }
        if !(self.add.is_empty() && self.remove.is_empty()) {
            self.tags(g);
        }
        if !self.platform.is_empty() {
            g.platform = Some(self.platform.clone());
        }
        before != (g.completion.clone(), g.tags.clone(), g.platform.clone())
    }

    fn tags(&self, g: &mut Game) {
        let mut tags: Vec<String> = split_list(&g.tags).filter(|t| !self.remove.iter().any(|r| r.eq_ignore_ascii_case(t))).map(String::from).collect();
        for t in &self.add {
            if !tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                tags.push(t.clone());
            }
        }
        g.tags = (!tags.is_empty()).then(|| tags.join(", "));
    }

    /// `statuses`, `tags`, `platforms`: the library's, with counts.
    pub fn ui(&mut self, ui: &mut Ui, statuses: &[(String, usize)], tags: &[(String, usize)], platforms: &[(String, usize)]) {
        ui.add_space(10.0);
        let label_w = 110.0;
        let w = ui.available_width() - label_w - 40.0;
        let row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(label_w, 28.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(label_w);
                    ui.label(RichText::new(label).color(TEXT_DIM()));
                });
                add(ui);
            });
        };
        let [tq, rq, pq] = &mut self.queries;
        row(ui, "Status", &mut |ui| {
            let text = if self.status.is_empty() { LEAVE.to_string() } else { self.status.clone() };
            editor::combo(ui, "bulk_status", &text, w, |ui| {
                ui.selectable_value(&mut self.status, String::new(), LEAVE);
                let extra = statuses.iter().map(|s| s.0.as_str()).filter(|s| !COMPLETION_ORDER.contains(s));
                for s in COMPLETION_ORDER.into_iter().chain(extra) {
                    ui.selectable_value(&mut self.status, s.to_string(), s);
                }
            });
        });
        row(ui, "Add tags", &mut |ui| {
            editor::field_ui(ui, |ui| multi_picker(ui, "bulk_add", LEAVE, &mut self.add, tq, tags, w, true));
        });
        row(ui, "Remove tags", &mut |ui| {
            editor::field_ui(ui, |ui| multi_picker(ui, "bulk_remove", LEAVE, &mut self.remove, rq, &self.theirs, w, false));
        });
        row(ui, "Platform", &mut |ui| {
            if let Some(p) = editor::field_ui(ui, |ui| facet_picker(ui, "bulk_platform", LEAVE, &self.platform, pq, platforms, w)) {
                self.platform = p;
            }
        });
        ui.add_space(4.0);
        ui.label(theme::hint("Type a new tag and press Enter to add it."));
    }
}

impl BulkEdit {
    fn dialog(&mut self, ctx: &egui::Context, statuses: &[(String, usize)], tags: &[(String, usize)], platforms: &[(String, usize)]) -> dialog::Answer {
        let n = self.ids.len();
        let title = format!("Edit {} game{}", num(n as i64), if n == 1 { "" } else { "s" });
        let buttons = [("Apply", Look::Main, ""), ("Cancel", Look::Plain, "")];
        dialog::ask(ctx, "bulk_edit", &title, false, "Only the fields you change are applied.", "", |ui| self.ui(ui, statuses, tags, platforms), &buttons)
    }
}

impl GamutApp {
    pub(super) fn bulk_edit_window(&mut self, ctx: &egui::Context) {
        let Some(d) = self.bulk_edit.as_mut() else { return };
        let n = d.ids.len();
        let (statuses, tags, platforms) = (&self.completions, &self.tags, &self.platforms);
        let a = d.dialog(ctx, statuses, tags, platforms);
        if a.clicked == Some(0) && d.changes() {
            let r = self.lib.atomic(|| {
                let mut changed = 0;
                for &id in &d.ids {
                    let Some(mut g) = self.lib.get(id)? else { continue };
                    if d.apply(&mut g) {
                        self.lib.update_user_fields(&g)?;
                        changed += 1;
                    }
                }
                Ok(changed)
            });
            match r {
                Ok(c) => self.toasts.success(format!("Edited {} of {} games.", num(c), num(n as i64))),
                Err(e) => self.toasts.error(format!("{e:#}")),
            }
            self.reload_all();
            (self.platforms, self.tags, self.mixed) = { let (p, t) = facets(&self.games); (p, t, mixed_platforms(&self.games)) };
            self.completions = completion_facets(&self.games);
        }
        if a.clicked.is_some() || a.closed {
            self.bulk_edit = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_fields_apply() {
        let mut g = Game::new_custom("A game".into(), None);
        (g.id, g.tags, g.platform, g.completion) = (1, Some("Co-op, Short".into()), Some("PC (Windows)".into()), Some("Beaten".into()));
        let mut d = BulkEdit::new(vec![1], std::slice::from_ref(&g));
        assert_eq!(d.theirs, [("Co-op".to_string(), 1), ("Short".to_string(), 1)]);
        assert!(!d.changes());
        assert!(!d.apply(&mut g.clone()), "nothing picked changes nothing");
        let mut odd = Game { tags: Some("a,b".into()), ..g.clone() };
        d.status = "Beaten".into();
        assert!(!d.apply(&mut odd) && odd.tags.as_deref() == Some("a,b"), "tags aren't rewritten unless asked");
        d.status.clear();
        d.add = vec!["short".into(), "Backlog".into()];
        d.remove = vec!["co-op".into()];
        assert!(d.changes());
        let mut e = g.clone();
        assert!(d.apply(&mut e));
        assert_eq!((e.tags.as_deref(), e.platform.as_deref(), e.completion.as_deref()), (Some("Short, Backlog"), Some("PC (Windows)"), Some("Beaten")));
        d = BulkEdit { status: "Playing".into(), platform: "Nintendo Switch".into(), remove: vec!["Co-op".into(), "Short".into()], ..BulkEdit::new(vec![1], &[]) };
        let mut e = g.clone();
        d.apply(&mut e);
        assert_eq!((e.tags, e.platform.as_deref(), e.completion.as_deref()), (None, Some("Nintendo Switch"), Some("Playing")));
    }

    #[test]
    fn typing_a_new_tag_adds_it_and_esc_closes_the_list_first() {
        use crate::dialog::testing::Run;
        let _colors = theme::COLORS.read();
        let tags = vec![("Co-op".to_string(), 4), ("Short".to_string(), 2)];
        let (d, ended) = (std::cell::RefCell::new(BulkEdit::new(vec![1, 2], &[])), std::cell::Cell::new(false));
        let mut run = Run::new(vec2(1200.0, 900.0));
        let mut draw = |ctx: &egui::Context| {
            let a = d.borrow_mut().dialog(ctx, &[], &tags, &[]);
            ended.set(ended.get() || a.clicked.is_some() || a.closed);
        };
        run.frames(&mut draw);
        let field = |run: &Run| run.texts().into_iter().find(|t| t.0 == "Add tags").expect("Add tags row").1.right_center() + vec2(150.0, 0.0);
        let at = field(&run);
        run.click_at(at, &mut draw);
        run.frame(vec![egui::Event::Text("Backlog".into())], &mut draw);
        run.frames(&mut draw);
        assert!(run.texts().iter().any(|t| t.0.contains("Enter adds")));
        run.key(egui::Key::Enter, &mut draw);
        run.frames(&mut draw);
        assert_eq!(d.borrow().add, ["Backlog"]);
        assert!(!ended.get(), "Enter added the tag, not Apply");
        assert!(run.texts().iter().any(|t| t.0 == "Co-op  ·  4"), "the list stays open for more");
        run.key(egui::Key::Escape, &mut draw);
        run.frames(&mut draw);
        assert!(!run.texts().iter().any(|t| t.0 == "Co-op  ·  4") && !ended.get(), "Esc closed only the list");
        run.key(egui::Key::Escape, &mut draw);
        run.frames(&mut draw);
        assert!(ended.get());
    }
}
