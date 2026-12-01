//! Xbox account: PC and console games it has played (Xbox has no list of owned ones) and their playtime, like Playnite's plugin.
//! The sign-in window (app/src/signin.rs) gets the code; `<data>\xbox.json` keeps the refresh token, DPAPI-encrypted.
use super::achievements::{unlocked_at, HttpError};
use super::{Account, Store};
use crate::dlc::{ByGame, Dlc};
use crate::achievements::{Achievement, Fetched};
use crate::http::{agent, encode, throttle};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Playnite's app registration.
const CLIENT_ID: &str = "38cd2fa8-66fd-4760-afb2-405eb65d5b0c";
const SCOPE: &str = "Xboxlive.signin Xboxlive.offline_access";
const REDIRECT: &str = "https://login.live.com/oauth20_desktop.srf";

/// Refresh tokens rotate: one refresh (or sign-in) at a time.
static LOCK: Mutex<()> = Mutex::new(());

/// Starts console-only games' ids, followed by Xbox's title id: they have no PC package.
pub const CONSOLE: &str = "CONSOLE_";

/// Xbox's device names, oldest first (newer consoles also run the older ones' games), and Playnite's platform names.
const CONSOLES: [(&str, &str); 3] =
    [("Xbox360", "Microsoft Xbox 360"), ("XboxOne", "Microsoft Xbox One"), ("XboxSeries", "Microsoft Xbox Series")];

/// A game of the account, as cached in `<data>\xbox-games.json`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Title {
    /// Package family name, or `CONSOLE` + title id.
    pub id: String,
    pub name: String,
    pub minutes: Option<i64>,
    /// Console-only games: their console.
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub last_played: Option<i64>,
}

pub fn login_url() -> String {
    format!(
        "https://login.live.com/oauth20_authorize.srf?client_id={CLIENT_ID}&response_type=code&approval_prompt=auto&scope={}&redirect_uri={}",
        encode(SCOPE),
        encode(REDIRECT)
    )
}

/// The sign-in's result when `url` is its final page: the code, or Microsoft's error ("access_denied" = cancelled).
pub fn redirect_result(url: &str) -> Option<Result<String, String>> {
    let query = url.strip_prefix(REDIRECT)?.strip_prefix('?')?;
    let query = query.split('#').next().unwrap_or(query);
    let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(decode).filter(|v| !v.is_empty());
    if let Some(e) = get("error") {
        return Some(Err(e));
    }
    get("code").map(Ok)
}

fn decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(if b[i] == b'+' { b' ' } else { b[i] });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn token_file(data: &Path) -> PathBuf {
    data.join("xbox.json")
}

fn cache_file(data: &Path) -> PathBuf {
    data.join("xbox-games.json")
}

fn load(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn write(path: &Path, v: &Value) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, v.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn account(data: &Path) -> Option<Account> {
    let v = load(&token_file(data))?;
    Some(Account { name: v["name"].as_str().unwrap_or("Xbox account").into(), expired: v["refresh"].is_null(), problem: None })
}

/// Forgets the sign-in and the account's games.
pub fn logout(data: &Path) {
    let _ = std::fs::remove_file(token_file(data));
    let _ = std::fs::remove_file(cache_file(data));
    crate::dlc::forget(data, Store::Xbox);
}

/// Finishes the sign-in with the window's code; returns the gamertag.
pub fn login(data: &Path, code: &str) -> Result<String> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = token(&[("grant_type", "authorization_code"), ("code", code)])?;
    let Some(t) = t else { bail!("Microsoft didn't accept the sign-in, try again") };
    let x = xsts(&t.0)?;
    // Another account's games must not stay.
    let _ = std::fs::remove_file(cache_file(data));
    crate::dlc::forget(data, Store::Xbox);
    save(data, &x.name, &t.1)?;
    Ok(x.name)
}

fn save(data: &Path, name: &str, refresh: &str) -> Result<()> {
    let sealed = crate::secret::seal(refresh).context("encrypting the Xbox sign-in")?;
    write(&token_file(data), &json!({ "name": name, "refresh": sealed }))
}

/// (access, refresh) tokens; None when Microsoft says the code or refresh token is no longer valid.
fn token(form: &[(&str, &str)]) -> Result<Option<(String, String)>> {
    let url = "https://login.live.com/oauth20_token.srf";
    let form = form.iter().copied().chain([("client_id", CLIENT_ID), ("scope", SCOPE), ("redirect_uri", REDIRECT)]);
    throttle(url);
    let mut r = agent().post(url).config().http_status_as_error(false).build().send_form(form).context("couldn't reach Microsoft")?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().with_context(|| format!("Microsoft's sign-in answered HTTP {status}"))?;
    match (v["access_token"].as_str(), v["refresh_token"].as_str()) {
        (Some(a), Some(r)) => Ok(Some((a.into(), r.into()))),
        _ if matches!(v["error"].as_str(), Some("invalid_grant" | "interaction_required" | "login_required" | "consent_required")) => Ok(None),
        _ => bail!("Microsoft's sign-in failed: {} (HTTP {status})", v["error"].as_str().unwrap_or("no token")),
    }
}

