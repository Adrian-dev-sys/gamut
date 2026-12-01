//! PlayStation account: games bought or played on its consoles, and their playtime, like Playnite's plugin.
//! The user signs in in their own browser and pastes the NPSSO token Sony shows there. It's only used to get
//! Gamut's own refresh token, kept DPAPI-encrypted in `<data>\playstation.json`, and never saved.
use super::{Account, Store, StoreGame};
use crate::dlc::{ByGame, Dlc};
use super::achievements::{trouble, unlocked_at, HttpError, Trouble};
use crate::achievements::{Achievement, Fetched};
use crate::http::{agent, encode, throttle};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Where the user signs in, then the page that shows the NPSSO token.
pub const SIGN_IN_URL: &str = "https://www.playstation.com/";
pub const NPSSO_URL: &str = "https://ca.account.sony.com/api/v1/ssocookie";

/// The PlayStation App's client (the one Playnite and psn-api use).
const CLIENT_ID: &str = "09515159-7237-4370-9b40-3806e67c0891";
const CLIENT_BASIC: &str = "MDk1MTUxNTktNzIzNy00MzcwLTliNDAtMzgwNmU2N2MwODkxOnVjUGprYTV0bnRCMktxc1A=";
const REDIRECT: &str = "com.scee.psxandroid.scecompcall://redirect";
const SCOPE: &str = "psn:mobile.v2.core psn:clientapp";
const AUTH_URL: &str = "https://ca.account.sony.com/api/authz/v3/oauth";
/// Sony's saved query for the purchased list; another hash when Sony changes the query.
const PURCHASED_HASH: &str = "827a423f6a8ddca4107ac01395af2ec0eafd8396fc7fa204aaf9b7ed2eefa168";

/// Refresh tokens can rotate: one refresh (or sign-in) at a time. Also guards the file.
static LOCK: Mutex<()> = Mutex::new(());

/// A listed game, and whether that list says it's only there through PlayStation Plus (None = it doesn't say).
type Listed = (StoreGame, Option<bool>);

fn token_file(data: &Path) -> PathBuf {
    data.join("playstation.json")
}

fn load(data: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(token_file(data)).ok()?).ok()
}

fn write(data: &Path, v: &Value) -> Result<()> {
    let tmp = token_file(data).with_extension("json.tmp");
    std::fs::write(&tmp, v.to_string())?;
    std::fs::rename(&tmp, token_file(data))?;
    Ok(())
}

/// Changes one field, unless the user signed out meanwhile. Call with `LOCK` held.
fn set(data: &Path, key: &str, value: Value) {
    let Some(mut v) = load(data) else { return };
    if v[key] != value {
        v[key] = value;
        if let Err(e) = write(data, &v) {
            log::warn!("saving the PlayStation sign-in state: {e:#}");
        }
    }
}

pub fn account(data: &Path) -> Option<Account> {
    let v = load(data)?;
    Some(Account {
        name: v["name"].as_str().unwrap_or("PlayStation account").into(),
        expired: v["expired"] == true,
        problem: v["problem"].as_str().map(Into::into),
    })
}

pub fn logout(data: &Path) {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(token_file(data));
    crate::dlc::forget(data, Store::PlayStation);
}

/// Signs in with what `NPSSO_URL` shows (the token alone, or the whole JSON); returns the account's name.
pub fn login(data: &Path, pasted: &str) -> Result<String> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let npsso = npsso(pasted).context("there's no npsso token in that; sign in on playstation.com in the same browser, then open the token page again")?;
    let code = code(&npsso)?;
    let t = token(&[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", REDIRECT)])?;
    let Some((access, Some(refresh))) = t else { bail!("Sony didn't accept the sign-in, try again") };
    let name = online_id(&access).unwrap_or_else(|| "PlayStation account".into());
    // Another account's add-ons must not stay.
    crate::dlc::forget(data, Store::PlayStation);
    write(data, &json!({ "name": name, "refresh": seal(&refresh)? }))?;
    Ok(name)
}

fn seal(refresh: &str) -> Result<String> {
    crate::secret::seal(refresh).context("encrypting the PlayStation sign-in")
}

/// It goes into a header, so only letters and digits.
fn npsso(pasted: &str) -> Option<String> {
    let p = pasted.trim();
    let raw = match serde_json::from_str::<Value>(p) {
        Ok(v) if v.is_object() => v["npsso"].as_str()?.trim().to_string(),
        _ => p.trim_matches('"').to_string(),
    };
    ((32..=256).contains(&raw.len()) && raw.chars().all(|c| c.is_ascii_alphanumeric())).then_some(raw)
}

/// NPSSO → one-time code, which Sony puts in a redirect to the PlayStation App.
fn code(npsso: &str) -> Result<String> {
    let url = format!(
        "{AUTH_URL}/authorize?access_type=offline&client_id={CLIENT_ID}&response_type=code&redirect_uri={}&scope={}",
        encode(REDIRECT),
        encode(SCOPE)
    );
    throttle(&url);
    let r = agent()
        .get(&url)
        .config()
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .header("Cookie", &format!("npsso={npsso}"))
        .call()
        // Its details could hold the address with the code.
        .map_err(|_| anyhow::anyhow!("couldn't reach Sony"))?;
    let to = r.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or("");
    code_from(to).map_err(|e| e.unwrap_or_else(|| status_error(r.status().as_u16())))
}

/// The code in the redirect. Err(None): not one of Sony's answers.
fn code_from(to: &str) -> Result<String, Option<anyhow::Error>> {
    let query = to.split_once('?').map_or("", |q| q.1);
    let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).filter(|v| !v.is_empty());
    if let Some(c) = get("code").filter(|_| to.starts_with(REDIRECT)) {
        return Ok(c.into());
    }
    match get("error") {
        Some("login_required") => Err(Some(anyhow::anyhow!(
            "Sony didn't accept the token; sign in on playstation.com again, then copy a new one"
        ))),
        Some(_) => Err(Some(anyhow::anyhow!("Sony refused the sign-in; open playstation.com and check if your account needs anything"))),
        None => Err(None),
    }
}

