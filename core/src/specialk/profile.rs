//! Files Special K reads at injection: defaults for new profiles, ReShade presets, steam_appid.txt.
use super::Settings;
use crate::model::{Game, Source};
use anyhow::Result;
use std::path::{Path, PathBuf};

/// How a text file is stored, kept when it's written back: SK saves profiles as UTF-16LE with a BOM.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
enum Enc {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

/// Reads a text file in any of SK's encodings. A missing file is empty; one that can't be read or decoded is an
/// error, so it's never rewritten from nothing.
fn read_text(path: &Path) -> Result<(String, Enc)> {
    let b = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((String::new(), Enc::Utf8)),
        Err(e) => return Err(e.into()),
    };
    let utf16 = |b: &[u8], le: bool| -> Result<String> {
        anyhow::ensure!(b.len() % 2 == 0, "{}: odd length for UTF-16", path.display());
        let units: Vec<u16> = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        Ok(String::from_utf16(&units)?)
    };
    Ok(if let Some(r) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (String::from_utf8(r.to_vec())?, Enc::Utf8Bom)
    } else if let Some(r) = b.strip_prefix(&[0xFF, 0xFE]) {
        (utf16(r, true)?, Enc::Utf16Le)
    } else if let Some(r) = b.strip_prefix(&[0xFE, 0xFF]) {
        (utf16(r, false)?, Enc::Utf16Be)
    } else if b.len() >= 2 && b[1] == 0 && b[0] != 0 {
        // UTF-16LE without a BOM.
        (utf16(&b, true)?, Enc::Utf16Le)
    } else {
        (String::from_utf8(b).map_err(|_| anyhow::anyhow!("{} isn't UTF-8 or UTF-16", path.display()))?, Enc::Utf8)
    })
}

/// Writes `text` in `enc` (with its BOM).
fn write_text(path: &Path, text: &str, enc: Enc) -> Result<()> {
    let bytes: Vec<u8> = match enc {
        Enc::Utf8 => text.as_bytes().to_vec(),
        Enc::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        Enc::Utf16Le => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        Enc::Utf16Be => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
    };
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Minimal INI editor that keeps the rest of the file (comments, order, encoding) untouched.
struct Ini {
    lines: Vec<String>,
    enc: Enc,
    changed: bool,
}

impl Ini {
    fn load(path: &Path) -> Result<Ini> {
        let (text, enc) = read_text(path)?;
        Ok(Ini { lines: text.lines().map(str::to_string).collect(), enc, changed: false })
    }

    #[cfg(test)]
    fn parse(text: &str) -> Ini {
        Ini { lines: text.lines().map(str::to_string).collect(), enc: Enc::Utf8, changed: false }
    }

    /// Line range of `[section]`'s body.
    fn section(&self, name: &str) -> Option<(usize, usize)> {
        let start = self.lines.iter().position(|l| l.trim().eq_ignore_ascii_case(&format!("[{name}]")))? + 1;
        let end = self.lines[start..].iter().position(|l| l.trim_start().starts_with('[')).map_or(self.lines.len(), |i| start + i);
        Some((start, end))
    }

    fn key_line(&self, section: &str, key: &str) -> Option<usize> {
        let (a, b) = self.section(section)?;
        (a..b).find(|&i| self.lines[i].split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)))
    }

    fn get(&self, section: &str, key: &str) -> Option<String> {
        self.key_line(section, key).and_then(|i| self.lines[i].split_once('=')).map(|(_, v)| v.trim().to_string())
    }

    fn set(&mut self, section: &str, key: &str, value: &str) {
        let line = format!("{key}={value}");
        if let Some(i) = self.key_line(section, key) {
            if self.lines[i].split_once('=').map(|(_, v)| v.trim()) != Some(value) {
                self.lines[i] = line;
                self.changed = true;
            }
            return;
        }
        match self.section(section) {
            Some((a, b)) => {
                // After the section's last non-blank line.
                let at = (a..b).rev().find(|&i| !self.lines[i].trim().is_empty()).map_or(a, |i| i + 1);
                self.lines.insert(at, line);
            }
            None => {
                if self.lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    self.lines.push(String::new());
                }
                self.lines.push(format!("[{section}]"));
                self.lines.push(line);
            }
        }
        self.changed = true;
    }

    fn remove(&mut self, section: &str, key: &str) {
        if let Some(i) = self.key_line(section, key) {
            self.lines.remove(i);
            self.changed = true;
        }
    }

    fn text(&self) -> String {
        let mut s = self.lines.join("\r\n");
        s.push_str("\r\n");
        s
    }

    /// Writes only if something changed, in the file's own encoding; returns whether it did.
    fn save(&self, path: &Path) -> Result<bool> {
        if !self.changed {
            return Ok(false);
        }
        write_text(path, &self.text(), self.enc)?;
        Ok(true)
    }
}

