//! Achievement progress ("45 / 100 kills") from Steam's local stats cache in `appcache\stats`: the schema ties an
//! achievement to a stat and a range, the user's file holds the stat's value. Only some games have this.
use crate::bkv::{Kv, Val};
use std::collections::HashMap;
use std::path::Path;

/// One achievement's progress, from 0 to `max`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub value: f32,
    pub max: f32,
}

/// Progress by achievement api name, for the Steam account that played `appid` last on this PC.
pub fn progress(steam: &Path, appid: u32) -> HashMap<String, Progress> {
    let dir = steam.join(r"appcache\stats");
    let Ok(schema) = std::fs::read(dir.join(format!("UserGameStatsSchema_{appid}.bin"))) else { return HashMap::new() };
    let suffix = format!("_{appid}.bin");
    let user = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("UserGameStats_") && n.ends_with(&suffix)))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .and_then(|e| std::fs::read(e.path()).ok());
    user.map(|u| read(&schema, &u)).unwrap_or_default()
}

#[derive(Default)]
struct Bit {
    name: String,
    min: Option<f32>,
    max: Option<f32>,
    stat: Option<String>,
    by_value: bool,
}

#[derive(Default)]
struct Stat {
    id: Option<u32>,
    name: String,
    float: bool,
}

fn read(schema: &[u8], user: &[u8]) -> HashMap<String, Progress> {
    let txt = |v: &Val| v.text().unwrap_or_default();
    let (mut bits, mut stats) = (HashMap::<(Vec<u8>, Vec<u8>), Bit>::new(), HashMap::<Vec<u8>, Stat>::new());
    let _ = Kv::plain(schema).walk(&mut |path, k, v| {
        // [appid, "stats", stat, ...]
        if path.len() < 3 || path[1] != b"stats" {
            return;
        }
        let stat = path[2].to_vec();
        if path.len() == 3 {
            let s = stats.entry(stat.clone()).or_default();
            match k {
                b"name" => s.name = txt(&v),
                b"id" => s.id = v.id(),
                b"type_int" => s.float |= v.id() == Some(2),
                b"type" => s.float |= matches!(txt(&v).as_str(), "FLOAT" | "2"),
                _ => {}
            }
            return;
        }
        if path.len() < 5 || path[3] != b"bits" {
            return;
        }
        let b = bits.entry((stat, path[4].to_vec())).or_default();
        match (&path[5..], k) {
            ([], b"name") => b.name = txt(&v),
            ([p], b"min_val") if *p == b"progress" => b.min = v.num(),
            ([p], b"max_val") if *p == b"progress" => b.max = v.num(),
            ([p, q], b"operation") if *p == b"progress" && *q == b"value" => b.by_value = txt(&v) == "statvalue",
            ([p, q], b"operand1") if *p == b"progress" && *q == b"value" => b.stat = Some(txt(&v)),
            _ => {}
        }
    });
    let mut data = HashMap::<u32, i32>::new();
    let _ = Kv::plain(user).walk(&mut |path, k, v| {
        if let ([c, id], b"data", Val::Int(n)) = (path, k, &v) {
            if *c == b"cache" {
                if let Some(id) = std::str::from_utf8(id).ok().and_then(|s| s.parse().ok()) {
                    data.insert(id, *n);
                }
            }
        }
    });
    let by_name: HashMap<&str, (u32, bool)> = stats
        .iter()
        .filter_map(|(key, s)| Some((s.name.as_str(), (s.id.or_else(|| std::str::from_utf8(key).ok()?.parse().ok())?, s.float))))
        .collect();
    bits.into_values()
        .filter(|b| b.by_value && !b.name.is_empty())
        .filter_map(|b| {
            let (id, float) = *by_name.get(b.stat.as_deref()?)?;
            let raw = data.get(&id).copied().unwrap_or(0);
            let value = if float { f32::from_bits(raw as u32) } else { raw as f32 };
            let (min, max) = (b.min.unwrap_or(0.0), b.max?);
            (max > min && value.is_finite()).then(|| (b.name, Progress { value: (value - min).clamp(0.0, max - min), max: max - min }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Binary KeyValues writer for the tests.
    enum N<'a> {
        S(&'a str, Vec<N<'a>>),
        T(&'a str, &'a str),
        I(&'a str, i32),
    }

    fn bytes(nodes: &[N]) -> Vec<u8> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                N::S(k, kids) => {
                    out.push(0);
                    out.extend(k.as_bytes());
                    out.push(0);
                    out.extend(bytes(kids));
                }
                N::T(k, v) => {
                    out.push(1);
                    out.extend(k.as_bytes());
                    out.push(0);
                    out.extend(v.as_bytes());
                    out.push(0);
                }
                N::I(k, v) => {
                    out.push(2);
                    out.extend(k.as_bytes());
                    out.push(0);
                    out.extend(v.to_le_bytes());
                }
            }
        }
        out.push(8);
        out
    }

    #[test]
    fn reads_progress_from_stats() {
        use N::*;
        let progress = |stat: &'static str, max: &'static str| S("progress", vec![T("min_val", "0"), T("max_val", max), S("value", vec![T("operation", "statvalue"), T("operand1", stat)])]);
        let schema = bytes(&[S(
            "1",
            vec![S(
                "stats",
                vec![
                    S("1", vec![T("type", "4"), S("bits", vec![S("0", vec![T("name", "KILLS"), progress("kills_stat", "100")]), S("1", vec![T("name", "PLAIN")]), S("2", vec![T("name", "MILES"), progress("miles_stat", "10")])])]),
                    S("3", vec![T("type", "INT"), T("name", "kills_stat"), T("id", "3")]),
                    S("4", vec![T("type", "FLOAT"), I("type_int", 2), T("name", "miles_stat")]),
                ],
            )],
        )]);
        let user = bytes(&[S("cache", vec![I("crc", 1), S("1", vec![I("data", 1)]), S("3", vec![I("data", 45)]), S("4", vec![I("data", 12.5f32.to_bits() as i32)])])]);
        let p = read(&schema, &user);
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(p["KILLS"], Progress { value: 45.0, max: 100.0 });
        assert_eq!(p["MILES"], Progress { value: 10.0, max: 10.0 }, "capped at the top");
    }
}
