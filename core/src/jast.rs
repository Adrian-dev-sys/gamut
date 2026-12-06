//! JAST Store (formerly JAST USA, visual novels): its public shop API, no account. A search already returns full details.
use crate::model::Metadata;
use crate::scrape::strip_html;
use crate::vndb::VnDetails;
use anyhow::Result;
use serde_json::Value;

const API: &str = "https://app.jaststore.com/api/v2/shop/products";

#[derive(Debug, Clone)]
pub struct JastGame {
    pub sku: String,
    pub year: Option<i32>,
    pub studio: String,
    /// Marked as mature content by the store.
    pub adult: bool,
    pub details: VnDetails,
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
             "mainTaxon": {"code": "games"}, "averageRating": 4.5, "reviews": [{"displayName": "x"}], "matureContentFlag": false},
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
    }

    /// `cargo test -p gamut-core --lib -- --ignored jast_live --nocapture` (network).
    #[test]
    #[ignore]
    fn jast_live() {
        for g in search("Steins").unwrap() {
            println!("{} {} {:?} {:?} {:?}", g.sku, g.details.title, g.year, g.details.meta.developer, g.details.tags);
        }
    }
}
