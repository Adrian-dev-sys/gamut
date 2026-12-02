//! `gamut://play/<id>` and `gamut://open/<id>` links (desktop shortcuts, other apps), and handing them
//! to the running Gamut. Only these two verbs and a numeric id are ever accepted.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Play,
    Open,
}

impl Verb {
    fn name(self) -> &'static str {
        match self {
            Verb::Play => "play",
            Verb::Open => "open",
        }
    }
}

pub const SCHEME: &str = "gamut";

pub fn url(verb: Verb, id: i64) -> String {
    format!("{SCHEME}://{}/{id}", verb.name())
}

/// Strict: `gamut://play/123` or `gamut://open/123` (a trailing `/` is fine), nothing else.
pub fn parse(s: &str) -> Option<(Verb, i64)> {
    let rest = s.strip_prefix("gamut://").or_else(|| s.strip_prefix("GAMUT://"))?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (verb, id) = rest.split_once('/')?;
    let verb = match verb.to_ascii_lowercase().as_str() {
        "play" => Verb::Play,
        "open" => Verb::Open,
        _ => return None,
    };
    let ok = !id.is_empty() && id.len() <= 15 && id.bytes().all(|b| b.is_ascii_digit());
    let id: i64 = id.parse().ok().filter(|_| ok)?;
    (id > 0).then_some((verb, id))
}

/// The protocol handler's command line.
pub fn command(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// Points `gamut://` at `exe` (current user only); false if it already did.
#[cfg(windows)]
pub fn register(exe: &Path) -> anyhow::Result<bool> {
    register_in(r"Software\Classes", exe)
}

/// `classes` is a path under HKCU; keys are created from HKCU itself (an opened key is read-only).
#[cfg(windows)]
fn register_in(classes: &str, exe: &Path) -> anyhow::Result<bool> {
    use winreg::enums::HKEY_CURRENT_USER;
    let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
    let key = format!(r"{classes}\{SCHEME}");
    let want = command(exe);
    let now: Option<String> = hkcu.open_subkey(format!(r"{key}\shell\open\command")).and_then(|k| k.get_value("")).ok();
    if now.as_deref() == Some(want.as_str()) {
        return Ok(false);
    }
    let (root, _) = hkcu.create_subkey(&key)?;
    root.set_value("", &"URL:Gamut")?;
    root.set_value("URL Protocol", &"")?;
    root.create_subkey("DefaultIcon")?.0.set_value("", &format!("\"{}\",0", exe.display()))?;
    root.create_subkey(r"shell\open\command")?.0.set_value("", &want)?;
    Ok(true)
}

#[cfg(not(windows))]
pub fn register(_: &Path) -> anyhow::Result<bool> {
    Ok(false)
}

/// Requests from a second gamut.exe wait here until the running one reads them.
fn dir(data: &Path) -> PathBuf {
    data.join("links")
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// Leaves a request for the running Gamut (signal it afterwards).
pub fn leave(data: &Path, verb: Verb, id: i64) -> anyhow::Result<()> {
    let d = dir(data);
    std::fs::create_dir_all(&d)?;
    // Two requests in one millisecond mustn't share a file.
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("{}-{}-{seq:06}", now_ms(), std::process::id());
    let tmp = d.join(format!("{name}.tmp"));
    std::fs::write(&tmp, url(verb, id))?;
    std::fs::rename(&tmp, d.join(format!("{name}.txt")))?;
    Ok(())
}

/// Requests left in the last few seconds, oldest first; all files are removed.
pub fn take(data: &Path) -> Vec<(Verb, i64)> {
    take_at(data, now_ms())
}

fn take_at(data: &Path, now: u128) -> Vec<(Verb, i64)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir(data)).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("txt") {
            continue;
        }
        let at = p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.split('-').next()).and_then(|s| s.parse::<u128>().ok());
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let _ = std::fs::remove_file(&p);
        // A request nobody read in time (Gamut busy or closing) must not fire later.
        if let (Some(at), Some(r)) = (at.filter(|&a| now.saturating_sub(a) <= 10_000), parse(text.trim())) {
            out.push((at, p, r));
        }
    }
    out.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    out.into_iter().map(|x| x.2).collect()
}

/// At startup: requests from before don't count.
pub fn clear(data: &Path) {
    let _ = std::fs::remove_dir_all(dir(data));
}

/// A file name for a game's shortcut: no characters Windows refuses, no trailing dots or spaces, no reserved names.
pub fn file_name(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_end_matches(['.', ' ']).chars().take(80).collect::<String>();
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    match s.as_str() {
        "" => "Game".into(),
        _ if reserved => format!("{s} (game)"),
        _ => s,
    }
}

