//! Epic Games: installed games from the launcher's manifests; owned games (and playtime) from Epic's web API
//! after the user signs in once (authorization code, like Playnite's manual login). Tokens live in
//! `<data>\epic.json`, the refresh token DPAPI-encrypted.
use super::{Store, StoreGame};
use crate::http::{agent, throttle};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Epic launcher's public client (the one Playnite, Legendary and Heroic use).
const CLIENT_ID: &str = "34a02cf8f4414e29b15921876da36f9a";
const CLIENT_BASIC: &str = "MzRhMDJjZjhmNDQxNGUyOWIxNTkyMTg3NmRhMzZmOWE6ZGFhZmJjY2M3Mzc3NDUwMzlkZmZlNTNkOTRmYzc2Y2Y=";
const TOKEN_URL: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/token";
const LIBRARY_URL: &str = "https://library-service.live.use1a.on.epicgames.com/library/api/public/items?includeMetadata=true&platform=Windows";
const CATALOG_URL: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace";

/// Epic's sign-in page, which ends on the page with the code to paste. (The redirect page alone
/// gives a null code when the browser isn't signed in.)
pub fn login_url() -> String {
    format!("https://www.epicgames.com/id/login?redirectUrl=https%3A%2F%2Fwww.epicgames.com%2Fid%2Fapi%2Fredirect%3FclientId%3D{CLIENT_ID}%26responseType%3Dcode")
}

fn token_file(data: &Path) -> PathBuf {
    data.join("epic.json")
}

/// Refresh tokens rotate: two refreshes (or a sign-in) at once would invalidate each other.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The signed-in account.
pub fn account(data: &Path) -> Option<super::Account> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(token_file(data)).ok()?).ok()?;
    Some(super::Account { name: v["name"].as_str().unwrap_or("Epic account").into(), expired: v["expired"] == true, problem: None })
}

pub fn logout(data: &Path) {
    crate::dlc::forget(data, super::Store::Epic);
    let _ = std::fs::remove_file(token_file(data));
}

/// Signs in with the code from `login_url` (the bare code, or the whole JSON page pasted).
pub fn login(data: &Path, pasted: &str) -> Result<String> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let code = code_from(pasted).context("there's no authorization code in that (if it says null, sign in on Epic's site and open the page again)")?;
    let t = token(&[("grant_type", "authorization_code"), ("code", &code), ("token_type", "eg1")])
        .map_err(|e| rejected(e, "Epic didn't accept the code (it works once, for a few minutes)"))?;
    // Another account's DLC never shows under this one.
    crate::dlc::forget(data, Store::Epic);
    save(data, &t)?;
    Ok(t["displayName"].as_str().unwrap_or("Epic account").to_string())
}

fn code_from(pasted: &str) -> Option<String> {
    let p = pasted.trim();
    let raw = match serde_json::from_str::<Value>(p) {
        Ok(v) => v["authorizationCode"].as_str()?.to_string(),
        Err(_) => p.trim_matches('"').to_string(),
    };
    (!raw.is_empty() && raw.chars().all(|c| c.is_ascii_alphanumeric())).then_some(raw)
}

fn token(form: &[(&str, &str)]) -> Result<Value> {
    throttle(TOKEN_URL);
    let v: Value = agent()
        .post(TOKEN_URL)
        .header("Authorization", &format!("basic {CLIENT_BASIC}"))
        .send_form(form.iter().copied())?
        .body_mut()
        .read_json()?;
    if v["access_token"].as_str().is_none() {
        bail!("no token: {}", v["errorMessage"].as_str().unwrap_or("unknown error"));
    }
    Ok(v)
}

/// Explains a refused token request (4xx); network errors stay as they are.
fn rejected(e: anyhow::Error, why: &'static str) -> anyhow::Error {
    match e.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::StatusCode(400..=403)) => e.context(why),
        _ => e.context("couldn't reach Epic"),
    }
}

fn save(data: &Path, t: &Value) -> Result<()> {
    let refresh = t["refresh_token"].as_str().context("no refresh token")?;
    let sealed = crate::secret::seal(refresh).context("encrypting the Epic token")?;
    let out = serde_json::json!({
        "account": t["account_id"], "name": t["displayName"], "refresh": sealed,
    });
    write(data, &out)
}

/// Keeps the token: a later refresh that works clears the mark.
fn mark_expired(data: &Path, v: &Value) {
    let mut v = v.clone();
    v["expired"] = true.into();
    if let Some(e) = token_file(data).exists().then(|| write(data, &v).err()).flatten() {
        log::warn!("saving the Epic sign-in state: {e:#}");
    }
}

