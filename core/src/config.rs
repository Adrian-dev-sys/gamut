use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Set when `load` found an unreadable config.toml; the app shows it once.
static LOAD_WARNING: Mutex<Option<String>> = Mutex::new(None);

pub fn take_load_warning() -> Option<String> {
    LOAD_WARNING.lock().ok()?.take()
}

/// The last config.toml that loaded or saved fine.
fn good_copy(path: &Path) -> PathBuf {
    path.with_extension("toml.good")
}

/// A key another Windows user or PC encrypted loads empty here; saving keeps it as it was instead of erasing it.
fn keep_sealed_keys(t: &mut toml::Table, path: &Path) {
    let Some(old) = std::fs::read_to_string(path).ok().and_then(|s| s.parse::<toml::Table>().ok()) else { return };
    for k in ["steam_api_key", "steamgriddb_key", "ra_api_key", "igdb_client_secret"] {
        let empty = t.get(k).and_then(|v| v.as_str()).is_none_or(str::is_empty);
        if let Some(v) = old.get(k).and_then(|v| v.as_str()).filter(|v| empty && v.starts_with("dpapi:") && crate::secret::open(v).is_none()) {
            t.insert(k.into(), toml::Value::String(v.into()));
        }
    }
}

fn parse(path: &Path) -> Result<Option<Config>, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => toml::from_str(&s).map(Some).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Steam Web API key (steamcommunity.com/dev/apikey); enables the full owned library.
    #[serde(with = "crate::secret")]
    pub steam_api_key: String,
    /// SteamID64; auto-detected from loginusers.vdf when empty.
    pub steam_id: String,
    /// SteamGridDB API key; enables covers for any game.
    #[serde(with = "crate::secret")]
    pub steamgriddb_key: String,
    /// RetroAchievements username + web API key (retroachievements.org/controlpanel.php).
    pub ra_user: String,
    #[serde(with = "crate::secret")]
    pub ra_api_key: String,
    /// IGDB through a Twitch developer app (dev.twitch.tv/console/apps): metadata and art for non-Steam games.
    pub igdb_client_id: String,
    #[serde(with = "crate::secret")]
    pub igdb_client_secret: String,
    /// Grid card width in logical pixels.
    pub card_width: f32,
    /// The library shows as a list instead of the cover grid.
    pub list_view: bool,
    /// Last grid sort (see `SORTS` in app/src/ui.rs).
    pub sort: String,
    /// Last grid filter ("all", "installed", "favorites", "steam", "custom", "hidden").
    pub filter: String,
    /// Platform / tag the grid was narrowed to ("" = any).
    pub platform: String,
    pub tag: String,
    /// Store the grid was narrowed to ("" = any).
    pub store: String,
    /// Completion status filter ("" = any).
    pub completion: String,
    /// The grid's other filters (genre, developer, year…).
    pub more: crate::filters::More,
    /// Sort the other way round.
    pub sort_desc: bool,
    /// Grid groups ("" = none; see `GROUPS` in app/src/ui.rs).
    pub group: String,
    /// The collection the library was showing (None = all games).
    pub collection: Option<i64>,
    /// Closing the window exits instead of hiding Gamut in the tray.
    pub quit_on_close: bool,
    /// When a game Gamut starts is up: "" nothing, "minimize", "tray"; the window comes back when it exits.
    pub after_launch: String,
    /// The window stays minimized or in the tray when that game exits.
    pub stay_away: bool,
    /// Close the store's launcher (Epic, EA App…) a minute after its game exits, if starting the game opened it.
    pub close_launchers: bool,
    /// PowerShell run before / after every game Gamut starts, around the game's own scripts.
    pub script_before_all: String,
    pub script_after_all: String,
    /// Other programs in the Tools menu.
    pub tools: Vec<Tool>,
    /// Start with Windows, in the tray (mirrors the HKCU Run entry).
    pub start_with_windows: bool,
    /// No popup for achievements unlocked in Steam-emulated games while they run.
    pub no_ach_popup: bool,
    /// No chime with achievement popups.
    pub no_ach_sound: bool,
    /// F12 doesn't take screenshots of non-Steam games.
    pub no_screenshot_key: bool,
    /// No shutter sound when a screenshot is taken.
    pub no_screenshot_sound: bool,
    /// Alt+G and PS/View + L1 don't open the in-game overlay.
    pub no_overlay: bool,
    /// DLsite lookups include 18+ works (sends DLsite's age confirmation).
    pub dlsite_adult: bool,
    /// Don't mirror Steam's library collections (Favorites as "To play", the user's own).
    pub no_steam_collections: bool,
    /// Steam collections deleted in Gamut: no longer synced.
    pub steam_collections_ignored: Vec<String>,
    /// Last window placement (kept last: TOML tables follow plain keys).
    pub window: Option<WindowState>,
    pub specialk: crate::specialk::Settings,
    pub reshade: crate::reshade::Settings,
    pub dlss: crate::dlss::Settings,
    pub health: crate::health::Settings,
    pub backup: crate::backup::Settings,
    /// Save folder backups before and after playing.
    pub saves: crate::saves::Settings,
    /// Stores kept in sync (`Store::key`), turned on by their first review.
    pub stores: Vec<String>,
    /// PlayStation: also import games only claimed with PlayStation Plus.
    pub psn_plus: bool,
    /// EA App: also import games only there with EA Play or Game Pass.
    pub ea_play: bool,
    /// Folder scanners don't run when Gamut starts.
    pub no_auto_scan: bool,
    /// Folder scanners (tables come last in TOML).
    pub scanners: Vec<crate::scanner::Scanner>,
    /// Emulator scanner.
    pub roms: crate::roms::RomScan,
    /// Steam Deck (Gamut Recorder) connection.
    pub deck: crate::deck::Settings,
    /// Pushes what's playing, playtime and new achievements to PhoneBox on this PC.
    pub phonebox: crate::phonebox::Settings,
    /// Lists ready-to-play games as apps in Apollo (game streaming) on this PC.
    pub apollo: crate::apollo::Settings,
}

