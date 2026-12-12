//! Achievements section on the details page, drawn from the library's cache.
use crate::theme::{self, ACCENT, ACCENT_2, CARD, GOOD, TEXT, TEXT_DIM};
use crate::dialog;
use crate::tint;
use egui::{vec2, Color32, RichText, Sense, Ui};
use gamut_core::achievements::{Achievement, State, PRIVATE};
use gamut_core::stores::{achievements::Access, Store};
use gamut_core::Library;

/// Cached achievements of the game on screen.
pub struct GameAch {
    pub id: i64,
    pub list: Vec<Achievement>,
    pub state: Option<State>,
    pub show_all: bool,
}

impl GameAch {
    pub fn load(lib: &Library, id: i64) -> Self {
        GameAch {
            id,
            list: lib.achievements(id).unwrap_or_default(),
            state: lib.achievement_state(id).ok().flatten(),
            show_all: false,
        }
    }

    /// Never fetched, last fetch failed, or it's over 6 hours old.
    pub fn stale(&self) -> bool {
        self.state.as_ref().is_none_or(|s| s.error.is_some() || s.fetched < gamut_core::now() - 6 * 3600)
    }

    pub fn unlocked(&self) -> usize {
        self.list.iter().filter(|a| a.unlocked > 0).count()
    }
}

const SHOWN: usize = 10;
pub const RARE: f32 = 10.0;
pub const GOLD: Color32 = Color32::from_rgb(232, 186, 82);

/// "12 / 50" for the header tile; None when there's nothing to show.
pub fn tile(a: &GameAch) -> Option<String> {
    (!a.list.is_empty()).then(|| format!("{} / {}", a.unlocked(), a.list.len()))
}

/// Where a game's achievements come from, as far as the details page needs to know.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Steam { has_key: bool },
    /// Steam emulator files on disk (GSE, CODEX, RUNE…), names from Steam.
    Local { has_key: bool },
    /// RetroAchievements game id as stored on the game (see `retro::NOT_FOUND` / `UNSUPPORTED`).
    Retro { ra_id: Option<i64> },
    /// The store the game is linked to (GOG, Xbox or PlayStation).
    Store { store: Store, access: Access },
}

/// The store a game's achievements come from, if any, and whether it's signed in. Reads the library and a small file.
pub fn store_of(lib: &Library, id: i64, data: &std::path::Path) -> Option<(Store, Access)> {
    let store = lib.store_achievement_games(Some(id)).ok()?.pop()?.store;
    Some((store, gamut_core::stores::achievements::access(store, data)))
}

pub fn trophy_color(trophy: &str) -> Color32 {
    match trophy {
        "platinum" => Color32::from_rgb(158, 190, 232),
        "gold" => GOLD,
        "silver" => Color32::from_rgb(190, 194, 200),
        _ => Color32::from_rgb(200, 138, 92),
    }
}

/// "Gold" for "gold".
pub(crate) fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

impl Source {
    /// Which source a game uses; None when it has none (or RA isn't set up).
    pub fn of(g: &gamut_core::Game, cfg: &gamut_core::Config, local: bool, store: Option<(Store, Access)>) -> Option<Source> {
        use gamut_core::{retro, Source as S};
        if local {
            return Some(Source::Local { has_key: !cfg.steam_api_key.trim().is_empty() });
        }
        if let Some((store, access)) = store {
            return Some(Source::Store { store, access });
        }
        match g.source {
            S::Steam if g.steam_appid().is_some() => Some(Source::Steam { has_key: !cfg.steam_api_key.trim().is_empty() }),
            S::Custom if !cfg.ra_user.trim().is_empty() && !cfg.ra_api_key.trim().is_empty() && g.platform.is_some() => {
                (g.ra_id != Some(retro::UNSUPPORTED)).then_some(Source::Retro { ra_id: g.ra_id })
            }
            _ => None,
        }
    }
}

/// Something the section asks the page to do.
pub enum Ask {
    PickRetroGame,
}

pub fn section(ui: &mut Ui, a: &mut GameAch, src: Source, busy: bool) -> Option<Ask> {
    let ask = theme::card(ui, "Achievements", |ui| summary(ui, a, src, busy));
    if !a.list.is_empty() && !matches!(src, Source::Retro { ra_id: Some(..=0) }) {
        ui.add_space(8.0);
        list(ui, a);
    }
    ask
}