/// An Xbox session: Authorization header, account id and gamertag.
struct Xsts {
    auth: String,
    xuid: String,
    name: String,
    /// The Xbox user token, for a session with another service.
    user: String,
}

fn post(url: &str, contract: &str, auth: Option<&str>, body: &Value) -> Result<(u16, Value)> {
    throttle(url);
    let mut req = agent().post(url).config().http_status_as_error(false).build();
    req = req.header("x-xbl-contract-version", contract).header("Accept-Language", "en-US");
    if let Some(a) = auth {
        req = req.header("Authorization", a);
    }
    let mut r = req.send_json(body).context("couldn't reach Xbox")?;
    let status = r.status().as_u16();
    // Errors can come without a body.
    let text = r.body_mut().read_to_string().unwrap_or_default();
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

/// Microsoft access token → Xbox user token → Xbox session.
fn xsts(access: &str) -> Result<Xsts> {
    let body = json!({
        "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT",
        "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={access}") },
    });
    let (status, user) = post("https://user.auth.xboxlive.com/user/authenticate", "1", None, &body)?;
    let Some(user) = user["Token"].as_str() else { bail!("Xbox refused the sign-in (HTTP {status})") };
    let (status, v) = authorize(user, "http://xboxlive.com")?;
    Ok(Xsts { user: user.into(), ..parse_xsts(status, &v)? })
}

fn authorize(user: &str, service: &str) -> Result<(u16, Value)> {
    let body = json!({
        "RelyingParty": service, "TokenType": "JWT",
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [user] },
    });
    post("https://xsts.auth.xboxlive.com/xsts/authorize", "1", None, &body)
}

fn parse_xsts(status: u16, v: &Value) -> Result<Xsts> {
    let x = &v["DisplayClaims"]["xui"][0];
    if let (Some(t), Some(uhs), Some(xuid)) = (v["Token"].as_str(), x["uhs"].as_str(), x["xid"].as_str()) {
        let name = x["gtg"].as_str().unwrap_or("Xbox account").into();
        return Ok(Xsts { auth: format!("XBL3.0 x={uhs};{t}"), xuid: xuid.into(), name, user: String::new() });
    }
    match v["XErr"].as_u64() {
        Some(2148916233) => bail!("this Microsoft account has no Xbox profile; create one on xbox.com first"),
        Some(2148916235) => bail!("Xbox isn't available in this account's country"),
        Some(2148916236..=2148916238) => bail!("this account needs an adult's approval on xbox.com first"),
        Some(e) => bail!("Xbox refused the sign-in (error {e})"),
        None => bail!("Xbox refused the sign-in (HTTP {status})"),
    }
}

fn session(data: &Path) -> Result<Xsts> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let file = token_file(data);
    let v = load(&file).context("not signed in to Xbox")?;
    let name = v["name"].as_str().unwrap_or("Xbox account");
    let Some(sealed) = v["refresh"].as_str() else { bail!("the Xbox sign-in expired") };
    // Sealed for another Windows user or PC: as good as expired.
    let t = match crate::secret::open(sealed) {
        Some(refresh) => token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh)])?,
        None => None,
    };
    if !file.exists() {
        bail!("signed out of Xbox");
    }
    let Some((access, refresh)) = t else {
        write(&file, &json!({ "name": name }))?;
        bail!("the Xbox sign-in expired; sign in again in Settings → Stores");
    };
    save(data, name, &refresh)?;
    xsts(&access)
}

/// The account's games. Offline or with an expired sign-in: the last known ones, so installed games still sync.
pub fn titles(data: &Path) -> Result<Vec<Title>> {
    if account(data).is_none() {
        return Ok(Vec::new());
    }
    match fetch(data) {
        Ok((v, addons)) => {
            // Signed out meanwhile: keep nothing.
            if account(data).is_none() {
                return Ok(Vec::new());
            }
            write(&cache_file(data), &serde_json::to_value(&v)?)?;
            // Games sync without it.
            if let Err(e) = addons.and_then(|a| crate::dlc::save(data, Store::Xbox, &a)) {
                log::warn!("Xbox add-ons not read: {e:#}");
            }
            Ok(v)
        }
        Err(e) if cache_file(data).exists() => {
            log::warn!("Xbox account not read, using its last known games: {e:#}");
            Ok(cached(data))
        }
        Err(e) => Err(e),
    }
}

