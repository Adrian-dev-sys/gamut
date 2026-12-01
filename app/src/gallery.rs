//! Loads the open game's gallery on worker threads: its list, then only the images in view. Docs: docs/gallery.md.
use gamut_core::gallery::{self, List};
use gamut_core::{Config, Game, Library, Paths};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Duration;

/// How long a game stays open before its images are looked up online, so browsing past games doesn't.
const WAIT: Duration = Duration::from_millis(400);

/// A game and its other versions, whose images do too.
pub struct Family {
    ids: Vec<i64>,
    key: u64,
    pub name: String,
}

impl Family {
    /// `games`: the open one first. None if there are none.
    pub fn new<'a>(games: impl IntoIterator<Item = &'a Game>) -> Option<Family> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let (mut ids, mut name) = (Vec::new(), None);
        for g in games {
            (g.id, &g.name, &g.platform, &g.source_id, &g.links, &g.release_date).hash(&mut h);
            ids.push(g.id);
            name.get_or_insert_with(|| g.name.clone());
        }
        Some(Family { ids, key: h.finish(), name: name? })
    }
}

/// An answer: for which request, the list if there's one, and whether a search follows.
type Answer = (u64, Option<List>, bool);

#[derive(Default)]
struct Queue {
    /// The latest game asked for; older ones are dropped.
    game: Option<(u64, Vec<i64>)>,
    /// Image addresses, the most urgent first, and the ones being loaded.
    want: Vec<String>,
    busy: Vec<String>,
    /// The open game's files, which are never deleted to make room.
    keep: HashSet<PathBuf>,
    answers: Vec<Answer>,
    /// Loaded images, None if they couldn't be.
    images: Vec<(String, Option<PathBuf>)>,
    stop: bool,
}

impl Queue {
    fn next(&mut self) -> Option<String> {
        let at = self.want.iter().position(|u| !self.busy.contains(u))?;
        let url = self.want.remove(at);
        self.busy.push(url.clone());
        Some(url)
    }

    fn finish(&mut self, url: String, path: Option<PathBuf>) {
        self.busy.retain(|u| *u != url);
        self.images.push((url, path));
    }
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    game: Condvar,
    image: Condvar,
}

/// What the workers need.
struct Env {
    ctx: egui::Context,
    paths: Paths,
    cfg: Arc<RwLock<Config>>,
}

#[derive(Default)]
pub struct Gallery {
    /// None: nothing is ever loaded (tests).
    env: Option<Arc<Env>>,
    shared: Arc<Shared>,
    started: bool,
    /// The request's number, the open game and its `Family::key`.
    request: u64,
    open: Option<(i64, u64)>,
    list: Option<Arc<List>>,
    searching: bool,
    loaded: HashMap<String, Option<PathBuf>>,
    cleared: u64,
    /// Show all images instead of one row.
    pub all: bool,
}

impl Gallery {
    pub fn new(ctx: &egui::Context, paths: &Paths, cfg: &Arc<RwLock<Config>>) -> Gallery {
        let mut g = Gallery::default();
        g.env = Some(Arc::new(Env { ctx: ctx.clone(), paths: paths.clone(), cfg: cfg.clone() }));
        g
    }

    /// Takes what the workers finished. Images that aren't asked for again this frame won't load.
    pub fn begin_frame(&mut self) {
        let cleared = gallery::cleared();
        if cleared != self.cleared {
            self.cleared = cleared;
            self.reset();
        }
        let mut q = self.shared.queue.lock().unwrap();
        q.want.clear();
        let (answers, images) = (std::mem::take(&mut q.answers), std::mem::take(&mut q.images));
        for (_, list, searching) in answers.into_iter().filter(|a| a.0 == self.request) {
            self.searching = searching;
            if let Some(l) = list {
                let files = |i: &gallery::Image| [&i.thumb, &i.full].map(|u| self.env.as_ref().map(|e| gallery::file(&gallery::dir(&e.paths.root), u)));
                q.keep = l.images.iter().flat_map(files).flatten().collect();
                self.list = Some(Arc::new(l));
            }
        }
        self.loaded.extend(images);
    }

    /// Looks everything up again: the images were deleted, or the game may have another match.
    pub fn reset(&mut self) {
        if let Some((_, key)) = &mut self.open {
            *key = !*key;
        }
        self.loaded.clear();
    }

    /// The open game. Its list comes from disk at once, or from online a bit later.
    /// True when it's another game than before.
    pub fn show(&mut self, family: &Family) -> bool {
        let now = (family.ids[0], family.key);
        if self.open == Some(now) {
            return false;
        }
        // The same game after a change keeps its images until there are new ones.
        let other = self.open.is_none_or(|o| o.0 != now.0);
        if other {
            (self.list, self.all) = (None, false);
        }
        self.loaded.clear();
        (self.open, self.searching) = (Some(now), false);
        self.request += 1;
        let Some(env) = &self.env else { return other };
        if !std::mem::replace(&mut self.started, true) {
            start(env, &self.shared);
        }
        self.shared.queue.lock().unwrap().game = Some((self.request, family.ids.clone()));
        self.shared.game.notify_all();
        other
    }

