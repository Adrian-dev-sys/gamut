//! Game page "Sessions" tab: one game's play sessions with a short summary.
use crate::theme::{self, CARD, CARD_HI, TEXT, TEXT_DIM};
use crate::util;
use egui::{vec2, Sense, Ui};
use gamut_core::Library;

const SHOWN: usize = 25;
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub struct GameSessions {
    pub id: i64,
    /// (start, minutes, kind), newest first; kind 1 = picked up from Steam's total, 2 = Playnite's Game Activity, 4 = Steam Deck.
    list: Vec<(i64, i64, i64)>,
    since: Option<i64>,
    show_all: bool,
}

impl GameSessions {
    pub fn load(lib: &Library, id: i64) -> Self {
        let list = lib.game_sessions(id).unwrap_or_else(|e| {
            log::warn!("sessions for game {id}: {e:#}");
            Vec::new()
        });
        Self { id, list, since: lib.stats_since().ok().flatten(), show_all: false }
    }

    pub fn count(&self) -> usize {
        self.list.len()
    }
}

pub fn section(ui: &mut Ui, s: &mut GameSessions) {
    let off = gamut_core::local;
    if s.list.is_empty() {
        let from = s.since.map(|t| format!(" since {}", util::local_date(t))).unwrap_or_default();
        let text = format!("No sessions recorded{from}. Games Gamut starts are timed; Steam play is picked up from library scans.");
        theme::card(ui, "Play sessions", |ui| ui.label(theme::note(&text)));
        return;
    }
    let total: i64 = s.list.iter().map(|x| x.1).sum();
    let longest = s.list.iter().max_by_key(|x| x.1).unwrap();
    let month_ago = gamut_core::now() - 30 * 86_400;
    let recent: i64 = s.list.iter().filter(|x| x.0 >= month_ago).map(|x| x.1).sum();
    ui.horizontal_wrapped(|ui| {
        let tile = |ui: &mut Ui, label: &str, value: &str| _ = theme::tile(ui, label, value, None);
        tile(ui, "Sessions", &s.list.len().to_string());
        tile(ui, "Recorded", &util::playtime(total));
        tile(ui, "Average", &util::playtime((total + s.list.len() as i64 / 2) / s.list.len() as i64));
        tile(ui, "Longest", &util::playtime(longest.1));
        tile(ui, "Last 30 days", &if recent > 0 { util::playtime(recent) } else { "0m".into() });
    });
    ui.add_space(8.0);
    theme::card(ui, "Play sessions", |ui| {
        let n = if s.show_all { s.list.len() } else { s.list.len().min(SHOWN) };
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, &(start, mins, kind)) in s.list[..n].iter().enumerate() {
            row(ui, off(start), mins, kind, i % 2 == 0);
        }
        if s.list.len() > SHOWN {
            ui.add_space(12.0);
            let label = if s.show_all { "Show fewer".to_string() } else { format!("Show all {}", s.list.len()) };
            if ui.button(label).clicked() {
                s.show_all = !s.show_all;
            }
        }
    });
}

/// `local` is the start in local seconds.
fn row(ui: &mut Ui, local: i64, mins: i64, kind: i64, striped: bool) {
    let steam = kind == 1;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    if resp.hovered() || striped {
        let fill = if resp.hovered() { CARD_HI() } else { CARD().lerp_to_gamma(theme::well(), 0.45) };
        ui.painter().rect_filled(rect, 6.0, crate::tint::mix_dim(fill, crate::tint::ROW));
    }
    let p = ui.painter();
    let y = rect.center().y;
    let (b, width) = (theme::body(), rect.width());
    // Columns grow with the text; the source is left out when there's no room.
    let at = |chars: f32| egui::pos2(rect.left() + 10.0 + chars * b, y);
    let font = egui::FontId::proportional;
    let weekday = DAYS[(local.div_euclid(86_400) + 3).rem_euclid(7) as usize];
    p.text(at(0.0), egui::Align2::LEFT_CENTER, format!("{weekday}  {}", util::date(local)), font(b), TEXT());
    let hm = |t: i64| format!("{:02}:{:02}", t.rem_euclid(86_400) / 3600, t.rem_euclid(3600) / 60);
    let time = if steam { format!("~{}", hm(local)) } else { format!("{} – {}", hm(local), hm(local + mins * 60)) };
    p.text(at(10.0), egui::Align2::LEFT_CENTER, time, font(b), TEXT_DIM());
    let src = match kind { 1 => "Steam", 2 => "Playnite", gamut_core::deck::KIND => "Steam Deck", _ => "Gamut" };
    if width > b * 29.0 {
        p.text(at(19.5), egui::Align2::LEFT_CENTER, src, font(b), TEXT_DIM());
    }
    let dur = if mins > 0 { util::playtime(mins) } else { "<1m".into() };
    p.text(egui::pos2(rect.right() - 10.0, y), egui::Align2::RIGHT_CENTER, dur, theme::bold(b), TEXT());
    if steam {
        resp.on_hover_text("Picked up from Steam's playtime total after the game closed; the start time is approximate.");
    }
}