/// The games from the last successful read.
pub fn cached(data: &Path) -> Vec<Title> {
    load(&cache_file(data)).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// The account's title history.
fn history(x: &Xsts, decoration: &str) -> Result<Vec<Value>> {
    let url = format!("https://titlehub.xboxlive.com/users/xuid({})/titles/titlehistory/decoration/{decoration}", x.xuid);
    throttle(&url);
    let mut v: Value = agent()
        .get(&url)
        .header("x-xbl-contract-version", "2")
        .header("Authorization", &x.auth)
        .header("Accept-Language", "en-US")
        .call()
        .context("reading the Xbox games")?
        .body_mut()
        .read_json()?;
    match v["titles"].take() {
        Value::Array(list) => Ok(list),
        _ => bail!("Xbox sent no game list"),
    }
}

/// Games, and owned add-ons.
fn fetch(data: &Path) -> Result<(Vec<Title>, Result<ByGame>)> {
    let x = session(data)?;
    let list = history(&x, "detail")?;
    let total = list.len();
    let mut games = games(&list);
    let console = games.iter().filter(|(_, g)| g.platform.is_some()).count();
    let dated = games.iter().filter(|(_, g)| g.last_played.is_some()).count();
    log::info!("Xbox account: {total} titles, {} PC games, {console} console games, {dated} with a last played date", games.len() - console);
    let ids: Vec<&str> = games.iter().map(|(t, _)| t.as_str()).collect();
    let m = minutes(&x, &ids);
    games.iter_mut().for_each(|(t, g)| g.minutes = m.get(t).copied());
    Ok((games.into_iter().map(|(_, g)| g).collect(), addons(data, &x)))
}

/// Owned add-ons by their game's id, in lowercase (github.com/threesecond/my-xbox-library).
fn addons(data: &Path, x: &Xsts) -> Result<ByGame> {
    let (status, v) = authorize(&x.user, "http://mp.microsoft.com/")?;
    let (Some(token), Some(uhs)) = (v["Token"].as_str(), v["DisplayClaims"]["xui"][0]["uhs"].as_str()) else {
        bail!("no session with the Microsoft Store (HTTP {status})");
    };
    let auth = format!("XBL3.0 x={uhs};{token}");
    let mut body = json!({
        "maxPageSize": 100, "excludeDuplicates": true, "market": "US", "validityType": "All",
        "beneficiaries": [{ "identityType": "xuid", "identityValue": x.xuid, "localTicketReference": "gamut" }],
    });
    let mut items = Vec::new();
    loop {
        let (status, mut v) = post("https://collections.mp.microsoft.com/v7.0/collections/query", "2", Some(&auth), &body)?;
        let Value::Array(page) = v["items"].take() else { bail!("the Microsoft Store refused (HTTP {status})") };
        let next = v["continuationToken"].as_str().filter(|t| !t.is_empty());
        if next.is_some() && (page.is_empty() || next == body["continuationToken"].as_str()) {
            bail!("the Microsoft Store's list doesn't end");
        }
        items.extend(page);
        match next {
            Some(t) => body["continuationToken"] = t.into(),
            None => break,
        }
    }
    let (owned, kinds) = durables(&items, crate::now());
    // Add-ons name their game's product, which has its ids.
    let path = data.join("xbox-catalog.json");
    let mut catalog: HashMap<String, Product> = load(&path).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let before = catalog.len();
    let r = products(&mut catalog, &owned).and_then(|_| {
        let games: Vec<(String, String)> = owned
            .iter()
            .filter_map(|(id, market)| Some((&catalog.get(id)?.games, market)))
            .flat_map(|(games, market)| games.iter().map(|g| (g.clone(), market.clone())))
            .collect();
        products(&mut catalog, &games)
    });
    if catalog.len() > before {
        write(&path, &serde_json::to_value(&catalog)?)?;
    }
    r?;
    let out = addons_of(&owned, &catalog);
    let matched = out.values().flatten().map(|d| &d.id).collect::<BTreeSet<_>>().len();
    log::info!("Xbox account: {} store items by kind {kinds:?}; {} add-ons, {matched} with a known game", items.len(), owned.len());
    Ok(out)
}

/// (product id, country it was bought in) of owned add-ons, and how many items of each kind there are.
fn durables(items: &[Value], now: i64) -> (Vec<(String, String)>, BTreeMap<String, usize>) {
    let (mut out, mut kinds): (Vec<(String, String)>, BTreeMap<String, usize>) = Default::default();
    for i in items {
        let kind = i["productKind"].as_str().unwrap_or("none");
        *kinds.entry(kind.to_string()).or_insert(0) += 1;
        let active = i["status"].as_str().is_none_or(|s| s.eq_ignore_ascii_case("active"));
        let trial = i["isTrial"] == true || i["skuType"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("trial"));
        let ended = i["endDate"].as_str().and_then(crate::retro::unix).is_some_and(|t| t > 1 && t <= now);
        let Some(id) = i["productId"].as_str().filter(|_| kind.eq_ignore_ascii_case("durable") && active && !trial && !ended) else { continue };
        let market = i["purchasedCountry"].as_str().filter(|m| m.len() == 2 && m.chars().all(|c| c.is_ascii_alphabetic())).unwrap_or("US");
        if is_product_id(id) && out.iter().all(|(o, _)| !o.eq_ignore_ascii_case(id)) {
            out.push((id.to_uppercase(), market.to_uppercase()));
        }
    }
    (out, kinds)
}

fn is_product_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// What's needed of a product, kept in `<data>\xbox-catalog.json`.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Product {
    name: String,
    image: Option<String>,
    /// Add-ons: the products of their games.
    games: Vec<String>,
    /// Games: their ids in Gamut, in lowercase.
    ids: Vec<String>,
}

