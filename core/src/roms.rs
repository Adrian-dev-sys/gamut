//! Emulator scanner: finds emulators and their games, and tells known games from new ones (docs/emulators.md).
//! Only names, headers and marker files are read, never whole games. Updates and DLC are left out.
use crate::db::Library;
use crate::health;
use crate::model::{Game, Source};
use crate::scanner::{clean_name, key, wildcard};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Settings, saved in config.toml.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RomScan {
    /// The folder the emulators are in.
    pub dir: String,
    /// A review was finished, so startup scans may be turned on.
    pub reviewed: bool,
    /// Add new games when Gamut starts.
    pub auto: bool,
    /// Games left unticked (`key` form): not offered again unless asked.
    pub ignored: Vec<String>,
    pub emulators: Vec<Emulator>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Emulator {
    /// `Kind::id`.
    pub kind: String,
    pub on: bool,
    pub exe: String,
    /// Its games folder.
    pub games: String,
    /// `{rom}` = the game's file, `{id}` = its title id, `{core}` = RetroArch's core.
    pub args: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Read {
    /// One file per game, for one platform.
    Files(&'static [&'static str], &'static str),
    Dolphin,
    RetroArch,
    Switch,
    Switch2,
    Ps3,
    Ps4,
    Vita,
    WiiU,
    Xbox360,
}

struct Kind {
    id: &'static str,
    name: &'static str,
    /// Exe names without ".exe" (`*` allowed), best first.
    exes: &'static [&'static str],
    /// Usual games folders, looked for from the exe's folder up ("" = the exe's folder).
    games: &'static [&'static str],
    read: Read,
    args: &'static str,
}

const ROMS: &[&str] = &["roms", "games"];
const SWITCH: Read = Read::Switch;

const KINDS: &[Kind] = &[
    Kind { id: "azahar", name: "Azahar", exes: &["azahar"], games: ROMS, read: Read::Files(&["3ds", "cci", "cxi", "3dsx"], "Nintendo 3DS"), args: "\"{rom}\"" },
    Kind { id: "cemu", name: "Cemu", exes: &["cemu", "cemu *"], games: &["mlc01\\usr\\title\\00050000"], read: Read::WiiU, args: "-g \"{rom}\" -f" },
    Kind { id: "citron", name: "Citron", exes: &["citron"], games: ROMS, read: SWITCH, args: "-f -g \"{rom}\"" },
    Kind { id: "desmume", name: "DeSmuME", exes: &["desmume*"], games: ROMS, read: Read::Files(&["nds"], "Nintendo DS"), args: "\"{rom}\"" },
    Kind { id: "dolphin", name: "Dolphin", exes: &["dolphin"], games: ROMS, read: Read::Dolphin, args: "--exec=\"{rom}\" --batch" },
    Kind { id: "duckstation", name: "DuckStation", exes: &["duckstation*"], games: ROMS, read: Read::Files(&["cue", "chd", "pbp", "iso"], "Sony PlayStation"), args: "-batch -fullscreen \"{rom}\"" },
    Kind { id: "eden", name: "Eden", exes: &["eden"], games: ROMS, read: SWITCH, args: "-f -g \"{rom}\"" },
    Kind { id: "lichii", name: "Lichii / Eglantine", exes: &["lichii", "eglantine"], games: &["switch 2 roms", "roms"], read: Read::Switch2, args: "-f -g \"{rom}\"" },
    Kind { id: "fceux", name: "FCEUX", exes: &["fceux*"], games: ROMS, read: Read::Files(&["nes", "fds"], "Nintendo Entertainment System"), args: "\"{rom}\"" },
    Kind { id: "pcsx2", name: "PCSX2", exes: &["pcsx2*"], games: ROMS, read: Read::Files(&["iso", "chd", "cso"], "Sony PlayStation 2"), args: "-fullscreen -- \"{rom}\"" },
    Kind { id: "ppsspp", name: "PPSSPP", exes: &["ppssppwindows64", "ppssppwindows"], games: ROMS, read: Read::Files(&["iso", "cso", "chd", "pbp"], "Sony PlayStation Portable"), args: "\"{rom}\" --fullscreen" },
    Kind { id: "retroarch", name: "RetroArch", exes: &["retroarch"], games: &["downloads\\roms", "roms", "games"], read: Read::RetroArch, args: "-L \".\\cores\\{core}\" \"{rom}\"" },
    Kind { id: "rpcs3", name: "RPCS3", exes: &["rpcs3*"], games: &[""], read: Read::Ps3, args: "\"{rom}\" --no-gui" },
    Kind { id: "ryujinx", name: "Ryujinx", exes: &["ryujinx", "ryujinx.ava"], games: ROMS, read: SWITCH, args: "--fullscreen \"{rom}\"" },
    Kind { id: "shadps4", name: "shadPS4", exes: &["shadps4"], games: ROMS, read: Read::Ps4, args: "-d -g \"{rom}\"" },
    Kind { id: "vita3k", name: "Vita3K", exes: &["vita3k"], games: &["ux0\\app"], read: Read::Vita, args: "-r {id}" },
    Kind { id: "xenia", name: "Xenia", exes: &["xenia", "xenia_canary*"], games: ROMS, read: Read::Xbox360, args: "\"{rom}\"" },
];

/// RetroArch: file type, platform, and the cores to try when no game of that platform has one yet.
const CORES: &[(&[&str], &str, &[&str])] = &[
    (&["gba"], "Nintendo Game Boy Advance", &["mgba", "vbam"]),
    (&["gb"], "Nintendo Game Boy", &["gambatte", "mgba"]),
    (&["gbc"], "Nintendo Game Boy Color", &["gambatte", "mgba"]),
    (&["nes", "fds"], "Nintendo Entertainment System", &["mesen", "nestopia", "fceumm"]),
    (&["smc", "sfc"], "Nintendo SNES", &["snes9x", "bsnes"]),
    (&["n64", "z64", "v64"], "Nintendo 64", &["mupen64plus_next", "parallel_n64"]),
    (&["nds"], "Nintendo DS", &["melonds", "desmume"]),
    (&["md", "gen", "smd"], "Sega Genesis", &["genesis_plus_gx", "picodrive"]),
];

/// Files and folders this deep in a games folder are looked at.
const DEPTH: u32 = 4;
/// Emulators this deep in the emulators folder are found.
const EMU_DEPTH: u32 = 3;

fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

/// `Game::emulator`, or a known emulator's exe with arguments whatever the platform says.
pub fn emulator(g: &Game) -> Option<String> {
    g.emulator().or_else(|| {
        g.args.as_deref().filter(|a| g.source == Source::Custom && !a.trim().is_empty())?;
        let file = g.exe.as_deref()?.trim().rsplit(['\\', '/']).next()?.to_lowercase();
        let stem = file.strip_suffix(".exe")?;
        KINDS.iter().find(|k| k.exes.iter().any(|pat| wildcard(pat, stem))).map(|k| k.name.to_string())
    })
}

/// Whether a lowercase text is an emulator's name.
pub(crate) fn is_emulator(name: &str) -> bool {
    KINDS.iter().any(|k| k.name.to_lowercase() == name || k.exes.contains(&name))
}

impl Emulator {
    pub fn name(&self) -> &str {
        kind(&self.kind).map_or(&self.kind, |k| k.name)
    }
}

/// A game found in a games folder.
#[derive(Debug, Clone, PartialEq)]
struct Rom {
    path: PathBuf,
    /// Title id, when the game has one that the library may use instead of the path.
    id: String,
    name: String,
    platform: String,
    /// The platform was read from the game itself.
    sure: bool,
    /// Its other discs, or other copies with the same title id.
    same: Vec<PathBuf>,
}

impl Rom {
    fn new(path: PathBuf, name: String, platform: &str) -> Self {
        Rom { path, id: String::new(), name, platform: platform.into(), sure: false, same: Vec::new() }
    }
}

/// How a library entry would start a game.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub exe: String,
    pub args: String,
    pub work_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Known,
    New,
    /// The one entry with its name and platform, which has nothing to start (id and name).
    Link(i64, String),
    Fix(Fix),
}

