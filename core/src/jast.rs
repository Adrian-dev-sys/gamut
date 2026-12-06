//! JAST Store (formerly JAST USA, visual novels): its public shop API, no account. A search already returns full details.
use crate::model::Metadata;
use crate::scrape::strip_html;
use crate::vndb::VnDetails;
use anyhow::Result;
use serde_json::Value;

const API: &str = "https://app.jaststore.com/api/v2/shop/products";
const IMAGES: &str = "https://app.jaststore.com/media/image/";

#[derive(Debug, Clone)]
pub struct JastGame {
    pub sku: String,
    /// Product code, for `product`.
    pub code: String,
    pub year: Option<i32>,
    pub studio: String,
    /// Marked as mature content by the store.
    pub adult: bool,
    pub details: VnDetails,
    pub art: Art,
}

/// Store images (full addresses), 18+ ones included.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Art {
    pub cover: Option<String>,
    pub banner: Option<String>,
    pub shots: Vec<String>,
    /// How many of `shots` the store marks as mature.
    pub mature: usize,
}

/// One product by its code; None when the store doesn't have it.
pub fn product(code: &str) -> Result<Option<JastGame>> {
    let url = format!("{API}/{}?localeCode=en_US", crate::http::encode(code.trim()));
    crate::http::throttle(&url);
    let v: Value = match crate::http::agent().get(&url).header("Accept", "application/json").call() {
        Ok(mut r) => r.body_mut().with_config().limit(16 << 20).read_json()?,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok(parse(&Value::Array(vec![v])).pop())
}

/// Cover: the library capsule (portrait); banner: the page background; the untyped rest are screenshots.
fn art(images: &Value) -> Art {
    let list: Vec<&Value> = images.as_array().into_iter().flatten().filter(|i| i["path"].as_str().is_some_and(|p| !p.is_empty())).collect();
    let url = |i: &Value| format!("{IMAGES}{}", i["path"].as_str().unwrap_or_default().trim_start_matches('/'));
    let typed = |t: &str| list.iter().find(|i| i["type"] == t).map(|i| url(i));
    // File names are content hashes: the same image can sit in two folders.
    let name = |i: &Value| i["path"].as_str().unwrap_or_default().rsplit('/').next().unwrap_or_default().to_string();
    let mut seen: Vec<String> = list.iter().filter(|i| i["type"].as_str().is_some_and(|t| !t.is_empty())).map(|i| name(i)).collect();
    let mut shots: Vec<(String, bool)> = Vec::new();
    for i in list.iter().filter(|i| i["type"].as_str().is_none_or(str::is_empty)) {
        if !seen.contains(&name(i)) {
            seen.push(name(i));
            shots.push((url(i), i["matureContent"].as_bool() == Some(true)));
        }
    }
    Art {
        cover: typed("PRODUCT_LIBRARY_CAPSULE").or_else(|| typed("PRODUCT_VERTICAL_CAPSULE")),
        banner: typed("PRODUCT_BACKGROUND").or_else(|| typed("PRODUCT_MAIN_CAPSULE")),
        mature: shots.iter().filter(|s| s.1).count(),
        shots: shots.into_iter().map(|s| s.0).collect(),
    }
}

/// Games whose name contains `q`.
pub fn search(q: &str) -> Result<Vec<JastGame>> {
    let url = format!("{API}?page=1&itemsPerPage=20&localeCode=en_US&translations.name={}", crate::http::encode(q.trim()));
    crate::http::throttle(&url);
    let v: Value = crate::http::agent().get(&url).header("Accept", "application/json").call()?.body_mut().with_config().limit(16 << 20).read_json()?;
    Ok(parse(&v))
}

/// Store taxons that are filters (rating, censoring, platform, language), not tags.
const NOT_TAGS: [&str; 22] = [
    "sfw", "nsfw", "games", "mosaics", "no_mosaics", "visual_novel", "windows", "mac", "linux", "android", "ios", "english", "japanese",
    "simplified_chinese", "traditional_chinese", "spanish", "french", "german", "korean", "russian", "portuguese", "italian",
];

fn parse(v: &Value) -> Vec<JastGame> {
    let s = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let names = |v: &Value| v.as_array().into_iter().flatten().filter_map(|c| s(&c["name"])).collect::<Vec<_>>();
    let join = |v: Vec<String>| (!v.is_empty()).then(|| v.join(", "));
    v.as_array()
        .into_iter()
        .flatten()
        // Games only: no soundtracks, merchandise or demos.
        .filter(|p| p["mainTaxon"]["code"].as_str().is_none_or(|c| c == "games"))
        .filter_map(|p| {
            let sku = s(&p["sku"])?;
            if sku.to_uppercase().ends_with("-DEMO") {
                return None;
            }
            let title = s(&p["name"]).or_else(|| s(&p["translations"]["en_US"]["name"]))?;
            let date = s(&p["originalReleaseDate"]).or_else(|| s(&p["releaseDate"])).map(|d| d.chars().take(10).collect::<String>());
            let description = s(&p["description"]).map(|d| strip_html(&d)).filter(|d| !d.trim().is_empty()).or_else(|| s(&p["shortDescription"]));
            let reviewed = p["reviews"].as_array().is_some_and(|r| !r.is_empty());
            let score = p["averageRating"].as_f64().filter(|_| reviewed).map(|r| (r * 20.0).round() as i64);
            let tags = p["productTaxons"].as_array().into_iter().flatten().filter_map(|t| {
                let code = t["taxon"]["code"].as_str().unwrap_or("");
                s(&t["taxon"]["name"]).filter(|_| !NOT_TAGS.contains(&code))
            });
            let vn = p["productTaxons"].as_array().into_iter().flatten().any(|t| t["taxon"]["code"] == "visual_novel");
            let studio = names(&p["studios"]);
            Some(JastGame {
                code: s(&p["code"]).unwrap_or_else(|| sku.to_lowercase()),
                art: art(&p["images"]),
                year: date.as_deref().and_then(|d| d.get(..4)?.parse().ok()),
                studio: studio.join(", "),
                adult: p["matureContentFlag"].as_bool() == Some(true),
                details: VnDetails {
                    title,
                    meta: Metadata {
                        description,
                        developer: join(studio),
                        publisher: join(names(&p["publishers"])),
                        release_date: date,
                        genres: vn.then(|| "Visual Novel".into()),
                        community_score: score,
                        ..Default::default()
                    },
                    tags: tags.collect(),
                },
                sku,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_products() {
        let v = serde_json::json!([
            {"sku": "MU001", "name": "Made-up Novel", "originalReleaseDate": "2016-03-31 00:00:00", "releaseDate": "2017-01-01 00:00:00",
             "description": "<p>A <b>made-up</b> story.</p>", "shortDescription": "Short.",
             "studios": [{"name": "Some Studio"}], "publishers": [{"name": "Some Publisher"}],
             "productTaxons": [{"taxon": {"code": "drama", "name": "Drama"}}, {"taxon": {"code": "sfw", "name": "SFW"}},
                {"taxon": {"code": "visual_novel", "name": "Visual Novel"}}, {"taxon": {"code": "english", "name": "English"}}],
             "mainTaxon": {"code": "games"}, "averageRating": 4.5, "reviews": [{"displayName": "x"}], "matureContentFlag": false,
             "code": "mu001", "images": [{"type": "PRODUCT_BACKGROUND", "path": "aa/bg.jpg"}, {"type": "PRODUCT_LIBRARY_CAPSULE", "path": "bb/cap.jpg"},
                {"type": "PRODUCT_MAIN_CAPSULE", "path": "cc/main.jpg"}, {"type": "", "path": "cc/main.jpg"}, {"type": "", "path": "dd/1.jpg"},
                {"type": "", "path": "ee/2.png", "matureContent": true}, {"type": "", "path": "ff/1.jpg"}, {"type": "", "path": "11/bg.jpg"}]},
            {"sku": "MU001-DEMO", "name": "Made-up Novel - Demo", "mainTaxon": {"code": "games"}},
            {"sku": "MU-OST", "name": "Made-up Novel Soundtrack", "mainTaxon": {"code": "music"}},
            {"sku": "MU002", "name": "Another One", "averageRating": 0, "reviews": [], "matureContentFlag": true}
        ]);
        let g = parse(&v);
        assert_eq!(g.iter().map(|g| g.sku.as_str()).collect::<Vec<_>>(), ["MU001", "MU002"]);
        let m = &g[0].details.meta;
        assert_eq!(m.description.as_deref(), Some("A **made-up** story."));
        assert_eq!((m.developer.as_deref(), m.publisher.as_deref()), (Some("Some Studio"), Some("Some Publisher")));
        assert_eq!((m.release_date.as_deref(), g[0].year), (Some("2016-03-31"), Some(2016)));
        assert_eq!(m.community_score, Some(90));
        assert_eq!(g[0].details.tags, ["Drama"]);
        assert_eq!((m.genres.as_deref(), g[1].details.meta.genres.as_deref()), (Some("Visual Novel"), None));
        assert!(!g[0].adult && g[1].adult);
        assert_eq!(g[1].details.meta.community_score, None, "no reviews");
        let img = |p: &str| format!("{IMAGES}{p}");
        let a = &g[0].art;
        assert_eq!((a.cover.clone(), a.banner.clone()), (Some(img("bb/cap.jpg")), Some(img("aa/bg.jpg"))));
        assert_eq!((a.shots.clone(), a.mature), (vec![img("dd/1.jpg"), img("ee/2.png")], 1));
        assert_eq!((g[0].code.as_str(), g[1].code.as_str(), g[1].art.clone()), ("mu001", "mu002", Art::default()));
    }

    /// `cargo test -p gamut-core --lib -- --ignored jast_live --nocapture` (network).
    #[test]
    #[ignore]
    fn jast_live() {
        for g in search("Steins").unwrap() {
            println!("{} {} {:?} {:?} {:?} {:?}", g.sku, g.details.title, g.year, g.details.meta.developer, g.details.tags, g.art);
        }
        let one = product("sg001").unwrap().unwrap();
        assert!(one.art.cover.is_some() && !one.art.shots.is_empty());
    }
}
