//! Big screen: the bar, the button hints, and the Filters and sort popup a controller can use.
use super::toolbar::{count_text, lit_ui, x_rect, Facet};
use super::*;
use crate::gamepad::Pad;
use crate::glyphs::{self, Btn};
use crate::stats_tab::{fit, num};
use crate::theme::TEXT;
use egui::Align2;

/// Tabs after `BIG_TABS`.
const PAGES: [&str; 4] = ["Collections", "Achievements", "Statistics", "Screenshots"];
const COLLECTIONS: usize = BIG_TABS.len();
pub(super) const TABS: usize = BIG_TABS.len() + PAGES.len();

/// The sort, after the four filters.
const SORT: usize = 4;
const ROW_H: f32 = 40.0;
/// Rows LT/RT move by.
const PAGE: usize = 8;

struct Bar {
    tab: usize,
    collection: Option<String>,
    /// Search, filters and sort, only while games are listed.
    library: bool,
    search: String,
    active: Vec<String>,
    sort: &'static str,
    count: String,
    any_shown: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Tab(usize),
    Search,
    ClearSearch,
    /// Opens the popup at a section.
    Filters(usize),
    ClearFilters,
    Random,
    Exit,
}

fn bar(ui: &mut Ui, b: &Bar) -> Vec<Ask> {
    let mut asks = Vec::new();
    theme::raised_widgets(ui);
    ui.visuals_mut().selection.stroke.color = TEXT();
    let button = |ui: &mut Ui, t: &str| ui.button(RichText::new(t).size(15.0)).clicked();
    ui.horizontal(|ui| {
        theme::logo(ui);
        ui.add_space(12.0);
        let labels = || BIG_TABS.iter().map(|(_, l)| *l).chain(PAGES);
        let width = |size: f32| {
            let text = |l: &str| ui.painter().layout_no_wrap(l.into(), FontId::proportional(size), TEXT()).size().x;
            let gap = 2.0 * ui.spacing().button_padding.x + ui.spacing().item_spacing.x;
            labels().map(|l| text(l) + gap).sum::<f32>() + text("Exit big screen") + gap
        };
        let size = [17.0, 16.0, 15.0, 14.0, 13.0].into_iter().find(|s| width(*s) <= ui.available_width()).unwrap_or(12.0);
        for (i, label) in labels().enumerate() {
            if ui.selectable_label(b.tab == i, RichText::new(label).size(size)).clicked() {
                asks.push(Ask::Tab(i));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button(RichText::new("Exit big screen").size(size.min(15.0))).clicked() {
                asks.push(Ask::Exit);
            }
        });
    });
    if !b.library {
        return asks;
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let short = |ui: &Ui, t: &str, w: f32| fit(ui, t, FontId::proportional(15.0), TEXT(), w);
        let long = (ui.available_width() * 0.14).min(260.0);
        if let Some(c) = &b.collection {
            let name = short(ui, &format!("›  {c}"), long);
            ui.label(name);
            ui.add_space(8.0);
        }
        if b.search.is_empty() {
            if glyphs::button(ui, RichText::new("Search").size(15.0), Btn::North, None, 0.0).clicked() {
                asks.push(Ask::Search);
            }
        } else {
            let text = short(ui, &format!("Search: {}", b.search), long);
            if clearable(ui, text, Btn::North, "Clear search", Ask::ClearSearch, &mut asks) {
                asks.push(Ask::Search);
            }
        }
        if b.active.is_empty() {
            if glyphs::button(ui, RichText::new("Filters").size(15.0), Btn::Stick, None, 0.0).clicked() {
                asks.push(Ask::Filters(0));
            }
        } else {
            let text = short(ui, &format!("Filters: {}", b.active.len()), 240.0);
            if clearable(ui, text, Btn::Stick, "Clear filters", Ask::ClearFilters, &mut asks) {
                asks.push(Ask::Filters(0));
            }
        }
        if button(ui, &format!("Sort: {}", b.sort)) {
            asks.push(Ask::Filters(SORT));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(b.any_shown, egui::Button::new(RichText::new("Random game").size(15.0))).clicked() {
                asks.push(Ask::Random);
            }
            ui.add_space(6.0);
            ui.label(RichText::new(&b.count).color(TEXT_DIM()).size(15.0));
            // What the filters are, if there's room.
            let w = ui.available_width() - 24.0;
            if !b.active.is_empty() && w > 120.0 {
                let text = fit(ui, &b.active.join("  ·  "), FontId::proportional(14.0), TEXT_DIM(), w);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(6.0);
                    ui.label(text)
                });
            }
        });
    });
    asks
}

