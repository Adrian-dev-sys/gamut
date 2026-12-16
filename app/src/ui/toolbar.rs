//! The top bar: tabs, the library's search, Filters panel, sort and view, and the app buttons, in one row.
use super::*;
use crate::glyphs::{self, Btn};
use crate::editor;
use crate::stats_tab::num;
use crate::theme::TEXT;
use egui::containers::menu::{MenuButton, MenuConfig};
use egui::containers::{Popup, PopupCloseBehavior};

const FILTER_LABELS: [(Filter, &str); 7] = [
    (Filter::All, "All games"),
    (Filter::Installed, "Installed"),
    (Filter::Favorites, "Favorites"),
    (Filter::Steam, "Steam"),
    (Filter::Custom, "Custom"),
    (Filter::Deck, "Steam Deck"),
    (Filter::Hidden, "Hidden"),
];
const TABS: [&str; 5] = ["Library", "Collections", "Achievements", "Statistics", "Screenshots"];
/// Label, tooltip. `TOOLS` are in the Tools menu while the others are buttons.
const APP: [(&str, &str); 9] = [
    ("Add game", ""),
    ("Scan folders", "Find games in a folder and add them"),
    ("Versions", "Show the PC, emulated and console versions of a game as one tile"),
    ("Health", "Find games that can't start and likely duplicates"),
    ("Refresh", "Rescan Steam (and its collections) and sync the stores in Settings → Stores"),
    ("What to play?", "A few games that fit how long you want to play (HowLongToBeat times)"),
    ("Random game", "Open a random game from the ones shown (Ctrl+R)"),
    ("Settings", ""),
    ("Big screen", "Full screen, controller-friendly (F11, or the View, PS or - button on a controller)"),
];
const TOOLS: std::ops::RangeInclusive<usize> = 1..=5;
const REFRESH: usize = 4;
const PICK: usize = 5;
const RANDOM: usize = 6;
const PANEL_W: f32 = 490.0;

/// One searchable dropdown in the Filters panel.
pub(super) struct Facet<'a> {
    pub(super) label: &'static str,
    pub(super) all: &'static str,
    pub(super) picked: &'a mut String,
    pub(super) query: &'a mut String,
    pub(super) items: &'a [(String, usize)],
}

/// The library's part of the bar.
struct Controls<'a> {
    search: &'a mut String,
    focus_search: bool,
    collection: Option<String>,
    filter: &'a mut Filter,
    facets: [Facet<'a>; 4],
    open: &'a mut bool,
    sort: &'a mut Sort,
    extra: &'a mut Extra,
    /// Genres, developers, publishers and series with counts, and the years games came out.
    more_items: &'a [Vec<(String, usize)>; 4],
    more_query: &'a mut [String; 4],
    years: &'a [i32],
    list: &'a mut bool,
    card_w: &'a mut f32,
    shown: usize,
    count: String,
    /// Any game played on the Steam Deck (its filter shows only then).
    deck: bool,
}

impl Controls<'_> {
    /// The filters in use, as text.
    fn active(&self) -> Vec<String> {
        let show = FILTER_LABELS.iter().filter(|(f, _)| *f == *self.filter && *f != Filter::All).map(|(_, l)| l.to_string());
        let facets = self.facets.iter().filter(|f| !f.picked.is_empty()).map(|f| format!("{}: {}", f.label, f.picked));
        show.chain(facets).chain(self.extra.more.active()).collect()
    }

    /// Clears the filters, but not the search or the open collection.
    fn clear(&mut self) {
        *self.filter = Filter::All;
        for f in &mut self.facets {
            f.picked.clear();
            f.query.clear();
        }
        self.extra.more = Default::default();
        self.more_query.iter_mut().for_each(String::clear);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Tab(usize),
    App(usize),
    /// A program from Settings → General.
    Tool(usize),
    SaveFilters,
    LeaveCollection,
}

/// What's shown where, depending on the room left after the tabs.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fit {
    /// All the app buttons are in one menu.
    menu: bool,
    /// Cover size and Grid/List are in one too.
    view_menu: bool,
    count: bool,
    search: f32,
    /// The library's controls get a row of their own.
    wrap: bool,
}

/// Widths with the gap after them. `fixed`: the chip, Filters and sort.
struct Widths {
    fixed: f32,
    view: f32,
    view_menu: f32,
    count: f32,
    buttons: f32,
    menu: f32,
}

fn fit(room: f32, w: &Widths) -> Fit {
    let steps = [
        (false, false, true, 300.0),
        (false, false, true, 200.0),
        (false, false, false, 200.0),
        (true, false, true, 200.0),
        (true, false, false, 180.0),
        (true, true, false, 160.0),
    ];
    for (menu, view_menu, count, search) in steps {
        let right = if menu { w.menu } else { w.buttons };
        let view = if view_menu { w.view_menu } else { w.view };
        // The search box's margins and some air around the controls.
        if search + w.fixed + view + if count { w.count } else { 0.0 } + right + 50.0 <= room {
            return Fit { menu, view_menu, count, search, wrap: false };
        }
    }
    Fit { menu: w.buttons > room, view_menu: false, count: true, search: 200.0, wrap: true }
}

fn text_w(ui: &Ui, text: &str) -> f32 {
    ui.painter().layout_no_wrap(text.into(), egui::TextStyle::Button.resolve(ui.style()), TEXT()).size().x
}

fn button_w(ui: &Ui, text: &str) -> f32 {
    text_w(ui, text) + 2.0 * ui.spacing().button_padding.x + ui.spacing().item_spacing.x
}

/// Room for a menu's arrow, as text.
fn with_arrow(text: &str) -> String {
    format!("{text}    ")
}

