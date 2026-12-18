//! Apollo (a Sunshine fork) on this PC: Gamut's ready-to-play games become apps in its list, so Moonlight on
//! any device can start them. Each app is a `gamut://play/<id>` link with the cover as box art. Off by default.
use crate::model::Game;
use crate::versions::{Folds, Groups};
use crate::Paths;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Gamut's apps have uuids starting with this; the rest of the list is never touched.
pub const PREFIX: &str = "6A3E7A11-0000-4000-8000-";
/// Box art size (Moonlight shows 2:3 posters).
const ART: (u32, u32) = (600, 900);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Apollo's web UI port.
    pub port: u16,
    pub user: String,
    #[serde(with = "crate::secret")]
    pub password: String,
    /// Only favorite games.
    pub favorites: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, port: 47990, user: String::new(), password: String::new(), favorites: false }
    }
}

/// An app Gamut wants in Apollo's list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Want {
    pub uuid: String,
    pub name: String,
    /// Box art PNG, or "" for Apollo's default.
    pub image: String,
    pub link: String,
}

pub fn uuid(id: i64) -> String {
    format!("{PREFIX}{id:012X}")
}

/// The game behind one of Gamut's apps.
pub fn game_id(uuid: &str) -> Option<i64> {
    let rest = uuid.get(..PREFIX.len()).filter(|p| p.eq_ignore_ascii_case(PREFIX)).map(|_| &uuid[PREFIX.len()..])?;
    i64::from_str_radix(rest, 16).ok()
}

/// Visible games that start on this PC, one per version group (its main version), last played first.
pub fn games<'a>(games: &'a [Game], groups: &Groups, favorites: bool) -> Vec<&'a Game> {
    let view: Vec<usize> =
        (0..games.len()).filter(|&i| !games[i].hidden && crate::versions::ready(&games[i])).collect();
    let mut out: Vec<&Game> = Folds::new(groups, games).fold(games, view, false).into_iter().map(|i| &games[i]).collect();
    // A favorite version counts for its whole group.
    if favorites {
        let folds = Folds::new(groups, games);
        out.retain(|g| games.iter().any(|o| o.favorite && !o.hidden && folds.same(o.id, g.id)));
    }
    out.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// What to send for these games; writes box art that is missing or older than the cover.
pub fn wants(paths: &Paths, games: &[&Game]) -> Vec<Want> {
    games
        .iter()
        .map(|g| Want {
            uuid: uuid(g.id),
            name: g.name.clone(),
            image: art(paths, g.id).map(|p| p.display().to_string()).unwrap_or_default(),
            link: crate::links::url(crate::links::Verb::Play, g.id),
        })
        .collect()
}

pub fn art_dir(paths: &Paths) -> PathBuf {
    paths.root.join("apollo")
}

fn art(paths: &Paths, id: i64) -> Option<PathBuf> {
    let out = art_dir(paths).join(format!("{id}.png"));
    let src = [paths.cover(id), paths.thumb(id)].into_iter().find(|p| p.exists())?;
    let modified = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    if out.exists() && modified(&out) >= modified(&src) {
        return Some(out);
    }
    let made = (|| -> Result<()> {
        let img = image::ImageReader::open(&src)?.with_guessed_format()?.decode()?;
        std::fs::create_dir_all(art_dir(paths))?;
        img.resize_to_fill(ART.0, ART.1, image::imageops::FilterType::Triangle).to_rgb8().save(&out)?;
        Ok(())
    })();
    // A cover the image crate can't read: try the thumbnail.
    match made {
        Ok(()) => Some(out),
        Err(e) if src != paths.thumb(id) && paths.thumb(id).exists() => {
            log::debug!("apollo art {id}: {e:#}");
            let img = image::open(paths.thumb(id)).ok()?;
            img.resize_to_fill(ART.0, ART.1, image::imageops::FilterType::Triangle).to_rgb8().save(&out).ok()?;
            Some(out)
        }
        Err(e) => {
            log::debug!("apollo art {id}: {e:#}");
            None
        }
    }
}

/// Changes to Apollo's list.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Whole app objects to save (new ones, or changed ones with the user's own fields kept).
    pub save: Vec<Value>,
    pub added: usize,
    pub delete: Vec<String>,
    /// The full new order, when it changes.
    pub order: Option<Vec<String>>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.save.is_empty() && self.delete.is_empty() && self.order.is_none()
    }
}

fn uuid_of(a: &Value) -> &str {
    a["uuid"].as_str().unwrap_or("")
}