/// A lit button with an ✕ that asks for `clear`; true when the rest of it is clicked.
fn clearable(ui: &mut Ui, text: std::sync::Arc<egui::Galley>, btn: Btn, tip: &str, clear: Ask, asks: &mut Vec<Ask>) -> bool {
    let width = text.size().x + 2.0 * ui.spacing().button_padding.x + 24.0;
    let r = lit_ui(ui, |ui| glyphs::button(ui, text, btn, Some(egui::Atom::grow()), width));
    if theme::x_at(ui, x_rect(r.rect), r.id.with("x")).on_hover_text(tip).clicked() {
        asks.push(clear);
        return false;
    }
    r.clicked()
}

/// Footer: what the controller buttons do.
pub(super) fn hints(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let keys = [
            (Btn::South, "Open / Play"),
            (Btn::East, "Back"),
            (Btn::West, "Favorite"),
            (Btn::North, "Search"),
            (Btn::Stick, "Filters"),
            (Btn::Menu, "Menu"),
            (Btn::Shoulders, "Tab"),
            (Btn::Triggers, "Page"),
            (Btn::View, "Exit big screen"),
        ];
        glyphs::hints(ui, &keys);
        let keyboard = fit(ui, "Keyboard: arrows, Enter, Esc, F11", FontId::proportional(13.0), TEXT_DIM(), f32::INFINITY);
        if keyboard.size().x < ui.available_width() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(keyboard));
        }
    });
}

/// What the popup changes.
pub(super) struct Choices<'a> {
    pub(super) facets: [Facet<'a>; 4],
    pub(super) sort: &'a mut Sort,
    /// The desktop Filters panel's genre, year… filters: shown as on, and cleared here.
    pub(super) more: &'a mut gamut_core::filters::More,
}

impl Choices<'_> {
    /// Options in a section: "any" and then each value, or the sort orders.
    fn len(&self, section: usize) -> usize {
        self.facets.get(section).map_or(SORT_LABELS.len(), |f| f.items.len() + 1)
    }

    fn picked(&self, section: usize) -> Option<usize> {
        match self.facets.get(section) {
            Some(f) if f.picked.is_empty() => Some(0),
            Some(f) => f.items.iter().position(|(v, _)| v == f.picked).map(|i| i + 1),
            None => SORT_LABELS.iter().position(|(s, _)| s == self.sort),
        }
    }

    /// Picks an option; a filter that's already on goes off.
    fn pick(&mut self, section: usize, row: usize) {
        match self.facets.get_mut(section) {
            Some(f) => {
                let v = row.checked_sub(1).and_then(|i| f.items.get(i)).map(|(v, _)| v.clone()).unwrap_or_default();
                *f.picked = if *f.picked == v { String::new() } else { v };
                f.query.clear();
            }
            None => {
                if let Some((s, _)) = SORT_LABELS.get(row) {
                    *self.sort = *s;
                }
            }
        }
    }

    /// An option's text and, for filters, how many games it has.
    fn row(&self, section: usize, row: usize) -> (&str, Option<usize>) {
        match (self.facets.get(section), row.checked_sub(1)) {
            (Some(f), None) => (f.all, None),
            (Some(f), Some(i)) => f.items.get(i).map_or(("", None), |(v, n)| (v.as_str(), Some(*n))),
            (None, _) => (SORT_LABELS.get(row).map_or("", |(_, l)| *l), None),
        }
    }

    /// A section's name and what's picked in it.
    fn section(&self, i: usize) -> (&str, &str) {
        match self.facets.get(i) {
            Some(f) => (f.label, if f.picked.is_empty() { "Any" } else { f.picked.as_str() }),
            None => ("Sort by", self.row(i, self.picked(i).unwrap_or(0)).0),
        }
    }

    fn filtered(&self) -> bool {
        self.facets.iter().any(|f| !f.picked.is_empty()) || !self.more.is_empty()
    }

    fn clear(&mut self) {
        for f in &mut self.facets {
            f.picked.clear();
            f.query.clear();
        }
        *self.more = Default::default();
    }
}

