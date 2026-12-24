#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Steam,
    Custom,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Steam => "steam",
            Source::Custom => "custom",
        }
    }
    pub fn parse(s: &str) -> Source {
        match s {
            "steam" => Source::Steam,
            _ => Source::Custom,
        }
    }
}

/// Fetch state for covers / metadata.
pub mod state {
    pub const PENDING: i32 = 0;
    pub const DONE: i32 = 1;
    pub const NOT_FOUND: i32 = 2;
    /// Has a cover, but a better one should be looked for (e.g. imported art with the wrong shape).
    pub const REPLACE: i32 = 3;
}

#[derive(Debug, Clone)]
pub struct Game {
    pub id: i64,
    pub source: Source,
    /// Steam appid for Steam games; for custom games an optional matched Steam appid.
    pub source_id: String,
    pub name: String,
    pub installed: bool,
    pub install_dir: Option<String>,
    pub exe: Option<String>,
    pub args: Option<String>,
    pub work_dir: Option<String>,
    pub playtime_min: i64,
    pub last_played: i64,
    pub description: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub release_date: Option<String>,
    pub genres: Option<String>,
    pub has_cover: bool,
    pub has_hero: bool,
    pub cover_state: i32,
    pub meta_state: i32,
    pub favorite: bool,
    pub hidden: bool,
    /// Has sessions from the Steam Deck (not stored: filled by `Library::all`).
    pub on_deck: bool,
    pub added: i64,
    /// Playnite's game id when imported from Playnite (re-imports update the same row).
    pub playnite_id: Option<String>,
    pub platform: Option<String>,
    /// Where the game comes from when it isn't Steam, e.g. "GOG", "PlayStation".
    pub store: Option<String>,
    pub completion: Option<String>,
    pub play_count: i64,
    pub critic_score: Option<i64>,
    pub community_score: Option<i64>,
    pub tags: Option<String>,
    pub series: Option<String>,
    /// Special K per game: None = follow the global mode, Some(true) = always, Some(false) = never.
    pub specialk: Option<bool>,
    /// ReShade per game: None = follow the global setting.
    pub reshade: Option<bool>,
    /// DLSS file updates per game: None = follow the global setting, Some(false) = never.
    pub dlss: Option<bool>,
    /// Turn Windows HDR on while this game runs.
    pub auto_hdr: bool,
    /// RetroAchievements game id; None = not looked up, see `retro::NOT_FOUND` / `UNSUPPORTED`.
    pub ra_id: Option<i64>,
    /// Sorts by this instead of the name ("Zelda Tears of the Kingdom").
    pub sort_name: Option<String>,
    /// The player's own score, 0-100.
    pub user_score: Option<i64>,
    pub notes: Option<String>,
    /// JSON list of `Link`.
    pub links: Option<String>,
    /// JSON list of `PlayAction`: extra ways to start the game (mod manager, config tool).
    pub actions: Option<String>,
    /// PowerShell run before launch (waited for) and after the game exits.
    pub script_before: Option<String>,
    pub script_after: Option<String>,
    /// Bytes on disk, from Steam or "Calculate".
    pub install_size: Option<i64>,
    /// Save folder: set by hand or found on PCGamingWiki.
    pub save_dir: Option<String>,
    /// JSON `display::DisplayMode` set while the game runs.
    pub display: Option<String>,
    /// The game's manual: a web link or a file.
    pub manual: Option<String>,
    /// Comma-separated, e.g. "PEGI 16, ESRB M".
    pub age_rating: Option<String>,
    pub region: Option<String>,
    /// Comma-separated, e.g. "Single Player, Controller Support".
    pub features: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Link {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PlayAction {
    pub name: String,
    /// Exe, file or URL.
    pub path: String,
    pub args: String,
    pub work_dir: String,
    /// Counts as playing (time tracked, Special K/HDR) instead of just opening it.
    pub track: bool,
    /// The Play button runs this action instead of the game's exe (only one at a time); always tracked then.
    pub default: bool,
}

impl Game {
    /// Completion status; a played game without one, or still Not Played, is Played.
    pub fn status(&self) -> Option<&str> {
        let saved = self.completion.as_deref().map(str::trim).filter(|c| !c.is_empty());
        // Not `play_count`: starting an install counts too.
        let played = self.playtime_min > 0 || self.last_played > 0;
        match saved {
            None if played => Some("Played"),
            Some(c) if played && c.eq_ignore_ascii_case("not played") => Some("Played"),
            s => s,
        }
    }

    pub fn new_custom(name: String, exe: Option<String>) -> Self {
        Game {
            id: 0,
            source: Source::Custom,
            source_id: String::new(),
            name,
            installed: true,
            install_dir: None,
            exe,
            args: None,
            work_dir: None,
            playtime_min: 0,
            last_played: 0,
            description: None,
            developer: None,
            publisher: None,
            release_date: None,
            genres: None,
            has_cover: false,
            has_hero: false,
            cover_state: state::PENDING,
            meta_state: state::PENDING,
            favorite: false,
            hidden: false,
            on_deck: false,
            added: crate::now(),
            playnite_id: None,
            platform: None,
            store: None,
            completion: None,
            play_count: 0,
            critic_score: None,
            community_score: None,
            tags: None,
            series: None,
            specialk: None,
            reshade: None,
            dlss: None,
            auto_hdr: false,
            ra_id: None,
            sort_name: None,
            user_score: None,
            notes: None,
            links: None,
            actions: None,
            script_before: None,
            script_after: None,
            install_size: None,
            save_dir: None,
            display: None,
            manual: None,
            age_rating: None,
            region: None,
            features: None,
        }
    }

    pub fn steam_appid(&self) -> Option<u32> {
        self.source_id.parse().ok()
    }

    /// Its last-played time is a tool's own background work, not play (`steam::is_helper`).
    pub fn is_helper(&self) -> bool {
        self.source == Source::Steam && self.steam_appid().is_some_and(crate::steam::is_helper)
    }

    pub fn links(&self) -> Vec<Link> {
        self.links.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
    }

    /// The manual to open: a web link, or a document file that exists (never a program).
    pub fn manual_target(&self) -> Option<&str> {
        let m = self.manual.as_deref()?.trim();
        if m.chars().any(|c| c == '"' || c.is_control()) {
            return None;
        }
        if ["https://", "http://"].iter().any(|p| m.get(..p.len()).is_some_and(|u| u.eq_ignore_ascii_case(p))) {
            return Some(m);
        }
        const DOCS: [&str; 14] = ["pdf", "txt", "htm", "html", "chm", "rtf", "doc", "docx", "epub", "md", "png", "jpg", "jpeg", "cbz"];
        let p = std::path::Path::new(m);
        let doc = p.extension().and_then(|e| e.to_str()).is_some_and(|e| DOCS.iter().any(|d| d.eq_ignore_ascii_case(e)));
        (doc && p.is_absolute() && p.is_file()).then_some(m)
    }

    pub fn display_mode(&self) -> Option<crate::display::DisplayMode> {
        self.display.as_deref().and_then(|s| serde_json::from_str::<crate::display::DisplayMode>(s).ok()).filter(|m| !m.is_empty())
    }

    pub fn actions(&self) -> Vec<PlayAction> {
        self.actions.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
    }

    /// The action the Play button runs instead of the game itself.
    pub fn default_action(&self) -> Option<PlayAction> {
        self.actions().into_iter().find(|a| a.default && !a.path.trim().is_empty())
    }

    /// This game started through one of its extra actions instead (same id, so tracking and art still apply).
    pub fn with_action(&self, a: &PlayAction) -> Game {
        let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        // The action may be a wrapper elsewhere: the game's own folder is still the one to watch.
        let exe_dir = || self.exe.as_deref().map(std::path::Path::new).filter(|p| p.is_absolute()).and_then(|p| Some(p.parent()?.to_string_lossy().into_owned()));
        let install_dir = self.install_dir.clone().filter(|d| !d.trim().is_empty()).or_else(exe_dir);
        Game { source: Source::Custom, exe: opt(&a.path), args: opt(&a.args), work_dir: opt(&a.work_dir), installed: true, install_dir, ..self.clone() }
    }

    /// Not installed, and Play opens its store to install it (Steam, or a store link like goggalaxy://).
    pub fn needs_install(&self) -> bool {
        let store = self.source == Source::Steam || self.exe.as_deref().is_some_and(|e| e.contains("://"));
        !self.installed && store && self.default_action().is_none()
    }

    /// The game's folder: install folder, else the ROM's, else the exe's.
    pub fn folder(&self) -> Option<std::path::PathBuf> {
        let d = self.install_dir.as_deref().filter(|d| abs(d)).map(std::path::PathBuf::from);
        d.or_else(|| {
            let f = self.rom().or(self.exe.clone().filter(|e| abs(&e.as_str())))?;
            std::path::Path::new(&f).parent().map(|p| p.to_path_buf())
        })
    }

    /// The emulator a console game starts with, by its exe ("pcsx2-qt.exe" is PCSX2).
    pub fn emulator(&self) -> Option<String> {
        const NAMES: [(&str, &str); 8] = [
            ("retroarch", "RetroArch"), ("pcsx2", "PCSX2"), ("rpcs3", "RPCS3"), ("ppsspp", "PPSSPP"),
            ("duckstation", "DuckStation"), ("xemu", "xemu"), ("melonds", "melonDS"), ("mgba", "mGBA"),
        ];
        let console = self.platform.as_deref().is_some_and(|p| !p.trim().is_empty() && !p.contains("PC"));
        let has_args = self.args.as_deref().is_some_and(|a| !a.trim().is_empty());
        if self.source != Source::Custom || !console || !has_args {
            return None;
        }
        let file = self.exe.as_deref()?.trim().rsplit(['\\', '/']).next()?.to_lowercase();
        let stem = file.strip_suffix(".exe")?;
        if let Some((_, n)) = NAMES.iter().find(|(k, _)| stem.starts_with(k)) {
            return Some(n.to_string());
        }
        let mut word = stem.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty())?.chars();
        word.next().map(|c| c.to_uppercase().chain(word).collect())
    }

    /// The file an emulator is given: the first quoted absolute path in the arguments,
    /// else an unquoted one running to the end ("-- D:\Roms\Game (USA).iso") that exists.
    pub fn rom(&self) -> Option<String> {
        let args = self.args.as_deref().unwrap_or("");
        if let Some(q) = args.split('"').skip(1).step_by(2).find(abs) {
            return Some(q.to_string());
        }
        let i = args.find(":\\")?.checked_sub(1)?;
        let rest = args.get(i..)?.trim();
        (abs(&rest) && std::path::Path::new(rest).exists()).then(|| rest.to_string())
    }
}

/// "X:\..." without `{Placeholders}`.
fn abs(p: &&str) -> bool {
    p.len() > 3 && p.as_bytes()[1] == b':' && p.as_bytes()[0].is_ascii_alphabetic() && !p.contains('{')
}

/// JSON for a list column; None when empty.
pub fn to_json<T: serde::Serialize>(v: &[T]) -> Option<String> {
    (!v.is_empty()).then(|| serde_json::to_string(v).ok()).flatten()
}

/// Scraped metadata to merge into a game.
#[derive(Debug, Clone, Default)]
pub struct Metadata {
    pub description: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub release_date: Option<String>,
    pub genres: Option<String>,
    pub series: Option<String>,
    pub critic_score: Option<i64>,
    pub community_score: Option<i64>,
    /// Only stored when the game has none.
    pub tags: Option<String>,
}

/// Filters a dynamic collection matches; empty strings mean any. `filter` uses the app's config keys.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Rule {
    pub filter: String,
    /// Store name, or "No store" ("" = any).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub store: String,
    pub platform: String,
    /// Single tag from the first version; read as one more entry of `tags`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tag: String,
    pub tags: Vec<String>,
    /// A game needs every tag (AND) instead of any one of them (OR).
    pub all_tags: bool,
    pub completion: String,
    /// Genre, developer, publisher, series, year, playtime and score.
    #[serde(flatten)]
    pub more: crate::filters::More,
}

