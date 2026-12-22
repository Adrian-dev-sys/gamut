//! Versions of a game on one tile: labels and badges, the group editor and the suggestions (Tools → Versions).
use super::*;
use crate::theme::TEXT;
use dialog::Size;
use egui::text::LayoutJob;
use gamut_core::versions::{self, Doubt, Folds, Groups, Kind, Suggestion};

/// How versions are told apart: short on tiles ("PC", "Switch 2"), long elsewhere ("PC recomp").
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Name {
    pub(super) short: String,
    pub(super) long: String,
}

/// Saved groups and how they're shown.
#[derive(Default)]
pub(super) struct Versions {
    pub(super) groups: Groups,
    pub(super) folds: Folds,
    names: HashMap<i64, Name>,
}

impl Versions {
    /// Call it when the groups or the games changed.
    pub(super) fn update(&mut self, games: &[Game]) {
        self.folds = Folds::new(&self.groups, games);
        self.names.clear();
        let grouped: HashMap<i64, &Game> = games.iter().filter(|g| self.folds.get(g.id).is_some()).map(|g| (g.id, g)).collect();
        for g in grouped.values() {
            let Some(f) = self.folds.get(g.id).filter(|f| f.games[0] == g.id) else { continue };
            let gs: Vec<&Game> = f.games.iter().filter_map(|id| grouped.get(id).copied()).collect();
            self.names.extend(gs.iter().map(|g| g.id).zip(names(&gs)));
        }
    }

    pub(super) fn name(&self, id: i64) -> Option<&Name> {
        self.names.get(&id)
    }

    /// The visible versions of a grouped game, main one first.
    pub(super) fn all(&self, id: i64) -> Vec<(i64, &Name)> {
        self.folds.get(id).map(|f| f.games.iter().filter_map(|x| Some((*x, self.name(*x)?))).collect()).unwrap_or_default()
    }

    /// Whether picking this version as main would change what Play starts: it isn't already, and something starts it
    /// (or none of them).
    pub(super) fn can_be_main(&self, id: i64, games: &[Game]) -> bool {
        let can = |id: i64| games.iter().any(|g| g.id == id && can_play(g));
        self.folds.get(id).is_some_and(|f| f.games[0] != id && (can(id) || !can(f.games[0])))
    }

    /// Short names for a tile, the version it shows first.
    pub(super) fn badges(&self, id: i64) -> Vec<&str> {
        let mut all = self.all(id);
        all.sort_by_key(|(x, _)| *x != id);
        all.into_iter().map(|(_, n)| n.short.as_str()).collect()
    }
}

/// A name for each version of one game, all different.
pub(super) fn names(gs: &[&Game]) -> Vec<Name> {
    let on = |g: &Game| gamut_core::roms::emulator(g).unwrap_or_else(|| gamut_core::health::store(g).to_string());
    let mut out: Vec<Name> = gs
        .iter()
        .map(|g| match versions::kind(g) {
            Kind::Recomp => Name { short: "PC".into(), long: if versions::called_port(g) { "PC port" } else { "PC recomp" }.into() },
            // Emulated games marked as PC games.
            Kind::Emulated if short_platform(g) == "PC" => Name { short: on(g), long: on(g) },
            _ => Name { short: short_platform(g), long: short_platform(g) },
        })
        .collect();
    let repeated = |out: &[Name], f: fn(&Name) -> &String| -> Vec<bool> { out.iter().map(|n| out.iter().filter(|x| f(x) == f(n)).count() > 1).collect() };
    for (i, same) in repeated(&out, |n| &n.long).into_iter().enumerate() {
        let on = on(gs[i]);
        if same && !on.is_empty() && out[i].long != on {
            out[i].long += &format!(" · {on}");
        }
    }
    let long: Vec<String> = out.iter().map(|n| n.long.clone()).collect();
    for (i, n) in out.iter_mut().enumerate() {
        let before = long[..i].iter().filter(|x| **x == long[i]).count();
        if before > 0 {
            n.long += &format!(" ({})", before + 1);
        }
    }
    for (i, same) in repeated(&out, |n| &n.short).into_iter().enumerate() {
        if same {
            out[i].short = out[i].long.clone();
        }
    }
    out
}

/// "Star Courier Recomp · 2025 · 2 h played"
fn info(g: &Game) -> String {
    let mut t = g.name.clone();
    let on = gamut_core::roms::emulator(g).unwrap_or_else(|| gamut_core::health::store(g).to_string());
    if !on.is_empty() {
        t += &format!(" · {on}");
    }
    if let Some(y) = versions::year(g) {
        t += &format!(" · {y}");
    }
    if g.playtime_min > 0 {
        t += &format!(" · {} played", util::playtime(g.playtime_min));
    }
    if g.hidden {
        t += " · hidden";
    }
    t
}

/// Badges laid out to fit a width: the first one stands out, and the ones that don't fit become "+2".
pub(super) struct Badges {
    list: Vec<Arc<egui::Galley>>,
    #[cfg(test)]
    width: f32,
}

const BADGE_GAP: f32 = 4.0;

impl Badges {
    pub(super) fn new(p: &egui::Painter, names: &[&str], max: f32) -> Badges {
        let lay = |text: &str, i: usize, room: f32| {
            let color = if i == 0 && names.len() > 1 { Color32::WHITE } else { TEXT_DIM() };
            let mut job = LayoutJob::simple_singleline(text.into(), FontId::proportional(11.5), color);
            job.wrap = egui::text::TextWrapping::truncate_at_width((room - 10.0).max(8.0));
            p.layout_job(job)
        };
        let mut shown = names.len();
        loop {
            let more = names.len() - shown;
            let plus = (more > 0).then(|| lay(&format!("+{more}"), 1, f32::MAX));
            let taken = plus.as_ref().map_or(0.0, |g| g.size().x + 10.0 + BADGE_GAP);
            // The last one left is cut to fit.
            let room = if shown <= 1 { max - taken } else { f32::MAX };
            let mut list: Vec<_> = names.iter().take(shown).enumerate().map(|(i, n)| lay(n, i, room)).collect();
            list.extend(plus);
            let width = list.iter().map(|g| g.size().x + 10.0 + BADGE_GAP).sum::<f32>() - BADGE_GAP;
            if width <= max || shown <= 1 {
                return Badges {
                    list,
                    #[cfg(test)]
                    width: width.max(0.0),
                };
            }
            shown -= 1;
        }
    }