/// How many are unlocked, or why there are none.
fn summary(ui: &mut Ui, a: &GameAch, src: Source, busy: bool) -> Option<Ask> {
    let note = |ui: &mut Ui, t: &str| {
        ui.add(egui::Label::new(RichText::new(t).color(TEXT_DIM())).wrap());
    };
    let spinner = |ui: &mut Ui, t: &str| {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0));
            ui.label(RichText::new(t).color(TEXT_DIM()));
        });
    };
    let mut ask = None;
    if let Source::Retro { ra_id: Some(r) } = src {
        if r <= 0 || !a.list.is_empty() {
            ui.horizontal(|ui| {
                if r > 0 {
                    ui.hyperlink_to(RichText::new("RetroAchievements"), format!("https://retroachievements.org/game/{r}"));
                } else {
                    note(ui, "Not found on RetroAchievements.");
                }
                let label = if r > 0 { "Wrong game?" } else { "Pick the game…" };
                if ui.button(label).clicked() {
                    ask = Some(Ask::PickRetroGame);
                }
            });
            ui.add_space(8.0);
        }
        if r <= 0 {
            return ask;
        }
    }
    if a.list.is_empty() {
        let err = a.state.as_ref().and_then(|s| s.error.as_deref());
        let lookup = "Looking this game up on RetroAchievements…";
        match (src, err) {
            (Source::Steam { has_key: false } | Source::Local { has_key: false }, _) => note(ui, "Add a Steam Web API key in Settings to see achievements."),
            (Source::Retro { ra_id: None }, _) if busy => spinner(ui, lookup),
            (Source::Store { store, access: Access::SignedOut }, _) => {
                note(ui, &format!("Sign in to {} in Settings → Stores to see achievements.", store.name()))
            }
            (Source::Store { store, access: Access::Expired }, _) => {
                note(ui, &format!("Your {} sign-in expired. Sign in again in Settings → Stores.", store.name()))
            }
            _ if busy => spinner(ui, "Loading achievements…"),
            (_, Some(PRIVATE)) => note(
                ui,
                "Steam didn't share achievements for this game. Either this account doesn't own it, or your profile's Game details aren't Public.",
            ),
            (_, Some(e)) => note(ui, &format!("Couldn't load achievements: {e}")),
            (Source::Retro { ra_id: None }, _) => spinner(ui, lookup),
            _ if a.state.is_none() => spinner(ui, "Loading achievements…"),
            // Sony can also send nothing for games the account never started.
            (Source::Store { store: Store::PlayStation, .. }, _) => note(ui, "Your account has no trophy list for this game."),
            _ => note(ui, "This game has no achievements."),
        }
        return ask;
    }

    let (done, total) = (a.unlocked(), a.list.len());
    let pct = done as f32 / total as f32;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{done} of {total} unlocked")).font(theme::bold(theme::body() + 2.0)).color(TEXT()));
        ui.label(RichText::new(format!("{:.0}%", pct * 100.0)).size(theme::body() + 2.0).color(if done == total { GOLD } else { TEXT_DIM() }));
        for t in ["platinum", "gold", "silver", "bronze"] {
            let n = a.list.iter().filter(|x| x.unlocked > 0 && x.trophy == t).count();
            if n > 0 {
                ui.label(RichText::new(format!("{n} {t}")).color(trophy_color(t)));
            }
        }
        if busy {
            ui.add(egui::Spinner::new().size(13.0));
        }
    });
    ui.add_space(6.0);
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    ui.painter().rect_filled(bar, 4.0, theme::well());
    let mut fill = bar;
    fill.set_width(bar.width() * pct);
    if done == total {
        ui.painter().rect_filled(fill, 4.0, GOLD);
    } else {
        ui.painter().rect_filled(fill, 4.0, ACCENT_2());
        ui.painter().add(tint::fade(ui.ctx(), fill, 4, ACCENT(), false));
    }
    ask
}

fn list(ui: &mut Ui, a: &mut GameAch) {
    theme::raised_widgets(ui);
    let total = a.list.len();
    // Newest unlocks first, then locked ones from most to least common.
    let mut order: Vec<&Achievement> = a.list.iter().collect();
    order.sort_by(|x, y| match (x.unlocked > 0, y.unlocked > 0) {
        (true, true) => y.unlocked.cmp(&x.unlocked),
        (false, false) => y.percent.unwrap_or(0.0).total_cmp(&x.percent.unwrap_or(0.0)),
        (u, _) => if u { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater },
    });
    let n = if a.show_all { order.len() } else { order.len().min(SHOWN) };
    let w = ui.available_width();
    let cols = if w > 760.0 { 2 } else { 1 };
    let gap = 12.0;
    let cell_w = (w - gap * (cols - 1) as f32) / cols as f32;
    for row in order[..n].chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for x in row {
                card(ui, x, cell_w);
            }
        });
        ui.add_space(4.0);
    }
    if order.len() > SHOWN {
        let label = if a.show_all { "Show fewer".to_string() } else { format!("Show all {total}") };
        if ui.button(label).clicked() {
            a.show_all = !a.show_all;
        }
    }
}