impl Rule {
    pub fn tag_list(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.tags.iter().map(String::as_str).collect();
        if !self.tag.is_empty() && !v.contains(&self.tag.as_str()) {
            v.push(&self.tag);
        }
        v
    }
}

/// A user collection: games added by hand, or (with a rule) every game matching it.
#[derive(Debug, Clone, PartialEq)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    pub rule: Option<Rule>,
    pub games: std::collections::HashSet<i64>,
    /// Steam collection id when it's synced from Steam (Steam games in it follow Steam).
    pub steam: Option<String>,
    /// Sort used while it's open (the app's sort keys); None = the library's.
    pub sort: Option<String>,
}

#[cfg(test)]
mod rule_tests {
    use super::*;

    #[test]
    fn rules_keep_the_extra_filters_and_old_ones_load() {
        let more = crate::filters::More { genres: vec!["RPG".into()], year_from: Some(2015), playtime: vec![2], ..Default::default() };
        let rule = Rule { filter: "all".into(), more: more.clone(), ..Default::default() };
        let json = serde_json::to_string(&rule).unwrap();
        assert_eq!(serde_json::from_str::<Rule>(&json).unwrap(), rule);
        let old: Rule = serde_json::from_str(r#"{"filter":"all","platform":"","tags":[],"all_tags":false,"completion":""}"#).unwrap();
        assert!(old.more.is_empty());
    }
}

#[cfg(test)]
mod action_tests {
    use super::{to_json, Game, PlayAction};

