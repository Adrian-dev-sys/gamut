//! Game stores besides Steam (GOG, ...): what they own and install, and syncing that into the library.
//! Docs: docs/stores.md.
pub mod achievements;
pub mod battlenet;
pub mod ea;
pub mod epic;
pub mod gog;
pub mod playstation;
pub mod sync;
pub mod ubisoft;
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
    /// When the store last saw it played (unix time).
    pub last_played: Option<i64>,
    /// The console of a console-only game (None = PC); those can't be started or installed here.
    pub platform: Option<String>,
    /// Only there with a subscription (PlayStation Plus, EA Play), not bought.
    pub subscription: bool,
}

/// A store's last played date as unix time, without the placeholders stores send (years like 1 or 1753) or future dates.
fn played_at(date: &serde_json::Value) -> Option<i64> {
    const Y2000: i64 = 946_684_800;
    // A day's slack for clocks that are off.
    date.as_str().and_then(crate::retro::unix).filter(|t| (Y2000..=crate::now() + 86_400).contains(t))
}

/// A store's signed-in account.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub name: String,
    /// The store refused the saved sign-in: the user has to sign in again.
    pub expired: bool,
    /// Part of the account's games couldn't be read last time, and why.
    pub problem: Option<String>,
}

/// The stores Gamut can import, by the name it stores in `games.store`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    Gog,
    Epic,
    Xbox,
    PlayStation,
    Ubisoft,
    Ea,
    BattleNet,
}

impl Store {
    pub const ALL: [Store; 7] = [Store::Gog, Store::Epic, Store::Ubisoft, Store::Ea, Store::BattleNet, Store::Xbox, Store::PlayStation];

    /// Also Playnite's source name, so imported rows already carry it.
    pub fn name(self) -> &'static str {
        match self {
            Store::Gog => "GOG",
            Store::Epic => "Epic",
            Store::Xbox => "Xbox",
            Store::PlayStation => "PlayStation",
            Store::Ubisoft => "Ubisoft Connect",
            Store::Ea => "EA App",
            Store::BattleNet => "Battle.net",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Store::Gog => "gog",
            Store::Epic => "epic",
            Store::Xbox => "xbox",
            Store::PlayStation => "playstation",
            Store::Ubisoft => "ubisoft",
            Store::Ea => "ea",
            Store::BattleNet => "battlenet",
        }
    }

    pub fn from_name(n: &str) -> Option<Store> {
        Store::ALL.into_iter().find(|s| s.name() == n)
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
            Store::PlayStation => playstation::scan(data),
            Store::Ubisoft => ubisoft::scan(data),
            Store::Ea => ea::scan(data),
            Store::BattleNet => battlenet::scan(data),
        }
    }

    /// The signed-in account (read from its file, not checked online).
    pub fn account(self, data: &std::path::Path) -> Option<Account> {
        match self {
            // Battle.net's sign-in isn't kept.
            Store::Gog | Store::Ubisoft | Store::BattleNet => None,
            Store::Epic => epic::account(data),
            Store::Xbox => xbox_account::account(data),
            Store::PlayStation => playstation::account(data),
            Store::Ea => ea::account(data),
        }
    }

    /// The subscription some of its games come with (`StoreGame::subscription`).
    pub fn subscription(self) -> Option<&'static str> {
        match self {
            Store::PlayStation => Some("PlayStation Plus"),
            Store::Ea => Some("EA Play"),
            _ => None,
        }
    }

    /// Playnite's plugin for this store, when its game ids are this store's ids: they link its imported rows exactly.
    pub fn playnite_plugin(self) -> Option<&'static str> {
        match self {
            Store::PlayStation => Some("e4ac81cb-1b1a-4ec9-8639-9a9633989a71"),
            Store::Ea => Some("85dd7072-2f20-4e76-a007-41035e390724"),
            Store::BattleNet => Some("e3c26a3d-d695-4cb7-a769-5ff7612c7edd"),
            _ => None,
        }
    }

    /// Whether a store id is a console-only game's.
    pub fn console_id(self, id: &str) -> bool {
        self == Store::PlayStation || (self == Store::Xbox && id.starts_with(xbox_account::CONSOLE))
    }

    /// Installed games only: local and cheap, for polling.
    pub fn installed(self, data: &std::path::Path) -> Vec<StoreGame> {
        match self {
            Store::Gog => gog::installed(),
            Store::Epic => epic::installed(),
            Store::Xbox => xbox::installed(&xbox_account::cached(data)),
            Store::PlayStation => Vec::new(),
            Store::Ubisoft => ubisoft::installed(data),
            Store::Ea => ea::installed(data),
            Store::BattleNet => battlenet::installed(data),
        }
    }

    /// Whether two store ids are the same game (Windows package names and Battle.net codes ignore case).
    pub fn same_id(self, a: &str, b: &str) -> bool {
        a == b || (matches!(self, Store::Xbox | Store::BattleNet) && a.eq_ignore_ascii_case(b))
    }

    /// The link that opens the game in its launcher (where Install is).
    pub fn open_uri(self, id: &str) -> String {
        match self {
            Store::Gog => format!("goggalaxy://openGameView/{id}"),
            Store::Epic => "com.epicgames.launcher://store/library".into(),
            Store::Xbox => format!("ms-windows-store://pdp/?PFN={id}"),
            // Never saved: console games have no launch.
            Store::PlayStation => "https://library.playstation.com/".into(),
            Store::Ubisoft => ubisoft::install_link(id),
            // Games have their own link, with another id.
            Store::Ea => ea::LIBRARY.into(),
            Store::BattleNet => battlenet::link(id),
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
            Store::Epic | Store::PlayStation | Store::Ea => return false,
            Store::Ubisoft => return ubisoft::launches(id, &l),
            Store::BattleNet => return battlenet::launches(id, &l),
            Store::Xbox => format!("appsfolder\\{}!", id.to_lowercase()),
        };
        if self == Store::Xbox {
            return l.contains(&marker);
        }
        l.match_indices(&marker).any(|(i, m)| !l[i + m.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
    }
}
