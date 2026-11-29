//! Achievements and trophies of store games: GOG (Galaxy's database), Xbox, PlayStation and EA (the account).
//! Docs: docs/achievements.md.
use super::{ea, gog, playstation, xbox_account, Store};
use crate::achievements::Fetched;
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::Path;

/// Whether Gamut can be told a store's achievements now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Ready,
    SignedOut,
    Expired,
}

pub fn access(store: Store, data: &Path) -> Access {
    match store.account(data) {
        _ if store == Store::Gog => Access::Ready,
        None => Access::SignedOut,
        Some(a) if a.expired => Access::Expired,
        Some(_) => Access::Ready,
    }
}

/// One session with a store, for any number of games.
pub enum Reader {
    Gog(HashMap<String, gog::GameAchievements>),
    Xbox(xbox_account::Achievements),
    PlayStation(playstation::Trophies),
    Ea(ea::Achievements),
}

impl Reader {
    pub fn open(store: Store, data: &Path) -> Result<Reader> {
        Ok(match store {
            Store::Gog => Reader::Gog(gog::achievements()?),
            Store::Xbox => Reader::Xbox(xbox_account::Achievements::open(data)?),
            Store::PlayStation => Reader::PlayStation(playstation::Trophies::open(data)?),
            Store::Ea => Reader::Ea(ea::Achievements::open(data)?),
            Store::Epic | Store::Ubisoft | Store::BattleNet => bail!("{} achievements aren't supported", store.name()),
        })
    }

    /// Per game, a text that changes when it has new unlocks. Games the store knows nothing about are missing.
    pub fn stamps(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        match self {
            Reader::Gog(m) => Ok(ids.iter().filter_map(|id| Some((id.clone(), m.get(id)?.stamp()?))).collect()),
            Reader::Xbox(x) => Ok(ids.iter().filter_map(|id| Some((id.clone(), x.stamp(id)?))).collect()),
            Reader::PlayStation(p) => p.stamps(ids),
            Reader::Ea(e) => e.stamps(ids),
        }
    }

    /// The game's full list. `Fetched::None` only when the store clearly says it has none.
    pub fn fetch(&self, id: &str) -> Result<Fetched> {
        match self {
            Reader::Gog(m) => match m.get(id) {
                Some(g) => g.fetched(),
                None => gog::GameAchievements::default().fetched(),
            },
            Reader::Xbox(x) => x.fetch(id),
            Reader::PlayStation(p) => p.fetch(id),
            Reader::Ea(e) => e.fetch(id),
        }
    }
}

/// A store's HTTP error, with its message.
#[derive(Debug)]
pub struct HttpError(pub u16, pub String);

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for HttpError {}

/// What a failed read says about the store's other games.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// No connection.
    Offline,
    /// They'd fail too: the session isn't valid, or too many requests.
    Store,
    /// Unclear (HTTP 403 and 5xx): they'd fail too if it keeps happening.
    Maybe,
    /// Only this game.
    Game,
}

pub fn trouble(e: &anyhow::Error) -> Trouble {
    let status = |s: u16| match s {
        401 | 429 => Trouble::Store,
        403 | 500.. => Trouble::Maybe,
        _ => Trouble::Game,
    };
    e.chain()
        .find_map(|c| match c.downcast_ref::<HttpError>() {
            Some(h) => Some(status(h.0)),
            None => c.downcast_ref::<ureq::Error>().map(|u| match u {
                ureq::Error::StatusCode(s) => status(*s),
                ureq::Error::Json(_) => Trouble::Game,
                _ => Trouble::Offline,
            }),
        })
        .unwrap_or(Trouble::Game)
}

/// Of a game's lists (several editions or regions), the one with the most unlocks. They're never merged: the same
/// achievements would count twice.
pub fn best(lists: Vec<Fetched>) -> Fetched {
    let score = |f: &Fetched| match f {
        Fetched::None => (0, 0),
        Fetched::List { items, .. } => (1, items.iter().filter(|a| a.unlocked > 0).count()),
    };
    // `max_by_key` keeps the last of equals: the first id wins.
    lists.into_iter().rev().max_by_key(score).unwrap_or(Fetched::None)
}

/// A store's unlock date as unix time; 1 = unlocked at an unknown time (stores send years like 1 or 1753).
pub(super) fn unlocked_at(date: Option<&str>) -> i64 {
    date.and_then(crate::retro::unix).filter(|t| *t > 1).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_whose_trouble_it_is() {
        use anyhow::Context;
        let http = |s| trouble(&anyhow::Error::new(HttpError(s, "x".into())).context("a").context("b"));
        assert_eq!([400, 401, 403, 404, 429, 503].map(http), {
            use Trouble::*;
            [Game, Store, Maybe, Game, Store, Maybe]
        });
        let offline: Result<()> = Err(ureq::Error::HostNotFound).context("couldn't reach Sony");
        assert_eq!(trouble(&offline.unwrap_err()), Trouble::Offline);
        assert_eq!(trouble(&anyhow::anyhow!("Sony sent only part of it")), Trouble::Game);
    }

    #[test]
    fn picks_the_edition_with_most_unlocks() {
        use crate::achievements::Achievement;
        let list = |key: &str, unlocked: &[i64]| Fetched::List {
            items: unlocked.iter().map(|&u| Achievement { key: key.into(), unlocked: u, ..Default::default() }).collect(),
            full: true,
        };
        let key = |f: Fetched| match f {
            Fetched::None => String::new(),
            Fetched::List { items, .. } => items[0].key.clone(),
        };
        assert_eq!(key(best(vec![list("a", &[0, 0]), list("b", &[5, 0])])), "b");
        assert_eq!(key(best(vec![list("a", &[0]), list("b", &[0])])), "a");
        assert_eq!(key(best(vec![Fetched::None, list("b", &[0])])), "b");
        assert_eq!(key(best(vec![Fetched::None])), "");
    }

    #[test]
    fn reads_unlock_dates() {
        assert_eq!(unlocked_at(Some("2020-01-02T03:04:05Z")), 1577934245);
        assert_eq!(unlocked_at(Some("2020-01-02T03:04:05.1234567Z")), 1577934245);
        for none in [None, Some(""), Some("0001-01-01T00:00:00Z"), Some("1753-01-01T12:00:00.0000000Z")] {
            assert_eq!(unlocked_at(none), 1);
        }
    }
}
