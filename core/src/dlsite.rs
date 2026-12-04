//! DLsite (doujin and indie games): search page and work page, no account. 18+ works only when the user allows them.
use crate::http::{agent, encode, throttle};
use crate::model::Metadata;
use crate::scrape::strip_html;
use crate::vndb::VnDetails;
use anyhow::{bail, Result};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

const BASE: &str = "https://www.dlsite.com";
/// Settings → "Include 18+ works": the user confirmed they're 18 or older.
static ADULT: AtomicBool = AtomicBool::new(false);

pub fn set_adult(on: bool) {
    ADULT.store(on, Ordering::Relaxed);
}

fn adult() -> bool {
    ADULT.load(Ordering::Relaxed)
}
/// DLsite's work types for games (action, quiz, adventure, RPG, table, digital novel, simulation, typing, shooting, puzzle, other).
const GAME_TYPES: [&str; 11] = ["ACN", "QIZ", "ADV", "RPG", "TBL", "DNV", "SLN", "TYP", "STG", "PZL", "ETC"];

#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    pub id: String,
    pub title: String,
    pub maker: String,
    /// "Role-playing", "Adventure"…
    pub kind: String,
    pub url: String,
}

fn call(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    throttle(url);
    let req = agent().get(url);
    // DLsite's own "I'm over 18" answer, as its age check sets it.
    let req = if adult() { req.header("Cookie", "adultchecked=1") } else { req };
    Ok(req.call()?)
}

fn get_text(url: &str) -> Result<String> {
    Ok(call(url)?.body_mut().with_config().limit(8 << 20).read_to_string()?)
}

/// "RJ01234567" from a code or a work URL in `q`.
pub fn product_id(q: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?i)\b((?:RJ|RE|BJ|VJ)\d{6,8})\b").unwrap();
    re.captures(q).map(|c| c[1].to_uppercase())
}

fn work_url(id: &str) -> String {
    // DLsite redirects to the work's own storefront (soft, pro…).
    format!("{BASE}/home/work/=/product_id/{id}.html?locale=en_US")
}

/// Games matching `q`; a product code or work URL gives that work.
pub fn search(q: &str) -> Result<Vec<Work>> {
    if let Some(id) = product_id(q) {
        return Ok(vec![Work { title: id.clone(), url: work_url(&id), id, maker: String::new(), kind: String::new() }]);
    }
    // Spaces as '+': DLsite refuses %20 in the path.
    let kw: Vec<String> = q.split_whitespace().map(encode).collect();
    if kw.is_empty() {
        return Ok(Vec::new());
    }
    let sites: &[&str] = if adult() { &["home", "maniax"] } else { &["home"] };
    let mut out: Vec<Work> = Vec::new();
    for site in sites {
        let found = parse_search(&get_text(&search_url(site, &kw.join("+")))?);
        out.extend(found.into_iter().filter(|w| !out.iter().any(|o| o.id == w.id)).collect::<Vec<_>>());
    }
    Ok(out)
}

fn search_url(site: &str, kw: &str) -> String {
    format!("{BASE}/{site}/fsr/=/keyword/{kw}/?locale=en_US")
}