fn widths(ui: &Ui, c: Option<&Controls>) -> Widths {
    let gap = ui.spacing().item_spacing.x;
    let buttons = (0..APP.len()).filter(|i| !TOOLS.contains(i)).map(|i| button_w(ui, APP[i].0));
    Widths {
        fixed: c.map_or(0.0, |c| c.collection.as_ref().map_or(0.0, |n| chip_w(ui, n) + gap) + filters_w(ui) + sort_w() + ARROW_W + group_w() + 4.0 * gap),
        view: if c.is_some_and(|c| *c.list) { 0.0 } else { ui.spacing().slider_width + gap } + SWITCH.x + gap,
        view_menu: button_w(ui, &with_arrow("View")),
        count: c.map_or(0.0, |c| text_w(ui, &c.count) + 2.0 * gap),
        buttons: buttons.sum::<f32>() + button_w(ui, &with_arrow("Tools")),
        menu: button_w(ui, &with_arrow("Menu")),
    }
}

fn scale() -> f32 {
    theme::body() / 14.0
}

fn chip_w(ui: &Ui, name: &str) -> f32 {
    (text_w(ui, name) + 2.0 * ui.spacing().button_padding.x + 22.0).min(200.0 * scale())
}

fn sort_w() -> f32 {
    170.0 * scale()
}

const ARROW_W: f32 = 28.0;

fn group_w() -> f32 {
    150.0 * scale()
}

fn filters_w(ui: &Ui) -> f32 {
    text_w(ui, "Filters: 5") + 2.0 * ui.spacing().button_padding.x + 22.0
}

/// The whole bar. `controls` only while the library is shown.
fn bar(ui: &mut Ui, tab: Option<usize>, mut controls: Option<Controls>, scanning: bool, any_shown: bool, tools: &[String]) -> Vec<Ask> {
    let mut asks = Vec::new();
    let mut rest = None;
    ui.horizontal(|ui| {
        theme::logo(ui);
        ui.add_space(14.0);
        for (i, label) in TABS.into_iter().enumerate() {
            if ui.selectable_label(tab == Some(i), RichText::new(label).size(15.0)).clicked() {
                asks.push(Ask::Tab(i));
            }
        }
        let w = widths(ui, controls.as_ref());
        let mut f = fit(ui.available_width(), &w);
        if let Some(c) = controls.as_mut() {
            if f.wrap {
                rest = Some(f);
            } else {
                ui.add_space(14.0);
                controls_ui(ui, c, f, &mut asks);
            }
        } else {
            f.menu = w.buttons > ui.available_width();
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let item = |ui: &mut Ui, i: usize, asks: &mut Vec<Ask>| {
                let (label, tip) = APP[i];
                let mut r = ui.add_enabled(!(i == REFRESH && scanning || i == RANDOM && !any_shown), egui::Button::new(label));
                if !tip.is_empty() {
                    r = r.on_hover_text(tip);
                }
                if r.clicked() {
                    asks.push(Ask::App(i));
                    if f.menu || TOOLS.contains(&i) {
                        ui.close();
                    }
                }
            };
            // The user's programs, after Gamut's own.
            let programs = |ui: &mut Ui, asks: &mut Vec<Ask>| {
                if !tools.is_empty() {
                    ui.separator();
                }
                for (i, t) in tools.iter().enumerate() {
                    if ui.button(t).clicked() {
                        asks.push(Ask::Tool(i));
                        ui.close();
                    }
                }
            };
            if f.menu {
                arrow_menu(ui, "Menu", |ui| {
                    (0..APP.len()).for_each(|i| item(ui, i, &mut asks));
                    programs(ui, &mut asks);
                });
                return;
            }
            for i in (0..APP.len()).rev() {
                if i == *TOOLS.end() {
                    arrow_menu(ui, "Tools", |ui| {
                        TOOLS.for_each(|i| item(ui, i, &mut asks));
                        programs(ui, &mut asks);
                    });
                } else if !TOOLS.contains(&i) {
                    item(ui, i, &mut asks);
                }
            }
        });
    });
    if let (Some(f), Some(c)) = (rest, controls.as_mut()) {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| controls_ui(ui, c, f, &mut asks));
    }
    asks
}

/// A button that opens a menu; it stays open while its contents are used.
fn arrow_menu(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    let config = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    let (r, _) = MenuButton::new(with_arrow(label)).config(config).ui(ui, |ui| {
        ui.set_min_width(160.0);
        add(ui);
    });
    arrow(ui, r.rect);
}

/// A dropdown arrow at the right edge of `r`.
pub(super) fn arrow(ui: &Ui, r: Rect) {
    let c = r.right_center() - vec2(14.0, 0.0);
    let points = vec![c + vec2(-4.5, -2.5), c + vec2(4.5, -2.5), c + vec2(0.0, 3.0)];
    ui.painter().add(egui::Shape::convex_polygon(points, TEXT_DIM(), Stroke::NONE));
}

fn lit() -> (Color32, Stroke) {
    (CARD().lerp_to_gamma(ACCENT(), 0.25), Stroke::new(1.0, ACCENT()))
}

/// Draws a button as switched on.
pub(super) fn lit_ui<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let style = ui.style().clone();
    let (fill, stroke) = lit();
    let w = &mut ui.visuals_mut().widgets;
    for (s, fill) in [(&mut w.noninteractive, fill), (&mut w.inactive, fill), (&mut w.hovered, fill.lerp_to_gamma(TEXT_DIM(), 0.15)), (&mut w.active, fill)] {
        (s.bg_fill, s.weak_bg_fill, s.bg_stroke) = (fill, fill, stroke);
    }
    let r = add(ui);
    ui.set_style(style);
    r
}