fn status_error(status: u16) -> anyhow::Error {
    let text = match status {
        429 => "Sony is getting too many requests, try again later (HTTP 429)".into(),
        s => format!("Sony answered HTTP {s}"),
    };
    HttpError(status, text).into()
}

/// (access, refresh) tokens; None when Sony says the code or refresh token is no longer valid.
fn token(form: &[(&str, &str)]) -> Result<Option<(String, Option<String>)>> {
    let url = format!("{AUTH_URL}/token");
    throttle(&url);
    let form = form.iter().copied().chain([("token_format", "jwt")]);
    let req = agent().post(&url).config().http_status_as_error(false).build();
    let mut r = req.header("Authorization", &format!("Basic {CLIENT_BASIC}")).send_form(form).context("couldn't reach Sony")?;
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    parse_token(status, &serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Only Sony's own refusal counts as expired: not rate limits, outages or a firewall's 403 page.
fn parse_token(status: u16, v: &Value) -> Result<Option<(String, Option<String>)>> {
    let get = |k: &str| v[k].as_str().filter(|t| !t.is_empty()).map(String::from);
    match (status, get("access_token")) {
        (200, Some(a)) => Ok(Some((a, get("refresh_token")))),
        (400..=403, _) if v["error"].is_string() => Ok(None),
        _ => Err(status_error(status)),
    }
}

/// A fresh access token; a new refresh token is saved.
fn session(data: &Path) -> Result<String> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let v = load(data).context("not signed in to PlayStation")?;
    // Sealed for another Windows user or PC: as good as expired.
    let t = match v["refresh"].as_str().and_then(crate::secret::open) {
        Some(refresh) => token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("scope", SCOPE)])?,
        None => None,
    };
    // The token stays: a later refresh that works clears the mark.
    let Some((access, refresh)) = t else {
        set(data, "expired", true.into());
        bail!("the PlayStation sign-in expired; sign in again in Settings → Stores");
    };
    if let Some(r) = refresh {
        set(data, "refresh", seal(&r)?.into());
    }
    if v["expired"] == true {
        set(data, "expired", false.into());
    }
    Ok(access)
}

fn get(url: &str, access: &str) -> Result<Value> {
    throttle(url);
    let req = agent().get(url).config().http_status_as_error(false).build();
    let req = req.header("Authorization", &format!("Bearer {access}")).header("Accept-Language", "en-US");
    // The purchased list wants it; the others ignore it.
    let mut r = req.header("x-apollo-operation-name", "pn_psn").header("Content-Type", "application/json").call().context("couldn't reach Sony")?;
    match r.status().as_u16() {
        200 => r.body_mut().read_json().context("reading Sony's answer"),
        s => Err(status_error(s)),
    }
}

/// A session for reading trophies.
pub struct Trophies {
    access: String,
    /// Sets `stamps` read, for the `fetch` that follows.
    known: Mutex<HashMap<String, Vec<Set>>>,
}

const TROPHY_URL: &str = "https://m.np.playstation.com/api/trophy/v1";

/// A trophy set of a title: its id, the service it's on, and what changes when trophies are earned.
#[derive(Debug, PartialEq)]
struct Set {
    id: String,
    service: String,
    stamp: String,
}

impl Trophies {
    pub fn open(data: &Path) -> Result<Self> {
        Ok(Trophies { access: session(data)?, known: Default::default() })
    }

    /// Stamps of the PS4 and PS5 titles that have trophies. Titles Sony refuses only lose themselves.
    pub fn stamps(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        let ids: Vec<&str> = ids.iter().map(String::as_str).filter(|i| i.starts_with("CUSA") || i.starts_with("PPSA")).collect();
        let mut known = HashMap::new();
        for part in ids.chunks(5) {
            match self.sets(part) {
                Ok(m) => known.extend(m),
                Err(e) if trouble(&e) != Trouble::Game => return Err(e),
                // One bad title can fail all five.
                Err(_) => {
                    for id in part {
                        match self.sets(&[id]) {
                            Ok(m) => known.extend(m),
                            Err(e) if trouble(&e) != Trouble::Game => return Err(e),
                            Err(e) => log::warn!("PlayStation trophy sets of {id} not read: {e:#}"),
                        }
                    }
                }
            }
        }
        let stamp = |sets: &[Set]| sets.iter().map(|s| s.stamp.as_str()).collect::<Vec<_>>().join(";");
        let out = known.iter().filter(|(_, s)| !s.is_empty()).map(|(id, s)| (id.clone(), stamp(s))).collect();
        self.known.lock().unwrap_or_else(|e| e.into_inner()).extend(known);
        Ok(out)
    }