/// The Filters and sort popup's cursor.
pub(super) struct FilterPop {
    section: usize,
    row: usize,
    /// The cursor just moved: bring it into view.
    follow: bool,
    /// Where the list was scrolled to last frame, and its height.
    seen: (f32, f32),
}

impl FilterPop {
    pub(super) fn new(section: usize, c: &Choices) -> Self {
        let mut pop = FilterPop { section, row: 0, follow: true, seen: (0.0, 0.0) };
        pop.go(section, c);
        pop
    }

    fn go(&mut self, section: usize, c: &Choices) {
        self.section = section % (SORT + 1);
        (self.row, self.follow, self.seen) = (c.picked(self.section).unwrap_or(0), true, (0.0, self.seen.1));
    }

    /// Controller input; true when the popup should close.
    pub(super) fn pad(&mut self, p: Pad, c: &mut Choices) -> bool {
        let last = c.len(self.section).saturating_sub(1);
        self.row = self.row.min(last);
        let to = match p {
            Pad::Nav(Nav::Left) | Pad::PrevTab => {
                self.go(self.section + SORT, c);
                return false;
            }
            Pad::Nav(Nav::Right) | Pad::NextTab => {
                self.go(self.section + 1, c);
                return false;
            }
            Pad::Nav(Nav::Up) => self.row.checked_sub(1).unwrap_or(last),
            Pad::Nav(Nav::Down) => if self.row == last { 0 } else { self.row + 1 },
            Pad::Nav(Nav::PageUp) => self.row.saturating_sub(PAGE),
            Pad::Nav(Nav::PageDown) => (self.row + PAGE).min(last),
            Pad::Nav(Nav::Home) => 0,
            Pad::Nav(Nav::End) => last,
            Pad::Confirm => {
                c.pick(self.section, self.row);
                return false;
            }
            Pad::Favorite => {
                c.clear();
                return false;
            }
            Pad::Back | Pad::Filters | Pad::Menu => return true,
            _ => return false,
        };
        (self.row, self.follow) = (to, true);
        false
    }

