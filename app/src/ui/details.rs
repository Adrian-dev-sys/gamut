//! Parts of the game page that only need the game itself. Docs: docs/game-details.md.
use super::split_list;
use crate::theme::{self, DANGER, GOOD, TEXT, TEXT_DIM};
use crate::tint;
use crate::util;
use egui::{vec2, Align, CornerRadius, Layout, RichText, Ui};
use gamut_core::{hltb::Times, versions::Total, Game, Source};

/// Space between the two columns.
pub(super) const GAP: f32 = 24.0;
const MIN_MAIN: f32 = 360.0;

/// Widths of the info and main columns for a page `w` wide; None = too narrow, so they go below each other.
pub(super) fn columns(w: f32, pad: f32, cover_w: f32) -> Option<(f32, f32)> {
    let side = (cover_w + 60.0).max(260.0);
    let main = w - pad * 2.0 - side - GAP;
    (main >= MIN_MAIN).then_some((side, main))
}

/// The boxes under Play. `ach` is the unlocked count, such as "3 / 20".
/// `total`: of all its versions, when it has others.
pub(super) fn tiles(ui: &mut Ui, g: &Game, running: bool, ach: Option<String>, total: Option<Total>) {
    ui.horizontal_wrapped(|ui| {
        let status = match (g.source, g.installed) {
            _ if running => "Running",
            (_, false) => "Not installed",
            (Source::Steam, true) => "Installed",
            (Source::Custom, true) => "Ready",
        };
        theme::tile(ui, "Last played", &util::date(gamut_core::local(g.last_played)), None);
        match total {
            Some(t) => {
                theme::tile(ui, "This version", &util::game_time(g.playtime_min, g.last_played), None);
                theme::tile(ui, "All versions", &util::game_time(t.playtime_min, t.last_played), None);
            }
            None => _ = theme::tile(ui, "Time played", &util::game_time(g.playtime_min, g.last_played), None),
        }
        theme::tile(ui, "Added", &if g.added > 0 { util::date(gamut_core::local(g.added)) } else { "Unknown".into() }, None);
        theme::tile(ui, "Status", status, Some(if running || g.installed { GOOD() } else { TEXT_DIM() }));
        let completion = g.status().unwrap_or("Not set");
        match theme::completion_color(completion) {
            c if c == TEXT_DIM() => theme::tile(ui, "Completion", completion, Some(c)),
            c => theme::tile_lit(ui, "Completion", completion, c),
        };
        if g.source == Source::Steam || g.exe.is_some() {
            let (value, color, tip) = if g.auto_hdr {
                ("Yes", GOOD(), "Gamut turns Windows HDR on when it starts this game, and back off afterwards if it was off.")
            } else {
                ("No", TEXT_DIM(), "Gamut leaves Windows HDR as it is. The game may still support HDR.")
            };
            theme::tile(ui, "HDR on launch", value, Some(color)).on_hover_text(format!("{tip}\nChange it in Edit → Launch."));
        }
        theme::tile(ui, "Play count", &g.play_count.to_string(), None);
        if let Some(t) = ach {
            theme::tile(ui, "Achievements", &t, None);
        }
    });
}

/// Details, scores, times, install and tags. Returns a tag that was clicked.
pub(super) fn side(ui: &mut Ui, g: &Game, hltb: Option<Times>) -> Option<String> {
    let card = |ui: &mut Ui, title: &str, body: &mut dyn FnMut(&mut Ui)| {
        theme::card(ui, title, |ui| {
            ui.spacing_mut().item_spacing.y = 7.0;
            body(ui);
        });
        ui.add_space(8.0);
    };
    let source = match gamut_core::health::store(g) {
        "" => "Custom",
        s => s,
    };
    let released = g.release_date.as_deref().map(util::release);
    card(ui, "Details", &mut |ui| {
        fact(ui, "Source", source);
        if let Some(e) = g.emulator() {
            fact(ui, "Emulator", &e);
        }
        for (k, v) in [
            ("Platform", &g.platform),
            ("Developer", &g.developer),
            ("Publisher", &g.publisher),
            ("Released", &released),
            ("Genres", &g.genres),
            ("Series", &g.series),
            ("Age rating", &g.age_rating),
            ("Region", &g.region),
            ("Features", &g.features),
        ] {
            if let Some(v) = v {
                fact(ui, k, v);
            }
        }
    });
    let scores: Vec<(&str, i64)> =
        [("Critics", g.critic_score), ("Users", g.community_score), ("You", g.user_score)].into_iter().filter_map(|(k, v)| Some((k, v?))).collect();
    if !scores.is_empty() {
        card(ui, "Scores", &mut |ui| scores.iter().for_each(|(k, v)| score(ui, k, *v)));
    }
    if let Some(t) = hltb {
        let times = [("Main story", t.main), ("Main + extras", t.plus), ("Completionist", t.full)];
        card(ui, "HowLongToBeat", &mut |ui| times.iter().for_each(|(k, v)| fact(ui, k, &gamut_core::hltb::hours(*v))));
    }
    let location = g.install_dir.as_deref().filter(|d| !d.contains('{')).or(g.exe.as_deref());
    let display = g.display_mode();
    if g.install_size.is_some() || g.steam_appid().is_some() || location.is_some() || display.is_some() {
        card(ui, "Install", &mut |ui| {
            if let Some(m) = &display {
                fact(ui, "Display", &m.describe());
            }
            if let Some(b) = g.install_size {
                fact(ui, "Size", &gamut_core::format_size(b));
            }
            if let Some(a) = g.steam_appid() {
                fact(ui, "Steam ID", &a.to_string());
            }
            if let Some(d) = location {
                ui.label(RichText::new("Location").color(TEXT_DIM()));
                ui.add(egui::Label::new(RichText::new(d).color(TEXT())).truncate()); // egui shows the full text on hover when it's cut.
            }
        });
    }
    let mut pick = None;
    if g.tags.is_some() {
        card(ui, "Tags", &mut |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for t in split_list(&g.tags) {
                    let b = egui::Button::new(RichText::new(t).size(theme::body() - 1.0)).corner_radius(CornerRadius::same(10));
                    if ui.add(b).on_hover_text("Show games with this tag").clicked() {
                        pick = Some(t.to_string());
                    }
                }
            });
        });
    }
    pick
}