/// What's wrong with the entry that starts a game.
#[derive(Debug, Clone, PartialEq)]
pub struct Fix {
    pub game: i64,
    pub name: String,
    /// Its arguments when scanned; a changed entry is left alone.
    pub old_args: String,
    /// It starts an update instead of the game.
    pub args: Option<String>,
    /// Its platform, and the one the disc says.
    pub platform: Option<(String, String)>,
    /// An entry on the right platform without a launch (id and name): it gets this one's launch, and this one is removed.
    pub keep: Option<(i64, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub emulator: String,
    pub path: PathBuf,
    pub name: String,
    pub platform: String,
    pub launch: Launch,
    pub state: State,
    /// Left unticked in an earlier review.
    pub ignored: bool,
    /// Another entry has its name and platform, so it may be a second copy.
    pub twin: bool,
}

// ---- Emulators ----

/// Looks for emulators in `dir`, keeping the settings of those already listed.
/// Exe and arguments come from the library's games when it has some.
pub fn find_emulators(dir: &Path, old: &[Emulator], games: &[Game]) -> anyhow::Result<Vec<Emulator>> {
    anyhow::ensure!(dir.is_dir(), "Folder not found: {}", dir.display());
    let mut exes = Vec::new();
    find_exes(dir, EMU_DEPTH, &mut exes);
    let mut used: HashMap<String, usize> = HashMap::new();
    for g in games.iter().filter(|g| g.args.as_deref().is_some_and(|a| !a.trim().is_empty())) {
        if let Some(e) = &g.exe {
            *used.entry(key(Path::new(e))).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    for k in KINDS {
        if let Some(e) = old.iter().find(|e| e.kind == k.id) {
            out.push(e.clone());
            continue;
        }
        // The one games use most, else the best name, else the least deep.
        let best = exes
            .iter()
            .filter_map(|(depth, p)| {
                let stem = p.file_stem()?.to_string_lossy().to_lowercase();
                let rank = k.exes.iter().position(|pat| wildcard(pat, &stem))?;
                let n = used.get(&key(p)).copied().unwrap_or(0);
                Some((std::cmp::Reverse(n), rank, *depth, p))
            })
            .min();
        let Some((_, _, _, exe)) = best else { continue };
        let home = exe.parent().unwrap_or(dir);
        let folder = home
            .ancestors()
            .take_while(|a| a.starts_with(dir) && *a != dir)
            .find_map(|a| k.games.iter().map(|g| if g.is_empty() { a.to_path_buf() } else { a.join(g) }).find(|p| p.is_dir()));
        out.push(Emulator {
            kind: k.id.into(),
            on: folder.is_some(),
            exe: exe.display().to_string(),
            games: folder.map(|f| f.display().to_string()).unwrap_or_default(),
            args: learned_args(k, exe, games).unwrap_or_else(|| k.args.into()),
        });
    }
    Ok(out)
}

fn find_exes(dir: &Path, depth: u32, out: &mut Vec<(u32, PathBuf)>) {
    for p in entries(dir) {
        if p.is_dir() {
            if depth > 0 {
                find_exes(&p, depth - 1, out);
            }
        } else if has_ext(&p, &["exe"]) {
            out.push((EMU_DEPTH - depth, p));
        }
    }
}

static CORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[\w-]+_libretro\.dll").unwrap());
static VITA_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bPCS[A-Z]\d{5}\b").unwrap());

/// The arguments most games of this emulator use, as a template.
fn learned_args(k: &Kind, exe: &Path, games: &[Game]) -> Option<String> {
    let exe = key(exe);
    let mut seen: HashMap<String, usize> = HashMap::new();
    for g in games.iter().filter(|g| g.exe.as_deref().is_some_and(|e| key(Path::new(e)) == exe)) {
        let args = g.args.as_deref().unwrap_or("").trim();
        let t = match k.read {
            Read::Vita => VITA_ID.replace(args, "{id}").to_string(),
            _ => g.rom().map(|r| args.replacen(&r, "{rom}", 1)).unwrap_or_default(),
        };
        let t = if k.read == Read::RetroArch { CORE.replace(&t, "{core}").to_string() } else { t };
        if t.contains("{rom}") || t.contains("{id}") {
            *seen.entry(t).or_default() += 1;
        }
    }
    seen.into_iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0))).map(|(t, _)| t)
}

// ---- Scan ----

/// Why an emulator can't be scanned.
fn problem(e: &Emulator) -> Option<String> {
    let (exe, games) = (e.exe.trim(), e.games.trim());
    if !Path::new(exe).is_file() {
        Some(format!("{}: its exe wasn't found.", e.name()))
    } else if games.is_empty() || !Path::new(games).is_dir() {
        Some(format!("{}: its games folder wasn't found.", e.name()))
    } else if !e.args.contains("{rom}") && !e.args.contains("{id}") {
        Some(format!("{}: its arguments need {{rom}} or {{id}}.", e.name()))
    } else {
        None
    }
}

/// Every game of the emulators that are on, compared with the library, and which emulators were skipped.
pub fn scan(s: &RomScan, games: &[Game]) -> (Vec<Found>, Vec<String>) {
    let lib = Index::new(games);
    let mut seen = HashSet::new();
    let (mut out, mut problems) = (Vec::new(), Vec::new());
    for e in s.emulators.iter().filter(|e| e.on) {
        let Some(k) = kind(&e.kind) else { continue };
        if let Some(p) = problem(e) {
            log::warn!("emulator scan: {p}");
            problems.push(p);
            continue;
        }
        let exe = Path::new(e.exe.trim());
        let found = read(k.read, Path::new(e.games.trim()));
        log::info!("emulator scan: {} games for {}", found.len(), k.name);
        for rom in found {
            // Two Switch emulators can share a folder.
            if !seen.insert(key(&rom.path)) {
                continue;
            }
            let mut args = e.args.replace("{rom}", &rom.path.display().to_string()).replace("{id}", &rom.id);
            let state = lib.state(&rom);
            if args.contains("{core}") {
                match lib.core(&rom.platform, exe) {
                    Some(c) => args = args.replace("{core}", &c),
                    None if state == State::Known => {}
                    None => {
                        log::warn!("emulator scan: no RetroArch core for {}: {}", rom.platform, rom.path.display());
                        continue;
                    }
                }
            }
            out.push(Found {
                emulator: k.name.into(),
                launch: Launch { exe: exe.display().to_string(), args, work_dir: exe.parent().map(|p| p.display().to_string()) },
                ignored: s.ignored.contains(&key(&rom.path)),
                twin: state == State::New && lib.named(&rom.name, &rom.platform).next().is_some(),
                state,
                path: rom.path,
                name: rom.name,
                platform: rom.platform,
            });
        }
    }
    (out, problems)
}

/// What a startup scan adds: only clearly new games, and only after a review. Never links or fixes.
pub fn auto_scan(s: &RomScan, games: &[Game]) -> Vec<Found> {
    if !s.auto || !s.reviewed {
        return Vec::new();
    }
    scan(s, games).0.into_iter().filter(|f| f.state == State::New && !f.ignored && !f.twin).collect()
}

/// A visible entry with nothing to start, and no store it comes from.
fn unlaunchable(g: &Game) -> bool {
    let exe = g.exe.as_deref().is_none_or(|e| e.trim().is_empty());
    g.source == Source::Custom && !g.installed && !g.hidden && exe && health::store(g).is_empty()
}

/// Has nothing of the user's that removing it would lose (`Library::move_launch` moves the rest).
fn removable(g: &Game) -> bool {
    let own = [&g.notes, &g.tags, &g.actions, &g.script_before, &g.script_after, &g.save_dir, &g.display, &g.links, &g.manual, &g.sort_name];
    let status = g.completion.as_deref().is_none_or(|c| c.trim().is_empty() || c == "Not Played");
    let set = !status || g.user_score.is_some() || g.specialk.is_some() || g.reshade.is_some() || g.dlss.is_some() || g.auto_hdr || g.hidden;
    g.source == Source::Custom && !set && health::store(g).is_empty() && own.iter().all(|v| v.as_deref().is_none_or(|s| s.trim().is_empty()))
}

/// What `apply` did.
#[derive(Debug, Default, PartialEq)]
pub struct Applied {
    pub added: usize,
    pub linked: usize,
    pub fixed: usize,
    /// Duplicates whose launch moved to the entry that's kept; still to be removed.
    pub remove: Vec<i64>,
    /// Entries that changed since the scan, left alone.
    pub skipped: usize,
}

/// Makes the picked changes, checking first that the entries are still as they were scanned.
pub fn apply(lib: &mut Library, picked: &[Found]) -> anyhow::Result<Applied> {
    let mut done = Applied::default();
    let roms: HashSet<String> = lib.all()?.iter().filter_map(Game::rom).map(|r| key(Path::new(&r))).collect();
    let new: Vec<&Found> = picked.iter().filter(|f| f.state == State::New).collect();
    let add: Vec<_> = new.iter().filter(|f| !roms.contains(&key(&f.path))).map(|f| (f.name.clone(), f.platform.clone(), f.launch.clone())).collect();
    done.skipped += new.len() - add.len();
    done.added = lib.add_roms(&add)?;
    for f in picked {
        match &f.state {
            State::Link(id, _) => {
                if lib.get(*id)?.is_some_and(|g| unlaunchable(&g) && g.platform.as_deref() == Some(&f.platform)) {
                    lib.set_launch(*id, &f.launch)?;
                    done.linked += 1;
                } else {
                    done.skipped += 1;
                }
            }
            State::Fix(x) => {
                let same = |g: &Game| {
                    g.args.as_deref().unwrap_or("") == x.old_args && x.platform.as_ref().is_none_or(|(old, _)| g.platform.as_deref().unwrap_or("") == old)
                };
                let Some(mut g) = lib.get(x.game)?.filter(same) else {
                    done.skipped += 1;
                    continue;
                };
                if let (Some((keep, _)), Some((_, platform))) = (&x.keep, &x.platform) {
                    let ok = |k: &Game| unlaunchable(k) && k.platform.as_ref() == Some(platform);
                    if !removable(&g) || !lib.get(*keep)?.is_some_and(|k| ok(&k)) {
                        done.skipped += 1;
                        continue;
                    }
                    lib.move_launch(*keep, x.game)?;
                    done.remove.push(x.game);
                } else {
                    if let Some((_, p)) = &x.platform {
                        g.platform = Some(p.clone());
                    }
                    if let Some(a) = &x.args {
                        // The size was the update's.
                        (g.args, g.install_size) = (Some(a.clone()), None);
                    }
                    lib.update_user_fields(&g)?;
                }
                done.fixed += 1;
            }
            State::New | State::Known => {}
        }
    }
    log::info!("emulator scan: {} added, {} linked, {} fixed, {} duplicates, {} skipped", done.added, done.linked, done.fixed, done.remove.len(), done.skipped);
    Ok(done)
}