    fn sets(&self, ids: &[&str]) -> Result<HashMap<String, Vec<Set>>> {
        let ids = ids.iter().map(|i| crate::http::encode(i)).collect::<Vec<_>>().join(",");
        parse_sets(&get(&format!("{TROPHY_URL}/users/me/titles/trophyTitles?npTitleIds={ids}"), &self.access)?)
    }

    pub fn fetch(&self, id: &str) -> Result<Fetched> {
        let known = self.known.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        let sets = match known {
            Some(s) => s,
            None => self.sets(&[id])?.remove(id).context("Sony doesn't list this title's trophies")?,
        };
        let mut items = Vec::new();
        for s in sets {
            let path = format!("npCommunicationIds/{}/trophyGroups/all/trophies?npServiceName={}", s.id, s.service);
            let all = get(&format!("{TROPHY_URL}/{path}"), &self.access)?;
            let mine = get(&format!("{TROPHY_URL}/users/me/{path}"), &self.access)?;
            items.extend(parse_trophies(&s.id, &all, &mine)?);
        }
        Ok(if items.is_empty() { Fetched::None } else { Fetched::List { items, full: true } })
    }
}

/// Trophy sets by title id.
fn parse_sets(v: &Value) -> Result<HashMap<String, Vec<Set>>> {
    let mut out = HashMap::new();
    for t in v["titles"].as_array().context("Sony sent no trophy sets")? {
        let (Some(title), Some(list)) = (t["npTitleId"].as_str(), t["trophyTitles"].as_array()) else { continue };
        let sets = list.iter().map(|s| {
            let id = s["npCommunicationId"].as_str().filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            let id = id.context("Sony sent a trophy set without an id")?.to_string();
            // PS5 sets are on "trophy2", older ones on "trophy"; a PS4 title can have either.
            let service = match s["npServiceName"].as_str() {
                Some(n @ ("trophy" | "trophy2")) => n,
                _ if title.starts_with("PPSA") => "trophy2",
                _ => "trophy",
            };
            let stamp = format!("{id} {} {}", s["lastUpdatedDateTime"].as_str().unwrap_or(""), s["earnedTrophies"]);
            Ok(Set { id, service: service.into(), stamp })
        });
        out.insert(title.to_string(), sets.collect::<Result<Vec<_>>>()?);
    }
    Ok(out)
}

/// A set's trophies with the account's progress; an incomplete answer is an error, never locked trophies.
fn parse_trophies(set: &str, all: &Value, mine: &Value) -> Result<Vec<Achievement>> {
    fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> {
        let l = v["trophies"].as_array().with_context(|| format!("Sony sent no {what}"))?;
        if v["totalItemCount"].as_u64().is_some_and(|n| n > l.len() as u64) {
            bail!("Sony sent only part of the {what}");
        }
        Ok(l)
    }
    let earned: HashMap<i64, &Value> = list(mine, "trophy progress")?.iter().filter_map(|t| Some((t["trophyId"].as_i64()?, t))).collect();
    list(all, "trophy list")?
        .iter()
        .map(|t| {
            let id = t["trophyId"].as_i64().context("Sony sent a trophy without an id")?;
            let p = earned.get(&id).context("Sony sent only part of the trophy progress")?;
            let text = |k: &str| t[k].as_str().unwrap_or("").to_string();
            let rate = &p["trophyEarnedRate"];
            Ok(Achievement {
                key: format!("{set}:{id}"),
                name: text("trophyName"),
                description: text("trophyDetail"),
                icon: text("trophyIconUrl"),
                hidden: t["trophyHidden"] == true || t["hidden"] == true,
                unlocked: if p["earned"] == true { unlocked_at(p["earnedDateTime"].as_str()) } else { 0 },
                percent: rate.as_f64().map(|r| r as f32).or_else(|| rate.as_str()?.parse().ok()),
                trophy: text("trophyType"),
                ..Default::default()
            })
        })
        .collect()
}

/// The account's public name. Only for show, so a failure doesn't matter.
fn online_id(access: &str) -> Option<String> {
    let v = get("https://us-prof.np.community.playstation.net/userProfile/v1/users/me/profile2?fields=onlineId", access)
        .inspect_err(|e| log::warn!("PlayStation name not read: {e:#}"))
        .ok()?;
    v["profile"]["onlineId"].as_str().filter(|n| !n.is_empty()).map(String::from)
}