/// Brings Gamut's apps in line with `want`; the user's apps keep their place, Gamut's follow in `want`'s order.
pub fn plan(apps: &[Value], want: &[Want]) -> Plan {
    let mut p = Plan::default();
    let ours: HashMap<String, &Value> =
        apps.iter().filter(|a| game_id(uuid_of(a)).is_some()).map(|a| (uuid_of(a).to_uppercase(), a)).collect();
    let wanted: HashSet<String> = want.iter().map(|w| w.uuid.to_uppercase()).collect();
    for w in want {
        let fields = [("name", json!(w.name)), ("image-path", json!(w.image)), ("detached", json!([w.link])), ("cmd", json!(""))];
        match ours.get(&w.uuid.to_uppercase()) {
            Some(a) if fields.iter().all(|(k, v)| a.get(*k).unwrap_or(&json!("")) == v) => {}
            Some(a) => {
                let mut a = (*a).clone();
                for (k, v) in fields {
                    a[k] = v;
                }
                p.save.push(a);
            }
            None => {
                p.added += 1;
                p.save.push(json!({
                    "uuid": w.uuid, "name": w.name, "image-path": w.image, "cmd": "", "detached": [w.link],
                    "auto-detach": true, "wait-all": true, "exit-timeout": 5, "elevated": false,
                    // Streamed at the client's own resolution and refresh rate, whatever the client asks.
                    "virtual-display": true,
                }));
            }
        }
    }
    for a in apps {
        let u = uuid_of(a);
        if game_id(u).is_some() && !wanted.contains(&u.to_uppercase()) {
            p.delete.push(u.to_string());
        }
    }
    // Apollo appends new apps; the order after the saves and deletes, then the one wanted.
    let gone: HashSet<&str> = p.delete.iter().map(String::as_str).collect();
    let mut after: Vec<String> = apps.iter().map(|a| uuid_of(a).to_string()).filter(|u| !gone.contains(u.as_str())).collect();
    after.extend(want.iter().filter(|w| !ours.contains_key(&w.uuid.to_uppercase())).map(|w| w.uuid.clone()));
    let mut order: Vec<String> = after.iter().filter(|u| game_id(u).is_none()).cloned().collect();
    order.extend(want.iter().map(|w| w.uuid.clone()));
    let same = |a: &[String], b: &[String]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y));
    if !same(&after, &order) {
        p.order = Some(order);
    }
    p
}

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub listed: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    /// Nothing was changed: Apollo restarts the running app on every change to its list.
    pub streaming: bool,
}

impl Report {
    pub fn describe(&self) -> String {
        if self.streaming {
            return "Waiting: Apollo is streaming".into();
        }
        let mut s = format!("{} games in Apollo", self.listed);
        let parts: Vec<String> = [(self.added, "added"), (self.updated, "updated"), (self.removed, "removed")]
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, w)| format!("{n} {w}"))
            .collect();
        if !parts.is_empty() {
            s += &format!(" ({})", parts.join(", "));
        }
        s
    }
}

/// Applies `want` to Apollo's list (an empty `want` removes all of Gamut's apps).
pub fn sync(c: &mut Client, paths: &Paths, want: &[Want]) -> Result<Report> {
    let list = c.call("GET", "/api/apps", None)?;
    if list["current_app"].as_str().is_some_and(|u| !u.is_empty()) {
        return Ok(Report { streaming: true, ..Default::default() });
    }
    let apps = list["apps"].as_array().cloned().unwrap_or_default();
    let p = plan(&apps, want);
    for a in &p.save {
        c.call("POST", "/api/apps", Some(a))?;
    }
    for u in &p.delete {
        c.call("POST", "/api/apps/delete", Some(&json!({ "uuid": u })))?;
        if let Some(id) = game_id(u) {
            let _ = std::fs::remove_file(art_dir(paths).join(format!("{id}.png")));
        }
    }
    if let Some(order) = &p.order {
        c.call("POST", "/api/apps/reorder", Some(&json!({ "order": order })))?;
    }
    Ok(Report { listed: want.len(), added: p.added, updated: p.save.len() - p.added, removed: p.delete.len(), streaming: false })
}

/// Apollo's web API on this PC (self-signed HTTPS, loopback only). The session cookie is kept DPAPI-sealed.
pub struct Client {
    port: u16,
    user: String,
    password: String,
    cookie: Option<String>,
    session: PathBuf,
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .max_redirects(0)
            // Apollo's own certificate; only ever 127.0.0.1.
            .tls_config(ureq::tls::TlsConfig::builder().disable_verification(true).build())
            .build()
            .into()
    })
}

impl Client {
    pub fn new(paths: &Paths, s: &Settings) -> Client {
        let session = art_dir(paths).join("session");
        let cookie = std::fs::read_to_string(&session).ok().and_then(|v| crate::secret::open(v.trim()));
        Client { port: s.port, user: s.user.trim().to_string(), password: s.password.clone(), cookie, session }
    }

    fn url(&self, path: &str) -> String {
        format!("https://127.0.0.1:{}{path}", self.port)
    }