    /// Draws the popup; true when it should close (✕, Done, Esc or a click outside).
    pub(super) fn show(&mut self, ctx: &egui::Context, c: &mut Choices, count: &str) -> bool {
        let keys = [
            (Key::ArrowLeft, Pad::Nav(Nav::Left)),
            (Key::ArrowRight, Pad::Nav(Nav::Right)),
            (Key::ArrowUp, Pad::Nav(Nav::Up)),
            (Key::ArrowDown, Pad::Nav(Nav::Down)),
            (Key::PageUp, Pad::Nav(Nav::PageUp)),
            (Key::PageDown, Pad::Nav(Nav::PageDown)),
            (Key::Home, Pad::Nav(Nav::Home)),
            (Key::End, Pad::Nav(Nav::End)),
            (Key::Enter, Pad::Confirm),
        ];
        // Taken, so egui doesn't also move its focus or press a button.
        let pressed: Vec<Pad> = ctx.input_mut(|i| keys.iter().filter(|(k, _)| i.consume_key(egui::Modifiers::NONE, *k)).map(|(_, p)| *p).collect());
        for p in pressed {
            self.pad(p, c);
        }
        self.row = self.row.min(c.len(self.section).saturating_sub(1));
        let (mut open, mut done) = (true, false);
        // Always as tall, so it doesn't jump around between sections.
        let size = dialog::Size::Full(vec2(900.0, 650.0));
        dialog::show(ctx, "filter_pop", "Filters and sort", size, false, &mut open, |ui| {
            dialog::header_note(ui, count);
            dialog::bar(ui, |ui| self.sections(ui, c));
            let margin = egui::Margin { left: dialog::PAD as i8, right: dialog::PAD as i8, top: 12, bottom: 14 };
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                let height = ui.available_height() - dialog::FOOTER;
                self.list(ui, c, height);
            });
            let keys = [(Btn::South, "Pick"), (Btn::East, "Close"), (Btn::West, "Clear"), (Btn::Shoulders, "Section"), (Btn::Triggers, "Page")];
            dialog::footer_keys(ui, &keys, |ui| {
                if dialog::button(ui, c.filtered(), "Clear filters").clicked() {
                    c.clear();
                }
                done = dialog::main_button(ui, true, "Done").clicked();
            });
        });
        done || !open
    }

    /// One box per section with what's picked in it.
    fn sections(&mut self, ui: &mut Ui, c: &Choices) {
        let gap = 8.0;
        let size = vec2((ui.available_width() - gap * SORT as f32) / (SORT + 1) as f32, 52.0);
        let mut to = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for i in 0..=SORT {
                let (rect, r) = ui.allocate_exact_size(size, Sense::CLICK);
                let (name, value) = c.section(i);
                let on = i == self.section;
                let set = i == SORT || value != "Any";
                let fill = if on { CARD().lerp_to_gamma(ACCENT(), 0.25) } else { CARD_HI() };
                let edge = if on || r.hovered() { ACCENT() } else { theme::edge() };
                ui.painter().rect(rect, 8.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
                let w = size.x - 20.0;
                let name = fit(ui, name, FontId::proportional(13.0), TEXT_DIM(), w);
                let value = fit(ui, value, FontId::proportional(16.0), if set { TEXT() } else { TEXT_DIM() }, w);
                ui.painter().galley(rect.min + vec2(10.0, 6.0), name, TEXT());
                ui.painter().galley(rect.min + vec2(10.0, 24.0), value, TEXT());
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    to = Some(i);
                }
            }
        });
        if let Some(i) = to {
            self.go(i, c);
        }
    }

    fn list(&mut self, ui: &mut Ui, c: &mut Choices, height: f32) {
        let mut click = None;
        let picked = c.picked(self.section);
        let frame = egui::Frame::new().fill(theme::well()).stroke(Stroke::new(1.0, theme::edge())).corner_radius(8).inner_margin(4);
        frame.show(ui, |ui| {
            let height = height - 10.0;
            ui.set_height(height);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical().id_salt(("filter_pop", self.section)).auto_shrink([false, false]).max_height(height);
            if std::mem::take(&mut self.follow) {
                // With a row to spare, as the scroll area fades its ends.
                let top = (self.row as f32 - 1.0).max(0.0) * ROW_H;
                let bottom = (self.row + 2) as f32 * ROW_H;
                let y = if self.seen.1 == 0.0 || top < self.seen.0 { top } else { self.seen.0.max(bottom - self.seen.1) };
                area = area.vertical_scroll_offset(y);
            }
            let out = area.show_rows(ui, ROW_H, c.len(self.section), |ui, rows| {
                for i in rows {
                    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, ROW_H), Sense::CLICK);
                    let (text, n) = c.row(self.section, i);
                    let (on, at) = (picked == Some(i), self.row == i);
                    let (rect, p) = (rect.shrink2(vec2(2.0, 1.0)), ui.painter());
                    if on || at || r.hovered() {
                        let fill = if on { CARD().lerp_to_gamma(ACCENT(), 0.35) } else { CARD_HI() };
                        let stroke = if at { Stroke::new(2.0, Color32::WHITE) } else { Stroke::NONE };
                        p.rect(rect, 6.0, fill, stroke, StrokeKind::Inside);
                    }
                    let n = n.map(|n| num(n as i64)).unwrap_or_default();
                    let n = p.text(rect.right_center() - vec2(14.0, 0.0), Align2::RIGHT_CENTER, n, FontId::proportional(14.0), if on { TEXT() } else { TEXT_DIM() });
                    let text = fit(ui, text, FontId::proportional(17.0), TEXT(), n.left() - rect.left() - 26.0);
                    let y = rect.center().y - text.size().y / 2.0;
                    ui.painter().galley(pos2(rect.left() + 12.0, y), text, TEXT());
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        click = Some(i);
                    }
                }
            });
            self.seen = (out.state.clamped_offset().y, out.inner_rect.height());
        });
        if let Some(i) = click {
            self.row = i;
            c.pick(self.section, i);
        }
    }
}

