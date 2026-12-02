//! Web images of one page (a game's description and achievements, the Achievements tab).
//! egui keeps every image until it's forgotten, so a page's go when it closes or shows another game.
use egui::{Context, Id};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default)]
struct Group {
    key: Option<i64>,
    uris: HashSet<String>,
}

type Groups = HashMap<&'static str, Group>;

fn id() -> Id {
    Id::NULL.with("page_images")
}

/// Every frame, drawn or not (a dialog over the page keeps it): what `group` shows, None once it's closed.
/// A change frees the images it had, except those another page still shows.
pub fn open(ctx: &Context, group: &'static str, key: Option<i64>) {
    let old = ctx.data_mut(|d| {
        let groups = d.get_temp_mut_or_default::<Groups>(id());
        let g = groups.entry(group).or_default();
        if g.key == key {
            return Vec::new();
        }
        g.key = key;
        let old = std::mem::take(&mut g.uris);
        old.into_iter().filter(|u| !groups.values().any(|o| o.uris.contains(u))).collect()
    });
    forget(ctx, old);
}

/// Remembers an image drawn on `group`'s page.
pub fn keep(ctx: &Context, group: &'static str, uri: &str) {
    ctx.data_mut(|d| {
        let g = d.get_temp_mut_or_default::<Groups>(id()).entry(group).or_default();
        if !g.uris.contains(uri) {
            g.uris.insert(uri.to_string());
        }
    });
}

fn forget(ctx: &Context, uris: Vec<String>) {
    for u in uris {
        // A grey copy is made from the colour one, which has its own cache entry.
        if let Some(src) = u.strip_prefix(crate::gray::PREFIX) {
            ctx.forget_image(src);
        }
        crate::video::forget(&u);
        ctx.forget_image(&u);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Records which images were forgotten.
    #[derive(Default)]
    struct Spy(Mutex<Vec<String>>);

    impl egui::load::BytesLoader for Spy {
        fn id(&self) -> &str {
            "spy"
        }
        fn load(&self, _: &Context, _: &str) -> egui::load::BytesLoadResult {
            Err(egui::load::LoadError::NotSupported)
        }
        fn forget(&self, uri: &str) {
            self.0.lock().unwrap().push(uri.to_string());
        }
        fn forget_all(&self) {}
        fn byte_size(&self) -> usize {
            0
        }
    }

    #[test]
    fn frees_on_another_game_or_close_but_not_shared_ones() {
        let ctx = Context::default();
        let spy = Arc::new(Spy::default());
        ctx.add_bytes_loader(spy.clone());
        let gone = || {
            let mut g = spy.0.lock().unwrap().clone();
            g.sort();
            g
        };
        open(&ctx, "game", Some(1));
        keep(&ctx, "game", "https://x/a.png");
        keep(&ctx, "game", "gray+https://x/b.png");
        keep(&ctx, "game", "https://x/shared.png");
        open(&ctx, "achievements", Some(0));
        keep(&ctx, "achievements", "https://x/shared.png");
        // Many frames with nothing new drawn (a dialog over the page): kept.
        (0..5).for_each(|_| open(&ctx, "game", Some(1)));
        assert!(gone().is_empty());
        open(&ctx, "game", Some(2));
        assert_eq!(gone(), ["gray+https://x/b.png", "https://x/a.png", "https://x/b.png"]);
        open(&ctx, "achievements", None);
        assert!(gone().contains(&"https://x/shared.png".to_string()));
        // Without a page shown, nothing is freed again and again.
        let n = gone().len();
        (0..3).for_each(|_| open(&ctx, "achievements", None));
        assert_eq!(gone().len(), n);
    }
}
