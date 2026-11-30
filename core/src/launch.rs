use crate::model::{Game, Source};
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Result of a launch: custom games report the session length when the process exits.
pub enum Launched {
    External,
    Tracked(std::thread::JoinHandle<Option<(i64, i64)>>, Arc<Session>),
}

/// One tracked launch, so closing the game can end its waits without touching a later launch.
#[derive(Default)]
pub struct Session {
    stop: AtomicBool,
    pid: Mutex<Option<u32>>,
}

impl Session {
    /// The started program's process id while it's still running.
    pub fn pid(&self) -> Option<u32> {
        *self.pid.lock().unwrap()
    }

    /// Stops waiting for other programs once the started one has exited.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Sleeps for `d`; returns false as soon as the session is stopped.
    fn sleep(&self, d: Duration) -> bool {
        let t = Instant::now();
        while !self.stopped() {
            let left = d.saturating_sub(t.elapsed());
            if left.is_zero() {
                return true;
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
        false
    }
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
            let child = cmd.spawn()?;
            let session = Arc::new(Session { pid: Mutex::new(Some(child.id())), ..Default::default() });
            let (name, dirs, s) = (g.name.clone(), crate::procs::game_dirs(g), session.clone());
            Ok(Launched::Tracked(std::thread::spawn(move || watch(child, &name, &dirs, &s)), session))
        }
    }
}

/// A program that exits sooner than this may be a launcher (e.g. REDprelauncher) whose game still has to appear.
const QUICK: Duration = Duration::from_secs(90);
/// After this long, the program was the game itself.
const STUB: Duration = Duration::from_secs(150);

/// Waits for the started program, then for a game it may have handed over to. Returns (minutes, start_unix).
fn watch(mut child: Child, name: &str, dirs: &[PathBuf], s: &Session) -> Option<(i64, i64)> {
    let (t0, start_unix) = (Instant::now(), crate::now());
    let mut full_secs = 0;
    let mut status = child.try_wait();
    while matches!(status, Ok(None)) && t0.elapsed() < QUICK {
        std::thread::sleep(Duration::from_secs(1));
        full_secs += crate::procs::is_fullscreen(child.id()) as u32;
        status = child.try_wait();
    }
    if matches!(status, Ok(None)) {
        status = child.wait().map(Some);
    }
    let mut played = t0.elapsed();
    // Cleared while `child` still holds its handle, so Windows can't have reused the id yet.
    *s.pid.lock().unwrap() = None;
    status.ok()?;
    let appear = if dirs.is_empty() { Duration::ZERO } else { appear_wait(played, full_secs) };
    log::info!("{name} exited after {} s (fullscreen for {full_secs} s, waiting up to {} s for another program)", played.as_secs(), appear.as_secs());
    if played < STUB && !dirs.is_empty() {
        let running = || !crate::procs::under(dirs).is_empty();
        if follow(running, appear, Duration::from_secs(2), s) {
            played = t0.elapsed();
            log::info!("{name}: the program it started exited too");
        }
    }
    Some(((played.as_secs() as i64 + 30) / 60, start_unix))
}

/// How long to wait for another program after the started one exits. One that was fullscreen was the game;
/// launchers, which can be slow to start theirs, stay in a window.
fn appear_wait(played: Duration, full_secs: u32) -> Duration {
    Duration::from_secs(match full_secs {
        _ if played >= QUICK => 0,
        10.. => 10,
        _ => 180,
    })
}

/// Waits up to `appear` for the game, then until it's gone. False if it never appeared; a stopped session ends both.
fn follow(running: impl Fn() -> bool, appear: Duration, poll: Duration, s: &Session) -> bool {
    let t = Instant::now();
    if s.stopped() {
        return false;
    }
    while !running() {
        if t.elapsed() >= appear || !s.sleep(poll) {
            return false;
        }
    }
    while s.sleep(poll) && running() {}
    true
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

#[cfg(test)]
mod tests {
    use super::*;
    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn waits_less_after_a_fullscreen_program() {
        let s = Duration::from_secs;
        assert_eq!(appear_wait(s(60), 45), s(10));
        assert_eq!(appear_wait(s(60), 3), s(180));
        assert_eq!(appear_wait(s(100), 0), s(0));
    }

    #[test]
    fn gives_up_when_nothing_follows() {
        let t = Instant::now();
        assert!(!follow(|| false, MS * 50, MS * 10, &Session::default()));
        assert!(t.elapsed() >= MS * 50);
        // Already running: followed even without a wait.
        let n = std::cell::Cell::new(0);
        let running = || n.replace(n.get() + 1) < 3;
        assert!(follow(running, Duration::ZERO, MS, &Session::default()));
        assert_eq!(n.get(), 4);
    }

    #[test]
    fn follows_a_launchers_game_until_it_exits() {
        let n = std::cell::Cell::new(0);
        let running = || {
            n.set(n.get() + 1);
            (4..8).contains(&n.get())
        };
        assert!(follow(running, Duration::from_secs(60), MS, &Session::default()));
        assert_eq!(n.get(), 8);
    }

    #[test]
    fn stopping_ends_either_wait() {
        for running in [false, true] {
            let s = Arc::new(Session::default());
            let (s2, t) = (s.clone(), Instant::now());
            let (tx, rx) = std::sync::mpsc::channel();
            let check = move || {
                let _ = tx.send(());
                running
            };
            let h = std::thread::spawn(move || follow(check, Duration::from_secs(60), Duration::from_secs(60), &s2));
            rx.recv().unwrap();
            s.stop();
            assert_eq!(h.join().unwrap(), running);
            assert!(t.elapsed() < Duration::from_secs(10));
        }
    }

    /// A real program that exits at once: the wait for its game can be stopped and isn't playtime.
    #[cfg(windows)]
    #[test]
    fn stops_waiting_after_a_quick_exit() {
        let dir = std::env::temp_dir().join(format!("gamut-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bat = dir.join("game.bat");
        std::fs::write(&bat, "@exit /b 0").unwrap();
        let launched = launch(&Game::new_custom("Quick".into(), Some(bat.to_string_lossy().into_owned())));
        let t = Instant::now();
        let result = match launched {
            Ok(Launched::Tracked(h, s)) => {
                while s.pid().is_some() && t.elapsed() < Duration::from_secs(30) {
                    std::thread::sleep(MS * 50);
                }
                std::thread::sleep(MS * 300);
                let (exited, waiting) = (s.pid().is_none(), !h.is_finished());
                let t = Instant::now();
                s.stop();
                Some((exited, waiting, h.join().unwrap().map(|r| r.0), t.elapsed() < Duration::from_secs(5)))
            }
            _ => None,
        };
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(result, Some((true, true, Some(0), true)));
    }
}