/// The unlock's date; 1 = unlocked at an unknown time.
pub fn unlock_date(t: i64) -> String {
    if t == 1 { "Unlocked".into() } else { crate::util::date(gamut_core::local(t)) }
}

/// Mipmapped filtering so badges scaled to a non-native size stay smooth.
pub const ICON_TEX: egui::TextureOptions =
    egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));

/// Some icons are only 64 px, so they'd look blurry much larger.
const ICON: f32 = 80.0;

fn card(ui: &mut Ui, a: &Achievement, w: f32) {
    let open = a.unlocked > 0;
    let veiled = a.hidden && !open;
    // Unlocked ones stand out more.
    let bg = tint::mix(if open { theme::CARD_HI() } else { CARD() }, tint::ITEM);
    let ink = |c| tint::ink(c, bg);
    let r = theme::item()
        .fill(bg)
        .inner_margin(egui::Margin::same(9))
        .show(ui, |ui| {
            ui.set_width(w - 20.0);
            ui.set_min_height(ICON + 4.0);
            ui.horizontal_top(|ui| {
                let icon = if open || a.icon_locked.is_empty() { &a.icon } else { &a.icon_locked };
                let size = vec2(ICON, ICON);
                if icon.starts_with("http") {
                    // Locked ones in greyscale, also the store's own (some are only dimmed or in color).
                    let uri = if open { icon.clone() } else { format!("{}{icon}", crate::gray::PREFIX) };
                    crate::page_images::keep(ui.ctx(), "game", &uri);
                    let img = egui::Image::new(uri)
                        .corner_radius(6)
                        .texture_options(ICON_TEX)
                        .fit_to_exact_size(size);
                    ui.add(if open || !a.icon_locked.is_empty() { img } else { img.tint(Color32::from_gray(150)) });
                } else {
                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                    ui.painter().rect_filled(r, 4.0, theme::well());
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let name = if veiled { "Hidden achievement" } else { &a.name };
                    let color = if open { TEXT() } else { ink(TEXT_DIM()) };
                    ui.add(egui::Label::new(RichText::new(name).font(theme::bold(theme::body())).color(color)).truncate());
                    let desc = if veiled { "Hover to reveal" } else { &a.description };
                    if !desc.is_empty() {
                        ui.add(egui::Label::new(RichText::new(desc).size(theme::body() - 1.0).color(ink(TEXT_DIM()))).wrap());
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.style_mut().override_font_id = Some(egui::FontId::proportional(theme::body() - 1.5));
                        if !a.trophy.is_empty() {
                            ui.label(RichText::new(capital(&a.trophy)).color(ink(trophy_color(&a.trophy))));
                        }
                        if open {
                            ui.label(RichText::new(unlock_date(a.unlocked)).color(ink(GOOD())));
                        }
                        if a.points > 0 {
                            ui.label(RichText::new(format!("{} pts", a.points)).color(ink(TEXT_DIM())));
                        }
                        if let Some(p) = a.percent {
                            let rare = p < RARE;
                            let t = format!("{}{p:.1}% of players", if rare { "Rare · " } else { "" });
                            ui.label(RichText::new(t).color(ink(if rare { GOLD } else { TEXT_DIM() })));
                        }
                    });
                });
            });
        });
    if veiled {
        let text = if a.description.is_empty() { a.name.clone() } else { format!("{}\n{}", a.name, a.description) };
        r.response.on_hover_text(text);
    }
}

/// Dialog to choose a game's RetroAchievements entry by hand, from its system's game list.
pub struct RetroPick {
    pub game_id: i64,
    name: String,
    query: String,
    list: Option<Result<Vec<(i64, String)>, String>>,
    rx: crossbeam_channel::Receiver<Result<Vec<(i64, String)>, String>>,
}

pub enum PickOutcome {
    Open,
    Closed,
    Picked(i64, i64),
}

impl RetroPick {
    pub fn open(g: &gamut_core::Game, cfg: &gamut_core::Config, cache: std::path::PathBuf, ctx: &egui::Context) -> Self {
        use gamut_core::retro;
        let (tx, rx) = crossbeam_channel::bounded(1);
        let (key, platform, ctx) = (cfg.ra_api_key.trim().to_string(), g.platform.clone().unwrap_or_default(), ctx.clone());
        std::thread::spawn(move || {
            let r = retro::consoles(&key, &cache).and_then(|c| {
                let id = retro::console_for(&platform, &c)
                    .ok_or_else(|| anyhow::anyhow!("RetroAchievements doesn't support {platform}"))?;
                retro::games(&key, id, &cache)
            });
            let _ = tx.send(r.map_err(|e| format!("{e:#}")));
            ctx.request_repaint();
        });
        RetroPick { game_id: g.id, name: g.name.clone(), query: g.name.clone(), list: None, rx }
    }

