//! Web images of one page (a game's description and achievements, the Achievements tab).
//! egui keeps every image until it's forgotten, so a page's go when it closes or shows another game.
use egui::{Context, Id};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default)]
struct Group {
    key: i64,
    frame: u64,
    uris: HashSet<String>,
}

type Groups = HashMap<&'static str, Group>;

fn id() -> Id {
    Id::NULL.with("page_images")
}

/// The page `group` is drawn this frame, showing `key` (a game id); another key frees the last one's images.
pub fn touch(ctx: &Context, group: &'static str, key: i64) {
    let frame = ctx.cumulative_frame_nr();
    let old = ctx.data_mut(|d| {
        let g = d.get_temp_mut_or_default::<Groups>(id()).entry(group).or_default();
        g.frame = frame;
        if g.key == key {
            return HashSet::new();
        }
        g.key = key;
        std::mem::take(&mut g.uris)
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

/// Every frame: frees the images of pages not drawn last frame.
pub fn free_closed(ctx: &Context) {
    let now = ctx.cumulative_frame_nr();
    let old: Vec<String> = ctx.data_mut(|d| {
        let groups = d.get_temp_mut_or_default::<Groups>(id());
        groups.values_mut().filter(|g| now > g.frame + 1 && !g.uris.is_empty()).flat_map(|g| std::mem::take(&mut g.uris)).collect()
    });
    forget(ctx, old);
}

fn forget(ctx: &Context, uris: impl IntoIterator<Item = String>) {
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
pub fn kept(ctx: &Context, group: &'static str) -> usize {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Groups>(id()).get(group).map_or(0, |g| g.uris.len()))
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

    fn frame(ctx: &Context, f: impl FnMut(&Context)) {
        let mut f = f;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            free_closed(ui.ctx());
            f(ui.ctx());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn frees_on_another_game_and_when_closed() {
        let ctx = Context::default();
        let spy = Arc::new(Spy::default());
        ctx.add_bytes_loader(spy.clone());
        let gone = || spy.0.lock().unwrap().clone();
        frame(&ctx, |c| {
            touch(c, "game", 1);
            keep(c, "game", "https://x/a.png");
            keep(c, "game", "gray+https://x/b.png");
            touch(c, "tab", 0);
            keep(c, "tab", "https://x/t.png");
        });
        // Still drawn: kept.
        frame(&ctx, |c| {
            touch(c, "game", 1);
            touch(c, "tab", 0);
        });
        assert!(gone().is_empty());
        frame(&ctx, |c| {
            touch(c, "game", 2);
            touch(c, "tab", 0);
        });
        let mut g = gone();
        g.sort();
        assert_eq!(g, ["gray+https://x/b.png", "https://x/a.png", "https://x/b.png"]);
        assert_eq!(kept(&ctx, "tab"), 1);
        // The tab isn't drawn for a frame: freed.
        frame(&ctx, |c| touch(c, "game", 2));
        frame(&ctx, |c| touch(c, "game", 2));
        assert!(gone().contains(&"https://x/t.png".to_string()));
        assert_eq!(kept(&ctx, "tab"), 0);
    }
}
