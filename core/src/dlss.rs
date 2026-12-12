//! Keeps games' DLSS, Ray Reconstruction and Frame Generation DLLs current with NVIDIA's DLSS SDK release,
//! with a backup of the game's own file, and reads whether NVIDIA's driver overrides them (docs/dlss.md).
use crate::model::Game;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Update a game's DLLs before it starts (unless turned off for it).
    pub auto_update: bool,
    pub skip_anticheat: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { auto_update: false, skip_anticheat: true }
    }
}

const REPO: &str = "NVIDIA/DLSS";
const SIGNER: &str = "NVIDIA Corporation";
/// The game's own file, kept by Gamut.
const BACKUP: &str = "gamut-backup";
/// DLSS Swapper's backup of the game's own file.
const SWAPPER: &str = "dlsss";
/// Holds the version Gamut put there, to tell its copy from a game update.
const MARKER: &str = "gamut";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// Super Resolution.
    Sr,
    /// Ray Reconstruction.
    Rr,
    /// Frame Generation.
    Fg,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Sr, Kind::Rr, Kind::Fg];

    pub fn file(self) -> &'static str {
        match self {
            Kind::Sr => "nvngx_dlss.dll",
            Kind::Rr => "nvngx_dlssd.dll",
            Kind::Fg => "nvngx_dlssg.dll",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Sr => "DLSS",
            Kind::Rr => "Ray Reconstruction",
            Kind::Fg => "Frame Generation",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Kind::Sr => "DLSS",
            Kind::Rr => "RR",
            Kind::Fg => "FG",
        }
    }

    /// Its section in the driver's `nvngx_config.txt`.
    fn section(self) -> &'static str {
        match self {
            Kind::Sr => "dlss",
            Kind::Rr => "dlssd",
            Kind::Fg => "dlssg",
        }
    }

    fn of(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| name.eq_ignore_ascii_case(k.file()))
    }
}

/// A file version, as in "310.4.0.0".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Ver(pub [u16; 4]);

impl Ver {
    pub fn parse(s: &str) -> Option<Ver> {
        let mut v = [0u16; 4];
        let parts: Vec<&str> = s.trim().trim_start_matches('v').split('.').collect();
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        for (i, p) in parts.iter().enumerate() {
            v[i] = p.trim().parse().ok()?;
        }
        Some(Ver(v))
    }
}

impl std::fmt::Display for Ver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c, d] = self.0;
        if d == 0 { write!(f, "{a}.{b}.{c}") } else { write!(f, "{a}.{b}.{c}.{d}") }
    }
}

/// One DLSS DLL in a game's folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub kind: Kind,
    pub path: PathBuf,
    pub version: Option<Ver>,
    /// The version Gamut put there, if it did.
    pub marker: Option<Ver>,
    pub backup: bool,
    pub swapper: bool,
}

impl Found {
    /// Gamut's copy, not changed since (a game update replaces it).
    pub fn ours(&self) -> bool {
        self.marker.is_some() && self.marker == self.version
    }

    /// There's something to put back.
    pub fn restorable(&self) -> bool {
        matches!(restore_plan(self), Restore::From(_))
    }
}

fn side(p: &Path, ext: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

fn read_found(kind: Kind, path: PathBuf) -> Found {
    Found {
        kind,
        version: file_version(&path),
        marker: std::fs::read_to_string(side(&path, MARKER)).ok().and_then(|s| Ver::parse(&s)),
        backup: side(&path, BACKUP).is_file(),
        swapper: side(&path, SWAPPER).is_file(),
        path,
    }
}

/// The DLSS DLLs under the game's folders (a few levels down, as engines tuck them into plugin folders).
pub fn scan(g: &Game) -> Vec<Found> {
    let mut out = Vec::new();
    for d in crate::procs::game_dirs(g) {
        scan_dir(&d, 8, &mut out);
    }
    out.sort_by(|a, b| (a.kind, &a.path).cmp(&(b.kind, &b.path)));
    out.dedup_by(|a, b| a.path == b.path);
    out
}

fn scan_dir(dir: &Path, depth: u32, out: &mut Vec<Found>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name();
        let name = name.to_string_lossy();
        if ft.is_dir() && depth > 0 && !ft.is_symlink() {
            scan_dir(&e.path(), depth - 1, out);
        } else if ft.is_file() {
            if let Some(k) = Kind::of(&name) {
                out.push(read_found(k, e.path()));
            }
        }
    }
}

