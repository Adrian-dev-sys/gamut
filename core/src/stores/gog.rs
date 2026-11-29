//! GOG: installed games from the registry (+ each game's goggame-<id>.info), owned games from GOG Galaxy's database.
use super::StoreGame;
use crate::achievements::{Achievement, Fetched};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn scan() -> Result<Vec<StoreGame>> {
    let mut games: HashMap<String, StoreGame> = HashMap::new();
    match owned() {
        Ok(v) => games.extend(v.into_iter().map(|(id, name)| (id.clone(), StoreGame { id, name, ..Default::default() }))),
        Err(e) => log::info!("GOG Galaxy library not read: {e:#}"),
    }
    for g in installed() {
        let e = games.entry(g.id.clone()).or_default();
        let name = if e.name.is_empty() { g.name.clone() } else { e.name.clone() };
        *e = StoreGame { name, ..g };
    }
    let mut v: Vec<StoreGame> = games.into_values().collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(v)
}

/// Galaxy's database (C:\ProgramData\GOG.com\Galaxy\storage\galaxy-2.0.db).
fn galaxy_db() -> PathBuf {
    let pd = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    pd.join(r"GOG.com\Galaxy\storage\galaxy-2.0.db")
}

/// Runs `read` on a copy of Galaxy's database.
fn with_galaxy<T>(read: impl FnOnce(&rusqlite::Connection) -> Result<T>) -> Result<T> {
    // Two threads can read it at once.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let db = galaxy_db();
    if !db.exists() {
        anyhow::bail!("GOG Galaxy isn't installed");
    }
    // Galaxy keeps it open (WAL): read a copy, with its -wal and -shm, never the live file.
    let tmp = std::env::temp_dir().join(format!("gamut-gog-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&tmp)?;
    let copy = tmp.join("galaxy.db");
    let r = (|| {
        std::fs::copy(&db, &copy).context("copying Galaxy's database")?;
        for ext in ["-wal", "-shm"] {
            let src = PathBuf::from(format!("{}{ext}", db.display()));
            if src.exists() {
                std::fs::copy(&src, format!("{}{ext}", copy.display()))?;
            }
        }
        read(&rusqlite::Connection::open(&copy)?)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// (id, title) of owned games: no DLCs, packs or duplicates Galaxy hides from the library.
fn owned() -> Result<Vec<(String, String)>> {
    with_galaxy(|c| {
        let mut st = c.prepare(
            "SELECT DISTINCT substr(l.releaseKey, 5), json_extract(p.value, '$.title')
             FROM LibraryReleases l
             JOIN ReleaseProperties rp ON rp.releaseKey = l.releaseKey
             JOIN GamePieces p ON p.releaseKey = l.releaseKey
             JOIN GamePieceTypes t ON t.id = p.gamePieceTypeId AND t.type = 'title'
             WHERE l.releaseKey LIKE 'gog\\_%' ESCAPE '\\' AND rp.isDlc = 0 AND rp.isVisibleInLibrary = 1",
        )?;
        let v = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?
            .filter_map(|r| r.ok())
            .filter_map(|(id, t)| Some((id, t.filter(|t| !t.trim().is_empty())?)))
            .collect::<Vec<_>>();
        Ok(v)
    })
}

/// Owned DLC by base game id. Galaxy lists every DLC of a game; only those in the library are owned.
pub fn dlc() -> Result<HashMap<String, Vec<crate::dlc::Dlc>>> {
    with_galaxy(read_dlc)
}

fn read_dlc(c: &rusqlite::Connection) -> Result<HashMap<String, Vec<crate::dlc::Dlc>>> {
    let mut st = c.prepare(
        "WITH piece AS (SELECT p.releaseKey, t.type, p.value FROM GamePieces p JOIN GamePieceTypes t ON t.id = p.gamePieceTypeId
                        WHERE p.releaseKey LIKE 'gog\\_%' ESCAPE '\\' AND json_valid(p.value))
         SELECT DISTINCT substr(b.releaseKey, 5), substr(d.value, 5), json_extract(n.value, '$.title'), json_extract(i.value, '$.squareIcon')
         FROM piece b JOIN json_each(b.value, '$.dlcs') d
         JOIN LibraryReleases l ON l.releaseKey = d.value
         JOIN piece n ON n.releaseKey = d.value AND n.type = 'title'
         LEFT JOIN piece i ON i.releaseKey = d.value AND i.type = 'originalImages'
         WHERE b.type = 'dlcs'",
    )?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get::<_, Option<String>>(2)?, r.get(3)?)))?;
    let mut out: HashMap<String, Vec<crate::dlc::Dlc>> = HashMap::new();
    for r in rows {
        let (game, id, name, image) = r?;
        let v = out.entry(game).or_default();
        if let Some(name) = name.filter(|_| v.iter().all(|d| d.id != id)) {
            v.push(crate::dlc::Dlc { id, name, image, url: None });
        }
    }
    Ok(out)
}

/// What Galaxy has saved about one game's achievements.
#[derive(Debug, Default)]
pub struct GameAchievements {
    /// How many it has, when Galaxy knows.
    count: Option<i64>,
    items: Vec<Achievement>,
}

impl GameAchievements {
    pub fn stamp(&self) -> Option<String> {
        match self.count {
            Some(0) => Some("0".into()),
            _ if self.items.is_empty() => None,
            _ => Some(format!("{}/{}", self.items.iter().filter(|a| a.unlocked > 0).count(), self.items.len())),
        }
    }

    pub fn fetched(&self) -> Result<Fetched> {
        match self.count {
            _ if !self.items.is_empty() => Ok(Fetched::List { items: self.items.clone(), full: true }),
            Some(0) => Ok(Fetched::None),
            _ => anyhow::bail!("GOG Galaxy hasn't loaded them yet; open the game's page in Galaxy, then come back"),
        }
    }
}

/// Achievements by game id, as of Galaxy's last sync.
pub fn achievements() -> Result<HashMap<String, GameAchievements>> {
    with_galaxy(read_achievements)
}

fn read_achievements(c: &rusqlite::Connection) -> Result<HashMap<String, GameAchievements>> {
    use rusqlite::types::Value;
    let mut out: HashMap<String, GameAchievements> = HashMap::new();
    let mut st = c.prepare(
        "SELECT substr(p.releaseKey, 5), json_extract(p.value, '$.all') FROM GamePieces p
         JOIN GamePieceTypes t ON t.id = p.gamePieceTypeId AND t.type = 'myAchievementsCount'
         WHERE p.releaseKey LIKE 'gog\\_%' ESCAPE '\\' AND json_valid(p.value)",
    )?;
    for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))? {
        let (id, n) = r?;
        out.entry(id).or_default().count = n;
    }
    // Galaxy's language isn't always English; texts without a translation are English too. The best comes last.
    let mut st = c.prepare(
        "SELECT l.gameReleaseKey, l.apikey, l.name, l.description FROM LocalizedAchievements l
         LEFT JOIN Languages g ON g.id = l.languageId ORDER BY COALESCE(g.code = 'en-US', 0), l.isLocalized DESC",
    )?;
    let rows = st.query_map([], |r| {
        Ok(((r.get::<_, String>(0)?, r.get::<_, String>(1)?), (r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?)))
    })?;
    let mut names: HashMap<_, _> = rows.collect::<rusqlite::Result<_>>()?;
    // With several GOG accounts, any account's unlock counts (like owned games). The unlock's own row gives the time.
    let mut st = c.prepare(
        "SELECT a.gameReleaseKey, a.apikey, a.imageUnlockedUrl, a.imageLockedUrl, a.isVisible, a.rarity, u.got, u.unlockTime
         FROM Achievements a
         JOIN (SELECT gameReleaseKey, apikey, MAX(isUnlocked) AS got, unlockTime FROM UserAchievements GROUP BY 1, 2) u
           ON u.gameReleaseKey = a.gameReleaseKey AND u.apikey = a.apikey
         WHERE a.gameReleaseKey LIKE 'gog\\_%' ESCAPE '\\' ORDER BY a.rowid",
    )?;
    let rows = st.query_map([], |r| {
        let release: String = r.get(0)?;
        let key: String = r.get(1)?;
        let time = match r.get::<_, Value>(7)? {
            Value::Integer(t) => t.max(1),
            Value::Text(t) => t.parse::<i64>().map_or_else(|_| super::achievements::unlocked_at(Some(&t)), |t| t.max(1)),
            _ => 1,
        };
        let a = Achievement {
            icon: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            icon_locked: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            hidden: r.get::<_, Option<bool>>(4)? == Some(false),
            percent: r.get::<_, Option<f64>>(5)?.map(|p| p as f32),
            unlocked: if r.get::<_, Option<bool>>(6)? == Some(true) { time } else { 0 },
            key,
            ..Default::default()
        };
        Ok((release, a))
    })?;
    for r in rows {
        let (release, mut a) = r?;
        let (name, desc) = names.remove(&(release.clone(), a.key.clone())).unwrap_or_default();
        a.name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| a.key.clone());
        a.description = desc.unwrap_or_default();
        out.entry(release[4..].to_string()).or_default().items.push(a);
    }
    // Fewer unlock states than achievements: the rest would wrongly look locked or be missing.
    for g in out.values_mut() {
        if g.count.is_some_and(|n| n > g.items.len() as i64) {
            g.items.clear();
        }
    }
    Ok(out)
}

