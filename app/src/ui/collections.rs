//! Collections: Steam-style tiles for groups of games, filled by hand or by filters ("dynamic").
use super::*;
use crate::editor::{self, field_ui, gap, row};
use crate::theme::TEXT;
use egui::Align2;
use gamut_core::model::{Collection, Rule};
use gamut_core::versions::Folds;
use std::collections::HashMap;

/// Tiles are at least this wide, and wider to fill the row.
const TILE: f32 = 240.0;
const MAX_TILE: f32 = 340.0;
const GAP: f32 = 16.0;
const RADIUS: CornerRadius = CornerRadius::same(10);
/// The built-in Favorites tile; not stored in the database.
pub(super) const FAVORITES: i64 = -1;

/// Per collection: games in it and up to 9 random covers.
pub(super) type Stats = HashMap<i64, (usize, Vec<i64>)>;

/// Counts each collection's games and picks its covers; the same `seed` picks the same ones.
fn pick_covers(colls: &[Collection], games: &[Game], folds: &Folds, seed: u64) -> Stats {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let one = |c: &Collection| {
        let mut n = 0;
        let mut covers = Vec::new();
        for g in tiles_in(c, games, folds).into_iter().map(|i| &games[i]) {
            n += 1;
            if g.has_cover {
                let mut h = DefaultHasher::new();
                (seed, c.id, g.id).hash(&mut h);
                covers.push((h.finish(), g.id));
            }
        }
        covers.sort_unstable();
        covers.truncate(9);
        (c.id, (n, covers.into_iter().map(|(_, id)| id).collect()))
    };
    colls.iter().map(one).collect()
}

/// Create or edit dialog. `add`: games that go into a new hand-filled collection.
pub(super) struct CollDialog {
    id: Option<i64>,
    name: String,
    dynamic: bool,
    rule: Rule,
    add: Vec<i64>,
    queries: [String; 4],
    /// Sort while it's open; None = the library's.
    sort: Option<Sort>,
}

impl CollDialog {
    pub(super) fn new(add: Vec<i64>, rule: Option<Rule>) -> Self {
        let mut rule = rule.unwrap_or_default();
        // The old single tag joins the list.
        rule.tags = rule.tag_list().into_iter().map(String::from).collect();
        rule.tag.clear();
        CollDialog { id: None, name: String::new(), dynamic: add.is_empty() && rule != Rule::default(), rule, add, queries: Default::default(), sort: None }
    }
}

/// Whether a game is in a collection (hidden games only match a Hidden rule).
pub(super) fn contains(c: &Collection, g: &Game) -> bool {
    match &c.rule {
        None => c.games.contains(&g.id),
        Some(r) => {
            let tags = r.tag_list();
            let has = |t: &&str| split_list(&g.tags).any(|x| x == *t);
            matches(g, from_key(&FILTERS, &r.filter), &r.store, &r.platform, "", &r.completion)
                && (tags.is_empty() || if r.all_tags { tags.iter().all(has) } else { tags.iter().any(has) })
                && r.more.matches(g, g.playtime_min)
        }
    }
}

/// Whether a dynamic collection is for unplayed games.
pub(super) fn unplayed_only(c: &Collection) -> bool {
    c.rule.as_ref().is_some_and(|r| unplayed(&r.completion))
}

/// The tiles an opened collection shows (indexes into `games`), without hidden games.
fn tiles_in(c: &Collection, games: &[Game], folds: &Folds) -> Vec<usize> {
    let v = (0..games.len()).filter(|&i| !games[i].hidden && contains(c, &games[i])).collect();
    folds.fold(games, v, unplayed_only(c))
}

/// The active collection when it's hand-filled.
pub(super) fn active(colls: &[Collection], id: Option<i64>) -> Option<&Collection> {
    id.and_then(|id| colls.iter().find(|c| c.id == id && c.rule.is_none()))
}

/// Add-to-collection submenu: checkboxes for one game, plain items for a selection (`game` None).
pub(super) fn collect_menu(ui: &mut Ui, colls: &[Collection], game: Option<&Game>, actions: &mut Vec<Action>) {
    ui.menu_button("Add to collection", |ui| {
        let manual: Vec<&Collection> = colls.iter().filter(|c| c.rule.is_none()).collect();
        for c in &manual {
            match game {
                Some(g) => {
                    let mut on = c.games.contains(&g.id);
                    // Steam decides which Steam games are in collections synced from it.
                    let synced = c.steam.is_some() && g.source == Source::Steam;
                    let r = ui.add_enabled(!synced, egui::Checkbox::new(&mut on, &c.name));
                    if r.clicked() {
                        actions.push(Action::Collect(c.id, Some(g.id), on));
                    }
                    r.on_disabled_hover_text("Synced from Steam: change it in Steam");
                }
                None => {
                    let r = ui.button(&c.name);
                    if r.clicked() {
                        actions.push(Action::Collect(c.id, None, true));
                        ui.close();
                    }
                    if c.steam.is_some() {
                        r.on_hover_text("Synced from Steam: Steam games go back to Steam's list on the next scan");
                    }
                }
            }
        }
        if !manual.is_empty() {
            ui.separator();
        }
        if ui.button("New collection…").clicked() {
            actions.push(Action::NewCollection(game.map(|g| g.id)));
            ui.close();
        }
    });
}

