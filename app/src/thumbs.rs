//! Grid cover textures: decoded off-thread, only for what's on screen, with a bounded cache.
use crossbeam_channel::{unbounded, Receiver};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use gamut_core::{images, Paths};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// Max textures kept on the GPU (~540 KB each).
const CAP: usize = 320;

#[derive(Default)]
struct Queue {
    wanted: Vec<i64>,
    in_flight: HashSet<i64>,
}

pub struct ThumbCache {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    rx: Receiver<(i64, Option<([Color32; 2], ColorImage, u32)>, u64)>,
    /// Bumped when covers change: decodes started before that (for that game, or all after `clear`) are dropped.
    epoch: Arc<AtomicU64>,
    changed: HashMap<i64, u64>,
    floor: u64,
    tex: HashMap<i64, (TextureHandle, u64)>,
    /// Each cover's glow and page colors; kept after the texture is evicted.
    colors: HashMap<i64, [Color32; 2]>,
    missing: HashSet<i64>,
    wanted: Vec<i64>,
    frame: u64,
    /// Decode width in pixels; small lists set their exact on-screen size so the GPU never shrinks them.
    width: Arc<AtomicU32>,
}

impl ThumbCache {
    pub fn new(ctx: &Context, paths: Paths, threads: usize) -> Self {
        let width = Arc::new(AtomicU32::new(images::THUMB_W));
        let queue: Arc<(Mutex<Queue>, Condvar)> = Default::default();
        let (tx, rx) = unbounded();
        let epoch = Arc::new(AtomicU64::new(0));
        for _ in 0..threads {
            let (queue, tx, ctx, paths, width, epoch) = (queue.clone(), tx.clone(), ctx.clone(), paths.clone(), width.clone(), epoch.clone());
            std::thread::spawn(move || loop {
                let id = {
                    let (m, cv) = &*queue;
                    let mut q = m.lock().unwrap();
                    while q.wanted.is_empty() {
                        q = cv.wait(q).unwrap();
                    }
                    let id = q.wanted.remove(0);
                    q.in_flight.insert(id);
                    id
                };
                let (w, e) = (width.load(Ordering::Relaxed), epoch.load(Ordering::SeqCst));
                let img = load(&paths, id, w).map(|(colors, i)| (colors, i, w));
                queue.0.lock().unwrap().in_flight.remove(&id);
                if tx.send((id, img, e)).is_err() {
                    break;
                }
                ctx.request_repaint();
            });
        }
        ThumbCache { queue, rx, colors: HashMap::new(), tex: HashMap::new(), missing: HashSet::new(), wanted: Vec::new(), frame: 0, width, epoch, changed: HashMap::new(), floor: 0 }
    }

    pub fn begin_frame(&mut self, ctx: &Context) {
        self.frame += 1;
        self.wanted.clear();
        for (id, img, e) in self.rx.try_iter() {
            if e < self.floor || self.changed.get(&id).is_some_and(|&c| e < c) {
                continue; // started before a cover change; asked for again if still on screen
            }
            match img {
                Some((.., w)) if w != self.width.load(Ordering::Relaxed) => {} // decoded before a size change
                Some((color, img, _)) => {
                    self.colors.insert(id, color);
                    let t = ctx.load_texture(format!("thumb{id}"), img, TextureOptions::LINEAR);
                    self.tex.insert(id, (t, self.frame));
                }
                None => {
                    self.missing.insert(id);
                }
            }
        }
    }

    /// Texture for a game's cover, queuing a load if needed.
    pub fn get(&mut self, id: i64, has_cover: bool) -> Option<&TextureHandle> {
        if !has_cover || self.missing.contains(&id) {
            return None;
        }
        match self.tex.get_mut(&id) {
            Some((t, used)) => {
                *used = self.frame;
                Some(t)
            }
            None => {
                self.wanted.push(id);
                None
            }
        }
    }

    /// Hands this frame's visible misses to the loaders (dropping stale requests) and evicts.
    pub fn end_frame(&mut self) {
        {
            let (m, cv) = &*self.queue;
            let mut q = m.lock().unwrap();
            let in_flight = std::mem::take(&mut q.in_flight);
            q.wanted = self.wanted.iter().copied().filter(|id| !in_flight.contains(id)).collect();
            q.in_flight = in_flight;
            if !q.wanted.is_empty() {
                cv.notify_all();
            }
        }
        if self.tex.len() > CAP {
            let mut by_age: Vec<(u64, i64)> = self.tex.iter().map(|(id, (_, f))| (*f, *id)).collect();
            by_age.sort_unstable();
            for (f, id) in by_age.into_iter().take(self.tex.len() - CAP) {
                if f + 1 < self.frame {
                    self.tex.remove(&id);
                }
            }
        }
    }

    /// Drops every cached texture (after bulk cover changes).
    pub fn clear(&mut self) {
        self.floor = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.changed.clear();
        self.tex.clear();
        self.missing.clear();
    }

    /// Sets the decode width (pixels), dropping textures made at another width.
    pub fn set_width(&mut self, w: u32) {
        if self.width.swap(w.clamp(16, images::THUMB_W), Ordering::Relaxed) != w.clamp(16, images::THUMB_W) {
            self.clear();
        }
    }

    /// The cover's main color, once its thumbnail has loaded.
    pub fn color(&self, id: i64) -> Option<Color32> {
        self.colors.get(&id).map(|c| c[0])
    }

    /// The color of most of the cover, which can also be black or grey. For its page.
    pub fn page_color(&self, id: i64) -> Option<Color32> {
        self.colors.get(&id).map(|c| c[1])
    }

