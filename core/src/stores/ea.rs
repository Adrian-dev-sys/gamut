//! EA App: owned games and playtime from EA's web API after the user signs in (window in `app/src/signin.rs`),
//! installed ones from the registry value EA names for each game. Docs: docs/stores.md.
use super::achievements::{trouble, unlocked_at, HttpError, Trouble};
use super::{Account, Store, StoreGame};
use crate::achievements::{Achievement, Fetched};
use crate::dlc::{ByGame, Dlc};
use crate::http::{agent, encode, throttle};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const LOGIN_URL: &str = "https://www.ea.com/login";
/// The sign-in's cookies belong to this site.
pub const COOKIE_URL: &str = "https://accounts.ea.com/connect/auth";
/// Gives an access token for those cookies (as Lutris and PlayniteAchievements do).
const TOKEN_URL: &str =
    "https://accounts.ea.com/connect/auth?client_id=ORIGIN_JS_SDK&response_type=token&redirect_uri=nucleus:rest&prompt=none";
const API_URL: &str = "https://service-aggregation-layer.juno.ea.com/graphql";
/// Opens the EA App's library.
pub const LIBRARY: &str = "origin2://library/open";

const PLAYER: &str = "query { me { player { psd displayName } } }";
/// Only EA's own storefront: copies on Steam or Epic come from there.
const OWNED: &str = "query owned($type: [GameProductType!]!, $limit: Int, $next: String) { me { ownedGameProducts(
    locale: \"DEFAULT\" entitlementEnabled: true storefronts: [EA] platforms: [PC]
    type: $type paging: { limit: $limit, next: $next }
  ) { next items { originOfferId product {
    name gameSlug isUngatedTrial trialDetails { trialType } gameProductUser { ownershipMethods }
    baseItem { title gameType baseGameSlug keyArt { largestImage { path } } packArt { largestImage { path } } }
  } } } } }";
const GAMES: [&str; 2] = ["DIGITAL_FULL_GAME", "PACKAGED_FULL_GAME"];
const EXTRAS: [&str; 2] = ["DIGITAL_EXTRA_CONTENT", "PACKAGED_EXTRA_CONTENT"];
/// As PlayniteAchievements asks it.
const ACHIEVEMENTS: &str = "query achievements($id: String!, $psd: String!) {
    achievements(offerId: $id, playerPsd: $psd, showHidden: true, locale: \"US\") {
      id achievements { id name description awardCount date } } }";
const OFFERS: &str = "query offers($ids: [String!]!) {
    legacyOffers(offerIds: $ids, locale: \"DEFAULT\") { offerId: id contentId installCheckOverride } }";
const PLAYTIME: &str = "query played($slugs: [String!]!) {
    me { recentGames(gameSlugs: $slugs) { items { gameSlug totalPlayTimeSeconds } } } }";

/// Ways of owning a game that end with a subscription (EA Play, Game Pass), from Playnite's EA plugin.
const SUBSCRIPTIONS: [&str; 6] = ["VAULT", "XGP_VAULT", "STEAM_VAULT", "STEAM_SUBSCRIPTION", "EPIC_VAULT", "EPIC_SUBSCRIPTION"];

/// Cookies can change with each token: one request (or sign-in) at a time. Also guards the files.
static LOCK: Mutex<()> = Mutex::new(());

type Cookies = BTreeMap<String, String>;

/// An owned game, as saved in `ea-games.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Owned {
    /// The offer id (Playnite's `GameId`).
    id: String,
    name: String,
    slug: String,
    subscription: bool,
    /// What the EA App's links take.
    content: String,
    /// `[registry value with the folder]file in it`.
    check: String,
}

fn token_file(data: &Path) -> PathBuf {
    data.join("ea.json")
}

fn games_file(data: &Path) -> PathBuf {
    data.join("ea-games.json")
}

fn write(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    Ok(std::fs::rename(&tmp, path)?)
}

fn load(data: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(token_file(data)).ok()?).ok()
}

/// Changes one field, unless the user signed out meanwhile. Call with `LOCK` held.
fn set(data: &Path, key: &str, value: Value) {
    let Some(mut v) = load(data) else { return };
    if v[key] != value {
        v[key] = value;
        if let Err(e) = write(&token_file(data), &v.to_string()) {
            log::warn!("saving the EA sign-in state: {e:#}");
        }
    }
}

pub fn account(data: &Path) -> Option<Account> {
    let v = load(data)?;
    Some(Account {
        name: v["name"].as_str().unwrap_or("EA account").into(),
        expired: v["expired"] == true,
        problem: v["problem"].as_str().map(Into::into),
    })
}

pub fn logout(data: &Path) {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(token_file(data));
    let _ = std::fs::remove_file(games_file(data));
    crate::dlc::forget(data, Store::Ea);
}