fn controls_ui(ui: &mut Ui, c: &mut Controls, f: Fit, asks: &mut Vec<Ask>) {
    let edit = egui::TextEdit::singleline(c.search).hint_text("Search  (Ctrl+F)").desired_width(f.search);
    let search = editor::field_ui(ui, |ui| ui.add(edit));
    if std::mem::take(&mut c.focus_search) {
        search.request_focus();
    }
    if let Some(name) = &c.collection {
        let size = vec2(chip_w(ui, name), ui.spacing().interact_size.y);
        let chip = egui::Button::new((name.as_str(), egui::Atom::grow())).truncate().sense(Sense::hover()).right_text("   ");
        let r = lit_ui(ui, |ui| ui.add_sized(size, chip));
        let r = r.on_hover_text(format!("Collection: {name}")).on_hover_cursor(egui::CursorIcon::Default);
        if theme::x_at(ui, x_rect(r.rect), r.id.with("x")).on_hover_text("Back to all games").clicked() {
            asks.push(Ask::LeaveCollection);
        }
    }
    filters(ui, c, asks);
    let sort = SORT_LABELS.iter().find(|(x, _)| x == c.sort).map_or("", |(_, l)| *l);
    let height = std::mem::replace(&mut ui.spacing_mut().combo_height, 400.0);
    editor::combo(ui, "sort", sort, sort_w(), |ui| {
        for (x, l) in SORT_LABELS {
            ui.selectable_value(c.sort, x, l);
        }
    });
    ui.spacing_mut().combo_height = height;
    let (up, tip) = if c.extra.desc { (true, "Reversed: click for the usual order") } else { (false, "Click to reverse the order") };
    let r = editor::field_ui(ui, |ui| ui.add_sized(vec2(ARROW_W, ui.spacing().interact_size.y), egui::Button::new("")));
    sort_arrow(ui, r.rect, up, r.hovered());
    if r.on_hover_text(tip).clicked() {
        c.extra.desc = !c.extra.desc;
    }
    let group = if c.extra.group == groups::Group::None { "No groups".to_string() } else { format!("By {}", groups::label_of_group(c.extra.group).to_lowercase()) };
    editor::combo(ui, "group", &group, group_w(), |ui| {
        for (g, _, l) in groups::GROUPS {
            ui.selectable_value(&mut c.extra.group, g, l);
        }
        if *c.list {
            ui.label(theme::hint("Groups show in the cover grid"));
        }
    });
    // A slider doesn't move to the next row by itself.
    let next_row = |ui: &mut Ui, w: f32| {
        if f.wrap && ui.available_size_before_wrap().x < w {
            ui.end_row();
        }
    };
    let w = widths(ui, Some(c));
    next_row(ui, w.view);
    if f.view_menu {
        arrow_menu(ui, "View", |ui| view(ui, c));
    } else {
        view(ui, c);
    }
    if f.count {
        next_row(ui, w.count);
        if !f.wrap {
            ui.add_space(ui.spacing().item_spacing.x);
        }
        ui.add(egui::Label::new(RichText::new(&c.count).color(TEXT_DIM())).extend());
    }
}

/// The sort direction: an arrow down for the usual order, up when reversed.
fn sort_arrow(ui: &Ui, r: Rect, up: bool, lit: bool) {
    let (c, s) = (r.center(), if up { -1.0 } else { 1.0 });
    let color = if lit || up { TEXT() } else { TEXT_DIM() };
    let stroke = Stroke::new(1.8, color);
    ui.painter().vline(c.x, c.y - 6.0..=c.y + 6.0, stroke);
    ui.painter().add(egui::Shape::line(vec![c + vec2(-4.5, 2.0 * s), c + vec2(0.0, 6.5 * s), c + vec2(4.5, 2.0 * s)], stroke));
}

pub(super) fn x_rect(r: Rect) -> Rect {
    Rect::from_center_size(r.right_center() - vec2(14.0, 0.0), vec2(20.0, 20.0))
}

/// Cover size and Grid/List.
fn view(ui: &mut Ui, c: &mut Controls) {
    if !*c.list {
        ui.add(egui::Slider::new(c.card_w, 110.0..=280.0).show_value(false)).on_hover_text("Cover size");
    }
    switch(ui, c.list);
}

const SWITCH: egui::Vec2 = vec2(72.0, 28.0);

/// Grid and List as one switch with icons.
fn switch(ui: &mut Ui, list: &mut bool) {
    let (rect, whole) = ui.allocate_exact_size(SWITCH, Sense::hover());
    let radius = ui.visuals().widgets.inactive.corner_radius;
    ui.painter().rect(rect, radius, theme::well(), Stroke::new(1.0, theme::edge()), StrokeKind::Inside);
    for (i, name, tip) in [(0, "Grid", "Cover grid"), (1, "List", "List: one row per game, sortable columns")] {
        let half = Rect::from_min_size(rect.min + vec2(i as f32 * SWITCH.x / 2.0, 0.0), vec2(SWITCH.x / 2.0, SWITCH.y));
        let (on, r) = (*list == (i == 1), ui.interact(half, whole.id.with(name), Sense::click()));
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
        let r = r.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
        let p = ui.painter();
        if on {
            let (fill, stroke) = lit();
            p.rect(half, radius, fill, stroke, StrokeKind::Inside);
        }
        if r.has_focus() {
            p.rect_stroke(half, radius, Stroke::new(1.5, TEXT()), StrokeKind::Inside);
        }
        let (color, c) = (if on || r.hovered() { TEXT() } else { TEXT_DIM() }, half.center());
        if i == 0 {
            for (x, y) in [(-6.0, -6.0), (1.0, -6.0), (-6.0, 1.0), (1.0, 1.0)] {
                p.rect_filled(Rect::from_min_size(c + vec2(x, y), vec2(5.0, 5.0)), 1.0, color);
            }
        } else {
            for y in [-5.0, 0.0, 5.0] {
                p.hline(c.x - 7.0..=c.x + 7.0, c.y + y, Stroke::new(1.8, color));
            }
        }
        if r.clicked() {
            *list = i == 1;
        }
    }
}