const RESHADE: &str = r"..\..\PlugIns\ThirdParty\ReShade";

/// Applies the "new profile" options to `Global\default_SpecialK.ini` (the template SK copies
/// into each game's profile the first time it injects).
pub fn write_defaults(sk_dir: &Path, s: &Settings) -> Result<bool> {
    let path = sk_dir.join(r"Global\default_SpecialK.ini");
    let mut ini = Ini::load(&path)?;
    apply_defaults(&mut ini, s);
    ini.save(&path)
}

fn apply_defaults(ini: &mut Ini, s: &Settings) {
    let b = |v: bool| if v { "true" } else { "false" };
    ini.set("Steam.System", "PreLoadSteamOverlay", b(s.steam_overlay));
    // Playnite's helper wrote this literal by mistake; a bogus AppID would apply to every new profile.
    if ini.get("Steam.System", "AppID").as_deref() == Some("steamId") {
        ini.remove("Steam.System", "AppID");
    }
    if s.reshade {
        ini.set("Render.FrameRate", "SleeplessRenderThread", "false");
        ini.set("Render.OSD", "ShowInVideoCapture", "false");
    }
    for (sec, arch, dll) in [("Import.ReShade64", "x64", "ReShade64.dll"), ("Import.ReShade32", "Win32", "ReShade32.dll")] {
        if s.reshade {
            ini.set(sec, "Architecture", arch);
            ini.set(sec, "Role", "ThirdParty");
            ini.set(sec, "When", "PlugIn");
            ini.set(sec, "Filename", &format!(r"{RESHADE}\{dll}"));
        } else if ini.section(sec).is_some() {
            ini.set(sec, "Filename", "");
        }
    }
    let fps = if s.fps_limit > 0.0 { format!("{:.1}", s.fps_limit) } else { "0.0".into() };
    ini.set("Render.FrameRate", "TargetFPS", &fps);
    ini.set("Compatibility.General", "DisableBloatWare_NVIDIA", b(s.disable_nvidia_bloat));
    ini.set("Render.DXGI", "UseFlipDiscard", b(s.flip_model));
}

