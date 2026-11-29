//! Owned DLC per game, from files on this PC (accounts' lists are saved by their syncs). Docs: docs/dlc.md.
use crate::stores::Store;
use crate::{bkv, Library, Source};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const STORES: [Store; 6] = [Store::Gog, Store::Epic, Store::Ubisoft, Store::Ea, Store::Xbox, Store::PlayStation];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Dlc {
    /// The store's id.
    pub id: String,
    pub name: String,
    pub image: Option<String>,
    /// Its store page.
    pub url: Option<String>,
}

/// DLC by the store's game id.
pub type ByGame = HashMap<String, Vec<Dlc>>;

/// Each store's last good list. The lock also keeps reads in order.
#[derive(Default)]
pub struct Reader {
    steam: HashMap<u32, Vec<Dlc>>,
    stores: HashMap<&'static str, ByGame>,
}

fn file(data: &Path, store: Store) -> PathBuf {
    data.join(format!("{}-dlc.json", store.key()))
}

/// The list saved by the account's last complete read; empty if there's none.
fn saved(data: &Path, store: Store) -> Result<ByGame> {
    let path = file(data, store);
    if !path.exists() {
        return Ok(ByGame::new());
    }
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

/// Saves what an account's complete read found.
pub(crate) fn save(data: &Path, store: Store, dlc: &ByGame) -> Result<()> {
    Ok(std::fs::write(file(data, store), serde_json::to_string(dlc)?)?)
}

/// For signing out, or in with another account.
pub(crate) fn forget(data: &Path, store: Store) {
    let _ = std::fs::remove_file(file(data, store));
}

/// Owned DLC by library game id. A store that can't be read keeps its last list.
pub fn all(last: &mut Reader, lib: &Library, data: &Path) -> Result<HashMap<i64, Vec<Dlc>>> {
    if let Some(steam) = crate::steam::steam_path() {
        keep("Steam", &mut last.steam, owned_on_steam(&steam));
    }
    for store in STORES {
        let read = if store == Store::Gog { crate::stores::gog::dlc() } else { saved(data, store) };
        keep(store.name(), last.stores.entry(store.key()).or_default(), read);
    }
    let mut out: HashMap<i64, Vec<Dlc>> = HashMap::new();
    for g in lib.all()?.iter().filter(|g| g.source == Source::Steam) {
        if let Some(v) = g.steam_appid().and_then(|a| last.steam.get(&a)) {
            out.entry(g.id).or_default().extend(v.iter().cloned());
        }
    }
    for store in STORES {
        let m = &last.stores[store.key()];
        for (id, game) in lib.store_links(store.name())? {
            // Xbox's ids are kept in lowercase here.
            for d in m.get(&id).or_else(|| m.get(&id.to_lowercase())).into_iter().flatten() {
                let v = out.entry(game).or_default();
                // A game can have several of a store's ids.
                if v.iter().all(|x| x.id != d.id) {
                    v.push(d.clone());
                }
            }
        }
    }
    for v in out.values_mut() {
        v.sort_by_cached_key(|d| d.name.to_lowercase());
    }
    Ok(out)
}

fn keep<K>(store: &str, last: &mut HashMap<K, Vec<Dlc>>, read: Result<HashMap<K, Vec<Dlc>>>) {
    match read {
        Ok(m) => *last = m,
        Err(e) => log::info!("{store} DLC not read: {e:#}"),
    }
}

/// Licensed DLC by base game.
fn owned_on_steam(steam: &Path) -> Result<HashMap<u32, Vec<Dlc>>> {
    let licensed = bkv::licensed(steam)?;
    let mut out: HashMap<u32, Vec<Dlc>> = HashMap::new();
    bkv::apps(steam, |app, mut kv| {
        if !licensed.contains(&app) {
            return;
        }
        let (mut dlc, mut name, mut parent, mut header) = (false, None, None, None);
        let done = kv.walk(&mut |path, k, v| match (path, k) {
            ([.., b"common"], b"type") => dlc = v.text().is_some_and(|t| t.eq_ignore_ascii_case("dlc")),
            ([.., b"common"], b"name") => name = v.text(),
            ([.., b"common"], b"parent") => parent = v.id(),
            ([.., b"extended"], b"dlcforappid") => parent = parent.or(v.id()),
            ([.., b"common", b"header_image"], b"english") => header = v.text(),
            _ => {}
        });
        if let (Some(()), true, Some(name), Some(parent)) = (done, dlc, name, parent) {
            out.entry(parent).or_default().push(Dlc {
                id: app.to_string(),
                name,
                image: header.map(|h| format!("{}/{app}/{h}", crate::scrape::CDN)),
                url: Some(format!("https://store.steampowered.com/app/{app}")),
            });
        }
    })?;
    Ok(out)
}
