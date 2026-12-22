use crate::achievements::{Achievement, Fetched, Progress, State as AchState, RARITY, TROPHIES};
use crate::model::{state, Collection, Game, Metadata, Rule, Source};
use crate::versions::Groups;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// SQLite-backed game library. Each thread opens its own handle (rollback journal).
pub struct Library {
    pub(crate) conn: Connection,
}

/// Drops groups with fewer than two games.
const PRUNE_VERSIONS: &str = "DELETE FROM versions WHERE grp IN (SELECT grp FROM versions GROUP BY grp HAVING COUNT(*) < 2)";

const COLS: &str = "id, source, source_id, name, installed, install_dir, exe, args, work_dir, \
    playtime_min, last_played, description, developer, publisher, release_date, genres, \
    has_cover, has_hero, cover_state, meta_state, favorite, hidden, added, \
    playnite_id, platform, store, completion, play_count, critic_score, community_score, tags, series, specialk, reshade, auto_hdr, ra_id, \
    sort_name, user_score, notes, links, actions, script_before, script_after, install_size, save_dir, display,     manual, age_rating, region, features, dlss";

/// A game whose achievements come from a store (`Library::store_achievement_games`).
#[derive(Debug, Clone, PartialEq)]
pub struct StoreAch {
    pub game: i64,
    pub store: crate::stores::Store,
    /// Its ids there: usually one, more for several editions or regions.
    pub store_ids: Vec<String>,
    pub stamp: Option<String>,
}

const ACH_COLS: &str = "key, name, description, icon, icon_locked, hidden, unlocked, percent, points, trophy";

/// Columns added after the first release: (name, SQL type).
const ADDED_COLS: [(&str, &str); 28] = [
    ("playnite_id", "TEXT"),
    ("platform", "TEXT"),
    ("store", "TEXT"),
    ("completion", "TEXT"),
    ("play_count", "INTEGER NOT NULL DEFAULT 0"),
    ("critic_score", "INTEGER"),
    ("community_score", "INTEGER"),
    ("tags", "TEXT"),
    ("series", "TEXT"),
    ("specialk", "INTEGER"),
    ("reshade", "INTEGER"),
    ("auto_hdr", "INTEGER NOT NULL DEFAULT 0"),
    ("ra_id", "INTEGER"),
    ("sort_name", "TEXT"),
    ("user_score", "INTEGER"),
    ("notes", "TEXT"),
    ("links", "TEXT"),
    ("actions", "TEXT"),
    ("script_before", "TEXT"),
    ("script_after", "TEXT"),
    ("install_size", "INTEGER"),
    ("save_dir", "TEXT"),
    ("display", "TEXT"),
    ("manual", "TEXT"),
    ("age_rating", "TEXT"),
    ("region", "TEXT"),
    ("features", "TEXT"),
    ("dlss", "INTEGER"),
];

/// A Steam app as seen by a scan (local manifest and/or owned-games API).
#[derive(Debug, Clone)]
pub struct SteamEntry {
    pub appid: u32,
    pub name: String,
    pub installed: bool,
    pub install_dir: Option<String>,
    /// Bytes on disk (from the app manifest).
    pub size: Option<i64>,
    pub playtime_min: Option<i64>,
    pub last_played: i64,
}

/// The newest status_log row now, so `quiet_bulk` can find the ones added after it.
fn last_status(c: &Connection) -> Result<i64> {
    Ok(c.query_row("SELECT COALESCE(MAX(rowid), 0) FROM status_log", [], |r| r.get(0))?)
}

/// Status changes an import made in bulk (more than 3 at once) aren't dated by it: marks them quiet.
fn quiet_bulk(c: &Connection, after: i64) -> Result<()> {
    let n: i64 = c.query_row("SELECT COUNT(*) FROM status_log WHERE rowid > ?1", [after], |r| r.get(0))?;
    if n > 3 {
        c.execute("UPDATE status_log SET quiet = 1 WHERE rowid > ?1", [after])?;
    }
    Ok(())
}

/// Renames Origin to EA App where it's a whole store name, tag or collection filter.
fn rename_origin(c: &Connection) -> Result<()> {
    c.execute("UPDATE games SET store = 'EA App' WHERE LOWER(TRIM(store)) IN ('origin', 'ea app', 'ea desktop')", [])?;
    let rows = |sql: &str| -> rusqlite::Result<Vec<(i64, String)>> {
        c.prepare(sql)?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    };
    for (id, tags) in rows("SELECT id, tags FROM games WHERE tags LIKE '%origin%' OR tags LIKE '%ea app%' OR tags LIKE '%ea desktop%'")? {
        if let Some(t) = crate::health::ea_tags(&tags) {
            c.execute("UPDATE games SET tags = ?2 WHERE id = ?1", params![id, t])?;
        }
    }
    for (id, json) in rows("SELECT id, rule FROM collections WHERE rule IS NOT NULL")? {
        let Ok(old) = serde_json::from_str::<Rule>(&json) else { continue };
        let mut rule = old.clone();
        for s in [&mut rule.store, &mut rule.tag].into_iter().chain(&mut rule.tags) {
            *s = crate::health::ea_name(s).to_string();
        }
        let mut seen = HashSet::new();
        rule.tags.retain(|t| seen.insert(t.clone()));
        if rule != old {
            c.execute("UPDATE collections SET rule = ?2 WHERE id = ?1", params![id, serde_json::to_string(&rule)?])?;
        }
    }
    Ok(())
}

