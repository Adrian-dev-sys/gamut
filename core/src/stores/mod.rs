//! Game stores besides Steam (GOG, ...): what they own and install, and syncing that into the library.
//! Docs: docs/stores.md.
pub mod epic;
pub mod gog;
pub mod sync;

/// A game as its store sees it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoreGame {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub install_dir: Option<String>,
    /// How an installed game starts: exe (absolute), arguments, working folder.
    pub exe: Option<String>,
    pub args: Option<String>,
    pub work_dir: Option<String>,
    /// Link that opens it in the store's launcher to install (else `Store::open_uri`).
    pub open: Option<String>,
    /// Playtime the store counted, in minutes.
    pub playtime_min: Option<i64>,
}

/// The stores Gamut can import, by the name it stores in `games.store`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    Gog,
    Epic,
}

impl Store {
    pub const ALL: [Store; 2] = [Store::Gog, Store::Epic];

    /// Also Playnite's source name, so imported rows already carry it.
    pub fn name(self) -> &'static str {
        match self {
            Store::Gog => "GOG",
            Store::Epic => "Epic",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Store::Gog => "gog",
            Store::Epic => "epic",
        }
    }

    pub fn from_key(k: &str) -> Option<Store> {
        Store::ALL.into_iter().find(|s| s.key() == k)
    }

    /// `data`: Gamut's data folder (sign-ins and caches).
    pub fn scan(self, data: &std::path::Path) -> anyhow::Result<Vec<StoreGame>> {
        match self {
            Store::Gog => gog::scan(),
            Store::Epic => epic::scan(data),
        }
    }

    /// Installed games only: local and cheap, for polling.
    pub fn installed(self) -> Vec<StoreGame> {
        match self {
            Store::Gog => gog::installed(),
            Store::Epic => epic::installed(),
        }
    }

    /// The link that opens the game in its launcher (where Install is).
    pub fn open_uri(self, id: &str) -> String {
        match self {
            Store::Gog => format!("goggalaxy://openGameView/{id}"),
            Store::Epic => "com.epicgames.launcher://store/library".into(),
        }
    }

    /// Whether a library row's launch (exe + args) points at this store game (e.g. from a Playnite import).
    pub fn launches(self, id: &str, launch: &str) -> bool {
        let l = launch.to_lowercase();
        let marker = match self {
            Store::Gog => format!("opengameview/{id}"),
            // Playnite: com.epicgames.launcher://apps/<ns>%3A<item>%3A<AppName>?action=launch
            Store::Epic if l.contains("com.epicgames.launcher://apps/") => format!("%3a{}?", id.to_lowercase()),
            Store::Epic => return false,
        };
        l.match_indices(&marker).any(|(i, m)| !l[i + m.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
    }
}