fn write(data: &Path, out: &Value) -> Result<()> {
    let tmp = token_file(data).with_extension("json.tmp");
    std::fs::write(&tmp, out.to_string())?;
    std::fs::rename(&tmp, token_file(data))?;
    Ok(())
}

/// A fresh access token and the account id; the rotated refresh token is saved.
fn session(data: &Path) -> Result<(String, String)> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let v: Value = serde_json::from_str(&std::fs::read_to_string(token_file(data)).context("not signed in to Epic")?)?;
    let Some(refresh) = v["refresh"].as_str().and_then(crate::secret::open) else {
        mark_expired(data, &v);
        bail!("the Epic sign-in can't be read on this Windows account; sign in again");
    };
    let mut t = match token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("token_type", "eg1")]) {
        Ok(t) => t,
        Err(e) => {
            if matches!(e.downcast_ref(), Some(ureq::Error::StatusCode(400..=403))) {
                mark_expired(data, &v);
            }
            return Err(rejected(e, "the Epic sign-in expired; sign in again in Settings → Stores"));
        }
    };
    if !token_file(data).exists() {
        bail!("signed out of Epic");
    }
    if t["displayName"].is_null() {
        t["displayName"] = v["name"].clone();
    }
    save(data, &t)?;
    Ok((t["access_token"].as_str().unwrap_or_default().to_string(), t["account_id"].as_str().unwrap_or_default().to_string()))
}

fn get(url: &str, token: &str) -> Result<Value> {
    throttle(url);
    Ok(agent().get(url).header("Authorization", &format!("bearer {token}")).call()?.body_mut().read_json()?)
}

pub fn launch_uri(ns: &str, cat: &str, app: &str) -> String {
    format!("com.epicgames.launcher://apps/{ns}%3A{cat}%3A{app}?action=launch&silent=true")
}

fn install_uri(ns: &str, cat: &str, app: &str) -> String {
    format!("com.epicgames.launcher://apps/{ns}%3A{cat}%3A{app}?action=install")
}

pub fn scan(data: &Path) -> Result<Vec<StoreGame>> {
    let mut games: HashMap<String, StoreGame> = HashMap::new();
    // An expired sign-in still lets installed games sync, as when signed out.
    match account(data).map(|_| owned(data)) {
        Some(Ok(list)) => games.extend(list.into_iter().map(|g| (g.id.clone(), g))),
        Some(Err(e)) => log::warn!("Epic library: {e:#}; syncing installed games only"),
        None => {}
    }
    for g in installed() {
        let e = games.entry(g.id.clone()).or_default();
        let (name, playtime) = (if e.name.is_empty() { g.name.clone() } else { e.name.clone() }, e.playtime_min);
        *e = StoreGame { name, playtime_min: playtime, ..g };
    }
    let mut v: Vec<StoreGame> = games.into_values().collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(v)
}