/// The Filters button, lit and clearable while any are on, and its panel.
fn filters(ui: &mut Ui, c: &mut Controls, asks: &mut Vec<Ask>) {
    let active = c.active();
    let text = if active.is_empty() { "Filters".to_string() } else { format!("Filters: {}", active.len()) };
    let mut own_click = false;
    let button = egui::Button::new((text, egui::Atom::grow())).min_size(vec2(filters_w(ui), 0.0));
    let add = |ui: &mut Ui| ui.add(button);
    let mut r = if active.is_empty() { editor::field_ui(ui, add) } else { lit_ui(ui, add) };
    if active.is_empty() {
        arrow(ui, r.rect);
    } else {
        if !*c.open {
            r = r.on_hover_text(active.join("\n"));
        }
        if theme::x_at(ui, x_rect(r.rect), r.id.with("x")).on_hover_text("Clear filters").clicked() {
            c.clear();
            own_click = true;
        }
    }
    if r.clicked() {
        *c.open = !*c.open;
        own_click = true;
    }
    // Not kept in egui's memory: that holds one open popup, and the dropdowns in the panel need it.
    let (mut open, inner) = (*c.open, Popup::is_any_open(ui.ctx()));
    let panel = Popup::from_response(&r)
        .id(egui::Id::unique("filters_panel"))
        .open_bool(&mut open)
        .close_behavior(PopupCloseBehavior::IgnoreClicks)
        .gap(6.0)
        .frame(egui::Frame::popup(ui.style()).inner_margin(14))
        .show(|ui| panel(ui, c));
    if let Some(p) = panel {
        // With a dropdown open, Esc or a click elsewhere only closes the dropdown.
        open |= inner;
        if p.inner {
            asks.push(Ask::SaveFilters);
            open = false;
        } else if !inner && !own_click && p.response.clicked_elsewhere() {
            open = false;
        }
    }
    *c.open = open;
}

/// The Filters panel; true when "Save as collection" was clicked.
fn panel(ui: &mut Ui, c: &mut Controls) -> bool {
    theme::raised_widgets(ui);
    // Accent on accent is hard to read.
    ui.visuals_mut().selection.stroke.color = TEXT();
    let width = PANEL_W * scale();
    ui.set_width(width);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Filters").font(theme::bold(theme::body() + 2.0)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(games_text(c.shown)).color(TEXT_DIM())));
    });
    ui.horizontal_wrapped(|ui| {
        for (f, label) in FILTER_LABELS {
            if f != Filter::Deck || c.deck || *c.filter == Filter::Deck {
                let r = ui.selectable_value(c.filter, f, label);
                if f == Filter::Deck {
                    r.on_hover_text("Games with play recorded on the Steam Deck");
                }
            }
        }
    });
    ui.add_space(4.0);
    let label_w = 80.0 * scale();
    for f in &mut c.facets {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(label_w, 28.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(label_w);
                ui.label(RichText::new(f.label).color(TEXT_DIM()));
            });
            let w = width - label_w - 60.0;
            if let Some(p) = editor::field_ui(ui, |ui| facet_picker(ui, f.label, f.all, f.picked, f.query, f.items, w)) {
                *f.picked = p;
            }
        });
    }
    more_ui(ui, c, label_w, width);
    ui.add_space(4.0);
    let any = !c.active().is_empty();
    ui.horizontal(|ui| {
        if ui.add_enabled(any, egui::Button::new("Clear filters")).clicked() {
            c.clear();
        }
        let can_save = any && c.collection.is_none() && *c.filter != Filter::Hidden;
        let save = ui.add_enabled(can_save, egui::Button::new("Save as collection"));
        save.on_hover_text("A collection that always shows the games matching these filters").clicked()
    })
    .inner
}

/// A row of the panel: its label, then `add`.
fn row(ui: &mut Ui, label: &str, label_w: f32, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(label_w, 28.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(label_w);
            ui.label(RichText::new(label).color(TEXT_DIM()));
        });
        add(ui);
    });
}

/// Genre, developer, publisher, series (several each), years, playtime and score.
fn more_ui(ui: &mut Ui, c: &mut Controls, label_w: f32, width: f32) {
    use gamut_core::filters::{FIELDS, PLAYTIME, SCORES};
    for (i, (f, label)) in FIELDS.into_iter().enumerate() {
        row(ui, label, label_w, |ui| {
            let all = format!("Any {}", label.to_lowercase());
            editor::field_ui(ui, |ui| multi_picker(ui, label, &all, c.extra.more.list_mut(f), &mut c.more_query[i], &c.more_items[i], width - label_w - 60.0, false));
        });
    }
    row(ui, "Released", label_w, |ui| {
        let more = &mut c.extra.more;
        for (id, value, hint) in [("year_from", &mut more.year_from, "From"), ("year_to", &mut more.year_to, "To")] {
            let text = value.map_or(format!("{hint}: any"), |y| format!("{hint}: {y}"));
            editor::combo(ui, id, &text, 110.0 * scale(), |ui| {
                ui.selectable_value(value, None, "Any");
                for &y in c.years {
                    ui.selectable_value(value, Some(y), y.to_string());
                }
            });
        }
        // From after To would match nothing: the other end follows.
        if let (Some(a), Some(b)) = (more.year_from, more.year_to) {
            if a > b {
                more.year_to = Some(a);
            }
        }
    });
    row(ui, "Playtime", label_w, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, (label, ..)) in PLAYTIME.iter().enumerate() {
                let p = &mut c.extra.more.playtime;
                let on = p.contains(&(i as u8));
                if ui.selectable_label(on, *label).clicked() {
                    if on { p.retain(|&x| x != i as u8) } else { p.push(i as u8) }
                    p.sort();
                }
            }
        });
    });
    row(ui, "Score", label_w, |ui| {
        let s = &mut c.extra.more.min_score;
        ui.selectable_value(s, None, "Any");
        for m in SCORES {
            ui.selectable_value(s, Some(m), format!("{m}+"));
        }
    });
}