struct Index<'a> {
    games: &'a [Game],
    /// ROM path (`key` form) and title id -> games that start it.
    roms: HashMap<String, Vec<usize>>,
    ids: HashMap<String, Vec<usize>>,
    names: HashMap<String, Vec<usize>>,
}

impl<'a> Index<'a> {
    fn new(games: &'a [Game]) -> Self {
        let mut x = Index { games, roms: HashMap::new(), ids: HashMap::new(), names: HashMap::new() };
        for (i, g) in games.iter().enumerate() {
            x.names.entry(health::name_key(&g.name)).or_default().push(i);
            if let Some(m) = VITA_ID.find(g.args.as_deref().unwrap_or("")) {
                x.ids.entry(m.as_str().into()).or_default().push(i);
            }
            if let Some(rom) = g.rom() {
                x.roms.entry(key(Path::new(&rom))).or_default().push(i);
                if let Some((base, part)) = switch_id(&rom) {
                    // DLC entries aren't the game.
                    if part != Part::Dlc {
                        x.ids.entry(base).or_default().push(i);
                    }
                }
            }
        }
        x
    }

    fn named<'b>(&'b self, name: &str, platform: &'b str) -> impl Iterator<Item = &'a Game> + 'b {
        let found = self.names.get(&health::name_key(name)).map_or(&[][..], |v| v.as_slice());
        found.iter().map(|&i| &self.games[i]).filter(move |g| g.platform.as_deref() == Some(platform))
    }

    /// The only entry with this name and platform, if it has nothing to start.
    fn unset(&self, name: &str, platform: &str) -> Option<(i64, String)> {
        let mut all = self.named(name, platform);
        let g = all.next().filter(|g| unlaunchable(g))?;
        all.next().is_none().then(|| (g.id, g.name.clone()))
    }

    fn state(&self, rom: &Rom) -> State {
        if let Some(v) = self.roms.get(&key(&rom.path)) {
            let g = &self.games[v[0]];
            let disc = |p: &str| p == "Nintendo GameCube" || p == "Nintendo Wii";
            let old = g.platform.as_deref().unwrap_or("");
            if v.len() == 1 && rom.sure && disc(old) && old != rom.platform {
                let keep = self.unset(&g.name, &rom.platform).filter(|_| removable(g));
                let old_args = g.args.clone().unwrap_or_default();
                let platform = Some((old.to_string(), rom.platform.clone()));
                return State::Fix(Fix { game: g.id, name: g.name.clone(), old_args, args: None, platform, keep });
            }
            return State::Known;
        }
        if rom.same.iter().any(|p| self.roms.contains_key(&key(p))) {
            return State::Known;
        }
        if let Some(v) = self.ids.get(&rom.id) {
            let g = &self.games[v[0]];
            // This entry starts the update; the game itself is right here.
            if let Some(old) = g.rom().filter(|r| v.len() == 1 && switch_id(r).is_some_and(|(_, p)| p == Part::Update)) {
                let old_args = g.args.clone().unwrap_or_default();
                let args = old_args.replacen(&old, &rom.path.display().to_string(), 1);
                return State::Fix(Fix { game: g.id, name: g.name.clone(), old_args, args: Some(args), platform: None, keep: None });
            }
            return State::Known;
        }
        // Any other entry of that name means this may be a second copy (`Found::twin`).
        self.unset(&rom.name, &rom.platform).map_or(State::New, |(id, name)| State::Link(id, name))
    }

    /// The core most games of a platform use, else the first usual one that's there.
    fn core(&self, platform: &str, exe: &Path) -> Option<String> {
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for g in self.games.iter().filter(|g| g.platform.as_deref() == Some(platform)) {
            if let Some(m) = CORE.find(g.args.as_deref().unwrap_or("")) {
                *seen.entry(m.as_str()).or_default() += 1;
            }
        }
        if let Some((c, _)) = seen.into_iter().max_by_key(|(c, n)| (*n, std::cmp::Reverse(*c))) {
            return Some(c.into());
        }
        let cores = exe.parent()?.join("cores");
        let usual = CORES.iter().find(|c| c.1 == platform)?.2;
        usual.iter().map(|c| format!("{c}_libretro.dll")).find(|c| cores.join(c).is_file())
    }
}

// ---- Games ----

fn read(how: Read, dir: &Path) -> Vec<Rom> {
    let mut out = match how {
        Read::Files(exts, platform) => files(dir, exts).into_iter().map(|p| Rom::new(p.clone(), rom_name(&p), platform)).collect(),
        Read::Dolphin => files(dir, &["rvz", "iso", "gcz", "wbfs", "ciso", "wia", "gcm"])
            .into_iter()
            .map(|p| {
                let platform = disc_platform(&head(&p, 0, 0x60));
                Rom { sure: platform.is_some(), ..Rom::new(p.clone(), rom_name(&p), platform.unwrap_or("")) }
            })
            .collect(),
        Read::RetroArch => CORES
            .iter()
            .flat_map(|(exts, platform, _)| files(dir, exts).into_iter().map(|p| Rom::new(p.clone(), rom_name(&p), platform)))
            .collect(),
        Read::Switch => switch(files(dir, &["nsp", "xci"])),
        Read::Switch2 => switch2(dir),
        Read::Ps3 => ps3(dir),
        Read::Ps4 => entries(dir).into_iter().filter_map(|d| sony(&d, "sce_sys\\param.sfo", "eboot.bin", &["gd"], "Sony PlayStation 4")).collect(),
        Read::Vita => entries(dir).into_iter().filter_map(|d| sony(&d, "sce_sys\\param.sfo", "eboot.bin", &["gd", "gp"], "Sony PlayStation Vita")).collect(),
        Read::WiiU => entries(dir).into_iter().filter_map(|d| wiiu(&d)).collect(),
        Read::Xbox360 => {
            let mut v = Vec::new();
            xbox360(dir, true, DEPTH, &mut v);
            v
        }
    };
    out.sort_by(|a, b| a.path.cmp(&b.path));
    group_discs(out)
}

/// A folder's contents, sorted, without hidden names.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| !p.file_name().unwrap_or_default().to_string_lossy().starts_with('.')).collect();
    v.sort();
    v
}