/// Takes Steam's growth out of the sessions Gamut timed in the last 6 h or around Steam's last-played time,
/// so the same play isn't there twice. Returns the start of the first one.
fn take_timed(c: &Connection, game: i64, growth: i64, scan_at: i64, last_played: i64) -> rusqlite::Result<Option<i64>> {
    let rows: Vec<(i64, i64, i64)> = c
        .prepare("SELECT rowid, start, minutes FROM sessions WHERE game_id = ?1 AND kind = 0
                  AND (start + minutes * 60 >= ?2 OR ?3 BETWEEN start - 900 AND start + minutes * 60 + 900) ORDER BY start")?
        .query_map(params![game, scan_at - 6 * 3600, last_played], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut left = growth;
    for (row, _, minutes) in &rows {
        let take = left.min(*minutes);
        if take == *minutes {
            c.execute("DELETE FROM sessions WHERE rowid = ?1", [row])?;
        } else if take > 0 {
            c.execute("UPDATE sessions SET minutes = minutes - ?2 WHERE rowid = ?1", params![row, take])?;
        }
        left -= take;
    }
    Ok(rows.first().map(|r| r.1))
}

/// Whether Steam growth continues the session a scan saw running at `running_at`: within the hourly
/// rescan while it still runs, or within 45 min after it stopped (Steam's total can lag).
fn continues(running_at: i64, scan_at: i64, now_running: bool) -> bool {
    running_at > 0 && scan_at - running_at <= if now_running { 7200 } else { 2700 }
}

impl Library {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        // Rollback journal, not WAL: WAL's shared-memory index is what two processes corrupted twice.
        // Leaving WAL needs exclusive access, so the first handle (app start, before workers) converts.
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("delete") {
            let _ = conn.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()));
        }
        conn.execute_batch(
            "PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS games (
                id INTEGER PRIMARY KEY,
                source TEXT NOT NULL,
                source_id TEXT NOT NULL DEFAULT '',
                name TEXT NOT NULL,
                installed INTEGER NOT NULL DEFAULT 0,
                install_dir TEXT, exe TEXT, args TEXT, work_dir TEXT,
                playtime_min INTEGER NOT NULL DEFAULT 0,
                last_played INTEGER NOT NULL DEFAULT 0,
                description TEXT, developer TEXT, publisher TEXT, release_date TEXT, genres TEXT,
                has_cover INTEGER NOT NULL DEFAULT 0,
                has_hero INTEGER NOT NULL DEFAULT 0,
                cover_state INTEGER NOT NULL DEFAULT 0,
                meta_state INTEGER NOT NULL DEFAULT 0,
                favorite INTEGER NOT NULL DEFAULT 0,
                hidden INTEGER NOT NULL DEFAULT 0,
                added INTEGER NOT NULL DEFAULT 0
             );
             CREATE UNIQUE INDEX IF NOT EXISTS games_steam ON games(source_id) WHERE source = 'steam';
             CREATE TABLE IF NOT EXISTS achievements (
                game_id INTEGER NOT NULL, key TEXT NOT NULL, ord INTEGER NOT NULL DEFAULT 0,
                name TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '',
                icon TEXT NOT NULL DEFAULT '', icon_locked TEXT NOT NULL DEFAULT '',
                hidden INTEGER NOT NULL DEFAULT 0, unlocked INTEGER NOT NULL DEFAULT 0,
                percent REAL, points INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (game_id, key)
             );
             -- Play sessions for statistics. kind 0 = timed by Gamut, 1 = Steam total grew between scans, 2 = Playnite Game Activity, 4 = Steam Deck.
             CREATE TABLE IF NOT EXISTS sessions (
                id INTEGER PRIMARY KEY, game_id INTEGER NOT NULL, start INTEGER NOT NULL,
                minutes INTEGER NOT NULL, kind INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS sessions_start ON sessions(start);
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
             -- IGDB game per game: >0 the IGDB id, 0 = looked up, no confident match.
             CREATE TABLE IF NOT EXISTS igdb_match (game_id INTEGER PRIMARY KEY, igdb_id INTEGER NOT NULL);
             -- JAST Store product code the user picked (gallery images).
             CREATE TABLE IF NOT EXISTS jast_match (game_id INTEGER PRIMARY KEY, code TEXT NOT NULL);
             -- Art taken from Steam's cache (kind 0 cover, 1 banner): Steam's file then and the bytes' hash (steam_art.rs).
             CREATE TABLE IF NOT EXISTS steam_art (game_id INTEGER NOT NULL, kind INTEGER NOT NULL, src TEXT NOT NULL,
                 len INTEGER NOT NULL, mtime INTEGER NOT NULL, hash TEXT NOT NULL, PRIMARY KEY (game_id, kind));
             -- Last Steam API total per game and when it was first seen at that value (session baseline).
             CREATE TABLE IF NOT EXISTS hltb (game_id INTEGER PRIMARY KEY, hltb_id INTEGER NOT NULL, main INTEGER NOT NULL,
                 plus INTEGER NOT NULL, full INTEGER NOT NULL, fetched INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS steam_seen (game_id INTEGER PRIMARY KEY, minutes INTEGER NOT NULL, since INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS achievement_state (
                game_id INTEGER PRIMARY KEY, fetched INTEGER NOT NULL DEFAULT 0, schema_at INTEGER NOT NULL DEFAULT 0,
                total INTEGER NOT NULL DEFAULT 0, unlocked INTEGER NOT NULL DEFAULT 0, error TEXT
             );
             -- rule: JSON filters for a dynamic collection, NULL for one filled by hand.
             CREATE TABLE IF NOT EXISTS collections (id INTEGER PRIMARY KEY, name TEXT NOT NULL, rule TEXT);
             -- Games once marked Beaten for being in Steam's Finished collection (never again).
             CREATE TABLE IF NOT EXISTS steam_beaten (game_id INTEGER PRIMARY KEY);
             -- Store games (GOG, Epic, ...) and the library rows they are; skipped ones aren't imported.
             CREATE TABLE IF NOT EXISTS store_links (store TEXT NOT NULL, store_id TEXT NOT NULL, game_id INTEGER NOT NULL, PRIMARY KEY (store, store_id));
             CREATE TABLE IF NOT EXISTS store_skipped (store TEXT NOT NULL, store_id TEXT NOT NULL, PRIMARY KEY (store, store_id));
             -- Versions of one game shown as one tile (`versions.rs`); skipped ones aren't suggested under that name.
             CREATE TABLE IF NOT EXISTS versions (game_id INTEGER PRIMARY KEY, grp INTEGER NOT NULL, main INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS versions_skip (game_id INTEGER NOT NULL, key TEXT NOT NULL, PRIMARY KEY (game_id, key));
             CREATE TABLE IF NOT EXISTS collection_games (
                collection_id INTEGER NOT NULL, game_id INTEGER NOT NULL, PRIMARY KEY (collection_id, game_id)
             );
             -- Completion status changes (Replay); quiet = set in bulk by an import, so not dated by it.
             CREATE TABLE IF NOT EXISTS status_log (game_id INTEGER NOT NULL, status TEXT NOT NULL, at INTEGER NOT NULL,
                 quiet INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS status_log_at ON status_log(at);
             -- Steam Deck sessions from Gamut Recorder (`deck.rs`); session_id = its `sessions` row once linked to a game.
             CREATE TABLE IF NOT EXISTS deck_sessions (uid TEXT PRIMARY KEY, device TEXT NOT NULL, app_id INTEGER NOT NULL,
                 name TEXT NOT NULL, key TEXT NOT NULL, platform TEXT, cmd TEXT NOT NULL DEFAULT '', start INTEGER NOT NULL,
                 end INTEGER NOT NULL, game_id INTEGER, session_id INTEGER, minutes INTEGER NOT NULL DEFAULT 0,
                 covered INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS deck_sessions_key ON deck_sessions(key);
             CREATE INDEX IF NOT EXISTS deck_sessions_game ON deck_sessions(game_id);
             -- Deck screenshots already copied (or deleted since), so they aren't fetched again.
             CREATE TABLE IF NOT EXISTS deck_shots (device TEXT NOT NULL, app_id INTEGER NOT NULL, file TEXT NOT NULL,
                 PRIMARY KEY (device, app_id, file));",
        )?;
        for (table, col, ty) in [
            ("collections", "steam", "TEXT"),
            ("collections", "sort", "TEXT"),
            ("achievements", "trophy", "TEXT NOT NULL DEFAULT ''"),
            // What the store said last time (`stores::achievements::Reader::stamps`).
            ("achievement_state", "stamp", "TEXT"),
            // When a scan last saw the game running (0 = its session is over): growth then continues that session.
            ("steam_seen", "running_at", "INTEGER NOT NULL DEFAULT 0"),
            // The status before the change (NULL in rows logged before it was kept).
            ("status_log", "old", "TEXT"),
        ] {
            let has = conn.query_row("SELECT count(*) FROM pragma_table_info(?1) WHERE name = ?2", [table, col], |r| r.get::<_, i64>(0))?;
            if has == 0 {
                // Another handle may have added it meanwhile.
                let _ = conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {ty}"), []);
            }
        }
        // The trigger, made again when it predates the `old` column.
        let trigger: Option<String> = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'status_logged'", [], |r| r.get(0)).optional()?;
        if !trigger.is_some_and(|t| t.contains("at, old)")) {
            conn.execute_batch(
                "BEGIN IMMEDIATE;
                 DROP TRIGGER IF EXISTS status_logged;
                 CREATE TRIGGER status_logged AFTER UPDATE OF completion ON games
                     WHEN COALESCE(TRIM(NEW.completion), '') <> COALESCE(TRIM(OLD.completion), '')
                     BEGIN INSERT INTO status_log (game_id, status, at, old)
                         VALUES (NEW.id, COALESCE(TRIM(NEW.completion), ''), CAST(strftime('%s', 'now') AS INTEGER), COALESCE(TRIM(OLD.completion), '')); END;
                 COMMIT;",
            )?;
        }
        // When status logging began (Replay dates older finishes by last play).
        conn.execute("INSERT OR IGNORE INTO meta (key, value) VALUES ('status_log_since', ?1)", [crate::now()])?;
        let mut lib = Library { conn };
        lib.migrate()?;
        lib.merge_split_steam_sessions()?;
        Ok(lib)
    }

    /// Once: Steam sessions logged before scans joined a running session were split at every scan.
    /// Rows of one game starting within an hour of the previous one's end become one session (Steam reports
    /// playtime late, so those chunks were dated with 30–45 minute gaps).
    fn merge_split_steam_sessions(&mut self) -> Result<usize> {
        const KEY: &str = "steam_sessions_merged";
        let done = |c: &Connection| c.query_row("SELECT COUNT(*) FROM meta WHERE key = ?1", [KEY], |r| r.get::<_, i64>(0));
        if done(&self.conn)? > 0 {
            return Ok(0);
        }
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if done(&tx)? > 0 {
            return Ok(0);
        }
        let rows: Vec<(i64, i64, i64, i64)> = {
            let mut st = tx.prepare("SELECT rowid, game_id, start, minutes FROM sessions WHERE kind = 1 ORDER BY game_id, start, rowid")?;
            let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
            r
        };
        let mut merged = 0;
        // (row kept, its game, its end)
        let mut cur: Option<(i64, i64, i64)> = None;
        for (row, game, start, mins) in rows {
            match cur {
                Some((keep, g, end)) if g == game && start < end + 3600 => {
                    tx.execute("UPDATE sessions SET minutes = minutes + ?2 WHERE rowid = ?1", params![keep, mins])?;
                    tx.execute("DELETE FROM sessions WHERE rowid = ?1", [row])?;
                    cur = Some((keep, g, end + mins * 60));
                    merged += 1;
                }
                _ => cur = Some((row, game, start + mins * 60)),
            }
        }
        tx.execute("INSERT INTO meta (key, value) VALUES (?1, ?2)", params![KEY, merged as i64])?;
        tx.commit()?;
        if merged > 0 {
            log::info!("merged {merged} split Steam session rows");
        }
        Ok(merged)
    }

    /// Adds missing columns; safe to race with another handle (checked under a write lock).
    fn migrate(&mut self) -> Result<()> {
        const LATEST: i64 = 7;
        let missing = |c: &Connection| -> rusqlite::Result<Vec<(&str, &str)>> {
            let mut st = c.prepare("SELECT name FROM pragma_table_info('games')")?;
            let have: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            Ok(ADDED_COLS.iter().copied().filter(|(n, _)| !have.iter().any(|h| h == n)).collect())
        };
        let version = |c: &Connection| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
        // Raise with each new step below, or that step never runs.
        if missing(&self.conn)?.is_empty() && version(&self.conn)? >= LATEST {
            return Ok(());
        }
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (name, ty) in missing(&tx)? {
            tx.execute(&format!("ALTER TABLE games ADD COLUMN {name} {ty}"), [])?;
        }
        tx.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS games_playnite ON games(playnite_id) WHERE playnite_id IS NOT NULL",
            [],
        )?;
        if version(&tx)? < 2 {
            // v2: games with a cover but no banner go back to the art queue once, for a banner only.
            tx.execute("UPDATE games SET cover_state = 0 WHERE has_cover = 1 AND has_hero = 0 AND cover_state = 1", [])?;
            tx.execute("PRAGMA user_version = 2", [])?;
        }
        if version(&tx)? < 3 {
            // v3: Steam games from the library's first day were stamped with scan time, not a real
            // added date; mark them unknown so they don't bury actual new games.
            tx.execute(
                "UPDATE games SET added = 0 WHERE source = 'steam' AND playnite_id IS NULL AND added < 86400 +
                 (SELECT MIN(added) FROM games WHERE source = 'steam' AND playnite_id IS NULL AND added > 0)",
                [],
            )?;
            tx.execute("PRAGMA user_version = 3", [])?;
        }
        if version(&tx)? < 4 {
            // v4: title matching learned RA's "Version" suffix; look unmatched games up again.
            tx.execute("UPDATE games SET ra_id = NULL WHERE ra_id = 0", [])?;
            tx.execute("PRAGMA user_version = 4", [])?;
        }
        if version(&tx)? < 5 {
            // v5: Origin became the EA App, also in tags and collection rules.
            rename_origin(&tx)?;
            tx.execute("PRAGMA user_version = 5", [])?;
        }
        if version(&tx)? < 6 {
            // v6: hidden achievements got descriptions; read lists without them again.
            tx.execute(
                "UPDATE achievement_state SET fetched = 0, schema_at = 0
                 WHERE game_id IN (SELECT game_id FROM achievements WHERE hidden = 1 AND description = '')",
                [],
            )?;
            tx.execute("PRAGMA user_version = 6", [])?;
        }
        if version(&tx)? < 7 {
            // v7: achievements newer than Steam's rarity list get it elsewhere; read lists missing some again.
            tx.execute(
                "UPDATE achievement_state SET fetched = 0, schema_at = 0 WHERE game_id IN
                 (SELECT game_id FROM achievements GROUP BY game_id HAVING COUNT(percent) > 0 AND COUNT(percent) < COUNT(*))",
                [],
            )?;
            tx.execute("PRAGMA user_version = 7", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Opens the library; if SQLite finds damage, rebuilds it from every readable row.
    /// Returns a user-facing notice when a repair happened.
    pub fn open_checked(path: &Path) -> Result<(Self, Option<String>)> {
        // Only real damage triggers a rebuild; a busy or missing file is an error, not corruption.
        let corrupt = |e: &rusqlite::Error| {
            matches!(e.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase))
        };
        match Self::open(path) {
            Ok(lib) => match lib.conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)) {
                Ok(r) if r == "ok" => return Ok((lib, None)),
                Ok(_) => {}
                Err(e) if corrupt(&e) => {}
                Err(e) => return Err(e.into()),
            },
            Err(e) if e.downcast_ref::<rusqlite::Error>().is_some_and(corrupt) => {}
            Err(e) => return Err(e),
        }
        let notice = Self::salvage(path)?;
        Ok((Self::open(path)?, Some(notice)))
    }

    fn salvage(path: &Path) -> Result<String> {
        use std::collections::HashSet;
        let file = |suffix: &str| std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        let tmp = file(".rebuild");
        for sfx in ["", "-journal", "-wal", "-shm"] {
            let _ = std::fs::remove_file(file(&format!(".rebuild{sfx}")));
        }
        let saved;
        let mut lost = 0usize;
        {
            let new = Self::open(&tmp)?;
            let old = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let mut seen = HashSet::new();
            let cols = Self::readable_cols(&old);
            // Sequential scan until the first unreadable row...
            if let Ok(mut st) = old.prepare(&format!("SELECT {cols} FROM games")) {
                if let Ok(mut rows) = st.query([]) {
                    while let Ok(Some(r)) = rows.next() {
                        if let Ok(g) = Self::row(r) {
                            if seen.insert(g.id) {
                                new.insert_full(&g)?;
                            }
                        }
                    }
                }
            }
            // ...then look up every other id individually.
            let max_seen = seen.iter().copied().max().unwrap_or(0);
            let max = old
                .query_row("SELECT max(id) FROM games", [], |r| r.get::<_, Option<i64>>(0))
                .ok()
                .flatten()
                .unwrap_or(0)
                .max(max_seen + 2000);
            let sql = format!("SELECT {cols} FROM games WHERE id = ?1");
            for id in 1..=max {
                if seen.contains(&id) {
                    continue;
                }
                match old.query_row(&sql, [id], Self::row) {
                    Ok(g) => {
                        new.insert_full(&g)?;
                        seen.insert(id);
                    }
                    Err(rusqlite::Error::QueryReturnedNoRows) => {}
                    Err(_) => lost += 1,
                }
            }
            saved = seen.len();
            // Collections only point at game ids, so they carry over as they are.
            let _ = new.conn.execute_batch(&format!(
                "ATTACH DATABASE '{}' AS old;
                 INSERT OR IGNORE INTO collections (id, name, rule) SELECT id, name, rule FROM old.collections;
                 INSERT OR IGNORE INTO collection_games SELECT collection_id, game_id FROM old.collection_games;",
                path.display().to_string().replace('\'', "''")
            ));
            for col in ["steam", "sort"] {
                let _ = new.conn.execute_batch(&format!("UPDATE collections SET {col} = (SELECT o.{col} FROM old.collections o WHERE o.id = collections.id)"));
            }
            let _ = new.conn.execute_batch("INSERT OR IGNORE INTO steam_beaten SELECT game_id FROM old.steam_beaten");
            let _ = new.conn.execute_batch("INSERT OR IGNORE INTO store_links SELECT store, store_id, game_id FROM old.store_links");
            let _ = new.conn.execute_batch("INSERT OR IGNORE INTO store_skipped SELECT store, store_id FROM old.store_skipped");
            // Only of recovered games: ids get reused.
            for (table, cols) in [("versions", "game_id, grp, main"), ("versions_skip", "game_id, key")] {
                let _ = new.conn.execute_batch(&format!("INSERT OR IGNORE INTO {table} ({cols}) SELECT {cols} FROM old.{table} WHERE game_id IN (SELECT id FROM games)"));
            }
            let _ = new.conn.execute(PRUNE_VERSIONS, []);
            // Play history, achievements, picks and one-time markers: only columns both files have.
            for (table, per_game) in [
                ("sessions", true), ("achievements", true), ("achievement_state", true), ("hltb", true), ("igdb_match", true),
                ("jast_match", true), ("steam_art", true), ("steam_seen", true), ("meta", false), ("deck_sessions", false), ("deck_shots", false),
            ] {
                if let Err(e) = new.copy_table(table, per_game) {
                    log::warn!("rebuild: {table} not carried over: {e}")
                }
            }
            let _ = new.conn.execute_batch("DETACH DATABASE old");
        }
        let backup = format!(".damaged-{}", crate::now());
        // The journal moves too: a hot one would be replayed into the rebuilt file.
        for sfx in ["", "-journal", "-wal", "-shm"] {
            match std::fs::rename(file(sfx), file(&format!("{backup}{sfx}"))) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    anyhow::bail!("can't move the damaged library aside ({e}); the rebuilt copy is {}", tmp.display())
                }
                _ => {}
            }
        }
        std::fs::rename(&tmp, path)?;
        Ok(format!(
            "The library database was damaged and has been rebuilt: {saved} games recovered, {lost} unreadable (Steam games come back on the next scan). The damaged copy was kept as {}{backup}.",
            path.file_name().unwrap_or_default().to_string_lossy()
        ))
    }

    /// Copies `table` from the attached `old` file (rows of games that were recovered, if `per_game`).
    fn copy_table(&self, table: &str, per_game: bool) -> rusqlite::Result<usize> {
        let cols = |schema: &str| -> rusqlite::Result<Vec<String>> {
            self.conn.prepare("SELECT name FROM pragma_table_info(?1, ?2)")?.query_map([table, schema], |r| r.get(0))?.collect()
        };
        let old = cols("old")?;
        let both: Vec<String> = cols("main")?.into_iter().filter(|c| old.contains(c)).collect();
        if both.is_empty() {
            return Ok(0);
        }
        let list = both.join(", ");
        let filter = if per_game { " WHERE game_id IN (SELECT id FROM games)" } else { "" };
        self.conn.execute(&format!("INSERT OR IGNORE INTO {table} ({list}) SELECT {list} FROM old.{table}{filter}"), [])
    }

    /// COLS, with defaults in place of columns an older (unmigrated) file lacks.
    fn readable_cols(c: &Connection) -> String {
        let have: Vec<String> = c
            .prepare("SELECT name FROM pragma_table_info('games')")
            .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
            .unwrap_or_default();
        COLS.split(',')
            .map(str::trim)
            .map(|col| match ADDED_COLS.iter().find(|(n, _)| *n == col) {
                Some((n, ty)) if !have.iter().any(|h| h == n) => {
                    if ty.contains("DEFAULT 0") { "0" } else { "NULL" }.to_string()
                }
                _ => col.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Inserts a complete row, keeping its id (used when rebuilding).
    fn insert_full(&self, g: &Game) -> Result<()> {
        self.conn.execute(
            &format!("INSERT OR REPLACE INTO games ({COLS}) VALUES ({})", (1..=51).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ")),
            params![
                g.id, g.source.as_str(), g.source_id, g.name, g.installed, g.install_dir, g.exe, g.args, g.work_dir,
                g.playtime_min, g.last_played, g.description, g.developer, g.publisher, g.release_date, g.genres,
                g.has_cover, g.has_hero, g.cover_state, g.meta_state, g.favorite, g.hidden, g.added,
                g.playnite_id, g.platform, g.store, g.completion, g.play_count, g.critic_score, g.community_score,
                g.tags, g.series, g.specialk, g.reshade, g.auto_hdr, g.ra_id,
                g.sort_name, g.user_score, g.notes, g.links, g.actions, g.script_before, g.script_after, g.install_size, g.save_dir, g.display,
                g.manual, g.age_rating, g.region, g.features, g.dlss
            ],
        )?;
        Ok(())
    }

    /// SQLite's integrity check; "ok" when healthy.
    pub fn integrity_check(&self) -> Result<String> {
        Ok(self.conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?)
    }

    fn row(r: &Row) -> rusqlite::Result<Game> {
        Ok(Game {
            id: r.get(0)?,
            source: Source::parse(&r.get::<_, String>(1)?),
            source_id: r.get(2)?,
            name: r.get(3)?,
            installed: r.get(4)?,
            install_dir: r.get(5)?,
            exe: r.get(6)?,
            args: r.get(7)?,
            work_dir: r.get(8)?,
            playtime_min: r.get(9)?,
            last_played: r.get(10)?,
            description: r.get(11)?,
            developer: r.get(12)?,
            publisher: r.get(13)?,
            release_date: r.get(14)?,
            genres: r.get(15)?,
            has_cover: r.get(16)?,
            has_hero: r.get(17)?,
            cover_state: r.get(18)?,
            meta_state: r.get(19)?,
            favorite: r.get(20)?,
            hidden: r.get(21)?,
            on_deck: false,
            added: r.get(22)?,
            playnite_id: r.get(23)?,
            platform: r.get(24)?,
            store: r.get(25)?,
            completion: r.get(26)?,
            play_count: r.get(27)?,
            critic_score: r.get(28)?,
            community_score: r.get(29)?,
            tags: r.get(30)?,
            series: r.get(31)?,
            specialk: r.get(32)?,
            reshade: r.get(33)?,
            auto_hdr: r.get(34)?,
            ra_id: r.get(35)?,
            sort_name: r.get(36)?,
            user_score: r.get(37)?,
            notes: r.get(38)?,
            links: r.get(39)?,
            actions: r.get(40)?,
            script_before: r.get(41)?,
            script_after: r.get(42)?,
            install_size: r.get(43)?,
            save_dir: r.get(44)?,
            display: r.get(45)?,
            manual: r.get(46)?,
            age_rating: r.get(47)?,
            region: r.get(48)?,
            features: r.get(49)?,
            dlss: r.get(50)?,
        })
    }

    pub fn all(&self) -> Result<Vec<Game>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLS} FROM games"))?;
        let rows = st.query_map([], Self::row)?;
        let mut games: Vec<Game> = rows.collect::<rusqlite::Result<_>>()?;
        let deck: std::collections::HashSet<i64> =
            self.conn.prepare("SELECT DISTINCT game_id FROM sessions WHERE kind = 4")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for g in &mut games {
            g.on_deck = deck.contains(&g.id);
        }
        Ok(games)
    }

    pub fn get(&self, id: i64) -> Result<Option<Game>> {
        let g = self.conn.query_row(&format!("SELECT {COLS} FROM games WHERE id = ?1"), [id], Self::row).optional()?;
        let Some(mut g) = g else { return Ok(None) };
        g.on_deck = self.conn.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE game_id = ?1 AND kind = 4)", [id], |r| r.get(0))?;
        Ok(Some(g))
    }

    pub fn needing_cover(&self) -> Result<Vec<Game>> {
        self.query_where("cover_state IN (0, 3) ORDER BY installed DESC, last_played DESC")
    }

    pub fn needing_meta(&self) -> Result<Vec<Game>> {
        self.query_where("meta_state = 0 ORDER BY installed DESC, last_played DESC")
    }

    fn query_where(&self, clause: &str) -> Result<Vec<Game>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLS} FROM games WHERE {clause}"))?;
        let rows = st.query_map([], Self::row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Merges a Steam scan. Games missing from `entries` keep their row but are marked uninstalled.
    pub fn sync_steam(&mut self, entries: &[SteamEntry]) -> Result<usize> {
        self.sync_steam_running(entries, None)
    }

    /// `running`: the game Steam says is running now; growth it shows at the next scan extends that session.
    pub fn sync_steam_running(&mut self, entries: &[SteamEntry], running: Option<u32>) -> Result<usize> {
        // Immediate: a read that turns into a write fails at once with "locked" instead of waiting.
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // The first scan finds the whole existing library: no real added date for those.
        let first = tx.query_row("SELECT COUNT(*) FROM games WHERE source = 'steam'", [], |r| r.get::<_, i64>(0))? == 0;
        tx.execute("UPDATE games SET installed = 0 WHERE source = 'steam'", [])?;
        let now = if first { 0 } else { crate::now() };
        // Steam totals that grew become sessions. Baseline per game: the API total and when it was first
        // seen at that value (`steam_seen`), so a session still running during one scan counts at the next.
        // Growth that can't fit since then (first sightings, imports) isn't play.
        let scan_at = crate::now();
        {
            let mut seen = tx.prepare("SELECT s.game_id, s.minutes, s.since, s.running_at FROM games g JOIN steam_seen s ON s.game_id = g.id WHERE g.source = 'steam' AND g.source_id = ?1")?;
            let mut id_of = tx.prepare("SELECT id FROM games WHERE source = 'steam' AND source_id = ?1")?;
            let mut set = tx.prepare("INSERT OR REPLACE INTO steam_seen (game_id, minutes, since, running_at) VALUES (?1, ?2, ?3, ?4)")?;
            let mut log = tx.prepare("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, ?3, 1)")?;
            // The game's last Steam session, if it reached the previous scan.
            let mut last = tx.prepare("SELECT rowid FROM sessions WHERE game_id = ?1 AND kind = 1 AND start + minutes * 60 >= ?2 - 900 ORDER BY start DESC LIMIT 1")?;
            let mut extend = tx.prepare("UPDATE sessions SET minutes = minutes + ?2 WHERE rowid = ?1")?;
            for e in entries {
                let Some(new) = e.playtime_min else { continue };
                let app = e.appid.to_string();
                let now_running = running == Some(e.appid);
                match seen.query_row([&app], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))).optional()? {
                    Some((id, was, since, _)) if was == new => {
                        // Keep `since`; a stopped game's last minutes may still come at the next scan.
                        if now_running {
                            set.execute(params![id, new, since, scan_at])?;
                        }
                    }
                    Some((id, was, since, running_at)) => {
                        let delta = new - was;
                        let fits = delta > 0 && delta <= (scan_at - since) / 60 + 10;
                        // Play the Steam Deck already reported isn't logged again.
                        let delta = if fits { crate::deck::steam_growth(&tx, id, delta, scan_at)? } else { delta };
                        let fits = fits && delta > 0;
                        // Timed by Gamut too (started through an action): Steam's minutes take their place.
                        let timed = if fits { take_timed(&tx, id, delta, scan_at, e.last_played)? } else { None };
                        let going_on = if fits && continues(running_at, scan_at, now_running) {
                            last.query_row(params![id, since], |r| r.get::<_, i64>(0)).optional()?
                        } else {
                            None
                        };
                        if let Some(row) = going_on {
                            // The session a recent scan saw running: one longer session, not a new one.
                            extend.execute(params![row, delta])?;
                        } else if fits {
                            // Dated at Steam's last-played time when it's plausible, else back from now.
                            let start = match (timed, e.last_played) {
                                (Some(t), _) => t,
                                (_, t) if t >= since && t <= scan_at => t,
                                _ => scan_at - delta * 60,
                            };
                            log.execute(params![id, start, delta])?;
                        }
                        // Growth while it's not running is the session's end.
                        set.execute(params![id, new, scan_at, if now_running { scan_at } else { 0 }])?;
                    }
                    None => {
                        // Not in the library yet (inserted below): seen on the next scan.
                        if let Some(id) = id_of.query_row([&app], |r| r.get::<_, i64>(0)).optional()? {
                            set.execute(params![id, new, scan_at, if now_running { scan_at } else { 0 }])?;
                        }
                    }
                }
            }
        }
        if entries.iter().any(|e| e.playtime_min.is_some()) {
            tx.execute("INSERT OR IGNORE INTO meta (key, value) VALUES ('steam_scan_first', ?1)", [scan_at])?;
        }
        {
            let mut st = tx.prepare(
                "INSERT INTO games (source, source_id, name, installed, install_dir, playtime_min, last_played, added)
                 VALUES ('steam', ?1, ?2, ?3, ?4, COALESCE(?5, 0), ?6, ?7)
                 ON CONFLICT(source_id) WHERE source = 'steam' DO UPDATE SET
                    installed = excluded.installed,
                    install_dir = COALESCE(excluded.install_dir, install_dir),
                    playtime_min = COALESCE(?5, playtime_min),
                    last_played = MAX(last_played, excluded.last_played),
                    install_size = COALESCE(?8, install_size)",
            )?;
            for e in entries {
                st.execute(params![
                    e.appid.to_string(),
                    e.name,
                    e.installed,
                    e.install_dir,
                    e.playtime_min,
                    e.last_played,
                    now,
                    e.size
                ])?;
            }
        }
        tx.commit()?;
        Ok(entries.len())
    }

    /// Adds scanned games (name, exe, working dir) in one transaction, with a platform/tags ("" = none).
    /// `games`: name, exe, working dir, tags (comma separated).
    pub fn add_scanned(&mut self, games: &[(String, String, Option<String>, String)], platform: &str) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let opt = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_string());
        for (name, exe, dir, tags) in games {
            tx.execute(
                "INSERT INTO games (source, source_id, name, installed, exe, work_dir, added, platform, tags)
                 VALUES ('custom', '', ?1, 1, ?2, ?3, ?4, ?5, ?6)",
                params![name, exe, dir, crate::now(), opt(platform), opt(tags)],
            )?;
        }
        tx.commit()?;
        Ok(games.len())
    }

    /// Adds games that start in an emulator (name, platform, launch) in one transaction.
    pub fn add_roms(&mut self, games: &[(String, String, crate::roms::Launch)]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        for (name, platform, l) in games {
            tx.execute(
                "INSERT INTO games (source, source_id, name, installed, exe, args, work_dir, added, platform)
                 VALUES ('custom', '', ?1, 1, ?2, ?3, ?4, ?5, ?6)",
                params![name, l.exe, l.args, l.work_dir, crate::now(), (!platform.is_empty()).then_some(platform)],
            )?;
        }
        tx.commit()?;
        Ok(games.len())
    }

    /// Sets up an entry that has nothing to start.
    pub fn set_launch(&self, id: i64, l: &crate::roms::Launch) -> Result<()> {
        self.conn.execute(
            "UPDATE games SET installed = 1, install_dir = NULL, install_size = NULL, exe = ?2, args = ?3, work_dir = ?4 WHERE id = ?1",
            params![id, l.exe, l.args, l.work_dir],
        )?;
        Ok(())
    }

    /// Before removing a duplicate: `keep` gets its launch, playtime, favorite, sessions, collections and (if it has none) links.
    pub fn move_launch(&mut self, keep: i64, gone: i64) -> Result<()> {
        // Deck apps are taken off the copy and linked to the kept game, so Steam/custom playtime rules apply to it.
        let deck_keys = crate::deck::unlink_game(self, gone)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE games SET installed = o.installed, install_dir = NULL, install_size = o.install_size, exe = o.exe, args = o.args,
             work_dir = o.work_dir, playtime_min = games.playtime_min + o.playtime_min, play_count = games.play_count + o.play_count,
             last_played = MAX(games.last_played, o.last_played), favorite = MAX(games.favorite, o.favorite),
             links = COALESCE(games.links, o.links)
             FROM games AS o WHERE games.id = ?1 AND o.id = ?2",
            [keep, gone],
        )?;
        tx.execute("UPDATE sessions SET game_id = ?1 WHERE game_id = ?2", [keep, gone])?;
        tx.execute("UPDATE OR IGNORE collection_games SET game_id = ?1 WHERE game_id = ?2", [keep, gone])?;
        // So the copy can't add its playtime again.
        tx.execute("UPDATE games SET playtime_min = 0, play_count = 0 WHERE id = ?1", [gone])?;
        tx.execute("DELETE FROM collection_games WHERE game_id = ?1", [gone])?;
        tx.commit()?;
        for k in deck_keys {
            crate::deck::link(self, &k, keep)?;
        }
        self.move_version(keep, gone)
    }

    /// Before a copy is removed or hidden: the kept one takes its place among its versions, unless it's in a group.
    pub fn move_version(&self, keep: i64, gone: i64) -> Result<()> {
        // Same group: only the main mark moves.
        self.conn.execute(
            "UPDATE versions SET main = 1 WHERE game_id = ?1 AND grp = (SELECT grp FROM versions WHERE game_id = ?2 AND main = 1)",
            [keep, gone],
        )?;
        self.conn.execute("UPDATE versions SET main = 0 WHERE game_id = ?2 AND grp = (SELECT grp FROM versions WHERE game_id = ?1)", [keep, gone])?;
        self.conn.execute("UPDATE OR IGNORE versions SET game_id = ?1 WHERE game_id = ?2", [keep, gone])?;
        Ok(())
    }

    /// Groups of versions with at least two games.
    pub fn versions(&self) -> Result<Groups> {
        let mut st = self.conn.prepare("SELECT grp, game_id, main FROM versions ORDER BY grp, game_id")?;
        let mut out = Groups::new();
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?)))? {
            let (grp, game, main) = row?;
            let g = out.entry(grp).or_default();
            g.games.push(game);
            if main && g.main.is_none() {
                g.main = Some(game);
            }
        }
        out.retain(|_, g| g.games.len() > 1);
        Ok(out)
    }

    /// Saves a group (`grp` None = a new one). Its games leave other groups; fewer than two unfolds it.
    pub fn set_versions(&mut self, grp: Option<i64>, main: Option<i64>, games: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        if let Some(grp) = grp {
            tx.execute("DELETE FROM versions WHERE grp = ?1", [grp])?;
        }
        let id: i64 = match grp {
            Some(id) => id,
            None => tx.query_row("SELECT COALESCE(MAX(grp), 0) + 1 FROM versions", [], |r| r.get(0))?,
        };
        for &g in games {
            tx.execute("INSERT OR REPLACE INTO versions (game_id, grp, main) SELECT id, ?2, ?3 FROM games WHERE id = ?1", params![g, id, main == Some(g)])?;
        }
        tx.execute(PRUNE_VERSIONS, [])?;
        tx.commit()?;
        Ok(())
    }

    /// Makes a game the main one in its group, hidden versions included.
    pub fn set_main_version(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE versions SET main = (game_id = ?1) WHERE grp = (SELECT grp FROM versions WHERE game_id = ?1)", [id])?;
        Ok(())
    }

    /// Games that aren't versions of others with that name (`versions::key`).
    pub fn version_skips(&self) -> Result<HashSet<(i64, String)>> {
        let mut st = self.conn.prepare("SELECT game_id, key FROM versions_skip")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn skip_versions(&mut self, skips: &[(i64, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (id, key) in skips {
            tx.execute("INSERT OR IGNORE INTO versions_skip (game_id, key) VALUES (?1, ?2)", params![id, key])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Suggests skipped versions again.
    pub fn clear_version_skips(&self) -> Result<()> {
        self.conn.execute("DELETE FROM versions_skip", [])?;
        Ok(())
    }

    /// Adds comma-separated tags to games (kept: existing tags, case-insensitive duplicates). Returns how many changed.
    pub fn add_tags(&mut self, add: &[(i64, String)]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut changed = 0;
        for (id, tags) in add {
            let old: Option<String> = tx.query_row("SELECT tags FROM games WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
            let mut list: Vec<String> = old.as_deref().unwrap_or("").split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
            let before = list.len();
            for t in tags.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                if !list.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                    list.push(t.to_string());
                }
            }
            if list.len() != before {
                tx.execute("UPDATE games SET tags = ?2 WHERE id = ?1", params![id, list.join(", ")])?;
                changed += 1;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn add_custom(&self, g: &Game) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO games (source, source_id, name, installed, exe, args, work_dir, added)
             VALUES ('custom', '', ?1, 1, ?2, ?3, ?4, ?5)",
            params![g.name, g.exe, g.args, g.work_dir, crate::now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Saves user-editable fields.
    pub fn update_user_fields(&self, g: &Game) -> Result<()> {
        // A renamed or moved game needs a new IGDB lookup.
        self.conn.execute(
            "DELETE FROM igdb_match WHERE game_id = ?1 AND EXISTS
             (SELECT 1 FROM games WHERE id = ?1 AND (name IS NOT ?2 OR platform IS NOT ?3))",
            params![g.id, g.name, g.platform],
        )?;
        self.conn.execute(
            "UPDATE games SET name = ?2, exe = ?3, args = ?4, work_dir = ?5, favorite = ?6, hidden = ?7,
             description = ?8, developer = ?9, publisher = ?10, release_date = ?11, genres = ?12,
             platform = ?13, store = ?14, completion = ?15, critic_score = ?16, community_score = ?17,
             tags = ?18, series = ?19, specialk = ?20, reshade = ?21, auto_hdr = ?22,
             sort_name = ?23, user_score = ?24, notes = ?25, links = ?26, actions = ?27, script_before = ?28,
             script_after = ?29, save_dir = ?30, install_size = ?31, display = ?33,
             manual = ?34, age_rating = ?35, region = ?36, features = ?37, dlss = ?38,
             -- Steam knows where its games are.
             install_dir = CASE WHEN source = 'custom' THEN ?32 ELSE install_dir END,
             -- A new platform (or a new name for an unmatched game) means a new RetroAchievements lookup.
             ra_id = CASE WHEN platform IS NOT ?13 OR (ra_id <= 0 AND name IS NOT ?2) THEN NULL ELSE ra_id END
             WHERE id = ?1",
            params![
                g.id, g.name, g.exe, g.args, g.work_dir, g.favorite, g.hidden,
                g.description, g.developer, g.publisher, g.release_date, g.genres,
                g.platform, g.store.as_deref().map(crate::health::ea_name), g.completion, g.critic_score, g.community_score, g.tags, g.series,
                g.specialk, g.reshade, g.auto_hdr,
                g.sort_name, g.user_score, g.notes, g.links, g.actions, g.script_before, g.script_after, g.save_dir,
                g.install_size, g.install_dir, g.display, g.manual, g.age_rating, g.region, g.features, g.dlss
            ],
        )?;
        Ok(())
    }

    /// All or nothing: a half-deleted game would leave data a new game with its id inherits.
    pub fn delete(&self, id: i64) -> Result<()> {
        self.atomic(|| {
            self.conn.execute("DELETE FROM games WHERE id = ?1", [id])?;
            // Ids get reused; a new game must not inherit these.
            self.conn.execute("DELETE FROM achievements WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM achievement_state WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM sessions WHERE game_id = ?1", [id])?;
            // Its Deck app becomes ignored below (link → skip); the sessions wait unapplied.
            self.conn.execute("UPDATE deck_sessions SET game_id = NULL, session_id = NULL, minutes = 0, covered = 0 WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM status_log WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM steam_seen WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM igdb_match WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM jast_match WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM steam_art WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM hltb WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM collection_games WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM steam_beaten WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM versions WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM versions_skip WHERE game_id = ?1", [id])?;
            self.conn.execute(PRUNE_VERSIONS, [])?;
            // Else the next store sync would import it again.
            self.conn.execute("INSERT OR IGNORE INTO store_skipped (store, store_id) SELECT store, store_id FROM store_links WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM store_links WHERE game_id = ?1", [id])?;
            Ok(())
        })
    }

    /// Store game id -> library game, for one store.
    pub fn store_links(&self, store: &str) -> Result<HashMap<String, i64>> {
        let mut st = self.conn.prepare("SELECT store_id, game_id FROM store_links WHERE store = ?1")?;
        let v = st.query_map([store], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn link_store(&self, store: &str, store_id: &str, game: i64) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO store_links (store, store_id, game_id) VALUES (?1, ?2, ?3)", params![store, store_id, game])?;
        Ok(())
    }

    pub fn store_skipped(&self, store: &str) -> Result<HashSet<String>> {
        let mut st = self.conn.prepare("SELECT store_id FROM store_skipped WHERE store = ?1")?;
        let v = st.query_map([store], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn skip_store_game(&self, store: &str, store_id: &str) -> Result<()> {
        self.conn.execute("INSERT OR IGNORE INTO store_skipped (store, store_id) VALUES (?1, ?2)", params![store, store_id])?;
        Ok(())
    }

    /// A later last played date from a store.
    pub fn raise_last_played(&self, id: i64, at: i64) -> Result<bool> {
        Ok(self.conn.execute("UPDATE games SET last_played = ?2 WHERE id = ?1 AND last_played < ?2", params![id, at])? > 0)
    }

    /// Playtime from a store that counted more than Gamut has.
    pub fn raise_playtime(&self, id: i64, minutes: i64) -> Result<bool> {
        Ok(self.conn.execute("UPDATE games SET playtime_min = ?2 WHERE id = ?1 AND playtime_min < ?2", params![id, minutes])? > 0)
    }

    /// Forgets skipped games of a store, so the next review offers them again.
    pub fn unskip_store(&self, store: &str) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM store_skipped WHERE store = ?1", [store])?)
    }

    /// The store's view of a game: installed state, folder and how it starts. Returns whether anything changed.
    pub fn set_store_state(&self, id: i64, store: &str, installed: bool, install_dir: Option<&str>, launch: Option<(&str, Option<&str>, Option<&str>)>) -> Result<bool> {
        let n = match launch {
            Some((exe, args, wd)) => self.conn.execute(
                "UPDATE games SET store = ?2, installed = ?3, install_dir = ?4, exe = ?5, args = ?6, work_dir = ?7,
                 platform = COALESCE(platform, 'PC (Windows)')
                 WHERE id = ?1 AND (store IS NOT ?2 OR installed != ?3 OR install_dir IS NOT ?4 OR exe IS NOT ?5 OR args IS NOT ?6 OR work_dir IS NOT ?7)",
                params![id, store, installed, install_dir, exe, args, wd],
            )?,
            None => self.conn.execute(
                "UPDATE games SET store = ?2, installed = ?3, install_dir = COALESCE(?4, install_dir), platform = COALESCE(platform, 'PC (Windows)')
                 WHERE id = ?1 AND (store IS NOT ?2 OR installed != ?3 OR (?4 IS NOT NULL AND install_dir IS NOT ?4))",
                params![id, store, installed, install_dir],
            )?,
        };
        Ok(n > 0)
    }

    /// Every collection with its hand-added games.
    pub fn collections(&self) -> Result<Vec<Collection>> {
        let mut st = self.conn.prepare("SELECT id, name, rule, steam, sort FROM collections")?;
        let mut out: Vec<Collection> = st
            .query_map([], |r| {
                let rule: Option<String> = r.get(2)?;
                let rule = rule.map(|j| serde_json::from_str(&j).unwrap_or_default());
                Ok(Collection { id: r.get(0)?, name: r.get(1)?, rule, games: Default::default(), steam: r.get(3)?, sort: r.get(4)? })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut st = self.conn.prepare("SELECT collection_id, game_id FROM collection_games")?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (c, g) = row?;
            if let Some(c) = out.iter_mut().find(|x| x.id == c) {
                c.games.insert(g);
            }
        }
        Ok(out)
    }

    pub fn create_collection(&self, name: &str, rule: Option<&Rule>) -> Result<i64> {
        let rule = rule.map(serde_json::to_string).transpose()?;
        self.conn.execute("INSERT INTO collections (name, rule) VALUES (?1, ?2)", params![name, rule])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_collection(&self, id: i64, name: &str, rule: Option<&Rule>) -> Result<()> {
        let rule = rule.map(serde_json::to_string).transpose()?;
        self.conn.execute("UPDATE collections SET name = ?2, rule = ?3 WHERE id = ?1", params![id, name, rule])?;
        Ok(())
    }

    pub fn delete_collection(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM collection_games WHERE collection_id = ?1", [id])?;
        tx.execute("DELETE FROM collections WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_collection_sort(&self, id: i64, sort: Option<&str>) -> Result<()> {
        self.conn.execute("UPDATE collections SET sort = ?2 WHERE id = ?1", params![id, sort])?;
        Ok(())
    }

    /// Sets Beaten on games newly in Steam's Finished list, unless they have a further-along status.
    /// Each game only once, so a later status set in Gamut sticks. Returns how many changed.
    pub fn mark_beaten(&mut self, games: &[i64]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mark = last_status(&tx)?;
        let mut n = 0;
        for g in games {
            if tx.execute("INSERT OR IGNORE INTO steam_beaten (game_id) VALUES (?1)", [g])? == 0 {
                continue;
            }
            n += tx.execute(
                "UPDATE games SET completion = 'Beaten' WHERE id = ?1
                 AND (completion IS NULL OR completion IN ('', 'Not Played', 'Plan to Play', 'Playing', 'Played', 'On Hold'))",
                [g],
            )?;
        }
        quiet_bulk(&tx, mark)?;
        tx.commit()?;
        Ok(n)
    }

    pub fn set_collection_steam(&self, id: i64, steam: Option<&str>) -> Result<()> {
        self.conn.execute("UPDATE collections SET steam = ?2 WHERE id = ?1", params![id, steam])?;
        Ok(())
    }

    /// (game id, appid, installed) of every Steam game.
    pub fn steam_games(&self) -> Result<Vec<(i64, u32, bool)>> {
        let mut st = self.conn.prepare("SELECT id, source_id, installed FROM games WHERE source = 'steam'")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)))?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|(id, app, inst)| Some((id, app.parse().ok()?, inst))).collect())
    }

    /// Sets which Steam games are in a collection; other games in it stay. Returns whether it changed.
    pub fn replace_steam_members(&mut self, id: i64, games: &[i64]) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let old: std::collections::HashSet<i64> = tx
            .prepare("SELECT game_id FROM collection_games WHERE collection_id = ?1 AND game_id IN (SELECT id FROM games WHERE source = 'steam')")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if old == games.iter().copied().collect() {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM collection_games WHERE collection_id = ?1 AND game_id IN (SELECT id FROM games WHERE source = 'steam')",
            [id],
        )?;
        for g in games {
            tx.execute("INSERT OR IGNORE INTO collection_games (collection_id, game_id) VALUES (?1, ?2)", [id, *g])?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Adds games to (or removes them from) a hand-filled collection.
    pub fn set_in_collection(&mut self, id: i64, games: &[i64], on: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        for g in games {
            if on {
                tx.execute("INSERT OR IGNORE INTO collection_games (collection_id, game_id) VALUES (?1, ?2)", [id, *g])?;
            } else {
                tx.execute("DELETE FROM collection_games WHERE collection_id = ?1 AND game_id = ?2", [id, *g])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Cached achievements for a game, in the source's order.
    pub fn achievements(&self, id: i64) -> Result<Vec<Achievement>> {
        let mut st = self.conn.prepare_cached(&format!("SELECT {ACH_COLS} FROM achievements WHERE game_id = ?1 ORDER BY ord"))?;
        let rows = st.query_map([id], Self::ach_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn ach_row(r: &Row) -> rusqlite::Result<Achievement> {
        Ok(Achievement {
            key: r.get(0)?,
            name: r.get(1)?,
            description: r.get(2)?,
            icon: r.get(3)?,
            icon_locked: r.get(4)?,
            hidden: r.get(5)?,
            unlocked: r.get(6)?,
            percent: r.get(7)?,
            points: r.get(8)?,
            trophy: r.get(9)?,
        })
    }

    /// Unlocked achievements of the games that aren't hidden as (game id, achievement): newest first, or rarest
    /// first (only those with a share of players).
    pub fn unlocked_achievements(&self, rarest: bool, limit: usize) -> Result<Vec<(i64, Achievement)>> {
        let order = if rarest { "AND percent IS NOT NULL ORDER BY percent, unlocked DESC" } else { "ORDER BY unlocked DESC" };
        let mut st = self.conn.prepare(&format!(
            "SELECT {ACH_COLS}, game_id FROM achievements
             WHERE unlocked > 0 AND game_id IN (SELECT id FROM games WHERE hidden = 0) {order} LIMIT ?1"
        ))?;
        let rows = st.query_map([limit as i64], |r| Ok((r.get(10)?, Self::ach_row(r)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Totals for each game that has achievements.
    pub fn achievement_progress(&self, now: i64) -> Result<Vec<Progress>> {
        let mut sql = "SELECT game_id, COUNT(*), SUM(unlocked > 0), MAX(unlocked), SUM(CASE WHEN unlocked > 0 THEN points ELSE 0 END),
             MAX(points) > 0, SUM(unlocked > 1 AND unlocked > ?1), SUM(unlocked > 1 AND unlocked > ?2 AND unlocked <= ?1),
             MIN(CASE WHEN unlocked > 0 THEN percent END)"
            .to_string();
        let mut from = None;
        for to in RARITY.into_iter().map(Some).chain([None]) {
            let part = |op: &str, v: Option<f32>| v.map_or(String::new(), |v| format!(" AND percent {op} {v}"));
            // NULL when no achievement has a share.
            sql += &format!(", COALESCE(SUM(unlocked > 0 AND percent IS NOT NULL{}{}), 0)", part(">=", from), part("<", to));
            from = to;
        }
        for t in TROPHIES {
            sql += &format!(", SUM(unlocked > 0 AND trophy = '{t}')");
        }
        let mut st = self.conn.prepare(&(sql + " FROM achievements GROUP BY game_id"))?;
        const MONTH: i64 = 30 * 86_400;
        let rows = st.query_map([now - MONTH, now - 2 * MONTH], |r| {
            let mut p = Progress {
                game: r.get(0)?,
                total: r.get(1)?,
                unlocked: r.get(2)?,
                last: r.get(3)?,
                points: r.get(4)?,
                has_points: r.get(5)?,
                recent: r.get(6)?,
                before: r.get(7)?,
                rarest: r.get(8)?,
                ..Default::default()
            };
            for (i, n) in p.rarity.iter_mut().chain(&mut p.trophies).enumerate() {
                *n = r.get(9 + i)?;
            }
            Ok(p)
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn achievement_state(&self, id: i64) -> Result<Option<AchState>> {
        Ok(self
            .conn
            .query_row(
                "SELECT fetched, schema_at, total, unlocked, error FROM achievement_state WHERE game_id = ?1",
                [id],
                |r| Ok(AchState { fetched: r.get(0)?, schema_at: r.get(1)?, total: r.get(2)?, unlocked: r.get(3)?, error: r.get(4)? }),
            )
            .optional()?)
    }

    /// Stores a fetch. Returns false when a partial (unlocks-only) result doesn't match the cache,
    /// i.e. a full fetch is needed.
    pub fn save_achievements(&mut self, id: i64, f: &Fetched) -> Result<bool> {
        let now = crate::now();
        // Immediate: the unlock-only path reads then writes, which a deferred lock can't upgrade under contention.
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let schema_at = match f {
            Fetched::None => {
                tx.execute("DELETE FROM achievements WHERE game_id = ?1", [id])?;
                now
            }
            Fetched::List { items, full: true } => {
                // A description or rarity that's missing this time (its request can fail) stays.
                let old: std::collections::HashMap<(String, String), String> = tx
                    .prepare("SELECT key, name, description FROM achievements WHERE game_id = ?1 AND description != ''")?
                    .query_map([id], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                let old_pct: std::collections::HashMap<String, f32> = tx
                    .prepare("SELECT key, percent FROM achievements WHERE game_id = ?1 AND percent IS NOT NULL")?
                    .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                tx.execute("DELETE FROM achievements WHERE game_id = ?1", [id])?;
                for (i, a) in items.iter().enumerate() {
                    let kept = old.get(&(a.key.clone(), a.name.clone())).filter(|_| a.description.is_empty());
                    tx.execute(
                        "INSERT OR REPLACE INTO achievements (game_id, key, ord, name, description, icon, icon_locked, hidden, unlocked, percent, points, trophy)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                        params![id, a.key, i as i64, a.name, kept.unwrap_or(&a.description), a.icon, a.icon_locked, a.hidden, a.unlocked, a.percent.or(old_pct.get(&a.key).copied()), a.points, a.trophy],
                    )?;
                }
                now
            }
            Fetched::List { items, full: false } => {
                let cached: i64 = tx.query_row("SELECT COUNT(*) FROM achievements WHERE game_id = ?1", [id], |r| r.get(0))?;
                let mut hit = 0;
                for a in items {
                    hit += tx.execute(
                        "UPDATE achievements SET unlocked = ?3 WHERE game_id = ?1 AND key = ?2",
                        params![id, a.key, a.unlocked],
                    )?;
                }
                if hit != items.len() || cached != items.len() as i64 {
                    return Ok(false);
                }
                tx.query_row("SELECT schema_at FROM achievement_state WHERE game_id = ?1", [id], |r| r.get(0))
                    .optional()?
                    .unwrap_or(0)
            }
        };
        tx.execute(
            "INSERT OR REPLACE INTO achievement_state (game_id, fetched, schema_at, total, unlocked, error)
             SELECT ?1, ?2, ?3, COUNT(*), COALESCE(SUM(unlocked > 0), 0), NULL FROM achievements WHERE game_id = ?1",
            params![id, now, schema_at],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Marks cached achievements as unlocked at these times, by key; ones already unlocked stay. Returns how many are new.
    pub fn add_unlocks(&mut self, id: i64, times: &std::collections::HashMap<String, i64>) -> Result<usize> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut n = 0;
        for (k, t) in times {
            n += tx.execute("UPDATE achievements SET unlocked = ?3 WHERE game_id = ?1 AND key = ?2 COLLATE NOCASE AND unlocked = 0", params![id, k, t])?;
        }
        if n > 0 {
            tx.execute(
                "UPDATE achievement_state SET unlocked = (SELECT COUNT(*) FROM achievements WHERE game_id = ?1 AND unlocked > 0) WHERE game_id = ?1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Records a fetch that got nothing usable (e.g. private profile), keeping any cached list.
    pub fn save_achievement_error(&self, id: i64, error: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO achievement_state (game_id, fetched, error) VALUES (?1, ?2, ?3)
             ON CONFLICT(game_id) DO UPDATE SET fetched = excluded.fetched, error = excluded.error",
            params![id, crate::now(), error],
        )?;
        Ok(())
    }

    /// Next game needing achievement work: played and never fetched or played since, or (RA) not looked up yet.
    pub fn achievements_due(&self, steam: bool, ra: bool) -> Result<Option<Game>> {
        let sql = format!(
            "SELECT {COLS} FROM games g LEFT JOIN achievement_state s ON s.game_id = g.id
             WHERE (?1 AND g.source = 'steam' AND (g.playtime_min > 0 OR g.last_played > 0)
                    AND (s.game_id IS NULL OR g.last_played > s.fetched))
                OR (?2 AND g.source = 'custom' AND g.platform IS NOT NULL AND (g.ra_id IS NULL AND NOT EXISTS
                        (SELECT 1 FROM store_links l WHERE l.game_id = g.id AND l.store IN ('GOG', 'Xbox', 'PlayStation', 'EA App'))
                    OR (g.ra_id > 0 AND (g.playtime_min > 0 OR g.last_played > 0)
                        AND (s.game_id IS NULL OR g.last_played > s.fetched))))
             ORDER BY g.ra_id IS NOT NULL, g.last_played DESC LIMIT 1"
        );
        Ok(self.conn.query_row(&sql, params![steam, ra], Self::row).optional()?)
    }

    /// Games whose achievements come from a store (all, or only `id`): linked ones without a RetroAchievements match.
    /// One store each: the game's own one if it's linked to several.
    pub fn store_achievement_games(&self, id: Option<i64>) -> Result<Vec<StoreAch>> {
        let mut st = self.conn.prepare_cached(
            "SELECT g.id, l.store, l.store_id, s.stamp FROM store_links l JOIN games g ON g.id = l.game_id
             LEFT JOIN achievement_state s ON s.game_id = g.id
             WHERE l.store IN ('GOG', 'Xbox', 'PlayStation', 'EA App') AND g.source = 'custom' AND COALESCE(g.ra_id, 0) <= 0
                AND (?1 IS NULL OR g.id = ?1)
             ORDER BY g.id, l.store = COALESCE(g.store, '') DESC, l.store, l.store_id",
        )?;
        let rows = st.query_map([id], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?)))?;
        let mut out: Vec<StoreAch> = Vec::new();
        for r in rows {
            let (game, store, store_id, stamp) = r?;
            let Some(store) = crate::stores::Store::from_name(&store) else { continue };
            match out.last_mut().filter(|l| l.game == game) {
                Some(l) if l.store == store => l.store_ids.push(store_id),
                Some(_) => {}
                None => out.push(StoreAch { game, store, store_ids: vec![store_id], stamp }),
            }
        }
        Ok(out)
    }

    /// Remembers what the store said when the game's achievements were saved (any later save clears it).
    pub fn set_achievement_stamp(&self, id: i64, stamp: &str) -> Result<()> {
        self.conn.execute("UPDATE achievement_state SET stamp = ?2 WHERE game_id = ?1", params![id, stamp])?;
        Ok(())
    }

    /// Sets the RetroAchievements game; a different game's cached achievements are dropped.
    pub fn set_ra_id(&self, id: i64, ra: i64) -> Result<()> {
        let old: Option<i64> = self.conn.query_row("SELECT ra_id FROM games WHERE id = ?1", [id], |r| r.get(0))?;
        if old != Some(ra) {
            self.conn.execute("UPDATE games SET ra_id = ?2 WHERE id = ?1", params![id, ra])?;
            self.conn.execute("DELETE FROM achievements WHERE game_id = ?1", [id])?;
            self.conn.execute("DELETE FROM achievement_state WHERE game_id = ?1", [id])?;
        }
        Ok(())
    }

    /// Fills metadata fields only where they are still empty, so user edits win.
    pub fn save_metadata(&self, id: i64, m: &Metadata, matched_appid: Option<u32>) -> Result<()> {
        self.conn.execute(
            "UPDATE games SET
                description = COALESCE(description, ?2), developer = COALESCE(developer, ?3),
                publisher = COALESCE(publisher, ?4), release_date = COALESCE(release_date, ?5),
                genres = COALESCE(genres, ?6), series = COALESCE(series, ?8),
                critic_score = COALESCE(critic_score, ?9), community_score = COALESCE(community_score, ?10), meta_state = 1,
                tags = CASE WHEN tags IS NULL OR TRIM(tags) = '' THEN ?11 ELSE tags END,
                source_id = CASE WHEN source = 'custom' AND ?7 IS NOT NULL THEN ?7 ELSE source_id END
             WHERE id = ?1",
            params![
                id, m.description, m.developer, m.publisher, m.release_date, m.genres,
                matched_appid.map(|a| a.to_string()), m.series, m.critic_score, m.community_score, m.tags
            ],
        )?;
        Ok(())
    }

    pub fn set_meta_state(&self, id: i64, st: i32) -> Result<()> {
        self.conn.execute("UPDATE games SET meta_state = ?2 WHERE id = ?1", params![id, st])?;
        Ok(())
    }

    pub fn set_cover_state(&self, id: i64, has_cover: bool, has_hero: Option<bool>, st: i32) -> Result<()> {
        self.conn.execute(
            "UPDATE games SET has_cover = ?2, has_hero = COALESCE(?3, has_hero), cover_state = ?4 WHERE id = ?1",
            params![id, has_cover, has_hero, st],
        )?;
        Ok(())
    }

    pub fn set_favorite(&self, id: i64, fav: bool) -> Result<()> {
        self.conn.execute("UPDATE games SET favorite = ?2 WHERE id = ?1", params![id, fav])?;
        Ok(())
    }

    /// One more launch from Gamut.
    pub fn count_launch(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE games SET play_count = play_count + 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Hand-edited totals (no session rows: these aren't plays).
    pub fn set_play_stats(&self, id: i64, playtime_min: i64, play_count: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE games SET playtime_min = ?2, play_count = ?3 WHERE id = ?1",
            params![id, playtime_min.max(0), play_count.max(0)],
        )?;
        Ok(())
    }

    /// Per-game Special K / ReShade overrides (None = follow Settings).
    /// DLSS file updates for one game: None = the global setting, Some(false) = never.
    pub fn set_dlss(&self, id: i64, on: Option<bool>) -> Result<()> {
        self.conn.execute("UPDATE games SET dlss = ?2 WHERE id = ?1", params![id, on])?;
        Ok(())
    }

    pub fn set_hooks(&self, id: i64, specialk: Option<bool>, reshade: Option<bool>) -> Result<()> {
        self.conn.execute("UPDATE games SET specialk = ?2, reshade = ?3 WHERE id = ?1", params![id, specialk, reshade])?;
        Ok(())
    }

    /// Installed non-Steam games without a size yet.
    pub fn without_size(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare("SELECT id FROM games WHERE installed = 1 AND install_size IS NULL AND source != 'steam'")?;
        let ids = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    pub fn set_install_size(&self, id: i64, bytes: Option<i64>) -> Result<()> {
        self.conn.execute("UPDATE games SET install_size = ?2 WHERE id = ?1", params![id, bytes])?;
        Ok(())
    }

    pub fn set_save_dir(&self, id: i64, dir: &str) -> Result<()> {
        self.conn.execute("UPDATE games SET save_dir = ?2 WHERE id = ?1", params![id, dir])?;
        Ok(())
    }

    /// Cached HowLongToBeat entry: (hltb id, main, main+extra, completionist seconds, fetched); id 0 = not found.
    pub fn hltb(&self, id: i64) -> Result<Option<crate::hltb::Times>> {
        Ok(self
            .conn
            .query_row("SELECT hltb_id, main, plus, full, fetched FROM hltb WHERE game_id = ?1", [id], |r| {
                Ok(crate::hltb::Times { id: r.get(0)?, main: r.get(1)?, plus: r.get(2)?, full: r.get(3)?, fetched: r.get(4)? })
            })
            .optional()?)
    }

    /// Every cached HowLongToBeat entry, by game.
    pub fn hltb_all(&self) -> Result<std::collections::HashMap<i64, crate::hltb::Times>> {
        let mut st = self.conn.prepare("SELECT game_id, hltb_id, main, plus, full, fetched FROM hltb")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, crate::hltb::Times { id: r.get(1)?, main: r.get(2)?, plus: r.get(3)?, full: r.get(4)?, fetched: r.get(5)? })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Shown games never looked up on HowLongToBeat (id, name): installed and recently played first.
    pub fn without_hltb(&self) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(
            "SELECT id, name FROM games WHERE hidden = 0 AND id NOT IN (SELECT game_id FROM hltb) ORDER BY installed DESC, last_played DESC, id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_hltb(&self, id: i64, t: &crate::hltb::Times) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO hltb (game_id, hltb_id, main, plus, full, fetched) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, t.id, t.main, t.plus, t.full, t.fetched],
        )?;
        Ok(())
    }

    /// Sets the tags of a game that has none; true when it did.
    pub fn fill_tags(&self, id: i64, tags: &str) -> Result<bool> {
        Ok(self.conn.execute("UPDATE games SET tags = ?2 WHERE id = ?1 AND (tags IS NULL OR TRIM(tags) = '')", params![id, tags])? > 0)
    }

    /// Whether `first_time(key)` was called before.
    pub fn seen(&self, key: &str) -> Result<bool> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM meta WHERE key = ?1", [key], |r| r.get::<_, i64>(0))? > 0)
    }

    /// Whether this is the first call with `key`, which is remembered.
    pub fn first_time(&self, key: &str) -> Result<bool> {
        Ok(self.conn.execute("INSERT OR IGNORE INTO meta (key, value) VALUES (?1, 1)", [key])? > 0)
    }

    pub fn set_hidden(&self, id: i64, hidden: bool) -> Result<()> {
        self.conn.execute("UPDATE games SET hidden = ?2 WHERE id = ?1", params![id, hidden])?;
        Ok(())
    }

    /// Runs `f` in one transaction (or the one already open).
    pub fn atomic<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        if !self.conn.is_autocommit() {
            return f();
        }
        let tx = self.conn.unchecked_transaction()?;
        let v = f()?;
        tx.commit()?;
        Ok(v)
    }

    pub fn add_playtime(&self, id: i64, minutes: i64, when: i64) -> Result<()> {
        self.atomic(|| self.add_playtime_now(id, minutes, when))
    }

    fn add_playtime_now(&self, id: i64, minutes: i64, when: i64) -> Result<()> {
        let tx = &self.conn;
        // A Steam game started through an action: what a scan logged meanwhile isn't added again.
        let logged: i64 = tx.query_row(
            "SELECT COALESCE(SUM(s.minutes), 0) FROM sessions s JOIN games g ON g.id = s.game_id
             WHERE s.game_id = ?1 AND g.source = 'steam' AND s.kind = 1
             AND s.start >= ?2 - 900 AND s.start < ?2 + ?3 * 60 AND s.start + s.minutes * 60 > ?2",
            params![id, when, minutes],
            |r| r.get(0),
        )?;
        let minutes = (minutes - logged).max(0);
        let n = tx.execute(
            "UPDATE games SET playtime_min = playtime_min + ?2, last_played = MAX(last_played, ?3) WHERE id = ?1",
            params![id, minutes, when],
        )?;
        // A game deleted meanwhile gets no session.
        if minutes > 0 && n > 0 {
            tx.execute(
                "INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, ?3, 0)",
                params![id, when, minutes],
            )?;
        }
        Ok(())
    }

    /// Play sessions starting at or after `since`: (game id, start, minutes).
    pub fn sessions_since(&self, since: i64) -> Result<Vec<(i64, i64, i64)>> {
        let mut st = self.conn.prepare("SELECT game_id, start, minutes FROM sessions WHERE start >= ?1 ORDER BY start")?;
        let rows = st.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces Playnite Game Activity sessions (kind 2) from (Playnite id, start, minutes), skipping ones that
    /// overlap Gamut's or Steam's (an hour's slack for Steam's approximate starts). Returns (sessions, games).
    pub fn import_activity(&mut self, list: &[(String, i64, i64)]) -> Result<(usize, usize)> {
        self.atomic(|| {
            let c = &self.conn;
            let mut find = c.prepare("SELECT id FROM games WHERE playnite_id = ?1")?;
            let mut clear = c.prepare("DELETE FROM sessions WHERE game_id = ?1 AND kind = 2")?;
            let mut busy = c.prepare(
                "SELECT 1 FROM sessions WHERE game_id = ?1 AND kind IN (0, 1, 4)
                 AND start < ?3 + (kind = 1) * 3600 AND start + MAX(minutes, 1) * 60 + (kind = 1) * 3600 > ?2",
            )?;
            let mut add = c.prepare("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, ?3, 2)")?;
            let (mut ids, mut games, mut n) = (HashMap::new(), HashSet::new(), 0);
            for (pid, start, mins) in list.iter().filter(|s| s.2 > 0) {
                let id = match ids.get(pid) {
                    Some(id) => *id,
                    None => {
                        let id: Option<i64> = find.query_row([pid], |r| r.get(0)).optional()?;
                        if let Some(id) = id {
                            clear.execute([id])?;
                        }
                        *ids.entry(pid.clone()).or_insert(id)
                    }
                };
                let Some(id) = id else { continue };
                if busy.exists(params![id, start, start + mins * 60])? {
                    continue;
                }
                add.execute(params![id, start, mins])?;
                games.insert(id);
                n += 1;
            }
            Ok((n, games.len()))
        })
    }

    /// One game's play sessions, newest first: (start, minutes, kind).
    pub fn game_sessions(&self, id: i64) -> Result<Vec<(i64, i64, i64)>> {
        let mut st = self.conn.prepare("SELECT start, minutes, kind FROM sessions WHERE game_id = ?1 ORDER BY start DESC, id DESC")?;
        let rows = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The stored IGDB match: None = not looked up, Some(0) = no confident match.
    pub fn igdb_id(&self, id: i64) -> Result<Option<i64>> {
        Ok(self.conn.query_row("SELECT igdb_id FROM igdb_match WHERE game_id = ?1", [id], |r| r.get(0)).optional()?)
    }

    #[cfg(test)]
    pub fn set_meta_for_test(&self, key: &str, v: i64) {
        self.conn.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![key, v]).unwrap();
    }

    /// A number kept in the `meta` table.
    pub fn meta_value(&self, key: &str) -> Result<Option<i64>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_meta_value(&self, key: &str, v: i64) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![key, v])?;
        Ok(())
    }

    pub fn steam_art(&self, id: i64, kind: i32) -> Result<Option<crate::steam_art::Taken>> {
        Ok(self
            .conn
            .query_row("SELECT src, len, mtime, hash FROM steam_art WHERE game_id = ?1 AND kind = ?2", params![id, kind], |r| {
                Ok(crate::steam_art::Taken { src: r.get(0)?, len: r.get(1)?, mtime: r.get(2)?, hash: r.get(3)? })
            })
            .optional()?)
    }

    pub fn steam_art_all(&self) -> Result<Vec<(i64, i32, crate::steam_art::Taken)>> {
        let mut st = self.conn.prepare("SELECT game_id, kind, src, len, mtime, hash FROM steam_art")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, crate::steam_art::Taken { src: r.get(2)?, len: r.get(3)?, mtime: r.get(4)?, hash: r.get(5)? })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_steam_art(&self, id: i64, kind: i32, t: &crate::steam_art::Taken) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO steam_art (game_id, kind, src, len, mtime, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, kind, t.src, t.len, t.mtime, t.hash],
        )?;
        Ok(())
    }

    pub fn forget_steam_art(&self, id: i64, kind: i32) -> Result<()> {
        self.conn.execute("DELETE FROM steam_art WHERE game_id = ?1 AND kind = ?2", params![id, kind])?;
        Ok(())
    }

    /// The JAST Store product the user picked for a game.
    pub fn jast_code(&self, id: i64) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT code FROM jast_match WHERE game_id = ?1", [id], |r| r.get(0)).optional()?)
    }

    pub fn set_jast_code(&self, id: i64, code: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO jast_match (game_id, code) VALUES (?1, ?2)", params![id, code])?;
        Ok(())
    }

    pub fn set_igdb_id(&self, id: i64, igdb: i64) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO igdb_match (game_id, igdb_id) VALUES (?1, ?2)", params![id, igdb])?;
        Ok(())
    }

    /// True when `igdb_requeue` already ran for this Client ID.
    pub fn igdb_requeued(&self, creds: &str) -> Result<bool> {
        let seen: Option<i64> =
            self.conn.query_row("SELECT value FROM meta WHERE key = 'igdb_client'", [], |r| r.get(0)).optional()?;
        Ok(seen == Some(client_hash(creds)))
    }

    /// Once per new IGDB credentials (`creds` = id + secret; only a hash is kept): requeues custom games with gaps (metadata or cover) so IGDB can
    /// fill them, and forgets earlier "no match" results. Returns how many games were requeued.
    pub fn igdb_requeue(&mut self, creds: &str) -> Result<usize> {
        let h = client_hash(creds);
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let seen: Option<i64> = tx.query_row("SELECT value FROM meta WHERE key = 'igdb_client'", [], |r| r.get(0)).optional()?;
        if seen == Some(h) {
            return Ok(0);
        }
        tx.execute("DELETE FROM igdb_match WHERE igdb_id = 0", [])?;
        let n = tx.execute(
            "UPDATE games SET meta_state = 0 WHERE source = 'custom' AND meta_state != 0 AND (meta_state = 2
             OR description IS NULL OR developer IS NULL OR genres IS NULL OR release_date IS NULL)",
            [],
        )? + tx.execute("UPDATE games SET cover_state = 0 WHERE source = 'custom' AND has_cover = 0 AND cover_state = 2", [])?;
        tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('igdb_client', ?1)", [h])?;
        tx.commit()?;
        Ok(n)
    }

    /// When session logging began (first session or first API scan), if it has.
    pub fn stats_since(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MIN(t) FROM (SELECT MIN(start) AS t FROM sessions UNION ALL SELECT value FROM meta WHERE key = 'steam_scan_first')",
            [],
            |r| r.get(0),
        )?)
    }

    /// Every unlock time: (game id, unix time).
    pub fn unlock_times(&self) -> Result<Vec<(i64, i64)>> {
        let mut st = self.conn.prepare("SELECT game_id, unlocked FROM achievements WHERE unlocked > 1")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Status changes from `since` on, oldest first: (game id, status, unix time, status before, made in bulk by an import).
    pub fn status_changes(&self, since: i64) -> Result<Vec<(i64, String, i64, String, bool)>> {
        let mut st = self.conn.prepare("SELECT game_id, status, at, COALESCE(old, ''), quiet FROM status_log WHERE at >= ?1 ORDER BY at, rowid")?;
        let rows = st.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, i64>(4)? != 0)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// When a kind of logging began, e.g. `status_log_since`.
    pub fn logging_since(&self, key: &str) -> Result<Option<i64>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    /// Play sessions with their kind: (game id, start, minutes, kind).
    pub fn sessions_with_kind(&self) -> Result<Vec<(i64, i64, i64, i64)>> {
        let mut st = self.conn.prepare("SELECT game_id, start, minutes, kind FROM sessions ORDER BY start")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Unlocked achievements with a known time: (game id, name, unix time, percent of players, icon URL).
    pub fn unlocks_detailed(&self) -> Result<Vec<(i64, String, i64, Option<f64>, String)>> {
        let mut st = self.conn.prepare("SELECT game_id, name, unlocked, percent, icon FROM achievements WHERE unlocked > 1")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Achievements unlocked after `t`, newest first, with their game ids.
    pub fn unlocks_after(&self, t: i64, limit: i64) -> Result<Vec<(i64, Achievement)>> {
        let mut st = self.conn.prepare(&format!("SELECT {ACH_COLS}, game_id FROM achievements WHERE unlocked > ?1 ORDER BY unlocked DESC LIMIT ?2"))?;
        let rows = st.query_map([t.max(1), limit], |r| Ok((r.get(10)?, Self::ach_row(r)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Games with every achievement unlocked: (game id, count, last unlock time; 1 when undated).
    pub fn completed_sets(&self) -> Result<Vec<(i64, i64, i64)>> {
        let mut st = self.conn.prepare(
            "SELECT game_id, COUNT(*), MAX(unlocked) FROM achievements GROUP BY game_id HAVING COUNT(*) > 0 AND MIN(unlocked) > 0",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Re-queues a game for scraping. `force` also clears scraped fields.
    pub fn requeue(&self, id: i64, force: bool) -> Result<()> {
        if force {
            self.conn.execute(
                "UPDATE games SET cover_state = 0, meta_state = 0, description = NULL, developer = NULL,
                 publisher = NULL, release_date = NULL, genres = NULL WHERE id = ?1",
                [id],
            )?;
            // A forced refresh retries IGDB too when it found nothing before.
            self.conn.execute("DELETE FROM igdb_match WHERE game_id = ?1 AND igdb_id = 0", [id])?;
        } else {
            self.conn
                .execute("UPDATE games SET cover_state = 0, meta_state = 0 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// Replaces descriptions of Playnite-imported games (by Playnite id) with `new` ones, only where
    /// the current text is empty or the same apart from images, so edits made in Gamut are kept.
    /// Returns (updated, kept because edited).
    pub fn refresh_descriptions(&mut self, new: &[(String, String)]) -> Result<(usize, usize)> {
        let tx = self.conn.transaction()?;
        let (mut updated, mut kept) = (0, 0);
        {
            let mut get = tx.prepare("SELECT id, description FROM games WHERE playnite_id = ?1")?;
            let mut set = tx.prepare("UPDATE games SET description = ?2 WHERE id = ?1")?;
            for (pid, desc) in new {
                let Some((id, cur)) = get.query_row([pid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))).optional()? else {
                    continue;
                };
                match cur {
                    Some(c) if c == *desc => {}
                    Some(c) if crate::scrape::text_only(&c) != crate::scrape::text_only(desc) => kept += 1,
                    _ => {
                        set.execute(params![id, desc])?;
                        updated += 1;
                    }
                }
            }
        }
        tx.commit()?;
        Ok((updated, kept))
    }

    /// Fills Playnite's extras (links, notes, user score…) where the game has none; ids in `games` order
    /// (None = not in the library) and whether anything changed.
    pub fn import_extras(&mut self, games: &[&Game]) -> Result<Vec<(Option<i64>, bool)>> {
        let tx = self.conn.transaction()?;
        let mut out = Vec::new();
        {
            let mut get = tx.prepare("SELECT id FROM games WHERE playnite_id = ?1")?;
            let mut set = tx.prepare(
                "UPDATE games SET sort_name = COALESCE(sort_name, ?2), user_score = COALESCE(user_score, ?3),
                 notes = COALESCE(notes, ?4), links = COALESCE(links, ?5), actions = COALESCE(actions, ?6),
                 install_size = COALESCE(install_size, ?7), display = COALESCE(display, ?8), manual = COALESCE(manual, ?9),
                 age_rating = COALESCE(age_rating, ?10), region = COALESCE(region, ?11), features = COALESCE(features, ?12)
                 WHERE id = ?1 AND (sort_name IS NOT COALESCE(sort_name, ?2) OR user_score IS NOT COALESCE(user_score, ?3)
                   OR notes IS NOT COALESCE(notes, ?4) OR links IS NOT COALESCE(links, ?5) OR actions IS NOT COALESCE(actions, ?6)
                   OR install_size IS NOT COALESCE(install_size, ?7) OR display IS NOT COALESCE(display, ?8)
                   OR manual IS NOT COALESCE(manual, ?9) OR age_rating IS NOT COALESCE(age_rating, ?10)
                   OR region IS NOT COALESCE(region, ?11) OR features IS NOT COALESCE(features, ?12))",
            )?;
            for g in games {
                let Some(pid) = &g.playnite_id else {
                    out.push((None, false));
                    continue;
                };
                let id: Option<i64> = get.query_row([pid], |r| r.get(0)).optional()?;
                let changed = match id {
                    Some(id) => {
                        set.execute(params![
                            id, g.sort_name, g.user_score, g.notes, g.links, g.actions, g.install_size, g.display,
                            g.manual, g.age_rating, g.region, g.features
                        ])? > 0
                    }
                    None => false,
                };
                out.push((id, changed));
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Upserts Playnite games in one transaction and returns their row ids (same order).
    /// Merge: playtime/last played/play count take the max, added the min, favorite/hidden are OR'd,
    /// Playnite's metadata wins where it has a value.
    pub fn import_playnite(&mut self, games: &[Game]) -> Result<Vec<i64>> {
        const SHARED: &str = "
            playtime_min = MAX(playtime_min, excluded.playtime_min),
            last_played = MAX(last_played, excluded.last_played),
            added = CASE WHEN excluded.added > 0 AND (added = 0 OR excluded.added < added) THEN excluded.added ELSE added END,
            play_count = MAX(play_count, excluded.play_count),
            favorite = favorite OR excluded.favorite,
            hidden = hidden OR excluded.hidden,
            playnite_id = excluded.playnite_id,
            platform = COALESCE(excluded.platform, platform),
            store = COALESCE(excluded.store, store),
            completion = COALESCE(excluded.completion, completion),
            critic_score = COALESCE(excluded.critic_score, critic_score),
            community_score = COALESCE(excluded.community_score, community_score),
            tags = COALESCE(excluded.tags, tags),
            series = COALESCE(excluded.series, series),
            specialk = COALESCE(excluded.specialk, specialk),
            description = COALESCE(excluded.description, description),
            developer = COALESCE(excluded.developer, developer),
            publisher = COALESCE(excluded.publisher, publisher),
            release_date = COALESCE(excluded.release_date, release_date),
            genres = COALESCE(excluded.genres, genres)";
        let insert = "INSERT INTO games (source, source_id, name, installed, install_dir, exe, args, work_dir,
                playtime_min, last_played, added, play_count, favorite, hidden, playnite_id, platform, store,
                completion, critic_score, community_score, tags, series, description, developer, publisher,
                release_date, genres, meta_state, cover_state, specialk)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20,
                ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)";
        let steam_sql = format!(
            "{insert} ON CONFLICT(source_id) WHERE source = 'steam' DO UPDATE SET {SHARED},
                meta_state = CASE WHEN excluded.description IS NOT NULL THEN 1 ELSE meta_state END
             RETURNING id"
        );
        let custom_sql = format!(
            "{insert} ON CONFLICT(playnite_id) WHERE playnite_id IS NOT NULL DO UPDATE SET {SHARED},
                name = excluded.name, installed = excluded.installed, install_dir = excluded.install_dir,
                exe = excluded.exe, args = excluded.args, work_dir = excluded.work_dir
             RETURNING id"
        );
        let tx = self.conn.transaction()?;
        let mark = last_status(&tx)?;
        let mut ids = Vec::with_capacity(games.len());
        {
            let mut steam = tx.prepare(&steam_sql)?;
            let mut custom = tx.prepare(&custom_sql)?;
            for g in games {
                let st = if g.source == Source::Steam { &mut steam } else { &mut custom };
                // Imported custom games skip the scrapers: art comes from Playnite (cover_state 2 until copied).
                let cover_state = if g.source == Source::Steam { state::PENDING } else { state::NOT_FOUND };
                let id = st.query_row(
                    params![
                        g.source.as_str(), g.source_id, g.name, g.installed, g.install_dir, g.exe, g.args, g.work_dir,
                        g.playtime_min, g.last_played, g.added, g.play_count, g.favorite, g.hidden, g.playnite_id,
                        g.platform, g.store, g.completion, g.critic_score, g.community_score, g.tags, g.series,
                        g.description, g.developer, g.publisher, g.release_date, g.genres, g.meta_state, cover_state,
                        g.specialk
                    ],
                    |r| r.get(0),
                )?;
                ids.push(id);
            }
        }
        quiet_bulk(&tx, mark)?;
        tx.commit()?;
        Ok(ids)
    }

    /// Records imported art: (id, cover copied, background copied, cover has the wrong shape).
    /// Anything still missing a cover or banner goes to the art queue.
    pub fn apply_imported_art(&mut self, results: &[(i64, bool, bool, bool)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for &(id, cover, hero, weak) in results {
            tx.execute(
                "UPDATE games SET has_cover = has_cover OR ?2, has_hero = has_hero OR ?3,
                    cover_state = CASE
                        WHEN ?2 AND ?4 THEN 3
                        WHEN ?2 AND NOT (has_hero OR ?3) THEN 0
                        WHEN ?2 THEN 1
                        WHEN has_cover = 0 THEN 0
                        ELSE cover_state END
                 WHERE id = ?1",
                params![id, cover, hero, weak],
            )?;
        }
        // Imported games Playnite had no art for at all.
        tx.execute(
            "UPDATE games SET cover_state = 0 WHERE playnite_id IS NOT NULL AND has_cover = 0 AND cover_state = 2",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Retries every game whose cover wasn't found (e.g. after adding a SteamGridDB key).
    pub fn retry_missing_covers(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE games SET cover_state = 0 WHERE cover_state = ?1",
            [state::NOT_FOUND],
        )?)
    }
}

/// FNV-1a of the trimmed credentials (the meta table holds integers).
fn client_hash(id: &str) -> i64 {
    id.trim().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_status_changes() {
        let dir = std::env::temp_dir().join(format!("gamut-status-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let names: Vec<_> = (0..6).map(|i| (format!("G{i}"), format!("g{i}.exe"), None, String::new())).collect();
        lib.add_scanned(&names, "").unwrap();
        let ids: Vec<i64> = lib.all().unwrap().iter().map(|g| g.id).collect();
        let set = |lib: &Library, id: i64, s: &str| lib.conn.execute("UPDATE games SET completion = ?2 WHERE id = ?1", params![id, s]).unwrap();
        set(&lib, ids[0], "Beaten");
        set(&lib, ids[0], " Beaten ");
        set(&lib, ids[0], "Completed");
        let dated = |lib: &Library| lib.status_changes(0).unwrap().into_iter().filter(|l| !l.4).collect::<Vec<_>>();
        let log = dated(&lib);
        assert_eq!(log.iter().map(|l| (l.1.as_str(), l.3.as_str())).collect::<Vec<_>>(), [("Beaten", ""), ("Completed", "Beaten")]);
        // A bulk Steam "Finished" sync is marked quiet; a single newly finished game isn't.
        assert_eq!(lib.mark_beaten(&ids[1..6]).unwrap(), 5);
        assert_eq!((dated(&lib).len(), lib.status_changes(0).unwrap().len()), (2, 7));
        lib.conn.execute("DELETE FROM steam_beaten", []).unwrap();
        set(&lib, ids[1], "Playing");
        assert_eq!(lib.mark_beaten(&ids[1..2]).unwrap(), 1);
        assert_eq!(dated(&lib).len(), 4);
        // Opening again keeps the trigger (and doesn't log twice).
        drop(Library::open(&dir.join("t.db")).unwrap());
        set(&lib, ids[2], "Playing");
        assert_eq!(dated(&lib).len(), 5);
        assert!(lib.logging_since("status_log_since").unwrap().is_some());
        lib.delete(ids[0]).unwrap();
        assert!(lib.status_changes(0).unwrap().iter().all(|l| l.0 != ids[0]));
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_rolls_back_and_playtime_skips_deleted_games() {
        let dir = std::env::temp_dir().join(format!("gamut-atomic-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        lib.add_scanned(&[("A".to_string(), "a.exe".to_string(), None, String::new())], "").unwrap();
        let id = lib.all().unwrap()[0].id;
        let r: Result<()> = lib.atomic(|| {
            lib.set_favorite(id, true)?;
            anyhow::bail!("stop")
        });
        assert!(r.is_err());
        assert!(!lib.get(id).unwrap().unwrap().favorite);
        // Nested: runs in the open one.
        lib.atomic(|| lib.atomic(|| lib.set_favorite(id, true))).unwrap();
        assert!(lib.get(id).unwrap().unwrap().favorite);
        lib.add_playtime(id, 5, 100).unwrap();
        lib.delete(id).unwrap();
        lib.add_playtime(id, 7, 200).unwrap();
        assert!(lib.sessions_since(0).unwrap().is_empty());
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collections_round_trip() {
        let dir = std::env::temp_dir().join(format!("gamut-coll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let _ = std::fs::remove_file(&path);
        let mut lib = Library::open(&path).unwrap();
        let rows = vec![
            ("A".to_string(), "a.exe".to_string(), None, String::new()),
            ("B".to_string(), "b.exe".to_string(), None, String::new()),
        ];
        lib.add_scanned(&rows, "").unwrap();
        let ids: Vec<i64> = lib.all().unwrap().iter().map(|g| g.id).collect();
        let fav = lib.create_collection("Finished", None).unwrap();
        let rule = Rule { tag: "VR".into(), ..Default::default() };
        let vr = lib.create_collection("VR", Some(&rule)).unwrap();
        lib.set_in_collection(fav, &ids, true).unwrap();
        lib.set_in_collection(fav, &ids, true).unwrap();
        lib.set_in_collection(fav, &ids[..1], false).unwrap();
        lib.update_collection(fav, "Done", None).unwrap();
        lib.delete(ids[1]).unwrap();
        let all = lib.collections().unwrap();
        let c = all.iter().find(|c| c.id == fav).unwrap();
        assert_eq!((c.name.as_str(), c.games.len(), c.rule.is_none()), ("Done", 0, true));
        assert_eq!(all.iter().find(|c| c.id == vr).unwrap().rule, Some(rule));
        lib.delete_collection(vr).unwrap();
        lib.set_in_collection(fav, &ids[..1], true).unwrap();
        drop(lib);
        // A rebuild keeps collections and their games.
        Library::salvage(&path).unwrap();
        let c = Library::open(&path).unwrap().collections().unwrap();
        assert_eq!((c.len(), c[0].games.len()), (1, 1));
    }

    #[test]
    fn rebuild_keeps_versions() {
        let dir = std::env::temp_dir().join(format!("gamut-versions-rebuild-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let mut lib = Library::open(&path).unwrap();
        let id: Vec<i64> = (0..5).map(|i| lib.add_custom(&Game::new_custom(format!("Star {i}"), None)).unwrap()).collect();
        lib.set_versions(None, Some(id[1]), &id[..3]).unwrap();
        lib.set_versions(None, None, &id[3..]).unwrap();
        lib.skip_versions(&[(id[0], "star".into()), (id[4], "star".into())]).unwrap();
        // Games that can't be recovered.
        lib.conn.execute("DELETE FROM games WHERE id IN (?1, ?2)", [id[2], id[4]]).unwrap();
        drop(lib);
        Library::salvage(&path).unwrap();
        let lib = Library::open(&path).unwrap();
        let g: Vec<_> = lib.versions().unwrap().into_values().collect();
        assert_eq!((g.len(), g[0].main, &g[0].games[..]), (1, Some(id[1]), &id[..2]));
        let rows: i64 = lib.conn.query_row("SELECT COUNT(*) FROM versions", [], |r| r.get(0)).unwrap();
        assert_eq!((rows, lib.version_skips().unwrap()), (2, [(id[0], "star".to_string())].into()));
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rebuild_keeps_play_history_and_markers() {
        let dir = std::env::temp_dir().join(format!("gamut-history-rebuild-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let lib = Library::open(&path).unwrap();
        let (a, b) = (lib.add_custom(&Game::new_custom("A".into(), None)).unwrap(), lib.add_custom(&Game::new_custom("B".into(), None)).unwrap());
        lib.add_playtime(a, 30, 1000).unwrap();
        lib.add_playtime(b, 10, 2000).unwrap();
        lib.set_igdb_id(a, 42).unwrap();
        assert!(lib.first_time("steam_first:x:1").unwrap());
        lib.conn.execute("DELETE FROM games WHERE id = ?1", [b]).unwrap();
        drop(lib);
        Library::salvage(&path).unwrap();
        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.game_sessions(a).unwrap(), [(1000, 30, 0)]);
        assert!(lib.game_sessions(b).unwrap().is_empty(), "ids get reused");
        assert_eq!(lib.igdb_id(a).unwrap(), Some(42));
        assert!(!lib.first_time("steam_first:x:1").unwrap());
        drop(lib);
        // A stale journal next to the damaged file goes aside with it.
        std::fs::write(dir.join("t.db-journal"), b"junk").unwrap();
        Library::salvage(&path).unwrap();
        assert!(!dir.join("t.db-journal").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_scanned_games_with_platform_and_tags() {
        let dir = std::env::temp_dir().join(format!("gamut-scanadd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let _ = std::fs::remove_file(&path);
        let mut lib = Library::open(&path).unwrap();
        let rows = vec![
            ("Celeste".to_string(), r"D:\G\Celeste\Celeste.exe".to_string(), Some(r"D:\G\Celeste".to_string()), " ".to_string()),
            ("Hades".to_string(), r"D:\G\Hades\Hades.exe".to_string(), None, "Roguelike, Fan port".to_string()),
        ];
        assert_eq!(lib.add_scanned(&rows, "PC (Windows)").unwrap(), 2);
        let all = lib.all().unwrap();
        let c = all.iter().find(|g| g.name == "Celeste").unwrap();
        assert_eq!((c.source, c.exe.as_deref(), c.work_dir.as_deref()), (Source::Custom, Some(r"D:\G\Celeste\Celeste.exe"), Some(r"D:\G\Celeste")));
        assert_eq!((c.platform.as_deref(), c.tags.as_deref()), (Some("PC (Windows)"), None));
        assert_eq!(all.iter().find(|g| g.name == "Hades").unwrap().tags.as_deref(), Some("Roguelike, Fan port"));
        let (c, h) = (c.id, all.iter().find(|g| g.name == "Hades").unwrap().id);
        assert_eq!(lib.add_tags(&[(c, "Indie".into()), (h, "fan PORT, Recomp".into())]).unwrap(), 2);
        assert_eq!(lib.add_tags(&[(c, "indie".into())]).unwrap(), 0);
        let all = lib.all().unwrap();
        let tags = |id| all.iter().find(|g| g.id == id).unwrap().tags.clone();
        assert_eq!((tags(c).as_deref(), tags(h).as_deref()), (Some("Indie"), Some("Roguelike, Fan port, Recomp")));
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn first_steam_scan_has_no_added_date() {
        let dir = std::env::temp_dir().join(format!("gamut-added-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let _ = std::fs::remove_file(&path);
        let mut lib = Library::open(&path).unwrap();
        let e = |appid, name: &str| SteamEntry { appid, name: name.into(), installed: true, install_dir: None, size: None, playtime_min: None, last_played: 0 };
        lib.sync_steam(&[e(1, "Old")]).unwrap();
        lib.sync_steam(&[e(1, "Old"), e(2, "New")]).unwrap();
        let added = |n: &str| lib.conn.query_row("SELECT added FROM games WHERE name = ?1", [n], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(added("Old"), 0);
        assert!(added("New") > 0);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_library_at_the_previous_version_gets_the_new_steps() {
        use crate::achievements::{Achievement, Fetched};
        let dir = std::env::temp_dir().join(format!("gamut-mig7-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let id = {
            let mut lib = Library::open(&path).unwrap();
            let id = lib.add_custom(&Game::new_custom("G".into(), None)).unwrap();
            let a = |k: &str, p| Achievement { key: k.into(), name: k.into(), percent: p, ..Default::default() };
            lib.save_achievements(id, &Fetched::List { items: vec![a("old", Some(5.0)), a("new", None)], full: true }).unwrap();
            lib.conn.execute_batch("PRAGMA user_version = 6").unwrap();
            id
        };
        let lib = Library::open(&path).unwrap();
        let v: i64 = lib.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 7);
        let st = lib.achievement_state(id).unwrap().unwrap();
        assert_eq!((st.fetched, st.schema_at), (0, 0), "a list missing some rarity is read again");
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_old_schema_and_merges_playnite() {
        let dir = std::env::temp_dir().join(format!("gamut-mig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        {
            // Schema as shipped before the Playnite columns existed.
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE games (id INTEGER PRIMARY KEY, source TEXT NOT NULL, source_id TEXT NOT NULL DEFAULT '',
                 name TEXT NOT NULL, installed INTEGER NOT NULL DEFAULT 0, install_dir TEXT, exe TEXT, args TEXT,
                 work_dir TEXT, playtime_min INTEGER NOT NULL DEFAULT 0, last_played INTEGER NOT NULL DEFAULT 0,
                 description TEXT, developer TEXT, publisher TEXT, release_date TEXT, genres TEXT,
                 has_cover INTEGER NOT NULL DEFAULT 0, has_hero INTEGER NOT NULL DEFAULT 0,
                 cover_state INTEGER NOT NULL DEFAULT 0, meta_state INTEGER NOT NULL DEFAULT 0,
                 favorite INTEGER NOT NULL DEFAULT 0, hidden INTEGER NOT NULL DEFAULT 0, added INTEGER NOT NULL DEFAULT 0);
                 INSERT INTO games (source, source_id, name, playtime_min, added) VALUES ('steam', '10', 'Old', 100, 500);",
            )
            .unwrap();
            assert!(Library::readable_cols(&c).contains("NULL"));
        }
        let mut lib = Library::open(&path).unwrap();
        let mut steam = Game::new_custom("Old".into(), None);
        steam.source = Source::Steam;
        steam.source_id = "10".into();
        steam.playnite_id = Some("a".into());
        steam.playtime_min = 50;
        steam.added = 200;
        steam.favorite = true;
        steam.completion = Some("Beaten".into());
        let mut custom = Game::new_custom("Rom".into(), Some("emu.exe".into()));
        custom.playnite_id = Some("b".into());
        let ids = lib.import_playnite(&[steam.clone(), custom.clone()]).unwrap();
        custom.name = "Rom (renamed)".into();
        let again = lib.import_playnite(&[steam, custom]).unwrap();
        assert_eq!(ids, again, "re-import updates the same rows");
        let all = lib.all().unwrap();
        assert_eq!(all.len(), 2);
        let s = all.iter().find(|g| g.source_id == "10").unwrap();
        assert_eq!((s.playtime_min, s.added, s.favorite), (100, 200, true));
        assert_eq!(s.completion.as_deref(), Some("Beaten"));
        assert_eq!(all.iter().find(|g| g.playnite_id.as_deref() == Some("b")).unwrap().name, "Rom (renamed)");
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renames_origin_once() {
        let dir = std::env::temp_dir().join(format!("gamut-origin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let rule = Rule { store: "Origin".into(), tags: vec!["origin".into(), "EA app".into(), "Origin Story".into()], ..Default::default() };
        {
            let lib = Library::open(&path).unwrap();
            for (name, store, tags) in [("Dead Space", Some("Origin"), Some("Horror, Origin")), ("Ys Origin", None, Some("Origin Story")), ("Wild Hearts", Some("EA app"), None)] {
                let id = lib.add_custom(&Game::new_custom(name.into(), None)).unwrap();
                lib.conn.execute("UPDATE games SET store = ?2, tags = ?3 WHERE id = ?1", params![id, store, tags]).unwrap();
            }
            lib.create_collection("Origin", Some(&rule)).unwrap();
            lib.create_collection("Mine", None).unwrap();
            lib.conn.execute("PRAGMA user_version = 4", []).unwrap();
        }
        let lib = Library::open(&path).unwrap();
        let got = |n: &str| lib.all().unwrap().into_iter().find(|g| g.name == n).map(|g| (g.store, g.tags)).unwrap();
        assert_eq!(got("Dead Space"), (Some("EA App".into()), Some("Horror, EA App".into())));
        assert_eq!(got("Ys Origin"), (None, Some("Origin Story".into())));
        assert_eq!(got("Wild Hearts"), (Some("EA App".into()), None));
        let rules: Vec<String> = lib.conn.prepare("SELECT rule FROM collections WHERE rule IS NOT NULL").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        let r: Rule = serde_json::from_str(&rules[0]).unwrap();
        assert_eq!((rules.len(), r.store.as_str(), r.tags), (1, "EA App", vec!["EA App".to_string(), "Origin Story".into()]));
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hidden_descriptions_are_fetched_once_more_and_kept() {
        use crate::achievements::{Achievement, Fetched};
        let dir = std::env::temp_dir().join(format!("gamut-hidden-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let list = |name: &str, hidden, description: &str| Fetched::List {
            items: vec![Achievement { key: "k".into(), name: name.into(), hidden, description: description.into(), unlocked: 5, ..Default::default() }],
            full: true,
        };
        let ids = {
            let mut lib = Library::open(&path).unwrap();
            let ids = [(true, ""), (true, "Told"), (false, "")].map(|(hidden, text)| {
                let id = lib.add_custom(&Game::new_custom("G".into(), None)).unwrap();
                lib.save_achievements(id, &list("N", hidden, text)).unwrap();
                id
            });
            lib.conn.execute("PRAGMA user_version = 5", []).unwrap();
            ids
        };
        let mut lib = Library::open(&path).unwrap();
        let state = |lib: &Library, id| lib.achievement_state(id).unwrap().map(|s| (s.fetched == 0, s.schema_at == 0, s.unlocked)).unwrap();
        assert_eq!(ids.map(|id| state(&lib, id)), [(true, true, 1), (false, false, 1), (false, false, 1)]);
        lib.save_achievements(ids[0], &list("N", true, "")).unwrap();
        drop(lib);
        let mut lib = Library::open(&path).unwrap();
        assert_eq!(state(&lib, ids[0]), (false, false, 1), "only once");
        // A missing description keeps the old one, but not another achievement's.
        for (name, text, want) in [("N", "", "Told"), ("N", "New", "New"), ("Other", "", "")] {
            lib.save_achievements(ids[1], &list(name, true, text)).unwrap();
            assert_eq!(lib.achievements(ids[1]).unwrap()[0].description, want);
        }
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refreshes_only_unedited_descriptions() {
        // A reused process id can leave an old database here.
        let dir = std::env::temp_dir().join(format!("gamut-desc-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let g = |pid: &str, d: Option<&str>| {
            let mut g = Game::new_custom(pid.into(), None);
            g.playnite_id = Some(pid.into());
            g.description = d.map(Into::into);
            g
        };
        let games = [g("a", Some("Hello world")), g("b", Some("My own text")), g("c", None)];
        lib.import_playnite(&games).unwrap();
        let new = |pid: &str, d: &str| (pid.to_string(), d.to_string());
        let r = lib
            .refresh_descriptions(&[new("a", "Hello
[img]https://x/1.png
world"), new("b", "Store text"), new("c", "C"), new("zz", "X")])
            .unwrap();
        assert_eq!(r, (2, 1));
        let all = lib.all().unwrap();
        let d = |pid: &str| all.iter().find(|g| g.playnite_id.as_deref() == Some(pid)).unwrap().description.clone();
        assert_eq!(d("a").as_deref(), Some("Hello
[img]https://x/1.png
world"));
        assert_eq!(d("b").as_deref(), Some("My own text"));
        assert_eq!(d("c").as_deref(), Some("C"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_details_fields() {
        // A reused process id can leave an old database here.
        let dir = std::env::temp_dir().join(format!("gamut-test-extra-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let id = lib.add_custom(&Game::new_custom("Hades".into(), Some(r"D:\G\Hades.exe".into()))).unwrap();
        let mut g = lib.get(id).unwrap().unwrap();
        (g.sort_name, g.user_score, g.notes, g.install_dir) = (Some("Hades 1".into()), Some(90), Some("100% run".into()), Some(r"D:\G".into()));
        g.manual = Some("https://x/manual.pdf".into());
        g.links = crate::model::to_json(&[crate::model::Link { name: "Wiki".into(), url: "https://x".into() }]);
        lib.update_user_fields(&g).unwrap();
        let back = lib.get(id).unwrap().unwrap();
        assert_eq!((&back.sort_name, back.user_score, &back.notes, &back.install_dir), (&g.sort_name, g.user_score, &g.notes, &g.install_dir));
        assert_eq!(back.links()[0].url, "https://x");
        // Playnite extras fill only what's empty.
        let mut pn = Game {
            playnite_id: Some("p".into()),
            notes: Some("from Playnite".into()),
            install_size: Some(5),
            age_rating: Some("PEGI 16".into()),
            features: Some("Single Player".into()),
            manual: Some("https://y/other.pdf".into()),
            ..back.clone()
        };
        lib.conn.execute("UPDATE games SET playnite_id = 'p' WHERE id = ?1", [id]).unwrap();
        assert_eq!(lib.import_extras(&[&pn]).unwrap(), [(Some(id), true)]);
        let back = lib.get(id).unwrap().unwrap();
        assert_eq!((back.notes.as_deref(), back.install_size), (Some("100% run"), Some(5)));
        assert_eq!((back.age_rating.as_deref(), back.features.as_deref(), back.manual.as_deref()), (Some("PEGI 16"), Some("Single Player"), Some("https://x/manual.pdf")));
        (pn.install_size, pn.features, pn.age_rating) = (Some(9), Some("VR".into()), Some("ESRB M".into()));
        assert_eq!(lib.import_extras(&[&pn]).unwrap(), [(Some(id), false)]);
        // An empty field gets filled; the filled ones stay.
        pn.region = Some("Europe".into());
        assert_eq!(lib.import_extras(&[&pn]).unwrap(), [(Some(id), true)]);
        let back = lib.get(id).unwrap().unwrap();
        assert_eq!((back.region.as_deref(), back.features.as_deref(), back.age_rating.as_deref()), (Some("Europe"), Some("Single Player"), Some("PEGI 16")));
        assert!(lib.without_hltb().unwrap().iter().any(|g| g.0 == id));
        let t = crate::hltb::Times { id: 7, main: 3600, plus: 0, full: 0, fetched: 1 };
        lib.set_hltb(id, &t).unwrap();
        assert_eq!(lib.hltb(id).unwrap(), Some(t));
        assert_eq!(lib.hltb_all().unwrap().get(&id), Some(&t));
        assert!(!lib.without_hltb().unwrap().iter().any(|g| g.0 == id), "looked up once is enough");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn steam_sync_and_custom() {
        let dir = std::env::temp_dir().join(format!("gamut-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let e = |id, inst| SteamEntry {
            appid: id,
            name: format!("G{id}"),
            installed: inst,
            install_dir: None,
            size: None,
            playtime_min: None,
            last_played: 0,
        };
        lib.sync_steam(&[e(1, true), e(2, false)]).unwrap();
        lib.sync_steam(&[e(2, true)]).unwrap();
        let all = lib.all().unwrap();
        assert_eq!(all.len(), 2);
        assert!(!all.iter().find(|g| g.source_id == "1").unwrap().installed);
        assert!(all.iter().find(|g| g.source_id == "2").unwrap().installed);

        let id = lib.add_custom(&Game::new_custom("Mine".into(), None)).unwrap();
        lib.add_playtime(id, 30, 100).unwrap();
        assert_eq!(lib.get(id).unwrap().unwrap().playtime_min, 30);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn add_unlocks_keeps_known_ones() {
        use crate::achievements::{Achievement, Fetched};
        let dir = std::env::temp_dir().join(format!("gamut-unl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let id = lib.add_custom(&Game::new_custom("G".into(), None)).unwrap();
        let a = |k: &str, u| Achievement { key: k.into(), name: k.into(), unlocked: u, ..Default::default() };
        lib.save_achievements(id, &Fetched::List { items: vec![a("x", 0), a("y", 50), a("z", 0)], full: true }).unwrap();
        let times = [("X", 90), ("y", 91), ("gone", 92)].map(|(k, t)| (k.to_string(), t)).into();
        assert_eq!(lib.add_unlocks(id, &times).unwrap(), 1);
        assert_eq!(lib.add_unlocks(id, &times).unwrap(), 0);
        let new = lib.unlocks_after(50, 9).unwrap();
        assert_eq!(new.iter().map(|u| (u.1.key.as_str(), u.1.unlocked)).collect::<Vec<_>>(), [("x", 90)]);
        assert_eq!(lib.achievement_state(id).unwrap().unwrap().unlocked, 2);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn achievements_cache_round_trip() {
        use crate::achievements::{Achievement, Fetched};
        let dir = std::env::temp_dir().join(format!("gamut-ach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let entry = SteamEntry { appid: 9, name: "G".into(), installed: true, install_dir: None, size: None, playtime_min: Some(5), last_played: 100 };
        lib.sync_steam(&[entry]).unwrap();
        let id = lib.all().unwrap()[0].id;
        assert_eq!(lib.achievements_due(true, true).unwrap().map(|g| g.id), Some(id));
        assert!(lib.achievements_due(false, true).unwrap().is_none());

        let a = |k: &str, u| Achievement { key: k.into(), name: k.into(), unlocked: u, percent: Some(1.5), ..Default::default() };
        assert!(lib.save_achievements(id, &Fetched::List { items: vec![a("x", 0), a("y", 50)], full: true }).unwrap());
        let st = lib.achievement_state(id).unwrap().unwrap();
        assert_eq!((st.total, st.unlocked), (2, 1));
        assert!(lib.achievements_due(true, true).unwrap().is_none(), "fetched after last play");

        // Unlock-only refresh keeps names/rarity; an unknown key asks for a full fetch.
        assert!(lib.save_achievements(id, &Fetched::List { items: vec![a("x", 70), a("y", 50)], full: false }).unwrap());
        let got = lib.achievements(id).unwrap();
        assert_eq!((got[0].unlocked, got[0].percent), (70, Some(1.5)));
        assert_eq!(lib.achievement_state(id).unwrap().unwrap().unlocked, 2);
        assert!(!lib.save_achievements(id, &Fetched::List { items: vec![a("z", 1)], full: false }).unwrap());
        assert_eq!(lib.achievements(id).unwrap()[0].unlocked, 70, "rejected refresh rolled back");
        // A full fetch whose rarity request failed keeps the old rarity.
        let no_pct = |k: &str, u| Achievement { percent: None, ..a(k, u) };
        assert!(lib.save_achievements(id, &Fetched::List { items: vec![no_pct("x", 70), no_pct("y", 50)], full: true }).unwrap());
        assert_eq!(lib.achievements(id).unwrap()[0].percent, Some(1.5));
        let p = lib.achievement_progress(100).unwrap().pop().unwrap();
        assert_eq!((p.game, p.total, p.unlocked, p.last, p.points, p.has_points), (id, 2, 2, 70, 0, false));
        let recent = lib.unlocked_achievements(false, 5).unwrap();
        assert_eq!(recent.iter().map(|(g, a)| (*g, a.key.as_str())).collect::<Vec<_>>(), vec![(id, "x"), (id, "y")]);

        lib.save_achievement_error(id, "private").unwrap();
        assert_eq!(lib.achievements(id).unwrap().len(), 2);
        lib.delete(id).unwrap();
        assert!(lib.achievements(id).unwrap().is_empty() && lib.achievement_state(id).unwrap().is_none());
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn achievement_totals() {
        use crate::achievements::{Achievement, Fetched, Progress};
        const DAY: i64 = 86_400;
        let dir = std::env::temp_dir().join(format!("gamut-ach-totals-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let mut add = |name: &str, items: &[(i64, Option<f32>, i64, &str)]| {
            let id = lib.add_custom(&Game::new_custom(name.into(), None)).unwrap();
            let items = items.iter().enumerate().map(|(i, &(unlocked, percent, points, trophy))| Achievement {
                key: i.to_string(), name: format!("{name} {i}"), unlocked, percent, points, trophy: trophy.into(), ..Default::default()
            });
            assert!(lib.save_achievements(id, &Fetched::List { items: items.collect(), full: true }).unwrap());
            id
        };
        let now = 1000 * DAY;
        // Locked ones only count in the total.
        let a = add("A", &[
            (now - DAY, Some(0.0), 5, "platinum"),
            (now - 40 * DAY, Some(1.0), 10, "bronze"),
            (1, Some(9.9), 0, "bronze"),
            (now - 90 * DAY, Some(10.0), 0, ""),
            (now - 91 * DAY, Some(50.0), 0, ""),
            (0, Some(0.1), 100, "gold"),
        ]);
        let b = add("B", &[(1, None, 0, ""), (0, None, 0, "")]);
        let c = add("C", &[(0, None, 5, "")]);
        let got = lib.achievement_progress(now).unwrap();
        assert_eq!(got, [
            Progress {
                game: a, total: 6, unlocked: 5, last: now - DAY, points: 15, has_points: true, recent: 1, before: 1,
                rarest: Some(0.0), rarity: [1, 1, 1, 1, 0, 1], trophies: [1, 0, 0, 2],
            },
            Progress { game: b, total: 2, unlocked: 1, last: 1, ..Default::default() },
            Progress { game: c, total: 1, has_points: true, ..Default::default() },
        ]);
        // An unknown time isn't recent, whatever the date.
        assert_eq!(lib.achievement_progress(35 * DAY).unwrap().iter().map(|p| p.before).sum::<i64>(), 0);
        let names = |rarest| lib.unlocked_achievements(rarest, 3).unwrap().into_iter().map(|(_, a)| a.name).collect::<Vec<_>>();
        assert_eq!(names(false), ["A 0", "A 1", "A 3"]);
        assert_eq!(names(true), ["A 0", "A 1", "A 2"]);
        lib.set_hidden(a, true).unwrap();
        assert_eq!(lib.unlocked_achievements(false, 3).unwrap().len(), 1);
        assert!(lib.unlocked_achievements(true, 3).unwrap().is_empty());
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_games_skip_retroachievements() {
        use crate::achievements::{Achievement, Fetched};
        use crate::stores::Store;
        let dir = std::env::temp_dir().join(format!("gamut-store-ach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let add = |name: &str| {
            let g = Game { platform: Some("PC (Windows)".into()), ..Game::new_custom(name.into(), None) };
            let id = lib.add_custom(&g).unwrap();
            lib.update_user_fields(&Game { id, ..g }).unwrap();
            id
        };
        let (a, b, epic) = (add("A"), add("B"), add("Epic"));
        for (store, id, g) in [("Xbox", "x", a), ("GOG", "1", a), ("PlayStation", "CUSA2", b), ("PlayStation", "CUSA1", b), ("Epic", "e", epic)] {
            lib.link_store(store, id, g).unwrap();
        }
        assert_eq!(lib.achievements_due(false, true).unwrap().map(|g| g.id), Some(epic));
        let got = lib.store_achievement_games(None).unwrap();
        assert_eq!(got.iter().map(|s| (s.game, s.store)).collect::<Vec<_>>(), [(a, Store::Gog), (b, Store::PlayStation)]);
        assert_eq!((got[0].store_ids.as_slice(), got[1].store_ids.as_slice()), (&["1".to_string()][..], &["CUSA1".into(), "CUSA2".into()][..]));

        let list = || Fetched::List { items: vec![Achievement { key: "k".into(), trophy: "gold".into(), ..Default::default() }], full: true };
        lib.save_achievements(b, &list()).unwrap();
        lib.set_achievement_stamp(b, "s1").unwrap();
        lib.save_achievement_error(b, "offline").unwrap();
        assert_eq!(lib.store_achievement_games(Some(b)).unwrap()[0].stamp.as_deref(), Some("s1"));
        assert_eq!(lib.achievements(b).unwrap()[0].trophy, "gold");
        lib.save_achievements(b, &list()).unwrap();
        assert_eq!(lib.store_achievement_games(Some(b)).unwrap()[0].stamp, None);

        // A RetroAchievements match stays in charge.
        lib.set_ra_id(b, 5).unwrap();
        assert!(lib.store_achievement_games(Some(b)).unwrap().is_empty());
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn igdb_match_and_requeue() {
        let dir = std::env::temp_dir().join(format!("gamut-igdb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let g = Game::new_custom("Rom".into(), None);
        let id = lib.add_custom(&g).unwrap();
        lib.set_igdb_id(id, 42).unwrap();
        lib.update_user_fields(&Game { id, ..g.clone() }).unwrap();
        assert_eq!(lib.igdb_id(id).unwrap(), Some(42), "unchanged name keeps the match");
        lib.update_user_fields(&Game { id, name: "Rom 2".into(), ..g.clone() }).unwrap();
        assert_eq!(lib.igdb_id(id).unwrap(), None, "rename drops it");
        lib.set_igdb_id(id, 0).unwrap();
        lib.set_meta_state(id, state::NOT_FOUND).unwrap();
        assert_eq!(lib.igdb_requeue("abc").unwrap(), 1);
        assert_eq!(lib.igdb_id(id).unwrap(), None, "no-match forgotten");
        assert_eq!(lib.needing_meta().unwrap().len(), 1);
        lib.set_meta_state(id, state::NOT_FOUND).unwrap();
        assert_eq!(lib.igdb_requeue(" abc ").unwrap(), 0, "same client id: once");
        let m = Metadata { series: Some("S".into()), critic_score: Some(80), tags: Some("Horror".into()), ..Default::default() };
        lib.save_metadata(id, &m, None).unwrap();
        assert_eq!(lib.get(id).unwrap().unwrap().tags.as_deref(), Some("Horror"), "fills empty tags");
        assert!(!lib.fill_tags(id, "Other").unwrap(), "never over existing tags");
        lib.save_metadata(id, &Metadata { tags: Some("Other".into()), ..Default::default() }, None).unwrap();
        assert_eq!(lib.get(id).unwrap().unwrap().tags.as_deref(), Some("Horror"));
        assert!(!lib.seen("k").unwrap() && lib.first_time("k").unwrap() && lib.seen("k").unwrap());
        let got = lib.get(id).unwrap().unwrap();
        assert_eq!((got.series.as_deref(), got.critic_score), (Some("S"), Some(80)));
        lib.delete(id).unwrap();
        assert_eq!(lib.igdb_id(id).unwrap(), None);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn retro_matching_state() {
        use crate::achievements::{Achievement, Fetched};
        let dir = std::env::temp_dir().join(format!("gamut-ra-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let mut g = Game::new_custom("Rom".into(), None);
        g.platform = Some("Nintendo SNES".into());
        let id = lib.add_custom(&g).unwrap();
        assert!(lib.achievements_due(false, true).unwrap().is_none(), "no platform yet");
        lib.update_user_fields(&Game { id, ..g.clone() }).unwrap();
        assert_eq!(lib.achievements_due(false, true).unwrap().map(|g| g.id), Some(id), "needs lookup");
        lib.set_ra_id(id, 55).unwrap();
        assert!(lib.achievements_due(false, true).unwrap().is_none(), "matched but never played");
        lib.add_playtime(id, 10, 100).unwrap();
        assert_eq!(lib.achievements_due(false, true).unwrap().map(|g| g.id), Some(id));
        let a = Achievement { key: "1".into(), unlocked: 5, ..Default::default() };
        lib.save_achievements(id, &Fetched::List { items: vec![a], full: true }).unwrap();
        assert!(lib.achievements_due(false, true).unwrap().is_none());
        lib.set_ra_id(id, 55).unwrap();
        assert_eq!(lib.achievements(id).unwrap().len(), 1, "same game keeps its cache");
        lib.set_ra_id(id, 77).unwrap();
        assert!(lib.achievements(id).unwrap().is_empty(), "another game drops it");
        assert_eq!(lib.get(id).unwrap().unwrap().ra_id, Some(77));
        lib.update_user_fields(&Game { id, favorite: true, ..g.clone() }).unwrap();
        assert_eq!(lib.get(id).unwrap().unwrap().ra_id, Some(77), "other edits keep the match");
        lib.update_user_fields(&Game { id, platform: Some("Nintendo 64".into()), ..g }).unwrap();
        assert_eq!(lib.get(id).unwrap().unwrap().ra_id, None);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn versions_survive_edits_and_deletes() {
        use crate::versions::Group;
        let dir = std::env::temp_dir().join(format!("gamut-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let id: Vec<i64> = (0..6).map(|i| lib.add_custom(&Game::new_custom(format!("Star {i}"), None)).unwrap()).collect();
        let group = |main: Option<i64>, games: &[i64]| Group { main, games: games.to_vec() };
        let all = |lib: &Library| lib.versions().unwrap().into_values().collect::<Vec<_>>();

        lib.set_versions(None, Some(id[1]), &[id[0], id[1], id[2], 999]).unwrap();
        assert_eq!(all(&lib), [group(Some(id[1]), &id[..3])], "games that don't exist are left out");
        lib.set_versions(None, None, &[id[3], id[4]]).unwrap();
        assert_eq!(all(&lib), [group(Some(id[1]), &id[..3]), group(None, &id[3..5])]);
        let first = *lib.versions().unwrap().keys().next().unwrap();
        lib.set_versions(Some(first), Some(id[0]), &[id[0], id[1]]).unwrap();
        assert_eq!(all(&lib)[0], group(Some(id[0]), &id[..2]), "replaced, not added to");
        lib.set_versions(Some(first), Some(id[0]), &[id[0], id[1], id[3]]).unwrap();
        assert_eq!(all(&lib), [group(Some(id[0]), &[id[0], id[1], id[3]])], "taken from the other group, which had one left");
        lib.set_versions(None, None, &[id[4], id[5]]).unwrap();
        lib.set_versions(None, None, &[id[2]]).unwrap();
        assert_eq!(all(&lib).len(), 2, "one game isn't a group");

        // Keeping another copy: same group, another group, no group.
        lib.move_version(id[1], id[0]).unwrap();
        assert_eq!(all(&lib)[0], group(Some(id[1]), &[id[0], id[1], id[3]]));
        lib.move_version(id[3], id[0]).unwrap();
        lib.move_version(id[0], id[3]).unwrap();
        assert_eq!(all(&lib)[0].main, Some(id[1]), "wasn't the main one");
        lib.move_version(id[4], id[1]).unwrap();
        assert_eq!(all(&lib), [group(Some(id[1]), &[id[0], id[1], id[3]]), group(None, &id[4..6])], "stays in its own");
        lib.move_version(id[2], id[1]).unwrap();
        assert_eq!(all(&lib)[0], group(Some(id[2]), &[id[0], id[2], id[3]]));
        lib.move_launch(id[1], id[2]).unwrap();
        assert_eq!(all(&lib)[0], group(Some(id[1]), &[id[0], id[1], id[3]]));
        lib.move_version(id[2], 999).unwrap();
        assert_eq!(all(&lib).len(), 2);

        lib.skip_versions(&[(id[0], "star".into()), (id[0], "star".into()), (id[5], "star".into())]).unwrap();
        assert_eq!(lib.version_skips().unwrap().len(), 2);
        lib.delete(id[5]).unwrap();
        let rows: i64 = lib.conn.query_row("SELECT COUNT(*) FROM versions", [], |r| r.get(0)).unwrap();
        assert_eq!((all(&lib).len(), rows), (1, 3), "one game left isn't a group");
        let new = lib.add_custom(&Game::new_custom("New".into(), None)).unwrap();
        assert_eq!(new, id[5], "its id is used again");
        lib.set_versions(None, None, &[id[2], new]).unwrap();
        assert_eq!(all(&lib)[1], group(None, &[id[2], new]), "the deleted game's group wasn't kept");
        assert_eq!(lib.version_skips().unwrap(), [(id[0], "star".to_string())].into());
        lib.clear_version_skips().unwrap();
        assert!(lib.version_skips().unwrap().is_empty());

        let skips = crate::versions::skip_keys(&lib.get(id[3]).unwrap().unwrap());
        lib.skip_versions(&skips).unwrap();
        assert!(skips.len() == 2 && skips.iter().all(|s| lib.version_skips().unwrap().contains(s)), "both for one game");
        lib.set_main_version(id[3]).unwrap();
        assert_eq!(all(&lib), [group(Some(id[3]), &[id[0], id[1], id[3]]), group(None, &[id[2], new])], "only its own group");
        lib.set_main_version(id[4]).unwrap();
        assert_eq!(all(&lib)[0].main, Some(id[3]), "not in a group");
        lib.conn.execute("UPDATE versions SET main = 1", []).unwrap();
        assert_eq!(all(&lib)[0].main, Some(id[0]), "two mains: the first");
        lib.set_versions(Some(first), None, &[]).unwrap();
        assert_eq!(all(&lib).len(), 1);
        assert_eq!(lib.all().unwrap().len(), 6, "unfolding removes no games");
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn game_activity_import_skips_overlaps_and_replaces_itself() {
        let dir = std::env::temp_dir().join(format!("gamut-activity-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        lib.add_scanned(&[("A".to_string(), "a.exe".to_string(), None, String::new())], "").unwrap();
        let id = lib.all().unwrap()[0].id;
        lib.conn.execute("UPDATE games SET playnite_id = 'abc' WHERE id = ?1", [id]).unwrap();
        let h = 3600;
        lib.conn.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, 30, 1)", [id, 10 * h]).unwrap();
        lib.conn.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, 30, 0)", [id, 20 * h]).unwrap();
        let s = |t: i64, m: i64| ("abc".to_string(), t, m);
        // Near Steam's (slack), inside Gamut's, just after Gamut's, zero minutes, unknown game, a clean one.
        let mut list = vec![s(11 * h, 20), s(20 * h + 60, 5), s(20 * h + 1800, 10), s(5 * h, 0), ("zzz".into(), h, 9), s(h, 15)];
        assert_eq!(lib.import_activity(&list).unwrap(), (2, 1));
        list.truncate(3);
        assert_eq!(lib.import_activity(&list).unwrap(), (1, 1), "runs again without doubling");
        assert_eq!(lib.game_sessions(id).unwrap(), [(20 * h + 1800, 10, 2), (20 * h, 30, 0), (10 * h, 30, 1)]);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_steam_sessions_are_merged_once() {
        let dir = std::env::temp_dir().join(format!("gamut-sess-merge-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db");
        let mut lib = Library::open(&path).unwrap();
        lib.conn.execute("DELETE FROM meta WHERE key = 'steam_sessions_merged'", []).unwrap();
        let add = |lib: &Library, g: i64, start: i64, m: i64, kind: i64| lib.conn.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, ?3, ?4)", [g, start, m, kind]).unwrap();
        let h = 3600;
        // Game 1: three scan chunks (one overlapping, one 10 minutes after), then a session the next day.
        add(&lib, 1, 10 * h, 60, 1);
        add(&lib, 1, 11 * h - 600, 30, 1);
        add(&lib, 1, 11 * h + 4500, 30, 1);
        add(&lib, 1, 36 * h, 45, 1);
        // An hour after the merged session's end: a break, not a split.
        add(&lib, 1, 12 * h + 3600, 10, 1);
        // Game 2 right after game 1's chunk, and a Gamut-timed one: untouched.
        add(&lib, 2, 11 * h + 60, 20, 1);
        add(&lib, 1, 12 * h + 1800, 15, 0);
        assert_eq!(lib.merge_split_steam_sessions().unwrap(), 2);
        let mut got: Vec<(i64, i64, i64, i64)> = lib.conn.prepare("SELECT game_id, start, minutes, kind FROM sessions ORDER BY game_id, start").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect();
        got.sort();
        assert_eq!(got, [(1, 10 * h, 120, 1), (1, 12 * h + 1800, 15, 0), (1, 13 * h, 10, 1), (1, 36 * h, 45, 1), (2, 11 * h + 60, 20, 1)]);
        add(&lib, 1, 12 * h, 30, 1);
        drop(lib);
        let mut lib = Library::open(&path).unwrap();
        assert_eq!(lib.merge_split_steam_sessions().unwrap(), 0, "only once");
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_steam_session_running_across_scans_stays_one() {
        let dir = std::env::temp_dir().join(format!("gamut-sess-run-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let e = |mins| SteamEntry { appid: 5, name: "G".into(), installed: true, install_dir: None, size: None, playtime_min: Some(mins), last_played: 0 };
        let back = |lib: &Library, s: i64| lib.conn.execute("UPDATE steam_seen SET since = since - ?1, running_at = MAX(running_at - ?1, 0)", [s]).unwrap();
        let shift = |lib: &Library, s: i64| lib.conn.execute("UPDATE sessions SET start = start - ?1", [s]).unwrap();
        lib.sync_steam_running(&[e(10)], None).unwrap();
        // Seen once more: now there's a baseline.
        lib.sync_steam_running(&[e(10)], None).unwrap();
        back(&lib, 3600);
        // An hour in, still running: 30 min so far.
        lib.sync_steam_running(&[e(40)], Some(5)).unwrap();
        (back(&lib, 3600), shift(&lib, 3600));
        lib.sync_steam_running(&[e(100)], Some(5)).unwrap();
        (back(&lib, 600), shift(&lib, 600));
        // Stopped: the last bit joins too.
        lib.sync_steam_running(&[e(101)], None).unwrap();
        let s = lib.sessions_since(0).unwrap();
        assert_eq!(s.iter().map(|x| x.2).collect::<Vec<_>>(), [91], "{s:?}");
        // Not running at the last scan: the next play is a session of its own.
        back(&lib, 3600);
        lib.sync_steam_running(&[e(120)], None).unwrap();
        assert_eq!(lib.sessions_since(0).unwrap().len(), 2);
        let mins = |lib: &Library| lib.sessions_since(0).unwrap().iter().map(|x| x.2).collect::<Vec<_>>();
        // Stopped with no growth yet: the last minutes still join at the next scan.
        (back(&lib, 3600), shift(&lib, 3600));
        lib.sync_steam_running(&[e(150)], Some(5)).unwrap();
        (back(&lib, 120), shift(&lib, 120));
        lib.sync_steam_running(&[e(150)], None).unwrap();
        (back(&lib, 120), shift(&lib, 120));
        lib.sync_steam_running(&[e(153)], None).unwrap();
        assert_eq!(mins(&lib), [91, 19, 33]);
        // Seen running long ago (Gamut closed mid-game): growth is its own session, the old one stays.
        lib.sync_steam_running(&[e(153)], Some(5)).unwrap();
        (back(&lib, 86_400), shift(&lib, 86_400));
        lib.sync_steam_running(&[e(400)], Some(5)).unwrap();
        assert_eq!(mins(&lib), [91, 19, 33, 247]);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_steam_game_timed_by_gamut_too_counts_once() {
        let dir = std::env::temp_dir().join(format!("gamut-sess-act-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let e = |mins| SteamEntry { appid: 5, name: "G".into(), installed: true, install_dir: None, size: None, playtime_min: Some(mins), last_played: 0 };
        let mins = |lib: &Library| lib.sessions_since(0).unwrap().iter().map(|x| x.2).collect::<Vec<_>>();
        let since = |lib: &Library, t: i64| lib.conn.execute("UPDATE steam_seen SET since = ?1", [t]).unwrap();
        (0..2).for_each(|_| _ = lib.sync_steam(&[e(10)]).unwrap());
        let id = lib.all().unwrap()[0].id;
        let now = crate::now();
        // Played long before: Steam's new minutes aren't from then.
        lib.add_playtime(id, 20, now - 5 * 86_400).unwrap();
        // Timed for an hour, then Steam's total grows in two steps.
        lib.add_playtime(id, 60, now - 3600).unwrap();
        since(&lib, now - 7200);
        lib.sync_steam(&[e(60)]).unwrap();
        assert_eq!(mins(&lib).iter().sum::<i64>(), 80, "{:?}", mins(&lib));
        since(&lib, now - 7200);
        lib.sync_steam(&[e(72)]).unwrap();
        assert_eq!(mins(&lib).iter().sum::<i64>(), 82, "Steam counted 2 more: {:?}", mins(&lib));
        assert_eq!(lib.get(id).unwrap().unwrap().playtime_min, 72);
        // A scan during play logged 30 min already: only the rest is added at the exit.
        lib.conn.execute("DELETE FROM sessions", []).unwrap();
        lib.conn.execute("INSERT INTO sessions (game_id, start, minutes, kind) VALUES (?1, ?2, 30, 1)", [id, now - 3590]).unwrap();
        lib.add_playtime(id, 60, now - 3600).unwrap();
        assert_eq!(mins(&lib).iter().sum::<i64>(), 60);
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn steam_playtime_growth_becomes_sessions() {
        let dir = std::env::temp_dir().join(format!("gamut-sess-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let e = |mins, last| SteamEntry { appid: 5, name: "G".into(), installed: true, install_dir: None, size: None, playtime_min: Some(mins), last_played: last };
        lib.sync_steam(&[e(10, 0)]).unwrap();
        lib.sync_steam(&[e(10, 0)]).unwrap();
        assert!(lib.sessions_since(0).unwrap().is_empty(), "first sightings aren't play");
        let id = lib.all().unwrap()[0].id;
        let ago = |s: i64| crate::now() - s;
        // Total unchanged since 2 h ago; a scan 2 min ago (mid-session) saw nothing new.
        lib.conn.execute("UPDATE steam_seen SET since = ?1", [ago(7200)]).unwrap();
        lib.sync_steam(&[e(10, 0)]).unwrap();
        // Read the clock once: a second ticking over between two reads made this fail now and then.
        let started = ago(5600);
        lib.sync_steam(&[e(100, started)]).unwrap();
        assert_eq!(lib.sessions_since(0).unwrap(), vec![(id, started, 90)], "a session spanning scans counts");
        lib.sync_steam(&[e(100_000, 0)]).unwrap();
        assert_eq!(lib.sessions_since(0).unwrap().len(), 1, "jumps bigger than the time since the last change aren't play");
        assert!(lib.stats_since().unwrap().is_some());

        let c = lib.add_custom(&Game::new_custom("Emu".into(), None)).unwrap();
        lib.add_playtime(c, 25, 1000).unwrap();
        assert_eq!(lib.sessions_since(900).unwrap()[0], (c, 1000, 25));
        lib.add_playtime(c, 5, 2000).unwrap();
        assert_eq!(lib.game_sessions(c).unwrap(), vec![(2000, 5, 0), (1000, 25, 0)]);
        lib.delete(c).unwrap();
        assert!(lib.sessions_since(900).unwrap().iter().all(|s| s.0 != c));
        drop(lib);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