impl GamutApp {
    pub(super) fn choices(&mut self) -> Choices<'_> {
        Choices {
            facets: [
                Facet { label: "Store", all: "All stores", picked: &mut self.store, query: &mut self.store_query, items: &self.stores },
                Facet { label: "Platform", all: "All platforms", picked: &mut self.platform, query: &mut self.platform_query, items: &self.platforms },
                Facet { label: "Tag", all: "All tags", picked: &mut self.tag, query: &mut self.tag_query, items: &self.tags },
                Facet { label: "Status", all: "Any status", picked: &mut self.completion, query: &mut self.completion_query, items: &self.completions },
            ],
            sort: &mut self.sort,
            more: &mut self.extra.more,
        }
    }

    pub(super) fn big_tab(&self) -> usize {
        if self.ach_tab.is_some() {
            COLLECTIONS + 1
        } else if self.stats_tab.is_some() {
            COLLECTIONS + 2
        } else if self.shots_tab {
            COLLECTIONS + 3
        } else if self.coll_tab || self.collection.is_some() {
            COLLECTIONS
        } else {
            BIG_TABS.iter().position(|(f, _)| *f == self.filter).unwrap_or(0)
        }
    }

    pub(super) fn open_big_tab(&mut self, i: usize, now: f64) {
        self.collection = None;
        match BIG_TABS.get(i) {
            Some((f, _)) => {
                self.filter = *f;
                self.open_tab(0, now);
            }
            None => self.open_tab(i - COLLECTIONS + 1, now),
        }
    }

    pub(super) fn open_filters(&mut self, section: usize) {
        let pop = FilterPop::new(section, &self.choices());
        self.filter_pop = Some(pop);
    }

    /// "128 of 2,950 games" for the listed games.
    pub(super) fn shown_count(&self) -> String {
        let all = self.game_count();
        count_text(self.games_shown(), all, self.filter != Filter::Hidden && self.collection.is_none())
    }

    pub(super) fn big_bar(&mut self, ui: &mut Ui) {
        let library = self.ach_tab.is_none() && self.stats_tab.is_none() && !self.shots_tab && !self.coll_tab;
        let picked = [("Store", &self.store), ("Platform", &self.platform), ("Tag", &self.tag), ("Status", &self.completion)];
        let b = Bar {
            tab: self.big_tab(),
            collection: self.collection.and_then(|id| self.collections.iter().find(|c| c.id == id)).map(|c| c.name.clone()),
            library,
            search: self.search.clone(),
            // Genre, year etc. set on the desktop count too, so the ✕ shows.
            active: picked.iter().filter(|(_, v)| !v.is_empty()).map(|(l, v)| format!("{l}: {v}")).chain(self.extra.more.active()).collect(),
            sort: SORT_LABELS.iter().find(|(s, _)| *s == self.sort).map_or("", |(_, l)| *l),
            count: self.shown_count(),
            any_shown: !self.view.is_empty(),
        };
        let ctx = ui.ctx().clone();
        for a in bar(ui, &b) {
            match a {
                Ask::Tab(i) => self.open_big_tab(i, ctx.input(|i| i.time)),
                Ask::Search => self.search_pop = Some(crate::search_pop::SearchPop::new()),
                Ask::ClearSearch => self.search.clear(),
                Ask::Filters(i) => self.open_filters(i),
                Ask::ClearFilters => self.choices().clear(),
                Ask::Random => self.random_game(&ctx),
                Ask::Exit => self.toggle_big(&ctx),
            }
        }
    }

    pub(super) fn filter_window(&mut self, ctx: &egui::Context) {
        let Some(mut pop) = self.filter_pop.take() else { return };
        let count = self.shown_count();
        if !pop.show(ctx, &mut self.choices(), &count) {
            self.filter_pop = Some(pop);
        }
    }
}

#[cfg(test)]
struct Lib {
    picked: [String; 4],
    query: [String; 4],
    items: [Vec<(String, usize)>; 4],
    sort: Sort,
    more: gamut_core::filters::More,
}

#[cfg(test)]
impl Lib {
    fn new() -> Self {
        let list = |n: usize, name: &str| (0..n).map(|i| (format!("{name} {i}"), i + 1)).collect();
        Lib { picked: Default::default(), query: Default::default(), items: [list(2, "Store"), list(30, "A platform with a long name"), list(300, "Tag"), Vec::new()], sort: Sort::Name, more: Default::default() }
    }