/// A program in the Tools menu.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tool {
    pub name: String,
    /// An exe, or any file (opened with its app).
    pub path: String,
    /// Passed as typed.
    pub args: String,
}

impl Tool {
    /// The name shown: its own, else the file's.
    pub fn label(&self) -> String {
        let n = self.name.trim();
        if !n.is_empty() {
            return n.to_string();
        }
        Path::new(self.path.trim()).file_stem().map_or_else(|| "Program".into(), |s| s.to_string_lossy().into_owned())
    }
    /// The folder it starts in: its own.
    pub fn dir(&self) -> Option<PathBuf> {
        Path::new(self.path.trim()).parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf)
    }
}

/// Window placement in logical points; size/position are the un-maximized ones.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Config {
    /// The Tools menu's programs: rows with a program set (Settings may hold blank ones).
    pub fn menu_tools(&self) -> impl Iterator<Item = &Tool> {
        self.tools.iter().filter(|t| !t.path.trim().is_empty())
    }

    /// Whether to import games a store only has by subscription.
    pub fn subscription_games(&self, store: crate::stores::Store) -> bool {
        if store == crate::stores::Store::Ea { self.ea_play } else { self.psn_plus }
    }

    /// Returns whether it changed. Stores without a subscription have nothing to set.
    pub fn set_subscription_games(&mut self, store: crate::stores::Store, on: bool) -> bool {
        let v = match store {
            crate::stores::Store::Ea => &mut self.ea_play,
            crate::stores::Store::PlayStation => &mut self.psn_plus,
            _ => return false,
        };
        std::mem::replace(v, on) != on
    }

    /// A missing file gives defaults (or the good copy). An unreadable one is moved aside, never
    /// overwritten, and the good copy takes its place.
    pub fn load(path: &Path) -> Config {
        let good = good_copy(path);
        let mut c = match parse(path) {
            Ok(Some(c)) => {
                let _ = std::fs::copy(path, &good);
                c
            }
            Ok(None) => parse(&good).ok().flatten().unwrap_or_default(),
            Err(e) => {
                let bad = path.with_extension(format!("toml.bad-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)));
                let moved = std::fs::rename(path, &bad).is_ok();
                log::error!("config.toml can't be read ({e}); moved aside: {moved}");
                let back = parse(&good).ok().flatten();
                let name = bad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let msg = match (&back, moved) {
                    (Some(_), true) => format!("Settings file was damaged: restored the last good copy. The damaged one is kept as {name}."),
                    (None, true) => format!("Settings file was damaged and no good copy exists: using defaults. The damaged one is kept as {name}."),
                    (Some(_), false) => "Settings file can't be read: using the last good copy. The file itself is left as it is and won't be overwritten.".to_string(),
                    (None, false) => "Settings file can't be read: using defaults for now; it won't be overwritten.".to_string(),
                };
                if let Ok(mut w) = LOAD_WARNING.lock() {
                    *w = Some(msg);
                }
                if let (Some(b), true) = (&back, moved) {
                    let _ = b.save(path);
                }
                back.unwrap_or_default()
            }
        };
        if c.card_width <= 0.0 {
            c.card_width = 170.0;
        }
        c
    }

    /// Writes via a temp file + rename so a crash never leaves a half-written config.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        use std::io::Write;
        // A file still there that can't be read is the user's data: never write over it.
        if path.exists() && parse(path).is_err() {
            anyhow::bail!("config.toml can't be read; not overwriting it");
        }
        let mut t = toml::Table::try_from(self)?;
        keep_sealed_keys(&mut t, path);
        let tmp = path.with_extension("toml.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(toml::to_string_pretty(&t)?.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        let _ = std::fs::copy(path, good_copy(path));
        Ok(())
    }

    /// `current` with what Settings changed (`base` → `edited`); changes made elsewhere meanwhile stay.
    pub fn with_changes(current: &Config, base: &Config, edited: &Config) -> Config {
        let _plain = crate::secret::Plain::on();
        let json = |c: &Config| serde_json::to_value(c).unwrap_or_default();
        let (mut out, was, now) = (json(current), json(base), json(edited));
        let (Some(o), Some(was), Some(now)) = (out.as_object_mut(), was.as_object(), now.as_object()) else { return edited.clone() };
        for (k, v) in now.iter().filter(|(k, v)| was.get(*k) != Some(*v)) {
            o.insert(k.clone(), v.clone());
        }
        serde_json::from_value(out).unwrap_or_else(|_| edited.clone())
    }

    /// Persists only UI preferences, keeping whatever keys are on disk.
    pub fn save_ui_prefs(&self, path: &Path) -> anyhow::Result<()> {
        let mut on_disk = Config::load(path);
        on_disk.card_width = self.card_width;
        on_disk.list_view = self.list_view;
        on_disk.sort = self.sort.clone();
        on_disk.filter = self.filter.clone();
        on_disk.platform = self.platform.clone();
        on_disk.tag = self.tag.clone();
        on_disk.store = self.store.clone();
        on_disk.completion = self.completion.clone();
        on_disk.more = self.more.clone();
        on_disk.sort_desc = self.sort_desc;
        on_disk.group = self.group.clone();
        on_disk.collection = self.collection;
        on_disk.window = self.window;
        on_disk.save(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_save_keeps_changes_made_meanwhile() {
        let base = Config { steam_api_key: "KEY".into(), steam_collections_ignored: vec![], ..Default::default() };
        // Settings changed the key and a checkbox; meanwhile a collection was deleted.
        let edited = Config { steam_api_key: "NEW".into(), no_auto_scan: true, ..base.clone() };
        let current = Config { steam_collections_ignored: vec!["uc-a".into()], ..base.clone() };
        let out = Config::with_changes(&current, &base, &edited);
        assert_eq!(out.steam_collections_ignored, ["uc-a"]);
        assert_eq!((out.steam_api_key.as_str(), out.no_auto_scan), ("NEW", true));
        // An unchanged key stays as it is now, even if it changed meanwhile.
        let current = Config { steam_api_key: "OTHER".into(), ..base.clone() };
        assert_eq!(Config::with_changes(&current, &base, &base).steam_api_key, "OTHER");
        // Clearing the list in Settings still clears it.
        let base = Config { steam_collections_ignored: vec!["uc-a".into()], ..Default::default() };
        let edited = Config { steam_collections_ignored: vec![], ..base.clone() };
        assert!(Config::with_changes(&base, &base, &edited).steam_collections_ignored.is_empty());
        // Keys are encrypted again when saved.
        assert!(toml::to_string(&out).unwrap().contains("dpapi:"));
    }

    #[test]
    fn keys_from_another_pc_survive_a_save() {
        let dir = std::env::temp_dir().join(format!("gamut-cfg-sealed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "steam_api_key = \"dpapi:00ff\"\nsteamgriddb_key = \"dpapi:00ff\"\n").unwrap();
        let mut c = Config::load(&path);
        assert!(c.steam_api_key.is_empty());
        c.steamgriddb_key = "NEW".into();
        c.save(&path).unwrap();
        let t: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
        assert_eq!(t["steam_api_key"].as_str(), Some("dpapi:00ff"));
        assert_ne!(t["steamgriddb_key"].as_str(), Some("dpapi:00ff"), "a key entered here replaces it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_prefs_round_trip_and_keep_keys() {
        let dir = std::env::temp_dir().join(format!("gamut-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let keys = Config { steam_api_key: "KEY".into(), steamgriddb_key: "SG".into(), ..Config::load(&path) };
        keys.save(&path).unwrap();

        // A UI-only save from a copy without keys must not wipe them.
        let mut ui = Config::load(&dir.join("missing.toml"));
        ui.sort = "last_played".into();
        ui.filter = "installed".into();
        ui.window = Some(WindowState { x: -1800.0, y: 40.0, width: 1500.0, height: 900.0, maximized: true });
        ui.save_ui_prefs(&path).unwrap();

        let back = Config::load(&path);
        assert_eq!(back.steam_api_key, "KEY");
        assert_eq!(back.steamgriddb_key, "SG");
        assert_eq!(back.sort, "last_played");
        assert_eq!(back.filter, "installed");
        assert_eq!(back.window, ui.window);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scanners_round_trip() {
        let dir = std::env::temp_dir().join(format!("gamut-cfg-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut c = Config::load(&path);
        c.window = Some(WindowState::default());
        c.scanners = vec![
            crate::scanner::Scanner { dir: r"D:\Games".into(), exclude: "*Demo*\nTools\\Mods".into(), ..Default::default() },
            crate::scanner::Scanner { name: "VNs".into(), tags: "VN, Adult".into(), ..Default::default() },
        ];
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).scanners, c.scanners);
        // The same with emulators, also after the window's own save; older files have none.
        assert_eq!(Config::load(&path).roms, Default::default());
        let emulator = crate::roms::Emulator { kind: "dolphin".into(), on: true, args: "--exec=\"{rom}\"".into(), ..Default::default() };
        c.roms = crate::roms::RomScan { dir: r"D:\Emu".into(), reviewed: true, auto: true, ignored: vec!["a".into()], emulators: vec![emulator] };
        c.save(&path).unwrap();
        Config::default().save_ui_prefs(&path).unwrap();
        let back = Config::load(&path);
        assert_eq!((back.roms, back.scanners), (c.roms, c.scanners));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_file_is_kept_and_good_copy_restored() {
        let dir = std::env::temp_dir().join(format!("gamut-cfg-bad-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config { steam_id: "123".into(), ..Default::default() }.save(&path).unwrap();
        std::fs::write(&path, "steam_id = [broken").unwrap();
        // A save from a defaulted copy must not overwrite the damaged file.
        assert!(Config::default().save(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "steam_id = [broken");
        let c = Config::load(&path);
        assert_eq!(c.steam_id, "123");
        assert_eq!(Config::load(&path).steam_id, "123");
        let bad: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".bad-")).collect();
        assert_eq!(bad.len(), 1);
        assert_eq!(std::fs::read_to_string(bad[0].path()).unwrap(), "steam_id = [broken");
        assert!(take_load_warning().is_some_and(|w| w.contains("restored")));
        // Missing file: the good copy is used.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(Config::load(&path).steam_id, "123");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn extra_filters_and_groups_round_trip() {
        let dir = std::env::temp_dir().join(format!("gamut-cfg-more-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config { steam_id: "1".into(), ..Default::default() }.save(&path).unwrap();
        let more = crate::filters::More { genres: vec!["RPG".into()], year_from: Some(2015), playtime: vec![2], ..Default::default() };
        Config { more: more.clone(), sort_desc: true, group: "platform".into(), ..Default::default() }.save_ui_prefs(&path).unwrap();
        let back = Config::load(&path);
        assert_eq!((back.more, back.sort_desc, back.group.as_str(), back.steam_id.as_str()), (more, true, "platform", "1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
