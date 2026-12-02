//! The screenshot viewer's and the Gallery row's images: each is resized off-thread to exactly the physical pixels it covers.
//! The shot on screen goes first, so browsing quickly skips the ones passed over.
use egui::{pos2, vec2, Color32, ColorImage, Context, Rect, Shape, TextureHandle, TextureOptions};
use image::{imageops::FilterType, RgbImage};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// Width and height in physical pixels.
pub type Size = [u32; 2];
/// An image, its box, and how it's made.
type Job = (PathBuf, Size, Look);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Look {
    /// The user's screenshots: never changed, only resized.
    Plain,
    /// A gallery image in the viewer: often enlarged, and saved with strong compression.
    Gallery,
    /// A gallery image in the row: cropped to fill its box.
    Tile,
}

/// How much gallery images are sharpened, 0 (a little) to 1.
const VIEWER: f32 = 0.5;
const TILE: f32 = 0.0;

/// How long the window must keep its size before images are resized for it.
const SETTLE: f64 = 0.15;
/// No mipmaps: blending with a half-size copy is what blurs an image shown near its real size.
const OPTIONS: TextureOptions = TextureOptions::LINEAR;

/// The largest size with the image's shape that fits the box. Fitting the result again changes nothing.
pub fn fit([w, h]: Size, [bw, bh]: Size) -> Size {
    let (w, h) = (w.max(1) as u64, h.max(1) as u64);
    let (bw, bh) = (bw.max(1) as u64, bh.max(1) as u64);
    let part = |a: u64, b: u64, c: u64| ((a * b + c / 2) / c).max(1) as u32;
    if bw * h <= bh * w {
        [bw as u32, part(h, bw, w)]
    } else {
        [part(w, bh, h), bh as u32]
    }
}

/// `area` in physical pixels.
pub fn pixels(area: Rect, ppp: f32) -> Size {
    [area.width(), area.height()].map(|v| (v * ppp).round().max(0.0) as u32)
}

/// `size` centered in `area`, starting on a whole physical pixel.
pub fn place(area: Rect, size: Size, ppp: f32) -> Rect {
    let size = vec2(size[0] as f32, size[1] as f32);
    let min = (area.center().to_vec2() * ppp - size / 2.0).round();
    Rect::from_min_size((min / ppp).to_pos2(), size / ppp)
}

/// A plain textured rectangle: no feathering, and egui doesn't move its edges.
pub fn shape(t: &TextureHandle, rect: Rect) -> Shape {
    let mut mesh = egui::Mesh::with_texture(t.id());
    mesh.add_rect_with_uv(rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    Shape::mesh(mesh)
}

/// The size to load for: the first one at once, later ones when they stop changing.
#[derive(Default)]
struct Settle {
    live: Size,
    since: f64,
    used: Option<Size>,
}

impl Settle {
    /// The size, and how long until it's worth asking again.
    fn update(&mut self, live: Size, now: f64) -> (Size, Option<f64>) {
        if live != self.live {
            (self.live, self.since) = (live, now);
        }
        let left = self.since + SETTLE - now;
        match self.used {
            Some(used) if used != live && left > 0.0 => (used, Some(left)),
            _ => (*self.used.insert(live), None),
        }
    }
}

#[derive(Default)]
struct Queue {
    todo: Vec<Job>,
    busy: Vec<Job>,
    done: Vec<(Job, Option<ColorImage>)>,
    /// Woken when an image is ready; None while the viewer is closed.
    ctx: Option<Context>,
    stop: bool,
}

impl Queue {
    fn next(&mut self) -> Option<Job> {
        let job = (!self.todo.is_empty()).then(|| self.todo.remove(0))?;
        self.busy.push(job.clone());
        Some(job)
    }

    fn finish(&mut self, job: Job, img: Option<ColorImage>) {
        self.busy.retain(|b| *b != job);
        if self.ctx.is_some() {
            self.done.push((job, img));
        }
    }
}

#[derive(Default)]
pub struct Sharp {
    /// Started by the first request.
    queue: Option<Arc<(Mutex<Queue>, Condvar)>>,
    /// The box each image was made for, and its texture (None = couldn't be read).
    tex: HashMap<PathBuf, (Size, Option<TextureHandle>)>,
    settle: Settle,
    #[cfg(test)]
    pub asked: Option<Look>,
}

impl Sharp {
    /// Loads `paths`, the most urgent first, for `area`; drops every other image.
    pub fn want(&mut self, ctx: &Context, paths: &[PathBuf], area: Rect, look: Look) {
        #[cfg(test)]
        (self.asked = Some(look));
        let (now, max) = ctx.input(|i| (i.time, i.max_texture_side as u32));
        let live = pixels(area, ctx.pixels_per_point()).map(|v| v.min(max));
        // A minimized window has no size.
        if live.iter().any(|v| *v < 16) {
            return;
        }
        let (size, wait) = self.settle.update(live, now);
        if let Some(s) = wait {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(s));
        }
        self.tex.retain(|p, _| paths.contains(p));
        let queue = self.queue.get_or_insert_with(start).clone();
        let done = std::mem::take(&mut queue.0.lock().unwrap().done);
        for job in done {
            self.take(ctx, job, paths, size);
        }
        let mut q = queue.0.lock().unwrap();
        q.ctx = Some(ctx.clone());
        q.todo = self.missing(paths, size, look);
        let (busy, done): (Vec<Job>, Vec<Job>) = (q.busy.clone(), q.done.iter().map(|d| d.0.clone()).collect());
        q.todo.retain(|j| !busy.contains(j) && !done.contains(j));
        if !q.todo.is_empty() {
            queue.1.notify_all();
        }
    }

    /// Keeps a finished image, unless it's unwanted or a better one is already here.
    fn take(&mut self, ctx: &Context, ((path, made_for, _), img): (Job, Option<ColorImage>), paths: &[PathBuf], size: Size) {
        if !paths.contains(&path) || (made_for != size && self.tex.contains_key(&path)) {
            return;
        }
        let t = img.map(|i| ctx.load_texture("sharp shot", i, OPTIONS));
        self.tex.insert(path, (made_for, t));
        // The row is drawn before this.
        ctx.request_repaint();
    }

    fn missing(&self, paths: &[PathBuf], size: Size, look: Look) -> Vec<Job> {
        let ready = |p: &PathBuf| self.tex.get(p).is_some_and(|t| t.0 == size);
        paths.iter().filter(|p| !ready(p)).map(|p| (p.clone(), size, look)).collect()
    }

    pub fn get(&self, path: &Path) -> Option<&TextureHandle> {
        self.tex.get(path)?.1.as_ref()
    }

    /// Frees the images when the viewer closes.
    pub fn clear(&mut self) {
        self.tex.clear();
        self.settle = Settle::default();
        if let Some(q) = &self.queue {
            let mut q = q.0.lock().unwrap();
            q.todo.clear();
            q.done.clear();
            q.ctx = None;
        }
    }
}

