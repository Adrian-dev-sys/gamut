//! A game's save folder backups, and restoring one (asks first).
use super::*;
use crate::dialog::{self, Look};
use gamut_core::saves::{self, Entry};

pub struct SaveBackups {
    id: i64,
    name: String,
    dir: std::path::PathBuf,
    list: Vec<Entry>,
    /// The backup asked about.
    confirm: Option<usize>,
    busy: Option<Receiver<anyhow::Result<()>>>,
}

/// Local date and time.
fn when(at: u64) -> String {
    let t = (at / 1000) as i64 + gamut_core::utc_offset();
    let s = t.rem_euclid(86_400);
    format!("{} {:02}:{:02}", util::date(t), s / 3600, s / 60 % 60)
}

fn label(e: &Entry) -> String {
    let what = match e.label.as_str() {
        "before" => "Before playing",
        "after" => "After playing",
        "before-restore" => "Before a restore",
        l => l,
    };
    format!("{} · {what} · {:.1} MB", when(e.at), e.bytes as f64 / 1048576.0)
}

impl SaveBackups {
    pub fn new(paths: &gamut_core::Paths, g: &Game) -> Option<Self> {
        let dir = std::path::PathBuf::from(g.save_dir.as_deref()?);
        Some(SaveBackups { id: g.id, name: g.name.clone(), dir, list: saves::list(paths, g.id), confirm: None, busy: None })
    }

    /// The list; returns the backup whose Restore was clicked.
    fn ui(&self, ui: &mut Ui) -> Option<usize> {
        let mut out = None;
        ui.add_space(6.0);
        if self.list.is_empty() {
            ui.label(theme::note("No backups yet. Turn them on in Settings → General; they're made when the game starts and exits."));
        }
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for (i, e) in self.list.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.busy.is_none(), egui::Button::new("Restore")).clicked() {
                        out = Some(i);
                    }
                    ui.label(label(e));
                });
            }
        });
        out
    }
}

impl GamutApp {
    pub(super) fn save_backups_window(&mut self, ctx: &egui::Context) {
        let running = self.running();
        let Some(d) = self.save_backups.as_mut() else { return };
        if let Some(r) = d.busy.as_ref().and_then(|rx| rx.try_recv().ok()) {
            d.busy = None;
            match r {
                Ok(()) => self.toasts.success(format!("Restored the saves of {}.", d.name)),
                Err(e) => self.toasts.error(format!("Couldn't restore the saves: {e:#}")),
            }
            d.list = saves::list(&self.paths, d.id);
        }
        if let Some(i) = d.confirm {
            let Some(e) = d.list.get(i) else {
                d.confirm = None;
                return;
            };
            let text = format!("Put back the saves of {} from {}?", d.name, when(e.at));
            let note = format!("What's in {} now is backed up first, then replaced by this backup.", d.dir.display());
            let a = dialog::ask(ctx, "restore_saves", "Restore saves", true, &text, &note, |_| {}, &[("Restore", Look::Danger, ""), ("Cancel", Look::Plain, "")]);
            if a.clicked == Some(0) {
                if running.contains(&d.id) {
                    self.toasts.error(format!("Close {} first.", d.name));
                } else {
                    let (tx, rx) = unbounded();
                    let (paths, id, dir, zip, s, ctx2) = (self.paths.clone(), d.id, d.dir.clone(), e.path.clone(), self.cfg.read().unwrap().saves.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(saves::restore(&paths, id, &dir, &zip, &s));
                        ctx2.request_repaint();
                    });
                    d.busy = Some(rx);
                }
            }
            if a.clicked.is_some() || a.closed {
                d.confirm = None;
            }
            return;
        }
        let mut pick = None;
        let title = format!("Save backups: {}", d.name);
        let a = dialog::ask(ctx, "save_backups", &title, false, &d.dir.display().to_string(), "", |ui| pick = d.ui(ui), &[("Open folder", Look::Plain, ""), ("Close", Look::Main, "")]);
        if pick.is_some() {
            d.confirm = pick;
        }
        if a.clicked == Some(0) {
            let _ = open::that_detached(saves::dir(&self.paths, d.id));
        }
        if a.clicked == Some(1) || a.closed {
            self.save_backups = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_say_when_and_why() {
        let e = Entry { path: "x.zip".into(), at: 1_700_000_000_000, label: "before".into(), bytes: 3 << 20 };
        let l = label(&e);
        assert!(l.contains("Before playing") && l.ends_with("3.0 MB"), "{l}");
    }
}