fn has_ext(p: &Path, exts: &[&str]) -> bool {
    p.extension().is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn files(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    files_except(dir, exts, &mut |_| false)
}

/// Doesn't look inside the folders `skip` picks.
fn files_except(dir: &Path, exts: &[&str], skip: &mut dyn FnMut(&Path) -> bool) -> Vec<PathBuf> {
    fn walk(dir: &Path, exts: &[&str], skip: &mut dyn FnMut(&Path) -> bool, depth: u32, out: &mut Vec<PathBuf>) {
        for p in entries(dir) {
            if has_ext(&p, exts) && p.is_file() {
                out.push(p);
            } else if depth > 0 && p.is_dir() && !skip(&p) {
                walk(&p, exts, skip, depth - 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, exts, skip, DEPTH, &mut out);
    out
}

/// `len` bytes of a file (fewer at its end).
fn head(p: &Path, at: u64, len: u64) -> Vec<u8> {
    let mut b = Vec::new();
    if let Ok(mut f) = std::fs::File::open(p) {
        if f.seek(SeekFrom::Start(at)).is_ok() {
            let _ = f.take(len).read_to_end(&mut b);
        }
    }
    b
}

/// GameCube or Wii, from a disc image's header.
fn disc_platform(b: &[u8]) -> Option<&'static str> {
    const GC: &str = "Nintendo GameCube";
    const WII: &str = "Nintendo Wii";
    let at = |i: usize| b.get(i..i + 4).unwrap_or_default();
    match at(0) {
        b"RVZ\x01" | b"WIA\x01" => match at(0x48) {
            [0, 0, 0, 1] => Some(GC),
            [0, 0, 0, 2] => Some(WII),
            _ => None,
        },
        b"WBFS" => Some(WII),
        // GCZ
        [0x01, 0xC0, 0x0B, 0xB1] => match at(4) {
            [0, 0, 0, 0] => Some(GC),
            [1, 0, 0, 0] => Some(WII),
            _ => None,
        },
        _ if at(0x18) == [0x5D, 0x1C, 0x9E, 0xA3] => Some(WII),
        _ if at(0x1C) == [0xC2, 0x33, 0x9F, 0x3D] => Some(GC),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    Game,
    Update,
    Dlc,
}

/// The game's title id and which part of it a Switch file is, from the "[0100…]" in its name.
fn switch_id(path: &str) -> Option<(String, Part)> {
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([0-9A-Fa-f]{16})\]").unwrap());
    let name = path.rsplit(['\\', '/']).next()?;
    let id = u64::from_str_radix(&ID.captures(name)?[1], 16).ok()?;
    let part = match id & 0x1FFF {
        0 => Part::Game,
        0x800 => Part::Update,
        _ => Part::Dlc,
    };
    Some((format!("{:016X}", id & !0x1FFF), part))
}

fn switch(files: Vec<PathBuf>) -> Vec<Rom> {
    static EXTRA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(update|dlcs?)\b").unwrap());
    let mut out: Vec<Rom> = Vec::new();
    for p in files {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut rom = Rom::new(p.clone(), rom_name(&p), "Nintendo Switch");
        match switch_id(&name) {
            Some((id, Part::Game)) => rom.id = id,
            Some(_) => continue,
            // "Game + Update" holds the game too.
            None if EXTRA.is_match(&name) && !name.contains('+') => continue,
            None => {}
        }
        match out.iter_mut().find(|r| !rom.id.is_empty() && r.id == rom.id) {
            Some(r) => r.same.push(p),
            None => out.push(rom),
        }
    }
    out
}

/// .nup files (a game with its updates and DLC) and unpacked games.
fn switch2(dir: &Path) -> Vec<Rom> {
    const P: &str = "Nintendo Switch 2";
    let mut out = Vec::new();
    let nups = files_except(dir, &["nup"], &mut |d| {
        let Some(mains) = unpacked(d) else { return false };
        let name = title(&d.file_name().unwrap_or_default().to_string_lossy());
        let mut mains = mains.into_iter();
        match mains.next() {
            Some(main) => out.push(Rom { same: mains.collect(), ..Rom::new(main, name, P) }),
            None => log::warn!("emulator scan: nothing in {} has all the game's files", d.display()),
        }
        true
    });
    out.extend(nups.into_iter().map(|p| Rom::new(p.clone(), rom_name(&p), P)));
    out
}

/// None: not an unpacked Switch game. Else each `exefs\main` that has all it needs to start, best first:
/// the game's own, then the newest update's. An update on top of a whole game may hold only the changed files;
/// one without it holds everything.
fn unpacked(dir: &Path) -> Option<Vec<PathBuf>> {
    let updates = entries(&dir.join("updates")).into_iter();
    let mut updates: Vec<(u64, PathBuf)> = updates.filter_map(|p| Some((p.file_name()?.to_str()?.parse().ok()?, p))).collect();
    updates.sort_by_key(|u| std::cmp::Reverse(u.0));
    let parts = [dir.to_path_buf(), dir.join("base")].into_iter().chain(updates.into_iter().map(|u| u.1));
    let parts: Vec<PathBuf> = parts.filter(|p| p.join("exefs").is_dir()).collect();
    let whole = |p: &PathBuf| {
        let exefs = p.join("exefs");
        let data = p.join("romfs").is_dir() || entries(&exefs).iter().any(|f| has_ext(f, &["romfs"]));
        data && exefs.join("main").is_file() && exefs.join("main.npdm").is_file()
    };
    (!parts.is_empty()).then(|| parts.iter().filter(|p| whole(p)).map(|p| p.join("exefs\\main")).collect())
}

/// The unpacked game's folder that an `exefs\main` is in: itself, its base or one of its updates.
pub fn unpacked_folder(main: &Path) -> Option<&Path> {
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n));
    let exefs = main.parent().filter(|p| named(main, "main") && named(p, "exefs"))?;
    let dir = exefs.parent()?;
    let up = dir.parent()?;
    let version = dir.file_name()?.to_str()?.bytes().all(|b| b.is_ascii_digit());
    Some(if named(dir, "base") {
        up
    } else if version && named(up, "updates") {
        up.parent()?
    } else {
        dir
    })
}

/// The text values of a PARAM.SFO.
fn sfo(p: &Path) -> HashMap<String, String> {
    let b = head(p, 0, 1 << 20);
    let u32_at = |i: usize| b.get(i..i + 4).map(|x| u32::from_le_bytes(x.try_into().unwrap()) as usize);
    let u16_at = |i: usize| b.get(i..i + 2).map(|x| u16::from_le_bytes(x.try_into().unwrap()) as usize);
    let text = |from: usize, len: usize| {
        let s = b.get(from..from.checked_add(len)?.min(b.len()))?;
        Some(String::from_utf8_lossy(s.split(|c| *c == 0).next()?).into_owned())
    };
    let parse = || {
        let mut out = HashMap::new();
        if !b.starts_with(b"\0PSF") {
            return None;
        }
        let (keys, data, n) = (u32_at(8)?, u32_at(12)?, u32_at(16)?.min(512));
        for i in 0..n {
            let e = 20 + i * 16;
            if u16_at(e + 2)? == 0x0204 {
                out.insert(text(keys + u16_at(e)?, 64)?, text(data + u32_at(e + 12)?, u32_at(e + 4)?)?);
            }
        }
        Some(out)
    };
    parse().unwrap_or_default()
}

/// A game folder with a PARAM.SFO of one of these categories (patches and game data have others).
fn sony(dir: &Path, info: &str, exe: &str, categories: &[&str], platform: &str) -> Option<Rom> {
    let (info, exe) = (sfo(&dir.join(info)), dir.join(exe));
    if !categories.contains(&info.get("CATEGORY")?.as_str()) || !exe.is_file() {
        return None;
    }
    let folder = dir.file_name()?.to_string_lossy().to_string();
    // An unpacked patch can call itself a game too ("CUSA00001-patch").
    let id = info.get("TITLE_ID").cloned().unwrap_or_default();
    if !id.is_empty() && folder.starts_with(&format!("{id}-")) {
        return None;
    }
    let name = info.get("TITLE").map(|t| tidy(t)).filter(|t| !t.is_empty()).unwrap_or(folder);
    Some(Rom { id, ..Rom::new(exe, name, platform) })
}

/// `dir` is RPCS3's own folder: discs in games\ and dev_hdd0\disc, installed games in dev_hdd0\game.
fn ps3(dir: &Path) -> Vec<Rom> {
    const P: &str = "Sony PlayStation 3";
    let discs = ["games", "dev_hdd0\\disc"].iter().flat_map(|d| entries(&dir.join(d)));
    let discs = discs.filter_map(|d| sony(&d.join("PS3_GAME"), "PARAM.SFO", "USRDIR\\EBOOT.BIN", &["DG"], P));
    let installed = entries(&dir.join("dev_hdd0\\game")).into_iter();
    discs.chain(installed.filter_map(|d| sony(&d, "PARAM.SFO", "USRDIR\\EBOOT.BIN", &["HG"], P))).collect()
}

fn wiiu(dir: &Path) -> Option<Rom> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<longname_en[^>]*>([^<]*)").unwrap());
    let exe = entries(&dir.join("code")).into_iter().find(|p| has_ext(p, &["rpx"]))?;
    let xml = String::from_utf8_lossy(&head(&dir.join("meta\\meta.xml"), 0, 1 << 20)).into_owned();
    let name = NAME.captures(&xml).map(|c| tidy(&c[1].replace("&apos;", "'").replace("&quot;", "\"").replace("&amp;", "&")));
    let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| rom_name(&exe));
    Some(Rom::new(exe, name, "Nintendo Wii U"))
}

/// Unpacked games (default.xex), disc images and packages, without looking inside an unpacked game.
fn xbox360(dir: &Path, top: bool, depth: u32, out: &mut Vec<Rom>) {
    const P: &str = "Microsoft Xbox 360";
    let all = entries(dir);
    let sub = |n: &str| all.iter().any(|p| p.is_dir() && p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n)));
    // A recompilation project with the game's files in it.
    if !top && sub("assets") && sub("builds") {
        return;
    }
    if let Some(xex) = all.iter().find(|p| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case("default.xex"))) {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
        out.push(Rom::new(xex.clone(), name, P));
        return;
    }
    for p in all {
        if p.is_dir() {
            if depth > 0 {
                xbox360(&p, false, depth - 1, out);
            }
        } else if has_ext(&p, &["iso", "zar"]) {
            out.push(Rom::new(p.clone(), rom_name(&p), P));
        } else if p.extension().is_none() {
            if let Some(name) = package_title(&head(&p, 0, 0x1800)) {
                out.push(Rom::new(p, name, P));
            }
        }
    }
}