    pub(super) fn paint(&self, p: &egui::Painter, at: egui::Pos2) {
        let mut x = at.x;
        for (i, g) in self.list.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, at.y), g.size() + vec2(10.0, 4.0));
            let main = i == 0 && self.list.len() > 1;
            p.rect_filled(r, CornerRadius::same(4), if main { CARD_HI().lerp_to_gamma(ACCENT(), 0.45) } else { CARD() });
            p.galley(r.min + vec2(5.0, 2.0), g.clone(), TEXT_DIM());
            x = r.right() + BADGE_GAP;
        }
    }
}

/// The game page's version buttons. Returns the one to switch to.
pub(super) fn buttons(ui: &mut Ui, list: &[(i64, &Name)], shown: i64, make_main: bool, running: &HashSet<i64>, focus: bool) -> Option<Pick> {
    let mut pick = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        // Accent on accent is hard to read.
        ui.visuals_mut().selection.stroke.color = TEXT();
        for (id, n) in list {
            let on = *id == shown;
            let text = if running.contains(id) { format!("{} · running", n.long) } else { n.long.clone() };
            let b = egui::Button::selectable(on, RichText::new(text).size(theme::body() + 1.0));
            let r = ui.add(b.min_size(vec2(0.0, 30.0)));
            if on && focus {
                r.request_focus();
            }
            if r.clicked() && !on {
                pick = Some(Pick::Show(*id));
            }
        }
        if make_main && ui.add(egui::Button::new("Make main").min_size(vec2(0.0, 30.0))).on_hover_text(MAIN).clicked() {
            pick = Some(Pick::MakeMain);
        }
    });
    pick
}

#[derive(Debug, PartialEq)]
pub(super) enum Pick {
    Show(i64),
    MakeMain,
}

/// Play items for a game's other versions.
pub(super) fn play_items(ui: &mut Ui, v: &Versions, games: &[Game], id: i64, actions: &mut Vec<Action>) {
    for (other, name) in v.all(id).into_iter().filter(|(x, _)| *x != id) {
        let Some(g) = games.iter().find(|g| g.id == other) else { continue };
        if ui.add_enabled(can_play(g), egui::Button::new(play_text(g, Some(name)))).on_disabled_hover_text(NO_PLAY).clicked() {
            actions.push(Action::Play(other));
            ui.close();
        }
    }
}

pub(super) const NO_PLAY: &str = "No way to start this game on this PC";

pub(super) fn can_play(g: &Game) -> bool {
    g.source == Source::Steam || g.exe.is_some() || g.default_action().is_some()
}

/// "Play", or "Play PC recomp" for a game with versions.
pub(super) fn play_text(g: &Game, name: Option<&Name>) -> String {
    match (g.needs_install(), name) {
        (true, Some(n)) => format!("Install {} version", n.long),
        (true, None) => "Install".into(),
        (false, Some(n)) => format!("Play {}", n.long),
        (false, None) => "Play".into(),
    }
}

/// One version in a list: its name and details on the left, what `right` adds on the right.
fn row(ui: &mut Ui, name: &str, info: &str, right: impl FnOnce(&mut Ui)) {
    let text = |ui: &mut Ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(name).color(TEXT()));
            ui.label(theme::note(info));
        });
    };
    dialog::line(ui, text, right);
}

const MAIN: &str = "Play starts this version, and its cover is on the tile. If nothing can start it, the next best one is used.";

/// Puts games in a group by hand, and changes or unfolds one.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GroupEditor {
    /// None: a new group.
    group: Option<i64>,
    games: Vec<i64>,
    main: Option<i64>,
    query: String,
}

/// What the group editor was closed with.
#[derive(Debug, Clone, PartialEq)]
enum Done {
    Close,
    Save,
    Unfold,
}

impl GroupEditor {
    /// These games, with everything in their groups (the first group takes them all).
    pub(super) fn new(groups: &Groups, ids: &[i64]) -> GroupEditor {
        let theirs = groups.iter().filter(|(_, g)| ids.iter().any(|id| g.games.contains(id)));
        let found = theirs.clone().next();
        let mut games: Vec<i64> = theirs.flat_map(|(_, g)| g.games.iter().copied()).collect();
        games.extend(ids.iter().filter(|id| !groups.values().any(|g| g.games.contains(id))));
        GroupEditor { group: found.map(|(id, _)| *id), main: found.and_then(|(_, g)| g.main), games, query: String::new() }
    }
}

fn editor_popup(ctx: &egui::Context, e: &mut GroupEditor, games: &[Game], groups: &Groups, stacked: bool) -> Option<Done> {
    let (mut open, mut done) = (true, None);
    e.games.retain(|id| games.iter().any(|g| g.id == *id));
    e.main = e.main.filter(|m| e.games.contains(m));
    let gs: Vec<&Game> = e.games.iter().filter_map(|id| games.iter().find(|g| g.id == *id)).collect();
    let names = names(&gs);
    let best = versions::best_first(&gs.iter().copied().filter(|g| !g.hidden).collect::<Vec<_>>()).first().copied();
    let mut remove = None;
    let mut add = None;
    let title = if e.group.is_some() { "Edit versions" } else { "Group versions" };
    dialog::show(ctx, "versions_edit", title, Size::Full(vec2(680.0, 680.0)), stacked, &mut open, |ui| {
        dialog::body(ui, "versions_edit", true, true, |ui| {
            theme::card(ui, "Versions on one tile", |ui| {
                ui.label(theme::note("Each version keeps its own playtime, achievements and settings. Only how they're shown changes."));
                for (g, n) in gs.iter().zip(&names) {
                    dialog::item(ui, |ui| {
                        row(ui, &n.long, &info(g), |ui| {
                            if ui.button("Take out").on_hover_text("It gets its own tile again").clicked() {
                                remove = Some(g.id);
                            }
                            let on = e.main.or(best) == Some(g.id);
                            if ui.radio(on, "Main").on_hover_text(MAIN).clicked() {
                                e.main = Some(g.id);
                            }
                        });
                    });
                }
                if gs.len() < 2 {
                    ui.label(theme::note("Add at least one more game below."));
                }
            });
            ui.add_space(8.0);
            theme::card(ui, "Add a version", |ui| {
                let w = ui.available_width();
                ui.add(egui::TextEdit::singleline(&mut e.query).hint_text("Search your library").desired_width(w - 10.0));
                let q = crate::util::Query::new(&e.query);
                if q.is_empty() {
                    return;
                }
                let found: Vec<&Game> = games.iter().filter(|g| !g.hidden && !e.games.contains(&g.id) && q.matches(&g.name)).collect();
                if found.is_empty() {
                    ui.label(theme::note("No other games match."));
                }
                for g in found.iter().take(8) {
                    let taken = groups.iter().any(|(id, x)| Some(*id) != e.group && x.games.contains(&g.id));
                    let note = if taken { format!("{} · leaves its other group", info(g)) } else { info(g) };
                    dialog::item(ui, |ui| {
                        row(ui, &short_platform(g), &note, |ui| {
                            if ui.button("Add").clicked() {
                                add = Some(g.id);
                            }
                        });
                    });
                }
                if found.len() > 8 {
                    ui.label(theme::note(&format!("And {} more: type more of the name.", found.len() - 8)));
                }
            });
        });
        dialog::footer(ui, "", |ui| {
            let ok = gs.len() > 1;
            if dialog::main_button(ui, ok, "Save").on_disabled_hover_text("A group needs at least two games. To split them up, use Unfold.").clicked() {
                done = Some(Done::Save);
            }
            if dialog::button(ui, true, "Cancel").clicked() {
                done = Some(Done::Close);
            }
            if e.group.is_some() && dialog::button(ui, true, "Unfold").on_hover_text("Every version gets its own tile again. Nothing is deleted.").clicked() {
                done = Some(Done::Unfold);
            }
        });
    });
    if let Some(id) = remove {
        e.games.retain(|x| *x != id);
    }
    if let Some(id) = add {
        e.games.push(id);
    }
    done.or((!open).then_some(Done::Close))
}