    /// The images to show, if any are known.
    pub fn list(&self) -> Option<Arc<List>> {
        self.list.clone().filter(|l| !l.images.is_empty())
    }

    /// Nothing to show yet, but there may be.
    pub fn searching(&self) -> bool {
        self.searching && self.list.is_none()
    }

    /// An image's file once it's there; until then, it's being loaded.
    pub fn file(&self, url: &str) -> Option<PathBuf> {
        match self.loaded.get(url) {
            Some(path) => path.clone(),
            None => {
                let mut q = self.shared.queue.lock().unwrap();
                let known = q.want.iter().chain(&q.busy).chain(q.images.iter().map(|i| &i.0)).any(|u| u == url);
                if !known {
                    q.want.push(url.to_string());
                    self.shared.image.notify_one();
                }
                None
            }
        }
    }

    /// An image's file if it's there already; asks for nothing.
    pub fn ready(&self, url: &str) -> Option<PathBuf> {
        self.loaded.get(url).cloned().flatten()
    }

    pub fn failed(&self, url: &str) -> bool {
        self.loaded.get(url).is_some_and(Option::is_none)
    }

    /// A gallery whose list and files are already there.
    #[cfg(test)]
    pub fn sample(family: &Family, images: &[(gallery::Image, Option<[PathBuf; 2]>)], searching: bool) -> Gallery {
        let mut g = Gallery::default();
        (g.open, g.searching) = (Some((family.ids[0], family.key)), searching);
        if !images.is_empty() {
            let list = List { source: "Steam".into(), images: images.iter().map(|i| i.0.clone()).collect(), ..Default::default() };
            g.list = Some(Arc::new(list));
        }
        for (i, files) in images {
            let Some([thumb, full]) = files else { continue };
            g.loaded.extend([(i.thumb.clone(), Some(thumb.clone())), (i.full.clone(), Some(full.clone()))]);
        }
        g
    }

    #[cfg(test)]
    pub fn fail(&self, url: &str) {
        self.shared.queue.lock().unwrap().finish(url.into(), None);
    }

    /// The images asked for this frame.
    #[cfg(test)]
    pub fn wanted(&self) -> Vec<String> {
        self.shared.queue.lock().unwrap().want.clone()
    }
}

impl Drop for Gallery {
    fn drop(&mut self) {
        // A panic here could end the whole app.
        self.shared.queue.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        self.shared.game.notify_all();
        self.shared.image.notify_all();
    }
}

fn start(env: &Arc<Env>, shared: &Arc<Shared>) {
    let (e, s) = (env.clone(), shared.clone());
    std::thread::spawn(move || lists(&e, &s));
    for _ in 0..3 {
        let (e, s) = (env.clone(), shared.clone());
        std::thread::spawn(move || images(&e, &s));
    }
}

fn lists(env: &Env, s: &Shared) {
    let lib = match Library::open(&env.paths.db) {
        Ok(lib) => lib,
        Err(e) => return log::error!("gallery: {e:#}"),
    };
    let dir = gallery::dir(&env.paths.root);
    let answer = |a: Answer| {
        s.queue.lock().unwrap().answers.push(a);
        env.ctx.request_repaint();
    };
    let mut q = s.queue.lock().unwrap();
    while !q.stop {
        let Some((n, ids)) = q.game.take() else {
            q = s.game.wait(q).unwrap();
            continue;
        };
        drop(q);
        let cfg = env.cfg.read().unwrap().clone();
        let saved = gallery::cached(&dir, &lib, &cfg, &ids);
        let search = !saved.as_ref().is_some_and(List::fresh);
        answer((n, saved, search));
        q = s.queue.lock().unwrap();
        if !search {
            continue;
        }
        q = s.game.wait_timeout_while(q, WAIT, |q| q.game.is_none() && !q.stop).unwrap().0;
        if q.game.is_some() || q.stop {
            continue;
        }
        drop(q);
        let found = gallery::fetch(&dir, &lib, &cfg, &ids);
        answer((n, found.inspect_err(|e| log::warn!("gallery of game {}: {e:#}", ids[0])).ok(), false));
        q = s.queue.lock().unwrap();
    }
}

