//! Save folder backups before and after playing (`<data>\save-backups\<game id>\*.zip`), and restoring one.
use crate::Paths;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Save folders bigger than this aren't backed up.
    pub max_mb: u64,
    /// Backups kept per game; older ones are deleted.
    pub keep: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, max_mb: 500, keep: 10 }
    }
}

pub fn dir(paths: &Paths, id: i64) -> PathBuf {
    paths.root.join("save-backups").join(id.to_string())
}

/// Folders too broad to be one game's saves: a drive, the profile and its well-known folders.
pub fn too_broad(p: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let p = norm(p);
    if p.len() < 4 || !Path::new(&p).is_absolute() {
        return true;
    }
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let mut broad: Vec<PathBuf> = ["APPDATA", "LOCALAPPDATA", "USERPROFILE", "PUBLIC", "ProgramData", "ProgramFiles", "ProgramFiles(x86)", "SystemRoot"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();
    if let Some(h) = &home {
        for d in ["Documents", "Saved Games", "Desktop", "Downloads", r"AppData\LocalLow", "AppData", "OneDrive", r"OneDrive\Documents", r"Documents\My Games"] {
            broad.push(h.join(d));
        }
    }
    broad.iter().any(|b| norm(b) == p) || p.ends_with(r"\users")
}

/// Regular files under `root` (links aren't followed), with paths relative to it.
fn files(root: &Path) -> Result<Vec<(PathBuf, u64, u64)>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).with_context(|| format!("reading {}", d.display()))? {
            let e = e?;
            let m = fs::symlink_metadata(e.path())?;
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                let rel = e.path().strip_prefix(root)?.to_path_buf();
                let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
                out.push((rel, m.len(), mtime));
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    /// Milliseconds since 1970.
    pub at: u64,
    /// "before", "after", "before-restore".
    pub label: String,
    pub bytes: u64,
}

/// A game's backups, newest first.
pub fn list(paths: &Paths, id: i64) -> Vec<Entry> {
    let mut v: Vec<Entry> = fs::read_dir(dir(paths, id))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            (p.extension()? == "zip").then_some(())?;
            let (at, label) = stem.split_once('-')?;
            Some(Entry { at: at.parse().ok()?, label: label.to_string(), bytes: e.metadata().ok()?.len(), path: p })
        })
        .collect();
    v.sort_by(|a, b| b.at.cmp(&a.at).then(b.path.cmp(&a.path)));
    v
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The folder's file list (names, sizes, times), stored as the zip's comment: equal means nothing changed,
/// deleted files and files with old times included. FNV-1a, so it's the same across Rust versions.
fn fingerprint(all: &[(PathBuf, u64, u64)]) -> String {
    let mut v: Vec<String> = all.iter().map(|(p, n, t)| format!("{}|{n}|{t}", p.to_string_lossy().to_lowercase())).collect();
    v.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in v.join("\n").bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    format!("gamut-saves {h:016x}")
}

fn comment(zip: &Path) -> Option<String> {
    let z = zip::ZipArchive::new(fs::File::open(zip).ok()?).ok()?;
    Some(String::from_utf8_lossy(z.comment()).into_owned())
}

/// Zips `save_dir` as a new backup of game `id`. None when nothing changed since the newest backup.
pub fn backup(paths: &Paths, id: i64, save_dir: &Path, label: &str, s: &Settings) -> Result<Option<PathBuf>> {
    make(paths, id, save_dir, label, s.max_mb, Some(s.keep), false)
}