/// The account's games. If one list can't be read, the other one's games still come, and `Account::problem` says so.
pub fn scan(data: &Path) -> Result<Vec<StoreGame>> {
    if account(data).is_none() {
        return Ok(Vec::new());
    }
    let access = session(data)?;
    // Games of a lapsed PlayStation Plus may only be in the inactive list: it marks them, nothing is imported from it.
    let (bought, played, inactive) = (purchased(&access, true), played(&access), purchased(&access, false));
    let failed = |what: &str, r: &Result<Vec<Listed>>| r.as_ref().err().map(|e| format!("couldn't read your {what}: {e:#}"));
    let problems = [failed("purchased games", &bought), failed("played games and playtime", &played), failed("inactive PlayStation Plus games", &inactive)];
    let problem = problems.iter().flatten().cloned().collect::<Vec<_>>().join("; ");
    if problems[..2].iter().all(Option::is_some) {
        bail!("{problem}");
    }
    if !problem.is_empty() {
        log::warn!("PlayStation: {problem}");
    }
    {
        let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set(data, "problem", if problem.is_empty() { Value::Null } else { problem.as_str().into() });
    }
    let addons = addons(&access);
    {
        let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Signed out meanwhile.
        if account(data).is_none() {
            return Ok(Vec::new());
        }
        // Not a `problem`: that would hold back new games.
        if let Err(e) = addons.and_then(|a| crate::dlc::save(data, Store::PlayStation, &a)) {
            log::warn!("PlayStation add-ons not read: {e:#}");
        }
    }
    let (bought, played, inactive) = (bought.unwrap_or_default(), played.unwrap_or_default(), inactive.unwrap_or_default());
    let count = |v: &[Listed]| format!("{} ({} PlayStation Plus)", v.len(), v.iter().filter(|g| g.1 == Some(true)).count());
    let games = merge(bought.clone(), played.clone(), &inactive);
    let plus = games.iter().filter(|g| g.subscription).count();
    let dated = games.iter().filter(|g| g.last_played.is_some()).count();
    log::info!(
        "PlayStation account: purchased {}, played {}, inactive {}; together {} games, {plus} only with PlayStation Plus, {dated} with a last played date",
        count(&bought),
        count(&played),
        count(&inactive),
        games.len()
    );
    Ok(games)
}

/// One game per title id, with the played list's playtime. It's a PlayStation Plus game if a list says so and
/// none says it was bought. Those come last, so a bought version of the same game is preferred.
fn merge(bought: Vec<Listed>, played: Vec<Listed>, inactive: &[Listed]) -> Vec<StoreGame> {
    // An inactive purchase doesn't mean it's still owned.
    let lapsed = inactive.iter().filter(|g| g.1 == Some(true));
    let mut says: HashMap<String, bool> = HashMap::new();
    for (g, plus) in bought.iter().chain(&played).chain(lapsed) {
        if let Some(plus) = plus {
            says.entry(g.id.clone()).and_modify(|p| *p &= *plus).or_insert(*plus);
        }
    }
    let mut out: Vec<StoreGame> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (mut g, _) in bought.into_iter().chain(played) {
        g.subscription = says.get(&g.id) == Some(&true);
        match at.get(&g.id) {
            Some(i) => {
                let o = &mut out[*i];
                (o.playtime_min, o.last_played) = (o.playtime_min.max(g.playtime_min), o.last_played.max(g.last_played));
            }
            None => {
                at.insert(g.id.clone(), out.len());
                out.push(g);
            }
        }
    }
    out.sort_by_key(|g| g.subscription);
    out
}

/// Bought games and the ones claimed with PlayStation Plus; `active` = still usable.
fn purchased(access: &str, active: bool) -> Result<Vec<Listed>> {
    let ext = json!({ "persistedQuery": { "version": 1, "sha256Hash": PURCHASED_HASH } });
    let (mut out, mut start) = (Vec::new(), 0);
    loop {
        let vars = json!({
            "isActive": active, "platform": ["ps3", "ps4", "ps5"], "start": start, "size": 100,
            "sortBy": "ACTIVE_DATE", "sortDirection": "desc",
        });
        let url = format!(
            "https://web.np.playstation.com/api/graphql/v1/op?operationName=getPurchasedGameList&variables={}&extensions={}",
            encode(&vars.to_string()),
            encode(&ext.to_string())
        );
        let (games, next) = parse_purchased(&get(&url, access)?)?;
        out.extend(games);
        match next {
            Some(n) if n > start => start = n,
            Some(_) => bail!("Sony's list doesn't end"),
            None => return Ok(out),
        }
    }
}

/// A page's games and where the next one starts. Refusals also come as HTTP 200, without a list.
fn parse_purchased(v: &Value) -> Result<(Vec<Listed>, Option<i64>)> {
    let list = &v["data"]["purchasedTitlesRetrieve"];
    let (Some(games), Some(last)) = (list["games"].as_array(), list["pageInfo"]["isLast"].as_bool()) else {
        bail!("Sony sent no list ({})", v["errors"][0]["message"].as_str().unwrap_or("no reason given"));
    };
    let plus = |g: &Value| {
        let m = ["membership", "subscriptionService"].iter().find_map(|k| g[*k].as_str().map(str::trim).filter(|m| !m.is_empty()))?;
        is_plus(m).or_else(|| m.eq_ignore_ascii_case("NONE").then_some(false))
    };
    let games = games.iter().filter(|g| g["isPreOrder"] != true).filter_map(|g| Some((game(g, g["platform"].as_str())?, plus(g)))).collect();
    let page = |k: &str| list["pageInfo"][k].as_i64().context("Sony's list has no page position");
    Ok((games, if last { None } else { Some(page("offset")? + page("size")?) }))
}

fn is_plus(service: &str) -> Option<bool> {
    service.to_ascii_lowercase().starts_with("ps_plus").then_some(true)
}