/// Installed games GOG's installers registered (Galaxy or offline installers); DLCs skipped.
#[cfg(windows)]
pub fn installed() -> Vec<StoreGame> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY};
    let Ok(root) = winreg::RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(r"SOFTWARE\GOG.com\Games", KEY_READ | KEY_WOW64_32KEY) else {
        return Vec::new();
    };
    let mut v = Vec::new();
    for sub in root.enum_keys().flatten() {
        let Ok(k) = root.open_subkey(&sub) else { continue };
        let get = |n: &str| k.get_value::<String, _>(n).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if get("dependsOn").is_some() {
            continue;
        }
        let (Some(id), Some(dir)) = (get("gameID").or(Some(sub.clone())), get("path")) else { continue };
        let dir = PathBuf::from(dir.trim_matches('"'));
        if !dir.is_dir() {
            continue;
        }
        let (exe, args, wd) = match play_task(&dir, &id) {
            Some(t) => (Some(t.0), t.1, t.2),
            None => (get("exe").filter(|e| Path::new(e).is_file()), get("launchParam"), get("workingDir")),
        };
        let name = get("gameName").unwrap_or_else(|| id.clone());
        v.push(StoreGame { id, name, installed: exe.is_some(), install_dir: Some(dir.display().to_string()), exe, args, work_dir: wd, ..Default::default() });
    }
    v
}