/// For scores out of 100: green from 75, yellow from 50, red below.
pub(crate) fn score_color(score: i64) -> egui::Color32 {
    match score {
        75.. => GOOD(),
        50.. => crate::achievements::GOLD,
        _ => DANGER(),
    }
}

/// Like `fact`, with the label centered next to a badge.
fn score(ui: &mut Ui, k: &str, v: i64) {
    ui.spacing_mut().interact_size.y = theme::body() * 1.8;
    ui.horizontal(|ui| {
        let left = ui.cursor().left();
        ui.label(RichText::new(k).color(TEXT_DIM()));
        let x = left + theme::body() * 7.0 + ui.spacing().item_spacing.x;
        ui.add_space((x - ui.cursor().left()).max(0.0));
        tint::badge(ui, &v.to_string(), score_color(v));
    });
}

/// Dim label on the left, value (wrapping) on the right.
fn fact(ui: &mut Ui, k: &str, v: &str) {
    let label_w = theme::body() * 7.0;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(label_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(label_w);
            ui.label(RichText::new(k).color(TEXT_DIM()));
        });
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 0.0), Layout::top_down(Align::Min), |ui| {
            ui.add(egui::Label::new(RichText::new(v).color(TEXT())).wrap());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_stack_when_narrow() {
        assert_eq!(columns(1728.0, 28.0, 190.0), Some((260.0, 1388.0)));
        assert_eq!(columns(600.0, 18.0, 120.0), None);
        let (side, main) = columns(720.0, 18.0, 120.0).unwrap();
        assert_eq!(side + main + GAP + 36.0, 720.0);
    }

    #[test]
    fn played_games_without_minutes_dont_say_never_played() {
        let mut run = crate::dialog::testing::Run::new(egui::vec2(900.0, 300.0));
        let mut values = |min, last_played, total: Option<Total>| {
            let g = Game { playtime_min: min, last_played, ..Game::new_custom("Game".into(), None) };
            let mut draw = |ctx: &egui::Context| {
                egui::Area::new(egui::Id::unique("tiles")).fixed_pos(egui::Pos2::ZERO).show(ctx, |ui| {
                    ui.set_width(880.0);
                    tiles(ui, &g, false, None, total)
                });
            };
            run.frames(&mut draw);
            let texts = run.texts();
            ["None recorded", "Never played", "2h 5m"].map(|want| texts.iter().filter(|(t, _)| t == want).count())
        };
        let total = |playtime_min, last_played| Some(Total { playtime_min, last_played, ..Default::default() });
        assert_eq!(values(0, 1_700_000_000, None), [1, 0, 0]);
        assert_eq!(values(0, 0, None), [0, 1, 0]);
        assert_eq!(values(125, 1_700_000_000, None), [0, 0, 1]);
        assert_eq!(values(0, 1_700_000_000, total(0, 1_700_000_000)), [2, 0, 0]);
        // Only another version was played.
        assert_eq!(values(0, 0, total(125, 1_700_000_000)), [0, 1, 1]);
    }

    #[test]
    fn score_colors() {
        let got = [0, 49, 50, 74, 75, 100].map(score_color);
        let yellow = crate::achievements::GOLD;
        assert_eq!(got, [DANGER(), DANGER(), yellow, yellow, GOOD(), GOOD()]);
    }

    #[test]
    fn draws_at_every_width() {
        let ctx = egui::Context::default();
        let mut g = Game::new_custom("A game".into(), Some("C:\\Games\\A very long folder name\\game.exe".into()));
        g.genres = Some("Adventure, Role-playing (RPG), Hack and slash/Beat 'em up".into());
        (g.tags, g.critic_score, g.install_size) = (Some("One, Two, A longer tag".into()), Some(90), Some(1 << 33));
        for w in [160.0, 260.0, 400.0] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 2000.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut draw = || {
                    tiles(ui, &g, false, Some("1 / 2".into()), Some(Total::default()));
                    assert_eq!(side(ui, &g, Some(Times { id: 1, main: 3600, ..Default::default() })), None);
                };
                draw();
                tint::scoped(egui::Color32::RED, 0.5, draw);
            });
            out.textures_delta.clear();
        }
    }
}