fn parse_search(html: &str) -> Vec<Work> {
    let link = regex::Regex::new(r#"(?s)search-result-title-link"\s+href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap();
    let maker = regex::Regex::new(r#"(?s)class="maker_name"><a[^>]*>(.*?)</a>"#).unwrap();
    let kind = regex::Regex::new(r#"(?s)class="work_category type_(\w+)[^"]*"><a[^>]*>(.*?)</a>"#).unwrap();
    let text = |s: &str| strip_html(s).trim().to_string();
    let mut out: Vec<Work> = Vec::new();
    for item in html.split(r#"data-list_item_product_id=""#).skip(1) {
        let Some(id) = item.split('"').next().filter(|id| product_id(id).is_some()) else { continue };
        let (Some(l), Some(k)) = (link.captures(item), kind.captures(item)) else { continue };
        if !GAME_TYPES.contains(&&k[1]) || out.iter().any(|w| w.id == id) {
            continue;
        }
        let url = if l[1].contains('?') { l[1].to_string() } else { format!("{}?locale=en_US", &l[1]) };
        out.push(Work {
            id: id.to_string(),
            title: text(&l[2]),
            maker: maker.captures(item).map(|m| text(&m[1])).unwrap_or_default(),
            kind: text(&k[2]),
            url,
        });
    }
    out
}

/// A work's details from its page.
pub fn details(w: &Work) -> Result<VnDetails> {
    if !w.url.starts_with(BASE) {
        bail!("not a DLsite page: {}", w.url);
    }
    let mut r = call(&w.url)?;
    let to = ureq::ResponseExt::get_uri(&r).to_string();
    // A redirect to another storefront drops the locale: ask again in English.
    let html = if to.contains("locale=") || !to.starts_with(BASE) {
        r.body_mut().with_config().limit(8 << 20).read_to_string()?
    } else {
        get_text(&format!("{}?locale=en_US", to.split('?').next().unwrap_or(&to)))?
    };
    match parse_work(&html) {
        Some(d) => Ok(d),
        // 18+ works sit behind DLsite's age check.
        None if adult() => bail!("DLsite didn't show {}", w.id),
        None => bail!("DLsite didn't show {} (18+ works need Settings → DLsite → \"Include 18+ works\")", w.id),
    }
}

/// Follows a Nuxt payload reference (an index into the array) to a plain value.
fn resolve(a: &[Value], r: &Value, depth: u32) -> Value {
    let Some(node) = r.as_u64().and_then(|i| a.get(i as usize)).filter(|_| depth < 40) else { return Value::Null };
    match node {
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), resolve(a, v, depth + 1))).collect()),
        // ["Reactive", ref] and the like wrap a value; other tagged forms (dates, sets) aren't needed.
        Value::Array(v) => match v.first() {
            Some(Value::String(t)) if t.contains("Reactive") || t.contains("Ref") => v.get(1).map_or(Value::Null, |x| resolve(a, x, depth + 1)),
            Some(Value::String(_)) => Value::Null,
            _ => Value::Array(v.iter().map(|x| resolve(a, x, depth + 1)).collect()),
        },
        v => v.clone(),
    }
}

