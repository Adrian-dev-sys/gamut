use serde::{Deserialize, Serialize};
use std::path::Path;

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
    /// The collection the library was showing (None = all games).
    pub collection: Option<i64>,
    /// Closing the window exits instead of hiding Gamut in the tray.
    pub quit_on_close: bool,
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
    /// Don't mirror Steam's library collections (Favorites as "To play", the user's own).
    pub no_steam_collections: bool,
    /// Steam collections deleted in Gamut: no longer synced.
    pub steam_collections_ignored: Vec<String>,
    /// Last window placement (kept last: TOML tables follow plain keys).
    pub window: Option<WindowState>,
    pub specialk: crate::specialk::Settings,
    pub reshade: crate::reshade::Settings,
    pub health: crate::health::Settings,
    pub backup: crate::backup::Settings,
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

    pub fn load(path: &Path) -> Config {
        let mut c: Config = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default();
        if c.card_width <= 0.0 {
            c.card_width = 170.0;
        }
        c
    }

    /// Writes via a temp file + rename so a crash never leaves a half-written config.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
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
        on_disk.collection = self.collection;
        on_disk.window = self.window;
        on_disk.save(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