    fn choices(&mut self) -> Choices<'_> {
        let names = [("Store", "All stores"), ("Platform", "All platforms"), ("Tag", "All tags"), ("Status", "Any status")];
        let mut rows = names.into_iter().zip(&mut self.picked).zip(&mut self.query).zip(&self.items);
        let facets = std::array::from_fn(|_| {
            let ((((label, all), picked), query), items) = rows.next().unwrap();
            Facet { label, all, picked, query, items }
        });
        Choices { facets, sort: &mut self.sort, more: &mut self.more }
    }
}

#[cfg(test)]
pub(super) fn samples() -> dialog::testing::Samples {
    let pop = |section| {
        let mut lib = Lib::new();
        lib.picked[1] = "A platform with a long name 4".into();
        let mut pop = FilterPop::new(section, &lib.choices());
        Box::new(move |ctx: &egui::Context| _ = pop.show(ctx, &mut lib.choices(), "1,128 of 12,950 games")) as Box<dyn FnMut(&egui::Context)>
    };
    [("big filters", 1), ("big status", 3), ("big sort", SORT)].map(|(n, s)| (n, "filter_pop".into(), pop(s))).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glyphs::Look;

    #[test]
    fn controller_picks_filters_and_sort() {
        let (up, down, left, right) = (Pad::Nav(Nav::Up), Pad::Nav(Nav::Down), Pad::Nav(Nav::Left), Pad::Nav(Nav::Right));
        let mut lib = Lib::new();
        let mut pop = FilterPop::new(0, &lib.choices());
        let press = |pop: &mut FilterPop, lib: &mut Lib, keys: &[Pad]| keys.iter().any(|p| pop.pad(*p, &mut lib.choices()));
        press(&mut pop, &mut lib, &[down, down, Pad::Confirm]);
        assert_eq!(lib.picked[0], "Store 1");
        // Around both ends.
        press(&mut pop, &mut lib, &[down]);
        assert_eq!(pop.row, 0);
        press(&mut pop, &mut lib, &[up]);
        assert_eq!(pop.row, 2);
        // Picking it again turns it off.
        press(&mut pop, &mut lib, &[Pad::Confirm]);
        assert_eq!(lib.picked[0], "");
        press(&mut pop, &mut lib, &[Pad::Confirm, right, right, Pad::Nav(Nav::PageDown), Pad::Confirm]);
        assert_eq!((pop.section, lib.picked[2].as_str()), (2, "Tag 7"));
        // Back on a section, the cursor is on what's picked; no values leaves just "any".
        press(&mut pop, &mut lib, &[Pad::NextTab, down, down, Pad::Confirm]);
        assert_eq!((pop.section, pop.row, lib.picked[3].as_str()), (3, 0, ""));
        press(&mut pop, &mut lib, &[Pad::PrevTab]);
        assert_eq!(pop.row, 8);
        // Sort is left of the first section, and clearing the filters leaves it alone.
        press(&mut pop, &mut lib, &[left, left, left, down, Pad::Confirm, Pad::Favorite]);
        assert!(pop.section == SORT && lib.sort == Sort::LastPlayed);
        assert!(lib.picked.iter().all(|p| p.is_empty()));
        for close in [Pad::Back, Pad::Filters, Pad::Menu] {
            assert!(press(&mut pop, &mut lib, &[close]));
        }
    }

    fn texts(s: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, clip, out)),
            egui::Shape::Text(t) if clip.intersects(t.visual_bounding_rect()) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
            _ => {}
        }
    }

    /// Draws some frames and returns the texts of the last one.
    fn draw(size: egui::Vec2, mut add: impl FnMut(&mut Ui)) -> Vec<(String, Rect)> {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut found = Vec::new();
        for i in 0..8 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)), time: Some(i as f64 * 0.1), focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, &mut add);
            out.textures_delta.clear();
            found.clear();
            out.shapes.iter().for_each(|s| texts(&s.shape, s.clip_rect, &mut found));
        }
        found
    }

    // 1080p and 1440p at 100%, ultrawide, and 1080p at 125%, all with big screen's larger UI.
    const SIZES: [egui::Vec2; 4] = [vec2(1422.0, 800.0), vec2(1896.0, 1066.0), vec2(2548.0, 1066.0), vec2(1137.0, 640.0)];

    #[test]
    fn bar_and_hints_fit() {
        let _colors = theme::COLORS.read();
        let all = ["Store: PlayStation Store", "Platform: Nintendo Switch 2 (or another long one)", "Tag: Story rich", "Status: Plan to Play"];
        for size in SIZES {
            for long in [false, true] {
                let b = Bar {
                    tab: 3,
                    collection: long.then(|| "A collection with quite a long name that goes on".into()),
                    library: true,
                    search: if long { "something long to search for, longer than the button".into() } else { String::new() },
                    active: if long { all.map(String::from).to_vec() } else { Vec::new() },
                    sort: "Completion status",
                    count: "1,128 of 12,950 games".into(),
                    any_shown: true,
                };
                let look = if long { Look::Xbox } else { Look::PlayStation };
                let found = draw(size, |ui| {
                    glyphs::set_look(ui.ctx(), look);
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(18, 10)).show(ui, |ui| {
                        bar(ui, &b);
                        hints(ui);
                    });
                });
                assert!(found.iter().filter(|(t, _)| t == "Exit big screen").count() == 2 && found.iter().filter(|(t, _)| t == "Search" || t == "Filters").count() >= 2);
                assert!(found.iter().any(|(t, _)| t == "Screenshots") && found.iter().any(|(t, _)| t.starts_with("Sort: ")));
                for (i, (a, r)) in found.iter().enumerate() {
                    assert!(r.right() <= size.x - 10.0, "{size:?}: {a:?} {r:?}");
                    for (b, q) in &found[i + 1..] {
                        assert!(!r.shrink(1.0).intersects(q.shrink(1.0)), "{size:?}: {a:?} over {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn popup_fits_and_follows_the_cursor() {
        let _colors = theme::COLORS.read();
        for size in SIZES {
            let mut lib = Lib::new();
            lib.picked[2] = "Tag 250".into();
            let mut pop = FilterPop::new(2, &lib.choices());
            let mut frame = 0;
            let mut seen = Vec::new();
            let found = draw(size, |ui| {
                // Opens on the picked tag, then up past the top of the list.
                if frame == 3 {
                    (0..9).for_each(|_| assert!(!pop.pad(Pad::Nav(Nav::Up), &mut lib.choices())));
                }
                frame += 1;
                assert!(!pop.show(ui.ctx(), &mut lib.choices(), "12 of 2,950 games"));
                let above = pop.row as f32 * ROW_H - pop.seen.0;
                seen.push((above, pop.seen.1 - above));
            });
            for (above, below) in [seen[2], *seen.last().unwrap()] {
                assert!(above >= ROW_H - 1.0 && below >= 2.0 * ROW_H - 1.0, "{size:?}: {above} {below}");
            }
            // Down past the end of the list.
            let (top, height) = pop.seen;
            let rows = ((top + height) / ROW_H) as usize - pop.row;
            (0..rows).for_each(|_| _ = pop.pad(Pad::Nav(Nav::Down), &mut lib.choices()));
            draw(size, |ui| _ = pop.show(ui.ctx(), &mut lib.choices(), ""));
            let below = pop.seen.0 + pop.seen.1 - pop.row as f32 * ROW_H;
            assert!(below >= 2.0 * ROW_H - 1.0 && pop.seen.0 > top, "{size:?}: {below}");
            let at = |t: &str| found.iter().find(|(x, _)| x == t).unwrap_or_else(|| panic!("{size:?}: no {t}")).1;
            let screen = Rect::from_min_size(pos2(0.0, 0.0), size).shrink(8.0);
            for t in ["Filters and sort", "Sort by", "Tag 242", "Clear filters", "Done", "Close"] {
                assert!(screen.contains_rect(at(t)), "{size:?}: {t} {:?}", at(t));
            }
            assert!(at("Tag 242").top() > at("Sort by").bottom() && at("Tag 242").bottom() < at("Done").top());
        }
    }
}