/// Chips for the collections a game is in (over the details banner); returns a clicked one.
pub(super) fn game_chips(ui: &mut Ui, at: egui::Pos2, max_w: f32, colls: &[Collection], g: &Game) -> Option<i64> {
    let mut x = at.x;
    let mut clicked = None;
    for c in colls.iter().filter(|c| c.id != FAVORITES && contains(c, g)) {
        let text = ui.painter().layout_no_wrap(c.name.to_uppercase(), theme::bold(11.5), Color32::WHITE);
        let r = Rect::from_min_size(pos2(x, at.y), text.size() + vec2(18.0, 10.0));
        if r.right() > at.x + max_w {
            break;
        }
        let resp = ui.interact(r, ui.scope_id().with(("chip", c.id)), Sense::click()).on_hover_text("Show this collection");
        let bg = if resp.hovered() { Color32::from_black_alpha(220) } else { Color32::from_black_alpha(150) };
        ui.painter().rect_filled(r, CornerRadius::same(4), bg);
        ui.painter().galley(r.min + vec2(9.0, 5.0), text, Color32::WHITE);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            clicked = Some(c.id);
        }
        x = r.right() + 6.0;
    }
    clicked
}

impl GamutApp {
    /// Rereads collections (Favorites first, then by name) and drops cached tile numbers.
    pub(super) fn load_collections(&mut self) {
        let fav = Rule { filter: "favorites".into(), ..Default::default() };
        let mut v = vec![Collection { id: FAVORITES, name: "Favorites".into(), rule: Some(fav), games: Default::default(), steam: None, sort: None }];
        match self.lib.collections() {
            Ok(mut c) => {
                c.sort_by_cached_key(|c| util::nat_key(&c.name.to_lowercase()));
                v.extend(c);
            }
            Err(e) => self.toasts.error(format!("Loading collections failed: {e:#}")),
        }
        self.collections = v;
        // The cursor stays on a tile that still exists.
        self.coll_cursor = self.coll_cursor.map(|c| c.min(self.collections.len().saturating_sub(1)));
        if self.collection.is_some_and(|id| !self.collections.iter().any(|c| c.id == id)) {
            self.collection = None;
        }
        self.coll_stats = None;
        self.view_key = None;
    }

    fn stats(&mut self) {
        if self.coll_stats.is_none() {
            self.coll_stats = Some(pick_covers(&self.collections, &self.games, &self.vers.folds, self.coll_seed));
        }
    }

    /// Opens the new collection dialog with the library's current filters.
    pub(super) fn save_filters(&mut self) {
        let rule = Rule {
            filter: key_of(&FILTERS, self.filter).into(),
            store: self.store.clone(),
            platform: self.platform.clone(),
            tags: if self.tag.is_empty() { Vec::new() } else { vec![self.tag.clone()] },
            completion: self.completion.clone(),
            more: self.extra.more.clone(),
            ..Default::default()
        };
        let mut d = CollDialog::new(Vec::new(), Some(rule));
        d.dynamic = true;
        let first = self.extra.more.active().first().and_then(|a| a.split_once(": ")).map(|a| a.1.to_string());
        d.name = [&self.tag, &self.store, &self.platform, &self.completion].into_iter().find(|s| !s.is_empty()).cloned().or(first).unwrap_or_default();
        self.coll_dialog = Some(d);
    }

    /// A collection with its own sort switches to it while open; leaving restores the library's.
    pub(super) fn apply_coll_sort(&mut self) {
        if self.coll_seen == self.collection {
            return;
        }
        if let Some(s) = self.sort_before.take() {
            self.sort = s;
        }
        let own = self.collection.and_then(|id| self.collections.iter().find(|c| c.id == id)).and_then(|c| c.sort.clone());
        if let Some(k) = own {
            self.sort_before = Some(self.sort);
            self.sort = from_key(&SORTS, &k);
        }
        self.coll_seen = self.collection;
    }

    /// Shows a collection's games in the library, with nothing else filtered out.
    pub(super) fn open_collection(&mut self, id: i64) {
        self.collection = Some(id);
        (self.ach_tab, self.stats_tab, self.shots_tab, self.coll_tab) = (None, None, false, false);
        self.filter = Filter::All;
        self.store.clear();
        (self.platform, self.tag, self.completion) = (String::new(), String::new(), String::new());
        self.extra.more = Default::default();
        self.search.clear();
        (self.selected, self.cursor) = (None, None);
        self.multi.clear();
        self.scroll_to = Some(0.0);
    }

    pub(super) fn collect(&mut self, cid: i64, ids: &[i64], on: bool) -> anyhow::Result<()> {
        self.lib.set_in_collection(cid, ids, on)?;
        self.load_collections();
        if ids.len() > 1 {
            let name = self.collections.iter().find(|c| c.id == cid).map(|c| c.name.clone()).unwrap_or_default();
            let what = if on { "Added" } else { "Removed" };
            self.toasts.success(format!("{what} {} games {} {name}.", ids.len(), if on { "to" } else { "from" }));
        }
        Ok(())
    }

    /// Tiles in order: the "new" tile (not in big screen), then the collections.
    fn tile_ids(&self) -> Vec<Option<i64>> {
        let new = (self.big.is_none()).then_some(None);
        new.into_iter().chain(self.collections.iter().map(|c| Some(c.id))).collect()
    }

    /// Keyboard / controller move between tiles.
    pub(super) fn coll_nav(&mut self, n: Nav) {
        let len = self.tile_ids().len() as isize;
        let cols = self.coll_cols.max(1) as isize;
        let Some(cur) = self.coll_cursor.filter(|_| self.kb_focus) else {
            self.coll_cursor = Some(0);
            return;
        };
        let to = match n {
            Nav::Left => cur as isize - 1,
            Nav::Right => cur as isize + 1,
            Nav::Up => cur as isize - cols,
            Nav::Down => cur as isize + cols,
            Nav::PageUp | Nav::Home => 0,
            Nav::PageDown | Nav::End => len - 1,
        };
        if (0..len).contains(&to) {
            self.coll_cursor = Some(to as usize);
            self.coll_scroll_until = self.ctx_handle.input(|i| i.time) + 0.4;
        }
    }