/// What the Filters panel's extra lists offer: values of shown games with counts, and years, newest first.
fn more_items(games: &[Game]) -> ([Vec<(String, usize)>; 4], Vec<i32>) {
    use gamut_core::filters::{counts, year, FIELDS};
    let shown = || games.iter().filter(|g| !g.hidden);
    let lists = FIELDS.map(|(f, _)| counts(shown(), f));
    let mut years: Vec<i32> = shown().filter_map(|g| year(g.release_date.as_deref())).collect::<HashSet<_>>().into_iter().collect();
    years.sort_by(|a, b| b.cmp(a));
    (lists, years)
}

fn games_text(n: usize) -> String {
    format!("{} game{}", num(n as i64), if n == 1 { "" } else { "s" })
}

/// "128 of 2,950 games", or just the number when nothing is narrowed down or it isn't out of `all`.
pub(super) fn count_text(shown: usize, all: usize, narrowed: bool) -> String {
    if narrowed && shown < all { format!("{} of {}", num(shown as i64), games_text(all)) } else { games_text(shown) }
}

/// What an empty library view says, and its button for showing more games.
fn empty_text(any_games: bool, collection: bool, search: bool, filters: bool) -> (&'static str, Option<&'static str>) {
    match (search, filters) {
        _ if !any_games => ("No games yet. Use Add game, or Scan folders and Refresh under Tools.", None),
        (true, true) => ("No games match your search and filters.", Some("Clear search and filters")),
        (true, false) => ("No games match your search.", Some("Clear search")),
        (false, true) => ("No games match these filters.", Some("Clear filters")),
        _ if collection => ("This collection is empty.", None),
        _ => ("No games to show.", None),
    }
}

impl GamutApp {
    fn facets(&mut self) -> [&mut String; 4] {
        [&mut self.store, &mut self.platform, &mut self.tag, &mut self.completion]
    }

    pub(super) fn filtered(&self) -> bool {
        self.filter != Filter::All || [&self.store, &self.platform, &self.tag, &self.completion].iter().any(|s| !s.is_empty()) || !self.extra.more.is_empty()
    }

    pub(super) fn top_bar(&mut self, ui: &mut Ui) {
        let library = self.ach_tab.is_none() && self.stats_tab.is_none() && !self.shots_tab && !self.coll_tab;
        let tab = match library {
            true => self.collection.is_some() as usize,
            _ if self.coll_tab => 1,
            _ if self.ach_tab.is_some() => 2,
            _ if self.stats_tab.is_some() => 3,
            _ => 4,
        };
        let cfg = { let c = self.cfg.read().unwrap(); (c.card_width, c.list_view) };
        let (mut card_w, mut list) = cfg;
        let scanning = self.workers.scanning.load(Ordering::Relaxed);
        let shown = self.games_shown();
        let all = self.game_count();
        let narrowed = self.filter != Filter::Hidden && self.collection.is_none();
        let collection = self.collection.and_then(|id| self.collections.iter().find(|c| c.id == id)).map(|c| c.name.clone());
        if !self.filters_open {
            self.more_items = None;
        } else if self.more_items.is_none() {
            self.more_items = Some(more_items(&self.games));
        }
        let empty = Default::default();
        let (items, years) = self.more_items.as_ref().map_or((&empty, &[][..]), |(i, y)| (i, y.as_slice()));
        let controls = library.then_some(Controls {
            search: &mut self.search,
            focus_search: std::mem::take(&mut self.focus_search),
            collection,
            filter: &mut self.filter,
            facets: [
                Facet { label: "Store", all: "All stores", picked: &mut self.store, query: &mut self.store_query, items: &self.stores },
                Facet { label: "Platform", all: "All platforms", picked: &mut self.platform, query: &mut self.platform_query, items: &self.platforms },
                Facet { label: "Tag", all: "All tags", picked: &mut self.tag, query: &mut self.tag_query, items: &self.tags },
                Facet { label: "Status", all: "Any status", picked: &mut self.completion, query: &mut self.completion_query, items: &self.completions },
            ],
            open: &mut self.filters_open,
            sort: &mut self.sort,
            extra: &mut self.extra,
            more_items: items,
            more_query: &mut self.more_query,
            years,
            list: &mut list,
            card_w: &mut card_w,
            shown,
            count: count_text(shown, all, narrowed),
            deck: self.games.iter().any(|g| g.on_deck),
        });
        let tools: Vec<String> = self.cfg.read().unwrap().menu_tools().map(|t| t.label()).collect();
        let asks = bar(ui, Some(tab), controls, scanning, shown > 0, &tools);
        if (card_w, list) != cfg {
            let mut c = self.cfg.write().unwrap();
            (c.card_width, c.list_view) = (card_w, list);
        }
        if list != cfg.1 {
            self.scroll_to = Some(0.0);
        }
        for a in asks {
            match a {
                Ask::Tab(i) => self.open_tab(i, ui.input(|i| i.time)),
                Ask::App(i) => self.app_button(i, ui.ctx()),
                Ask::Tool(i) => self.start_tool(i),
                Ask::SaveFilters => self.save_filters(),
                Ask::LeaveCollection => {
                    self.collection = None;
                    self.scroll_to = Some(0.0);
                }
            }
        }
    }