/// `keep` None: nothing is pruned. `force`: made even when unchanged.
fn make(paths: &Paths, id: i64, save_dir: &Path, label: &str, max_mb: u64, keep: Option<usize>, force: bool) -> Result<Option<PathBuf>> {
    if too_broad(save_dir) {
        bail!("{} is too broad to back up as one game's saves", save_dir.display());
    }
    let all = files(save_dir)?;
    let total: u64 = all.iter().map(|f| f.1).sum();
    if total > max_mb.saturating_mul(1 << 20) {
        bail!("the save folder is {} MB, over the {max_mb} MB limit", total >> 20);
    }
    let print = fingerprint(&all);
    let old = list(paths, id);
    if !force && old.first().and_then(|b| comment(&b.path)).is_some_and(|c| c == print) {
        return Ok(None);
    }
    let d = dir(paths, id);
    fs::create_dir_all(&d)?;
    // Unique even for two backups in one millisecond.
    let mut at = now_ms().max(old.first().map_or(0, |b| b.at + 1));
    while d.join(format!("{at}-{label}.zip")).exists() {
        at += 1;
    }
    let out = d.join(format!("{at}-{label}.zip"));
    let tmp = out.with_extension("tmp");
    {
        let mut z = zip::ZipWriter::new(fs::File::create(&tmp)?);
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (rel, ..) in &all {
            let name = rel.to_string_lossy().replace('\\', "/");
            z.start_file(name, opt)?;
            z.write_all(&fs::read(save_dir.join(rel))?)?;
        }
        z.set_comment(print);
        z.finish()?;
    }
    fs::rename(&tmp, &out)?;
    if let Some(k) = keep {
        for b in list(paths, id).iter().skip(k.max(1)) {
            let _ = fs::remove_file(&b.path);
        }
    }
    Ok(Some(out))
}

