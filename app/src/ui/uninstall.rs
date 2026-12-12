//! Uninstall: Steam's dialog for Steam games, a confirmed Windows uninstaller for others.
use super::*;
use gamut_core::uninstall::{self, Uninstaller};

/// Whether the menu offers Uninstall. No disk access (drawn every frame; a sleeping drive would freeze the UI):
/// the folder and registry are only read on click.
pub(super) fn offered(g: &Game) -> bool {
    match g.source {
        Source::Steam => g.installed,
        _ => g.rom().is_none() && g.folder().is_some(),
    }
}

impl GamutApp {
    pub(super) fn uninstall(&mut self, id: i64) -> anyhow::Result<()> {
        let Some(g) = self.game(id).cloned() else { return Ok(()) };
        // An exe several games start is an emulator or launcher: its uninstaller isn't this game's.
        let shared = |e: &str| self.games.iter().filter(|o| o.exe.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(e))).count() > 1;
        if g.source != Source::Steam && g.install_dir.is_none() && g.exe.as_deref().is_some_and(shared) {
            anyhow::bail!("{} starts through a program other games use too, so Gamut won't uninstall it; set its install folder in Edit first.", g.name);
        }
        match uninstall::find(&g) {
            Some(u @ Uninstaller::Steam(_)) => {
                uninstall::run(&u)?;
                self.toasts.info(format!("Steam will ask to confirm uninstalling {}.", g.name));
            }
            Some(u) => self.confirm_uninstall = Some((id, u, false)),
            None => anyhow::bail!("Windows lists no uninstaller for {}'s folder; delete the folder yourself (Open install folder).", g.name),
        }
        Ok(())
    }

    pub(super) fn uninstall_window(&mut self, ctx: &egui::Context) {
        let Some((id, u, mut remove)) = self.confirm_uninstall.clone() else { return };
        let Uninstaller::App { name: app, command } = &u else { return };
        let name = self.game(id).map(|g| g.name.clone()).unwrap_or_default();
        let text = format!("Uninstall \"{name}\"?");
        let note = format!("This runs \"{app}\"'s uninstaller from Windows' installed apps:\n{command}");
        let extra = |ui: &mut Ui| _ = ui.checkbox(&mut remove, "Also remove it from the library");
        let a = dialog::ask(ctx, "Uninstall game", "Uninstall game", false, &text, &note, extra, &[("Uninstall", Look::Danger, ""), ("Cancel", Look::Plain, "")]);
        if a.clicked == Some(0) {
            match uninstall::run(&u) {
                Ok(()) => {
                    self.toasts.info(format!("Started {app}'s uninstaller."));
                    if remove {
                        if let Err(e) = self.remove_games(&[id]) {
                            self.toasts.error(format!("{e:#}"));
                        }
                    }
                }
                Err(e) => self.toasts.error(format!("Couldn't start the uninstaller: {e:#}")),
            }
        }
        match a.clicked.is_some() || a.closed {
            true => self.confirm_uninstall = None,
            false => self.confirm_uninstall = Some((id, u, remove)),
        }
    }
}