    pub(super) fn open_tab(&mut self, i: usize, now: f64) {
        if i < 2 {
            self.collection = None;
        }
        // Already open: keep its place.
        if (i == 2 && self.ach_tab.is_some()) || (i == 3 && self.stats_tab.is_some()) {
            return;
        }
        let ach = (i == 2).then(|| crate::ach_tab::Overview::load(&self.lib, &self.games, now));
        let stats = (i == 3).then(|| crate::stats_tab::Stats::load(&self.lib, &self.games, now));
        (self.ach_tab, self.stats_tab, self.shots_tab, self.coll_tab) = (ach, stats, i == 4, i == 1);
    }

    fn start_tool(&mut self, i: usize) {
        let t = self.cfg.read().unwrap().menu_tools().nth(i).cloned();
        if let Some(t) = t {
            self.workers.start_tool(t);
        }
    }

    /// Does what the button at `i` in `APP` is for.
    fn app_button(&mut self, i: usize, ctx: &egui::Context) {
        match i {
            0 => {
                self.editor = Some(Editor::new_custom());
                self.ed_lists = editor_facets(&self.games);
            }
            1 => {
                let c = self.cfg.read().unwrap();
                self.scans = Some(crate::scan_ui::ScanDialog::new(c.scanners.clone(), c.roms.clone()));
            }
            2 => self.open_versions(),
            3 => self.health = Some(crate::health_ui::HealthDialog::new(self.cfg.read().unwrap().health.clone(), &self.games)),
            REFRESH => self.workers.rescan(),
            PICK => self.open_play_pick(),
            RANDOM => self.random_game(ctx),
            7 => {
                let c = self.cfg.read().unwrap().clone();
                if !c.steam_collections_ignored.is_empty() {
                    let (names, ctx, c) = (self.ignored_names.clone(), ctx.clone(), c.clone());
                    std::thread::spawn(move || {
                        let Some(root) = gamut_core::steam::steam_path() else { return };
                        if let Ok(all) = gamut_core::steam_collections::read(&root, &gamut_core::steam::steam_id(&c)) {
                            *names.lock().unwrap() = all.into_iter().map(|s| (s.key, s.name)).collect();
                            ctx.request_repaint();
                        }
                    });
                }
                (self.settings_base, self.settings) = (c.clone(), Some(c));
                self.storage.reset();
            }
            _ => self.toggle_big(ctx),
        }
    }

    /// Clears the search and filters.
    /// Games shown, counting those in folded groups.
    pub(super) fn games_shown(&self) -> usize {
        if self.sections.is_empty() { self.view.len() } else { self.sections.iter().map(|s| s.count).sum() }
    }

    pub(super) fn show_all(&mut self) {
        self.search.clear();
        self.filter = Filter::All;
        self.facets().into_iter().for_each(String::clear);
        self.extra.more = Default::default();
    }

    /// Fills the library's place while no game is shown.
    pub(super) fn no_games(&mut self, ui: &mut Ui) {
        let (text, button) = empty_text(!self.games.is_empty(), self.collection.is_some(), !self.search.trim().is_empty(), self.filtered());
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 40.0).max(0.0));
            ui.label(theme::note(text));
            // In big screen, A does it too (see handle_pad).
            let click = |ui: &mut Ui, b| if self.big.is_some() { glyphs::button(ui, b, Btn::South, None, 0.0) } else { ui.button(b) };
            if button.is_some_and(|b| click(ui, b).clicked()) {
                self.show_all();
            }
        });
    }

    /// Bar for the selected games, shown while there are any.
    pub(super) fn bulk_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.multi.is_empty() {
            return;
        }
        match bulk(ui, self.multi.len()) {
            Some(BulkAsk::Do(op)) => actions.push(Action::Bulk(op)),
            Some(BulkAsk::SelectAll) => self.select_all(),
            Some(BulkAsk::Clear) => self.multi.clear(),
            None => {}
        }
        ui.add_space(12.0);
    }
}

enum BulkAsk {
    Do(Bulk),
    SelectAll,
    Clear,
}