impl Drop for Sharp {
    fn drop(&mut self) {
        if let Some(q) = &self.queue {
            q.0.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
            q.1.notify_all();
        }
    }
}

fn start() -> Arc<(Mutex<Queue>, Condvar)> {
    let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
    for _ in 0..2 {
        let queue = queue.clone();
        std::thread::spawn(move || {
            let (lock, more) = &*queue;
            let mut q = lock.lock().unwrap();
            while !q.stop {
                let Some(job) = q.next() else {
                    q = more.wait(q).unwrap();
                    continue;
                };
                drop(q);
                let img = load(&job);
                q = lock.lock().unwrap();
                q.finish(job, img);
                let ctx = q.ctx.clone();
                drop(q);
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                q = lock.lock().unwrap();
            }
        });
    }
    queue
}

fn load((path, bx, look): &Job) -> Option<ColorImage> {
    let (bx, look) = (*bx, *look);
    let start = Instant::now();
    // Only the file name is logged: Steam's folders are named after the account.
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let read = || anyhow::Ok(image::load_from_memory(&std::fs::read(path)?)?.into_rgb8());
    let img = read().inspect_err(|e| log::warn!("screenshot {name}: {e:#}")).ok()?;
    let (from, decoded) = ([img.width(), img.height()], start.elapsed());
    if look == Look::Tile {
        let img = image::DynamicImage::from(img).resize_to_fill(bx[0], bx[1], FilterType::Lanczos3).into_rgb8();
        return Some(ColorImage::from_rgb([bx[0] as usize, bx[1] as usize], &sharpen(&img, TILE)));
    }
    let [w, h] = fit(from, bx);
    let img = if from == [w, h] { img } else { image::imageops::resize(&img, w, h, FilterType::Lanczos3) };
    let img = if look == Look::Gallery { sharpen(&img, VIEWER) } else { img };
    let out = ColorImage::from_rgb([w as usize, h as usize], &img);
    let rest = start.elapsed() - decoded;
    log::info!("screenshot {name}: {from:?} shown at {:?} in {bx:?}, decoded in {decoded:.0?}, resized in {rest:.0?}", [w, h]);
    Some(out)
}