/// What a page the sign-in window opens means: None = keep going, Ok = signed in.
pub fn redirect_result(url: &str) -> Option<Result<(), String>> {
    let rest = url.strip_prefix("https://www.ea.com")?;
    let (path, query) = rest.split('#').next()?.split_once('?').unwrap_or((rest, ""));
    if path.trim_end_matches('/') == "/login_check" {
        let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).filter(|v| !v.is_empty());
        return match (get("code"), get("error")) {
            (Some(_), _) => Some(Ok(())),
            (None, Some(e)) => Some(Err(e.into())),
            _ => None,
        };
    }
    // The home page, maybe a language's ("/en-gb"): where it ends if that redirect wasn't seen.
    let lang = path.trim_matches('/');
    let home = lang.is_empty() || (matches!(lang.len(), 2 | 5) && lang.split('-').all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic())));
    (home && (rest.is_empty() || rest.starts_with(['/', '?', '#']))).then_some(Ok(()))
}

/// The sign-in's cookies (name, value, domain) as JSON for `login`.
pub fn pick_cookies<'a>(all: impl Iterator<Item = (&'a str, &'a str, &'a str)>) -> Option<String> {
    let mut all: Vec<_> = all.filter(|c| keeps_cookie(c.0, c.2)).collect();
    // The sign-in site's own come last, so they win over ea.com-wide ones of the same name.
    all.sort_by_key(|c| c.2.len());
    let kept: BTreeMap<&str, &str> = all.into_iter().map(|c| (c.0, c.1)).collect();
    serde_json::to_string(&kept).ok().filter(|_| !kept.is_empty())
}

/// Cookies of bot checks (Akamai, Cloudflare, DataDome, PerimeterX, Imperva), by the start of their names.
const BOT_CHECKS: [&str; 12] =
    ["_abck", "ak_", "aka_", "akavpau", "bm_", "sbsd", "cf_", "__cf", "datadome", "_px", "incap_", "visid_incap"];

/// Whether to keep a cookie: those the browser would send to the sign-in site, but never bot checks'.
fn keeps_cookie(name: &str, domain: &str) -> bool {
    let bots = BOT_CHECKS.iter().any(|p| name.to_ascii_lowercase().starts_with(p));
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    matches!(domain.as_str(), "accounts.ea.com" | "ea.com") && !bots
}

/// For a header: anything that could end the cookie is left out.
fn header(cookies: &Cookies) -> String {
    let ok = |s: &str| s.bytes().all(|b| (b == b' ' || b.is_ascii_graphic()) && b != b';');
    let pairs = cookies.iter().filter(|(k, v)| !k.is_empty() && !k.contains('=') && ok(k) && ok(v));
    pairs.map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

/// Applies a `Set-Cookie` header from the sign-in site.
fn update(cookies: &mut Cookies, set_cookie: &str) {
    let mut parts = set_cookie.split(';').map(str::trim);
    let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else { return };
    let attr = |k: &str| parts.clone().find_map(|p| p.split_once('=').filter(|(n, _)| n.eq_ignore_ascii_case(k))).map(|(_, v)| v);
    if !keeps_cookie(name, attr("domain").unwrap_or("accounts.ea.com")) {
        return;
    }
    let ended = value.is_empty() || attr("max-age").and_then(|a| a.parse::<i64>().ok()).is_some_and(|a| a <= 0);
    if ended {
        cookies.remove(name);
    } else {
        cookies.insert(name.into(), value.into());
    }
}

/// An access token for the cookies, which EA may change. None = EA wants a new sign-in.
fn token(cookies: &mut Cookies) -> Result<Option<String>> {
    throttle(TOKEN_URL);
    let req = agent().get(TOKEN_URL).config().http_status_as_error(false).max_redirects(0).max_redirects_will_error(false).build();
    let mut r = req.header("Cookie", &header(cookies)).call().context("couldn't reach EA")?;
    let status = r.status().as_u16();
    let changed: Vec<String> = r.headers().get_all("set-cookie").iter().filter_map(|v| Some(v.to_str().ok()?.to_string())).collect();
    let v: Value = r.body_mut().read_json().unwrap_or_default();
    let access = parse_token(status, &v)?;
    if access.is_some() {
        changed.iter().for_each(|c| update(cookies, c));
    }
    Ok(access)
}

/// Only EA's own answer counts as expired: not outages, rate limits or a firewall's page.
fn parse_token(status: u16, v: &Value) -> Result<Option<String>> {
    match v["access_token"].as_str().filter(|t| !t.is_empty()) {
        Some(t) if status == 200 => Ok(Some(t.into())),
        _ if v["error"] == "login_required" => Ok(None),
        _ => bail!("EA didn't give a token (HTTP {status})"),
    }
}

fn seal(cookies: &Cookies) -> Result<String> {
    crate::secret::seal(&serde_json::to_string(cookies)?).context("encrypting the EA sign-in")
}

/// Signs in with the window's cookies (a JSON object); returns the account's name.
pub fn login(data: &Path, cookies: &str) -> Result<String> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cookies: Cookies = serde_json::from_str(cookies).ok().context("the sign-in window gave no cookies")?;
    let Some(access) = token(&mut cookies)? else {
        // Names only.
        log::warn!("EA refused the sign-in; cookies: {:?}", cookies.keys());
        bail!("EA didn't accept the sign-in");
    };
    let v = query(&access, PLAYER, json!({})).context("reading the account")?;
    let name = v["me"]["player"]["displayName"].as_str().unwrap_or("EA account").to_string();
    // It could be another account's.
    let _ = std::fs::remove_file(games_file(data));
    crate::dlc::forget(data, Store::Ea);
    write(&token_file(data), &json!({ "name": name, "cookies": seal(&cookies)? }).to_string())?;
    Ok(name)
}