/// Owned games: library items that are launchable applications (no DLC, plugins, Unreal assets, or
/// games the EA App / Ubisoft Connect manage: those come from their own stores).
fn owned(data: &Path) -> Result<Vec<StoreGame>> {
    let (tok, account) = session(data)?;
    let mut items = Vec::new();
    let mut url = LIBRARY_URL.to_string();
    for _ in 0..50 {
        let page = get(&url, &tok)?;
        // A page without its list isn't "no games": linked ones would go back to Install.
        items.extend(page["records"].as_array().cloned().context("Epic sent no library list")?);
        match page["responseMetadata"]["nextCursor"].as_str() {
            Some(c) if !c.is_empty() => url = format!("{LIBRARY_URL}&cursor={c}"),
            _ => break,
        }
    }
    let cache_path = data.join("epic-catalog.json");
    let mut cache: HashMap<String, Value> = std::fs::read_to_string(&cache_path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let (mut fetched, mut failed) = (0, false);
    let mut out = Vec::new();
    // Games' app names by (namespace, catalog id), and what isn't a game.
    let (mut apps, mut addons) = (HashMap::new(), Vec::new());
    for it in &items {
        let (ns, cat, app) = (it["namespace"].as_str().unwrap_or(""), it["catalogItemId"].as_str().unwrap_or(""), it["appName"].as_str().unwrap_or(""));
        // Some add-ons have no app name.
        if ns.is_empty() || ns == "ue" || cat.is_empty() || it["sandboxType"] == "PRIVATE" {
            continue;
        }
        let key = format!("{ns}:{cat}");
        if !cache.contains_key(&key) {
            let url = format!("{CATALOG_URL}/{ns}/bulk/items?id={cat}&country=US&locale=en-US&includeMainGameDetails=true");
            match get(&url, &tok) {
                Ok(v) if v[cat].is_object() => {
                    cache.insert(key.clone(), v[cat].clone());
                    fetched += 1;
                }
                Ok(_) => log::info!("Epic catalog has no {key}"),
                Err(e) => {
                    failed = true;
                    log::warn!("Epic catalog {key}: {e:#}");
                }
            }
        }
        let Some(item) = cache.get(&key).filter(|v| v.is_object()) else { continue };
        if !is_game(item) {
            addons.push((ns, item.clone()));
            continue;
        }
        if app.is_empty() {
            continue;
        }
        apps.insert((ns, cat), app);
        let title = item["title"].as_str().unwrap_or(app).replace(['™', '®'], "").trim().to_string();
        out.push(StoreGame { id: app.into(), name: title, open: Some(install_uri(ns, cat, app)), ..Default::default() });
    }
    if fetched > 0 {
        let _ = std::fs::write(&cache_path, serde_json::to_string(&cache)?);
    }
    // An incomplete read keeps the last DLC list.
    if !failed {
        if let Err(e) = crate::dlc::save(data, super::Store::Epic, &dlc_of(&apps, &addons)) {
            log::warn!("saving Epic's DLC: {e}");
        }
    }
    // Playtime per app name, in seconds.
    let pt = get(&format!("https://library-service.live.use1a.on.epicgames.com/library/api/public/playtime/account/{account}/all"), &tok);
    if let Ok(Value::Array(list)) = pt {
        let by: HashMap<&str, i64> = list.iter().filter_map(|p| Some((p["artifactId"].as_str()?, p["totalTime"].as_i64()?))).collect();
        for g in &mut out {
            g.playtime_min = by.get(g.id.as_str()).map(|s| s / 60);
        }
    }
    Ok(out)
}

/// Owned DLC by its game's app name.
fn dlc_of(apps: &HashMap<(&str, &str), &str>, addons: &[(&str, Value)]) -> HashMap<String, Vec<crate::dlc::Dlc>> {
    let mut out: HashMap<String, Vec<crate::dlc::Dlc>> = HashMap::new();
    for (ns, item) in addons {
        let mains = item["mainGameItemList"].as_array().into_iter().flatten().chain([&item["mainGameItem"]]);
        let games: std::collections::BTreeSet<&str> = mains.filter_map(|m| apps.get(&(*ns, m["id"].as_str()?)).copied()).collect();
        let (Some(id), Some(name)) = (item["id"].as_str(), item["title"].as_str()) else { continue };
        let images = item["keyImages"].as_array();
        let image = ["DieselGameBox", "DieselGameBoxTall"].iter().find_map(|t| images?.iter().find(|i| i["type"] == *t)?["url"].as_str());
        for g in games {
            let v = out.entry(g.to_string()).or_default();
            if v.iter().all(|d| d.id != id) {
                v.push(crate::dlc::Dlc {
                    id: id.into(),
                    name: name.replace(['™', '®'], "").trim().into(),
                    // The originals can be 2560 px wide.
                    image: image.filter(|u| u.starts_with("https://") && !u.contains('?')).map(|u| format!("{u}?w=480&resize=1")),
                    url: None,
                });
            }
        }
    }
    out
}

/// Playnite's rules for a catalog item being a game.
fn is_game(item: &Value) -> bool {
    let cats: Vec<&str> = item["categories"].as_array().into_iter().flatten().filter_map(|c| c["path"].as_str()).collect();
    let attr = |k: &str| item["customAttributes"][k]["value"].as_str().unwrap_or("").to_lowercase();
    cats.contains(&"applications")
        && !(item["mainGameItem"].is_object() && !cats.contains(&"addons/launchable"))
        && !cats.iter().any(|c| matches!(*c, "digitalextras" | "plugins" | "plugins/engine"))
        && attr("ThirdPartyManagedApp") != "the ea app"
        && attr("partnerLinkType") != "ubisoft"
}

fn manifests_dir() -> PathBuf {
    let pd = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    pd.join(r"Epic\EpicGamesLauncher\Data\Manifests")
}

/// Installed games from the launcher's `*.item` manifests.
pub fn installed() -> Vec<StoreGame> {
    std::fs::read_dir(manifests_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|e| parse_manifest(&std::fs::read_to_string(e.path()).ok()?))
        .filter(|g| g.install_dir.as_deref().is_some_and(|d| Path::new(d).is_dir()))
        .collect()
}

fn parse_manifest(text: &str) -> Option<StoreGame> {
    let m: Value = serde_json::from_str(text).ok()?;
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let cats: Vec<&str> = m["AppCategories"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
    let plugin = cats.iter().any(|c| matches!(*c, "plugins" | "plugins/engine"))
        || (cats.contains(&"addons") && !cats.contains(&"addons/launchable"))
        || m["CompatibleApps"].as_array().into_iter().flatten().any(|c| c.as_str().is_some_and(|c| c.starts_with("UE_")))
        || s("TechnicalType").contains("plugins/engine");
    let (app, ns, cat, dir) = (s("AppName"), s("CatalogNamespace"), s("CatalogItemId"), s("InstallLocation"));
    if plugin || app.is_empty() || dir.is_empty() || m["bIsIncompleteInstall"] == true {
        return None;
    }
    let name = Some(s("DisplayName")).filter(|n| !n.is_empty()).unwrap_or_else(|| Path::new(&dir).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
    Some(StoreGame {
        id: app.clone(),
        name: name.replace(['™', '®'], "").trim().to_string(),
        installed: true,
        install_dir: Some(dir),
        exe: Some(launch_uri(&ns, &cat, &app)),
        open: Some(install_uri(&ns, &cat, &app)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_sign_ins_are_marked() {
        let dir = std::env::temp_dir().join(format!("gamut-epic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Signed out meanwhile: nothing comes back.
        mark_expired(&dir, &serde_json::json!({}));
        assert!(account(&dir).is_none());
        let t = serde_json::json!({"account_id": "1", "displayName": "Tag", "refresh_token": "r"});
        let expired = || account(&dir).unwrap().expired;
        save(&dir, &t).unwrap();
        assert!(!expired());
        let v = serde_json::from_str(&std::fs::read_to_string(token_file(&dir)).unwrap()).unwrap();
        mark_expired(&dir, &v);
        assert!(expired() && account(&dir).unwrap().name == "Tag");
        save(&dir, &t).unwrap();
        assert!(!expired());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn codes_manifests_and_filters() {
        assert_eq!(code_from(r#"{"redirectUrl":"x","authorizationCode":"abc123","sid":null}"#).as_deref(), Some("abc123"));
        assert_eq!(code_from(" abc123 ").as_deref(), Some("abc123"));
        assert_eq!(code_from("https://evil/?x=1"), None);
        assert_eq!(code_from(r#"{"authorizationCode":null}"#), None);

        let g = parse_manifest(r#"{"AppName":"Fortnite","DisplayName":"Fortnite™","CatalogNamespace":"fn","CatalogItemId":"4fe7","InstallLocation":"D:\\Epic\\Fortnite","AppCategories":["public","games","applications"]}"#).unwrap();
        assert_eq!((g.id.as_str(), g.name.as_str()), ("Fortnite", "Fortnite"));
        assert_eq!(g.exe.as_deref(), Some("com.epicgames.launcher://apps/fn%3A4fe7%3AFortnite?action=launch&silent=true"));
        assert!(parse_manifest(r#"{"AppName":"P","InstallLocation":"D:\\x","AppCategories":["plugins","engine"]}"#).is_none());
        assert!(parse_manifest(r#"{"AppName":"D","InstallLocation":"D:\\x","AppCategories":["addons"]}"#).is_none());

        let game = serde_json::json!({"categories":[{"path":"games"},{"path":"applications"}]});
        let dlc = serde_json::json!({"categories":[{"path":"applications"}],"mainGameItem":{"id":"x"}});
        let ea = serde_json::json!({"categories":[{"path":"applications"}],"customAttributes":{"ThirdPartyManagedApp":{"value":"The EA App"}}});
        let asset = serde_json::json!({"categories":[{"path":"assets"}]});
        assert_eq!([&game, &dlc, &ea, &asset].map(is_game), [true, false, false, false]);
    }

    #[test]
    fn matches_dlc_to_its_game() {
        let apps = HashMap::from([(("ns", "game"), "App"), (("other", "game"), "Other")]);
        let item = |id: &str, main: &str| {
            serde_json::json!({"id": id, "title": format!("{id}™"), "mainGameItem": {"id": main}, "mainGameItemList": [{"id": main}],
                "keyImages": [{"type": "DieselGameBoxTall", "url": "https://tall"}, {"type": "DieselGameBox", "url": "https://wide"}]})
        };
        let m = dlc_of(&apps, &[("ns", item("a", "game")), ("ns", item("b", "unknown")), ("ns", serde_json::json!({"id": "c", "title": "Soundtrack"}))]);
        let dlc = crate::dlc::Dlc { id: "a".into(), name: "a".into(), image: Some("https://wide?w=480&resize=1".into()), url: None };
        assert_eq!(m, HashMap::from([("App".to_string(), vec![dlc])]));
    }
}
