//! "Status" lines in Settings: each service's key is checked live, shortly after it changes.
use crate::theme::{DANGER, GOOD, TEXT_DIM};
use egui::{RichText, Ui};
use gamut_core::Config;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
enum Check {
    #[default]
    NotSet,
    Checking,
    Ok(String),
    Err(String),
}

pub const STEAM: usize = 0;
pub const SGDB: usize = 1;
pub const RETRO: usize = 2;
pub const IGDB: usize = 3;
const N: usize = 4;

#[derive(Default)]
pub struct KeyChecks {
    state: Arc<Mutex<[Check; N]>>,
    /// Bumped per check; a thread writes its result only while its round is still the latest.
    round: Arc<Mutex<[u64; N]>>,
    /// Values last checked, and the values seen last frame with when they changed.
    checked: [String; N],
    seen: [(String, f64); N],
}

fn values(c: &Config, i: usize) -> String {
    match i {
        STEAM => format!("{}\n{}", c.steam_api_key.trim(), c.steam_id.trim()),
        SGDB => c.steamgriddb_key.trim().to_string(),
        IGDB => format!("{}\n{}", c.igdb_client_id.trim(), c.igdb_client_secret.trim()),
        _ => format!("{}\n{}", c.ra_user.trim(), c.ra_api_key.trim()),
    }
}

/// The dot before a status.
pub fn dot(ui: &mut Ui, color: egui::Color32) {
    ui.label(RichText::new("● ").color(color));
}

impl KeyChecks {
    /// Starts checks for keys that changed and then sat still for a second (immediately on first open).
    pub fn update(&mut self, c: &Config, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        for i in 0..N {
            let v = values(c, i);
            if self.seen[i].0 != v {
                let first = self.checked[i].is_empty() && self.seen[i].0.is_empty();
                self.seen[i] = (v.clone(), if first { f64::MIN } else { now });
            }
            if v == self.checked[i] || now - self.seen[i].1 < 1.0 {
                if v != self.checked[i] {
                    ctx.request_repaint_after(std::time::Duration::from_millis(300));
                }
                continue;
            }
            self.checked[i] = v;
            let empty = match i {
                STEAM => c.steam_api_key.trim().is_empty(),
                SGDB => c.steamgriddb_key.trim().is_empty(),
                IGDB => !gamut_core::igdb::configured(c),
                _ => c.ra_user.trim().is_empty() || c.ra_api_key.trim().is_empty(),
            };
            if empty {
                self.state.lock().unwrap()[i] = Check::NotSet;
                self.round.lock().unwrap()[i] += 1;
                continue;
            }
            self.state.lock().unwrap()[i] = Check::Checking;
            let mine = {
                let mut r = self.round.lock().unwrap();
                r[i] += 1;
                r[i]
            };
            let (state, round, c, ctx) = (self.state.clone(), self.round.clone(), c.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = match i {
                    STEAM => gamut_core::status::steam(&c),
                    SGDB => gamut_core::status::steamgriddb(&c.steamgriddb_key),
                    IGDB => gamut_core::igdb::check(&c),
                    _ => gamut_core::status::retro(&c.ra_user, &c.ra_api_key),
                };
                // A newer check may have started meanwhile; only the latest values' result counts.
                let mut s = state.lock().unwrap();
                if round.lock().unwrap()[i] == mine {
                    s[i] = match r {
                        Ok(m) => Check::Ok(m),
                        Err(e) => Check::Err(format!("{e:#}")),
                    };
                }
                ctx.request_repaint();
            });
        }
    }

    /// Forgets results so the next open checks again.
    pub fn reset(&mut self) {
        *self = KeyChecks::default();
    }

    /// What the last check found.
    pub fn status(&self, ui: &mut Ui, i: usize) {
        let s = self.state.lock().unwrap()[i].clone();
        // Long errors wrap, so not in a row of its own.
        match s {
            Check::NotSet => {
                ui.label(RichText::new("○ Not set").color(TEXT_DIM()));
            }
            Check::Checking => {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new("Checking…").color(TEXT_DIM()));
            }
            Check::Ok(m) => {
                dot(ui, GOOD());
                ui.label(m);
            }
            Check::Err(m) => {
                dot(ui, DANGER());
                ui.add(egui::Label::new(RichText::new(m).color(crate::theme::DANGER_TEXT())).wrap());
            }
        }
    }

    /// One of each, with a long error.
    #[cfg(test)]
    pub fn sample() -> Self {
        let error = "The server said no, and then it went on to explain at length why it said no, which is a long story that keeps going";
        let state = [Check::Ok("Signed in, profile public".into()), Check::Err(error.into()), Check::Checking, Check::NotSet];
        KeyChecks { state: Arc::new(Mutex::new(state)), ..Default::default() }
    }
}