/// Puts a backup back: the current saves are backed up first, the zip goes to a folder next to the saves,
/// and the two are swapped by renaming (put back as they were on any error). Never while the game runs.
pub fn restore(paths: &Paths, id: i64, save_dir: &Path, zip_path: &Path) -> Result<()> {
    if too_broad(save_dir) {
        bail!("{} is too broad to restore into", save_dir.display());
    }
    let name = save_dir.file_name().context("no folder name")?.to_string_lossy().to_string();
    let parent = save_dir.parent().context("no parent folder")?;
    let new = parent.join(format!("{name}.gamut-restore"));
    let old = parent.join(format!("{name}.gamut-old"));
    // A leftover from an interrupted restore may be the only copy of the saves: put it back or back it up.
    if old.is_dir() {
        if !save_dir.exists() {
            fs::rename(&old, save_dir).context("putting back the saves from an interrupted restore")?;
        } else {
            make(paths, id, &old, "before-restore", u64::MAX, None, true)?;
        }
    }
    if save_dir.is_dir() {
        // Always made, with no size limit and no pruning (that could take the zip being restored): the way back.
        make(paths, id, save_dir, "before-restore", u64::MAX, None, true)?;
    }
    let _ = fs::remove_dir_all(&new);
    fs::create_dir_all(&new)?;
    let unpacked = (|| -> Result<()> {
        let mut z = zip::ZipArchive::new(fs::File::open(zip_path)?).context("not a readable zip")?;
        for i in 0..z.len() {
            let mut f = z.by_index(i)?;
            let Some(rel) = f.enclosed_name() else { bail!("unsafe path in the backup: {}", f.name()) };
            let to = new.join(rel);
            if f.is_dir() {
                fs::create_dir_all(&to)?;
                continue;
            }
            if let Some(p) = to.parent() {
                fs::create_dir_all(p)?;
            }
            std::io::copy(&mut f, &mut fs::File::create(&to)?)?;
        }
        Ok(())
    })();
    if let Err(e) = unpacked {
        let _ = fs::remove_dir_all(&new);
        return Err(e);
    }
    let _ = fs::remove_dir_all(&old);
    let had = save_dir.exists();
    if had {
        if let Err(e) = fs::rename(save_dir, &old) {
            let _ = fs::remove_dir_all(&new);
            return Err(anyhow::Error::from(e).context("the save folder is in use"));
        }
    }
    if let Err(e) = fs::rename(&new, save_dir) {
        if had {
            let _ = fs::rename(&old, save_dir);
        }
        let _ = fs::remove_dir_all(&new);
        return Err(e.into());
    }
    if had {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

/// With the game: a new game with a reused id mustn't inherit these.
pub fn remove_all(paths: &Paths, id: i64) {
    let _ = fs::remove_dir_all(dir(paths, id));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("gamut-saves-{tag}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn interrupted_restore_keeps_the_saves() {
        let root = tmp("int");
        let paths = Paths::at(root.join("data")).unwrap();
        let saves = root.join("Saves");
        fs::create_dir_all(&saves).unwrap();
        fs::write(saves.join("a.dat"), "old").unwrap();
        let s = Settings { enabled: true, max_mb: 1, keep: 3 };
        backup(&paths, 1, &saves, "before", &s).unwrap();
        fs::write(saves.join("a.dat"), "newest").unwrap();
        // Cut off after the saves were moved aside.
        fs::rename(&saves, root.join("Saves.gamut-old")).unwrap();
        let zip = list(&paths, 1)[0].path.clone();
        restore(&paths, 1, &saves, &zip).unwrap();
        assert_eq!(fs::read_to_string(saves.join("a.dat")).unwrap(), "old");
        assert_eq!(list(&paths, 1)[0].label, "before-restore", "the newest saves were backed up");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn backs_up_only_changes_and_restores_by_swapping() {
        let root = tmp("t");
        let paths = Paths::at(root.join("data")).unwrap();
        let saves = root.join("Game Saves");
        fs::create_dir_all(saves.join("slot1")).unwrap();
        fs::write(saves.join("slot1").join("save.dat"), "level 1").unwrap();
        fs::write(saves.join("options.ini"), "x").unwrap();
        let s = Settings { enabled: true, max_mb: 1, keep: 3 };
        assert!(backup(&paths, 7, &saves, "before", &s).unwrap().is_some());
        assert!(backup(&paths, 7, &saves, "after", &s).unwrap().is_none(), "nothing changed");
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(saves.join("slot1").join("save.dat"), "level 2").unwrap();
        fs::write(saves.join("new.dat"), "n").unwrap();
        assert!(backup(&paths, 7, &saves, "after", &s).unwrap().is_some());
        let l = list(&paths, 7);
        assert_eq!(l.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["after", "before"]);
        // Changed since the last backup: restoring keeps a copy first.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(saves.join("unsaved.dat"), "u").unwrap();
        restore(&paths, 7, &saves, &l[1].path).unwrap();
        assert_eq!(fs::read_to_string(saves.join("slot1").join("save.dat")).unwrap(), "level 1");
        assert!(!saves.join("new.dat").exists(), "the folder is as it was");
        assert!(!root.join("Game Saves.gamut-old").exists() && !root.join("Game Saves.gamut-restore").exists());
        // Restoring kept a copy of what was there; only `keep` remain.
        let l = list(&paths, 7);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].label, "before-restore");
        // Even unchanged since the last backup, a restore keeps a copy first, and prunes nothing (the zip
        // being restored could go).
        assert!(backup(&paths, 7, &saves, "after", &s).unwrap().is_some(), "the restored files are new");
        let l = list(&paths, 7);
        assert_eq!(l.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["after", "before-restore", "after"]);
        restore(&paths, 7, &saves, &l[2].path).unwrap();
        let l = list(&paths, 7);
        assert_eq!(l.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["before-restore", "after", "before-restore", "after"]);
        // A deleted file is a change, though no file is newer.
        assert!(backup(&paths, 7, &saves, "after", &s).unwrap().is_some(), "the restored files are new");
        assert!(backup(&paths, 7, &saves, "after", &s).unwrap().is_none());
        fs::remove_file(saves.join("options.ini")).unwrap();
        assert!(backup(&paths, 7, &saves, "after", &s).unwrap().is_some());
        assert_eq!(list(&paths, 7).len(), 3, "a normal backup prunes to `keep`");
        // A broken zip changes nothing.
        let bad = root.join("bad.zip");
        fs::write(&bad, "not a zip").unwrap();
        assert!(restore(&paths, 7, &saves, &bad).is_err());
        assert_eq!(fs::read_to_string(saves.join("slot1").join("save.dat")).unwrap(), "level 2", "as the last restore left it");
        // Over the limit: refused.
        fs::write(saves.join("big.bin"), vec![1u8; 2 << 20]).unwrap();
        assert!(backup(&paths, 7, &saves, "after", &s).unwrap_err().to_string().contains("limit"));
        remove_all(&paths, 7);
        assert!(list(&paths, 7).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_whole_drives_and_profile_folders() {
        assert!(too_broad(Path::new(r"C:\")));
        assert!(too_broad(Path::new("relative")));
        if let Some(h) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            assert!(too_broad(&h));
            assert!(too_broad(&h.join("Documents")));
            assert!(too_broad(&h.join("Saved Games\\")));
            assert!(too_broad(Path::new(&h.join("Documents").to_string_lossy().replace('\\', "/"))), "either slash");
            assert!(!too_broad(&h.join("Saved Games").join("A Game")));
        }
    }
}