/// One version in a suggestion.
struct Version {
    id: i64,
    name: String,
    info: String,
    on: bool,
    /// Already in the group.
    fixed: bool,
}

struct Item {
    s: Suggestion,
    title: String,
    versions: Vec<Version>,
    main: Option<i64>,
    on: bool,
}

impl Item {
    fn new(s: Suggestion, games: &HashMap<i64, &Game>, groups: &Groups) -> Item {
        let gs: Vec<&Game> = s.games.iter().filter_map(|id| games.get(id).copied()).collect();
        let group = s.group.and_then(|id| groups.get(&id));
        let versions = gs
            .iter()
            .zip(names(&gs))
            .map(|(g, n)| Version { id: g.id, name: n.long, info: info(g), on: true, fixed: group.is_some_and(|x| x.games.contains(&g.id)) })
            .collect();
        // The shortest name is the one without "Recomp" and the like.
        let title = gs.iter().map(|g| g.name.as_str()).min_by_key(|n| n.chars().count()).unwrap_or_default().to_string();
        Item { title, versions, main: group.and_then(|g| g.main), on: false, s }
    }

    fn picked(&self) -> Vec<i64> {
        self.versions.iter().filter(|v| v.on).map(|v| v.id).collect()
    }

    /// Ticked, with something to group.
    fn ready(&self) -> bool {
        self.on && self.picked().len() > 1 && self.versions.iter().any(|v| v.on && !v.fixed)
    }

    /// Versions are best first, so the first picked one unless the user chose.
    fn main(&self) -> Option<i64> {
        let picked = self.picked();
        self.main.filter(|m| picked.contains(m)).or(picked.first().copied())
    }
}

/// A group in the list of groups.
struct Saved {
    id: i64,
    title: String,
    games: Vec<i64>,
    text: String,
}

/// Tools → Versions.
pub(super) struct VersionsPage {
    items: Vec<Item>,
    saved: Vec<Saved>,
    skipped: usize,
    tab: usize,
}

impl VersionsPage {
    pub(super) fn new(games: &[Game], groups: &Groups, skips: &HashSet<(i64, String)>) -> VersionsPage {
        let by_id: HashMap<i64, &Game> = games.iter().map(|g| (g.id, g)).collect();
        let mut items: Vec<Item> = versions::suggest(games, groups, skips).into_iter().map(|s| Item::new(s, &by_id, groups)).collect();
        items.sort_by_cached_key(|i| util::nat_key(&i.title.to_lowercase()));
        let mut saved: Vec<Saved> = groups
            .iter()
            .map(|(id, group)| {
                let gs: Vec<&Game> = group.games.iter().filter_map(|id| by_id.get(id).copied()).collect();
                let title = gs.iter().find(|g| Some(g.id) == group.main).or(gs.first()).map(|g| g.name.clone()).unwrap_or_default();
                let text = names(&gs).into_iter().zip(&gs).map(|(n, g)| if g.hidden { format!("{} (hidden)", n.long) } else { n.long }).collect::<Vec<_>>().join(", ");
                Saved { id: *id, title, games: group.games.clone(), text }
            })
            .collect();
        saved.sort_by_cached_key(|s| util::nat_key(&s.title.to_lowercase()));
        VersionsPage { items, saved, skipped: skips.len(), tab: 0 }
    }

    /// Takes over the ticks and choices of suggestions that are still there.
    fn keep(mut self, old: &VersionsPage) -> VersionsPage {
        self.tab = old.tab;
        for i in &mut self.items {
            let Some(o) = old.items.iter().find(|o| o.s == i.s) else { continue };
            (i.on, i.main) = (o.on, o.main);
            for (v, o) in i.versions.iter_mut().zip(&o.versions) {
                v.on = o.on;
            }
        }
        self
    }
}

enum Out {
    Close,
    /// Groups the ticked suggestions.
    Group,
    /// These aren't versions of each other (suggestion's index).
    Skip(usize),
    Unskip,
    Edit(i64),
    Unfold(i64),
}