/// Owned add-ons by their game's title id, from everything the account holds (github.com/andshrew/PlayStation-Entitlements).
fn addons(access: &str) -> Result<ByGame> {
    const LIMIT: usize = 300;
    let mut all = Vec::new();
    loop {
        let url = format!(
            "https://m.np.playstation.com/api/entitlement/v2/users/me/internal/entitlements\
             ?fields=titleMeta,gameMeta,productMeta,rewardMeta,rewardMeta.retentionPolicy&limit={LIMIT}&offset={}",
            all.len()
        );
        let mut v = get(&url, access)?;
        let total = v["totalResults"].as_u64().context("Sony sent no list")? as usize;
        let Value::Array(page) = v["entitlements"].take() else { bail!("Sony sent no list") };
        let empty = page.is_empty();
        all.extend(page);
        if all.len() >= total {
            break;
        }
        if empty {
            bail!("Sony's list ends early");
        }
    }
    let (out, kinds) = parse_addons(&all, crate::now());
    let n: usize = out.values().map(Vec::len).sum();
    log::info!("PlayStation account: {} entitlements by type {kinds:?}; {n} add-ons of {} games", all.len(), out.len());
    Ok(out)
}

/// Also how many there are of each package type (only some types' meanings are known).
fn parse_addons(all: &[Value], now: i64) -> (ByGame, BTreeMap<String, usize>) {
    let (mut out, mut kinds) = (ByGame::new(), BTreeMap::new());
    for e in all {
        let kind = e["gameMeta"]["packageType"].as_str().unwrap_or("");
        *kinds.entry(if kind.is_empty() { "none".to_string() } else { kind.to_string() }).or_insert(0) += 1;
        // Add-ons and their unlock keys. Others are games, themes, apps, tracking records (PSTRACK), ...
        if !matches!(kind, "PS4AC" | "PS4AL" | "PSAC" | "PSAL") {
            continue;
        }
        let yes = |k: &str| e[k] == true;
        // PlayStation Plus's, or any other subscription's.
        let leased = e["rewardMeta"]["retentionPolicy"].as_i64().is_some_and(|p| p != 0) || yes("isSubscription");
        let ended = [&e["inactiveDate"], &e["license"]["expiration"]].iter().any(|d| d.as_str().and_then(crate::retro::unix).is_some_and(|t| t > 1 && t <= now));
        if e["activeFlag"] == false || leased || ended || yes("isConsumable") || yes("preorderFlag") || yes("preorderPlaceholderFlag") {
            continue;
        }
        // "UP0082-CUSA04647_00-..." has its game's title id.
        let in_id = |k: &str| e[k].as_str()?.split('-').nth(1).filter(|t| t.len() == 12 && t.ends_with("_00"));
        let title = e["titleMeta"]["titleId"].as_str().filter(|t| !t.is_empty()).or_else(|| in_id("productId")).or_else(|| in_id("id"));
        let name = [&e["gameMeta"]["name"], &e["productMeta"]["name"]].into_iter().find_map(|n| n.as_str().map(str::trim).filter(|n| !n.is_empty()));
        let (Some(title), Some(name), Some(id)) = (title, name, e["id"].as_str()) else { continue };
        let v: &mut Vec<Dlc> = out.entry(title.to_string()).or_default();
        if v.iter().any(|d| d.id == id) {
            continue;
        }
        let image = [&e["gameMeta"]["iconUrl"], &e["productMeta"]["imageUrl"], &e["titleMeta"]["imageUrl"]];
        let image = image.into_iter().find_map(|i| i.as_str().filter(|i| i.starts_with("https://")));
        // Sony's image server makes them smaller.
        let image = image.map(|i| if i.starts_with("https://image.api.playstation.com/") && !i.contains('?') { format!("{i}?w=440") } else { i.into() });
        v.push(Dlc { id: id.into(), name: name.replace(['™', '®'], ""), image, url: None });
    }
    (out, kinds)
}

/// PS4 and PS5 games that were started, with their playtime.
fn played(access: &str) -> Result<Vec<Listed>> {
    let (mut out, mut offset) = (Vec::new(), 0);
    loop {
        let url = format!("https://m.np.playstation.com/api/gamelist/v2/users/me/titles?categories=ps4_game,ps5_native_game&limit=200&offset={offset}");
        let (games, next) = parse_played(&get(&url, access)?)?;
        out.extend(games);
        match next {
            Some(n) if n > offset => offset = n,
            Some(_) => bail!("Sony's list doesn't end"),
            None => return Ok(out),
        }
    }
}

fn parse_played(v: &Value) -> Result<(Vec<Listed>, Option<i64>)> {
    let list = v["titles"].as_array().context("Sony sent no list")?;
    let games = list
        .iter()
        .filter_map(|t| {
            let platform = match t["category"].as_str()? {
                "ps4_game" => "PS4",
                "ps5_native_game" => "PS5",
                _ => return None,
            };
            let minutes = t["playDuration"].as_str().and_then(minutes).filter(|m| *m > 0);
            // Plain "none" could be a disc or a lapsed subscription: it doesn't say.
            let service = t["service"].as_str().unwrap_or("");
            let plus = is_plus(service).or_else(|| service.eq_ignore_ascii_case("none_purchased").then_some(false));
            let last_played = super::played_at(&t["lastPlayedDateTime"]);
            Some((StoreGame { playtime_min: minutes, last_played, ..game(t, Some(platform))? }, plus))
        })
        .collect();
    Ok((games, v["nextOffset"].as_i64()))
}