    /// Apollo keeps one web session: this signs out a browser that's on its web UI.
    fn login(&mut self) -> Result<()> {
        ensure!(!self.user.is_empty() && !self.password.is_empty(), "Enter Apollo's web UI username and password");
        let r = agent()
            .post(self.url("/api/login"))
            .send_json(json!({ "username": self.user, "password": self.password }))
            .context("Apollo isn't answering (is it running?)")?;
        match r.status().as_u16() {
            200..=299 => {}
            401 => bail!("Apollo refused the username or password"),
            s => bail!("Apollo's login answered {s}"),
        }
        let cookie = r
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|v| v.strip_prefix("auth=").map(|c| c.split(';').next().unwrap_or("").to_string()))
            .filter(|c| !c.is_empty())
            .context("Apollo's login gave no session")?;
        if let Some(sealed) = crate::secret::seal(&cookie) {
            let _ = std::fs::create_dir_all(art_dir_of(&self.session));
            let _ = std::fs::write(&self.session, sealed);
        }
        self.cookie = Some(cookie);
        Ok(())
    }

    /// A JSON call; signs in when there's no session or it ended.
    pub fn call(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut fresh = false;
        if self.cookie.is_none() {
            self.login()?;
            fresh = true;
        }
        loop {
            let cookie = format!("auth={}", self.cookie.as_deref().unwrap_or(""));
            let r = match (method, body) {
                ("GET", _) => agent().get(self.url(path)).header("Cookie", &cookie).call(),
                (_, b) => agent().post(self.url(path)).header("Cookie", &cookie).send_json(b.cloned().unwrap_or(json!({}))),
            }
            .context("Apollo isn't answering (is it running?)")?;
            let status = r.status().as_u16();
            if status == 401 && !fresh {
                self.cookie = None;
                self.login()?;
                fresh = true;
                continue;
            }
            let text = r.into_body().read_to_string().unwrap_or_default();
            ensure!((200..300).contains(&status), "Apollo answered {status} to {path}: {}", text.chars().take(200).collect::<String>());
            return Ok(serde_json::from_str(&text).unwrap_or(Value::Null));
        }
    }
}

fn art_dir_of(session: &Path) -> &Path {
    session.parent().unwrap_or(session)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(id: i64, name: &str) -> Want {
        Want { uuid: uuid(id), name: name.into(), image: format!("C:\\a\\{id}.png"), link: crate::links::url(crate::links::Verb::Play, id) }
    }

    fn app(w: &Want) -> Value {
        json!({ "uuid": w.uuid, "name": w.name, "image-path": w.image, "cmd": "", "detached": [w.link], "virtual-display": true })
    }

    fn user(u: &str) -> Value {
        json!({ "uuid": u, "name": "Desktop" })
    }

    #[test]
    fn uuids_round_trip_and_leave_others_alone() {
        assert_eq!(uuid(42), "6A3E7A11-0000-4000-8000-00000000002A");
        assert_eq!(game_id(&uuid(42)), Some(42));
        assert_eq!(game_id(&uuid(42).to_lowercase()), Some(42));
        assert_eq!(game_id("B55D5B25-490F-2104-1C1F-28644052C6AC"), None);
        assert_eq!(game_id(""), None);
    }

    #[test]
    fn new_games_are_added_after_the_users_apps() {
        let p = plan(&[user("D")], &[want(1, "A"), want(2, "B")]);
        assert_eq!((p.save.len(), p.added, p.delete.len(), p.order), (2, 2, 0, None));
        assert_eq!(p.save[0]["detached"], json!(["gamut://play/1"]));
    }

    #[test]
    fn nothing_changes_when_in_line() {
        let w = [want(1, "A"), want(2, "B")];
        let apps = [user("D"), app(&w[0]), app(&w[1])];
        assert!(plan(&apps, &w).is_empty());
    }

    #[test]
    fn changes_keep_the_users_own_fields() {
        let old = want(1, "A");
        let p = plan(&[app(&old)], &[want(1, "A Remastered")]);
        assert_eq!((p.save.len(), p.added), (1, 0));
        assert_eq!(p.save[0]["name"], "A Remastered");
        assert_eq!(p.save[0]["virtual-display"], true);
    }

    #[test]
    fn gone_games_are_deleted_and_order_follows_play() {
        let (a, b, c) = (want(1, "A"), want(2, "B"), want(3, "C"));
        let apps = [app(&a), user("D"), app(&b), app(&c)];
        let p = plan(&apps, &[c.clone(), a.clone()]);
        assert_eq!(p.delete, vec![b.uuid.clone()]);
        assert_eq!(p.order, Some(vec!["D".to_string(), c.uuid.clone(), a.uuid.clone()]));
        // Removing all only deletes Gamut's.
        let p = plan(&apps, &[]);
        assert_eq!(p.delete.len(), 3);
        assert_eq!(p.order, None);
    }

    #[test]
    fn listed_games_are_ready_and_one_per_group() {
        let mk = |id: i64, name: &str, last: i64| {
            let mut g = Game::new_custom(name.into(), Some(format!("C:\\g\\{id}.exe")));
            (g.id, g.last_played) = (id, last);
            g
        };
        let mut hidden = mk(3, "Hidden", 9);
        hidden.hidden = true;
        let no_exe = Game { id: 4, ..Game::new_custom("Deck only".into(), None) };
        let games = vec![mk(1, "Old", 1), mk(2, "New", 5), hidden, no_exe];
        let names: Vec<&str> = super::games(&games, &Groups::new(), false).iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["New", "Old"]);
        assert!(super::games(&games, &Groups::new(), true).is_empty());
    }
}