/// Profiles whose log shows a Vulkan game get `[NVIDIA.API] EnableVulkanBridge=1`, so SK stops asking to set up
/// NVIDIA's Vulkan/DXGI layer at each launch. An explicit `0` (turned off by hand) is kept. Returns the profiles changed.
pub fn vulkan_bridge(sk_dir: &Path) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for e in std::fs::read_dir(sk_dir.join("Profiles"))?.flatten() {
        let ini_path = e.path().join("SpecialK.ini");
        if !ini_path.is_file() {
            continue;
        }
        let mut ini = match Ini::load(&ini_path) {
            Ok(i) => i,
            Err(e) => {
                log::warn!("Special K: can't read {}: {e:#}", ini_path.display());
                continue;
            }
        };
        if matches!(ini.get("NVIDIA.API", "EnableVulkanBridge").as_deref(), Some("1" | "0")) {
            continue;
        }
        if vulkan_log(&e.path().join("logs").join("SpecialK.log")) {
            ini.set("NVIDIA.API", "EnableVulkanBridge", "1");
            if ini.save(&ini_path)? {
                changed.push(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    Ok(changed)
}

/// SK's log names a Vulkan swapchain (it says so within seconds, so the start of the log is enough).
/// Logs already found without one are skipped until they change (this run).
fn vulkan_log(path: &Path) -> bool {
    use std::io::Read;
    static SEEN: std::sync::Mutex<Vec<(std::path::PathBuf, std::time::SystemTime)>> = std::sync::Mutex::new(Vec::new());
    let Some(mtime) = std::fs::metadata(path).and_then(|m| m.modified()).ok() else { return false };
    if SEEN.lock().unwrap().iter().any(|(p, t)| p == path && *t == mtime) {
        return false;
    }
    let mut buf = Vec::new();
    let Ok(f) = std::fs::File::open(path) else { return false };
    if f.take(1 << 20).read_to_end(&mut buf).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    // SK_BootVulkan: SK hooked Vulkan; some games (totk recomp) never log the interop swapchain.
    let vk = ["Vulkan/DXGI Interop SwapChain", "[Vk Interop]", "SK_BootVulkan"].iter().any(|k| text.contains(k));
    if !vk {
        let mut seen = SEEN.lock().unwrap();
        seen.retain(|(p, _)| p != path);
        seen.push((path.to_path_buf(), mtime));
    }
    vk
}

/// Shipped ReShade effects, used when no shaders are installed to read techniques from.
const DEFAULT_SORTING: &str = "AdvancedCRT@CRT.fx,ASCII@ASCII.fx,at@UIMask.fx,Before@Splitscreen.fx,Border@Border.fx,CA@ChromaticAberration.fx,Cartoon@Cartoon.fx,ColorMatrix@ColorMatrix.fx,ContrastAdaptiveSharpen@CAS.fx,Curves@Curves.fx,Daltonize@Daltonize.fx,Deband@Deband.fx,DisplayDepth@DisplayDepth.fx,DPX@DPX.fx,FilmGrain@FilmGrain.fx,FXAA@FXAA.fx,HDR@FakeHDR.fx,Layer@Layer.fx,Levels@Levels.fx,LiftGammaGain@LiftGammaGain.fx,LumaSharpen@LumaSharpen.fx,LUT@LUT.fx,Monochrome@Monochrome.fx,Nostalgia@Nostalgia.fx,SMAA@SMAA.fx,Technicolor@Technicolor.fx,Technicolor2@Technicolor2.fx,Tint@Sepia.fx,Tonemap@Tonemap.fx,Vibrance@Vibrance.fx,Vignette@Vignette.fx";

/// Preset file name for a game: Playnite's id when imported (reuses its presets), else Gamut's.
pub fn preset_id(g: &Game) -> String {
    g.playnite_id.clone().unwrap_or_else(|| format!("gamut-{}", g.id))
}

/// Gives the game its own ReShade preset (created once) and points ReShade.ini at it.
pub fn reshade_preset(sk_dir: &Path, g: &Game) -> Result<()> {
    let dir = sk_dir.join(r"PlugIns\ThirdParty\ReShade");
    if !dir.is_dir() {
        return Ok(());
    }
    let id = preset_id(g);
    let preset = dir.join("reshade-presets").join(format!("{id}.ini"));
    if !preset.exists() {
        let mut techniques = techniques(&dir.join(r"reshade-shaders\Shaders"));
        techniques.sort();
        techniques.dedup();
        let sorting = if techniques.is_empty() { DEFAULT_SORTING.to_string() } else { techniques.join(",") };
        std::fs::create_dir_all(preset.parent().unwrap())?;
        std::fs::write(&preset, format!("PreprocessorDefinitions=\r\nTechniques=\r\nTechniqueSorting={sorting}\r\n"))?;
        log::info!("Special K: created ReShade preset {}", preset.display());
    }
    let path = dir.join("ReShade.ini");
    let mut ini = Ini::load(&path)?;
    ini.set("GENERAL", "PresetPath", &format!(r".\reshade-presets\{id}.ini"));
    for k in ["ForceVSync", "ForceWindowed", "ForceFullscreen", "Force10BitFormat"] {
        ini.set("APP", k, "0");
    }
    ini.set("APP", "ForceResolution", "0,0");
    ini.save(&path)?;
    Ok(())
}

/// "technique@file.fx" for every technique in the shader folder.
fn techniques(dir: &Path) -> Vec<String> {
    let re = regex::Regex::new(r"(?m)^\s*technique\s+([^\s<{(]+)").unwrap();
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(techniques(&p));
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("fx")) {
            let file = e.file_name().to_string_lossy().to_string();
            if let Ok(text) = std::fs::read_to_string(&p) {
                out.extend(re.captures_iter(&text).map(|c| format!("{}@{file}", &c[1])));
            }
        }
    }
    out
}

/// Non-Steam games get a steam_appid.txt (when missing and their Steam id is known), so SK can
/// load the Steam overlay into them.
pub fn steam_appid(g: &Game) -> Result<()> {
    let Some(app) = (g.source != Source::Steam).then(|| g.steam_appid()).flatten() else { return Ok(()) };
    let dir = g
        .install_dir
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .map(Path::new)
        .or_else(|| g.exe.as_deref().map(Path::new).and_then(Path::parent))
        .filter(|d| d.is_dir());
    let Some(dir) = dir else { return Ok(()) };
    let file = dir.join("steam_appid.txt");
    if !file.exists() {
        std::fs::write(&file, app.to_string())?;
        log::info!("Special K: wrote {} ({app})", file.display());
    }
    Ok(())
}

/// SK only hooks non-store games whose path matches a `Global\whitelist.ini` line (a regex);
/// adds the game's folder when none matches. Returns the added line.
pub fn whitelist(sk_dir: &Path, g: &Game) -> Result<Option<String>> {
    let Some(exe) = (g.source != Source::Steam).then_some(g.exe.as_deref()).flatten().map(Path::new) else { return Ok(None) };
    if !exe.is_absolute() {
        return Ok(None);
    }
    // A launcher (`builder\Inhale.exe --play "..\game"`) runs the game from another folder: that one gets SK.
    // (Not the install folder: an emulator game's is its ROM folder.)
    let own = g.install_dir.as_deref().map(|d| PathBuf::from(d.trim_end_matches(['\\', '/'])));
    let elsewhere = crate::procs::game_dirs(g).into_iter().find(|d| !exe.starts_with(d) && own.as_deref() != Some(d.as_path()));
    let file = sk_dir.join("Global").join("whitelist.ini");
    let (text, enc) = read_text(&file)?;
    let line = match &elsewhere {
        Some(d) => whitelist_line(&text, &d.join("game.exe")),
        None => whitelist_line(&text, exe),
    };
    let Some(line) = line else { return Ok(None) };
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let sep = if text.is_empty() || text.ends_with('\n') { "" } else { nl };
    write_text(&file, &format!("{text}{sep}{line}"), enc)?;
    Ok(Some(line))
}

/// The line to add for `exe`, or None when an existing line already matches it.
fn whitelist_line(text: &str, exe: &Path) -> Option<String> {
    let path = exe.to_string_lossy();
    let hit = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .any(|l| regex::RegexBuilder::new(l).case_insensitive(true).build().is_ok_and(|re| re.is_match(&path)));
    if hit {
        return None;
    }
    Some(escape(&exe.parent()?.to_string_lossy()))
}

/// ECMAScript-escaped path: SK reads list lines with std::wregex.
fn escape(path: &str) -> String {
    path.chars().fold(String::new(), |mut s, c| {
        if r"\^$.|?*+()[]{}".contains(c) {
            s.push('\\');
        }
        s.push(c);
        s
    })
}

/// The path a line escapes, or None when it is a real regex.
fn unescape(line: &str) -> Option<String> {
    let mut out = String::new();
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => out.push(it.next()?),
            c if "^$.|?*+()[]{}".contains(c) => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// Keeps already-running SK services out of a game set to "never inject": blacklists its folders
/// and drops whitelist lines inside them. Any other setting removes those blacklist lines again.
pub fn exclude(sk_dir: &Path, g: &Game) -> Result<bool> {
    let dirs: Vec<String> = crate::procs::game_dirs(g).iter().map(|d| d.to_string_lossy().into_owned()).collect();
    if dirs.is_empty() {
        return Ok(false);
    }
    let never = g.specialk == Some(false);
    let global = sk_dir.join("Global");
    // Lines Gamut added: only those are taken out again, never the user's own.
    let ours_file = global.join("gamut-blacklist.txt");
    let mut ours: Vec<String> = if ours_file.exists() {
        read_text(&ours_file)?.0.lines().map(str::to_string).filter(|l| !l.is_empty()).collect()
    } else {
        // First run with the record: earlier Gamuts' lines are exact escaped absolute paths (the user's are usually regexes).
        let seed: Vec<String> = read_text(&global.join("blacklist.ini"))?.0.lines().map(str::trim).filter(|l| unescape(l).is_some_and(|p| Path::new(&p).is_absolute())).map(str::to_string).collect();
        write_text(&ours_file, &seed.iter().map(|l| format!("{l}\r\n")).collect::<String>(), Enc::Utf8)?;
        seed
    };
    let is_ours = |l: &str, ours: &[String]| ours.iter().any(|o| o.eq_ignore_ascii_case(l));
    let dirs: Vec<String> = if never { dirs } else { dirs.into_iter().filter(|d| is_ours(&escape(d), &ours)).collect() };
    let mut added = Vec::new();
    let mut changed = edit_list(&global.join("blacklist.ini"), |t| {
        added = dirs.iter().map(|d| escape(d)).filter(|l| !t.lines().any(|x| x.trim().eq_ignore_ascii_case(l))).collect();
        blacklist_text(t, &dirs, never)
    })?;
    if changed {
        let before = ours.len();
        if never {
            let new: Vec<String> = added.into_iter().filter(|l| !is_ours(l, &ours)).collect();
            ours.extend(new);
        } else {
            let gone: Vec<String> = dirs.iter().map(|d| escape(d)).collect();
            ours.retain(|o| !is_ours(o, &gone));
        }
        if ours.len() != before {
            write_text(&ours_file, &(ours.join("\r\n") + "\r\n"), Enc::Utf8)?;
        }
    }
    if never {
        changed |= edit_list(&global.join("whitelist.ini"), |t| drop_inside(t, &dirs))?;
    }
    Ok(changed)
}

fn edit_list(file: &Path, f: impl FnOnce(&str) -> Option<String>) -> Result<bool> {
    let (text, enc) = read_text(file)?;
    let Some(new) = f(&text) else { return Ok(false) };
    write_text(file, &new, enc)?;
    Ok(true)
}

/// Adds (never) or removes (other settings) one blacklist line per game folder.
fn blacklist_text(text: &str, dirs: &[String], never: bool) -> Option<String> {
    let lines: Vec<String> = dirs.iter().map(|d| escape(d)).collect();
    if !never {
        return drop_lines(text, |t| lines.iter().any(|l| t.eq_ignore_ascii_case(l)));
    }
    let add: Vec<&String> = lines.iter().filter(|l| !text.lines().any(|t| t.trim().eq_ignore_ascii_case(l))).collect();
    if add.is_empty() {
        return None;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = text.to_string();
    for l in add {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(nl);
        }
        out.push_str(l);
    }
    Some(out)
}

/// Removes whitelist lines that name one of `dirs` or a folder inside it.
fn drop_inside(text: &str, dirs: &[String]) -> Option<String> {
    let norm = |p: &str| p.trim_end_matches('\\').to_lowercase();
    let dirs: Vec<String> = dirs.iter().map(|d| norm(d)).collect();
    drop_lines(text, |l| {
        unescape(l).is_some_and(|p| {
            let p = norm(&p);
            dirs.iter().any(|d| p == *d || p.starts_with(&format!("{d}\\")))
        })
    })
}

/// `text` without the (trimmed) lines `hit` matches; None when nothing matched.
fn drop_lines(text: &str, hit: impl Fn(&str) -> bool) -> Option<String> {
    let parts: Vec<&str> = text.split_inclusive('\n').collect();
    let kept: Vec<&str> = parts.iter().copied().filter(|l| l.trim().is_empty() || !hit(l.trim())).collect();
    (kept.len() != parts.len()).then(|| kept.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_profiles_keep_everything() {
        let sk = std::env::temp_dir().join(format!("gamut-sk16-{}", std::process::id()));
        let d = sk.join(r"Profiles\game.exe");
        std::fs::create_dir_all(d.join("logs")).unwrap();
        let text = "[Render.FrameRate]\r\nTargetFPS=60.0\r\n\r\n[NVIDIA.API]\r\nDisableHDR=false\r\n";
        write_text(&d.join("SpecialK.ini"), text, Enc::Utf16Le).unwrap();
        std::fs::write(d.join(r"logs\SpecialK.log"), "Detected a Vulkan/DXGI Interop SwapChain").unwrap();
        // Not UTF-8 nor UTF-16: left alone, never rewritten.
        let bad = sk.join(r"Profiles\bad.exe");
        std::fs::create_dir_all(bad.join("logs")).unwrap();
        std::fs::write(bad.join("SpecialK.ini"), [0x5B, 0xC3, 0x28, 0x41, 0x42]).unwrap();
        std::fs::write(bad.join(r"logs\SpecialK.log"), "[Vk Interop]").unwrap();
        assert_eq!(vulkan_bridge(&sk).unwrap(), ["game.exe"]);
        let raw = std::fs::read(d.join("SpecialK.ini")).unwrap();
        assert_eq!(&raw[..2], &[0xFF, 0xFE], "still UTF-16LE");
        let (back, enc) = read_text(&d.join("SpecialK.ini")).unwrap();
        assert_eq!(enc, Enc::Utf16Le);
        assert_eq!(back, "[Render.FrameRate]\r\nTargetFPS=60.0\r\n\r\n[NVIDIA.API]\r\nDisableHDR=false\r\nEnableVulkanBridge=1\r\n");
        assert_eq!(std::fs::read(bad.join("SpecialK.ini")).unwrap(), [0x5B, 0xC3, 0x28, 0x41, 0x42]);
        // Lists in UTF-16 stay UTF-16 too.
        let list = sk.join(r"Global\blacklist.ini");
        write_text(&list, "Games\\\\A\r\n", Enc::Utf16Le).unwrap();
        assert!(edit_list(&list, |t| Some(format!("{t}Games\\\\B"))).unwrap());
        assert_eq!(read_text(&list).unwrap(), ("Games\\\\A\r\nGames\\\\B".to_string(), Enc::Utf16Le));
        std::fs::remove_dir_all(&sk).unwrap();
    }

    #[test]
    fn vulkan_profiles_get_the_bridge() {
        let sk = std::env::temp_dir().join(format!("gamut-skvk-{}", std::process::id()));
        let mk = |name: &str, ini: &str, log: &str| {
            let d = sk.join("Profiles").join(name);
            std::fs::create_dir_all(d.join("logs")).unwrap();
            std::fs::write(d.join("SpecialK.ini"), ini).unwrap();
            std::fs::write(d.join("logs").join("SpecialK.log"), log).unwrap();
        };
        mk("vk.exe", "[NVIDIA.API]\r\nDisableHDR=false\r\nEnableVulkanBridge=-1\r\n", "[   DXGI   ] Detected a Vulkan/DXGI Interop SwapChain");
        mk("boot.exe", "[NVIDIA.API]\r\nEnableVulkanBridge=-1\r\n", "[PerfEvents]  Event:  SK_BootVulkan    6.5 ms");
        mk("dx.exe", "[Render.DXGI]\r\nUseFlipDiscard=true\r\n", "[04] Unloaded 'vulkan-1.dll'\r\n[   DXGI   ] D3D11 swapchain");
        mk("off.exe", "[NVIDIA.API]\r\nEnableVulkanBridge=0\r\n", "[Vk Interop]  <*> Vulkan/D3D12 SwapChain Disabled");
        let mut on = vulkan_bridge(&sk).unwrap();
        on.sort();
        assert_eq!(on, ["boot.exe", "vk.exe"]);
        let read = |name: &str| std::fs::read_to_string(sk.join("Profiles").join(name).join("SpecialK.ini")).unwrap();
        assert!(read("vk.exe").contains("DisableHDR=false\r\nEnableVulkanBridge=1\r\n"), "{}", read("vk.exe"));
        assert!(!read("dx.exe").contains("Vulkan"));
        assert!(read("off.exe").contains("EnableVulkanBridge=0"));
        assert!(vulkan_bridge(&sk).unwrap().is_empty(), "nothing left to change");
        std::fs::remove_dir_all(&sk).unwrap();
    }

    #[test]
    fn whitelists_unmatched_folders() {
        let text = "Jocuri\\\\SILENT HILL f\r\nXCX-Setup\\\\extracted\r\n";
        let xcx = Path::new(r"D:\Jocuri\Recomps\XCX-Setup\extracted\xcx.exe");
        assert_eq!(whitelist_line(text, xcx), None);
        let xc2 = Path::new(r"D:\Jocuri\Recomps (PC)\XC2-Setup\extracted\xc2.exe");
        let line = whitelist_line(text, xc2).unwrap();
        assert_eq!(line, r"D:\\Jocuri\\Recomps \(PC\)\\XC2-Setup\\extracted");
        assert_eq!(whitelist_line(&format!("{text}{line}"), xc2), None);
    }

    #[test]
    fn only_gamuts_blacklist_lines_are_removed() {
        let root = std::env::temp_dir().join(format!("gamut-skbl-{}", std::process::id()));
        let (mine, theirs) = (root.join(r"Games\Mine"), root.join(r"Games\Theirs"));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        let sk = root.join("sk");
        let black = sk.join(r"Global\blacklist.ini");
        write_text(&black, &format!("{}\r\n", escape(&theirs.to_string_lossy())), Enc::Utf8).unwrap();
        write_text(&sk.join(r"Global\gamut-blacklist.txt"), "", Enc::Utf8).unwrap();
        let game = |dir: &Path, never: bool| {
            let mut g = Game::new_custom("X".into(), Some(dir.join("x.exe").to_string_lossy().into_owned()));
            g.specialk = never.then_some(false);
            g
        };
        // The user's own line stays when the game is launched with SK allowed.
        assert!(!exclude(&sk, &game(&theirs, false)).unwrap());
        assert!(exclude(&sk, &game(&mine, true)).unwrap());
        assert!(read_text(&black).unwrap().0.contains(&escape(&mine.to_string_lossy())));
        assert!(exclude(&sk, &game(&mine, false)).unwrap(), "Gamut's own line comes out again");
        assert_eq!(read_text(&black).unwrap().0, format!("{}\r\n", escape(&theirs.to_string_lossy())));
        // Without a record yet, earlier Gamuts' exact-path lines count as Gamut's; regex lines stay the user's.
        let sk2 = root.join("sk2");
        let black2 = sk2.join(r"Global\blacklist.ini");
        write_text(&black2, &format!("Some Recomp\\\\Game\\.exe\r\n{}\r\n", escape(&mine.to_string_lossy())), Enc::Utf8).unwrap();
        assert!(exclude(&sk2, &game(&mine, false)).unwrap());
        assert_eq!(read_text(&black2).unwrap().0, "Some Recomp\\\\Game\\.exe\r\n");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn launchers_whitelist_the_game_folder() {
        let root = std::env::temp_dir().join(format!("gamut-skwl-{}", std::process::id()));
        let (builder, game) = (root.join(r"Games\Some Recomp\builder"), root.join(r"Games\Some Recomp\game"));
        std::fs::create_dir_all(&builder).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        let mut g = Game::new_custom("Some Recomp".into(), Some(builder.join("Launcher.exe").to_string_lossy().into_owned()));
        g.args = Some(format!(r#"--play "{}""#, game.display()));
        let sk = root.join("sk");
        let file = sk.join(r"Global\whitelist.ini");
        write_text(&file, "Other\\\\Game\r\n", Enc::Utf8).unwrap();
        assert_eq!(whitelist(&sk, &g).unwrap(), Some(escape(&game.to_string_lossy())));
        assert_eq!(read_text(&file).unwrap().0, format!("Other\\\\Game\r\n{}", escape(&game.to_string_lossy())));
        assert_eq!(whitelist(&sk, &g).unwrap(), None);
        // An emulator game: its install folder (the ROMs) isn't where the emulator runs.
        let mut emu = Game::new_custom("Some Rom".into(), Some(builder.join("emu.exe").to_string_lossy().into_owned()));
        emu.install_dir = Some(game.to_string_lossy().into_owned() + "\\");
        assert_eq!(whitelist(&sk, &emu).unwrap(), Some(escape(&builder.to_string_lossy())));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn never_inject_blacklists_and_unwhitelists() {
        let dirs = [r"D:\Games\Made-up Recomp (PC)".to_string()];
        let white = "Jocuri\\\\Other\r\nD:\\\\Games\\\\Made-up Recomp \\(PC\\)\\\\bin\r\nD:\\\\Games\\\\Made-up Recomp \\(PC\\)\r\nD:\\\\Games\\\\Made-up Recomp 2\r\n";
        assert_eq!(drop_inside(white, &dirs).unwrap(), "Jocuri\\\\Other\r\nD:\\\\Games\\\\Made-up Recomp 2\r\n");
        assert_eq!(drop_inside("Games\\\\.*\\.exe\r\n", &dirs), None, "real regexes stay");
        let black = "Steam\\\\Some Game\r\n";
        let added = blacklist_text(black, &dirs, true).unwrap();
        assert_eq!(added, "Steam\\\\Some Game\r\nD:\\\\Games\\\\Made-up Recomp \\(PC\\)");
        assert_eq!(blacklist_text(&added, &dirs, true), None);
        assert_eq!(blacklist_text(&added, &dirs, false).unwrap(), black);
        assert_eq!(blacklist_text(black, &dirs, false), None);
    }

    #[test]
    fn ini_edits_keep_other_lines() {
        let mut ini = Ini::parse("; c\n[Steam.System]\nPreLoadSteamOverlay=false\nAppID=steamId\n\n[Other]\nX=1\n");
        let s = Settings { fps_limit: 117.0, ..Default::default() };
        apply_defaults(&mut ini, &s);
        let t = ini.text();
        assert!(t.starts_with("; c\r\n[Steam.System]\r\nPreLoadSteamOverlay=true\r\n"));
        assert!(!t.contains("AppID"));
        assert!(t.contains("[Other]\r\nX=1"));
        assert!(t.contains("TargetFPS=117.0"));
        assert!(t.contains(r"Filename=..\..\PlugIns\ThirdParty\ReShade\ReShade64.dll"));
        // Second pass changes nothing.
        let mut again = Ini::parse(&t);
        apply_defaults(&mut again, &s);
        assert!(!again.changed);
    }

    #[test]
    fn reads_installed_version() {
        // Read-only check against a real install, when there is one.
        if let Some(d) = super::super::install_dir("") {
            let v = super::super::update::installed_version(&d);
            println!("installed Special K: {v:?}");
            assert!(v.is_some());
        }
    }

    #[test]
    fn finds_techniques() {
        let dir = std::env::temp_dir().join(format!("gamut-fx-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("A.fx"), "technique Sharpen <ui_label=\"x\";>\n{\n}\ntechnique Two\n").unwrap();
        std::fs::write(dir.join("sub").join("B.fx"), "  technique Blur\n").unwrap();
        let mut t = techniques(&dir);
        t.sort();
        assert_eq!(t, ["Blur@B.fx", "Sharpen@A.fx", "Two@A.fx"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
