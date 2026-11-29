//! Game stores besides Steam (GOG, ...): what they own and install, and syncing that into the library.
//! Docs: docs/stores.md.
pub mod epic;
pub mod gog;
pub mod sync;
pub mod xbox;
pub mod xbox_account;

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
    /// The console of a console-only game (None = PC); those can't be started or installed here.
    pub platform: Option<String>,
}

/// A store's signed-in account.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub name: String,
    /// The store refused the saved sign-in: the user has to sign in again.
    pub expired: bool,
}

/// The stores Gamut can import, by the name it stores in `games.store`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    Gog,
    Epic,
    Xbox,
}

impl Store {
    pub const ALL: [Store; 3] = [Store::Gog, Store::Epic, Store::Xbox];

    /// Also Playnite's source name, so imported rows already carry it.
    pub fn name(self) -> &'static str {
        match self {
            Store::Gog => "GOG",
            Store::Epic => "Epic",
            Store::Xbox => "Xbox",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Store::Gog => "gog",
            Store::Epic => "epic",
            Store::Xbox => "xbox",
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
            Store::Xbox => xbox::scan(data),
        }
    }

    /// The signed-in account (read from its file, not checked online).
    pub fn account(self, data: &std::path::Path) -> Option<Account> {
        match self {
            Store::Gog => None,
            Store::Epic => epic::account(data),
            Store::Xbox => xbox_account::account(data),
        }
    }

    /// Whether a store id is a console-only game's.
    pub fn console_id(self, id: &str) -> bool {
        self == Store::Xbox && id.starts_with(xbox_account::CONSOLE)
    }

    /// Installed games only: local and cheap, for polling.
    pub fn installed(self, data: &std::path::Path) -> Vec<StoreGame> {
        match self {
            Store::Gog => gog::installed(),
            Store::Epic => epic::installed(),
            Store::Xbox => xbox::installed(&xbox_account::cached(data)),
        }
    }

    /// Whether two store ids are the same game (Windows package names ignore case).
    pub fn same_id(self, a: &str, b: &str) -> bool {
        a == b || (self == Store::Xbox && a.eq_ignore_ascii_case(b))
    }

    /// The link that opens the game in its launcher (where Install is).
    pub fn open_uri(self, id: &str) -> String {
        match self {
            Store::Gog => format!("goggalaxy://openGameView/{id}"),
            Store::Epic => "com.epicgames.launcher://store/library".into(),
            Store::Xbox => format!("ms-windows-store://pdp/?PFN={id}"),
        }
    }

    /// Whether a library row's install folder names this store game.
    pub fn owns_dir(self, id: &str, dir: &str) -> bool {
        self == Store::Xbox && xbox::in_package(id, dir)
    }

    /// Whether a library row's launch (exe + args) points at this store game (e.g. from a Playnite import).
    pub fn launches(self, id: &str, launch: &str) -> bool {
        let l = launch.to_lowercase();
        let marker = match self {
            Store::Gog => format!("opengameview/{id}"),
            // Playnite: com.epicgames.launcher://apps/<ns>%3A<item>%3A<AppName>?action=launch
            Store::Epic if l.contains("com.epicgames.launcher://apps/") => format!("%3a{}?", id.to_lowercase()),
            Store::Epic => return false,
            Store::Xbox => format!("appsfolder\\{}!", id.to_lowercase()),
        };
        if self == Store::Xbox {
            return l.contains(&marker);
        }
        l.match_indices(&marker).any(|(i, m)| !l[i + m.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
    }
}