    #[cfg(test)]
    fn sample(list: Option<Result<Vec<(i64, String)>, String>>) -> Self {
        RetroPick { game_id: 1, name: crate::dialog::testing::LONG.into(), query: String::new(), list, rx: crossbeam_channel::never() }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> PickOutcome {
        if let Ok(r) = self.rx.try_recv() {
            self.list = Some(r);
        }
        let (mut open, mut picked) = (true, None);
        let size = dialog::Size::Full(vec2(620.0, 620.0));
        dialog::show(ctx, "Pick RetroAchievements game", "Pick RetroAchievements game", size, true, &mut open, |ui| {
            dialog::bar(ui, |ui| {
                ui.label(theme::note(&format!("Which RetroAchievements game is \"{}\"?", self.name)));
                let w = ui.available_width();
                crate::editor::field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search").desired_width(w)));
                match &self.list {
                    None => _ = ui.add(egui::Spinner::new()),
                    Some(Err(e)) => _ = ui.label(RichText::new(e).color(theme::DANGER_TEXT())),
                    Some(Ok(_)) => {}
                }
            });
            let Some(Ok(list)) = &self.list else { return };
            let words: Vec<String> = gamut_core::retro::title_key(&self.query).split(' ').map(str::to_string).collect();
            let hits: Vec<&(i64, String)> = list
                .iter()
                .filter(|(_, t)| {
                    let k = gamut_core::retro::title_key(t);
                    words.iter().all(|w| k.contains(w.as_str()))
                })
                .collect();
            if hits.is_empty() {
                dialog::bar(ui, |ui| ui.label(theme::note("No games match.")));
                return;
            }
            ui.add_space(10.0);
            let h = theme::body() * 1.4 + 10.0;
            ui.spacing_mut().item_spacing.y = 2.0;
            dialog::area(ui, "ra_list", false).auto_shrink([false, false]).show_rows(ui, h, hits.len(), |ui, rows| {
                for (id, title) in &hits[rows] {
                    ui.horizontal(|ui| {
                        ui.add_space(dialog::PAD);
                        let size = vec2(ui.available_width() - dialog::PAD, h);
                        ui.spacing_mut().interact_size.y = h;
                        let text = (RichText::new(title.as_str()), egui::Atom::grow());
                        if ui.add_sized(size, egui::Button::selectable(false, text).gap(0.0).truncate()).clicked() {
                            picked = Some(*id);
                        }
                    });
                }
                dialog::follow_focus(ui);
            });
        });
        match (picked, open) {
            (Some(ra), _) => PickOutcome::Picked(self.game_id, ra),
            (None, false) => PickOutcome::Closed,
            _ => PickOutcome::Open,
        }
    }
}

#[cfg(test)]
pub fn samples() -> crate::dialog::testing::Samples {
    let list = (0..500).map(|i| (i, if i % 5 == 0 { crate::dialog::testing::LONG.into() } else { format!("Game {i}") })).collect();
    let error = "The server said no, and then it went on to explain at length why it said no, which has to wrap";
    let sample = |list| {
        let mut p = RetroPick::sample(list);
        Box::new(move |ctx: &egui::Context| _ = p.show(ctx)) as Box<dyn FnMut(&egui::Context)>
    };
    let id = || "Pick RetroAchievements game".to_string();
    vec![("ra", id(), sample(Some(Ok(list)))), ("ra error", id(), sample(Some(Err(error.into())))), ("ra loading", id(), sample(None))]
}

#[cfg(test)]
mod pick_tests {
    use super::*;

    #[test]
    fn picks_the_clicked_game() {
        let _colors = theme::COLORS.read();
        let mut p = RetroPick::sample(Some(Ok((0..500).map(|i| (i + 1000, format!("Game {i}"))).collect())));
        let mut got = None;
        let mut run = crate::dialog::testing::Run::new(vec2(1280.0, 720.0));
        let mut draw = |ctx: &egui::Context| {
            if let PickOutcome::Picked(game, ra) = p.show(ctx) {
                got = Some((game, ra));
            }
        };
        run.frames(&mut draw);
        run.click("Game 7", &mut draw);
        assert_eq!(got, Some((1, 1007)));
    }
}
