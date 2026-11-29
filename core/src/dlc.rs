//! Owned DLC per game (Steam, GOG, Epic), from files on this PC. Docs: docs/dlc.md.
use crate::{bkv, Library, Source};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Dlc {
    /// The store's id.
    pub id: String,
    pub name: String,
    pub image: Option<String>,
    /// Its store page.
    pub url: Option<String>,
}

/// Each store's last good list, by the store's game id. The lock also keeps reads in order.
#[derive(Default)]
pub struct Reader {
    steam: HashMap<u32, Vec<Dlc>>,
    gog: HashMap<String, Vec<Dlc>>,
    epic: HashMap<String, Vec<Dlc>>,
}

/// Owned DLC by library game id. A store that can't be read keeps its last list.
pub fn all(last: &mut Reader, lib: &Library, data: &Path) -> Result<HashMap<i64, Vec<Dlc>>> {
    use crate::stores::{epic, gog, Store};
    if let Some(steam) = crate::steam::steam_path() {
        keep("Steam", &mut last.steam, owned_on_steam(&steam));
    }
    keep("GOG", &mut last.gog, gog::dlc());
    keep("Epic", &mut last.epic, epic::dlc(data));
    let mut out: HashMap<i64, Vec<Dlc>> = HashMap::new();
    for g in lib.all()?.iter().filter(|g| g.source == Source::Steam) {
        if let Some(v) = g.steam_appid().and_then(|a| last.steam.get(&a)) {
            out.entry(g.id).or_default().extend(v.iter().cloned());
        }
    }
    for (store, m) in [(Store::Gog, &last.gog), (Store::Epic, &last.epic)] {
        for (id, game) in lib.store_links(store.name())? {
            if let Some(v) = m.get(&id) {
                out.entry(game).or_default().extend(v.iter().cloned());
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