/// A fresh access token; changed cookies are saved.
fn session(data: &Path) -> Result<String> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let v = load(data).context("not signed in to EA")?;
    let saved = v["cookies"].as_str().and_then(crate::secret::open).and_then(|s| serde_json::from_str::<Cookies>(&s).ok());
    // Sealed for another Windows user or PC: as good as expired.
    let (access, cookies) = match saved.clone() {
        Some(mut c) => (token(&mut c)?, Some(c)),
        None => (None, None),
    };
    // The cookies stay: a later request that works clears the mark.
    let Some(access) = access else {
        set(data, "expired", true.into());
        bail!("the EA sign-in expired; sign in again in Settings → Stores");
    };
    if let Some(c) = cookies.filter(|c| saved.as_ref() != Some(c)) {
        set(data, "cookies", seal(&c)?.into());
    }
    if v["expired"] == true {
        set(data, "expired", false.into());
    }
    Ok(access)
}

/// The answer's `data`. A partial one fails: its gaps would look like bought or removed games.
/// Errors never include EA's text, which can name the account.
fn query(access: &str, query: &str, variables: Value) -> Result<Value> {
    let (status, v) = post(Some(access), query, variables)?;
    parse_answer(status, v)
}

fn parse_answer(status: u16, mut v: Value) -> Result<Value> {
    let errors = v["errors"].as_array().map_or(0, Vec::len);
    if status != 200 || errors > 0 || !v["data"].is_object() {
        return Err(HttpError(status, format!("EA refused the request or part of it (HTTP {status}, {errors} errors)")).into());
    }
    Ok(v["data"].take())
}

fn post(access: Option<&str>, query: &str, variables: Value) -> Result<(u16, Value)> {
    throttle(API_URL);
    let mut req = agent().post(API_URL).config().http_status_as_error(false).build();
    if let Some(a) = access {
        req = req.header("Authorization", &format!("Bearer {a}"));
    }
    let mut r = req.send_json(json!({ "query": query, "variables": variables })).context("couldn't reach EA")?;
    let status = r.status().as_u16();
    Ok((status, r.body_mut().read_json().unwrap_or_default()))
}

pub fn scan(data: &Path) -> Result<Vec<StoreGame>> {
    let access = session(data);
    let read = access.as_ref().map_err(|e| anyhow::anyhow!("{e:#}")).and_then(|a| owned(a, &saved(data)));
    let dlc = access.as_ref().ok().zip(read.as_ref().ok()).map(|(a, games)| addons(a, games));
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !token_file(data).exists() {
        bail!("not signed in to EA");
    }
    let (games, times) = match read {
        Ok(games) => {
            write(&games_file(data), &serde_json::to_string(&games)?)?;
            set(data, "problem", Value::Null);
            // A failed read keeps the last list.
            if let Some(Err(e)) = dlc.map(|d| d.and_then(|d| crate::dlc::save(data, Store::Ea, &d))) {
                log::warn!("EA's DLC not read: {e:#}");
            }
            drop(_one);
            let times = access.map(|a| playtime(&a, &games)).unwrap_or_default();
            (games, times)
        }
        // The last list still tells what's installed.
        Err(e) => {
            let games = saved(data);
            if games.is_empty() {
                return Err(e);
            }
            log::warn!("EA's games not read: {e:#}");
            set(data, "problem", "couldn't read your EA games; it used the last list".into());
            (games, BTreeMap::new())
        }
    };
    let mut out = games_from(&games, &registry);
    for (g, o) in out.iter_mut().zip(&games) {
        g.playtime_min = times.get(&o.slug).copied();
    }
    Ok(out)
}