fn images(env: &Env, s: &Shared) {
    let dir = gallery::dir(&env.paths.root);
    let mut q = s.queue.lock().unwrap();
    while !q.stop {
        let Some(url) = q.next() else {
            q = s.image.wait(q).unwrap();
            continue;
        };
        let keep = q.keep.clone();
        drop(q);
        let new = !gallery::file(&dir, &url).exists();
        let path = gallery::image(&dir, &url).inspect_err(|e| log::warn!("gallery image: {e:#}")).ok();
        if new && path.is_some() {
            gallery::prune(&dir, gallery::CAP, &keep);
        }
        q = s.queue.lock().unwrap();
        q.finish(url, path);
        env.ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family(id: i64, name: &str) -> Family {
        Family::new([&Game { id, ..Game::new_custom(name.into(), None) }]).unwrap()
    }

    fn list(n: usize) -> List {
        let image = |i| gallery::Image { thumb: format!("t{i}"), full: format!("f{i}") };
        List { source: "Steam".into(), images: (0..n).map(image).collect(), ..Default::default() }
    }

    #[test]
    fn only_the_open_games_answer_counts() {
        let mut g = Gallery::default();
        let answer = |g: &mut Gallery, a: Answer| {
            g.shared.queue.lock().unwrap().answers.push(a);
            g.begin_frame();
        };
        g.show(&family(1, "Foo"));
        let first = g.request;
        g.show(&family(1, "Foo"));
        assert_eq!(g.request, first, "asked once");
        answer(&mut g, (first, None, true));
        assert!(g.searching() && g.list().is_none());
        g.all = true;
        g.show(&family(2, "Bar"));
        assert!(!g.searching() && !g.all);
        // Too late: the first game isn't open any more.
        answer(&mut g, (first, Some(list(3)), false));
        assert!(g.list().is_none());
        let second = g.request;
        answer(&mut g, (second, Some(list(2)), true));
        assert!(!g.searching(), "an old list shows while a new one is found");
        // Nothing found online (an error) keeps the old one; "none" replaces it.
        answer(&mut g, (second, None, false));
        assert_eq!(g.list().unwrap().images.len(), 2);
        // A rename asks again and keeps the images meanwhile.
        g.show(&family(2, "Baz"));
        assert!(g.request > second && g.list().is_some());
        let n = g.request;
        answer(&mut g, (n, Some(list(0)), false));
        assert!(g.list().is_none() && !g.searching());
        let n = g.request;
        g.reset();
        g.show(&family(2, "Baz"));
        assert!(g.request > n);
    }

    #[test]
    fn images_load_once_and_only_while_wanted() {
        let mut g = Gallery::default();
        g.show(&family(1, "Foo"));
        assert!(g.file("a").is_none() && g.file("b").is_none() && g.file("a").is_none());
        assert_eq!(g.wanted(), ["a", "b"]);
        assert_eq!(g.shared.queue.lock().unwrap().next().as_deref(), Some("a"));
        // Scrolled away from b; a is still loading.
        g.begin_frame();
        assert!(g.file("a").is_none() && g.wanted().is_empty());
        g.shared.queue.lock().unwrap().finish("a".into(), Some("a.img".into()));
        assert!(g.file("a").is_none() && g.wanted().is_empty(), "finished, but not taken yet");
        g.shared.queue.lock().unwrap().finish("c".into(), None);
        g.begin_frame();
        assert_eq!((g.file("a"), g.file("c"), g.failed("c"), g.failed("a")), (Some("a.img".into()), None, true, false));
        assert!(g.wanted().is_empty(), "a failed image isn't tried again");
        // Until the game is opened again: files can be gone by then.
        g.show(&family(2, "Bar"));
        assert!(!g.failed("c") && g.file("a").is_none());
        assert_eq!(g.wanted(), ["a"]);
    }

    /// The real workers, on a saved list and images: no network.
    #[test]
    fn loads_saved_galleries() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("gamut-gallery-app-{}-{n}", std::process::id()));
        let paths = Paths::at(root.clone()).unwrap();
        let lib = Library::open(&paths.db).unwrap();
        let game = |name: &str| lib.get(lib.add_custom(&Game::new_custom(name.into(), None)).unwrap()).unwrap().unwrap();
        let (a, b) = (game("Foo"), game("Bar"));
        let cfg = Arc::new(RwLock::new(Config::default()));
        let dir = gallery::dir(&paths.root);
        let url = |n: &str| format!("https://images.igdb.com/{n}.jpg");
        let image = gallery::Image { thumb: url("thumb"), full: url("full") };
        let both = [a.id, b.id];
        let list = List { images: vec![image.clone()], until: gamut_core::now() + 999, ..Default::default() };
        gallery::save(&dir, &lib, &cfg.read().unwrap(), &both, list).unwrap();
        std::fs::write(gallery::file(&dir, &image.thumb), b"x").unwrap();

        let mut g = Gallery::new(&egui::Context::default(), &paths, &cfg);
        let fam = Family::new([&a, &b]).unwrap();
        assert_eq!((fam.ids.as_slice(), fam.name.as_str()), (&both[..], "Foo"));
        let start = std::time::Instant::now();
        let wait = |g: &mut Gallery, done: &dyn Fn(&Gallery) -> bool| loop {
            g.begin_frame();
            g.show(&fam);
            if done(g) {
                return;
            }
            assert!(start.elapsed().as_secs() < 60);
            std::thread::sleep(Duration::from_millis(5));
        };
        wait(&mut g, &|g| g.list().is_some());
        assert!(!g.searching && g.list().unwrap().images == [image.clone()]);
        let kept = g.shared.queue.lock().unwrap().keep.len();
        assert_eq!(kept, 2);
        wait(&mut g, &|g| g.file(&image.thumb).is_some());
        assert_eq!(g.file(&image.thumb), Some(gallery::file(&dir, &image.thumb)));
        drop((g, lib));
        for _ in 0..100 {
            if std::fs::remove_dir_all(&root).is_ok() {
                break;
            }
            // The workers close the library once they notice.
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!root.exists());
    }
}