/// Console names like Playnite's, so its imported rows match.
fn game(t: &Value, platform: Option<&str>) -> Option<StoreGame> {
    let id = t["titleId"].as_str().filter(|i| !i.is_empty())?;
    let platform = match platform.unwrap_or("") {
        "PS5" => "Sony PlayStation 5",
        "PS4" => "Sony PlayStation 4",
        "PS3" => "Sony PlayStation 3",
        "PSVITA" => "Sony PlayStation Vita",
        "PSP" => "Sony PlayStation Portable",
        // Sony doesn't always know ("UNKNOWN"), but the id says it.
        _ if id.starts_with("PPSA") => "Sony PlayStation 5",
        _ if id.starts_with("CUSA") => "Sony PlayStation 4",
        _ => return None,
    };
    let name = clean(t["name"].as_str()?);
    (!name.is_empty()).then(|| StoreGame { id: id.into(), name, platform: Some(platform.into()), ..Default::default() })
}

fn clean(name: &str) -> String {
    let name = name.replace(['™', '®', '©'], " ");
    let mut words: Vec<&str> = name.split_whitespace().collect();
    if let [.., a, b] = words[..] {
        if words.len() > 2 && a.trim_start_matches('(').eq_ignore_ascii_case("full") && b.trim_end_matches(')').eq_ignore_ascii_case("game") {
            words.truncate(words.len() - 2);
        }
    }
    let name = words.join(" ");
    name.trim_end_matches([' ', '-', '–']).replace(" :", ":")
}