/// Contrast adaptive sharpening (as in AMD's CAS) of the brightness only: less where it would turn black or white.
fn sharpen(img: &RgbImage, amount: f32) -> RgbImage {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let light: Vec<f32> = img.pixels().map(|p| (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0).collect();
    let peak = -1.0 / (8.0 - 3.0 * amount);
    let mut out = img.clone();
    for (i, p) in out.pixels_mut().enumerate() {
        let (x, y, c) = (i % w, i / w, light[i]);
        // At the borders, the pixel itself.
        let near = |inside: bool, at: usize| if inside { light[at] } else { c };
        let n = [near(x > 0, i.wrapping_sub(1)), near(x + 1 < w, i + 1), near(y > 0, i.wrapping_sub(w)), near(y + 1 < h, i + w)];
        let (min, max) = n.iter().fold((c, c), |(a, b), v| (a.min(*v), b.max(*v)));
        let k = peak * (min.min(1.0 - max) / max.max(1e-4)).clamp(0.0, 1.0).sqrt();
        let change = ((c + k * n.iter().sum::<f32>()) / (1.0 + 4.0 * k) - c) * 255.0;
        p.0 = p.0.map(|v| (v as f32 + change).round().clamp(0.0, 255.0) as u8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_fit_exactly() {
        let screen = [3440, 1440];
        assert_eq!(fit([3440, 1440], screen), screen);
        assert_eq!(fit([4587, 1920], screen), screen);
        assert_eq!(fit([1920, 1080], screen), [2560, 1440]);
        assert_eq!(fit([1080, 1920], screen), [810, 1440]);
        assert_eq!(fit([256, 224], screen), [1646, 1440]);
        assert_eq!(fit([10_000, 1], [100, 100]), [100, 1]);
        assert_eq!(fit([0, 0], [0, 0]), [1, 1]);
        for img in [[3440, 1440], [4587, 1920], [1921, 1081], [333, 777], [5000, 3], [1, 1]] {
            for b in [screen, [1, 1], [1357, 911], [2548, 1067], [16, 4000]] {
                let f = fit(img, b);
                assert!(f[0] <= b[0] && f[1] <= b[1] && (f[0] == b[0] || f[1] == b[1]), "{img:?} in {b:?}: {f:?}");
                assert_eq!(fit(f, b), f, "{img:?} in {b:?}");
            }
        }
    }

    #[test]
    fn images_start_on_a_whole_pixel() {
        for ppp in [1.0, 1.25, 1.35, 1.5, 2.0] {
            for (bx, size) in [([3440, 1440], [3440, 1440]), ([3440, 1440], [2560, 1440]), ([1357, 911], [1357, 570]), ([1001, 700], [800, 699])] {
                let area = Rect::from_min_size(pos2(24.0, 64.0), vec2(bx[0] as f32, bx[1] as f32) / ppp);
                assert_eq!(pixels(area, ppp), bx);
                let r = place(area, size, ppp);
                let (x, y) = (r.left() * ppp, r.top() * ppp);
                assert!((x - x.round()).abs() < 0.002 && (y - y.round()).abs() < 0.002, "{x} {y} at {ppp}");
                assert_eq!(pixels(r, ppp), size);
                assert!((r.center() - area.center()).length() * ppp < 1.0);
            }
        }
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(3440.0, 1440.0) / 1.35);
        assert!(place(screen, [3440, 1440], 1.35).min.to_vec2().length() < 0.001);
    }

    #[test]
    fn a_new_window_size_waits_until_it_settles() {
        let mut s = Settle::default();
        assert_eq!(s.update([100, 100], 5.0), ([100, 100], None));
        for i in 0..10 {
            let (used, wait) = s.update([101 + i, 100], 6.0 + i as f64 * 0.1);
            assert!(used == [100, 100] && wait.is_some_and(|w| w > 0.0 && w < SETTLE + 1e-6));
        }
        assert_eq!(s.update([110, 100], 7.1), ([110, 100], None));
        // Back to the size in use: nothing to wait for.
        s.update([120, 100], 8.0);
        assert_eq!(s.update([110, 100], 8.05), ([110, 100], None));
    }

    #[test]
    fn sharpening_steepens_soft_edges_only() {
        let gray = |v: u8| image::Rgb([v, v, v]);
        // Flat, then a soft step up, then flat again.
        let steps = [80, 80, 80, 100, 140, 160, 160, 160];
        let img = RgbImage::from_fn(8, 5, |x, _| gray(steps[x as usize]));
        let row = |i: &RgbImage| (0..8).map(|x| i.get_pixel(x, 2)[0] as i32).collect::<Vec<_>>();
        let (little, much) = (row(&sharpen(&img, 0.0)), row(&sharpen(&img, 1.0)));
        for r in [&little, &much] {
            assert!(r[0] == 80 && r[1] == 80 && r[6] == 160 && r[7] == 160, "{r:?}");
            assert!(r[4] - r[3] > 40, "{r:?}");
        }
        assert!(much[4] - much[3] > little[4] - little[3]);
        // Next to something bright, dark gray doesn't turn black.
        let dark = RgbImage::from_fn(8, 5, |x, _| gray(if x < 4 { 20 } else { 100 }));
        let r = row(&sharpen(&dark, 1.0));
        assert!(r[3] > 0 && r[3] < 20, "{r:?}");
        // Black to white is as sharp as it gets; colors keep their differences.
        let hard = RgbImage::from_fn(8, 5, |x, _| gray(if x < 4 { 0 } else { 255 }));
        assert_eq!(sharpen(&hard, 1.0), hard);
        let tinted = RgbImage::from_fn(8, 5, |x, _| image::Rgb([steps[x as usize] + 20, steps[x as usize], steps[x as usize] - 20]));
        assert!(sharpen(&tinted, 1.0).pixels().all(|p| p[0] - p[1] == 20 && p[1] - p[2] == 20));
        for (w, h) in [(1, 1), (1, 9), (9, 1)] {
            let one = RgbImage::from_pixel(w, h, gray(90));
            assert_eq!(sharpen(&one, 1.0), one);
        }
    }

    #[test]
    fn only_gallery_images_are_sharpened_and_tiles_fill_their_box() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let file = std::env::temp_dir().join(format!("gamut-sharp-{}-{n}.img", std::process::id()));
        // Red sides, which a 16:9 box cuts off; stripes between them.
        let img = RgbImage::from_fn(400, 180, |x, _| if !(40..360).contains(&x) { image::Rgb([255, 0, 0]) } else if x / 8 % 2 == 0 { image::Rgb([90, 90, 90]) } else { image::Rgb([140, 140, 140]) });
        img.save_with_format(&file, image::ImageFormat::Png).unwrap();
        let load = |bx, look| load(&(file.clone(), bx, look)).unwrap();
        let resized = |i: &RgbImage, w: usize, h: usize| ColorImage::from_rgb([w, h], i);
        let big = image::imageops::resize(&img, 600, 270, FilterType::Lanczos3);
        assert!(load([400, 180], Look::Plain) == resized(&img, 400, 180));
        assert!(load([600, 900], Look::Plain) == resized(&big, 600, 270));
        assert!(load([600, 900], Look::Gallery) == resized(&sharpen(&big, VIEWER), 600, 270));
        let tile = load([160, 90], Look::Tile);
        assert_eq!(tile.size, [160, 90]);
        assert!(tile.pixels.iter().all(|p| p.r() < p.g() + 60), "the middle, without the sides");
        let small = image::DynamicImage::from(img).resize_to_fill(160, 90, FilterType::Lanczos3).into_rgb8();
        assert!(tile == resized(&sharpen(&small, TILE), 160, 90) && tile != resized(&small, 160, 90));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn only_wanted_images_are_loaded_once() {
        let ctx = Context::default();
        let paths: Vec<PathBuf> = ["now", "before", "after"].map(PathBuf::from).to_vec();
        let (small, big) = ([10, 10], [20, 20]);
        let img = |n| Some(ColorImage::filled([n, n], Color32::RED));
        let mut s = Sharp::default();
        let plain = Look::Plain;
        assert_eq!(s.missing(&paths, small, plain), paths.iter().map(|p| (p.clone(), small, plain)).collect::<Vec<_>>());
        // The first one goes first, and isn't picked twice.
        let mut q = Queue { todo: s.missing(&paths, small, plain), ctx: Some(ctx.clone()), ..Default::default() };
        let job = q.next().unwrap();
        assert!(job.0 == paths[0] && q.busy == [job.clone()] && q.next().unwrap().0 == paths[1]);
        q.finish(job, None);
        assert!(q.busy.len() == 1 && q.done.len() == 1);
        // Finished after the viewer closed: not kept.
        q.ctx = None;
        let job = q.busy[0].clone();
        q.finish(job, img(10));
        assert!(q.busy.is_empty() && q.done.len() == 1);

        // Unreadable: not tried again at this size.
        s.take(&ctx, ((paths[1].clone(), small, plain), None), &paths, small);
        // No longer wanted: dropped.
        s.take(&ctx, (("gone".into(), small, plain), img(10)), &paths, small);
        s.take(&ctx, ((paths[0].clone(), small, plain), img(10)), &paths, small);
        assert_eq!(s.missing(&paths, small, plain), [(paths[2].clone(), small, plain)]);
        assert!(s.get(Path::new("gone")).is_none() && s.get(&paths[1]).is_none());
        // A new size: the old image stays until the new one is here, then can't come back.
        assert_eq!(s.missing(&paths, big, plain).len(), 3);
        assert_eq!(s.get(&paths[0]).unwrap().size(), [10, 10]);
        s.take(&ctx, ((paths[0].clone(), big, plain), img(20)), &paths, big);
        s.take(&ctx, ((paths[0].clone(), small, plain), img(10)), &paths, big);
        assert_eq!(s.get(&paths[0]).unwrap().size(), [20, 20]);
        s.clear();
        assert!(s.get(&paths[0]).is_none() && s.settle.used.is_none());
    }
}