#[cfg(not(windows))]
pub fn installed() -> Vec<StoreGame> {
    Vec::new()
}

/// The primary play task from goggame-<id>.info: (exe, arguments, working folder), all absolute.
fn play_task(dir: &Path, id: &str) -> Option<(String, Option<String>, Option<String>)> {
    let text = std::fs::read_to_string(dir.join(format!("goggame-{id}.info"))).ok()?;
    parse_task(dir, &text)
}

fn parse_task(dir: &Path, info: &str) -> Option<(String, Option<String>, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(info).ok()?;
    let tasks = v["playTasks"].as_array()?;
    let file = |t: &&serde_json::Value| t["type"] == "FileTask" && t["path"].as_str().is_some_and(|p| !p.is_empty());
    let t = tasks.iter().filter(file).find(|t| t["isPrimary"] == true).or_else(|| tasks.iter().find(file))?;
    let exe = dir.join(t["path"].as_str()?);
    let args = t["arguments"].as_str().map(str::trim).filter(|a| !a.is_empty()).map(String::from);
    let wd = t["workingDir"].as_str().filter(|w| !w.is_empty()).map(|w| dir.join(w).display().to_string());
    Some((exe.display().to_string(), args, wd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_task() {
        let info = r#"{"playTasks":[
            {"category":"game","isHidden":true,"path":"bin\\game.exe","type":"FileTask"},
            {"category":"launcher","isPrimary":true,"path":"launcher.exe","arguments":" -x ","workingDir":"bin","type":"FileTask"},
            {"isPrimary":true,"link":"https://x","type":"URLTask"}]}"#;
        let (exe, args, wd) = parse_task(Path::new(r"D:\G"), info).unwrap();
        assert_eq!((exe.as_str(), args.as_deref(), wd.as_deref()), (r"D:\G\launcher.exe", Some("-x"), Some(r"D:\G\bin")));
        assert!(parse_task(Path::new(r"D:\G"), r#"{"playTasks":[]}"#).is_none());
    }

    /// Prints what this PC's GOG has: `cargo test -p gamut-core -- --ignored gog_local --nocapture`
    #[test]
    #[ignore]
    fn gog_local() {
        for g in scan().unwrap() {
            println!("{g:?}");
        }
    }
}

#[cfg(test)]
mod achievement_tests {
    use super::*;

    #[test]
    fn reads_owned_dlc() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE GamePieceTypes (id, type); CREATE TABLE GamePieces (releaseKey, gamePieceTypeId, value);
             CREATE TABLE LibraryReleases (id, userId, releaseKey);
             INSERT INTO GamePieceTypes VALUES (1, 'dlcs'), (2, 'title'), (3, 'originalImages');
             INSERT INTO GamePieces VALUES ('gog_1', 1, '{\"dlcs\":[\"gog_2\",\"gog_3\"]}'), ('gog_4', 1, '{\"dlcs\":null}'), ('gog_5', 1, 'oops'),
                 ('gog_2', 2, '{\"title\":\"Expansion\"}'), ('gog_3', 2, '{\"title\":\"Not owned\"}'), ('gog_2', 3, '{\"squareIcon\":\"https://i\"}');
             INSERT INTO LibraryReleases VALUES (1, 7, 'gog_1'), (2, 7, 'gog_2'), (3, 8, 'gog_2');",
        )
        .unwrap();
        let m = read_dlc(&c).unwrap();
        let dlc = crate::dlc::Dlc { id: "2".into(), name: "Expansion".into(), image: Some("https://i".into()), url: None };
        assert_eq!(m, HashMap::from([("1".to_string(), vec![dlc])]));
    }

    #[test]
    fn reads_galaxy_achievements() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE GamePieceTypes (id, type); CREATE TABLE GamePieces (releaseKey, gamePieceTypeId, value);
             CREATE TABLE Languages (id, name, code);
             CREATE TABLE LocalizedAchievements (gameReleaseKey, apikey, name, description, languageId, isLocalized);
             CREATE TABLE Achievements (gameReleaseKey, apikey, backendId, imageUnlockedUrl, imageLockedUrl, isVisible, rarity, raritySlug);
             CREATE TABLE UserAchievements (gameReleaseKey, userId, apikey, unlockTime, isUnlocked);
             INSERT INTO GamePieceTypes VALUES (1, 'myAchievementsCount');
             INSERT INTO GamePieces VALUES ('gog_1', 1, '{\"all\":3}'), ('gog_2', 1, '{\"all\":0}'), ('gog_3', 1, '{\"all\":2}'),
                 ('gog_4', 1, '{\"all\":null}'), ('steam_1', 1, '{\"all\":5}');
             INSERT INTO Languages VALUES (12, 'German', 'de-DE'), (16, 'English', 'en-US');
             INSERT INTO LocalizedAchievements VALUES ('gog_1', 'a', 'English', 'Do it', 16, 0), ('gog_1', 'a', 'Deutsch', '', 12, 1),
                 ('gog_1', 'b', 'Only German', NULL, 12, 1);
             INSERT INTO Achievements VALUES ('gog_1', 'a', 1, 'https://u', 'https://l', 1, 12.5, 'rare'),
                 ('gog_1', 'b', 2, NULL, NULL, 0, NULL, NULL), ('gog_1', 'c', 3, NULL, NULL, 1, 1.0, NULL),
                 ('gog_3', 'a', 4, NULL, NULL, 1, 1.0, NULL), ('gog_3', 'b', 5, NULL, NULL, 1, 1.0, NULL);
             INSERT INTO UserAchievements VALUES ('gog_1', 7, 'a', '2020-01-02 03:04:05', 1), ('gog_1', 8, 'a', NULL, 0),
                 ('gog_1', 7, 'b', 1577934245, 1), ('gog_1', 7, 'c', NULL, 0), ('gog_3', 7, 'a', NULL, 0);",
        )
        .unwrap();
        let m = read_achievements(&c).unwrap();
        let Ok(Fetched::List { items, full: true }) = m["1"].fetched() else { panic!() };
        let got: Vec<_> = items.iter().map(|a| (a.name.as_str(), a.unlocked, a.hidden, a.percent)).collect();
        assert_eq!(got, [("English", 1577934245, false, Some(12.5)), ("Only German", 1577934245, true, None), ("c", 0, false, Some(1.0))]);
        assert_eq!(m["1"].stamp().as_deref(), Some("2/3"));
        assert!(matches!(m["2"].fetched(), Ok(Fetched::None)) && m["2"].stamp().is_some());
        // Incomplete or unknown isn't "none".
        for id in ["3", "4"] {
            assert!(m[id].fetched().is_err() && m[id].stamp().is_none());
        }
        assert_eq!(m.len(), 4);
    }
}