/// Looks up the products the catalog doesn't have yet, in their country, then in the US. Not every one can be found.
fn products(catalog: &mut HashMap<String, Product>, want: &[(String, String)]) -> Result<()> {
    lookup(catalog, want)?;
    lookup(catalog, &want.iter().filter(|w| w.1 != "US").map(|w| (w.0.clone(), "US".into())).collect::<Vec<_>>())
}

fn lookup(catalog: &mut HashMap<String, Product>, want: &[(String, String)]) -> Result<()> {
    let mut by_market: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (id, market) in want.iter().filter(|(id, _)| !catalog.contains_key(id)) {
        by_market.entry(market).or_default().insert(id);
    }
    for (market, ids) in by_market {
        for ids in ids.into_iter().collect::<Vec<_>>().chunks(20) {
            let url = format!("https://displaycatalog.mp.microsoft.com/v7.0/products?bigIds={}&market={market}&languages=en-US", ids.join(","));
            throttle(&url);
            let mut r = match agent().get(&url).call() {
                // Refused: the others may still work. Anything else (offline, busy) fails the whole read.
                Err(ureq::Error::StatusCode(s @ (400 | 403 | 404))) => {
                    log::warn!("Microsoft Store catalog, {market}: HTTP {s}");
                    continue;
                }
                r => r.context("reading the Microsoft Store's catalog")?,
            };
            // 20 products can be a lot of text.
            let v: Value = r.body_mut().with_config().limit(50 << 20).read_json()?;
            let list = v["Products"].as_array().context("the Microsoft Store's catalog sent no products")?;
            catalog.extend(list.iter().filter_map(|p| Some((p["ProductId"].as_str()?.to_uppercase(), product(p)?))));
        }
    }
    Ok(())
}

fn product(p: &Value) -> Option<Product> {
    let text = &p["LocalizedProperties"][0];
    let images = text["Images"].as_array();
    // Wide ones first.
    let image = ["TitledHeroArt", "SuperHeroArt", "BoxArt", "Poster"].iter().find_map(|k| images?.iter().find(|i| i["ImagePurpose"] == *k)?["Uri"].as_str());
    let image = image.map(|u| if u.starts_with("//") { format!("https:{u}") } else { u.into() });
    let related = p["MarketProperties"].as_array().into_iter().flatten().flat_map(|m| m["RelatedProducts"].as_array().into_iter().flatten());
    let games: BTreeSet<String> = related
        .filter(|r| r["RelationshipType"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("addOnParent")))
        .filter_map(|r| Some(r["RelatedProductId"].as_str().filter(|i| is_product_id(i))?.to_uppercase()))
        .collect();
    let mut ids: BTreeSet<String> = p["Properties"]["PackageFamilyName"].as_str().map(str::to_lowercase).into_iter().collect();
    for a in p["AlternateIds"].as_array().into_iter().flatten() {
        match (a["IdType"].as_str(), a["Value"].as_str()) {
            (Some("XboxTitleId"), Some(t)) => ids.insert(format!("{CONSOLE}{t}").to_lowercase()),
            (Some("PackageFamilyName"), Some(f)) => ids.insert(f.to_lowercase()),
            _ => false,
        };
    }
    ids.remove("");
    Some(Product {
        name: text["ProductTitle"].as_str()?.replace(['™', '®'], "").trim().into(),
        image: image.filter(|u| u.starts_with("https://") && !u.contains('?')).map(|u| format!("{u}?w=460")),
        games: games.into_iter().collect(),
        ids: ids.into_iter().collect(),
    })
}

fn addons_of(owned: &[(String, String)], catalog: &HashMap<String, Product>) -> ByGame {
    let mut out = ByGame::new();
    for (id, _) in owned {
        let Some(p) = catalog.get(id) else { continue };
        let ids: BTreeSet<&String> = p.games.iter().filter_map(|g| catalog.get(g)).flat_map(|g| &g.ids).collect();
        for game in ids {
            out.entry(game.clone()).or_default().push(Dlc {
                id: id.clone(),
                name: p.name.clone(),
                image: p.image.clone(),
                url: Some(format!("https://www.xbox.com/en-US/games/store/x/{id}")),
            });
        }
    }
    out
}

