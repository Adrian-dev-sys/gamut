//! The screenshot viewer's images: each is resized off-thread to exactly the physical pixels it covers.
//! The shot on screen goes first, so browsing quickly skips the ones passed over.
use egui::{pos2, vec2, Color32, ColorImage, Context, Rect, Shape, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// Width and height in physical pixels.
pub type Size = [u32; 2];
/// An image, and the box it must fit.
type Job = (PathBuf, Size);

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
}

impl Sharp {
    /// Loads `paths`, the most urgent first, to fit `area`; drops every other image.
    pub fn want(&mut self, ctx: &Context, paths: &[PathBuf], area: Rect) {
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
        q.todo = self.missing(paths, size);
        let (busy, done): (Vec<Job>, Vec<Job>) = (q.busy.clone(), q.done.iter().map(|d| d.0.clone()).collect());
        q.todo.retain(|j| !busy.contains(j) && !done.contains(j));
        if !q.todo.is_empty() {
            queue.1.notify_all();
        }
    }

    /// Keeps a finished image, unless it's unwanted or a better one is already here.
    fn take(&mut self, ctx: &Context, ((path, made_for), img): (Job, Option<ColorImage>), paths: &[PathBuf], size: Size) {
        if !paths.contains(&path) || (made_for != size && self.tex.contains_key(&path)) {
            return;
        }
        let t = img.map(|i| ctx.load_texture("sharp shot", i, OPTIONS));
        self.tex.insert(path, (made_for, t));
    }

    fn missing(&self, paths: &[PathBuf], size: Size) -> Vec<Job> {
        let ready = |p: &PathBuf| self.tex.get(p).is_some_and(|t| t.0 == size);
        paths.iter().filter(|p| !ready(p)).map(|p| (p.clone(), size)).collect()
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
            q.0.lock().unwrap().stop = true;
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
                let img = load(&job.0, job.1);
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

fn load(path: &Path, bx: Size) -> Option<ColorImage> {
    let start = Instant::now();
    // Only the file name is logged: Steam's folders are named after the account.
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let read = || anyhow::Ok(image::load_from_memory(&std::fs::read(path)?)?.into_rgb8());
    let img = read().inspect_err(|e| log::warn!("screenshot {name}: {e:#}")).ok()?;
    let (from, decoded) = ([img.width(), img.height()], start.elapsed());
    let [w, h] = fit(from, bx);
    let img = if from == [w, h] { img } else { image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3) };
    let out = ColorImage::from_rgb([w as usize, h as usize], &img);
    let rest = start.elapsed() - decoded;
    log::info!("screenshot {name}: {from:?} shown at {:?} in {bx:?}, decoded in {decoded:.0?}, resized in {rest:.0?}", [w, h]);
    Some(out)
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
    fn only_wanted_images_are_loaded_once() {
        let ctx = Context::default();
        let paths: Vec<PathBuf> = ["now", "before", "after"].map(PathBuf::from).to_vec();
        let (small, big) = ([10, 10], [20, 20]);
        let img = |n| Some(ColorImage::filled([n, n], Color32::RED));
        let mut s = Sharp::default();
        assert_eq!(s.missing(&paths, small), paths.iter().map(|p| (p.clone(), small)).collect::<Vec<_>>());
        // The first one goes first, and isn't picked twice.
        let mut q = Queue { todo: s.missing(&paths, small), ctx: Some(ctx.clone()), ..Default::default() };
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
        s.take(&ctx, ((paths[1].clone(), small), None), &paths, small);
        // No longer wanted: dropped.
        s.take(&ctx, (("gone".into(), small), img(10)), &paths, small);
        s.take(&ctx, ((paths[0].clone(), small), img(10)), &paths, small);
        assert_eq!(s.missing(&paths, small), [(paths[2].clone(), small)]);
        assert!(s.get(Path::new("gone")).is_none() && s.get(&paths[1]).is_none());
        // A new size: the old image stays until the new one is here, then can't come back.
        assert_eq!(s.missing(&paths, big).len(), 3);
        assert_eq!(s.get(&paths[0]).unwrap().size(), [10, 10]);
        s.take(&ctx, ((paths[0].clone(), big), img(20)), &paths, big);
        s.take(&ctx, ((paths[0].clone(), small), img(10)), &paths, big);
        assert_eq!(s.get(&paths[0]).unwrap().size(), [20, 20]);
        s.clear();
        assert!(s.get(&paths[0]).is_none() && s.settle.used.is_none());
    }
}