    /// The game's cover couldn't be loaded.
    pub fn failed(&self, id: i64) -> bool {
        self.missing.contains(&id)
    }

    pub fn invalidate(&mut self, id: i64) {
        self.changed.insert(id, self.epoch.fetch_add(1, Ordering::SeqCst) + 1);
        self.colors.remove(&id);
        self.tex.remove(&id);
        self.missing.remove(&id);
    }
}

/// Covers whose pixels are less colorful than this on average count as grey.
const COLORLESS: f32 = 0.0005;

/// The cover's dominant hue, made bright and saturated enough to glow. Not an average of everything:
/// red and blue would make a purple that isn't on the cover.
fn main_color(img: &ColorImage) -> Color32 {
    const BINS: usize = 24;
    // Weight and weighted color per hue; colorful pixels count most.
    let mut bins = [[0f32; 4]; BINS];
    let mut n = 0;
    for p in img.pixels.iter().step_by(5) {
        n += 1;
        let [r, g, b, _] = p.to_array();
        let (mx, mn) = (r.max(g).max(b) as f32, r.min(g).min(b) as f32);
        let k = ((mx - mn) / 255.0).powi(2) * (mx / 255.0);
        if k > 0.0 {
            let [hue, ..] = crate::tint::hsv(*p);
            let bin = &mut bins[(hue * BINS as f32) as usize % BINS];
            for (s, v) in bin.iter_mut().zip([1.0, r as f32, g as f32, b as f32]) {
                *s += v * k;
            }
        }
    }
    let total: f32 = bins.iter().map(|b| b[0]).sum();
    if total < n as f32 * COLORLESS {
        return crate::theme::ACCENT(); // grey cover: no color of its own
    }
    // Neighboring hues count together, so a color on the edge of two bins doesn't lose.
    let around = |i: usize| {
        let mut sum = [0f32; 4];
        for b in [(i + BINS - 1) % BINS, i, (i + 1) % BINS] {
            sum.iter_mut().zip(bins[b]).for_each(|(s, v)| *s += v);
        }
        sum
    };
    let [w, rgb @ ..] = (0..BINS).map(around).max_by(|a, b| a[0].total_cmp(&b[0])).unwrap_or_default();
    let [r, g, b] = rgb.map(|s| (s / w).round() as u8);
    let mut hsv = egui::ecolor::Hsva::from(Color32::from_rgb(r, g, b));
    (hsv.s, hsv.v) = (hsv.s.clamp(0.45, 0.9), hsv.v.max(0.85));
    Color32::from(hsv)
}

/// A cover's colors, and its image at that width.
fn load(paths: &Paths, id: i64, w: u32) -> Option<([Color32; 2], ColorImage)> {
    let thumb = paths.thumb(id);
    if !thumb.exists() {
        // Rebuild a deleted thumbnail from the stored cover.
        let bytes = std::fs::read(paths.cover(id)).ok()?;
        images::store_thumb(&bytes, &thumb).ok()?;
    }
    let img = images::decode(&thumb, images::THUMB_W).ok()?;
    let size = [img.width as usize, img.height as usize];
    let full = ColorImage::from_rgba_unmultiplied(size, &img.pixels);
    // From the full thumbnail, so the colors don't depend on the grid's size.
    let colors = [main_color(&full), crate::palette::main(&full)];
    if img.width <= w {
        return Some((colors, full));
    }
    let h = (img.height as u64 * w as u64 / img.width as u64).max(1) as u32;
    let full = image::RgbaImage::from_raw(img.width, img.height, img.pixels)?;
    let small = image::imageops::resize(&full, w, h, image::imageops::FilterType::Triangle);
    Some((colors, ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &small)))
}

/// One-off decode for large images (detail panel banner).
pub fn load_large(path: &std::path::Path, max_w: u32) -> Option<ColorImage> {
    let img = images::decode(path, max_w).ok()?;
    Some(ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The color picked for an image with these colors, each with its share in percent.
    fn pick(colors: &[(Color32, usize)]) -> Color32 {
        let pixels: Vec<_> = (0..20).flat_map(|_| colors.iter().flat_map(|&(c, n)| vec![c; n * 5])).collect();
        main_color(&ColorImage::new([100, pixels.len() / 100], pixels))
    }

    #[test]
    fn picks_a_color_that_is_on_the_cover() {
        let hsv = |h: f32| {
            let [r, g, b] = egui::ecolor::rgb_from_hsv((h / 360.0, 0.9, 0.8)).map(|v| (v * 255.0) as u8);
            Color32::from_rgb(r, g, b)
        };
        let check = |colors: &[(Color32, usize)], want: f32| {
            let got = crate::tint::hsv(pick(colors))[0] * 360.0;
            let off = (got - want + 540.0).rem_euclid(360.0) - 180.0;
            assert!(off.abs() < 8.0, "{colors:?}: {got}, not {want}");
        };
        check(&[(Color32::RED, 55), (Color32::BLUE, 45)], 0.0); // Not purple.
        check(&[(hsv(350.0), 30), (hsv(10.0), 30), (hsv(220.0), 40)], 0.0); // Reds at both ends count together.
        check(&[(hsv(0.0), 30), (hsv(50.0), 25), (hsv(220.0), 45)], 220.0); // Red and yellow are different colors.
        check(&[(hsv(100.0), 10), (Color32::GRAY, 90)], 100.0);
        for h in [0.0, 47.0, 120.0, 200.0, 310.0] {
            check(&[(hsv(h), 100)], h);
        }
        for grey in [Color32::BLACK, Color32::GRAY, Color32::WHITE] {
            assert_eq!(pick(&[(grey, 100)]), crate::theme::ACCENT());
        }
    }
}
