//! Play time in progress: a clock that skips sleep, and checkpoints that survive a quit or crash.
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Time since boot, leaving out sleep and hibernation.
#[cfg(windows)]
fn awake_now() -> Duration {
    let mut t = 0u64;
    // 100 ns units; unlike QueryPerformanceCounter it stops while the PC sleeps.
    unsafe { windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut t) };
    Duration::from_nanos(t.saturating_mul(100))
}

#[cfg(not(windows))]
fn awake_now() -> Duration {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

/// Like `Instant`, but time asleep doesn't count.
#[derive(Clone, Copy, Debug)]
pub struct Awake(Duration);

impl Awake {
    pub fn now() -> Self {
        Awake(awake_now())
    }

    pub fn elapsed(&self) -> Duration {
        awake_now().saturating_sub(self.0)
    }
}

/// Whole minutes, rounded.
pub fn minutes(d: Duration) -> i64 {
    (d.as_secs() as i64 + 30) / 60
}

/// The minutes so far of one running game, in `<data>\playing\<id>-<start>.txt`.
pub struct Checkpoint {
    path: PathBuf,
}

impl Checkpoint {
    pub fn new(dir: &Path, id: i64, start: i64) -> Self {
        Checkpoint { path: dir.join(format!("{id}-{start}.txt")) }
    }

    pub fn save(&self, mins: i64) {
        if mins <= 0 {
            return;
        }
        let tmp = self.path.with_extension("tmp");
        let r = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&tmp, mins.to_string()))
            .and_then(|_| std::fs::rename(&tmp, &self.path));
        if let Err(e) = r {
            log::warn!("couldn't save play time so far: {e}");
        }
    }

    /// Call once the session is in the library.
    pub fn done(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Sessions a quit or crash cut short: (game id, minutes, start, file). Remove the file once recorded.
pub fn leftovers(dir: &Path) -> Vec<(i64, i64, i64, PathBuf)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("txt") {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let ids = stem.split_once('-').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
        let mins = std::fs::read_to_string(&p).ok().and_then(|s| s.trim().parse::<i64>().ok());
        match (ids, mins) {
            (Some((id, start)), Some(m)) if m > 0 => out.push((id, m, start, p)),
            _ => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    out.sort_by_key(|x| (x.0, x.2));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awake_clock_moves_forward() {
        let t = Awake::now();
        std::thread::sleep(Duration::from_millis(80));
        let e = t.elapsed();
        // The clock ticks every ~15.6 ms.
        assert!(e >= Duration::from_millis(40) && e < Duration::from_secs(5), "{e:?}");
        assert_eq!(minutes(Duration::from_secs(89)), 1);
        assert_eq!(minutes(Duration::from_secs(90)), 2);
    }

    #[test]
    fn checkpoints_survive_and_clear() {
        let dir = std::env::temp_dir().join(format!("gamut-playing-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (Checkpoint::new(&dir, 7, 1000), Checkpoint::new(&dir, 9, 2000));
        a.save(0);
        assert!(leftovers(&dir).is_empty());
        a.save(3);
        a.save(5);
        b.save(2);
        std::fs::write(dir.join("junk-x.txt"), "?").unwrap();
        let left: Vec<_> = leftovers(&dir).into_iter().map(|x| (x.0, x.1, x.2)).collect();
        assert_eq!(left, vec![(7, 5, 1000), (9, 2, 2000)]);
        assert!(!dir.join("junk-x.txt").exists());
        a.done();
        assert_eq!(leftovers(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