/// The `.url` file's text.
pub fn shortcut_text(id: i64, icon: &Path) -> String {
    format!("[InternetShortcut]\r\nURL={}\r\nIconFile={}\r\nIconIndex=0\r\n", url(Verb::Play, id), icon.display())
}

/// Where a game's shortcut goes in `dir`: its name, or a numbered one when another file has that name.
/// A shortcut Gamut made for this game earlier is replaced.
pub fn shortcut_path(dir: &Path, name: &str, id: i64) -> PathBuf {
    let base = file_name(name);
    let ours = |p: &Path| std::fs::read_to_string(p).is_ok_and(|t| t.lines().any(|l| l.trim() == format!("URL={}", url(Verb::Play, id))));
    for n in 1..100 {
        let p = dir.join(if n == 1 { format!("{base}.url") } else { format!("{base} ({n}).url") });
        if !p.exists() || ours(&p) {
            return p;
        }
    }
    dir.join(format!("{base} ({id}).url"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_play_and_open_with_a_number() {
        assert_eq!(parse("gamut://play/42"), Some((Verb::Play, 42)));
        assert_eq!(parse("gamut://open/7/"), Some((Verb::Open, 7)));
        assert_eq!(parse("gamut://PLAY/3"), Some((Verb::Play, 3)));
        for bad in [
            "gamut://play/",
            "gamut://play/0",
            "gamut://play/-1",
            "gamut://play/1 2",
            "gamut://play/1\" --quit",
            "gamut://play/1/2",
            "gamut://play/1?x=2",
            "gamut://play/%31",
            "gamut://play/+5",
            "gamut://play/99999999999999999999",
            "gamut://delete/1",
            "gamut:play/1",
            "http://play/1",
            "--quit",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&url(Verb::Open, 9)), Some((Verb::Open, 9)));
        assert_eq!(command(Path::new(r"C:\Apps\Gamut\gamut.exe")), r#""C:\Apps\Gamut\gamut.exe" "%1""#);
    }

    #[cfg(windows)]
    #[test]
    fn registers_once_in_a_fresh_key() {
        use winreg::enums::HKEY_CURRENT_USER;
        let at = format!(r"Software\GamutTest-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        let exe = Path::new(r"C:\Apps\Gamut\gamut.exe");
        assert!(register_in(&at, exe).unwrap());
        assert!(!register_in(&at, exe).unwrap(), "already there");
        let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
        let cmd: String = hkcu.open_subkey(format!(r"{at}\gamut\shell\open\command")).unwrap().get_value("").unwrap();
        assert_eq!(cmd, command(exe));
        assert!(register_in(&at, Path::new(r"D:\Gamut\gamut.exe")).unwrap(), "moved");
        hkcu.delete_subkey_all(&at).unwrap();
    }

    #[test]
    fn requests_are_read_once_and_go_stale() {
        let data = std::env::temp_dir().join(format!("gamut-links-{}-{}", std::process::id(), now_ms()));
        leave(&data, Verb::Play, 5).unwrap();
        leave(&data, Verb::Open, 6).unwrap();
        std::fs::write(dir(&data).join(format!("{}-1.txt", now_ms())), "gamut://format/1").unwrap();
        assert_eq!(take(&data), [(Verb::Play, 5), (Verb::Open, 6)]);
        assert!(take(&data).is_empty());
        leave(&data, Verb::Play, 5).unwrap();
        assert!(take_at(&data, now_ms() + 11_000).is_empty(), "too old");
        clear(&data);
        assert!(!dir(&data).exists());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn shortcut_names_are_safe_and_dont_take_others_files() {
        assert_eq!(file_name("Game: Part 2 / Remaster?"), "Game Part 2 Remaster");
        assert_eq!(file_name("Ending..."), "Ending");
        assert_eq!(file_name("con"), "con (game)");
        assert_eq!(file_name("COM1.x"), "COM1.x (game)");
        assert_eq!(file_name("Comet"), "Comet");
        assert_eq!(file_name("???"), "Game");
        let d = std::env::temp_dir().join(format!("gamut-shortcut-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("A Game.url"), "someone else's").unwrap();
        let p = shortcut_path(&d, "A Game", 3);
        assert_eq!(p, d.join("A Game (2).url"));
        std::fs::write(&p, shortcut_text(3, Path::new("x.ico"))).unwrap();
        assert_eq!(shortcut_path(&d, "A Game", 3), p, "its own shortcut is replaced");
        let _ = std::fs::remove_dir_all(&d);
    }
}