    /// Enter / A on a tile.
    pub(super) fn coll_confirm(&mut self) {
        let Some(i) = self.coll_cursor.filter(|_| self.kb_focus) else {
            self.coll_cursor = Some(0);
            return;
        };
        match self.tile_ids().get(i) {
            Some(Some(id)) => self.open_collection(*id),
            Some(None) => self.coll_dialog = Some(CollDialog::new(Vec::new(), None)),
            None => {}
        }
    }

    /// The Collections tab.
    pub(super) fn collections_home(&mut self, ui: &mut Ui) {
        if self.coll_seed == 0 {
            (self.coll_seed, self.coll_stats) = (random().max(1), None);
        }
        self.stats();
        let stats = self.coll_stats.take().unwrap_or_default();
        // Keyboard: arrows and Enter (the controller goes through handle_pad).
        if !self.any_dialog() {
            let (moves, enter) = ui.input(|i| {
                let keys = [(Key::ArrowLeft, Nav::Left), (Key::ArrowRight, Nav::Right), (Key::ArrowUp, Nav::Up), (Key::ArrowDown, Nav::Down), (Key::Home, Nav::Home), (Key::End, Nav::End)];
                (keys.iter().filter(|(k, _)| i.key_pressed(*k)).map(|(_, n)| *n).collect::<Vec<_>>(), i.key_pressed(Key::Enter))
            });
            for m in moves {
                self.coll_nav(m);
                self.kb_focus = true;
            }
            if enter {
                self.coll_confirm();
                self.kb_focus = true;
            }
        }
        let ids = self.tile_ids();
        let cursor = self.coll_cursor.filter(|_| self.kb_focus);
        let follow = ui.input(|i| i.time) < self.coll_scroll_until;
        let (cols, click) = tiles(ui, &self.collections, &ids, &stats, cursor, follow, &mut self.thumbs);
        self.coll_cols = cols;
        let (mut open, mut edit) = (None, None);
        match click {
            Some(Click::New) => self.coll_dialog = Some(CollDialog::new(Vec::new(), None)),
            Some(Click::Open(id)) => open = Some(id),
            Some(Click::Edit(id)) => edit = Some(id),
            Some(Click::Delete(id)) => self.confirm_coll_delete = Some(id),
            None => {}
        }
        self.coll_stats = Some(stats);
        if let Some(id) = open {
            self.kb_focus = false;
            self.open_collection(id);
        }
        if let Some(c) = edit.and_then(|id| self.collections.iter().find(|c| c.id == id)) {
            let mut d = CollDialog::new(Vec::new(), c.rule.clone());
            (d.id, d.name, d.dynamic) = (Some(c.id), c.name.clone(), c.rule.is_some());
            d.sort = c.sort.as_deref().map(|k| from_key(&SORTS, k));
            self.coll_dialog = Some(d);
        }
    }

    /// Create / edit dialog for a collection.
    pub(super) fn coll_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.coll_dialog.take() else { return };
        let (mut close, mut open) = (false, true);
        let probe = Collection { id: 0, name: String::new(), rule: Some(d.rule.clone()), games: Default::default(), steam: None, sort: None };
        let matching = tiles_in(&probe, &self.games, &self.vers.folds).len();
        let lists = [&self.stores, &self.platforms, &self.tags, &self.completions];
        let mut save = false;
        coll_popup(ctx, &mut d, matching, lists, &mut save, &mut close, &mut open);
        if save {
            let rule = d.dynamic.then_some(&d.rule);
            let sort = d.sort.map(|s| key_of(&SORTS, s));
            let r = match d.id {
                Some(id) => self.lib.update_collection(id, d.name.trim(), rule).and_then(|_| self.lib.set_collection_sort(id, sort)),
                None => self.lib.create_collection(d.name.trim(), rule).and_then(|id| {
                    self.lib.set_collection_sort(id, sort)?;
                    if !d.dynamic && !d.add.is_empty() {
                        self.lib.set_in_collection(id, &d.add, true)?;
                    }
                    Ok(())
                }),
            };
            // The open collection picks up a new sort right away.
            if d.id.is_some() && d.id == self.collection {
                self.coll_seen = None;
            }
            if let Err(e) = r {
                self.toasts.error(format!("{e:#}"));
            }
            close = true;
        }
        if close {
            self.load_collections();
        }
        if !close && open {
            self.coll_dialog = Some(d);
        }
    }

    pub(super) fn coll_delete_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.confirm_coll_delete else { return };
        let name = self.collections.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
        let synced = self.collections.iter().any(|c| c.id == id && c.steam.is_some());
        let text = format!("Delete \"{name}\"?");
        let note = if synced {
            "Its games stay in the library. It's synced from Steam; it won't be synced again (Settings → Library can bring it back)."
        } else {
            "Its games stay in the library."
        };
        let a = dialog::ask(ctx, "Delete collection", "Delete collection", false, &text, note, |_| {}, &[("Delete", Look::Danger, ""), ("Cancel", Look::Plain, "")]);
        if a.clicked == Some(0) {
            let deleted = self.lib.delete_collection(id).inspect_err(|e| self.toasts.error(format!("{e:#}"))).is_ok();
            // A synced one stays deleted: stop syncing it (only once it's really gone).
            if let Some(key) = self.collections.iter().find(|c| c.id == id).and_then(|c| c.steam.clone()).filter(|_| deleted) {
                let mut cfg = self.cfg.write().unwrap();
                log::info!("Steam collection {key} deleted in Gamut: no longer synced");
                cfg.steam_collections_ignored.push(key);
                if let Err(e) = cfg.save(&self.paths.config) {
                    self.toasts.error(format!("Saving settings failed: {e:#}"));
                }
            }
            self.load_collections();
        }
        if a.clicked.is_some() || a.closed {
            self.confirm_coll_delete = None;
        }
    }
}

