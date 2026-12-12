use std::sync::OnceLock;
use std::time::Duration;

/// Shared HTTP agent (connection pooling, timeouts).
pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent("gamut/0.1")
            // Also for redirects: nothing Gamut fetches needs plain HTTP.
            .https_only(true)
            .build()
            .into()
    })
}

/// Minimum gap between requests to each host, so we stay well inside public rate limits.
fn min_gap(host: &str) -> Duration {
    match host {
        // Undocumented ~200 req / 5 min limit on the store API.
        "store.steampowered.com" => Duration::from_millis(1600),
        "api.steampowered.com" => Duration::from_millis(1000),
        "www.steamgriddb.com" => Duration::from_millis(300),
        // 200 requests per 5 minutes.
        "api.vndb.org" => Duration::from_millis(1500),
        // Rate limited, number undocumented.
        "retroachievements.org" => Duration::from_millis(700),
        // Achievement passes make hundreds of requests.
        "achievements.xboxlive.com" | "m.np.playstation.com" => Duration::from_millis(400),
        // EA's unofficial API: playtime takes a request per game.
        "service-aggregation-layer.juno.ea.com" => Duration::from_millis(500),
        // 4 requests per second.
        "api.igdb.com" => Duration::from_millis(300),
        // Unofficial / community sites: be gentle.
        "howlongtobeat.com" | "www.pcgamingwiki.com" => Duration::from_millis(1200),
        "www.dlsite.com" => Duration::from_millis(1000),
        // CDNs (Steam images, SteamGridDB image hosting).
        _ => Duration::from_millis(100),
    }
}

/// Blocks until `url`'s host may be contacted again; shared by all threads.
pub fn throttle(url: &str) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;
    static NEXT: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("").to_string();
    let wait = {
        let mut guard = NEXT.lock().unwrap();
        let map = guard.get_or_insert_with(HashMap::new);
        let now = Instant::now();
        let slot = map.get(&host).copied().filter(|t| *t > now).unwrap_or(now);
        map.insert(host.clone(), slot + min_gap(&host));
        slot - now
    };
    if !wait.is_zero() {
        std::thread::sleep(wait);
    }
}

/// `http://` addresses (some APIs still list them) as `https://`.
pub fn secure(url: &str) -> std::borrow::Cow<'_, str> {
    match url.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("http://") => format!("https://{}", &url[7..]).into(),
        _ => url.into(),
    }
}

pub fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> anyhow::Result<T> {
    let url = secure(url);
    throttle(&url);
    Ok(agent().get(&*url).call()?.body_mut().read_json()?)
}

/// A big download (up to 256 MB, 10 minutes): ReShade's setup, NVIDIA's DLSS files.
pub fn get_large(url: &str) -> anyhow::Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent("gamut/0.1")
        .https_only(true)
        .build()
        .into();
    Ok(agent.get(url).call()?.body_mut().with_config().limit(256 * 1024 * 1024).read_to_vec()?)
}

pub fn get_bytes(url: &str) -> anyhow::Result<Vec<u8>> {
    let url = secure(url);
    throttle(&url);
    Ok(agent()
        .get(&*url)
        .call()?
        .body_mut()
        .with_config()
        .limit(30 * 1024 * 1024)
        .read_to_vec()?)
}

pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// True for HTTP 403/404, i.e. "this resource doesn't exist" rather than a transient failure.
pub fn is_missing(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<ureq::Error>(), Some(ureq::Error::StatusCode(403 | 404)))
}

/// Steam's newer community images (achievement icons) are only on its shared CDN, though its API still gives the old
/// address: the same file there.
pub fn steam_image_alt(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let (host, path) = rest.split_once('/')?;
    let tail = path.strip_prefix("steamcommunity/public/images/apps/")?;
    let steam = host.eq_ignore_ascii_case("steamcdn-a.akamaihd.net") || host.to_ascii_lowercase().ends_with(".steamstatic.com");
    (steam && !host.eq_ignore_ascii_case("shared.akamai.steamstatic.com")).then(|| format!("https://shared.akamai.steamstatic.com/community_assets/images/apps/{tail}"))
}

/// A GET of an image (not throttled), trying Steam's shared CDN when an old community image address is missing.
pub fn call_image(url: &str) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    match (agent().get(url).call(), steam_image_alt(url)) {
        (Err(ureq::Error::StatusCode(403 | 404)), Some(alt)) => agent().get(&alt).call(),
        (r, _) => r,
    }
}

/// `get_bytes`, trying Steam's shared CDN when an old community image address is missing.
pub fn get_image(url: &str) -> anyhow::Result<Vec<u8>> {
    match get_bytes(url) {
        Err(e) if is_missing(&e) => match steam_image_alt(url) {
            Some(alt) => get_bytes(&alt),
            None => Err(e),
        },
        r => r,
    }
}

/// Like `get_bytes`, but a missing resource is `Ok(None)`; network errors stay errors.
pub fn get_bytes_opt(url: &str) -> anyhow::Result<Option<Vec<u8>>> {
    match get_bytes(url) {
        Ok(b) => Ok(Some(b)),
        Err(e) if is_missing(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_steam_icon_addresses_have_a_shared_cdn_twin() {
        let old = "https://steamcdn-a.akamaihd.net/steamcommunity/public/images/apps/10/abc.jpg";
        assert_eq!(steam_image_alt(old).as_deref(), Some("https://shared.akamai.steamstatic.com/community_assets/images/apps/10/abc.jpg"));
        assert!(steam_image_alt("https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/10/abc.jpg").is_some());
        assert_eq!(steam_image_alt("https://evil.example/steamcommunity/public/images/apps/10/abc.jpg"), None);
        assert_eq!(steam_image_alt("https://steamcdn-a.akamaihd.net/other/abc.jpg"), None);
    }

    #[test]
    fn plain_http_is_upgraded_or_refused() {
        assert_eq!(secure("http://a.test/x"), "https://a.test/x");
        assert_eq!(secure("HTTP://a.test/x"), "https://a.test/x");
        assert_eq!(secure("https://a.test/x"), "https://a.test/x");
        // Refused before any connection is made.
        let e = agent().get("http://127.0.0.1:9/").call().unwrap_err();
        assert!(matches!(e, ureq::Error::RequireHttpsOnly(_)), "{e}");
    }
}