/// The title of an Xbox 360 package that holds a game (not an update, DLC or a save).
fn package_title(b: &[u8]) -> Option<String> {
    if !matches!(b.get(..4)?, b"LIVE" | b"PIRS" | b"CON ") {
        return None;
    }
    // Arcade, game on demand, installed disc.
    if !matches!(u32::from_be_bytes(b.get(0x344..0x348)?.try_into().ok()?), 0xD_0000 | 0x7000 | 0x4000) {
        return None;
    }
    let text = |at: usize| {
        let units: Vec<u16> = b.get(at..at + 0x80)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        Some(tidy(&String::from_utf16_lossy(&units))).filter(|t| !t.is_empty())
    };
    text(0x1691).or_else(|| text(0x411))
}

/// One line, without ™ and ®.
fn tidy(s: &str) -> String {
    s.replace(['™', '®', '©'], "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "Last Story, The (USA) (En,Fr).rvz" -> "The Last Story".
fn rom_name(p: &Path) -> String {
    title(&p.file_stem().unwrap_or_default().to_string_lossy())
}

fn title(stem: &str) -> String {
    static GROUPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\([^)]*\)|\[[^\]]*\]").unwrap());
    static PARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s*\+\s*(update|dlc)\b.*$").unwrap());
    static END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)([ _]v\d+(\.\d+)+[a-z]?|[ -]sw2)$").unwrap());
    static THE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([^,]+), (The|A|An)\b(.*)$").unwrap());
    let s = GROUPS.replace_all(stem, " ");
    let s = PARTS.replace(s.trim(), "");
    let s = tidy(&END.replace(s.trim(), ""));
    let s = THE.replace(&s, "$2 $1$3").to_string();
    // Scene-style names have no spaces.
    let s = if s.contains(' ') { s } else { clean_name(&s) };
    if s.is_empty() { stem.to_string() } else { s }
}

// ---- Discs ----

static DISC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\((?:disc|disk|cd) ?(\d{1,2})(?: of \d{1,2})?\)").unwrap());

/// What comes before "(Disc 2)" in a file name, and the 2.
fn disc_of(p: &Path) -> Option<(String, u32)> {
    let name = p.file_name()?.to_string_lossy().to_string();
    let c = DISC.captures(&name)?;
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    Some((format!("{}|{ext}", name[..c.get(0)?.start()].trim().to_lowercase()), c[1].parse().ok()?))
}

/// Keeps one entry per game, its first disc.
fn group_discs(roms: Vec<Rom>) -> Vec<Rom> {
    let mut out: Vec<Rom> = Vec::new();
    let mut at: HashMap<(PathBuf, String), usize> = HashMap::new();
    for r in roms {
        let Some((name, n)) = disc_of(&r.path) else {
            out.push(r);
            continue;
        };
        let k = (r.path.parent().unwrap_or(Path::new("")).to_path_buf(), name);
        let Some(&i) = at.get(&k) else {
            at.insert(k, out.len());
            out.push(r);
            continue;
        };
        let first = &mut out[i];
        if disc_of(&first.path).is_some_and(|(_, m)| n < m) {
            let Rom { path, mut same, .. } = std::mem::replace(first, r);
            same.push(path);
            first.same = same;
        } else {
            first.same.push(r.path);
        }
    }
    out
}

/// May have several discs: cheap, without touching the disk.
pub fn has_discs(g: &Game) -> bool {
    g.installed && g.source == Source::Custom && g.args.as_deref().is_some_and(|a| DISC.is_match(a))
}

/// A game's discs as (number, path) when it has at least two, in order, without those `others` start.
/// Reads its folder.
pub fn discs(g: &Game, others: &[Game]) -> Vec<(u32, String)> {
    let Some(rom) = g.rom() else { return Vec::new() };
    let rom = Path::new(&rom);
    let (Some((name, _)), Some(dir)) = (disc_of(rom), rom.parent()) else { return Vec::new() };
    let mut v: Vec<(u32, String)> = entries(dir)
        .into_iter()
        .filter_map(|p| disc_of(&p).filter(|(n, _)| *n == name).map(|(_, i)| (i, p.display().to_string())))
        .collect();
    let taken: HashSet<String> = others.iter().filter(|o| o.id != g.id).filter_map(Game::rom).map(|r| key(Path::new(&r))).collect();
    v.retain(|(_, p)| key(Path::new(p)) == key(rom) || !taken.contains(&key(Path::new(p))));
    v.sort();
    v.dedup_by_key(|d| d.0);
    if v.len() > 1 { v } else { Vec::new() }
}