fn page_popup(ctx: &egui::Context, p: &mut VersionsPage, stacked: bool) -> Option<Out> {
    let (mut open, mut out) = (true, None);
    let ready = p.items.iter().filter(|i| i.ready()).count();
    dialog::show(ctx, "versions", "Versions", Size::Full(vec2(820.0, 760.0)), stacked, &mut open, |ui| {
        dialog::bar(ui, |ui| {
            theme::toolbar(ui, |ui| {
                for (i, text) in [format!("Suggestions  {}", p.items.len()), format!("Your groups  {}", p.saved.len())].into_iter().enumerate() {
                    if ui.add(egui::Button::selectable(p.tab == i, text)).clicked() {
                        p.tab = i;
                    }
                }
                if p.tab == 0 && !p.items.is_empty() {
                    ui.separator();
                    if ui.button("Select all").on_hover_text("Leaves out the ones marked \"Check\"").clicked() {
                        p.items.iter_mut().for_each(|i| i.on = i.s.doubt.is_none());
                    }
                    if ui.button("Select none").clicked() {
                        p.items.iter_mut().for_each(|i| i.on = false);
                    }
                }
            });
        });
        dialog::body(ui, if p.tab == 0 { "suggestions" } else { "groups" }, true, true, |ui| {
            if p.tab == 1 {
                theme::card(ui, "Your groups", |ui| {
                    if p.saved.is_empty() {
                        ui.label(theme::note("No groups yet. Pick some suggestions, or right-click a game and choose Group versions."));
                    }
                    for s in &p.saved {
                        dialog::item(ui, |ui| {
                            row(ui, &s.title, &s.text, |ui| {
                                if ui.button("Unfold").on_hover_text("Every version gets its own tile again. Nothing is deleted.").clicked() {
                                    out = Some(Out::Unfold(s.id));
                                }
                                if ui.button("Edit").clicked() {
                                    out = s.games.first().map(|id| Out::Edit(*id));
                                }
                            });
                        });
                    }
                });
                return;
            }
            theme::card(ui, "Same or similar names", |ui| {
                ui.label(theme::note(if p.items.is_empty() {
                    "Nothing to suggest. To group games with different names, right-click one and choose Group versions."
                } else {
                    "Tick the games to show as one tile. Only how they're shown changes: each version keeps its own playtime, achievements \
                     and settings, and you can unfold them at any time."
                }));
                for (n, item) in p.items.iter_mut().enumerate() {
                    suggestion(ui, n, item, &mut out);
                }
                if p.skipped > 0 && ui.button("Suggest skipped games again").clicked() {
                    out = Some(Out::Unskip);
                }
            });
        });
        dialog::footer(ui, "", |ui| {
            if p.tab == 0 {
                let text = if ready == 1 { "Group 1 game".into() } else { format!("Group {ready} games") };
                if dialog::main_button(ui, ready > 0, &text).clicked() {
                    out = Some(Out::Group);
                }
            }
            if dialog::button(ui, true, "Close").clicked() {
                out = Some(Out::Close);
            }
        });
    });
    out.or((!open).then_some(Out::Close))
}

fn suggestion(ui: &mut Ui, n: usize, item: &mut Item, out: &mut Option<Out>) {
    let main = item.main();
    ui.push_id(&item.s.key, |ui| {
        dialog::item(ui, |ui| {
            let title = RichText::new(&item.title).font(theme::bold(theme::body() + 1.0)).color(TEXT());
            let text = |ui: &mut Ui| _ = ui.add(egui::Checkbox::new(&mut item.on, title));
            dialog::line(ui, text, |ui| {
                if ui.button("Not the same").on_hover_text("Don't suggest these together again").clicked() {
                    *out = Some(Out::Skip(n));
                }
            });
            if let Some(d) = item.s.doubt {
                let why = match d {
                    Doubt::Names => "Check: the names are similar, not the same. Untick what doesn't belong.".to_string(),
                    Doubt::Same => "Check: two are on the same platform and store, so they may be different games.".to_string(),
                    Doubt::Years(n) => format!("Check: released {n} years apart, so one may be a remake."),
                };
                ui.label(RichText::new(why).color(crate::achievements::GOLD));
            }
            if item.s.group.is_some() {
                ui.label(theme::note("Adds to a group you already have."));
            }
            for v in &mut item.versions {
                let mut picked = false;
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    let hint = if v.fixed { "Already in this group" } else { "Include this version" };
                    ui.add_enabled(!v.fixed, egui::Checkbox::without_text(&mut v.on)).on_hover_text(hint).on_disabled_hover_text(hint);
                    row(ui, &v.name, &v.info, |ui| picked = ui.radio(main == Some(v.id), "Main").on_hover_text(MAIN).clicked());
                });
                if picked {
                    (item.main, v.on) = (Some(v.id), true);
                }
            }
        });
    });
}

impl GamutApp {
    /// Rereads the groups.
    pub(super) fn load_versions(&mut self) {
        match self.lib.versions() {
            Ok(g) => self.vers.groups = g,
            Err(e) => self.toasts.error(format!("Loading versions failed: {e:#}")),
        }
        (self.view_key, self.coll_stats) = (None, None);
        if let Some(old) = self.versions_page.take() {
            self.open_versions();
            self.versions_page = self.versions_page.take().map(|p| p.keep(&old));
        }
    }

    pub(super) fn open_versions(&mut self) {
        match self.lib.version_skips() {
            Ok(skips) => self.versions_page = Some(VersionsPage::new(&self.games, &self.vers.groups, &skips)),
            Err(e) => self.toasts.error(format!("Loading versions failed: {e:#}")),
        }
    }

    /// Shows another version on the open game page, at the same place and on the same tab.
    pub(super) fn switch_version(&mut self, id: i64) {
        self.selected = Some(id);
        self.detail_seen = Some(id);
        self.focus_version = self.kb_focus;
    }

    /// Games that aren't versions of others with their name or a similar one, so they aren't suggested again.
    fn skips(&self, ids: &[i64]) -> Vec<(i64, String)> {
        ids.iter().filter_map(|id| self.game(*id)).flat_map(versions::skip_keys).collect()
    }

    /// Play on the tile starts this version from now on.
    pub(super) fn make_main(&mut self, id: i64) -> anyhow::Result<()> {
        self.lib.set_main_version(id)?;
        if let Some(n) = self.vers.name(id) {
            self.toasts.success(format!("Main version: {}.", n.long));
        }
        self.load_versions();
        // Its button is gone now.
        self.focus_version = self.kb_focus && self.selected == Some(id);
        Ok(())
    }

    fn unfold(&mut self, group: i64) -> anyhow::Result<()> {
        let games = self.vers.groups.get(&group).map(|g| g.games.clone()).unwrap_or_default();
        self.lib.skip_versions(&self.skips(&games))?;
        self.lib.set_versions(Some(group), None, &[])
    }

