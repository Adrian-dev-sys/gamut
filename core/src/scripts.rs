//! PowerShell scripts around a launch: the game's own and the ones for every game (Settings).
use crate::model::Game;
use anyhow::{bail, Result};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

fn spawn(script: &str, g: &Game) -> Result<Child> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("GAMUT_GAME_NAME", &g.name)
        .env("GAMUT_GAME_DIR", g.folder().map(|p| p.display().to_string()).unwrap_or_default())
        .env("GAMUT_GAME_EXE", g.exe.as_deref().unwrap_or(""));
    if let Some(d) = g.folder().filter(|d| d.is_dir()) {
        cmd.current_dir(d);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashing up.
        cmd.creation_flags(0x0800_0000);
    }
    Ok(cmd.spawn()?)
}

fn set(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.trim().is_empty())
}

/// Waits for a script until `until`; false if it's still running then.
fn wait(child: &mut Child, until: Instant, what: &str) -> Result<bool> {
    loop {
        if let Some(st) = child.try_wait()? {
            if !st.success() {
                bail!("{what} exited with {st}");
            }
            return Ok(true);
        }
        if Instant::now() > until {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Runs the "before" scripts, every game's (`all`) first, and waits for them: both together up to `limit`,
/// then the game starts anyway. A late one still lets the game's own script start.
pub fn before(g: &Game, all: &str, limit: Duration) -> Result<()> {
    let until = Instant::now() + limit;
    let what = [(set(Some(all)), "the script before every game".to_string()), (set(g.script_before.as_deref()), format!("the script before {}", g.name))];
    // A failing one doesn't skip the other; the first error is reported.
    let mut first = Ok(());
    for (s, what) in what {
        let Some(s) = s else { continue };
        match spawn(s, g).and_then(|mut c| wait(&mut c, until, &what)) {
            Ok(true) => {}
            Ok(false) => {
                log::warn!("{what} still running after {limit:?}; starting the game");
            }
            Err(e) => first = first.and(Err(e)),
        }
    }
    first
}

/// Work after the game, done once it has exited.
type Then = Box<dyn FnOnce() + Send>;

/// Runs the "after" scripts when dropped (when the game has exited): the game's, then every game's;
/// then `then` (the save backup).
pub struct After(Option<(Game, Vec<String>)>, Option<Then>);

impl After {
    pub fn new(g: &Game, all: &str) -> Self {
        let list: Vec<String> = [set(g.script_after.as_deref()), set(Some(all))].into_iter().flatten().map(str::to_string).collect();
        After((!list.is_empty()).then(|| (g.clone(), list)), None)
    }
    pub fn then(mut self, f: Option<Then>) -> Self {
        self.1 = f;
        self
    }
    pub fn is_some(&self) -> bool {
        self.0.is_some() || self.1.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_before_and_after_scripts() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gamut script test {}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (b, a) = (dir.join("before.txt"), dir.join("after.txt"));
        let mut g = Game::new_custom("It's \"quoted\"".into(), None);
        // Stop: a failed write fails the script instead of exiting 0.
        g.script_before = Some(format!("$ErrorActionPreference = 'Stop'\n$n = $env:GAMUT_GAME_NAME\nSet-Content -LiteralPath '{}' -Value $n", b.display()));
        g.script_after = Some(format!("Set-Content -LiteralPath '{}' -Value 'done'", a.display()));
        // A busy CI runner sometimes loses a PowerShell start: tried a few times.
        let mut got = Err(anyhow::anyhow!("not run"));
        for _ in 0..3 {
            got = before(&g, "", Duration::from_secs(60)).and_then(|()| Ok(std::fs::read_to_string(&b)?));
            if got.is_ok() {
                break;
            }
        }
        assert_eq!(got.unwrap().trim(), "It's \"quoted\"");
        drop(After::new(&g, " "));
        let t0 = Instant::now();
        while !a.exists() && t0.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(a.exists());
        g.script_before = Some("exit 3".into());
        assert!(before(&g, "", Duration::from_secs(60)).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn every_games_scripts_wrap_the_games_own() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gamut-allscripts-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log.txt");
        let add = |w: &str| format!("Add-Content -LiteralPath '{}' -Value '{w}'", log.display());
        let mut g = Game::new_custom("A Game".into(), None);
        assert!(!After::new(&g, "").is_some());
        assert!(After::new(&g, "$null").is_some(), "only every game's");
        let (tx, rx) = std::sync::mpsc::channel();
        drop(After::new(&g, "").then(Some(Box::new(move || tx.send(()).unwrap()))));
        rx.recv_timeout(Duration::from_secs(10)).expect("runs without scripts too");
        before(&g, &add("all before"), Duration::from_secs(60)).unwrap();
        g.script_before = Some(add("game before"));
        g.script_after = Some(format!("Start-Sleep -Milliseconds 300; {}", add("game after")));
        before(&g, &add("all before"), Duration::from_secs(60)).unwrap();
        // The last script leaves a mark, so the log isn't read while a script writes to it.
        let done = dir.join("done.txt");
        drop(After::new(&g, &format!("{}; Set-Content -LiteralPath '{}' -Value 1", add("all after"), done.display())));
        let t0 = Instant::now();
        while !done.exists() && t0.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().collect::<Vec<_>>(), ["all before", "all before", "game before", "game after", "all after"]);
        let mark = dir.join("mark.txt");
        g.script_before = Some(format!("Set-Content -LiteralPath '{}' -Value 1", mark.display()));
        assert!(before(&g, "exit 2", Duration::from_secs(60)).unwrap_err().to_string().contains("every game"));
        assert!(mark.exists(), "the game's own still ran");
        std::fs::remove_dir_all(&dir).ok();
    }
}

impl Drop for After {
    fn drop(&mut self) {
        let (scripts, then) = (self.0.take(), self.1.take());
        if scripts.is_none() && then.is_none() {
            return;
        }
        // One after the other, off the thread that dropped it.
        std::thread::spawn(move || {
            let Some((g, list)) = scripts else {
                then.into_iter().for_each(|f| f());
                return;
            };
            for s in list {
                let r = spawn(&s, &g).and_then(|mut c| wait(&mut c, Instant::now() + Duration::from_secs(120), "a script after the game"));
                if let Err(e) = r {
                    log::warn!("script after {} failed: {e:#}", g.name);
                }
            }
            then.into_iter().for_each(|f| f());
        });
    }
}
