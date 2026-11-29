//! Achievements and trophies of store games: GOG (Galaxy's database), Xbox and PlayStation (the account).
//! Docs: docs/achievements.md.
use super::{gog, playstation, xbox_account, Store};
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
}

impl Reader {
    pub fn open(store: Store, data: &Path) -> Result<Reader> {
        Ok(match store {
            Store::Gog => Reader::Gog(gog::achievements()?),
            Store::Xbox => Reader::Xbox(xbox_account::Achievements::open(data)?),
            Store::PlayStation => Reader::PlayStation(playstation::Trophies::open(data)?),
            Store::Epic => bail!("Epic achievements aren't supported"),
        })
    }

    /// Per game, a text that changes when it has new unlocks. Games the store knows nothing about are missing.
    pub fn stamps(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        match self {
            Reader::Gog(m) => Ok(ids.iter().filter_map(|id| Some((id.clone(), m.get(id)?.stamp()?))).collect()),
            Reader::Xbox(x) => Ok(ids.iter().filter_map(|id| Some((id.clone(), x.stamp(id)?))).collect()),
            Reader::PlayStation(p) => p.stamps(ids),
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
        }
    }
}

/// A store's unlock date as unix time; 1 = unlocked at an unknown time (stores send years like 1 or 1753).
pub(super) fn unlocked_at(date: Option<&str>) -> i64 {
    date.and_then(crate::retro::unix).filter(|t| *t > 1).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_unlock_dates() {
        assert_eq!(unlocked_at(Some("2020-01-02T03:04:05Z")), 1577934245);
        assert_eq!(unlocked_at(Some("2020-01-02T03:04:05.1234567Z")), 1577934245);
        for none in [None, Some(""), Some("0001-01-01T00:00:00Z"), Some("1753-01-01T12:00:00.0000000Z")] {
            assert_eq!(unlocked_at(none), 1);
        }
    }
}