/// `lists`: the stores, platforms, tags and statuses to pick from, with how many games have each.
fn coll_popup(ctx: &egui::Context, d: &mut CollDialog, matching: usize, lists: [&Vec<(String, usize)>; 4], save: &mut bool, close: &mut bool, open: &mut bool) {
    let title = if d.id.is_some() { "Edit collection" } else { "New collection" };
    let [stores, platforms, tags, statuses] = lists;
    let count = |n: usize| format!("{n} game{}", if n == 1 { "" } else { "s" });
    dialog::show(ctx, "collection", title, dialog::Size::Cards(660.0), false, open, |ui| {
        let name = dialog::body(ui, "collection", false, true, |ui| {
            let name = theme::card(ui, "Collection", |ui| {
                let mut name = None;
                row(ui, "Name", |ui| {
                    let w = ui.available_width();
                    name = Some(field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut d.name).hint_text("Name").desired_width(w))));
                });
                row(ui, "Sort by", |ui| {
                    let cur = d.sort;
                    let label = |s: Option<Sort>| s.and_then(|s| SORT_LABELS.iter().find(|(x, _)| *x == s)).map_or("Library default", |(_, l)| *l);
                    let list = |ui: &mut Ui| {
                        ui.selectable_value(&mut d.sort, None, "Library default");
                        for (s, l) in SORT_LABELS {
                            ui.selectable_value(&mut d.sort, Some(s), l);
                        }
                    };
                    let shown = label(cur);
                    field_ui(ui, |ui| egui::ComboBox::from_id_salt("coll_sort").width(220.0).height(400.0).selected_text(shown).show_ui(ui, list));
                });
                name.unwrap()
            });
            if ui.memory(|m| m.focused().is_none()) && d.name.is_empty() {
                name.request_focus();
            }
            if d.id.is_none() || d.dynamic {
                gap(ui);
                theme::card(ui, "Games", |ui| {
                    ui.radio_value(&mut d.dynamic, false, "Games I add (right-click a game → Add to collection)");
                    ui.radio_value(&mut d.dynamic, true, "Every game matching these filters (updates by itself)");
                    if d.dynamic {
                        ui.add_space(4.0);
                        coll_rule(ui, d, stores, platforms, tags, statuses);
                        ui.label(theme::note(&format!("{} match{}", count(matching), if matching == 1 { "es" } else { "" })));
                    } else if !d.add.is_empty() {
                        ui.label(theme::note(&format!("{} will be added", count(d.add.len()))));
                    }
                });
            }
            name
        });
        let ok = !d.name.trim().is_empty();
        dialog::footer(ui, if ok { "" } else { "Name it first" }, |ui| {
            let enter = ok && name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            *save = dialog::main_button(ui, ok, if d.id.is_some() { "Save" } else { "Create" }).clicked() || enter;
            if dialog::button(ui, true, "Cancel").clicked() {
                *close = true;
            }
        });
    });
}

/// A dynamic collection's filters.
fn coll_rule(ui: &mut Ui, d: &mut CollDialog, stores: &[(String, usize)], platforms: &[(String, usize)], tags: &[(String, usize)], statuses: &[(String, usize)]) {
    const W: f32 = 220.0;
    row(ui, "Show", |ui| {
        let cur = from_key(&FILTERS, &d.rule.filter);
        let tabs = BIG_TABS.into_iter().chain([(Filter::Deck, "Steam Deck")]);
        let shown = tabs.clone().find(|(f, _)| *f == cur).map_or("All games", |(_, l)| l);
        editor::combo(ui, "coll_filter", shown, W, |ui| {
            for (f, l) in tabs {
                if ui.selectable_label(cur == f, l).clicked() {
                    d.rule.filter = key_of(&FILTERS, f).into();
                }
            }
        });
    });
    let [sq, pq, tq, cq] = &mut d.queries;
    let r = &mut d.rule;
    for (label, id, all, value, q, items) in [
        ("Store", "coll_store", "All stores", &mut r.store, sq, stores),
        ("Platform", "coll_platform", "All platforms", &mut r.platform, pq, platforms),
    ] {
        row(ui, label, |ui| {
            if let Some(v) = field_ui(ui, |ui| facet_picker(ui, id, all, value, q, items, W)) {
                *value = v;
            }
        });
    }
    row(ui, "Tags", |ui| {
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                let mut drop = None;
                for (i, t) in r.tags.iter().enumerate() {
                    if editor::chip(ui, t, ui.make_persistent_id(("coll_chip", i)), true) {
                        drop = Some(i);
                    }
                }
                if let Some(i) = drop {
                    r.tags.remove(i);
                }
                let hint = if r.tags.is_empty() { "Any tag (add one…)" } else { "Add a tag…" };
                if let Some(t) = field_ui(ui, |ui| facet_picker(ui, "coll_tag", hint, "", tq, tags, W)).filter(|t| !t.is_empty()) {
                    if !r.tags.contains(&t) {
                        r.tags.push(t);
                    }
                }
            });
            if r.tags.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut r.all_tags, false, "Any of these tags (OR)");
                    ui.radio_value(&mut r.all_tags, true, "All of these tags (AND)");
                });
            }
        });
    });
    row(ui, "Status", |ui| {
        if let Some(c) = field_ui(ui, |ui| facet_picker(ui, "coll_status", "Any status", &r.completion, cq, statuses, W)) {
            r.completion = c;
        }
    });
    // Set from the library's Filters panel; only shown and cleared here.
    if !r.more.is_empty() {
        row(ui, "Also", |ui| {
            ui.label(RichText::new(r.more.active().join(" · ")).color(TEXT_DIM()));
            if theme::x_button(ui, 22.0).on_hover_text("Remove these filters").clicked() {
                r.more = Default::default();
            }
        });
    }
}