    pub(super) fn group_window(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.group_editor.take() else { return };
        let stacked = self.selected.is_some() || self.versions_page.is_some();
        let r = match editor_popup(ctx, &mut e, &self.games, &self.vers.groups, stacked) {
            None => return self.group_editor = Some(e),
            Some(Done::Close) => return,
            Some(Done::Save) => {
                let out: Vec<i64> = e.group.and_then(|id| self.vers.groups.get(&id)).map(|g| g.games.iter().copied().filter(|id| !e.games.contains(id)).collect()).unwrap_or_default();
                self.lib.skip_versions(&self.skips(&out)).and_then(|_| self.lib.set_versions(e.group, e.main, &e.games))
            }
            Some(Done::Unfold) => e.group.map_or(Ok(()), |g| self.unfold(g)),
        };
        if let Err(e) = r {
            self.toasts.error(format!("Saving versions failed: {e:#}"));
        }
        self.load_versions();
    }

    pub(super) fn versions_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.versions_page.take() else { return };
        let out = page_popup(ctx, &mut p, false);
        let r = match out {
            None => return self.versions_page = Some(p),
            Some(Out::Close) => return,
            Some(Out::Edit(id)) => {
                self.group_editor = Some(GroupEditor::new(&self.vers.groups, &[id]));
                return self.versions_page = Some(p);
            }
            Some(Out::Group) => self.group_ticked(&p.items),
            Some(Out::Skip(i)) => {
                let i = &p.items[i];
                let skips: Vec<_> = i.versions.iter().filter(|v| !v.fixed).filter_map(|v| self.game(v.id)).flat_map(|g| i.s.skip(g)).collect();
                self.lib.skip_versions(&skips)
            }
            Some(Out::Unskip) => self.lib.clear_version_skips(),
            Some(Out::Unfold(id)) => self.unfold(id),
        };
        if let Err(e) = r {
            self.toasts.error(format!("Saving versions failed: {e:#}"));
        }
        self.versions_page = Some(p);
        self.load_versions();
    }

    fn group_ticked(&mut self, items: &[Item]) -> anyhow::Result<()> {
        let mut n = 0;
        for i in items.iter().filter(|i| i.ready()) {
            let left: Vec<_> = i.versions.iter().filter(|v| !v.on).filter_map(|v| self.game(v.id)).flat_map(|g| i.s.skip(g)).collect();
            self.lib.skip_versions(&left)?;
            self.lib.set_versions(i.s.group, i.main.filter(|m| i.picked().contains(m)), &i.picked())?;
            n += 1;
        }
        self.toasts.success(if n == 1 { "Grouped the versions of 1 game.".into() } else { format!("Grouped the versions of {n} games.") });
        Ok(())
    }

    /// What removing one version of a game says ("" for other games).
    pub(super) fn version_note(&self, id: i64) -> &'static str {
        if self.vers.name(id).is_some() { " Only this version is removed; the others stay." } else { "" }
    }
}

#[cfg(test)]
fn sample_game(id: i64, name: &str, platform: &str) -> Game {
    let emulated = !platform.starts_with("PC");
    let mut g = Game::new_custom(name.into(), Some(if emulated { "D:\\Emu\\ryujinx.exe" } else { "D:\\G\\game.exe" }.into()));
    (g.id, g.platform, g.installed, g.playtime_min) = (id, Some(platform.into()), true, id * 45);
    g.args = emulated.then(|| "\"D:\\Emu\\a.nsp\"".into());
    g.release_date = Some(format!("{}-03-01", 1990 + id * 4));
    g
}

#[cfg(test)]
fn sample_library() -> Vec<Game> {
    use dialog::testing::LONG;
    let mut games = vec![
        sample_game(1, "Star Courier Recomp", "PC (Windows)"),
        sample_game(2, "Star Courier", "Nintendo Switch 2"),
        sample_game(3, "Moon Diner", "PC (Windows)"),
        sample_game(4, "Moon Diner", "Nintendo Switch"),
        sample_game(9, "Moon Diner", "Nintendo 64"),
        sample_game(5, "Alone", "PC (Windows)"),
        sample_game(6, "Alone Again", "PC (Windows)"),
        sample_game(7, "Harbor Lights 64 PC port - Ship of Gulls", "PC (Windows)"),
        sample_game(8, "Harbor Lights", "Nintendo 64"),
    ];
    for i in 0..4 {
        games.push(sample_game(10 + i, LONG, ["PC (Windows)", "Nintendo Switch", "Microsoft Xbox 360", "Nintendo GameCube"][i as usize]));
    }
    games
}