fn bulk(ui: &mut Ui, n: usize) -> Option<BulkAsk> {
    let mut ask = None;
    theme::toolbar(ui, |ui| {
        theme::raised_widgets(ui);
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(6.0);
        ui.label(RichText::new(format!("{n} selected")).font(theme::bold(theme::body())));
        ui.add_space(6.0);
        for (label, op) in [
            ("Favorite", Bulk::Fav(true)),
            ("Unfavorite", Bulk::Fav(false)),
            ("Hide", Bulk::Hide(true)),
            ("Unhide", Bulk::Hide(false)),
            ("Refresh metadata…", Bulk::Refresh),
        ] {
            if ui.button(label).clicked() {
                ask = Some(BulkAsk::Do(op));
            }
        }
        if ui.button(format!("Edit {n} game{}…", if n == 1 { "" } else { "s" })).on_hover_text("Status, tags and platform").clicked() {
            ask = Some(BulkAsk::Do(Bulk::Edit));
        }
        ui.add_space(12.0);
        if ui.button("Select all").on_hover_text("Ctrl+A").clicked() {
            ask = Some(BulkAsk::SelectAll);
        }
        if ui.button("Clear").on_hover_text("Esc").clicked() {
            ask = Some(BulkAsk::Clear);
        }
        ui.label(theme::hint("Ctrl+click to add, Shift+click for a range"));
    });
    ask
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Event;

    /// The library's state, to draw the bar without the app.
    pub(super) struct Lib {
        pub(super) search: String,
        pub(super) focus: bool,
        pub(super) collection: Option<String>,
        pub(super) filter: Filter,
        pub(super) picked: [String; 4],
        pub(super) query: [String; 4],
        pub(super) items: [Vec<(String, usize)>; 4],
        pub(super) open: bool,
        pub(super) sort: Sort,
        pub(super) extra: Extra,
        pub(super) more_items: [Vec<(String, usize)>; 4],
        pub(super) more_query: [String; 4],
        pub(super) years: Vec<i32>,
        pub(super) list: bool,
        pub(super) card_w: f32,
    }

    impl Lib {
        pub(super) fn new() -> Self {
            let items = [&["Steam", "GOG"][..], &["PC (Windows)", "PlayStation 5"], &["RPG", "Racing", "Roguelike"], &["Playing", "Beaten"]];
            Self {
                search: String::new(),
                focus: false,
                collection: None,
                filter: Filter::All,
                picked: Default::default(),
                query: Default::default(),
                items: items.map(|l| l.iter().map(|t| (t.to_string(), 12)).collect()),
                open: false,
                sort: Sort::Completion,
                extra: Extra::default(),
                more_items: [&["RPG", "Racing"][..], &["Studio A"], &[], &["A series"]].map(|l| l.iter().map(|t| (t.to_string(), 3)).collect()),
                more_query: Default::default(),
                years: vec![2024, 2019],
                list: false,
                card_w: 170.0,
            }
        }

        pub(super) fn controls(&mut self) -> Controls<'_> {
            let names = [("Store", "All stores"), ("Platform", "All platforms"), ("Tag", "All tags"), ("Status", "Any status")];
            let mut rows = names.into_iter().zip(&mut self.picked).zip(&mut self.query).zip(&self.items);
            let facets = std::array::from_fn(|_| {
                let ((((label, all), picked), query), items) = rows.next().unwrap();
                Facet { label, all, picked, query, items }
            });
            Controls {
                search: &mut self.search,
                focus_search: std::mem::take(&mut self.focus),
                collection: self.collection.clone(),
                filter: &mut self.filter,
                facets,
                open: &mut self.open,
                sort: &mut self.sort,
                extra: &mut self.extra,
                more_items: &self.more_items,
                more_query: &mut self.more_query,
                years: &self.years,
                list: &mut self.list,
                card_w: &mut self.card_w,
                shown: 128,
                count: count_text(128, 2950, true),
                deck: true,
            }
        }
    }

    struct Run {
        ctx: egui::Context,
        lib: Lib,
        time: f64,
        size: egui::Vec2,
        asks: Vec<Ask>,
        /// Where each text was drawn.
        texts: Vec<(String, Rect)>,
        used: Rect,
    }

    impl Run {
        fn new(w: f32) -> Self {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut run = Self { ctx, lib: Lib::new(), time: 0.0, size: vec2(w, 900.0), asks: Vec::new(), texts: Vec::new(), used: Rect::NOTHING };
            run.frames();
            run
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.05;
            let screen = Rect::from_min_size(pos2(0.0, 0.0), self.size);
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(self.time), events, focused: true, ..Default::default() };
            let (lib, asks, used) = (&mut self.lib, &mut self.asks, &mut self.used);
            let mut out = self.ctx.run_ui(input, |ui| {
                let r = egui::Frame::new().inner_margin(egui::Margin::symmetric(18, 10)).show(ui, |ui| asks.extend(bar(ui, Some(0), Some(lib.controls()), false, true, &["Pad mapper".into()])));
                *used = r.response.rect;
            });
            out.textures_delta.clear();
            self.texts.clear();
            for s in &out.shapes {
                collect(&s.shape, s.clip_rect, &mut self.texts);
            }
        }

        fn frames(&mut self) {
            (0..6).for_each(|_| self.frame(Vec::new()));
        }

        fn find(&self, text: &str) -> Option<Rect> {
            self.texts.iter().rev().find(|(t, _)| t.trim() == text).map(|(_, r)| *r)
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
            self.frames();
        }

        fn click(&mut self, text: &str) {
            let at = self.find(text).unwrap_or_else(|| panic!("{text} isn't shown"));
            self.click_at(at.center());
        }

        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() }]);
            }
            self.frames();
        }
    }

    fn collect(s: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
            egui::Shape::Text(t) if clip.intersects(t.visual_bounding_rect()) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
            _ => {}
        }
    }

    #[test]
    fn folds_step_by_step() {
        let w = Widths { fixed: 300.0, view: 190.0, view_menu: 80.0, count: 150.0, buttons: 500.0, menu: 90.0 };
        let at = |room| fit(room, &w);
        assert_eq!(at(2000.0), Fit { menu: false, view_menu: false, count: true, search: 300.0, wrap: false });
        assert_eq!(at(1250.0), Fit { menu: false, view_menu: false, count: false, search: 200.0, wrap: false });
        assert_eq!(at(1000.0), Fit { menu: true, view_menu: false, count: true, search: 200.0, wrap: false });
        assert_eq!(at(680.0), Fit { menu: true, view_menu: true, count: false, search: 160.0, wrap: false });
        assert!(at(600.0).wrap && !at(600.0).menu);
        assert!(at(400.0).wrap && at(400.0).menu);
    }

    #[test]
    fn fits_at_every_width() {
        let _colors = theme::COLORS.read();
        for (collection, filter) in [(None, Filter::All), (Some("A collection with quite a long name".to_string()), Filter::Installed)] {
            let mut run = Run::new(3440.0);
            (run.lib.collection, run.lib.filter) = (collection, filter);
            for w in (720..=3440).step_by(40) {
                run.size.x = w as f32;
                run.frames();
                assert!(run.used.right() <= run.size.x + 0.5, "{w}: {:?}", run.used);
                // The search box is always there for Ctrl+F.
                assert!(run.find("Search  (Ctrl+F)").is_some(), "{w}");
                for (i, (a, r)) in run.texts.iter().enumerate() {
                    for (b, q) in &run.texts[i + 1..] {
                        assert!(!r.shrink(1.0).intersects(q.shrink(1.0)), "{w}: {a:?} over {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn extra_filters_pick_several_and_group_by_is_next_to_sort() {
        let _colors = theme::COLORS.read();
        let mut run = Run::new(1600.0);
        run.click("Filters");
        // The genre list stays open while picking several.
        run.click("Any genre");
        run.click("RPG  ·  3");
        run.click("Racing  ·  3");
        assert_eq!(run.lib.extra.more.genres, ["RPG", "Racing"]);
        run.key(Key::Escape);
        run.click("50 h+");
        run.click("80+");
        assert_eq!((run.lib.extra.more.playtime.as_slice(), run.lib.extra.more.min_score), (&[4u8][..], Some(80)));
        run.click("From: any");
        run.click("2019");
        assert_eq!(run.lib.extra.more.year_from, Some(2019));
        assert!(run.find("Filters: 4").is_some());
        run.click("Clear filters");
        assert!(run.lib.extra.more.is_empty());
        run.key(Key::Escape);
        run.click("No groups");
        run.click("Platform");
        assert_eq!(run.lib.extra.group, groups::Group::Platform);
        assert!(run.find("By platform").is_some());
    }

    #[test]
    fn dropdowns_work_inside_the_filters_panel() {
        let _colors = theme::COLORS.read();
        let mut run = Run::new(1600.0);
        run.click("Filters");
        assert!(run.lib.open && run.find("Save as collection").is_some());
        // Picking a tag closes the list, not the panel.
        run.click("All tags");
        run.click("Roguelike  ·  12");
        assert_eq!(run.lib.picked[2], "Roguelike");
        assert!(run.lib.open && run.find("Racing  ·  12").is_none());
        run.click("Installed");
        assert!(run.lib.filter == Filter::Installed && run.lib.open);
        assert!(run.find("Filters: 2").is_some());
        // Esc, then a click elsewhere: the list first, then the panel.
        run.click("All stores");
        assert!(run.find("GOG  ·  12").is_some());
        run.key(Key::Escape);
        assert!(run.lib.open && run.find("GOG  ·  12").is_none());
        run.click("All stores");
        assert!(run.find("GOG  ·  12").is_some());
        run.click_at(pos2(40.0, 850.0));
        assert!(run.lib.open && run.find("GOG  ·  12").is_none());
        run.click_at(pos2(40.0, 850.0));
        assert!(!run.lib.open);
        run.click("Filters: 2");
        run.key(Key::Escape);
        assert!(!run.lib.open);
        // The button opens and closes it too.
        run.click("Filters: 2");
        assert!(run.lib.open);
        run.click("Filters: 2");
        assert!(!run.lib.open);
        run.click("Filters: 2");
        run.click("Save as collection");
        assert!(!run.lib.open && run.asks == [Ask::SaveFilters]);
    }

    #[test]
    fn clearing_filters_keeps_the_search_and_collection() {
        let _colors = theme::COLORS.read();
        for open in [false, true] {
            let mut run = Run::new(1600.0);
            (run.lib.search, run.lib.collection) = ("doom".into(), Some("Favorites".into()));
            (run.lib.filter, run.lib.picked[0], run.lib.open) = (Filter::Steam, "GOG".into(), open);
            run.frames();
            let label = run.find("Filters: 2").unwrap();
            run.click_at(pos2(label.right() + 20.0, label.center().y));
            assert!(run.lib.filter == Filter::All && run.lib.picked[0].is_empty());
            assert_eq!((run.lib.search.as_str(), run.lib.open), ("doom", open));
            assert_eq!(run.asks, []);
            let chip = run.texts.iter().filter(|(t, _)| t == "Favorites").map(|(_, r)| *r).min_by(|a, b| a.top().total_cmp(&b.top())).unwrap();
            run.click_at(pos2(chip.right() + 20.0, chip.center().y));
            assert_eq!(run.asks, [Ask::LeaveCollection]);
        }
    }

    #[test]
    fn buttons_and_menus_ask_for_their_action() {
        let _colors = theme::COLORS.read();
        let mut run = Run::new(3440.0);
        run.click("Tools");
        run.click("Health");
        assert!(run.find("Health").is_none());
        run.click("Settings");
        run.click("Statistics");
        assert_eq!(run.asks, [Ask::App(3), Ask::App(7), Ask::Tab(3)]);
        run.click("Tools");
        run.click("Pad mapper");
        assert!(run.find("Pad mapper").is_none(), "the menu closes");
        assert_eq!(run.asks[3..], [Ask::Tool(0)]);
        let mut run = Run::new(900.0);
        run.click("Menu");
        run.click("Scan folders");
        run.click("Menu");
        run.click("Pad mapper");
        assert_eq!(run.asks, [Ask::App(1), Ask::Tool(0)]);
        // Ctrl+F.
        run.lib.focus = true;
        run.frames();
        run.frame(vec![Event::Text("zelda".into())]);
        assert_eq!(run.lib.search, "zelda");
    }

    #[test]
    fn says_why_nothing_is_shown() {
        assert_eq!(empty_text(true, false, false, true).1, Some("Clear filters"));
        assert_eq!(empty_text(true, true, true, false).1, Some("Clear search"));
        assert_eq!(empty_text(true, true, false, false), ("This collection is empty.", None));
        assert_eq!(empty_text(false, false, true, true).1, None);
        assert_eq!(count_text(128, 2950, true), "128 of 2,950 games");
        assert_eq!(count_text(2950, 2950, true), "2,950 games");
        assert_eq!(count_text(1, 2950, false), "1 game");
    }
}