fn saved(data: &Path) -> Vec<Owned> {
    let text = std::fs::read_to_string(games_file(data)).ok();
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Installed games of the last list read.
pub fn installed(data: &Path) -> Vec<StoreGame> {
    let mut out = games_from(&saved(data), &registry);
    out.retain(|g| g.installed);
    out
}

/// The owned games. Link and install details don't change, so known ones are kept.
fn owned(access: &str, known: &[Owned]) -> Result<Vec<Owned>> {
    let (mut games, mut left_out) = (Vec::<Owned>::new(), BTreeMap::new());
    for v in pages(access, &GAMES).context("reading the games list")? {
        parse_owned(&v, &mut games, &mut left_out)?;
    }
    let subscription = games.iter().filter(|g| g.subscription).count();
    log::info!("EA account: {} games, {subscription} only by subscription, left out {left_out:?}", games.len());
    for g in games.iter_mut() {
        if let Some(k) = known.iter().find(|k| k.id == g.id) {
            (g.content, g.check) = (k.content.clone(), k.check.clone());
        }
    }
    let new: Vec<String> = games.iter().filter(|g| g.content.is_empty()).map(|g| g.id.clone()).collect();
    for ids in new.chunks(100) {
        // Some may be unknown there: the rest still count, and these are asked for again next time.
        match post(None, OFFERS, json!({ "ids": ids }))? {
            (200, v) => add_offers(&mut games, &v["data"]),
            (status, _) => log::warn!("EA's install details not read: HTTP {status}"),
        }
    }
    Ok(games)
}

/// Every page of what's owned of these types, or an error: a list cut short would look like removed games.
fn pages(access: &str, types: &[&str]) -> Result<Vec<Value>> {
    let (mut out, mut next) = (Vec::new(), Value::Null);
    while out.len() < 50 {
        let v = query(access, OWNED, json!({ "type": types, "limit": 100, "next": next }))?;
        let to = v["me"]["ownedGameProducts"]["next"].clone();
        out.push(v);
        if to.is_null() || to == "" {
            return Ok(out);
        }
        if to == next {
            break;
        }
        next = to;
    }
    bail!("EA's list doesn't end")
}

fn items(v: &Value) -> Result<&Vec<Value>> {
    v["me"]["ownedGameProducts"]["items"].as_array().context("EA sent no list")
}

/// An item's id and name.
fn named(e: &Value) -> Option<(&str, String)> {
    Some((e["originOfferId"].as_str().filter(|i| !i.is_empty())?, clean(&e["product"]["name"])?))
}

fn clean(name: &Value) -> Option<String> {
    Some(name.as_str()?.replace(['™', '®', '©'], "").trim().to_string()).filter(|n| !n.is_empty())
}

fn by_subscription(p: &Value) -> bool {
    let methods: Vec<&str> = p["gameProductUser"]["ownershipMethods"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    !methods.is_empty() && methods.iter().all(|m| SUBSCRIPTIONS.contains(m))
}

/// Adds a page's games.
fn parse_owned(v: &Value, games: &mut Vec<Owned>, left_out: &mut BTreeMap<&'static str, usize>) -> Result<()> {
    for e in items(v)? {
        let p = &e["product"];
        let Some((id, name)) = named(e) else {
            *left_out.entry("no id or name").or_default() += 1;
            continue;
        };
        let why = [
            (p["isUngatedTrial"] == true || p["trialDetails"].is_object(), "trial"),
            (p["baseItem"]["gameType"].as_str().is_some_and(|t| t != "BASE_GAME"), "not a game"),
            (games.iter().any(|g| g.id == id), "repeated"),
        ];
        if let Some((_, why)) = why.iter().find(|w| w.0) {
            *left_out.entry(*why).or_default() += 1;
            continue;
        }
        let slug = p["gameSlug"].as_str().unwrap_or_default().into();
        games.push(Owned { id: id.into(), name, slug, subscription: by_subscription(p), ..Default::default() });
    }
    Ok(())
}

/// The owned add-ons of `games`.
fn addons(access: &str, games: &[Owned]) -> Result<ByGame> {
    let (mut out, mut left_out) = (ByGame::new(), BTreeMap::new());
    for v in pages(access, &EXTRAS).context("reading the add-ons list")? {
        parse_addons(&v, games, &mut out, &mut left_out)?;
    }
    let n = out.values().map(Vec::len).sum::<usize>();
    log::info!("EA account: {n} add-ons of {} games, left out {left_out:?}", out.len());
    Ok(out)
}

/// Adds a page's add-ons to the games they name (every edition). In-game currency isn't DLC.
fn parse_addons(v: &Value, games: &[Owned], out: &mut ByGame, left_out: &mut BTreeMap<&'static str, usize>) -> Result<()> {
    for e in items(v)? {
        let (p, base) = (&e["product"], &e["product"]["baseItem"]);
        let Some((id, name)) = named(e) else {
            *left_out.entry("no id or name").or_default() += 1;
            continue;
        };
        let of: Vec<&Owned> = games.iter().filter(|g| !g.slug.is_empty() && base["baseGameSlug"] == g.slug.as_str()).collect();
        let why = [(base["gameType"] == "CURRENCY", "currency"), (by_subscription(p), "subscription"), (of.is_empty(), "no owned game")];
        if let Some((_, why)) = why.iter().find(|w| w.0) {
            *left_out.entry(*why).or_default() += 1;
            continue;
        }
        // Full size is over 1500 px wide; EA's image server can scale.
        let image = ["keyArt", "packArt"].iter().filter_map(|k| base[k]["largestImage"]["path"].as_str()).find(|i| i.starts_with("https://"));
        let image = image.map(|i| if i.starts_with("https://app-images.ea.com/") && !i.contains('?') { format!("{i}?w=460") } else { i.into() });
        // Some bundles are only named after their game.
        let name = if of.iter().any(|g| g.name == name) { clean(&base["title"]).unwrap_or(name) } else { name };
        for g in of {
            let list = out.entry(g.id.clone()).or_default();
            if list.iter().all(|d| d.id != id) {
                list.push(Dlc { id: id.into(), name: name.clone(), image: image.clone(), url: None });
            }
        }
    }
    Ok(())
}

/// A session for reading achievements.
pub struct Achievements {
    access: String,
    /// The player's id, which the request needs.
    psd: String,
}

impl Achievements {
    pub fn open(data: &Path) -> Result<Self> {
        let access = session(data)?;
        let v = query(&access, PLAYER, json!({})).context("reading the account")?;
        let psd = match &v["me"]["player"]["psd"] {
            Value::String(s) if !s.is_empty() => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => bail!("EA sent no player id"),
        };
        Ok(Achievements { access, psd })
    }

    /// EA has nothing cheaper than the lists. They aren't kept for `fetch`: one from before an unlock would be saved.
    pub fn stamps(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        let mut out = HashMap::new();
        for id in ids {
            match self.list(id) {
                Ok(l) if l.is_empty() => {}
                Ok(l) => {
                    out.insert(id.clone(), stamp(&l));
                }
                Err(e) if trouble(&e) != Trouble::Game => return Err(e),
                Err(e) => log::warn!("EA achievements of {id} not read: {e:#}"),
            }
        }
        Ok(out)
    }

    pub fn fetch(&self, id: &str) -> Result<Fetched> {
        let items = self.list(id)?;
        Ok(if items.is_empty() { Fetched::None } else { Fetched::List { items, full: true } })
    }

    fn list(&self, id: &str) -> Result<Vec<Achievement>> {
        parse_achievements(&query(&self.access, ACHIEVEMENTS, json!({ "id": id, "psd": self.psd }))?)
    }
}

fn stamp(list: &[Achievement]) -> String {
    let done = || list.iter().filter(|a| a.unlocked > 0);
    format!("{}/{},{}", done().count(), list.len(), done().map(|a| a.unlocked).max().unwrap_or(0))
}

/// All sets of a game (its expansions can have their own). EA has no icons, rarity or hidden marks.
fn parse_achievements(v: &Value) -> Result<Vec<Achievement>> {
    let sets = match v.get("achievements") {
        // Without errors (`query` fails on those), this game has none.
        Some(Value::Null) => return Ok(Vec::new()),
        s => s.and_then(Value::as_array).context("EA sent no achievements list")?,
    };
    let text = |v: &Value| match v {
        Value::Number(n) => n.to_string(),
        v => v.as_str().unwrap_or_default().trim().to_string(),
    };
    let mut out: Vec<Achievement> = Vec::new();
    for s in sets {
        for a in s["achievements"].as_array().into_iter().flatten() {
            let (id, mut name) = (text(&a["id"]), text(&a["name"]));
            let got = match &a["awardCount"] {
                Value::Null => false,
                n => n.as_i64().context("EA sent an unknown unlock count")? > 0,
            };
            if id.is_empty() {
                bail!("EA sent an achievement without an id");
            }
            if name.is_empty() {
                name = "Hidden achievement".into();
            }
            let key = format!("{}:{id}", text(&s["id"]));
            if out.iter().all(|x| x.key != key) {
                let unlocked = if got { unlocked_at(a["date"].as_str()) } else { 0 };
                out.push(Achievement { key, name, description: text(&a["description"]), unlocked, ..Default::default() });
            }
        }
    }
    Ok(out)
}

fn add_offers(games: &mut [Owned], v: &Value) {
    for o in v["legacyOffers"].as_array().into_iter().flatten() {
        if let Some(g) = games.iter_mut().find(|g| o["offerId"] == g.id.as_str()) {
            g.content = o["contentId"].as_str().unwrap_or_default().into();
            g.check = o["installCheckOverride"].as_str().unwrap_or_default().into();
        }
    }
}

/// Minutes played by slug, asked one game at a time as Playnite does. A failure only leaves times out.
fn playtime(access: &str, games: &[Owned]) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    let slugs: std::collections::BTreeSet<&str> = games.iter().map(|g| g.slug.as_str()).filter(|s| !s.is_empty()).collect();
    for slug in &slugs {
        match query(access, PLAYTIME, json!({ "slugs": [slug] })) {
            Ok(v) => out.extend(parse_playtime(&v, slug).map(|m| (slug.to_string(), m))),
            Err(e) => {
                log::warn!("EA's playtime not read: {e:#}");
                break;
            }
        }
    }
    log::info!("EA account: playtime for {} of {} games", out.len(), slugs.len());
    out
}

fn parse_playtime(v: &Value, slug: &str) -> Option<i64> {
    let item = v["me"]["recentGames"]["items"].as_array()?.iter().find(|i| i["gameSlug"] == slug)?;
    Some(item["totalPlayTimeSeconds"].as_i64()? / 60).filter(|m| *m > 0)
}

/// Starts the game, or offers to install it (Playnite uses it for both).
fn link(content: &str) -> String {
    if content.is_empty() { LIBRARY.into() } else { format!("origin2://game/launch/?offerIds={}", encode(content)) }
}

/// One for each of `owned`, in order. `read` gives a registry value.
fn games_from(owned: &[Owned], read: &dyn Fn(&str) -> Option<String>) -> Vec<StoreGame> {
    let game = |o: &Owned| {
        let dir = install_dir(&o.check, read);
        StoreGame {
            id: o.id.clone(),
            name: o.name.clone(),
            installed: dir.is_some(),
            exe: dir.is_some().then(|| link(&o.content)),
            install_dir: dir.map(|d| d.display().to_string()),
            open: Some(link(&o.content)),
            subscription: o.subscription,
            ..Default::default()
        }
    };
    owned.iter().map(game).collect()
}

/// Where a game is installed. Steam's and Epic's copies write the same registry value, so theirs don't count.
fn install_dir(check: &str, read: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let (value, file) = check.strip_prefix('[')?.split_once(']')?;
    let dir = read(value)?;
    let dir = PathBuf::from(dir.trim().replace('/', "\\").trim_end_matches('\\'));
    let steam = dir.components().any(|c| c.as_os_str().eq_ignore_ascii_case("steamapps"));
    if dir.as_os_str().is_empty() || steam || dir.join(".egstore").is_dir() {
        return None;
    }
    let file = file.trim_start_matches(['\\', '/']);
    let there = if file.is_empty() { dir.is_dir() } else { dir.join(file).is_file() };
    there.then_some(dir)
}

/// Reads `HKEY_…\key\value`, the 32-bit view first.
#[cfg(windows)]
fn registry(path: &str) -> Option<String> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let (hive, rest) = path.split_once('\\')?;
    let hive = match hive {
        "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        _ => return None,
    };
    let (key, value) = rest.rsplit_once('\\')?;
    let read = |view| {
        let k = winreg::RegKey::predef(hive).open_subkey_with_flags(key, KEY_READ | view).ok()?;
        k.get_value::<String, _>(value).ok().filter(|v| !v.trim().is_empty())
    };
    read(KEY_WOW64_32KEY).or_else(|| read(KEY_WOW64_64KEY))
}