/// "PT12H3M4S" (also with days) in minutes, rounded like the Playnite import.
fn minutes(d: &str) -> Option<i64> {
    let (days, time) = d.strip_prefix('P')?.split_once('T').unwrap_or((d.strip_prefix('P')?, ""));
    let mut secs = 0.0;
    for (part, units) in [(days, &[('D', 86400.0)][..]), (time, &[('H', 3600.0), ('M', 60.0), ('S', 1.0)][..])] {
        let mut rest = part;
        while let Some(end) = rest.find(|c: char| c.is_ascii_alphabetic()) {
            let unit = units.iter().find(|(u, _)| rest[end..].starts_with(*u))?.1;
            secs += rest[..end].parse::<f64>().ok()? * unit;
            rest = &rest[end + 1..];
        }
    }
    Some((secs as i64 + 30) / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pasted_tokens() {
        let t = "aB3".repeat(20);
        assert_eq!(npsso(&format!(" {t}\n")).as_deref(), Some(t.as_str()));
        assert_eq!(npsso(&format!("\"{t}\"")).as_deref(), Some(t.as_str()));
        assert_eq!(npsso(&format!("{{\"npsso\":\"{t}\"}}")).as_deref(), Some(t.as_str()));
        assert_eq!(npsso(&"1".repeat(64)).map(|t| t.len()), Some(64));
        for bad in ["", "short", "{\"error\":\"invalid_grant\"}", &format!("{t}; other=1"), &format!("{t}\r\nX: y")] {
            assert_eq!(npsso(bad), None, "{bad}");
        }
    }

    #[test]
    fn reads_the_redirect() {
        assert_eq!(code_from("com.scee.psxandroid.scecompcall://redirect/?code=v3.Ab1&cid=1").unwrap(), "v3.Ab1");
        assert!(code_from("https://my.account.sony.com/sonyacct/signin/?error=login_required&error_code=4165").unwrap_err().is_some());
        assert!(code_from("https://example.com/?code=v3.x").unwrap_err().is_none());
        assert!(code_from("").unwrap_err().is_none());
    }

    #[test]
    fn only_sonys_refusal_means_expired() {
        let refused = json!({ "error": "invalid_grant", "error_code": 4650 });
        assert_eq!(parse_token(400, &refused).unwrap(), None);
        assert_eq!(parse_token(400, &json!({ "error": "invalid_request" })).unwrap(), None);
        assert!(parse_token(403, &Value::Null).is_err(), "a firewall page");
        assert!(parse_token(429, &refused).is_err() && parse_token(503, &refused).is_err());
        let ok = parse_token(200, &json!({ "access_token": "a", "refresh_token": "r" })).unwrap();
        assert_eq!(ok, Some(("a".into(), Some("r".into()))));
        assert_eq!(parse_token(200, &json!({ "access_token": "a" })).unwrap(), Some(("a".into(), None)));
    }

    #[test]
    fn reads_the_lists() {
        let page = |games: Value, last: bool| json!({ "data": { "purchasedTitlesRetrieve": { "games": games, "pageInfo": { "isLast": last, "offset": 100, "size": 100 } } } });
        let games = json!([
            { "titleId": "CUSA00001_00", "name": "Bloodborne™", "platform": "PS4" },
            { "titleId": "PPSA00002_00", "name": "Some Game - Full Game", "platform": "UNKNOWN" },
            { "titleId": "PPSA00003_00", "name": "Later", "platform": "PS5", "isPreOrder": true },
            { "titleId": "XXXX00004_00", "name": "No console", "platform": null },
        ]);
        let (bought, next) = parse_purchased(&page(games, false)).unwrap();
        let got: Vec<_> = bought.iter().map(|(g, _)| (g.id.as_str(), g.name.as_str(), g.platform.as_deref().unwrap())).collect();
        assert_eq!(got, [("CUSA00001_00", "Bloodborne", "Sony PlayStation 4"), ("PPSA00002_00", "Some Game", "Sony PlayStation 5")]);
        assert_eq!(next, Some(200));
        assert_eq!(parse_purchased(&page(json!([]), true)).unwrap(), (vec![], None));
        // What Sony really sends without a valid token.
        let denied = json!({ "errors": [{ "message": "Access denied!" }], "data": { "purchasedTitlesRetrieve": null } });
        assert!(parse_purchased(&denied).unwrap_err().to_string().contains("Access denied"));

        let v = json!({ "nextOffset": null, "titles": [
            { "titleId": "CUSA00001_00", "name": "Bloodborne™", "category": "ps4_game", "playDuration": "PT40H22M40S",
                "lastPlayedDateTime": "2020-01-02T03:04:05.12Z" },
            { "titleId": "PPSA00005_00", "name": "Astro", "category": "ps5_native_game", "playDuration": "PT20S",
                "lastPlayedDateTime": "2020-01-02T03:04:06Z" },
            { "titleId": "PCPC00006_00", "name": "On PC", "category": "pspc_game", "playDuration": "PT1H" },
        ] });
        let (played, next) = parse_played(&v).unwrap();
        assert_eq!((played.len(), next), (2, None));
        assert!(parse_played(&json!({ "error": {} })).is_err());
        let all = merge(bought, played, &[]);
        let got: Vec<_> = all.iter().map(|g| (g.id.as_str(), g.playtime_min)).collect();
        assert_eq!(got, [("CUSA00001_00", Some(2423)), ("PPSA00002_00", None), ("PPSA00005_00", None)]);
        let dates: Vec<_> = all.iter().map(|g| g.last_played).collect();
        assert_eq!(dates, [Some(1577934245), None, Some(1577934246)]);
    }

    #[test]
    fn finds_playstation_plus_games() {
        let bought = |games: Value| {
            parse_purchased(&json!({ "data": { "purchasedTitlesRetrieve": { "games": games, "pageInfo": { "isLast": true } } } })).unwrap().0
        };
        let b = |id: &str, m: Value| json!({ "titleId": id, "name": id, "platform": "PS4", "membership": m });
        let p = |id: &str, s: &str| json!({ "titleId": id, "name": id, "category": "ps4_game", "service": s });
        let mut other = b("CUSA6", "".into());
        other["subscriptionService"] = "PS_PLUS".into();
        let active = bought(json!([
            b("CUSA1", "PS_PLUS".into()),
            b("CUSA2", "NONE".into()),
            b("CUSA3", "PS_PLUS".into()),
            b("CUSA4", Value::Null),
            b("CUSA5", "PS_PLUS".into()),
            b("CUSA5", "NONE".into()),
            other,
        ]));
        let played = json!({ "titles": [
            p("CUSA1", "none"), p("CUSA2", "ps_plus"), p("CUSA3", "none_purchased"), p("CUSA7", "ps_plus"), p("CUSA8", "none"), p("CUSA9", "none"),
        ] });
        // Lapsed: only the inactive list says PlayStation Plus. Inactive purchases aren't imported or proof of owning.
        let inactive = bought(json!([b("CUSA8", "PS_PLUS".into()), b("CUSA2", "PS_PLUS".into()), b("CUSA1", "NONE".into()), b("CUSA10", "PS_PLUS".into())]));
        let all = merge(active, parse_played(&played).unwrap().0, &inactive);
        let ids = |plus: bool| all.iter().filter(|g| g.subscription == plus).map(|g| g.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(true), ["CUSA1", "CUSA6", "CUSA7", "CUSA8"]);
        assert_eq!(ids(false), ["CUSA2", "CUSA3", "CUSA4", "CUSA5", "CUSA9"]);
        assert!(!all[0].subscription && all[all.len() - 1].subscription, "bought ones first");
    }

    #[test]
    fn finds_addons() {
        let e = |id: &str, kind: &str, more: Value| {
            let mut v = json!({"id": id, "productId": id, "activeFlag": true, "gameMeta": {"name": format!("{id}™"), "packageType": kind}});
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            v
        };
        let all = [
            e("UP0000-CUSA00001_00-ADDON", "PS4AC", json!({})),
            e("UP0000-CUSA00001_00-ADDON", "PS4AC", json!({})),
            // The title id Sony gives wins.
            e("UP0000-CUSA00009_00-NEW", "PSAL", json!({"titleMeta": {"titleId": "PPSA00002_00", "imageUrl": "https://image.api.playstation.com/a.png"}})),
            e("UP0000-CUSA00001_00-GAME", "PS4GD", json!({})),
            e("UP0000-CUSA00001_00-THEME", "PS4MISC", json!({})),
            e("UP0000-CUSA00001_00-EDITION", "", json!({})),
            e("UP0000-CUSA00001_00-PSTRACK000000000", "PSTRACK", json!({})),
            e("UP0000-CUSA00001_00-PLUS", "PS4AC", json!({"rewardMeta": {"retentionPolicy": 1}})),
            e("UP0000-CUSA00001_00-OFF", "PS4AC", json!({"activeFlag": false})),
            e("UP0000-CUSA00001_00-OVER", "PS4AC", json!({"inactiveDate": "2020-01-01T00:00:00Z"})),
            e("UP0000-CUSA00001_00-COINS", "PS4AC", json!({"isConsumable": true})),
            e("NOGAME", "PS4AC", json!({})),
        ];
        let (m, kinds) = parse_addons(&all, 1_700_000_000);
        assert_eq!((m.len(), m["CUSA00001_00"].len(), m["PPSA00002_00"].len()), (2, 1, 1));
        assert_eq!(m["CUSA00001_00"][0].name, "UP0000-CUSA00001_00-ADDON");
        assert_eq!(m["PPSA00002_00"][0].image.as_deref(), Some("https://image.api.playstation.com/a.png?w=440"));
        assert_eq!((kinds["PS4AC"], kinds["PSAL"], kinds["none"]), (7, 1, 1));
    }

    #[test]
    fn reads_durations() {
        assert_eq!(minutes("PT228H56M33S"), Some(228 * 60 + 57));
        assert_eq!(minutes("P1DT2H"), Some(26 * 60));
        assert_eq!(minutes("PT1M29.5S"), Some(1));
        assert_eq!((minutes("PT0S"), minutes("12h"), minutes("PT5X")), (Some(0), None, None));
    }

    #[test]
    fn keeps_the_account_state() {
        let dir = std::env::temp_dir().join(format!("gamut-psn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Signed out: nothing is read, and a late result doesn't sign in again.
        assert!(account(&dir).is_none() && scan(&dir).unwrap().is_empty());
        set(&dir, "expired", true.into());
        assert!(account(&dir).is_none());
        // A token that can't be opened here counts as expired, without a request.
        write(&dir, &json!({ "name": "Tag", "refresh": "not sealed" })).unwrap();
        assert!(scan(&dir).is_err());
        assert_eq!(account(&dir), Some(Account { name: "Tag".into(), expired: true, problem: None }));
        logout(&dir);
        assert!(account(&dir).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Sony's answer to a made-up token: `cargo test -p gamut-core -- --ignored refuses_a_made_up_npsso`
    #[test]
    #[ignore]
    fn refuses_a_made_up_npsso() {
        let dir = std::env::temp_dir().join(format!("gamut-psn-online-{}", std::process::id()));
        let e = login(&dir, &"x1".repeat(32)).unwrap_err().to_string();
        assert!(e.contains("didn't accept the token"), "{e}");
        // Made-up codes and refresh tokens are refused, not errors.
        assert_eq!(token(&[("grant_type", "authorization_code"), ("code", "v3.x"), ("redirect_uri", REDIRECT)]).unwrap(), None);
        assert_eq!(token(&[("grant_type", "refresh_token"), ("refresh_token", "x"), ("scope", SCOPE)]).unwrap(), None);
    }

    #[test]
    fn parses_trophies() {
        let v = serde_json::json!({"titles": [
            {"npTitleId": "CUSA1_00", "trophyTitles": [
                {"npCommunicationId": "NPWR1_00", "npServiceName": "trophy", "lastUpdatedDateTime": "2024", "earnedTrophies": {"gold": 1}},
                {"npCommunicationId": "NPWR2_00", "npServiceName": "trophy2"}]},
            {"npTitleId": "PPSA1_00", "trophyTitles": []}, {"npTitleId": "PPSA2_00"}]});
        let m = parse_sets(&v).unwrap();
        assert_eq!((m.len(), m["PPSA1_00"].len()), (2, 0));
        let sets: Vec<_> = m["CUSA1_00"].iter().map(|s| (s.id.as_str(), s.service.as_str())).collect();
        assert_eq!(sets, [("NPWR1_00", "trophy"), ("NPWR2_00", "trophy2")]);
        assert!(m["CUSA1_00"][0].stamp.contains("2024") && m["CUSA1_00"][0].stamp.contains("gold"));
        assert!(parse_sets(&serde_json::json!({"error": {}})).is_err());
        assert!(parse_sets(&serde_json::json!({"titles": [{"npTitleId": "X", "trophyTitles": [{"npCommunicationId": "a/../b"}]}]})).is_err());

        let all = serde_json::json!({"totalItemCount": 2, "trophies": [
            {"trophyId": 0, "trophyName": "All", "trophyDetail": "D", "trophyType": "platinum", "trophyIconUrl": "https://i"},
            {"trophyId": 1, "trophyName": "Secret", "trophyType": "bronze", "trophyHidden": true}]});
        let mine = serde_json::json!({"totalItemCount": 2, "trophies": [
            {"trophyId": 1, "earned": false, "trophyEarnedRate": "48.5"},
            {"trophyId": 0, "earned": true, "earnedDateTime": "2020-01-02T03:04:05Z", "trophyEarnedRate": "1.2"}]});
        let a = parse_trophies("NPWR1_00", &all, &mine).unwrap();
        assert_eq!((a[0].key.as_str(), a[0].unlocked, a[0].percent, a[0].trophy.as_str()), ("NPWR1_00:0", 1577934245, Some(1.2), "platinum"));
        assert_eq!((a[1].unlocked, a[1].hidden, a[1].percent, a[1].points), (0, true, Some(48.5), 0));
        // Missing progress is an error, not locked trophies.
        let none = serde_json::json!({"trophies": []});
        assert!(parse_trophies("N", &all, &none).is_err() && parse_trophies("N", &all, &serde_json::json!({})).is_err());
        assert!(parse_trophies("N", &serde_json::json!({"totalItemCount": 3, "trophies": []}), &none).is_err());
    }
}