/// (title id, game) of the history's games, PC ones first; apps are left out. Games on both count as PC games if they have a PC package.
fn games(list: &[Value]) -> Vec<(String, Title)> {
    let mut out: Vec<(String, Title)> = list
        .iter()
        .filter_map(|t| {
            let title = t["titleId"].as_str()?.to_string();
            let kind = t["type"].as_str().unwrap_or("");
            let on = |d: &str| t["devices"].as_array().is_some_and(|v| v.iter().any(|x| x == d));
            let pfn = t["pfn"].as_str().filter(|p| !p.is_empty() && kind == "Game" && on("PC"));
            let (id, platform) = match pfn {
                Some(p) => (p.to_string(), None),
                // Playnite takes any type here; only apps are sure not to be games.
                None if kind.to_lowercase().contains("app") => return None,
                None => {
                    let (_, p) = CONSOLES.iter().find(|(d, _)| on(d))?;
                    (format!("{CONSOLE}{title}"), Some(p.to_string()))
                }
            };
            let mut name = t["name"].as_str()?.replace(['™', '®'], "");
            for s in ["(PC)", "(Windows)", "for Windows 10", "- Windows 10"] {
                name = name.replace(s, "");
            }
            let name = name.trim().to_string();
            let last_played = super::played_at(&t["titleHistory"]["lastTimePlayed"]);
            (!name.is_empty()).then(|| (title, Title { id, name, minutes: None, platform, last_played }))
        })
        .collect();
    out.sort_by_key(|(_, g)| g.platform.is_some());
    out
}

/// Minutes played by title id (missing for some games and accounts). A failed request only loses its own games.
fn minutes(x: &Xsts, ids: &[&str]) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    for part in ids.chunks(100) {
        let stats: Vec<Value> = part.iter().map(|id| json!({ "name": "MinutesPlayed", "titleid": id })).collect();
        let body = json!({ "arrangebyfield": "xuid", "stats": stats, "xuids": [x.xuid] });
        match post("https://userstats.xboxlive.com/batch", "2", Some(&x.auth), &body) {
            Ok((200, v)) => out.extend(parse_minutes(&v)),
            Ok((status, _)) => log::warn!("Xbox playtime not read for {} games: HTTP {status}", part.len()),
            Err(e) => log::warn!("Xbox playtime not read for {} games: {e:#}", part.len()),
        }
    }
    out
}

fn parse_minutes(v: &Value) -> HashMap<String, i64> {
    let stats = v["statlistscollection"][0]["stats"].as_array();
    stats
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let n = s["value"].as_i64().or_else(|| s["value"].as_str()?.parse().ok())?;
            Some((s["titleid"].as_str()?.to_string(), n))
        })
        .collect()
}

/// A session for reading achievements; only titles the account has played have any.
pub struct Achievements {
    x: Xsts,
    /// Store id (lowercase) -> title.
    titles: HashMap<String, AchTitle>,
}

struct AchTitle {
    id: String,
    is_360: bool,
    stamp: String,
}

impl Achievements {
    pub fn open(data: &Path) -> Result<Self> {
        let x = session(data)?;
        let titles = ach_titles(&history(&x, "achievement,detail")?);
        Ok(Achievements { x, titles })
    }

    fn title(&self, id: &str) -> Option<&AchTitle> {
        self.titles.get(&id.to_lowercase())
    }

    pub fn stamp(&self, id: &str) -> Option<String> {
        Some(self.title(id)?.stamp.clone())
    }

    pub fn fetch(&self, id: &str) -> Result<Fetched> {
        let t = self.title(id).context("Xbox only has them for games this account has played")?;
        // Xbox keeps 360 and newer achievements apart, and the console doesn't always tell which a game has.
        let mut known = false;
        for old in [t.is_360, !t.is_360] {
            let items = if old { self.old(&t.id)? } else { self.new(&t.id)? };
            known |= items.is_some();
            if let Some(items) = items.filter(|v| !v.is_empty()) {
                return Ok(Fetched::List { items, full: true });
            }
        }
        if !known {
            bail!("Xbox doesn't know this title");
        }
        Ok(Fetched::None)
    }

    /// Xbox One, Series and PC.
    fn new(&self, title: &str) -> Result<Option<Vec<Achievement>>> {
        Ok(self.list("achievements", title, "2")?.map(|v| v.iter().filter_map(parse_new).collect()))
    }

    fn old(&self, title: &str) -> Result<Option<Vec<Achievement>>> {
        let Some(all) = self.list("titleachievements", title, "1")? else { return Ok(None) };
        if all.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let got = self.list("achievements", title, "1")?.context("Xbox didn't say which are unlocked")?;
        Ok(Some(parse_old(title, &all, &got)))
    }

