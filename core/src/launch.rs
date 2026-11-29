use crate::model::{Game, Source};
use anyhow::{bail, Result};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

/// Result of a launch: custom games report the session length when the process exits.
pub enum Launched {
    External,
    Tracked(std::thread::JoinHandle<Option<(i64, i64)>>),
}

/// Starts a game. For tracked processes the handle yields (minutes, start_unix) on exit.
pub fn launch(g: &Game) -> Result<Launched> {
    launch_with(g, &[])
}

/// Like [`launch`], with extra environment variables for directly started executables.
pub fn launch_with(g: &Game, env: &[(String, String)]) -> Result<Launched> {
    match g.source {
        Source::Steam => {
            let verb = if g.installed { "rungameid" } else { "install" };
            open::that_detached(format!("steam://{verb}/{}", g.source_id))?;
            Ok(Launched::External)
        }
        Source::Custom => {
            let Some(exe) = g.exe.as_deref().filter(|s| !s.trim().is_empty()) else {
                bail!("no executable set for {}", g.name)
            };
            let path = Path::new(exe);
            // Xbox / Microsoft Store games start by app id; Explorer would open a folder for an unknown one.
            if let Some(family) = crate::stores::xbox::launch_family(exe) {
                if !crate::stores::xbox::is_installed(family) {
                    bail!("{} isn't installed for this Windows user", g.name);
                }
                Command::new("explorer.exe").arg(exe.trim()).spawn()?;
                return Ok(Launched::External);
            }
            if let Some(id) = crate::stores::battlenet::link_id(exe) {
                crate::stores::battlenet::start(id, g.installed)?;
                return Ok(Launched::External);
            }
            let is_exe = path
                .extension()
                .map(|e| ["exe", "bat", "cmd"].iter().any(|x| e.eq_ignore_ascii_case(x)))
                .unwrap_or(false);
            if !is_exe {
                // URLs, shortcuts, ROMs with file associations, ...
                if let Some(scheme) = exe.split_once("://").map(|(s, _)| s.to_lowercase()).filter(|s| s != "http" && s != "https") {
                    if !protocol_registered(&scheme) {
                        bail!("{} needs {} to be installed ({scheme}:// links don't open)", g.name, launcher_name(&scheme));
                    }
                }
                open::that_detached(exe)?;
                return Ok(Launched::External);
            }
            let mut cmd = Command::new(path);
            cmd.envs(env.iter().map(|(k, v)| (k, v)));
            if let Some(a) = g.args.as_deref().filter(|a| !a.trim().is_empty()) {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.raw_arg(a);
                }
                #[cfg(not(windows))]
                cmd.args(a.split_whitespace());
            }
            let wd = g
                .work_dir
                .as_deref()
                .filter(|w| !w.trim().is_empty())
                .map(Path::new)
                .or_else(|| path.parent());
            if let Some(wd) = wd {
                cmd.current_dir(wd);
            }
            let mut child = cmd.spawn()?;
            let start_unix = crate::now();
            let t0 = Instant::now();
            let dirs = crate::procs::game_dirs(g);
            Ok(Launched::Tracked(std::thread::spawn(move || {
                child.wait().ok()?;
                // Exited fast: a launcher (e.g. REDprelauncher) that starts the game itself. Follow the game's folder.
                if t0.elapsed() < std::time::Duration::from_secs(90) && !dirs.is_empty() {
                    let gone = || crate::procs::under(&dirs).is_empty();
                    let wait = Instant::now();
                    while gone() && wait.elapsed() < std::time::Duration::from_secs(180) {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                    }
                    while !gone() {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                    }
                }
                let mins = (t0.elapsed().as_secs() + 30) / 60;
                Some((mins as i64, start_unix))
            })))
        }
    }
}

/// Whether Windows knows a program for `scheme://` links.
#[cfg(windows)]
fn protocol_registered(scheme: &str) -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT).open_subkey(scheme).is_ok()
}

#[cfg(not(windows))]
fn protocol_registered(_: &str) -> bool {
    true
}

fn launcher_name(scheme: &str) -> &str {
    match scheme {
        "goggalaxy" => "GOG Galaxy",
        "steam" => "Steam",
        "ms-windows-store" => "the Microsoft Store",
        "uplay" => "Ubisoft Connect",
        "origin2" => "the EA App",
        "battlenet" => "Battle.net",
        "com.epicgames.launcher" => "the Epic Games Launcher",
        _ => "its launcher",
    }
}