/// The game, started with another disc (only for this launch).
pub fn with_disc(g: &Game, disc: &str) -> Game {
    let args = match (g.args.as_deref(), g.rom()) {
        (Some(a), Some(rom)) => Some(a.replacen(&rom, disc, 1)),
        (a, _) => a.map(String::from),
    };
    Game { args, ..g.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for one test, removed afterwards.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Self {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("gamut-roms-{name}-{}-{t}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Tmp(dir)
        }

        fn file(&self, path: &str, data: &[u8]) -> PathBuf {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, data).unwrap();
            p
        }

        fn path(&self, p: &str) -> String {
            self.0.join(p).display().to_string()
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn game(id: i64, name: &str, platform: &str, exe: &str, args: &str) -> Game {
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
        Game { id, platform: opt(platform), args: opt(args), installed: !exe.is_empty(), exe: opt(exe), ..Game::new_custom(name.into(), None) }
    }

    fn make_sfo(category: &str, id: &str, title: &str) -> Vec<u8> {
        let vals = [("CATEGORY", category), ("TITLE", title), ("TITLE_ID", id)];
        let (mut keys, mut data, mut index) = (Vec::new(), Vec::new(), Vec::new());
        for (k, v) in vals {
            index.extend((keys.len() as u16).to_le_bytes());
            index.extend(0x0204u16.to_le_bytes());
            index.extend((v.len() as u32 + 1).to_le_bytes());
            index.extend((v.len() as u32 + 1).to_le_bytes());
            index.extend((data.len() as u32).to_le_bytes());
            keys.extend(k.bytes().chain([0]));
            data.extend(v.bytes().chain([0]));
        }
        let key_at = 20 + index.len() as u32;
        let mut b = b"\0PSF\x01\x01\0\0".to_vec();
        b.extend(key_at.to_le_bytes());
        b.extend((key_at + keys.len() as u32).to_le_bytes());
        b.extend((vals.len() as u32).to_le_bytes());
        [b, index, keys, data].concat()
    }

    fn package(content: u32, title: &str) -> Vec<u8> {
        let mut b = vec![0; 0x1800];
        b[..4].copy_from_slice(b"LIVE");
        b[0x344..0x348].copy_from_slice(&content.to_be_bytes());
        for (i, c) in title.encode_utf16().enumerate() {
            b[0x411 + i * 2..][..2].copy_from_slice(&c.to_be_bytes());
        }
        b
    }

    fn names(v: &[Rom]) -> Vec<&str> {
        v.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn names_are_cleaned() {
        for (file, name) in [
            ("Last Quest, The (USA) (En,Fr,Es).rvz", "The Last Quest"),
            ("Hero of Time, The - Moon (Europe) (Rev 1).cci", "The Hero of Time - Moon"),
            ("Star Saga - Episode I (USA) (Disc 1).iso", "Star Saga - Episode I"),
            ("Ape World + Update 3.2.0 + DLC.nup", "Ape World"),
            ("Ape World + Star Pack (Switch 2).nup", "Ape World + Star Pack"),
            ("Monster Z-A-SW2.nup", "Monster Z-A"),
            ("AirRidersExtra_v1.3.3.nup", "Air Riders Extra"),
            ("Battle [0100000000010000][v0].nsp", "Battle"),
            ("(Demo).iso", "(Demo)"),
        ] {
            assert_eq!(rom_name(Path::new(file)), name);
        }
    }

    #[test]
    fn switch_updates_and_dlc_are_left_out() {
        assert_eq!(switch_id(r"D:\[0100000000010800]\A [01000000000B8000][v0].nsp"), Some(("01000000000B8000".into(), Part::Game)));
        assert_eq!(switch_id("A [01000000000B8800].nsp"), Some(("01000000000B8000".into(), Part::Update)));
        assert_eq!(switch_id("A [01000000000b9001].nsp"), Some(("01000000000B8000".into(), Part::Dlc)));
        assert_eq!(switch_id("A.nsp"), None);
        let files = [
            "A [01000000000B8000][v0].nsp", "A [01000000000B8800][v1].nsp", "A [01000000000B9001].nsp", "A copy [01000000000B8000].xci",
            "B.nsp", "B Update v1.nsp", "B [DLC Pack].nsp", "C + Update.nsp",
        ];
        let found = switch(files.map(PathBuf::from).to_vec());
        assert_eq!(names(&found), ["A", "B", "C"]);
        assert_eq!(found[0].same, [PathBuf::from("A copy [01000000000B8000].xci")]);
    }

    #[test]
    fn unpacked_switch_2_games_start_what_has_all_their_files() {
        let t = Tmp::new("sw2");
        let part = |dir: &str, files: &[&str]| files.iter().for_each(|f| _ = t.file(&format!("{dir}/{f}"), b""));
        const ALL: &[&str] = &["exefs/main", "exefs/main.npdm", "romfs/data.bin"];
        // Everything is in the updates: the newest whole one.
        part("Only Updates_v2.0.1a/base", &["exefs/.listing"]);
        part("Only Updates_v2.0.1a/updates/65536", ALL);
        part("Only Updates_v2.0.1a/updates/655360", ALL);
        part("Only Updates_v2.0.1a/updates/917504", &["exefs/main", "exefs/main.npdm"]);
        part("Only Updates_v2.0.1a/updates/999999_old", ALL);
        // A whole game comes before its updates.
        part("Both/base", ALL);
        part("Both/updates/65536", ALL);
        part("deeper/Dr. Plain", &["exefs/main", "exefs/main.npdm", "exefs/data.romfs"]);
        // Nothing can start, and nothing inside an unpacked game is a game.
        part("Broken", &["exefs/main", "romfs/Extra.nup", "romfs/Inner/exefs/main", "romfs/Inner/exefs/main.npdm", "romfs/Inner/romfs/a"]);
        part("updates", &["notes.txt"]);
        part(".", &["Packed Update.nup"]);
        let found = read(Read::Switch2, &t.0);
        let got: Vec<_> = found.iter().map(|r| (r.name.as_str(), r.path.strip_prefix(&t.0).unwrap().display().to_string())).collect();
        let want = [
            ("Both", r"Both\base\exefs\main"),
            ("Only Updates", r"Only Updates_v2.0.1a\updates\655360\exefs\main"),
            ("Packed Update", "Packed Update.nup"),
            ("Dr. Plain", r"deeper\Dr. Plain\exefs\main"),
        ];
        assert_eq!(got, want.map(|(n, p)| (n, p.to_string())));
        assert!(found.iter().all(|r| r.platform == "Nintendo Switch 2"));
        // Its size is the whole game's, updates included.
        for (main, folder) in [
            (r"D:\r\G\updates\655360\exefs\main", Some(r"D:\r\G")),
            (r"D:\r\G\Base\ExeFS\main", Some(r"D:\r\G")),
            (r"D:\r\G\exefs\main", Some(r"D:\r\G")),
            (r"D:\r\base\G.iso", None),
            (r"D:\r\G\main", None),
        ] {
            assert_eq!(unpacked_folder(Path::new(main)), folder.map(Path::new), "{main}");
        }
        // An entry set to start another of its updates is the same game.
        let other = t.path(r"Both\updates\65536\exefs\main");
        let g = game(1, "Renamed", "Nintendo Switch 2", "e.exe", &format!("-f -g \"{other}\""));
        assert_eq!(Index::new(&[g]).state(&found[0]), State::Known);
    }

    #[test]
    fn disc_headers_tell_gamecube_from_wii() {
        let at = |i: usize, v: &[u8], start: &[u8]| {
            let mut b = vec![0; 0x60];
            b[..start.len()].copy_from_slice(start);
            b[i..i + v.len()].copy_from_slice(v);
            b
        };
        let (gc, wii) = (Some("Nintendo GameCube"), Some("Nintendo Wii"));
        assert_eq!(disc_platform(&at(0x48, &[0, 0, 0, 1], b"RVZ\x01")), gc);
        assert_eq!(disc_platform(&at(0x48, &[0, 0, 0, 2], b"RVZ\x01")), wii);
        assert_eq!(disc_platform(&at(4, &[0], &[0x01, 0xC0, 0x0B, 0xB1])), gc);
        assert_eq!(disc_platform(&at(4, &[1], &[0x01, 0xC0, 0x0B, 0xB1])), wii);
        assert_eq!(disc_platform(&at(0x18, &[0x5D, 0x1C, 0x9E, 0xA3], b"GAME")), wii);
        assert_eq!(disc_platform(&at(0x1C, &[0xC2, 0x33, 0x9F, 0x3D], b"GAME")), gc);
        assert_eq!(disc_platform(&at(4, &[9], b"WBFS")), wii);
        assert_eq!((disc_platform(&[0; 0x60]), disc_platform(b"RVZ\x01")), (None, None));
    }

    #[test]
    fn unpacked_games_are_found_without_patches_and_data() {
        let t = Tmp::new("unpacked");
        // PS3: discs, installed games, and a disc's game data.
        for (dir, cat, title) in [
            ("ps3/games/Disc Game/PS3_GAME", "DG", "Disc\nGame™"),
            ("ps3/dev_hdd0/game/NPUA00001", "HG", "Installed"),
            ("ps3/dev_hdd0/game/BLUS00001", "GD", "Disc Game Patch"),
        ] {
            t.file(&format!("{dir}/PARAM.SFO"), &make_sfo(cat, "X", title));
            t.file(&format!("{dir}/USRDIR/EBOOT.BIN"), b"");
        }
        assert_eq!(names(&read(Read::Ps3, &t.0.join("ps3"))), ["Installed", "Disc Game"]);
        // PS4 and Vita.
        for (dir, cat) in [("ps4/CUSA00001", "gd"), ("ps4/CUSA00001-patch", "gp"), ("ps4/CUSA00001-mods", "gd"), ("vita/PCSE00001", "gp")] {
            t.file(&format!("{dir}/sce_sys/param.sfo"), &make_sfo(cat, &dir.rsplit('/').next().unwrap()[..9], "Game"));
            t.file(&format!("{dir}/eboot.bin"), b"");
        }
        let ps4 = read(Read::Ps4, &t.0.join("ps4"));
        assert!(ps4.len() == 1 && ps4[0].path.ends_with("CUSA00001\\eboot.bin"), "{ps4:?}");
        assert_eq!(read(Read::Vita, &t.0.join("vita"))[0].id, "PCSE00001");
        // Wii U.
        t.file("wiiu/1/code/a.rpx", b"");
        t.file("wiiu/1/meta/meta.xml", b"<longname_en type=\"string\">Bob&apos;s\nWorld</longname_en>");
        assert_eq!(names(&read(Read::WiiU, &t.0.join("wiiu"))), ["Bob's World"]);
        // Xbox 360: unpacked, packaged, and not an update or a recompilation project.
        t.file("x360/Unpacked/default.xex", b"");
        t.file("x360/Unpacked/media/Extra/default.xex", b"");
        t.file("x360/58410001/000D0000/AAAA", &package(0xD_0000, "Arcade Game"));
        t.file("x360/58410001/000B0000/BBBB", &package(0xB_0000, "Update"));
        t.file("x360/recomp/assets/default.xex", b"");
        t.file("x360/recomp/builds/1/game.exe", b"");
        t.file("x360/notes", b"LIVE");
        assert_eq!(names(&read(Read::Xbox360, &t.0.join("x360"))), ["Arcade Game", "Unpacked"]);
        // Broken files.
        let mut b = make_sfo("DG", "X", "Game");
        b.truncate(30);
        t.file("bad.sfo", &b);
        assert!(sfo(&t.0.join("bad.sfo")).is_empty() && sfo(&t.0.join("missing")).is_empty());
    }

    #[test]
    fn discs_are_one_game() {
        let t = Tmp::new("discs");
        for f in ["Saga (USA) (Disc 2).cue", "Saga (USA) (Disc 1).cue", "Saga (USA) (Disc 1).bin", "Saga (Japan) (Disc 1).cue", "Tale Disc 1 English.cue", "Tale Disc 2 English.cue"] {
            t.file(f, b"");
        }
        let found = read(Read::Files(&["cue"], "P"), &t.0);
        assert_eq!(names(&found), ["Saga", "Saga", "Tale Disc 1 English", "Tale Disc 2 English"]);
        assert!(found[1].path.ends_with("Saga (USA) (Disc 1).cue") && found[1].same.len() == 1);

        let usa1 = t.path("Saga (USA) (Disc 1).cue");
        let usa2 = t.path("Saga (USA) (Disc 2).cue");
        for args in [format!("-batch \"{usa1}\""), format!("-- {usa1}"), format!("\"{usa1}\" -cfg \"a\\b\"")] {
            let g = game(1, "Saga", "P", "emu.exe", &args);
            assert!(has_discs(&g));
            assert_eq!(discs(&g, &[g.clone()]), [(1, usa1.clone()), (2, usa2.clone())]);
            // The second disc has its own entry.
            assert!(discs(&g, &[game(2, "Saga 2", "P", "emu.exe", &format!("\"{usa2}\""))]).is_empty());
            let d = with_disc(&g, &usa2);
            assert_eq!((d.id, d.args.unwrap()), (1, args.replace(&usa1, &usa2)));
        }
        let one = game(1, "Saga", "P", "emu.exe", &format!("\"{}\"", t.path("Saga (Japan) (Disc 1).cue")));
        assert!(has_discs(&one) && discs(&one, &[]).is_empty());
        assert!(!has_discs(&game(1, "Tale", "P", "emu.exe", &format!("\"{}\"", t.path("Tale Disc 1 English.cue")))));
        // The lowest disc leads, whatever order they come in.
        let rom = |n: u32| Rom::new(PathBuf::from(format!("S (Disc {n}).iso")), "S".into(), "P");
        let g = group_discs(vec![rom(10), rom(2), rom(1)]);
        assert!(g.len() == 1 && g[0].path == rom(1).path && g[0].same.len() == 2);
    }

    #[test]
    fn emulators_are_set_up_like_the_librarys_games() {
        let t = Tmp::new("find");
        for f in [
            "Dolphin/Dolphin.exe", "Dolphin/DolphinTool.exe", "Dolphin/roms/a.iso", "Cemu/Cemu.exe", "Cemu/Cemu Custom.exe",
            "Fork/eglantine.exe", "Fork/switch 2 roms/a.nup", "Fork/builds/new/lichii.exe", "Fork/builds/new/lichii-updater.exe",
            "Fork/.backup/lichii.exe", "Eden/eden.exe", "Eden/eden-cli.exe", "RA/retroarch.exe", "RA/roms/a.gba", "PS3/rpcs3.exe",
        ] {
            t.file(f, b"");
        }
        std::fs::create_dir_all(t.0.join("Cemu/mlc01/usr/title/00050000")).unwrap();
        let args = |rom: &str| format!("--exec=\"{}\" --batch --full", t.path(rom));
        let games = [
            game(1, "A", "", &t.path("Dolphin\\dolphin.EXE"), &args("a.iso")),
            game(2, "B", "", &t.path("Dolphin\\Dolphin.exe"), &args("b.iso")),
            game(3, "C", "", &t.path("Dolphin\\Dolphin.exe"), "--exec=\"D:\\c.iso\""),
            game(4, "D", "", &t.path("Cemu\\Cemu Custom.exe"), "-g \"D:\\d.rpx\""),
            game(5, "E", "", &t.path("RA\\retroarch.exe"), "-f -L \".\\cores\\mgba_libretro.dll\" \"D:\\e.gba\""),
        ];
        let found = find_emulators(&t.0, &[], &games).unwrap();
        let get = |k: &str| found.iter().find(|e| e.kind == k).unwrap();
        assert_eq!(get("dolphin").args, "--exec=\"{rom}\" --batch --full");
        assert!(get("dolphin").exe.ends_with("Dolphin.exe") && get("dolphin").games.ends_with("Dolphin\\roms"));
        assert!(get("cemu").exe.ends_with("Cemu Custom.exe") && get("cemu").args == "-g \"{rom}\"" && get("cemu").on);
        assert_eq!(get("retroarch").args, "-f -L \".\\cores\\{core}\" \"{rom}\"");
        assert!(get("lichii").exe.ends_with("new\\lichii.exe") && get("lichii").games.ends_with("switch 2 roms"));
        assert!(get("eden").exe.ends_with("eden.exe") && !get("eden").on && get("eden").games.is_empty());
        assert!(get("rpcs3").on && get("rpcs3").games.ends_with("PS3"));
        assert_eq!(found.len(), 6);
        // Changed settings stay.
        let mine = Emulator { args: "mine".into(), on: false, ..get("dolphin").clone() };
        let again = find_emulators(&t.0, &[mine.clone()], &games).unwrap();
        assert!(again.contains(&mine) && again.len() == 6);
        assert!(find_emulators(&t.0.join("missing"), &[], &[]).is_err());
    }

    #[test]
    fn scans_tell_known_games_from_new_ones() {
        let t = Tmp::new("scan");
        let mut wii = vec![0; 0x60];
        wii[0x18..0x1C].copy_from_slice(&[0x5D, 0x1C, 0x9E, 0xA3]);
        for f in ["Right (USA).iso", "Wrong (USA).iso", "Park - Adventure (USA).iso"] {
            t.file(&format!("wii/{f}"), &wii);
        }
        for f in ["Old (USA) (Disc 1).iso", "Old (USA) (Disc 2).iso", "Ben - Force (USA).iso", "New (USA).iso", "Twin (Europe).iso", "Two.iso", "Owned.iso", "Skipped.iso"] {
            t.file(&format!("ps2/{f}"), b"");
        }
        for f in ["Upd [0100000000010000].nsp", "Upd [0100000000010800].nsp", "Dlc [0100000000020000].nsp", "Dlc [0100000000021001].nsp", "Fine [0100000000030000].nsp"] {
            t.file(&format!("sw/{f}"), b"");
        }
        t.file("vita/PCSE00001/sce_sys/param.sfo", &make_sfo("gp", "PCSE00001", "Vita"));
        t.file("vita/PCSE00001/eboot.bin", b"");
        t.file("ra/a.gba", b"");
        t.file("ra/b.nes", b"");
        t.file("cores/mesen_libretro.dll", b"");
        t.file("emu.exe", b"");
        t.file("ra/c.md", b"");
        let q = |p: &str| format!("-x \"{}\"", t.path(p));
        let (gc, w, ps2, sw) = ("Nintendo GameCube", "Nintendo Wii", "Sony PlayStation 2", "Nintendo Switch");
        let mut games = vec![
            game(1, "Right", w, "e.exe", &q("WII\\Right (USA).iso")),
            game(2, "Wrong", gc, "e.exe", &q("wii\\Wrong (USA).iso")),
            game(3, "Park - Adventure", gc, "e.exe", &q("wii\\Park - Adventure (USA).iso")),
            game(4, "Pàrk: Adventure", w, "", ""),
            game(5, "Other name", ps2, "e.exe", &format!("-- {}", t.path("ps2\\Old (USA) (Disc 2).iso"))),
            game(6, "Ben: Force", ps2, "", ""),
            game(7, "Twin", ps2, "e.exe", "\"D:\\elsewhere.iso\""),
            game(8, "Two", ps2, "", ""),
            game(9, "Two", ps2, "", ""),
            game(10, "Owned", ps2, "", ""),
            game(11, "Upd", sw, "e.exe", &q("sw\\Upd [0100000000010800].nsp")),
            game(12, "Dlc - Pack", sw, "e.exe", &q("sw\\Dlc [0100000000021001].nsp")),
            game(13, "Fine", sw, "e.exe", "\"D:\\old\\Fine copy [0100000000030000].nsp\""),
            game(14, "Vita", "Sony PlayStation Vita", "v.exe", "-r PCSE00001"),
            game(15, "Z", "Nintendo Game Boy Advance", "r.exe", "-L \".\\cores\\other_libretro.dll\" \"D:\\z.gba\""),
            game(16, "New", "PC (Windows)", "", ""),
        ];
        games[9].store = Some("PlayStation".into());
        let emu = |kind: &str, dir: &str, args: &str| Emulator { kind: kind.into(), on: true, exe: t.path("emu.exe"), games: t.path(dir), args: args.into() };
        let mut s = RomScan {
            emulators: vec![
                emu("dolphin", "wii", "\"{rom}\""),
                emu("pcsx2", "ps2", "-- \"{rom}\""),
                emu("ryujinx", "sw", "\"{rom}\""),
                emu("eden", "sw", "\"{rom}\""),
                emu("vita3k", "vita", "-r {id}"),
                emu("retroarch", "ra", "-L {core} \"{rom}\""),
                Emulator { on: false, ..emu("duckstation", "ps2", "\"{rom}\"") },
                emu("azahar", "missing", "\"{rom}\""),
                Emulator { exe: t.path("gone.exe"), ..emu("ppsspp", "ps2", "\"{rom}\"") },
                emu("desmume", "ps2", "-f"),
            ],
            ignored: vec![key(&t.0.join("ps2\\Skipped.iso"))],
            ..Default::default()
        };
        let (found, problems) = scan(&s, &games);
        assert_eq!(problems.len(), 3, "{problems:?}");
        let get = |n: &str| found.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("{n} in {found:#?}"));
        assert_eq!(get("Right").state, State::Known);
        let State::Fix(f) = &get("Wrong").state else { panic!() };
        assert_eq!((f.game, f.platform.clone(), &f.keep, &f.args), (2, Some((gc.into(), w.into())), &None, &None));
        let State::Fix(f) = &get("Park - Adventure").state else { panic!() };
        assert_eq!((f.game, f.keep.clone()), (3, Some((4, "Pàrk: Adventure".into()))));
        assert_eq!(get("Old").state, State::Known);
        assert_eq!(get("Ben - Force").state, State::Link(6, "Ben: Force".into()));
        assert!(get("Twin").state == State::New && get("Twin").twin);
        assert!(get("Two").state == State::New && get("Two").twin, "two entries: don't guess");
        assert!(get("Owned").state == State::New && get("Owned").twin, "a store's entry is never linked");
        assert!(get("New").state == State::New && !get("New").twin);
        assert!(get("Skipped").ignored);
        let State::Fix(f) = &get("Upd").state else { panic!() };
        assert_eq!((f.game, f.args.clone().unwrap()), (11, q("sw\\Upd [0100000000010000].nsp")));
        assert_eq!(get("Dlc").state, State::New, "a DLC entry isn't the game");
        assert_eq!((&get("Fine").state, &get("Vita").state), (&State::Known, &State::Known));
        assert_eq!(get("New").launch.args, format!("-- \"{}\"", t.path("ps2\\New (USA).iso")));
        assert_eq!(get("New").launch.work_dir.as_deref(), Some(t.0.to_str().unwrap()));
        // The platform's own core, else one that's there; without one the game can't start.
        assert!(get("a").launch.args.starts_with("-L other_libretro.dll"));
        assert!(get("b").launch.args.starts_with("-L mesen_libretro.dll"));
        assert!(found.iter().all(|f| f.name != "c"));
        assert_eq!(found.iter().filter(|f| f.name == "Upd").count(), 1);

        // Notes on the copy that would go: only its platform is fixed.
        games[2].notes = Some("mine".into());
        let State::Fix(f) = &scan(&s, &games).0.into_iter().find(|f| f.name == "Park - Adventure").unwrap().state else { panic!() };
        assert!(f.keep.is_none() && f.platform.is_some());
        (games[2].notes, games[2].completion) = (None, Some("Beaten".into()));
        assert!(!removable(&games[2]));
        games[2].completion = Some("Not Played".into());
        assert!(removable(&games[2]));
        games[2].auto_hdr = true;
        assert!(!removable(&games[2]));
        // Hidden entries aren't linked.
        games[5].hidden = true;
        assert!(scan(&s, &games).0.iter().any(|f| f.name == "Ben - Force" && f.state == State::New && f.twin));

        // Startup: nothing until a review, then only clearly new games.
        s.auto = true;
        assert!(auto_scan(&s, &games).is_empty());
        s.reviewed = true;
        let added: Vec<String> = auto_scan(&s, &games).into_iter().map(|f| f.name).collect();
        assert_eq!(added, ["New", "Dlc", "a", "b"]);
        s.auto = false;
        assert!(auto_scan(&s, &games).is_empty());
    }

    #[test]
    fn picked_changes_are_made_unless_the_entry_changed() {
        let t = Tmp::new("apply");
        let mut lib = Library::open(&t.0.join("l.db")).unwrap();
        let (gc, w, ps2) = ("Nintendo GameCube", "Nintendo Wii", "Sony PlayStation 2");
        let add = |name: &str, platform: &str, args: &str| {
            let exe = if args.is_empty() { None } else { Some("D:\\emu.exe".to_string()) };
            let id = lib.add_custom(&Game { args: Some(args.into()), ..Game::new_custom(name.into(), exe.clone()) }).unwrap();
            let g = Game { platform: Some(platform.into()), ..lib.get(id).unwrap().unwrap() };
            lib.update_user_fields(&g).unwrap();
            if exe.is_none() {
                lib.set_store_state(id, "", false, None, None).unwrap();
            }
            id
        };
        let wrong = add("Wrong", gc, "\"D:\\r\\wrong.iso\"");
        let (old, keep) = (add("Park", gc, "-e \"D:\\r\\park.iso\""), add("Pàrk", w, ""));
        let (moved, keep2) = (add("Moved", gc, "\"D:\\r\\new.iso\""), add("Moved", w, ""));
        let upd = add("Upd", "Nintendo Switch", "-f \"D:\\r\\upd.nsp\"");
        let (link, taken) = (add("Link", ps2, ""), add("Taken", ps2, "\"D:\\r\\mine.iso\""));
        lib.set_play_stats(old, 30, 2).unwrap();
        lib.set_play_stats(keep, 5, 1).unwrap();
        lib.set_favorite(old, true).unwrap();
        let coll = lib.create_collection("C", None).unwrap();
        lib.set_in_collection(coll, &[old], true).unwrap();

        let launch = |p: &str| Launch { exe: "D:\\emu.exe".into(), args: format!("-x \"{p}\""), work_dir: Some("D:\\".into()) };
        let found = |path: &str, platform: &str, state: State| Found {
            emulator: "E".into(), path: path.into(), name: format!("New {}", path.len()), platform: platform.into(),
            launch: launch(path), state, ignored: false, twin: false,
        };
        let fix = |game: i64, args: &str, keep: Option<i64>| Fix {
            game, name: String::new(), old_args: args.into(), args: None, platform: Some((gc.into(), w.into())), keep: keep.map(|k| (k, String::new())),
        };
        let picked = [
            found("D:\\r\\brand new.iso", ps2, State::New),
            found("D:\\R\\MINE.iso", ps2, State::New),
            found("D:\\r\\link.iso", ps2, State::Link(link, String::new())),
            found("D:\\r\\taken.iso", ps2, State::Link(taken, String::new())),
            found("", w, State::Fix(fix(wrong, "\"D:\\r\\wrong.iso\"", None))),
            found("", w, State::Fix(fix(old, "-e \"D:\\r\\park.iso\"", Some(keep)))),
            found("", w, State::Fix(fix(moved, "\"D:\\r\\old.iso\"", Some(keep2)))),
            found("", "", State::Fix(Fix { platform: None, args: Some("-f \"D:\\r\\game.nsp\"".into()), ..fix(upd, "-f \"D:\\r\\upd.nsp\"", None) })),
            found("D:\\r\\known.iso", ps2, State::Known),
        ];
        let before = lib.all().unwrap().len();
        let done = apply(&mut lib, &picked).unwrap();
        assert_eq!(done, Applied { added: 1, linked: 1, fixed: 3, remove: vec![old], skipped: 3 });
        let get = |id: i64| lib.get(id).unwrap().unwrap();
        assert_eq!(lib.all().unwrap().len(), before + 1, "removing is the caller's");
        let new = lib.all().unwrap().into_iter().find(|g| g.name == "New 18").unwrap();
        assert!(new.installed && new.platform.as_deref() == Some(ps2) && new.rom().as_deref() == Some("D:\\r\\brand new.iso"));
        assert!(get(link).installed && get(link).rom().as_deref() == Some("D:\\r\\link.iso") && get(link).name == "Link");
        assert_eq!(get(taken).rom().as_deref(), Some("D:\\r\\mine.iso"));
        assert_eq!(get(wrong).platform.as_deref(), Some(w));
        let k = get(keep);
        assert!(k.installed && k.favorite && k.name == "Pàrk" && k.platform.as_deref() == Some(w));
        assert_eq!((k.args.as_deref(), k.playtime_min, k.play_count), (Some("-e \"D:\\r\\park.iso\""), 35, 3));
        assert!(lib.collections().unwrap().iter().any(|c| c.id == coll && c.games.contains(&keep) && !c.games.contains(&old)));
        assert!(!get(keep2).installed && get(moved).platform.as_deref() == Some(gc));
        assert_eq!(get(upd).rom().as_deref(), Some("D:\\r\\game.nsp"));
        // Again: nothing is done twice (the removed copy is already gone by then).
        lib.delete(old).unwrap();
        assert_eq!(apply(&mut lib, &picked).unwrap(), Applied { skipped: 8, ..Default::default() });
    }

    /// What a review would show: `GAMUT_TEST_DB=<copy> GAMUT_TEST_DIR=<emulators> cargo test -p gamut-core -- --ignored rom_scan_dry_run --nocapture`
    #[test]
    #[ignore]
    fn rom_scan_dry_run() {
        let mut lib = Library::open(Path::new(&std::env::var("GAMUT_TEST_DB").unwrap())).unwrap();
        let games = lib.all().unwrap();
        let dir = std::env::var("GAMUT_TEST_DIR").unwrap();
        let emulators = find_emulators(Path::new(&dir), &[], &games).unwrap();
        for e in &emulators {
            println!("{} {:18} {} | {} | {}", if e.on { "on " } else { "off" }, e.name(), e.exe, e.games, e.args);
        }
        let s = RomScan { emulators, ..Default::default() };
        let (found, problems) = scan(&s, &games);
        println!("{problems:?}\nknown: {}", found.iter().filter(|f| f.state == State::Known).count());
        for f in found.iter().filter(|f| f.state != State::Known) {
            println!("{:?} twin={} | {} | {} | {}", f.state, f.twin, f.name, f.platform, f.launch.args);
        }
        for g in games.iter().filter(|g| has_discs(g)) {
            println!("discs: {} {:?}", g.name, discs(g, &games).iter().map(|d| d.0).collect::<Vec<_>>());
        }
        // Applies it all to the copy: a second scan must find nothing left.
        if std::env::var("GAMUT_TEST_APPLY").is_ok() {
            let done = apply(&mut lib, &found).unwrap();
            println!("{done:?}");
            done.remove.iter().for_each(|&id| lib.delete(id).unwrap());
            let left: Vec<_> = scan(&s, &lib.all().unwrap()).0.into_iter().filter(|f| f.state != State::Known).collect();
            assert!(left.is_empty(), "{left:#?}");
        }
    }
}