    /// All pages of a list; None = HTTP 404 (not this kind of title).
    fn list(&self, kind: &str, title: &str, contract: &str) -> Result<Option<Vec<Value>>> {
        let base = format!("https://achievements.xboxlive.com/users/xuid({})/{kind}?titleId={title}&maxItems=1000", self.x.xuid);
        let (mut out, mut url) = (Vec::new(), base.clone());
        for _ in 0..20 {
            throttle(&url);
            let req = agent().get(&url).config().http_status_as_error(false).build();
            let req = req.header("x-xbl-contract-version", contract).header("Authorization", &self.x.auth).header("Accept-Language", "en-US");
            let mut r = req.call().context("couldn't reach Xbox")?;
            let v: Value = match r.status().as_u16() {
                200 => r.body_mut().read_json().context("reading Xbox's answer")?,
                404 => return Ok(None),
                429 => return Err(HttpError(429, "Xbox is getting too many requests, try again later (HTTP 429)".into()).into()),
                s => return Err(HttpError(s, format!("Xbox answered HTTP {s}")).into()),
            };
            out.extend(v["achievements"].as_array().context("Xbox sent no achievement list")?.iter().cloned());
            match v["pagingInfo"]["continuationToken"].as_str() {
                Some(t) if !t.is_empty() => url = format!("{base}&continuationToken={}", encode(t)),
                _ => return Ok(Some(out)),
            }
        }
        bail!("Xbox's achievement list doesn't end")
    }
}

