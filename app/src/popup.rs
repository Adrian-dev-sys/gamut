//! Achievement and screenshot popups: a small topmost window that never takes focus, at the top right of the
//! foreground window's monitor. Shows over windowed / borderless games, not exclusive fullscreen.
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
pub struct Popup {
    pub caption: String,
    pub title: String,
    pub text: String,
    /// RGBA pixels, width, height.
    pub icon: Option<(Vec<u8>, u32, u32)>,
    /// An unlocked achievement: the larger card.
    pub unlock: Option<Unlock>,
}

pub struct Unlock {
    pub game: String,
    /// Unlocked and all achievements; 0 = unknown.
    pub done: usize,
    pub total: usize,
    /// Share of players who have it.
    pub percent: Option<f32>,
    pub sound: bool,
}

/// Queues a popup; they show one after another.
pub fn show(p: Popup) {
    static TX: OnceLock<Mutex<Sender<Popup>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || sys::run(rx));
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap().send(p);
}

/// The Settings preview.
pub fn preview(sound: bool) -> Popup {
    let pixel = |x: i32, y: i32| {
        let star = {
            let (dx, dy) = ((x - 64) as f32, (y - 64) as f32);
            let a = dy.atan2(dx) + std::f32::consts::FRAC_PI_2;
            (dx * dx + dy * dy).sqrt() < 34.0 + 14.0 * (a * 5.0).cos()
        };
        if star { [255, 226, 140, 255] } else { [96 - (y / 3) as u8, 62 - (y / 4) as u8, 40, 255] }
    };
    Popup {
        caption: "Achievement unlocked".into(),
        title: "Wise Researcher".into(),
        text: "Complete the game with puzzle difficulty set to \"Hard\".".into(),
        icon: Some(((0..128).flat_map(|y| (0..128).flat_map(move |x| pixel(x, y))).collect(), 128, 128)),
        unlock: Some(Unlock { game: "Your game".into(), done: 21, total: 56, percent: Some(4.2), sound }),
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn run(rx: super::Receiver<super::Popup>) {
        for _ in rx {}
    }
}

#[cfg(windows)]
mod sys {
    use super::{Popup, Receiver};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const GOLD: [f32; 3] = [232.0, 184.0, 74.0];
    const WHITE: [f32; 3] = [240.0, 242.0, 246.0];
    const DIM: [f32; 3] = [166.0, 172.0, 184.0];
    /// Space around the card for its shadow.
    const PAD: f32 = 18.0;
    const SLIDE: f32 = 0.35;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Screen DPI scale (Gamut is DPI aware).
    fn scale() -> f32 {
        // SAFETY: the screen DC is released right after use.
        unsafe {
            let dc = GetDC(std::ptr::null_mut());
            let dpi = GetDeviceCaps(dc, LOGPIXELSY as i32);
            ReleaseDC(std::ptr::null_mut(), dc);
            if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 }
        }
    }

    /// A 32-bit bitmap in its own DC: top-down, premultiplied BGRA.
    pub struct Bitmap {
        dc: HDC,
        bmp: HBITMAP,
        old: HGDIOBJ,
        bits: *mut u8,
        pub w: i32,
        pub h: i32,
    }

    impl Bitmap {
        fn new(w: i32, h: i32) -> Option<Bitmap> {
            // SAFETY: freed in Drop; the DIB owns `bits`.
            unsafe {
                let mut bmi: BITMAPINFO = std::mem::zeroed();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                };
                let dc = CreateCompatibleDC(std::ptr::null_mut());
                let mut bits = std::ptr::null_mut();
                let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
                if bmp.is_null() || bits.is_null() {
                    DeleteDC(dc);
                    return None;
                }
                let old = SelectObject(dc, bmp as _);
                Some(Bitmap { dc, bmp, old, bits: bits.cast(), w, h })
            }
        }

        pub fn pixels(&mut self) -> &mut [u8] {
            // SAFETY: the DIB has w * h 4-byte pixels; GdiFlush ends any pending drawing first.
            unsafe {
                GdiFlush();
                std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize)
            }
        }
    }

    impl Drop for Bitmap {
        fn drop(&mut self) {
            // SAFETY: made in `new`, dropped once.
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bmp as _);
                DeleteDC(self.dc);
            }
        }
    }

    #[derive(Clone, Copy)]
    struct Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
    }

    impl Rect {
        /// Distance from the rounded rectangle's edge (negative inside).
        fn dist(&self, px: f32, py: f32) -> f32 {
            let qx = (px - self.x - self.w / 2.0).abs() - self.w / 2.0 + self.r;
            let qy = (py - self.y - self.h / 2.0).abs() - self.h / 2.0 + self.r;
            (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - self.r
        }

        /// How much of a pixel it covers.
        fn cover(&self, px: f32, py: f32) -> f32 {
            (0.5 - self.dist(px, py)).clamp(0.0, 1.0)
        }
    }

    fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }

    /// Draws the whole popup, shadow included.
    pub fn render(p: &Popup, s: f32) -> Option<Bitmap> {
        let big = p.unlock.as_ref();
        let rare = big.and_then(|u| u.percent).filter(|p| *p < 10.0);
        let (cw, ch, icon_sz, inset) = if big.is_some() { (500.0, 140.0, 108.0, 16.0) } else { (400.0, 84.0, 60.0, 12.0) };
        let (w, h) = (((cw + PAD * 2.0) * s).ceil() as i32, ((ch + PAD * 2.0) * s).ceil() as i32);
        let at = |x: f32, y: f32, w: f32, h: f32, r: f32| Rect { x: (PAD + x) * s, y: (PAD + y) * s, w: w * s, h: h * s, r: r * s };
        let card = at(0.0, 0.0, cw, ch, 14.0);
        let spot = at(inset, inset, icon_sz, icon_sz, if big.is_some() { 12.0 } else { 8.0 });
        let left = if p.icon.is_some() { inset * 2.0 + icon_sz + 2.0 } else { inset + 6.0 };
        let right = cw - 18.0;

        // Scaled once, to exactly its size here: store icons are often only 64 px.
        let n = spot.w.round().max(1.0) as u32;
        let icon = p.icon.as_ref().and_then(|(px, w, h)| image::RgbaImage::from_raw(*w, *h, px.clone())).map(|i| {
            let side = i.width().min(i.height());
            let sq = image::imageops::crop_imm(&i, (i.width() - side) / 2, (i.height() - side) / 2, side, side).to_image();
            image::imageops::resize(&sq, n, n, image::imageops::FilterType::CatmullRom)
        });
        let bar = big.filter(|u| u.total > 0).map(|u| {
            let full = at(left, ch - 18.0, right - left, 5.0, 2.5);
            let done = Rect { w: (full.w * (u.done as f32 / u.total as f32).min(1.0)).max(full.h), ..full };
            (full, done)
        });

        let mut b = Bitmap::new(w, h)?;
        let mut alpha = vec![0u8; (w * h) as usize];
        let (gx, gy, glow) = (spot.x + spot.w / 2.0, spot.y + spot.h / 2.0, if rare.is_some() { 0.42 } else { 0.28 });
        let edge = if big.is_some() { mix([60.0; 3], GOLD, 0.75) } else { [70.0, 75.0, 88.0] };
        for (i, px) in b.pixels().chunks_exact_mut(4).enumerate() {
            let (x, y) = ((i as i32 % w) as f32 + 0.5, (i as i32 / w) as f32 + 0.5);
            let d = card.dist(x, y);
            let inside = (0.5 - d).clamp(0.0, 1.0);
            let shadow = 0.5 * (1.0 - card.dist(x, y - 3.0 * s).max(0.0) / ((PAD - 3.0) * s)).clamp(0.0, 1.0).powi(2);
            let mut c = [0.0; 3];
            if inside > 0.0 {
                c = mix([38.0, 42.0, 54.0], [19.0, 21.0, 28.0], (y - card.y) / card.h);
                if big.is_some() {
                    let r2 = ((x - gx).powi(2) + (y - gy).powi(2)) / (150.0 * s).powi(2);
                    c = mix(c, GOLD, glow * (-r2 * 2.2).exp());
                }
                // Border, thicker for achievements.
                let t = if big.is_some() { 1.6 } else { 1.0 } * s;
                c = mix(c, edge, (d + t + 0.5).clamp(0.0, 1.0));
                if let Some(icon) = &icon {
                    if big.is_some() {
                        let ring = Rect { x: spot.x - 2.0 * s, y: spot.y - 2.0 * s, w: spot.w + 4.0 * s, h: spot.h + 4.0 * s, r: spot.r + 2.0 * s };
                        c = mix(c, GOLD, ring.cover(x, y) * 0.9);
                    }
                    let cover = spot.cover(x, y);
                    if cover > 0.0 {
                        let (ix, iy) = ((x - spot.x).max(0.0) as u32, (y - spot.y).max(0.0) as u32);
                        let q = icon.get_pixel(ix.min(n - 1), iy.min(n - 1)).0;
                        c = mix(c, mix([26.0, 28.0, 36.0], [q[0] as f32, q[1] as f32, q[2] as f32], q[3] as f32 / 255.0), cover);
                    }
                }
                if let Some((full, done)) = &bar {
                    c = mix(c, [66.0, 70.0, 84.0], full.cover(x, y));
                    c = mix(c, GOLD, done.cover(x, y));
                }
            }
            let a = inside + shadow * (1.0 - inside);
            let v = |f: f32| (f * inside).round().clamp(0.0, 255.0) as u8;
            alpha[i] = (a * 255.0).round() as u8;
            px.copy_from_slice(&[v(c[2]), v(c[1]), v(c[0]), alpha[i]]);
        }

        let face = wide("Segoe UI");
        let line = |text: &str, size: f32, weight: i32, color: [f32; 3], (x0, y0, x1): (f32, f32, f32), flags: u32, lines: f32| {
            // DrawTextW crashes on an empty Vec's pointer.
            if text.is_empty() {
                return;
            }
            // SAFETY: the DC lives as long as `b`; the font is deleted after use.
            unsafe {
                let px = |v: f32| ((PAD + v) * s).round() as i32;
                let font = CreateFontW(-((size * s).round() as i32), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY as u32, 0, face.as_ptr());
                let old = SelectObject(b.dc, font as _);
                SetBkMode(b.dc, TRANSPARENT as i32);
                let [r, g, bl] = color.map(|v| v as u32);
                SetTextColor(b.dc, r | g << 8 | bl << 16);
                let mut m: TEXTMETRICW = std::mem::zeroed();
                GetTextMetricsW(b.dc, &mut m);
                let t: Vec<u16> = text.encode_utf16().collect();
                let bottom = px(y0) + (m.tmHeight as f32 * lines) as i32;
                let mut r = RECT { left: px(x0), top: px(y0), right: px(x1), bottom };
                DrawTextW(b.dc, t.as_ptr(), t.len() as i32, &mut r, flags | DT_END_ELLIPSIS | DT_NOPREFIX);
                SelectObject(b.dc, old);
                DeleteObject(font as _);
            }
        };
        let one = DT_SINGLELINE;
        match big {
            Some(u) => {
                let caption = p.caption.to_uppercase();
                let caption = rare.map_or(caption.clone(), |p| format!("{caption}  ·  RARE {p:.1}%"));
                line(&caption, 11.5, 700, GOLD, (left, 12.0, right), one, 1.0);
                line(&p.title, 21.0, 600, WHITE, (left, 27.0, right), one, 1.0);
                line(&p.text, 13.5, 400, DIM, (left, 57.0, right), DT_WORDBREAK | DT_EDITCONTROL, 2.0);
                let count = match (u.done, u.total) {
                    (_, 0) => String::new(),
                    (d, t) if d >= t => format!("{t} / {t}  ·  Complete!"),
                    (d, t) => format!("{d} / {t}"),
                };
                let split = if count.is_empty() { right } else { right - 130.0 };
                line(&u.game, 12.0, 400, DIM, (left, 102.0, split), one, 1.0);
                line(&count, 12.0, 600, WHITE, (split, 102.0, right), one | DT_RIGHT, 1.0);
            }
            None => {
                line(&p.caption, 12.5, 400, GOLD, (left, 11.0, right), one, 1.0);
                line(&p.title, 17.0, 600, WHITE, (left, 28.0, right), one, 1.0);
                line(&p.text, 12.5, 400, DIM, (left, 54.0, right), one, 1.0);
            }
        }
        // GDI text clears the alpha of the pixels it draws.
        for (px, a) in b.pixels().chunks_exact_mut(4).zip(&alpha) {
            px[3] = *a;
        }
        Some(b)
    }

    pub fn run(rx: Receiver<Popup>) {
        let class = wide("GamutPopup");
        // SAFETY: plain Win32 window creation on this thread, which also handles its messages.
        unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: inst,
                lpszClassName: class.as_ptr(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            for p in rx {
                let s = scale();
                let Some(b) = render(&p, s) else { continue };
                let mon = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
                GetMonitorInfoW(mon, &mut mi);
                // The shadow is part of the window.
                let m = ((24.0 - PAD) * s) as i32;
                let (x, y) = (mi.rcWork.right - b.w - m, mi.rcWork.top + m);
                let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
                let hwnd = CreateWindowExW(ex, class.as_ptr(), class.as_ptr(), WS_POPUP, x, y, b.w, b.h, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null());
                if hwnd.is_null() {
                    continue;
                }
                // Keep popups out of screenshots and recordings.
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
                // `t`: 0 = hidden, 1 = in place.
                let place = |t: f32| {
                    let ease = 1.0 - (1.0 - t).powi(3);
                    let pos = POINT { x: x + ((1.0 - ease) * 70.0 * s) as i32, y };
                    let size = SIZE { cx: b.w, cy: b.h };
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: (ease * 255.0) as u8,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    };
                    UpdateLayeredWindow(hwnd, std::ptr::null_mut(), &pos, &size, b.dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA);
                };
                place(0.0);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                if p.unlock.as_ref().is_some_and(|u| u.sound) {
                    crate::sound::chime();
                }
                let total = if p.unlock.is_some() { 7.0 } else { 5.0 };
                let start = Instant::now();
                let mut still = false;
                loop {
                    let mut msg: MSG = std::mem::zeroed();
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let t = start.elapsed().as_secs_f32();
                    if t >= total {
                        break;
                    }
                    let shown = (t / SLIDE).min((total - t) / SLIDE).clamp(0.0, 1.0);
                    if shown < 1.0 || !still {
                        place(shown);
                    }
                    still = shown >= 1.0;
                    std::thread::sleep(Duration::from_millis(if still { 50 } else { 8 }));
                }
                DestroyWindow(hwnd);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn png(p: &Popup, scale: f32, path: &std::path::Path) {
        let mut b = sys::render(p, scale).unwrap();
        let (w, h) = (b.w as u32, b.h as u32);
        // Over a mid-grey "game", to see the shadow.
        let rgb = b.pixels().chunks_exact(4).flat_map(|c| [2, 1, 0].map(|i| c[i].saturating_add((110 * (255 - c[3] as u32) / 255) as u8)));
        image::RgbImage::from_raw(w, h, rgb.collect()).unwrap().save(path).unwrap();
    }

    #[test]
    fn draws_popups() {
        for p in [preview(false), Popup { caption: "Screenshot saved".into(), title: "G".into(), ..Default::default() }] {
            let mut b = sys::render(&p, 1.5).unwrap();
            let (w, h) = (b.w as usize, b.h as usize);
            let px = b.pixels();
            let alpha = |x: usize, y: usize| px[(y * w + x) * 4 + 3];
            assert_eq!((alpha(0, 0), alpha(w / 2, h / 2)), (0, 255));
            // Premultiplied, as Windows needs.
            assert!(px.chunks_exact(4).all(|c| c[..3].iter().all(|v| *v <= c[3])));
        }
    }

    /// Saves pictures of the popups to GAMUT_POPUP_DIR.
    #[test]
    #[ignore]
    fn save_pictures() {
        let dir = std::path::PathBuf::from(std::env::var("GAMUT_POPUP_DIR").unwrap());
        png(&preview(false), 1.5, &dir.join("unlock.png"));
        let mut p = preview(false);
        p.title = "A very long achievement title that can't possibly fit on one line".into();
        p.text = "A long description that goes on for a while, wraps to a second line and then still has too much text to fit in the card.".into();
        p.icon = Some(([90u8, 140, 200, 255].repeat(64 * 64), 64, 64));
        p.unlock = Some(Unlock { game: "Another game".into(), done: 56, total: 56, percent: Some(48.0), sound: false });
        png(&p, 1.0, &dir.join("long.png"));
        let shot = Popup { caption: "Screenshot saved".into(), title: "SILENT HILL f".into(), text: "2026-11-29.png".into(), ..Default::default() };
        png(&Popup { icon: Some(([200u8, 60, 60, 255].repeat(64 * 64), 64, 64)), ..shot }, 1.5, &dir.join("shot.png"));
    }
}