enum Click {
    New,
    Open(i64),
    Edit(i64),
    Delete(i64),
}

/// Draws the Collections tab: `ids` in order, None for the "new" tile. Returns the number of columns and what was clicked.
fn tiles(ui: &mut Ui, colls: &[Collection], ids: &[Option<i64>], stats: &Stats, cursor: Option<usize>, follow: bool, thumbs: &mut ThumbCache) -> (usize, Option<Click>) {
    let mut click = None;
    // Room for the cursor outline on both sides.
    let avail = ui.available_width() - 16.0;
    let cols = (((avail + GAP) / (TILE + GAP)).floor() as usize).max(1);
    // Whole pixels, so the covers' clip (which egui rounds) matches the tile.
    let ppp = ui.ctx().pixels_per_point();
    let size = (((avail - GAP * (cols - 1) as f32) / cols as f32).min(MAX_TILE) * ppp).floor() / ppp;
    theme::toolbar(ui, |ui| {
        ui.label(RichText::new("Your collections").font(theme::bold(theme::body() + 1.0)).color(TEXT()));
        let n = colls.len();
        ui.label(RichText::new(format!("{n} collection{}", if n == 1 { "" } else { "s" })).color(TEXT_DIM()));
    });
    let out = theme::to_top_area(ui, ScrollArea::vertical().auto_shrink([false; 2]), "collections").show(ui, |ui| {
        // Room for the hover lift and cursor outline above the first row.
        ui.add_space(10.0);
        ui.spacing_mut().item_spacing.y = GAP;
        for (row, chunk) in ids.chunks(cols).enumerate() {
            let (line, _) = ui.allocate_exact_size(vec2(avail, size), Sense::hover());
            for (c, id) in chunk.iter().enumerate() {
                let at = line.min + vec2(c as f32 * (size + GAP) + 4.0, 0.0);
                let rect = Rect::from_min_size(egui::emath::GuiRounding::round_to_pixels(at, ppp), egui::Vec2::splat(size));
                let is_cursor = cursor == Some(row * cols + c);
                if is_cursor && follow {
                    ui.scroll_to_rect(rect.expand(12.0), None);
                }
                let Some(id) = *id else {
                    if new_tile(ui, rect, is_cursor).clicked() {
                        click = Some(Click::New);
                    }
                    continue;
                };
                let Some(coll) = colls.iter().find(|c| c.id == id) else { continue };
                let none = (0, Vec::new());
                let (count, covers) = stats.get(&id).unwrap_or(&none);
                // Covers only load on screen.
                let seen = ui.is_rect_visible(rect.expand(8.0));
                let texs: Vec<TextureHandle> = covers.iter().filter(|_| seen).filter_map(|&id| thumbs.get(id, true).cloned()).collect();
                let tint = covers.first().and_then(|&id| thumbs.color(id));
                let resp = tile(ui, rect, coll, *count, &texs, tint, is_cursor);
                let resp = if coll.steam.is_some() { resp.on_hover_text("Synced from Steam") } else { resp };
                if resp.clicked() {
                    click = Some(Click::Open(id));
                }
                if id != FAVORITES {
                    resp.context_menu(|ui| {
                        if ui.button(if coll.rule.is_some() { "Edit…" } else { "Rename…" }).clicked() {
                            click = Some(Click::Edit(id));
                        }
                        if ui.button("Delete…").clicked() {
                            click = Some(Click::Delete(id));
                        }
                    });
                }
            }
        }
        ui.add_space(4.0);
    });
    theme::to_top_after(ui, &out, "collections");
    (cols, click)
}

