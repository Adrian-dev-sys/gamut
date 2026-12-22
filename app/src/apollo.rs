//! Keeps Apollo's app list in line with the library (see `gamut_core::apollo`). One thread: a minute after
//! start, then every 5 minutes when the list would change, and right away on Sync now / Remove.
use crate::workers::Event;
use crossbeam_channel::{Receiver, Sender};
use egui::Context;
use gamut_core::apollo::{self, Client, Want};
use gamut_core::config::Config;
use gamut_core::db::Library;
use gamut_core::Paths;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

const FIRST: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kick {
    Sync,
    /// Takes Gamut's apps out of Apollo.
    Remove,
}

pub fn start(paths: Paths, cfg: Arc<RwLock<Config>>, status: Arc<Mutex<String>>, tx: Sender<Event>, ctx: Context) -> Sender<Kick> {
    let (kick, rx) = crossbeam_channel::unbounded();
    std::thread::spawn(move || run(&paths, &cfg, &status, &tx, &ctx, &rx));
    kick
}

fn run(paths: &Paths, cfg: &RwLock<Config>, status: &Mutex<String>, tx: &Sender<Event>, ctx: &Context, rx: &Receiver<Kick>) {
    // What Apollo was last brought in line with; None after a failure or a settings change.
    let mut done: Option<(apollo::Settings, Vec<Want>)> = None;
    let mut wait = FIRST;
    // A Remove that waits for the stream to end.
    let mut removing = false;
    loop {
        let kick = match rx.recv_timeout(wait) {
            Ok(k) => Some(k),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
            Err(_) => return,
        };
        wait = EVERY;
        let s = cfg.read().unwrap().apollo.clone();
        removing = remove_now(kick, removing, s.enabled);
        if !s.enabled && !removing {
            continue;
        }
        let want = if removing { Ok(Vec::new()) } else { wanted(paths, &s) };
        let r = want.and_then(|want| {
            if kick.is_none() && done.as_ref().is_some_and(|d| d.0 == s && d.1 == want) {
                return Ok(None);
            }
            let report = apollo::sync(&mut Client::new(paths, &s), paths, &want)?;
            done = (!report.streaming).then_some((s.clone(), want));
            Ok(Some(report))
        });
        let text = match &r {
            Ok(None) => continue,
            Ok(Some(rep)) => rep.describe(),
            Err(e) => {
                done = None;
                log::info!("apollo: {e:#}");
                format!("{e:#}")
            }
        };
        // Still to do while Apollo streams, or when a later try failed.
        let waited = removing && kick.is_none();
        removing &= r.as_ref().map_or(waited, |rep| rep.as_ref().is_some_and(|rep| rep.streaming));
        *status.lock().unwrap() = text.clone();
        if kick.is_some() || waited && !removing {
            let _ = tx.send(if r.is_ok() { Event::Info(format!("Apollo: {text}")) } else { Event::Error(format!("Apollo: {text}")) });
        }
        ctx.request_repaint();
    }
}

/// Whether this pass takes Gamut's apps out: just asked for, or still waiting and Apollo sync wasn't turned on again.
fn remove_now(kick: Option<Kick>, waiting: bool, enabled: bool) -> bool {
    kick == Some(Kick::Remove) || waiting && kick.is_none() && !enabled
}

fn wanted(paths: &Paths, s: &apollo::Settings) -> anyhow::Result<Vec<Want>> {
    let lib = Library::open(&paths.db)?;
    let games = lib.all()?;
    Ok(apollo::wants(paths, &apollo::games(&games, &lib.versions()?, s.favorites)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_remove_is_tried_again() {
        assert!(remove_now(Some(Kick::Remove), false, false));
        assert!(remove_now(None, true, false), "the stream may have ended");
        assert!(!remove_now(None, false, false));
        // Turned on again meanwhile.
        assert!(!remove_now(Some(Kick::Sync), true, true));
        assert!(!remove_now(None, true, true));
    }
}