#[cfg(not(windows))]
fn registry(_: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_when_the_sign_in_is_done() {
        let r = |u: &str| redirect_result(u);
        for u in ["https://www.ea.com/login_check?code=abc&state=x", "https://www.ea.com/", "https://www.ea.com", "https://www.ea.com/en-gb", "https://www.ea.com/ar/?x=1"] {
            assert_eq!(r(u), Some(Ok(())), "{u}");
        }
        assert_eq!(r("https://www.ea.com/login_check?error=access_denied"), Some(Err("access_denied".into())));
        for u in ["https://www.ea.com/login", "https://www.ea.com/legal", "https://www.ea.com.evil.test/", "https://accounts.ea.com/connect/auth?redirect_uri=https://www.ea.com/login_check?code=1", "https://www.ea.com/login_check"] {
            assert_eq!(r(u), None, "{u}");
        }
    }

    #[test]
    fn keeps_only_the_sign_in_cookies() {
        assert!(keeps_cookie("a", "accounts.ea.com") && keeps_cookie("a", ".accounts.ea.com"));
        assert!(keeps_cookie("a", ".ea.com") && !keeps_cookie("a", "evil-ea.com") && !keeps_cookie("a", "www.ea.com"));
        assert!(["_abck", "BM_sz", "ak_bmsc", "__cf_bm", "cf_clearance"].iter().all(|n| !keeps_cookie(n, "accounts.ea.com")));
        let all = [("bm_sz", "0", ".ea.com"), ("a", "1", "accounts.ea.com"), ("a", "3", ".ea.com"), ("wide", "2", "ea.com")];
        assert_eq!(pick_cookies(all.into_iter()).as_deref(), Some(r#"{"a":"1","wide":"2"}"#));
        assert_eq!(pick_cookies(all.into_iter().take(1)), None);
        let mut c = Cookies::from([("a".into(), "1".into()), ("b".into(), "2".into()), ("bad".into(), "x; y".into())]);
        update(&mut c, "a=9; Path=/; Secure");
        update(&mut c, "b=gone; Max-Age=0");
        update(&mut c, "bm_sv=1; Domain=.ea.com");
        update(&mut c, "other=1; Domain=www.ea.com");
        update(&mut c, "new=a=b,c==; domain=.ea.com; HttpOnly");
        assert_eq!(header(&c), "a=9; new=a=b,c==");
    }

    #[test]
    fn only_eas_own_answer_means_expired() {
        assert_eq!(parse_token(200, &json!({"access_token": "t", "expires_in": "3599"})).unwrap().as_deref(), Some("t"));
        assert_eq!(parse_token(200, &json!({"error": "login_required", "error_code": "login_required"})).unwrap(), None);
        for (status, v) in [(200, json!({"error": "server_error"})), (403, Value::Null), (429, Value::Null), (503, Value::Null)] {
            assert!(parse_token(status, &v).is_err(), "{status}");
        }
    }

    #[test]
    fn a_partial_answer_fails() {
        assert!(parse_answer(200, json!({"data": {"me": {}}})).is_ok() && parse_answer(200, json!({"data": {}, "errors": []})).is_ok());
        assert!(parse_answer(200, json!({"data": {"me": {}}, "errors": [{"message": "x"}]})).is_err());
        assert!(parse_answer(401, json!({"data": null})).is_err() && parse_answer(200, Value::Null).is_err());
    }

    fn page() -> Value {
        let item = |id: Value, name: &str, extra: Value| {
            let mut p = json!({"name": name, "gameSlug": name.to_lowercase(), "isUngatedTrial": false, "trialDetails": null,
                "baseItem": {"gameType": "BASE_GAME"}, "gameProductUser": {"ownershipMethods": ["PURCHASE"]}});
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            json!({"originOfferId": id, "product": p})
        };
        json!({"me": {"ownedGameProducts": {"next": "100", "items": [
            item(json!("OFB-EAST:1"), "One™", json!({})),
            item(json!("OFB-EAST:1"), "One again", json!({})),
            item(json!("2"), "Trial", json!({"trialDetails": {"trialType": "PLAY_FIRST_TRIAL"}})),
            item(json!("3"), "Pack", json!({"baseItem": {"gameType": "EXPANSION"}})),
            item(json!("4"), "Play", json!({"gameProductUser": {"ownershipMethods": ["VAULT"]}})),
            item(json!("5"), "Both", json!({"gameProductUser": {"ownershipMethods": ["VAULT", "PURCHASE"]}})),
            item(json!("6"), "Unknown", json!({"gameProductUser": null})),
            item(Value::Null, "No id", json!({})),
            json!({"originOfferId": "7", "product": null}),
        ]}}})
    }

    #[test]
    fn reads_the_lists() {
        let (mut games, mut left_out) = (Vec::new(), BTreeMap::new());
        parse_owned(&page(), &mut games, &mut left_out).unwrap();
        let got: Vec<_> = games.iter().map(|g| (g.id.as_str(), g.name.as_str(), g.subscription)).collect();
        assert_eq!(got, [("OFB-EAST:1", "One", false), ("4", "Play", true), ("5", "Both", false), ("6", "Unknown", false)]);
        assert_eq!(left_out, BTreeMap::from([("repeated", 1), ("trial", 1), ("not a game", 1), ("no id or name", 2)]));
        assert!(parse_owned(&json!({"me": null}), &mut games, &mut left_out).is_err());

        let offers = json!({"legacyOffers": [{"offerId": "4", "contentId": "c 4", "installCheckOverride": null}, null, {"offerId": "9", "contentId": "9"}]});
        add_offers(&mut games, &offers);
        assert_eq!((link(&games[1].content), link(&games[0].content)), ("origin2://game/launch/?offerIds=c%204".into(), LIBRARY.into()));

        let t = |s: Value| json!({"me": {"recentGames": {"items": [{"gameSlug": "a", "totalPlayTimeSeconds": s}]}}});
        assert_eq!((parse_playtime(&t(json!(7200)), "a"), parse_playtime(&t(json!(7200)), "b")), (Some(120), None));
        assert_eq!((parse_playtime(&t(Value::Null), "a"), parse_playtime(&json!({"me": null}), "a")), (None, None));
    }

    #[test]
    fn finds_addons() {
        let game = |id: &str, slug: &str| Owned { id: id.into(), name: "One".into(), slug: slug.into(), ..Default::default() };
        let games = [game("g1", "one"), game("g1-deluxe", "one"), game("g2", "")];
        let item = |id: &str, kind: &str, base: Value, how: &str| {
            json!({"originOfferId": id, "product": {"name": format!("{id}™"), "gameProductUser": {"ownershipMethods": [how]},
                "baseItem": {"title": "One: Pack®", "gameType": kind, "baseGameSlug": base, "keyArt": null, "packArt": {"largestImage": {"path": "https://app-images.ea.com/a.jpg"}}}}})
        };
        let v = json!({"me": {"ownedGameProducts": {"next": null, "items": [
            item("a", "EXPANSION_PACK", json!("one"), "PURCHASE"),
            item("a", "EXPANSION_PACK", json!("one"), "PURCHASE"),
            item("One", "BUNDLE_PACK", json!("one"), "PURCHASE"),
            item("b", "CURRENCY", json!("one"), "PURCHASE"),
            item("c", "MICRO_CONTENT", json!("one"), "VAULT"),
            item("d", "MICRO_CONTENT", json!("other"), "PURCHASE"),
            item("e", "MICRO_CONTENT", json!(""), "PURCHASE"),
            json!({"originOfferId": "f", "product": null}),
        ]}}});
        let (mut out, mut left_out) = (ByGame::new(), BTreeMap::new());
        parse_addons(&v, &games, &mut out, &mut left_out).unwrap();
        let d = |id: &str, name: &str| Dlc { id: id.into(), name: name.into(), image: Some("https://app-images.ea.com/a.jpg?w=460".into()), url: None };
        let both = vec![d("a", "a"), d("One", "One: Pack")];
        assert_eq!(out, ByGame::from([("g1".into(), both.clone()), ("g1-deluxe".into(), both)]));
        assert_eq!(left_out, BTreeMap::from([("currency", 1), ("subscription", 1), ("no owned game", 2), ("no id or name", 1)]));
        assert!(parse_addons(&json!({"me": null}), &games, &mut out, &mut left_out).is_err());
    }

    #[test]
    fn reads_achievements() {
        let a = |id: Value, n: i64, date: Value| json!({"id": id, "name": "N", "description": null, "awardCount": n, "date": date});
        let v = json!({"achievements": [
            {"id": "base", "achievements": [a(json!("1"), 1, json!("2020-01-02T03:04:05.000Z")), a(json!("2"), 0, json!("2020-01-02T03:04:05Z"))]},
            {"id": "dlc", "achievements": [a(json!(1), 2, Value::Null), a(json!(1), 2, Value::Null)]},
            {"id": "null", "achievements": [{"id": "1", "name": null, "awardCount": null}]},
            {"id": "empty", "achievements": null},
        ]});
        let list = parse_achievements(&v).unwrap();
        let got: Vec<_> = list.iter().map(|a| (a.key.as_str(), a.unlocked)).collect();
        assert_eq!(got, [("base:1", 1577934245), ("base:2", 0), ("dlc:1", 1), ("null:1", 0)]);
        assert_eq!(stamp(&list), "2/4,1577934245");
        assert_eq!(parse_achievements(&json!({"achievements": null})).unwrap(), []);
        assert_eq!(parse_achievements(&json!({"achievements": []})).unwrap(), []);
        // An odd answer only skips its game.
        assert_eq!(trouble(&parse_achievements(&json!({})).unwrap_err()), Trouble::Game);
        assert!(parse_achievements(&json!({"achievements": [{"id": "x", "achievements": [a(json!(""), 1, Value::Null)]}]})).is_err());
        assert_eq!(trouble(&parse_answer(401, Value::Null).unwrap_err()), Trouble::Store);
        assert_eq!(trouble(&parse_answer(200, json!({"data": {}, "errors": [1]})).unwrap_err()), Trouble::Game);
    }

    #[test]
    fn finds_installed_games() {
        let root = std::env::temp_dir().join(format!("gamut-ea-{}", std::process::id()));
        for d in [r"EA\Game\bin", r"steamapps\common\Game\bin", r"Epic\Game\bin", r"Epic\Game\.egstore"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for d in [r"EA\Game", r"steamapps\common\Game", r"Epic\Game"] {
            std::fs::write(root.join(d).join(r"bin\game.exe"), "").unwrap();
        }
        let find = |dir: &str, check: &str| {
            let dir = format!("{}\\", root.join(dir).display());
            install_dir(check, &|v| (v == r"HKEY_LOCAL_MACHINE\SOFTWARE\EA Games\Game\Install Dir").then(|| dir.clone()))
        };
        let value = r"[HKEY_LOCAL_MACHINE\SOFTWARE\EA Games\Game\Install Dir]";
        for file in [r"bin\game.exe", r"\bin\game.exe", ""] {
            assert_eq!(find(r"EA\Game", &format!("{value}{file}")), Some(root.join(r"EA\Game")), "{file}");
        }
        assert_eq!(find(r"EA\Game", &format!("{value}other.exe")), None);
        assert_eq!(find(r"EA\Game", r"[HKEY_LOCAL_MACHINE\Other\Install Dir]bin\game.exe"), None);
        assert_eq!((find(r"EA\Game", ""), find(r"EA\Game", r"C:\x.exe")), (None, None));
        for other in [r"steamapps\common\Game", r"Epic\Game"] {
            assert_eq!(find(other, &format!(r"{value}bin\game.exe")), None, "{other}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// EA checks a query before the sign-in: 400 = it doesn't know the query, 401 = it only wants a sign-in.
    #[test]
    #[ignore = "network"]
    fn ea_knows_the_queries() {
        let list = |types: [&str; 2]| (OWNED, json!({"type": types, "limit": 100, "next": null}));
        let one = (ACHIEVEMENTS, json!({"id": "Origin.OFR.50.0000557", "psd": "1"}));
        let vars = [(PLAYER, json!({})), list(GAMES), list(EXTRAS), (PLAYTIME, json!({"slugs": ["dead-space"]})), one];
        for (q, v) in vars {
            assert_eq!(post(None, q, v).unwrap().0, 401, "{q}");
        }
        let (status, v) = post(None, OFFERS, json!({"ids": ["OFB-EAST:109547519"]})).unwrap();
        let mut games = [Owned { id: "OFB-EAST:109547519".into(), ..Default::default() }];
        add_offers(&mut games, &v["data"]);
        assert!(status == 200 && !games[0].content.is_empty() && games[0].check.starts_with('['), "{games:?}");
        // No cookies: EA's own "sign in" answer.
        assert_eq!(token(&mut Cookies::new()).unwrap(), None);
    }
}