fn parse_work(html: &str) -> Option<VnDetails> {
    let re = regex::Regex::new(r#"(?s)<script[^>]*id="__NUXT_DATA__"[^>]*>(.*?)</script>"#).unwrap();
    let a: Vec<Value> = serde_json::from_str(re.captures(html)?.get(1)?.as_str()).ok()?;
    let at = a.iter().position(|v| v.get("work_name").is_some() && v.get("introductions").is_some())?;
    let p = resolve(&a, &Value::from(at), 0);
    let s = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let img = |v: &Value| s(&v["original_url"]).or_else(|| s(&v["url"])).map(|u| if u.starts_with("//") { format!("https:{u}") } else { u });
    let mut html = String::new();
    for part in p["introductions"].as_array().into_iter().flatten() {
        if let Some(t) = s(&part["title"]) {
            html.push_str(&format!("<h2>{t}</h2>"));
        }
        for b in part["body"].as_array().into_iter().flatten() {
            if let Some(i) = s(&b["intro"]) {
                html.push_str(&format!("<p>{i}</p>"));
            }
            if let Some(u) = img(&b["image"]) {
                html.push_str(&format!(r#"<img src="{u}">"#));
            }
        }
    }
    let description = Some(strip_html(&html)).filter(|d| !d.trim().is_empty()).or_else(|| s(&p["description"]).map(|d| strip_html(&d)));
    let maker = s(&p["maker"]["maker_name"]);
    // Unix time of midnight in Japan.
    let released = p["release_date"].as_str().and_then(|t| t.parse::<i64>().ok()).or_else(|| p["release_date"].as_i64());
    let rating = &p["rating"];
    let score = (rating["count"].as_i64().unwrap_or(0) > 0).then(|| rating["average"].as_f64()).flatten().map(|r| (r * 20.0).round() as i64);
    Some(VnDetails {
        title: s(&p["work_name"])?,
        meta: Metadata {
            description,
            developer: maker.clone(),
            // Circles sell their own works on DLsite.
            publisher: maker,
            release_date: released.filter(|t| *t > 0).map(|t| crate::igdb::ymd(t + 9 * 3600)),
            genres: s(&p["work_type"]["work_type_name"]),
            community_score: score,
            ..Default::default()
        },
        tags: p["genres"].as_array().into_iter().flatten().filter_map(|g| s(&g["genre_name"])).take(10).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_urls() {
        assert_eq!(product_id("rj01234567").as_deref(), Some("RJ01234567"));
        assert_eq!(product_id("https://www.dlsite.com/soft/work/=/product_id/VJ012345.html").as_deref(), Some("VJ012345"));
        assert_eq!(product_id("Made-up Game 2"), None);
        assert_eq!(search_url("maniax", "a+b"), "https://www.dlsite.com/maniax/fsr/=/keyword/a+b/?locale=en_US");
    }

    #[test]
    fn search_page_keeps_games() {
        let item = |id: &str, ty: &str, name: &str, title: &str| {
            format!(
                r#"<tr data-list_item_product_id="{id}"><div class="work_category type_{ty} type_free_sample"><a href="x">{name}</a></div>
                <dt class="work_name"><a data-component="search-result-title-link" href="https://www.dlsite.com/home/work/=/product_id/{id}.html" title="t">{title}</a></dt>
                <dd class="maker_name"><a href="m">Made-up Circle</a></dd></tr>"#
            )
        };
        let html = format!("head{}{}{}", item("RJ09990001", "RPG", "Role-playing", "Made-up &amp; Quest"), item("RJ09990002", "SOU", "Voice / ASMR", "Not a game"), item("RJ09990001", "RPG", "Role-playing", "Again"));
        let w = parse_search(&html);
        assert_eq!(w.len(), 1);
        assert_eq!((w[0].id.as_str(), w[0].title.as_str(), w[0].maker.as_str(), w[0].kind.as_str()), ("RJ09990001", "Made-up & Quest", "Made-up Circle", "Role-playing"));
        assert!(w[0].url.ends_with(".html?locale=en_US"));
    }

    #[test]
    fn work_page_payload() {
        let a = serde_json::json!([
            ["ShallowReactive", 1],
            {"product": 2},
            {"work_name": 3, "introductions": 4, "maker": 9, "work_type": 11, "genres": 13, "release_date": 16, "rating": 17, "description": 20},
            "Made-up Quest",
            [5],
            {"title": 6, "body": 23},
            "Overview",
            {"intro": 8, "image": 21},
            "Line one.<br />\r\nLine two.",
            {"maker_name": 10},
            "Made-up Circle",
            {"work_type_name": 12},
            "Role-playing",
            [14],
            {"genre_name": 15},
            "Fantasy",
            "1688742000",
            {"count": 18, "average": 19},
            7536,
            4.65,
            "Short blurb.",
            {"original_url": 22},
            "//img.example.test/a.jpg",
            [7]
        ]);
        let html = format!(r#"<html><script type="application/json" id="__NUXT_DATA__" data-ssr="true">{a}</script></html>"#);
        let d = parse_work(&html).unwrap();
        assert_eq!(d.title, "Made-up Quest");
        let m = &d.meta;
        assert_eq!((m.developer.as_deref(), m.genres.as_deref(), m.release_date.as_deref(), m.community_score), (Some("Made-up Circle"), Some("Role-playing"), Some("2023-07-08"), Some(93)));
        let desc = m.description.as_deref().unwrap();
        assert!(desc.contains("## Overview") && desc.contains("Line one.\nLine two.") && desc.contains("[img]https://img.example.test/a.jpg"), "{desc}");
        assert_eq!(d.tags, ["Fantasy"]);
        assert!(parse_work("<html>age check</html>").is_none());
    }
}