/// What to do with the game's file before Gamut's goes in.
#[derive(Debug, PartialEq)]
enum Backup {
    /// A backup of the game's own file is already there (Gamut's, or DLSS Swapper's).
    Keep,
    /// The file there is the game's own: back it up.
    Write,
}

fn backup_plan(f: &Found) -> Backup {
    // No marker but a backup: the marker was lost, and the backup may be the only original.
    if f.ours() || (f.marker.is_none() && (f.swapper || f.backup)) {
        Backup::Keep
    } else {
        Backup::Write
    }
}

#[derive(Debug, PartialEq)]
enum Restore {
    From(&'static str),
    /// The game replaced Gamut's copy since: the backup is older than what's there now.
    Stale,
    Nothing,
}

fn restore_plan(f: &Found) -> Restore {
    match f.marker {
        Some(_) if f.ours() && f.backup => Restore::From(BACKUP),
        Some(_) if f.ours() && f.swapper => Restore::From(SWAPPER),
        Some(_) if f.ours() => Restore::Nothing,
        Some(_) => Restore::Stale,
        None if f.swapper => Restore::From(SWAPPER),
        None => Restore::Nothing,
    }
}

/// Why a file stays as it is, or None to update it to `new`.
pub fn keep_reason(f: &Found, new: Ver) -> Option<String> {
    let Some(v) = f.version else { return Some("no version number".into()) };
    if f.kind == Kind::Sr && v.0[0] < 2 {
        return Some(format!("DLSS {v} is the first generation, which newer files don't replace"));
    }
    (v >= new).then(|| format!("{v} is current"))
}

/// Whether the game's DLLs should be updated; Err holds why not.
pub fn decide(g: &Game, s: &Settings, at_launch: bool) -> std::result::Result<(), String> {
    match (at_launch && !s.auto_update, g.dlss) {
        (_, Some(false)) => return Err("DLSS updates are off for this game".into()),
        (true, None) => return Err("updating before launch is off".into()),
        _ => {}
    }
    if !g.installed {
        return Err("not installed".into());
    }
    if s.skip_anticheat {
        if let Some(f) = crate::procs::game_dirs(g).iter().find_map(|d| crate::specialk::find_anticheat(d, 4)) {
            return Err(format!("anti-cheat found ({})", f.display()));
        }
    }
    Ok(())
}

/// What an update did to one file.
#[derive(Debug, PartialEq)]
pub enum Done {
    Updated { kind: Kind, from: Option<Ver>, to: Ver },
    Kept { kind: Kind, why: String },
}

/// Puts the cached DLLs in place of older ones in the game's folders.
pub fn update(g: &Game, cache: &Path) -> Result<Vec<Done>> {
    let cached = cached(cache);
    anyhow::ensure!(!cached.is_empty(), "the DLSS files aren't downloaded yet");
    let mut done = Vec::new();
    for f in scan(g) {
        let Some((src, new)) = cached.iter().find(|c| c.0 == f.kind).map(|c| (cache.join(f.kind.file()), c.1)) else { continue };
        if let Some(why) = keep_reason(&f, new) {
            done.push(Done::Kept { kind: f.kind, why });
            continue;
        }
        match swap(&f, &src, new) {
            Ok(()) => {
                log::info!("DLSS: {} {} {:?} → {new}", g.name, f.path.display(), f.version);
                done.push(Done::Updated { kind: f.kind, from: f.version, to: new });
            }
            // Read-only folders (WindowsApps) and files in use are skipped, not errors.
            Err(e) => done.push(Done::Kept { kind: f.kind, why: format!("{e:#}") }),
        }
    }
    Ok(done)
}

fn swap(f: &Found, src: &Path, new: Ver) -> Result<()> {
    let tmp = side(&f.path, "gamut-new");
    std::fs::copy(src, &tmp).with_context(|| format!("can't write in {}", f.path.parent().unwrap_or(&f.path).display()))?;
    let r = (|| {
        if backup_plan(f) == Backup::Write {
            std::fs::copy(&f.path, side(&f.path, BACKUP)).context("backing up the game's file")?;
        }
        // The marker goes first, so a swapped file is never left without one.
        let marker = side(&f.path, MARKER);
        let before = std::fs::read(&marker).ok();
        std::fs::write(&marker, new.to_string())?;
        if let Err(e) = std::fs::rename(&tmp, &f.path) {
            let _ = match before {
                Some(b) => std::fs::write(&marker, b),
                None => std::fs::remove_file(&marker),
            };
            return Err(anyhow::Error::from(e).context("the file is in use (is the game running?)"));
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Puts the game's own files back; returns how many.
pub fn restore(g: &Game) -> Result<usize> {
    let mut n = 0;
    for f in scan(g) {
        match restore_plan(&f) {
            Restore::From(ext) => {
                std::fs::rename(side(&f.path, ext), &f.path).with_context(|| format!("putting back {}", f.path.display()))?;
                n += 1;
            }
            Restore::Stale => {
                let _ = std::fs::remove_file(side(&f.path, BACKUP));
                log::info!("DLSS: {} was updated by the game since; kept it", f.path.display());
            }
            Restore::Nothing => {}
        }
        let _ = std::fs::remove_file(side(&f.path, MARKER));
    }
    Ok(n)
}

/// The downloaded DLLs and their versions.
pub fn cached(cache: &Path) -> Vec<(Kind, Ver)> {
    Kind::ALL.into_iter().filter_map(|k| Some((k, file_version(&cache.join(k.file()))?))).collect()
}

/// The SDK release the cache holds.
pub fn version(cache: &Path) -> Option<String> {
    std::fs::read_to_string(cache.join("version.txt")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The newest DLSS SDK release on GitHub, like "310.9.16". Network; call off the UI thread.
pub fn latest() -> Result<String> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    let r: Release = crate::http::get_json(&format!("https://api.github.com/repos/{REPO}/releases/latest")).context("looking up the DLSS SDK release")?;
    Ok(r.tag_name.trim_start_matches('v').to_string())
}

/// Downloads the newest release's three DLLs into `cache`, each signed by NVIDIA with a Windows-trusted chain.
pub fn download(cache: &Path) -> Result<String> {
    let ver = latest()?;
    let staging = cache.with_extension("new");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let r = (|| {
        for k in Kind::ALL {
            let url = format!("https://raw.githubusercontent.com/{REPO}/v{ver}/lib/Windows_x86_64/rel/{}", k.file());
            let bytes = crate::http::get_large(&url).with_context(|| format!("downloading {}", k.file()))?;
            let p = staging.join(k.file());
            std::fs::write(&p, bytes)?;
            let s = crate::signer::of(&p).with_context(|| format!("checking {}'s signature", k.file()))?;
            anyhow::ensure!(s.trusted && s.name == SIGNER, "{} isn't signed by {SIGNER} (signer: {})", k.file(), s.name);
        }
        std::fs::write(staging.join("version.txt"), &ver)?;
        let old = cache.with_extension("old");
        let _ = std::fs::remove_dir_all(&old);
        if cache.exists() {
            std::fs::rename(cache, &old)?;
        }
        std::fs::rename(&staging, cache)?;
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    r.map(|_| {
        log::info!("DLSS SDK {ver} downloaded");
        ver
    })
}

/// What NVIDIA's driver does for a game: per kind, whether it loads its own newest copy instead of the game's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Driver {
    pub overrides: Vec<(Kind, Option<Ver>)>,
    /// Forced preset letters (Super Resolution, Ray Reconstruction); "recommended" for NVIDIA's choice.
    pub sr_preset: Option<String>,
    pub rr_preset: Option<String>,
    /// The overrides come from the global profile, not the game's own.
    pub global: bool,
}

impl Driver {
    pub fn version(&self, k: Kind) -> Option<Option<Ver>> {
        self.overrides.iter().find(|o| o.0 == k).map(|o| o.1)
    }
}

/// The driver's own newest copies, from `ProgramData\NVIDIA\NGX\models\nvngx_config.txt`.
fn driver_versions(config: &str) -> Vec<(Kind, Ver)> {
    let mut out = Vec::new();
    let mut section = String::new();
    for line in config.lines().map(str::trim) {
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s.trim().to_string();
        } else if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("app_E658700") {
                if let (Some(kind), Some(ver)) = (Kind::ALL.into_iter().find(|k| k.section() == section), Ver::parse(v)) {
                    out.push((kind, ver));
                }
            }
        }
    }
    out
}

/// A forced preset setting as text.
fn preset(v: u32) -> Option<String> {
    match v {
        0 => None,
        0x00FF_FFFF => Some("recommended".into()),
        1..=26 => Some(((b'A' + v as u8 - 1) as char).to_string()),
        _ => Some(format!("0x{v:x}")),
    }
}

/// The driver's DLSS overrides for the game's exe (its profile, else the global one). None without an NVIDIA driver.
pub fn driver(exe: &Path) -> Option<Driver> {
    let settings = nvapi::settings(exe)?;
    let root = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let versions = std::fs::read_to_string(root.join(r"NVIDIA\NGX\models\nvngx_config.txt")).map(|c| driver_versions(&c)).unwrap_or_default();
    let on = |id| settings.iter().any(|s| s.0 == id && s.1 == 1);
    let global = settings.iter().filter(|s| s.1 == 1 && [nvapi::SR_OVERRIDE, nvapi::RR_OVERRIDE, nvapi::FG_OVERRIDE].contains(&s.0)).all(|s| s.2 != 0);
    let overrides: Vec<(Kind, Option<Ver>)> = [(Kind::Sr, nvapi::SR_OVERRIDE), (Kind::Rr, nvapi::RR_OVERRIDE), (Kind::Fg, nvapi::FG_OVERRIDE)]
        .into_iter()
        .filter(|(_, id)| on(*id))
        .map(|(k, _)| (k, versions.iter().find(|v| v.0 == k).map(|v| v.1)))
        .collect();
    let get = |id| settings.iter().find(|s| s.0 == id).and_then(|s| preset(s.1));
    Some(Driver { global: global && !overrides.is_empty(), overrides, sr_preset: get(nvapi::SR_PRESET), rr_preset: get(nvapi::RR_PRESET) })
}

/// The exe the driver profile is looked up by.
pub fn game_exe(g: &Game) -> Option<PathBuf> {
    g.exe.as_deref().map(PathBuf::from).filter(|p| p.is_file()).or_else(|| g.install_dir.as_deref().and_then(|d| crate::procs::main_exe(Path::new(d))))
}

/// A file's version resource.
#[cfg(windows)]
pub fn file_version(path: &Path) -> Option<Ver> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: buffers sized as asked; VerQueryValueW points into `buf`, which outlives the read.
    unsafe {
        let n = GetFileVersionInfoSizeW(wide.as_ptr(), std::ptr::null_mut());
        if n == 0 {
            return None;
        }
        let mut buf = vec![0u8; n as usize];
        if GetFileVersionInfoW(wide.as_ptr(), 0, n, buf.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let root = [b'\\' as u16, 0];
        if VerQueryValueW(buf.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) == 0 || info.is_null() || (len as usize) < size_of::<VS_FIXEDFILEINFO>() {
            return None;
        }
        let f = &*(info as *const VS_FIXEDFILEINFO);
        let (ms, ls) = (f.dwFileVersionMS, f.dwFileVersionLS);
        Some(Ver([(ms >> 16) as u16, ms as u16, (ls >> 16) as u16, ls as u16]))
    }
}

#[cfg(not(windows))]
pub fn file_version(_: &Path) -> Option<Ver> {
    None
}

/// Reads driver profile settings through NvAPI's DRS functions (as NVIDIA Profile Inspector does). Read-only.
mod nvapi {
    pub const SR_OVERRIDE: u32 = 0x10E4_1E01;
    pub const RR_OVERRIDE: u32 = 0x10E4_1E02;
    pub const FG_OVERRIDE: u32 = 0x10E4_1E03;
    pub const SR_PRESET: u32 = 0x10E4_1DF3;
    pub const RR_PRESET: u32 = 0x10E4_1DF7;

    #[cfg(not(windows))]
    pub fn settings(_: &std::path::Path) -> Option<Vec<(u32, u32, u32)>> {
        None
    }

    /// (setting id, value, where it's set: 0 the game's profile, 1 global, 2+ driver default) for `exe`.
    #[cfg(windows)]
    pub fn settings(exe: &std::path::Path) -> Option<Vec<(u32, u32, u32)>> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

        type Query = unsafe extern "C" fn(u32) -> *const core::ffi::c_void;
        type Init = unsafe extern "C" fn() -> i32;
        type Session = unsafe extern "C" fn(*mut isize) -> i32;
        type WithSession = unsafe extern "C" fn(isize) -> i32;
        type FindApp = unsafe extern "C" fn(isize, *const u16, *mut isize, *mut App) -> i32;
        type GlobalProfile = unsafe extern "C" fn(isize, *mut isize) -> i32;
        type GetSetting = unsafe extern "C" fn(isize, isize, u32, *mut Setting) -> i32;

        /// NVDRS_APPLICATION_V3.
        #[repr(C)]
        struct App {
            version: u32,
            predefined: u32,
            names: [[u16; 2048]; 4],
            flags: u32,
        }
        /// NVDRS_SETTING_V1.
        #[repr(C)]
        struct Setting {
            version: u32,
            name: [u16; 2048],
            id: u32,
            kind: u32,
            location: u32,
            current_predefined: u32,
            predefined_valid: u32,
            predefined: [u8; 4100],
            current: [u8; 4100],
        }

        // SAFETY: NvAPI's documented entry points, looked up by their interface ids; structs match nvapi.h (V3/V1)
        // with their version fields set, and the session is destroyed on every path.
        unsafe {
            let dll: Vec<u16> = "nvapi64.dll".encode_utf16().chain(Some(0)).collect();
            let lib = LoadLibraryW(dll.as_ptr());
            if lib.is_null() {
                return None;
            }
            let query: Query = std::mem::transmute(GetProcAddress(lib, c"nvapi_QueryInterface".as_ptr().cast())?);
            let f = |id: u32| {
                let p = query(id);
                (!p.is_null()).then_some(p)
            };
            let init: Init = std::mem::transmute(f(0x0150_E828)?);
            let create: Session = std::mem::transmute(f(0x0694_D52E)?);
            let destroy: WithSession = std::mem::transmute(f(0xDAD9_CFF8)?);
            let load: WithSession = std::mem::transmute(f(0x375D_BD6B)?);
            let find: FindApp = std::mem::transmute(f(0xEEE5_66B2)?);
            let global: GlobalProfile = std::mem::transmute(f(0x617B_FF9F)?);
            let get: GetSetting = std::mem::transmute(f(0x73BF_8338)?);
            if init() != 0 {
                return None;
            }
            let mut s = 0isize;
            if create(&mut s) != 0 {
                return None;
            }
            let out = (|| {
                if load(s) != 0 {
                    return None;
                }
                let name: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
                let mut app: Box<App> = Box::new(std::mem::zeroed());
                app.version = size_of::<App>() as u32 | (3 << 16);
                let mut profile = 0isize;
                if find(s, name.as_ptr(), &mut profile, &mut *app) != 0 && global(s, &mut profile) != 0 {
                    return None;
                }
                let mut out = Vec::new();
                for id in [SR_OVERRIDE, RR_OVERRIDE, FG_OVERRIDE, SR_PRESET, RR_PRESET] {
                    let mut st: Box<Setting> = Box::new(std::mem::zeroed());
                    st.version = size_of::<Setting>() as u32 | (1 << 16);
                    // Not set anywhere: the driver's default (off).
                    if get(s, profile, id, &mut *st) == 0 {
                        out.push((id, u32::from_le_bytes(st.current[..4].try_into().ok()?), st.location));
                    }
                }
                Some(out)
            })();
            destroy(s);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(version: Option<&str>, marker: Option<&str>, backup: bool, swapper: bool) -> Found {
        Found { kind: Kind::Sr, path: "x".into(), version: version.and_then(Ver::parse), marker: marker.and_then(Ver::parse), backup, swapper }
    }

    #[test]
    fn versions_parse_and_order() {
        assert_eq!(Ver::parse("310.9.16"), Some(Ver([310, 9, 16, 0])));
        assert_eq!(Ver::parse("v3.7.10.0").unwrap().to_string(), "3.7.10");
        assert!(Ver::parse("310.4.0").unwrap() > Ver::parse("3.8.10.0").unwrap());
        assert_eq!(Ver::parse("x"), None);
    }

    #[test]
    fn older_files_are_updated_never_newer_or_first_generation() {
        let new = Ver::parse("310.9.16").unwrap();
        assert_eq!(keep_reason(&found(Some("3.7.10"), None, false, false), new), None);
        assert!(keep_reason(&found(Some("310.9.16"), None, false, false), new).is_some());
        assert!(keep_reason(&found(Some("311.0.0"), None, false, false), new).is_some(), "never downgrades");
        assert!(keep_reason(&found(Some("1.0.13"), None, false, false), new).unwrap().contains("first generation"));
        assert!(keep_reason(&found(None, None, false, false), new).is_some());
    }

    #[test]
    fn backups_keep_the_games_own_file() {
        // The game's own file: backed up.
        assert_eq!(backup_plan(&found(Some("3.7.10"), None, false, false)), Backup::Write);
        // Gamut's older copy: the backup already holds the original.
        assert_eq!(backup_plan(&found(Some("310.1.0"), Some("310.1.0"), true, false)), Backup::Keep);
        // DLSS Swapper's swap: its .dlsss holds the original.
        assert_eq!(backup_plan(&found(Some("310.1.0"), None, false, true)), Backup::Keep);
        // The game updated Gamut's copy: that's the new original.
        assert_eq!(backup_plan(&found(Some("3.8.0"), Some("310.1.0"), true, false)), Backup::Write);
        // A backup with no marker: never overwritten.
        assert_eq!(backup_plan(&found(Some("310.1.0"), None, true, false)), Backup::Keep);
    }

    #[test]
    fn restore_never_puts_back_an_older_file_over_a_game_update() {
        assert_eq!(restore_plan(&found(Some("310.9.16"), Some("310.9.16"), true, false)), Restore::From(BACKUP));
        assert_eq!(restore_plan(&found(Some("310.9.16"), Some("310.9.16"), false, true)), Restore::From(SWAPPER));
        assert_eq!(restore_plan(&found(Some("3.8.0"), Some("310.9.16"), true, false)), Restore::Stale);
        assert_eq!(restore_plan(&found(Some("310.1.0"), None, false, true)), Restore::From(SWAPPER));
        assert_eq!(restore_plan(&found(Some("3.7.10"), None, false, false)), Restore::Nothing);
    }

    #[test]
    fn swaps_and_restores_files() {
        let dir = std::env::temp_dir().join(format!("gamut-dlss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let game = dir.join(r"bin\nvngx_dlss.dll");
        std::fs::write(&game, b"old").unwrap();
        std::fs::write(dir.join("new.dll"), b"new").unwrap();
        let f = read_found(Kind::Sr, game.clone());
        let v = Ver::parse("310.9.16").unwrap();
        swap(&f, &dir.join("new.dll"), v).unwrap();
        assert_eq!(std::fs::read(&game).unwrap(), b"new");
        assert_eq!(std::fs::read(side(&game, BACKUP)).unwrap(), b"old");
        assert_eq!(std::fs::read_to_string(side(&game, MARKER)).unwrap(), "310.9.16");
        // No version resource in these test files: mark Gamut's copy as current by hand.
        let f = Found { version: Some(v), ..read_found(Kind::Sr, game.clone()) };
        assert_eq!(restore_plan(&f), Restore::From(BACKUP));
        std::fs::rename(side(&game, BACKUP), &game).unwrap();
        assert_eq!(std::fs::read(&game).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_drivers_versions() {
        let cfg = "[dlss]\napp_E658702 = 0.0.0\napp_E658700 = 310.9.16\n\n[dlssg]\napp_E658700 = 310.5.0\n[sl_dlss_0]\napp_E658703 = 2.14.16\n";
        assert_eq!(driver_versions(cfg), [(Kind::Sr, Ver([310, 9, 16, 0])), (Kind::Fg, Ver([310, 5, 0, 0]))]);
        assert_eq!(preset(11).as_deref(), Some("K"));
        assert_eq!(preset(0x00FF_FFFF).as_deref(), Some("recommended"));
        assert_eq!(preset(0), None);
    }

    /// Update and restore on copies of real DLLs: `GAMUT_TMP=<empty folder>` holding `game/nvngx_dlss.dll` (older)
    /// and `cache/nvngx_dlss.dll` (newer). `cargo test -p gamut-core --lib -- --ignored real_update_and_restore --nocapture`
    #[test]
    #[ignore]
    fn real_update_and_restore() {
        let tmp = PathBuf::from(std::env::var("GAMUT_TMP").unwrap());
        let (dll, cache) = (tmp.join("game").join("nvngx_dlss.dll"), tmp.join("cache"));
        let (old, new) = (file_version(&dll).unwrap(), file_version(&cache.join("nvngx_dlss.dll")).unwrap());
        let g = Game { installed: true, install_dir: Some(tmp.join("game").display().to_string()), ..Game::new_custom("Made-up".into(), None) };
        let done = update(&g, &cache).unwrap();
        println!("{done:?}");
        assert_eq!(done, [Done::Updated { kind: Kind::Sr, from: Some(old), to: new }]);
        assert_eq!(file_version(&dll), Some(new));
        assert_eq!(file_version(&side(&dll, BACKUP)), Some(old));
        assert!(matches!(update(&g, &cache).unwrap()[..], [Done::Kept { .. }]), "already current");
        assert_eq!(restore(&g).unwrap(), 1);
        assert_eq!(file_version(&dll), Some(old));
        assert!(!side(&dll, BACKUP).exists() && !side(&dll, MARKER).exists());
    }

    /// `GAMUT_DIR=<game folder> cargo test -p gamut-core --lib -- --ignored scan_folder --nocapture` (read-only).
    #[test]
    #[ignore]
    fn scan_folder() {
        let dir = std::env::var("GAMUT_DIR").unwrap();
        let t = std::time::Instant::now();
        let mut out = Vec::new();
        scan_dir(Path::new(&dir), 8, &mut out);
        println!("{} ms", t.elapsed().as_millis());
        for f in &out {
            println!("{:?} {:?} marker {:?} backup {} swapper {} restore {:?}", f.kind, f.version, f.marker, f.backup, f.swapper, restore_plan(f));
        }
    }

    /// `GAMUT_EXE=<game exe> cargo test -p gamut-core --lib -- --ignored driver_profile --nocapture` (read-only).
    #[test]
    #[ignore]
    fn driver_profile() {
        let exe = std::env::var("GAMUT_EXE").unwrap();
        println!("{:?}", nvapi::settings(Path::new(&exe)));
        println!("{:?}", driver(Path::new(&exe)));
        println!("{:?}", file_version(Path::new(&exe).with_file_name("nvngx_dlss.dll").as_path()));
    }
}