fn ach_titles(list: &[Value]) -> HashMap<String, AchTitle> {
    let by_title: HashMap<&str, &Value> = list.iter().filter_map(|t| Some((t["titleId"].as_str()?, t))).collect();
    games(list)
        .into_iter()
        // Also keeps anything odd out of the request.
        .filter(|(id, _)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .map(|(id, g)| {
            let t = by_title[id.as_str()];
            let a = &t["achievement"];
            let stamp = format!("{}/{}/{}", a["currentAchievements"], a["currentGamerscore"], t["titleHistory"]["lastTimePlayed"]);
            let is_360 = g.platform.as_deref() == Some(CONSOLES[0].1);
            (g.id.to_lowercase(), AchTitle { id, is_360, stamp })
        })
        .collect()
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

fn parse_new(a: &Value) -> Option<Achievement> {
    let time = a["progression"]["timeUnlocked"].as_str();
    let done = a["progressState"] == "Achieved" || unlocked_at(time) > 1;
    let media = a["mediaAssets"].as_array();
    let icon = media.and_then(|m| m.iter().find(|x| x["type"] == "Icon").or(m.first())).and_then(|x| text(&x["url"]));
    // These can be full-size art; the image service scales them down.
    let icon = icon.map(|u| {
        let small = u.starts_with("https://images-eds") && u.contains(".xboxlive.com/") && !u.contains("w=");
        if small { format!("{u}{}w=128", if u.contains('?') { '&' } else { '?' }) } else { u }
    });
    Some(Achievement {
        key: text(&a["id"]).or_else(|| a["id"].as_i64().map(|n| n.to_string()))?,
        name: text(&a["name"])?,
        description: text(&a["description"]).or_else(|| text(&a["lockedDescription"])).unwrap_or_default(),
        icon: icon.unwrap_or_default(),
        hidden: a["isSecret"] == true,
        unlocked: if done { unlocked_at(time) } else { 0 },
        ..Default::default()
    })
}

/// Xbox 360: every achievement of the title, and the account's unlocked ones (which have the dates).
fn parse_old(title: &str, all: &[Value], got: &[Value]) -> Vec<Achievement> {
    let mut seen = std::collections::HashSet::new();
    let title = title.parse::<u32>().unwrap_or(0);
    got.iter()
        .chain(all)
        .filter_map(|a| {
            let id = a["id"].as_i64().filter(|id| seen.insert(*id))?;
            let done = a["unlocked"] == true || a["unlockedOnline"] == true;
            let image = a["imageId"].as_i64();
            Some((id, Achievement {
                key: id.to_string(),
                name: text(&a["name"])?,
                description: text(&a["description"]).or_else(|| text(&a["lockedDescription"])).unwrap_or_default(),
                icon: image.map_or(String::new(), |i| format!("https://image-ssl.xboxlive.com/global/t.{title:x}/ach/0/{i:x}")),
                hidden: a["isSecret"] == true,
                unlocked: if done { unlocked_at(a["timeUnlocked"].as_str()) } else { 0 },
                ..Default::default()
            }))
        })
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_final_page_only() {
        let at = |q: &str| redirect_result(&format!("{REDIRECT}{q}"));
        assert_eq!(at("?code=M.C5%21a%2Ab&lc=1033"), Some(Ok("M.C5!a*b".into())));
        assert_eq!(at("?lc=1033&code=abc#x"), Some(Ok("abc".into())));
        assert_eq!(at("?error=access_denied&code=x"), Some(Err("access_denied".into())));
        assert_eq!(at("?removed=true"), None);
        assert_eq!(at("x?code=abc"), None);
        assert_eq!(redirect_result("https://evil.example/oauth20_desktop.srf?code=abc"), None);
        assert_eq!(redirect_result(&login_url()), None);
        // Odd escapes don't panic.
        assert_eq!(decode("a%é%4"), "a%é%4");
    }

    #[test]
    fn parses_xbox_answers() {
        let ok = json!({"Token": "T", "DisplayClaims": {"xui": [{"uhs": "U", "xid": "1", "gtg": "Tag"}]}});
        let x = parse_xsts(200, &ok).unwrap();
        assert_eq!((x.auth.as_str(), x.xuid.as_str(), x.name.as_str()), ("XBL3.0 x=U;T", "1", "Tag"));
        let no_profile = parse_xsts(401, &json!({"XErr": 2148916233u64})).err().unwrap().to_string();
        assert!(no_profile.contains("no Xbox profile"));

        let list = [
            json!({"titleId": "1", "pfn": "A_x", "type": "Game", "name": "Forza™ (PC)", "devices": ["PC", "XboxOne"],
                "titleHistory": {"lastTimePlayed": "0001-01-01T00:00:00Z"}}),
            json!({"titleId": "2", "pfn": "B_x", "type": "Game", "name": "Halo® 3", "devices": ["XboxSeries", "XboxOne", "Xbox360"],
                "titleHistory": {"lastTimePlayed": "2020-01-02T03:04:05.0388342Z"}}),
            json!({"titleId": "3", "pfn": "C_x", "type": "App", "name": "Movies", "devices": ["PC"]}),
            json!({"titleId": "4", "pfn": null, "type": "Game", "name": "Win32", "devices": ["PC"]}),
            json!({"titleId": "6", "pfn": null, "type": "Game", "name": "Both", "devices": ["PC", "XboxOne"]}),
            json!({"titleId": "5", "pfn": "D_x", "type": "Application", "name": "TV", "devices": ["XboxOne"]}),
        ];
        assert_eq!(games(&list).iter().map(|(_, g)| g.last_played).collect::<Vec<_>>(), [None, Some(1577934245), None]);
        let got: Vec<_> = games(&list).into_iter().map(|(_, g)| (g.id, g.name, g.platform)).collect();
        let want = [
            ("A_x", "Forza", None),
            ("CONSOLE_2", "Halo 3", Some("Microsoft Xbox 360")),
            ("CONSOLE_6", "Both", Some("Microsoft Xbox One")),
        ];
        assert_eq!(got, want.map(|(i, n, p)| (i.to_string(), n.to_string(), p.map(String::from))));
        // Saved by an older version.
        let old = serde_json::from_value::<Title>(json!({"id": "A", "name": "B", "minutes": null})).unwrap();
        assert_eq!((old.platform, old.last_played), (None, None));
        let m = parse_minutes(&json!({"statlistscollection": [{"stats": [{"titleid": "1", "value": "90"}, {"titleid": "2"}]}]}));
        assert_eq!((m.len(), m.get("1")), (1, Some(&90)));
        assert!(parse_minutes(&json!({})).is_empty());
    }

    #[test]
    fn finds_addons() {
        let item = |id: &str, kind: &str| json!({"productId": id, "productKind": kind, "status": "Active", "purchasedCountry": "de"});
        let mut items = vec![item("9addon", "Durable"), item("9ADDON", "Durable"), item("9GAME", "Game"), item("9LOST", "Durable")];
        for (k, v) in [("status", json!("Expired")), ("isTrial", json!(true)), ("endDate", json!("2020-01-01T00:00:00Z"))] {
            let mut i = item("9GONE", "Durable");
            i[k] = v;
            items.push(i);
        }
        let (owned, kinds) = durables(&items, 1_700_000_000);
        assert_eq!(owned, [("9ADDON".to_string(), "DE".to_string()), ("9LOST".into(), "DE".into())]);
        assert_eq!((kinds["Durable"], kinds["Game"]), (6, 1));

        let addon = product(&json!({
            "LocalizedProperties": [{"ProductTitle": "Add-on™", "Images": [
                {"ImagePurpose": "BoxArt", "Uri": "//store-images/box"}, {"ImagePurpose": "SuperHeroArt", "Uri": "//store-images/wide"}]}],
            "MarketProperties": [{"RelatedProducts": [
                {"RelationshipType": "addOnParent", "RelatedProductId": "9game"}, {"RelationshipType": "Bundle", "RelatedProductId": "9BUNDLE"}]}],
            "Properties": {"PackageFamilyName": "Add.On_x"}}))
        .unwrap();
        assert_eq!((addon.games.as_slice(), addon.image.as_deref()), (&["9GAME".to_string()][..], Some("https://store-images/wide?w=460")));
        let game = product(&json!({
            "LocalizedProperties": [{"ProductTitle": "Game"}], "Properties": {"PackageFamilyName": "Some.Game_x"},
            "AlternateIds": [{"IdType": "XboxTitleId", "Value": "123"}]}))
        .unwrap();
        assert_eq!(game.ids, ["console_123", "some.game_x"]);
        let m = addons_of(&owned, &HashMap::from([("9ADDON".to_string(), addon), ("9GAME".to_string(), game)]));
        assert_eq!(m.len(), 2);
        assert_eq!((m["console_123"][0].name.as_str(), &m["console_123"]), ("Add-on", &m["some.game_x"]));
    }

    /// Microsoft's public catalog, without an account. Needs network.
    #[test]
    #[ignore]
    fn finds_an_addons_game() {
        let (mut catalog, owned) = (HashMap::new(), [("9PCR7TSM1S96".to_string(), "US".to_string())]);
        products(&mut catalog, &owned).unwrap();
        let games: Vec<_> = catalog["9PCR7TSM1S96"].games.iter().map(|g| (g.clone(), "US".to_string())).collect();
        products(&mut catalog, &games).unwrap();
        let m = addons_of(&owned, &catalog);
        println!("{m:#?}");
        assert!(m.contains_key("microsoft.624f8b84b80_8wekyb3d8bbwe") && m.contains_key("console_2030093255"));
    }

    #[test]
    fn parses_achievements() {
        let list = [
            json!({"titleId": "10", "pfn": "A_x", "type": "Game", "name": "Forza", "devices": ["PC"],
                "achievement": {"currentAchievements": 3, "currentGamerscore": 45}, "titleHistory": {"lastTimePlayed": "2024"}}),
            json!({"titleId": "20", "type": "Game", "name": "Halo", "devices": ["XboxOne", "Xbox360"]}),
            json!({"titleId": "3&x=", "type": "Game", "name": "Odd", "devices": ["XboxOne"]}),
        ];
        let t = ach_titles(&list);
        assert_eq!((t.len(), t["a_x"].id.as_str(), t["a_x"].is_360), (2, "10", false));
        assert_eq!(t["a_x"].stamp, "3/45/\"2024\"");
        assert!(t["console_20"].is_360);

        let a = parse_new(&json!({"id": "1", "name": "Win", "description": "D", "isSecret": true, "progressState": "Achieved",
            "progression": {"timeUnlocked": "2020-01-02T03:04:05.1Z"},
            "mediaAssets": [{"type": "Art", "url": "https://x/a"}, {"type": "Icon", "url": "https://images-eds-ssl.xboxlive.com/image?url=abc"}]}))
        .unwrap();
        assert_eq!((a.unlocked, a.hidden, a.points), (1577934245, true, 0));
        assert_eq!(a.icon, "https://images-eds-ssl.xboxlive.com/image?url=abc&w=128");
        let a = parse_new(&json!({"id": "2", "name": "N", "lockedDescription": "L", "progressState": "NotStarted",
            "progression": {"timeUnlocked": "0001-01-01T00:00:00Z"}}))
        .unwrap();
        assert_eq!((a.unlocked, a.description.as_str()), (0, "L"));

        let all = [json!({"id": 1, "name": "One", "imageId": 255}), json!({"id": 2, "name": "Two"}), json!({"id": 3, "name": "Three"})];
        let got = [
            json!({"id": 3, "name": "Three", "unlocked": true, "timeUnlocked": "1753-01-01T00:00:00Z"}),
            json!({"id": 1, "name": "One", "imageId": 255, "unlockedOnline": true, "timeUnlocked": "2020-01-02T03:04:05Z"}),
        ];
        let v = parse_old("4096", &all, &got);
        let keys: Vec<_> = v.iter().map(|a| (a.key.as_str(), a.unlocked)).collect();
        assert_eq!(keys, [("1", 1577934245), ("2", 0), ("3", 1)]);
        assert_eq!(v[0].icon, "https://image-ssl.xboxlive.com/global/t.1000/ach/0/ff");
    }

    #[test]
    fn sign_in_files() {
        let dir = std::env::temp_dir().join(format!("gamut-xbox-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(account(&dir).is_none() && titles(&dir).unwrap().is_empty());
        save(&dir, "Tag", "secret-token").unwrap();
        assert!(!std::fs::read_to_string(token_file(&dir)).unwrap().contains("secret-token"));
        assert_eq!(account(&dir), Some(Account { name: "Tag".into(), expired: false, problem: None }));
        // Expired: no request is made, and the last known games still count.
        write(&token_file(&dir), &json!({ "name": "Tag" })).unwrap();
        assert!(account(&dir).unwrap().expired && titles(&dir).is_err());
        let t = Title { id: "A_x".into(), name: "Forza".into(), minutes: Some(5), platform: None, last_played: Some(9) };
        write(&cache_file(&dir), &json!([t])).unwrap();
        assert_eq!(titles(&dir).unwrap(), [t]);
        logout(&dir);
        assert!(account(&dir).is_none() && cached(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