/// White outline for the keyboard / controller cursor; its inner line hides the edge of `corners`.
fn cursor_ring(p: &egui::Painter, rect: Rect) {
    p.rect_stroke(rect, RADIUS, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
    p.rect_stroke(rect, RADIUS, Stroke::new(3.0, Color32::WHITE), StrokeKind::Outside);
}

/// Outlined "+" tile that creates a collection.
fn new_tile(ui: &mut Ui, rect: Rect, is_cursor: bool) -> egui::Response {
    let resp = ui.interact(rect, ui.scope_id().with("new_coll"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    let hot = resp.hovered() || resp.has_focus() || is_cursor;
    let line = if hot { Stroke::new(1.5, ACCENT()) } else { Stroke::new(1.0, theme::edge()) };
    p.add(theme::card_shadow().as_shape(rect, RADIUS));
    p.rect(rect, RADIUS, if hot { CARD() } else { theme::PANEL() }, line, StrokeKind::Inside);
    let c = rect.center() - vec2(0.0, 18.0);
    let s = Stroke::new(2.5, TEXT());
    p.line_segment([c - vec2(11.0, 0.0), c + vec2(11.0, 0.0)], s);
    p.line_segment([c - vec2(0.0, 11.0), c + vec2(0.0, 11.0)], s);
    p.text(rect.center() + vec2(0.0, 22.0), Align2::CENTER_CENTER, "New collection", theme::bold(theme::body() + 1.0), TEXT());
    if is_cursor {
        cursor_ring(p, rect);
    }
    resp
}

/// A collection tile: tilted covers under a dark wash, the name and game count on top.
fn tile(ui: &mut Ui, rect: Rect, c: &Collection, count: usize, covers: &[TextureHandle], tint: Option<Color32>, is_cursor: bool) -> egui::Response {
    let resp = ui.interact(rect, ui.scope_id().with(("coll", c.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {}", c.name, games(count))));
    if !ui.is_rect_visible(rect.expand(8.0)) {
        return resp;
    }
    let hot = ui.ctx().animate_bool_with_time_and_easing(resp.id.with("hot"), resp.hovered() || resp.has_focus() || is_cursor, 0.18, egui::emath::easing::cubic_out);
    let rect = rect.translate(vec2(0.0, -3.0 * hot));
    let p = ui.painter().clone();
    p.add(theme::card_shadow().as_shape(rect, RADIUS));
    p.rect_filled(rect, RADIUS, CARD());
    if !covers.is_empty() {
        // 3x3 covers on a grid turned by the tilt angle, clipped to the tile.
        let mut clip = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        clip.set_clip_rect(cover_clip(rect, ui.ctx().pixels_per_point()).intersect(ui.clip_rect()));
        let angle = -0.5;
        let rot = egui::emath::Rot2::from_angle(angle);
        let (w, h) = (rect.width() * 0.40, rect.width() * 0.60);
        for i in 0..9 {
            let (col, row) = ((i % 3) as f32 - 1.0, (i / 3) as f32 - 1.0);
            // Odd columns shift half a cover, like a staggered shelf.
            let off = vec2(col * (w + 6.0), row * (h + 6.0) + col * h * 0.5);
            let center = rect.center() + rot * off;
            egui::Image::from_texture(&covers[i % covers.len()]).rotate(angle, vec2(0.5, 0.5)).paint_at(&clip, Rect::from_center_size(center, vec2(w, h)));
        }
        let wash = tint.map_or(Color32::from_black_alpha(150), |t| Color32::from_rgba_unmultiplied(t.r() / 3, t.g() / 3, t.b() / 3, 150));
        p.rect_filled(rect, RADIUS, wash);
        paint_vgradient(&p, Rect::from_min_max(pos2(rect.left(), rect.center().y - 20.0), rect.max), Color32::TRANSPARENT, Color32::from_black_alpha(170));
    }
    // The covers are square: the page's color goes over their corners.
    if !covers.is_empty() {
        corners(&p, rect);
    }
    if is_cursor {
        cursor_ring(&p, rect);
    } else {
        let line = theme::edge().lerp_to_gamma(ACCENT(), hot);
        p.rect_stroke(rect, RADIUS, Stroke::new(1.0 + 0.5 * hot, line), StrokeKind::Inside);
    }
    let mut job = egui::text::LayoutJob::simple(c.name.to_uppercase(), theme::bold(theme::body() + 3.0), Color32::WHITE, rect.width() - 24.0);
    job.halign = Align::Center;
    job.wrap.max_rows = 4;
    let name = p.layout_job(job);
    let count_g = p.layout_no_wrap(games(count), theme::bold(theme::body() - 0.5), TEXT());
    let total = name.size().y + 4.0 + count_g.size().y;
    let top = rect.center().y - total / 2.0;
    // Centered galley: x is the middle of each line.
    p.galley(pos2(rect.center().x, top), name.clone(), Color32::WHITE);
    p.galley(pos2(rect.center().x - count_g.size().x / 2.0, top + name.size().y + 4.0), count_g, TEXT());
    if c.rule.is_some() && c.id != FAVORITES {
        paint_bolt(&p, rect.right_bottom() + vec2(-15.0, -15.0));
    }
    resp
}

/// Where covers may be drawn: a pixel inside the tile (the outline hides the gap). egui rounds clips to
/// whole pixels, so a cover could show past the tile's edge.
fn cover_clip(rect: Rect, ppp: f32) -> Rect {
    rect.shrink(1.0 / ppp)
}

fn games(n: usize) -> String {
    format!("{n} game{}", if n == 1 { "" } else { "s" })
}

/// Covers what's outside the rounded corners of `rect`, and half a pixel more: the outline hides that edge.
fn corners(p: &egui::Painter, rect: Rect) {
    const STEPS: usize = 8;
    let r = RADIUS.nw as f32;
    let mut m = egui::Mesh::default();
    for (corner, dx, dy) in [(rect.left_top(), 1.0, 1.0), (rect.right_top(), -1.0, 1.0), (rect.left_bottom(), 1.0, -1.0), (rect.right_bottom(), -1.0, -1.0)] {
        let first = m.vertices.len() as u32;
        m.colored_vertex(corner, theme::BG());
        m.colored_vertex(corner + vec2(0.0, dy * r), theme::BG());
        for i in 0..=STEPS {
            let a = std::f32::consts::FRAC_PI_2 * i as f32 / STEPS as f32;
            m.colored_vertex(corner + vec2(dx * (r - (r - 0.5) * a.cos()), dy * (r - (r - 0.5) * a.sin())), theme::BG());
        }
        m.colored_vertex(corner + vec2(dx * r, 0.0), theme::BG());
        for i in 0..STEPS as u32 + 2 {
            m.add_triangle(first, first + 1 + i, first + 2 + i);
        }
    }
    p.add(m);
}

/// Small lightning bolt badge marking a dynamic (filter-based) collection.
fn paint_bolt(p: &egui::Painter, c: egui::Pos2) {
    p.rect_filled(Rect::from_center_size(c, vec2(18.0, 18.0)), CornerRadius::same(3), Color32::from_black_alpha(150));
    // Two triangles: the bolt isn't convex.
    for t in [[vec2(2.0, -7.0), vec2(-4.5, 1.5), vec2(1.0, 0.5)], [vec2(-2.0, 7.0), vec2(4.5, -1.5), vec2(-1.0, -0.5)]] {
        p.add(egui::Shape::convex_polygon(t.iter().map(|v| c + *v).collect(), Color32::WHITE, Stroke::NONE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_keep_and_use_the_extra_filters() {
        let more = gamut_core::filters::More { genres: vec!["RPG".into()], year_from: Some(2015), ..Default::default() };
        let rule = Rule { filter: "all".into(), more, ..Default::default() };
        let coll = Collection { id: 1, name: String::new(), rule: Some(rule), games: Default::default(), steam: None, sort: None };
        let mut g = Game::new_custom("A game".into(), None);
        (g.genres, g.release_date) = (Some("RPG".into()), Some("2019".into()));
        assert!(contains(&coll, &g));
        g.release_date = Some("2010".into());
        assert!(!contains(&coll, &g));
    }

    #[test]
    fn covers_stay_inside_their_tile() {
        for ppp in [1.0f32, 1.25, 1.35, 1.5, 2.0] {
            for i in 0..200 {
                // Anywhere, as when a tile lifts.
                let at = i as f32 * 0.137;
                let rect = Rect::from_min_size(pos2(at, at * 1.7), egui::Vec2::splat(247.3));
                let clip = cover_clip(rect, ppp);
                // Like egui_glow's `set_clip_rect`.
                let px = |v: f32| (v * ppp).round();
                assert!(px(clip.left()) >= rect.left() * ppp && px(clip.top()) >= rect.top() * ppp, "{rect:?} at {ppp}");
                assert!(px(clip.right()) <= rect.right() * ppp && px(clip.bottom()) <= rect.bottom() * ppp, "{rect:?} at {ppp}");
            }
        }
    }

    #[test]
    fn versions_count_once() {
        use gamut_core::versions::Group;
        let mut games: Vec<Game> = (1..=4).map(|id| Game { id, has_cover: true, ..Game::new_custom(format!("Game {id}"), Some("D:\\g.exe".into())) }).collect();
        games[1].platform = Some("Nintendo Switch 2".into());
        let groups = [(1, Group { main: Some(1), games: vec![1, 2, 3] })].into();
        let coll = |rule| Collection { id: 1, name: String::new(), rule, games: [2, 3, 4].into(), steam: None, sort: None };
        let hand = coll(None);
        let switch = coll(Some(Rule { platform: "Nintendo Switch 2".into(), ..Default::default() }));
        let to_play = coll(Some(Rule { completion: "Not Played".into(), ..Default::default() }));
        let shown = |c: &Collection, games: &[Game]| tiles_in(c, games, &Folds::new(&groups, games)).into_iter().map(|i| games[i].id).collect::<Vec<_>>();
        assert_eq!((shown(&hand, &games), shown(&switch, &games), shown(&to_play, &games)), (vec![3, 4], vec![2], vec![1, 4]));
        assert_eq!(pick_covers(&[hand], &games, &Folds::new(&groups, &games), 1)[&1].0, 2, "the tile says what opens");
        games[2].playtime_min = 10;
        assert_eq!(shown(&to_play, &games), [4], "another version was played");
        games[2].hidden = true;
        assert_eq!(shown(&to_play, &games), [1, 4]);
    }

    #[test]
    fn covers_are_picked_at_random() {
        let games: Vec<Game> = (0..40)
            .map(|i| Game { id: i, has_cover: i % 2 == 0, hidden: i == 0, ..Game::new_custom(format!("Game {i}"), None) })
            .collect();
        let coll = |id, games: std::ops::Range<i64>| Collection { id, name: String::new(), rule: None, games: games.collect(), steam: None, sort: None };
        let colls = [coll(1, 0..30), coll(2, 0..30), coll(3, 0..5)];
        let folds = Folds::default();
        let a = pick_covers(&colls, &games, &folds, 7);
        assert_eq!((a[&1].0, a[&1].1.len()), (29, 9));
        let mut few = a[&3].1.clone();
        few.sort();
        assert_eq!((a[&3].0, few), (4, vec![2, 4]));
        assert!(a[&1].1.iter().all(|id| *id > 0 && *id < 30 && id % 2 == 0));
        // The same until the seed changes, whatever happens to the games.
        let mut played = games.clone();
        played[20].last_played = 5;
        assert_eq!(a, pick_covers(&colls, &played, &folds, 7));
        assert_ne!(a[&1], pick_covers(&colls, &games, &folds, 8)[&1]);
        assert_ne!(a[&1].1, a[&2].1);
    }

    #[test]
    fn tiles_fit_and_match_the_columns() {
        let _colors = theme::COLORS.read();
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("gamut-coll-ui-{}", std::process::id()));
        let mut thumbs = ThumbCache::new(&ctx, gamut_core::Paths::at(dir.clone()).unwrap(), 0);
        let long = "A really long collection name that goes on and on, and then on for much longer than anyone would ever need it to be";
        let colls: Vec<Collection> = (0..9)
            .map(|id| Collection { id, name: [long, "RPG"][id as usize % 2].into(), rule: None, games: Default::default(), steam: None, sort: None })
            .collect();
        let ids: Vec<Option<i64>> = [None].into_iter().chain((0..9).map(Some)).collect();
        for (w, expect) in [(280.0, 1), (540.0, 2), (800.0, 3), (1400.0, 5), (3440.0, 13)] {
            let mut shapes = Vec::new();
            let (mut cols, mut hand) = (0, false);
            for i in 0..3 {
                let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 4000.0));
                // Over the first collection, after the new tile.
                let events = vec![egui::Event::PointerMoved(if expect > 1 { pos2(400.0, 160.0) } else { pos2(100.0, 450.0) })];
                let input = egui::RawInput { screen_rect: Some(screen), time: Some((w + i as f32) as f64), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| cols = tiles(ui, &colls, &ids, &Stats::new(), Some(3), true, &mut thumbs).0);
                out.textures_delta.clear();
                hand = out.platform_output.cursor_icon == egui::CursorIcon::PointingHand;
                shapes = out.shapes;
            }
            assert!(hand, "at {w}");
            assert_eq!(cols, expect, "at {w}");
            let mut squares: Vec<Rect> = Vec::new();
            for c in &shapes {
                let r = match &c.shape {
                    egui::Shape::Text(t) if !t.galley.text().trim().is_empty() => t.visual_bounding_rect(),
                    egui::Shape::Rect(r) if r.blur_width == 0.0 => r.rect,
                    _ => continue,
                };
                assert!(r.left() >= 0.0 && r.right() <= w, "at {w}: {:?}", c.shape);
                if matches!(&c.shape, egui::Shape::Rect(_)) && r.width() >= TILE - 1.0 && (r.width() - r.height()).abs() < 0.1 {
                    squares.push(r);
                }
            }
            let size = squares[0].width();
            assert!(squares.iter().all(|r| [r.left(), r.right()].iter().all(|x| (x - x.round()).abs() < 0.01)), "whole pixels at {w}");
            // The lifted tile (the cursor's) isn't in line with the others.
            let top = squares.iter().map(|r| r.top()).fold(f32::MAX, f32::min);
            let first_row = squares.iter().filter(|r| r.top() < top + size / 2.0).map(|r| r.left() as i32).collect::<std::collections::HashSet<_>>();
            assert_eq!(first_row.len(), cols.min(ids.len()), "at {w}: arrows move by what's drawn");
            assert!(size <= MAX_TILE);
            let names = shapes.iter().filter_map(|c| if let egui::Shape::Text(t) = &c.shape { Some(t) } else { None });
            assert!(names.filter(|t| t.galley.text().starts_with("A REALLY")).all(|t| t.visual_bounding_rect().height() < size), "at {w}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tag_rules_and_or() {
        let mut g = Game::new_custom("X".into(), None);
        g.tags = Some("2D, Platformer".into());
        let rule = |all, tags: &[&str]| Collection {
            id: 1,
            name: String::new(),
            rule: Some(Rule { tags: tags.iter().map(|t| t.to_string()).collect(), all_tags: all, ..Default::default() }),
            games: Default::default(),
            steam: None,
            sort: None,
        };
        assert!(contains(&rule(false, &["3D", "2D"]), &g));
        assert!(!contains(&rule(true, &["3D", "2D"]), &g));
        assert!(contains(&rule(true, &["Platformer", "2D"]), &g));
        // The first version's single tag still counts.
        let old = Collection { rule: Some(Rule { tag: "3D".into(), ..Default::default() }), ..rule(false, &[]) };
        assert!(!contains(&old, &g));
    }
}

#[cfg(test)]
pub(super) fn samples() -> dialog::testing::Samples {
    let sample = |mut d: CollDialog| {
        let lists: Vec<(String, usize)> = (0..20).map(|i| (format!("Value {i}"), i)).collect();
        Box::new(move |ctx: &egui::Context| coll_popup(ctx, &mut d, 12, [&lists; 4], &mut false, &mut false, &mut true)) as Box<dyn FnMut(&egui::Context)>
    };
    let tags = (0..9).map(|i| format!("A tag, number {i}")).collect();
    let rule = Rule { tags, store: "Steam".into(), ..Default::default() };
    let mut edit = CollDialog::new(Vec::new(), None);
    (edit.id, edit.name) = (Some(1), dialog::testing::LONG.into());
    [("new collection", CollDialog::new(Vec::new(), None)), ("with games", CollDialog::new(vec![1, 2], None)), ("dynamic", CollDialog::new(Vec::new(), Some(rule))), ("edit collection", edit)]
        .map(|(name, d)| (name, "collection".to_string(), sample(d)))
        .into()
}

#[cfg(test)]
mod popup_tests {
    use super::*;
    use dialog::testing::Run;

    #[test]
    fn name_comes_first_and_enter_creates() {
        let _colors = theme::COLORS.read();
        let (mut d, lists) = (CollDialog::new(vec![1], None), Vec::new());
        let (mut saves, mut closes, mut open) = (0, 0, true);
        let mut run = Run::new(vec2(1280.0, 720.0));
        let mut draw = |ctx: &egui::Context| {
            let (mut save, mut close) = (false, false);
            coll_popup(ctx, &mut d, 0, [&lists; 4], &mut save, &mut close, &mut open);
            (saves, closes) = (saves + save as i32, closes + close as i32);
        };
        run.frames(&mut draw);
        assert!(run.texts().iter().any(|t| t.0 == "Name it first") && run.texts().iter().any(|t| t.0 == "1 game will be added"));
        // Nothing to save without a name; Enter leaves the field, and it gets the focus back.
        run.click("Create", &mut draw);
        run.frames(&mut draw);
        run.frame(vec![egui::Event::Text("Mine".into())], &mut draw);
        run.frames(&mut draw);
        assert!(!run.texts().iter().any(|t| t.0 == "Name it first"));
        run.key(Key::Enter, &mut draw);
        run.click("Create", &mut draw);
        run.click("Cancel", &mut draw);
        run.key(Key::Escape, &mut draw);
        assert_eq!((saves, closes, open, d.name.as_str()), (2, 1, false, "Mine"));
    }
}