#[cfg(test)]
pub(super) fn samples() -> dialog::testing::Samples {
    let games = sample_library();
    let group = |main, games: &[i64]| versions::Group { main, games: games.to_vec() };
    let groups: Groups = [(1, group(Some(6), &[5, 6])), (2, group(None, &[10, 11, 12]))].into();
    let page = |tab, games: &[Game]| {
        let mut p = VersionsPage::new(games, &groups, &[(1, "x".to_string())].into());
        p.tab = tab;
        Box::new(move |ctx: &egui::Context| _ = page_popup(ctx, &mut p, true)) as Box<dyn FnMut(&egui::Context)>
    };
    let pages = [page(0, &games), page(1, &games), page(0, &[])];
    let mut edit = GroupEditor { query: "a".into(), ..GroupEditor::new(&groups, &[11]) };
    let mut new = GroupEditor::new(&groups, &[1]);
    let (list, saved) = (games.clone(), groups.clone());
    let mut all: dialog::testing::Samples = ["versions", "groups", "no versions"].into_iter().zip(pages).map(|(n, p)| (n, "versions".to_string(), p)).collect();
    all.push(("group", "versions_edit".into(), Box::new(move |ctx| _ = editor_popup(ctx, &mut edit, &games, &groups, true))));
    all.push(("new group", "versions_edit".into(), Box::new(move |ctx| _ = editor_popup(ctx, &mut new, &list, &saved, true))));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use dialog::testing::Run;

    fn longs(gs: &[&Game]) -> Vec<String> {
        names(gs).into_iter().map(|n| n.long).collect()
    }

    fn shorts(gs: &[&Game]) -> Vec<String> {
        names(gs).into_iter().map(|n| n.short).collect()
    }

    #[test]
    fn versions_have_different_names() {
        let g = |name, platform| sample_game(1, name, platform);
        let (recomp, switch2, switch) = (g("Star Recomp", "PC (Windows)"), g("Star", "Nintendo Switch 2"), g("Star", "Nintendo Switch"));
        assert_eq!(longs(&[&recomp, &switch2, &switch]), ["PC recomp", "Switch 2", "Switch"]);
        assert_eq!(shorts(&[&recomp, &switch2, &switch]), ["PC", "Switch 2", "Switch"]);
        // Two on PC, one of them emulated.
        let mut shad = g("Star (ShadPS4)", "PC (Windows)");
        (shad.exe, shad.args) = (Some("D:\\Emu\\shadPS4.exe".into()), Some("-g a".into()));
        let port = g("Star PC Port", "PC (Windows)");
        assert_eq!(longs(&[&port, &shad]), ["PC port", "shadPS4"]);
        let mut steam = g("Star", "PC (Windows)");
        steam.source = Source::Steam;
        assert_eq!(shorts(&[&recomp, &steam]), ["PC", "Steam"]);
        let plain = g("Star", "PC (Windows)");
        assert_eq!(longs(&[&recomp, &plain]), ["PC recomp", "PC"]);
        assert_eq!(shorts(&[&recomp, &plain]), ["PC recomp", "PC"]);
        // A console game from a store and an emulated one.
        let (mut owned, emulated) = (g("Star", "Microsoft Xbox 360"), g("Star", "Microsoft Xbox 360"));
        (owned.exe, owned.args, owned.store) = (None, None, Some("Xbox".into()));
        assert_eq!(longs(&[&emulated, &owned]), ["X360 · Ryujinx", "X360 · Xbox"]);
        assert_eq!(shorts(&[&emulated, &owned]), ["X360 · Ryujinx", "X360 · Xbox"]);
        let same = longs(&[&steam, &steam, &steam]);
        assert_eq!(same, ["Steam", "Steam (2)", "Steam (3)"]);
    }

    #[test]
    fn play_says_which_version() {
        let mut g = sample_game(1, "Star Recomp", "PC (Windows)");
        let name = Name { short: "Steam".into(), long: "Steam".into() };
        assert_eq!((play_text(&g, None), play_text(&g, Some(&name))), ("Play".into(), "Play Steam".into()));
        (g.source, g.installed) = (Source::Steam, false);
        assert_eq!((play_text(&g, None), play_text(&g, Some(&name))), ("Install".into(), "Install Steam version".into()));
        assert!(can_play(&g));
        (g.source, g.exe) = (Source::Custom, None);
        assert!(!can_play(&g));
    }

    fn sample_versions() -> (Versions, Vec<Game>) {
        let games = sample_library();
        let mut v = Versions { groups: [(1, versions::Group { main: Some(2), games: vec![1, 2] })].into(), ..Default::default() };
        v.update(&games);
        (v, games)
    }

    #[test]
    fn tiles_show_their_version_first() {
        let (mut v, mut games) = sample_versions();
        assert_eq!(v.all(1).iter().map(|x| x.0).collect::<Vec<_>>(), [2, 1], "the main one first");
        assert_eq!((v.badges(2), v.badges(1)), (vec!["Switch 2", "PC"], vec!["PC", "Switch 2"]));
        assert!(v.badges(5).is_empty() && v.name(5).is_none());
        games[0].hidden = true;
        v.update(&games);
        assert!(v.name(1).is_none() && v.badges(2).is_empty(), "an ordinary game again");
    }

    #[test]
    fn the_library_lists_groups_once() {
        // 1 and 2 are a group with 2 as its main; 3 and 4 are another.
        let mut games = sample_library();
        games.truncate(6);
        games.iter_mut().for_each(|g| (g.playtime_min, g.play_count, g.last_played, g.added) = (0, 0, 0, g.id));
        let group = |main, games: &[i64]| versions::Group { main, games: games.to_vec() };
        let groups: Groups = [(1, group(Some(2), &[1, 2])), (2, group(None, &[3, 4]))].into();
        let shown = Shown { search: String::new(), filter: Filter::All, sort: Sort::Name, picked: Default::default(), collection: None, extra: Default::default() };
        let list = |games: &[Game], s: &Shown, coll: Option<&Collection>| {
            tiles_for(games, &Folds::new(&groups, games), s, coll).into_iter().map(|i| games[i].id).collect::<Vec<_>>()
        };
        assert_eq!(list(&games, &shown, None), [5, 3, 9, 2]);
        assert_eq!(count_games(&games, &Folds::new(&groups, &games)), 4);
        assert_eq!(list(&games, &Shown { search: "recomp".into(), ..shown.clone() }, None), [1], "search finds the other version");
        let pc = Shown { picked: ["", "PC (Windows)", "", ""].map(String::from), ..shown.clone() };
        assert_eq!(list(&games, &pc, None), [5, 3, 1]);
        games[3].hidden = true;
        assert_eq!(list(&games, &Shown { filter: Filter::Hidden, ..shown.clone() }, None), [4]);
        games[3].hidden = false;

        // Sorted by all versions, whichever one is shown.
        let by = |sort| Shown { sort, ..shown.clone() };
        games[0].playtime_min = 60;
        games[4].playtime_min = 30;
        assert_eq!(list(&games, &by(Sort::Playtime), None)[..2], [2, 9]);
        games[0].last_played = 900;
        games[4].last_played = 500;
        assert_eq!(list(&games, &by(Sort::LastPlayed), None)[..2], [2, 9]);
        games[0].play_count = 3;
        games[4].play_count = 2;
        games[4].playtime_min = 90;
        assert_eq!(list(&games, &by(Sort::PlayCount), None)[..2], [2, 9]);
        games[3].added = 100;
        assert_eq!(list(&games, &by(Sort::Added), None)[0], 3);

        // 2 is unplayed, but 1 was played.
        let unplayed = Shown { picked: ["", "", "", "Not Played"].map(String::from), ..shown.clone() };
        assert_eq!(list(&games, &unplayed, None), [5, 3]);
        let rule = gamut_core::model::Rule { completion: "Not Played".into(), ..Default::default() };
        let to_play = Collection { id: 1, name: String::new(), rule: Some(rule), games: Default::default(), steam: None, sort: None };
        assert_eq!(list(&games, &shown, Some(&to_play)), [5, 3]);

        // A game's tile, by any of its versions.
        let folds = Folds::new(&groups, &games);
        let view = tiles_for(&games, &folds, &shown, None);
        let at = |id| tile_of(&games, &folds, &view, id);
        assert_eq!((at(2), at(1), at(4), at(5), at(99)), (Some(3), Some(3), Some(1), Some(0), None));
        // An ungrouped game that isn't listed has no tile.
        assert_eq!(tile_of(&games, &folds, &view[1..], 5), None);
    }

    #[test]
    fn badges_fit() {
        let _colors = theme::COLORS.read();
        let mut run = Run::new(vec2(800.0, 600.0));
        let mut draw = |ctx: &egui::Context| {
            let p = ctx.debug_painter();
            let texts = |b: &Badges| b.list.iter().map(|g| g.text().to_string()).collect::<Vec<_>>();
            let names = ["PC recomp", "Switch 2", "Nintendo GameCube · Dolphin"];
            for max in [60.0, 90.0, 120.0, 150.0, 400.0] {
                let b = Badges::new(&p, &names, max);
                assert!(b.width <= max + 0.5, "{} in {max}", b.width);
            }
            assert_eq!(texts(&Badges::new(&p, &names, 400.0)), names);
            assert_eq!(texts(&Badges::new(&p, &names, 150.0)), ["PC recomp", "Switch 2", "+1"]);
            assert_eq!(texts(&Badges::new(&p, &names, 110.0)), ["PC recomp", "+2"]);
            assert!(Badges::new(&p, &names, 60.0).list[0].text() != "" && Badges::new(&p, &[], 60.0).width == 0.0);
        };
        run.frames(&mut draw);
    }

    #[test]
    fn version_buttons_switch() {
        let _colors = theme::COLORS.read();
        let (v, _) = sample_versions();
        let mut picked = Vec::new();
        let mut focus = false;
        let mut run = Run::new(vec2(800.0, 600.0));
        let mut draw = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| picked.extend(buttons(ui, &v.all(1), 1, true, &[2].into(), std::mem::take(&mut focus))));
        };
        run.frames(&mut draw);
        assert_eq!(run.color("PC recomp"), Some(TEXT()), "readable on the highlight");
        run.click("PC recomp", &mut draw);
        run.click("Switch 2 · running", &mut draw);
        run.click("Make main", &mut draw);
        assert_eq!(picked, [Pick::Show(2), Pick::MakeMain], "the one shown does nothing");
        let mut focus = true;
        let mut draw = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| _ = buttons(ui, &v.all(1), 1, false, &HashSet::new(), std::mem::take(&mut focus)));
        };
        run.frames(&mut draw);
        assert_eq!(run.focused().as_deref(), Some("PC recomp"), "so a controller can keep switching");
        assert_eq!(run.color("Make main"), None);
    }

    /// The D-pad and A are arrows and Enter on the game page (`raw_input_hook`).
    #[test]
    fn controller_reaches_the_versions_from_play() {
        let _colors = theme::COLORS.read();
        let (v, _) = sample_versions();
        let (mut picked, mut start) = (Vec::new(), true);
        let mut run = Run::new(vec2(800.0, 600.0));
        let mut draw = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| {
                picked.extend(buttons(ui, &v.all(1), 1, true, &HashSet::new(), false));
                ui.add_space(4.0);
                let play = ui.add(egui::Button::new("Play PC recomp").min_size(vec2(220.0, 44.0)));
                if std::mem::take(&mut start) {
                    play.request_focus();
                }
            });
        };
        run.frames(&mut draw);
        assert_eq!(run.focused().as_deref(), Some("Play PC recomp"));
        let mut go = |key| {
            run.key(key, &mut draw);
            run.frames(&mut draw);
            run.focused().unwrap_or_default()
        };
        assert!(["Switch 2", "PC recomp"].contains(&go(Key::ArrowUp).as_str()));
        (0..2).for_each(|_| _ = go(Key::ArrowRight));
        assert_eq!(go(Key::ArrowRight), "Make main");
        go(Key::Enter);
        (0..2).for_each(|_| _ = go(Key::ArrowLeft));
        assert_eq!(go(Key::ArrowLeft), "Switch 2");
        go(Key::Enter);
        assert_eq!(go(Key::ArrowDown), "Play PC recomp");
        assert_eq!(picked, [Pick::MakeMain, Pick::Show(2)]);
    }

    #[test]
    fn only_another_version_can_be_made_main() {
        let (v, mut games) = sample_versions();
        let can = |games: &[Game]| [1, 2, 3].map(|id| v.can_be_main(id, games));
        assert_eq!(can(&games), [true, false, false], "2 is main, and 3 isn't in a group");
        games[0].exe = None;
        assert_eq!(can(&games), [false; 3], "nothing starts it, so Play would still start the other one");
        games[1].exe = None;
        assert_eq!(can(&games), [true, false, false]);
    }

    /// The right-click menu, and the controller's without a submenu.
    #[test]
    fn menus_play_another_version() {
        let _colors = theme::COLORS.read();
        for flat in [false, true] {
            let (v, mut games) = sample_versions();
            games[0].exe = None;
            let mut actions = Vec::new();
            let mut run = Run::new(vec2(800.0, 900.0));
            let mut draw = |ctx: &egui::Context| {
                egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| context_menu(ui, &games[1], &v, &games, &[], flat, &mut actions));
            };
            run.frames(&mut draw);
            let has = |run: &Run, t: &str| run.texts().iter().any(|x| x.0 == t);
            assert!(has(&run, "Play Switch 2") && has(&run, "Hide this version") && has(&run, "Remove this version…") && has(&run, "Edit versions…"));
            assert_eq!(has(&run, "Play PC recomp"), flat);
            if !flat {
                run.click("Play another version", &mut draw);
                run.frames(&mut draw);
            }
            run.click("Play PC recomp", &mut draw);
            assert!(actions.is_empty(), "nothing to start");
            games[0].exe = Some("D:\\G\\game.exe".into());
            let mut draw = |ctx: &egui::Context| {
                egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| context_menu(ui, &games[1], &v, &games, &[], flat, &mut actions));
            };
            run.frames(&mut draw);
            if !has(&run, "Play PC recomp") {
                run.click("Play another version", &mut draw);
                run.frames(&mut draw);
            }
            run.click("Play PC recomp", &mut draw);
            assert!(matches!(actions[..], [Action::Play(1)]), "flat: {flat}");
            // Game 2 is the main one.
            for (g, main) in [(1, false), (0, true)] {
                let (mut run, mut actions) = (Run::new(vec2(800.0, 900.0)), Vec::new());
                let mut draw = |ctx: &egui::Context| {
                    egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| context_menu(ui, &games[g], &v, &games, &[], flat, &mut actions));
                };
                run.frames(&mut draw);
                assert_eq!(has(&run, "Make this the main version"), main);
                if main {
                    run.click("Make this the main version", &mut draw);
                    assert!(matches!(actions[..], [Action::MakeMain(1)]));
                }
            }
        }
        let (v, games) = sample_versions();
        let mut run = Run::new(vec2(800.0, 900.0));
        run.frames(&mut |ctx| {
            egui::Area::new(egui::Id::unique("test")).show(ctx, |ui| context_menu(ui, &games[5], &v, &games, &[], true, &mut Vec::new()));
        });
        let texts: Vec<String> = run.texts().into_iter().map(|t| t.0).collect();
        assert!(["Play", "Hide", "Remove…", "Group versions…"].iter().all(|t| texts.contains(&t.to_string())) && !texts.contains(&"Play another version".into()), "{texts:?}");
    }

    #[test]
    fn suggestions_need_a_tick() {
        let _colors = theme::COLORS.read();
        let games: Vec<Game> = sample_library().into_iter().filter(|g| g.id < 10).collect();
        let (none, no) = (Groups::new(), HashSet::new());
        let page = || VersionsPage::new(&games, &none, &no);
        let p = page();
        assert_eq!(p.items.iter().map(|i| (i.title.as_str(), i.s.doubt.is_some(), i.on)).collect::<Vec<_>>(), [("Harbor Lights", true, false), ("Moon Diner", true, false), ("Star Courier", false, false)]);
        assert!(!p.items.iter().any(Item::ready), "nothing is grouped unless it's ticked");

        let click = |texts: &[&str]| {
            let (mut p, mut out) = (page(), None);
            let mut run = Run::new(vec2(1280.0, 900.0));
            let mut draw = |ctx: &egui::Context| out = out.take().or(page_popup(ctx, &mut p, false));
            run.frames(&mut draw);
            for t in texts {
                run.click(t, &mut draw);
                run.frames(&mut draw);
            }
            (p, out)
        };
        let (p, out) = click(&["Group 0 games"]);
        assert!(out.is_none() && !p.items[0].on);
        let (p, out) = click(&["Select all", "Group 1 game"]);
        assert!(matches!(out, Some(Out::Group)) && p.items.iter().map(|i| i.on).eq([false, false, true]), "not the doubtful ones");
        let (p, _) = click(&["Select all", "Select none"]);
        assert!(!p.items.iter().any(|i| i.on));
        let (p, out) = click(&["Moon Diner", "Group 1 game"]);
        assert!(matches!(out, Some(Out::Group)) && p.items.iter().map(|i| i.on).eq([false, true, false]));
        assert!(matches!(click(&["Not the same"]).1, Some(Out::Skip(2))), "the last one");

        // Choices: main, left out, too few left.
        let mut i = page().items.remove(2);
        i.on = true;
        assert_eq!((i.ready(), i.main(), i.picked()), (true, Some(1), vec![1, 2]));
        i.main = Some(2);
        assert_eq!(i.main(), Some(2));
        i.versions[1].on = false;
        assert_eq!((i.ready(), i.main()), (false, Some(1)));

        // Choices stay when the list is reread.
        let mut old = page();
        old.items.remove(0);
        (old.tab, old.items[1].on, old.items[1].main, old.items[1].versions[0].on) = (1, true, Some(2), false);
        let mut new = page().keep(&old);
        new.items.remove(0);
        assert_eq!((new.tab, new.items[0].on, new.items[1].on, new.items[1].main, new.items[1].versions[0].on), (1, false, true, Some(2), false));
    }

    #[test]
    fn joining_a_group_keeps_whats_in_it() {
        let games = sample_library();
        let groups: Groups = [(4, versions::Group { main: Some(4), games: vec![3, 4] })].into();
        let p = VersionsPage::new(&games, &groups, &HashSet::new());
        let i = p.items.iter().find(|i| i.s.group == Some(4)).unwrap();
        assert_eq!(i.versions.iter().map(|v| (v.id, v.fixed)).collect::<Vec<_>>(), [(3, true), (4, true), (9, false)]);
        assert_eq!(i.main(), Some(4));
        let mut i = VersionsPage::new(&games, &groups, &HashSet::new()).items.remove(p.items.iter().position(|x| x.s.group == Some(4)).unwrap());
        (i.on, i.versions[2].on) = (true, false);
        assert!(!i.ready(), "nothing new");
    }

    #[test]
    fn group_editor() {
        let _colors = theme::COLORS.read();
        let games = sample_library();
        let groups: Groups = [(4, versions::Group { main: Some(4), games: vec![3, 4] }), (5, versions::Group { main: None, games: vec![5, 6] })].into();
        let e = GroupEditor::new(&groups, &[9, 4]);
        assert_eq!((e.group, e.main, e.games), (Some(4), Some(4), vec![3, 4, 9]));
        assert_eq!(GroupEditor::new(&groups, &[1]).games, [1]);
        let both = GroupEditor::new(&groups, &[1, 5, 4]);
        assert_eq!((both.group, both.games), (Some(4), vec![3, 4, 5, 6, 1]), "both whole groups");

        let click = |ids: &[i64], query: &str, texts: &[&str]| {
            let (mut e, mut done) = (GroupEditor { query: query.into(), ..GroupEditor::new(&groups, ids) }, None);
            let mut run = Run::new(vec2(1280.0, 900.0));
            let mut draw = |ctx: &egui::Context| done = done.take().or(editor_popup(ctx, &mut e, &games, &groups, false));
            run.frames(&mut draw);
            for t in texts {
                run.click(t, &mut draw);
                run.frames(&mut draw);
            }
            (e, done)
        };
        let (e, done) = click(&[1], "", &["Save"]);
        assert!(done.is_none() && e.games == [1], "one game isn't a group");
        let (e, done) = click(&[1], "alone again", &["Add", "Save"]);
        assert_eq!((e.games, e.main, done), (vec![1, 6], None, Some(Done::Save)));
        let (e, done) = click(&[4], "", &["Main", "Take out"]);
        assert_eq!((e.games, done), (vec![3], None));
        assert_eq!(click(&[4], "", &["Unfold"]).1, Some(Done::Unfold));
        assert_eq!(click(&[4], "", &["Cancel"]).1, Some(Done::Close));
        let (e, _) = click(&[3], "", &["Main"]);
        assert_eq!(e.main, Some(4), "the last one");
        // A game removed meanwhile.
        let mut e = GroupEditor::new(&groups, &[4]);
        (e.games, e.main) = (vec![3, 999], Some(999));
        Run::new(vec2(1280.0, 900.0)).frames(&mut |ctx| _ = editor_popup(ctx, &mut e, &games, &groups, false));
        assert_eq!((e.games, e.main), (vec![3], None));
    }
}