    #[test]
    fn a_default_action_is_what_play_starts() {
        let act = |path: &str, default| PlayAction { path: path.into(), default, ..Default::default() };
        let mut g = Game::new_custom("VN".into(), Some(r"D:\VN\game\game.exe".into()));
        g.actions = to_json(&[act(r"C:\Tools\config.exe", false), act(" ", true)]);
        assert_eq!(g.default_action(), None, "one without a path can't start");
        let le = act(r"C:\LE\LEProc.exe", true);
        g.actions = to_json(&[act(r"C:\Tools\config.exe", false), le.clone()]);
        assert_eq!(g.default_action(), Some(le.clone()));
        // The wrapper starts, but the game's own folder is watched.
        let run = g.with_action(&le);
        assert_eq!((run.exe.as_deref(), run.install_dir.as_deref()), (Some(r"C:\LE\LEProc.exe"), Some(r"D:\VN\game")));
        // A store game that isn't installed plays through its action instead of being installed.
        let mut store = Game { installed: false, actions: None, ..Game::new_custom("G".into(), Some("goggalaxy://openGameView/1".into())) };
        assert!(store.needs_install());
        store.actions = g.actions.clone();
        assert!(!store.needs_install());
        assert_eq!(store.with_action(&le).install_dir, None);
        // No exe of its own: the action makes it playable.
        store.exe = None;
        assert!(crate::versions::ready(&store));
    }
}

#[cfg(test)]
mod manual_tests {
    use super::Game;

    #[test]
    fn manuals_open_only_as_web_pages_or_documents() {
        let dir = std::env::temp_dir().join(format!("gamut-manual-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pdf, exe) = (dir.join("Manual.PDF"), dir.join("setup.exe"));
        std::fs::write(&pdf, "x").unwrap();
        std::fs::write(&exe, "x").unwrap();
        let with = |m: &str| Game { manual: Some(m.into()), ..Game::new_custom("A Game".into(), None) };
        let p = pdf.display().to_string();
        assert_eq!(with(&p).manual_target(), Some(p.as_str()));
        assert_eq!(with(" HTTPS://example.com/manual.zip ").manual_target(), Some("HTTPS://example.com/manual.zip"));
        for bad in [exe.display().to_string(), dir.join("gone.pdf").display().to_string(), "Manual.pdf".into(), "file:///C:/x.pdf".into(), "steam://run/1".into(), "https://x/\" --flag".into(), "https://x/a
b".into()] {
            assert_eq!(with(&bad).manual_target(), None, "{bad}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
