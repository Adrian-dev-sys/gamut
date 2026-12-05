//! In-game overlay: a topmost panel over the running game, opened with Ctrl+Shift+O or PS/Guide (View) + L1.
//! A hidden egui viewport made at startup, so it can be shown while Gamut's window is minimized or in the tray.
use crate::gamepad::Pad;
use crate::ui::Nav;
use egui::{RichText, Ui, ViewportBuilder, ViewportCommand, ViewportId};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const TITLE: &str = "Gamut overlay";
/// Panel width in points.
const WIDTH: f32 = 440.0;

pub fn id() -> ViewportId {
    ViewportId::from_hash_of("gamut_overlay")
}

static REQ: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);
/// Controller presses for the open panel (straight from the gamepad thread: a hidden root repaints slowly).
static PADS: Mutex<Vec<Pad>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();

pub fn init(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
}

/// Hotkey or controller chord: the app opens the panel; an open one closes itself.
pub fn trigger() {
    if !send_pad(Pad::Overlay) {
        REQ.store(true, Ordering::Relaxed);
        if let Some(c) = CTX.get() {
            c.request_repaint_of(ViewportId::ROOT);
        }
    }
}

pub fn take_request() -> bool {
    REQ.swap(false, Ordering::Relaxed)
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Gives a controller press to the open panel; false when it's closed.
pub fn send_pad(p: Pad) -> bool {
    if !is_open() {
        return false;
    }
    PADS.lock().unwrap().push(p);
    if let Some(c) = CTX.get() {
        c.request_repaint_of(id());
    }
    true
}

#[derive(Default, Clone)]
pub struct AchInfo {
    pub got: usize,
    pub total: usize,
    /// Newest unlocks: (name, description).
    pub recent: Vec<(String, String)>,
    /// Locked ones most players have: (name, description, percent).
    pub next: Vec<(String, String, Option<f32>)>,
}

/// What the panel shows; filled by the app when it opens.
#[derive(Default, Clone)]
pub struct Snap {
    pub id: i64,
    pub name: String,
    /// Unix seconds the game was first seen running.
    pub started: i64,
    /// Before this session.
    pub total_min: i64,
    pub today_min: i64,
    pub ach: Option<AchInfo>,
    pub notes: String,
    pub shots: usize,
    /// Gamut takes this game's screenshots (Steam's take their own).
    pub can_shot: bool,
    pub hdr: Option<bool>,
    /// None until read, or when the game plays no sound.
    pub volume: Option<f32>,
    pub pids: Vec<u32>,
}

/// What the panel's controls ask for; run by the panel itself (`run`).
#[derive(Debug, PartialEq)]
enum Act {
    /// Put away; `front`: hand focus back to the game (not after focus moved elsewhere).
    Close { front: bool },
    Screenshot,
    Hdr(bool),
    Volume(f32),
    CloseGame,
    ForceClose,
}

/// Work only the app can do (it owns the library and the game sessions).
#[derive(Debug, PartialEq)]
pub enum Job {
    SaveNotes(i64, String),
    Stop(i64, bool),
}

#[derive(Default)]
pub struct Shared {
    pub open: bool,
    pub snap: Snap,
    /// Notes as they were when the panel opened.
    notes_before: String,
    /// The game window the panel was opened over.
    game: Option<isize>,
    pub jobs: Vec<Job>,
    sel: Option<Item>,
    sure_force: bool,
    had_focus: bool,
}

pub type Handle = Arc<Mutex<Shared>>;

impl Shared {
    pub fn reset(&mut self, snap: Snap, game: Option<isize>) {
        *self = Shared { open: true, notes_before: snap.notes.clone(), snap, game, ..Default::default() };
        PADS.lock().unwrap().clear();
        OPEN.store(true, Ordering::Relaxed);
    }

    fn sel_index(&self, list: &[Item]) -> usize {
        self.sel.and_then(|s| list.iter().position(|i| *i == s)).unwrap_or(0)
    }
}

/// Hides the panel; changed notes become a job for the app.
pub fn close(ctx: &egui::Context, sh: &mut Shared, front: bool) {
    if !sh.open {
        return;
    }
    sh.open = false;
    OPEN.store(false, Ordering::Relaxed);
    if sh.snap.notes != sh.notes_before {
        sh.jobs.push(Job::SaveNotes(sh.snap.id, sh.snap.notes.clone()));
    }
    ctx.send_viewport_cmd_to(id(), ViewportCommand::Visible(false));
    sys::hide(sh.game.take().filter(|_| front));
    wake_app();
}

fn wake_app() {
    if let Some(c) = CTX.get() {
        c.request_repaint_of(ViewportId::ROOT);
    }
}

fn run(ctx: &egui::Context, sh: &mut Shared, a: Act) {
    log::info!("overlay: {a:?}");
    match a {
        Act::Close { front } => close(ctx, sh, front),
        Act::Screenshot => {
            close(ctx, sh, true);
            // Once the game is back in front.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(400));
                crate::shots::trigger();
            });
        }
        Act::Hdr(on) => {
            std::thread::spawn(move || {
                if let Err(e) = gamut_core::hdr::set(on) {
                    log::warn!("overlay: HDR switch failed: {e:#}");
                }
            });
        }
        Act::Volume(v) => crate::volume::set(sh.snap.pids.clone(), v),
        Act::CloseGame | Act::ForceClose => {
            let force = a == Act::ForceClose;
            close(ctx, sh, false);
            sh.jobs.push(Job::Stop(sh.snap.id, force));
            wake_app();
        }
    }
}

/// Controller-reachable rows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Shot,
    Hdr,
    Volume,
    Close,
    Force,
    Back,
}

fn items(s: &Snap) -> Vec<Item> {
    let mut v = Vec::new();
    if s.can_shot {
        v.push(Item::Shot);
    }
    if s.hdr.is_some() {
        v.push(Item::Hdr);
    }
    if s.volume.is_some() {
        v.push(Item::Volume);
    }
    v.extend([Item::Close, Item::Force, Item::Back]);
    v
}

/// One controller press; returns the action it asks for.
fn pad(sh: &mut Shared, p: Pad) -> Option<Act> {
    let list = items(&sh.snap);
    let i = sh.sel_index(&list);
    let item = list[i];
    match p {
        Pad::Nav(Nav::Up) => sh.sel = Some(list[i.saturating_sub(1)]),
        Pad::Nav(Nav::Down) => sh.sel = Some(list[(i + 1).min(list.len() - 1)]),
        Pad::Nav(d @ (Nav::Left | Nav::Right)) if item == Item::Volume => {
            let v = (sh.snap.volume.unwrap_or(1.0) + if d == Nav::Left { -0.05 } else { 0.05 }).clamp(0.0, 1.0);
            sh.snap.volume = Some(v);
            return Some(Act::Volume(v));
        }
        Pad::Confirm => return press(sh, item),
        Pad::Back if sh.sure_force => sh.sure_force = false,
        Pad::Back | Pad::Overlay => return Some(Act::Close { front: true }),
        _ => {}
    }
    if sh.sel.unwrap_or(item) != Item::Force {
        sh.sure_force = false;
    }
    None
}

fn press(sh: &mut Shared, item: Item) -> Option<Act> {
    match item {
        Item::Shot => Some(Act::Screenshot),
        Item::Hdr => {
            let on = !sh.snap.hdr.unwrap_or(false);
            sh.snap.hdr = Some(on);
            Some(Act::Hdr(on))
        }
        Item::Volume => None,
        Item::Close => Some(Act::CloseGame),
        Item::Force if sh.sure_force => Some(Act::ForceClose),
        Item::Force => {
            sh.sure_force = true;
            None
        }
        Item::Back => Some(Act::Close { front: true }),
    }
}

/// "1h 05m"-style duration.
pub fn span(min: i64) -> String {
    if min < 60 { format!("{min} min") } else { format!("{}h {:02}m", min / 60, min % 60) }
}

/// Registers the (hidden) panel; call on every full pass so it always exists.
pub fn register(ctx: &egui::Context, h: &Handle) {
    let builder = ViewportBuilder::default()
        .with_title(TITLE)
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_visible(false)
        .with_inner_size([WIDTH, 760.0]);
    let h = h.clone();
    ctx.show_viewport_deferred(id(), builder, move |ui, _| draw(ui, &h));
}

fn draw(ui: &mut Ui, h: &Handle) {
    let ctx = ui.ctx().clone();
    let mut guard = h.lock().unwrap();
    let sh = &mut *guard;
    if !sh.open {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_secs(1));
    let mut acts: Vec<Act> = Vec::new();
    let pads = std::mem::take(&mut *PADS.lock().unwrap());
    acts.extend(pads.into_iter().filter_map(|p| pad(sh, p)));
    // Clicking back into the game (or anywhere else) puts the panel away.
    match ctx.input(|i| i.viewport().focused) {
        Some(true) if !sh.had_focus => {
            sh.had_focus = true;
            log::info!("overlay: has focus");
        }
        Some(false) if sh.had_focus => {
            sh.had_focus = false;
            acts.push(Act::Close { front: false });
        }
        _ => {}
    }
    if ctx.input(|i| i.viewport().close_requested()) {
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        acts.push(Act::Close { front: true });
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        acts.push(Act::Close { front: true });
    }
    let fill = ui.visuals().panel_fill;
    egui::Frame::NONE.fill(fill).inner_margin(16.0).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| body(ui, sh, &mut acts));
    });
    for a in acts {
        if !sh.open {
            break;
        }
        run(&ctx, sh, a);
    }
}

fn body(ui: &mut Ui, sh: &mut Shared, acts: &mut Vec<Act>) {
    let now = gamut_core::now();
    let local = now + gamut_core::utc_offset();
    let live = ((now - sh.snap.started) / 60).max(0);
    ui.horizontal(|ui| {
        ui.heading(RichText::new(&sh.snap.name).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("{:02}:{:02}", local.rem_euclid(86_400) / 3600, local.rem_euclid(3600) / 60)).size(20.0));
        });
    });
    ui.add_space(8.0);
    crate::theme::card(ui, "This session", |ui| {
        ui.label(RichText::new(format!("Playing for {}", span(live))).size(18.0));
        ui.label(format!("Today {}  ·  Total {}", span(sh.snap.today_min + live), span(sh.snap.total_min + live)));
        for (i, b) in crate::gamepad::batteries().iter().enumerate() {
            let what = if b.charging { " (charging)" } else { "" };
            let n = if crate::gamepad::batteries().len() > 1 { format!(" {}", i + 1) } else { String::new() };
            ui.label(format!("Controller{n}: {}%{what}", b.percent));
        }
    });
    if let Some(a) = &sh.snap.ach {
        ui.add_space(8.0);
        crate::theme::card(ui, "Achievements", |ui| {
            ui.label(format!("{} of {}", a.got, a.total));
            ui.add(egui::ProgressBar::new(if a.total > 0 { a.got as f32 / a.total as f32 } else { 0.0 }).desired_height(6.0));
            if !a.recent.is_empty() {
                ui.add_space(4.0);
                ui.label(crate::theme::note("Recently unlocked"));
                for (n, d) in &a.recent {
                    ui.label(RichText::new(n).strong()).on_hover_text(d);
                }
            }
            if !a.next.is_empty() {
                ui.add_space(4.0);
                ui.label(crate::theme::note("Most players have"));
                for (n, d, p) in &a.next {
                    let pct = p.map(|p| format!("  {p:.0}%")).unwrap_or_default();
                    ui.label(RichText::new(format!("{n}{pct}")).strong());
                    if !d.is_empty() {
                        ui.label(crate::theme::note(d));
                    }
                }
            }
        });
    }
    ui.add_space(8.0);
    crate::theme::card(ui, "Notes", |ui| {
        ui.add(egui::TextEdit::multiline(&mut sh.snap.notes).desired_rows(4).desired_width(f32::INFINITY).hint_text("Passwords, routes, where you stopped…"));
    });
    ui.add_space(8.0);
    let list = items(&sh.snap);
    let sel = list[sh.sel_index(&list)];
    let mut clicked = None;
    crate::theme::card(ui, "Actions", |ui| {
        let mark = |ui: &Ui, r: &egui::Response, it: Item| {
            if it == sel {
                ui.painter().rect_stroke(r.rect.expand(3.0), 6.0, ui.visuals().selection.stroke, egui::StrokeKind::Outside);
            }
        };
        let full = |ui: &mut Ui, text: String| ui.add_sized([ui.available_width(), 32.0], egui::Button::new(text));
        for it in list.iter().copied() {
            let r = match it {
                Item::Shot => {
                    let shots = if sh.snap.shots > 0 { format!("  ({} this session)", sh.snap.shots) } else { String::new() };
                    full(ui, format!("Take a screenshot{shots}"))
                }
                Item::Hdr => full(ui, format!("HDR: {}", if sh.snap.hdr == Some(true) { "on" } else { "off" })),
                Item::Volume => {
                    let mut v = sh.snap.volume.unwrap_or(1.0) * 100.0;
                    let r = ui.horizontal(|ui| {
                        ui.label("Game volume");
                        ui.add(egui::Slider::new(&mut v, 0.0..=100.0).suffix("%").fixed_decimals(0))
                    });
                    if r.inner.changed() {
                        sh.snap.volume = Some(v / 100.0);
                        acts.push(Act::Volume(v / 100.0));
                    }
                    r.response
                }
                Item::Close => full(ui, "Close game".into()),
                Item::Force => full(ui, if sh.sure_force { "Force close: press again to end it".into() } else { "Force close".into() }),
                Item::Back => full(ui, "Back to game".into()),
            };
            mark(ui, &r, it);
            if it != Item::Volume && r.clicked() {
                clicked = Some(it);
            }
            ui.add_space(4.0);
        }
        if !sh.snap.can_shot {
            ui.label(crate::theme::note("Screenshots: Steam's key for Steam games; F12 when it's on in Settings."));
        }
        if sh.snap.volume.is_none() {
            ui.label(crate::theme::note("Game volume shows once the game plays sound."));
        }
    });
    if let Some(it) = clicked {
        sh.sel = Some(it);
        if it != Item::Force {
            sh.sure_force = false;
        }
        acts.extend(press(sh, it));
    }
    ui.add_space(6.0);
    ui.label(crate::theme::note("Ctrl+Shift+O or PS/View + L1 to close"));
}

/// Shows the panel on the game's monitor and gives it focus; `game` is the game's window.
pub fn show(ctx: &egui::Context, game: Option<isize>) {
    sys::place(game, WIDTH);
    ctx.send_viewport_cmd_to(id(), ViewportCommand::Visible(true));
    ctx.request_repaint_of(id());
}

/// The foreground app runs in exclusive fullscreen, where a window can't show over it.
pub fn exclusive_fullscreen() -> bool {
    sys::exclusive_fullscreen()
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// The panel's window (hidden windows included).
    fn panel() -> Option<HWND> {
        unsafe extern "system" fn each(h: HWND, out: LPARAM) -> windows_sys::core::BOOL {
            // SAFETY: `out` is the &mut HWND passed below; plain window queries.
            unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(h, &mut pid);
                if pid == GetCurrentProcessId() {
                    let mut buf = [0u16; 64];
                    let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
                    if String::from_utf16_lossy(&buf[..n.max(0) as usize]) == super::TITLE {
                        *(out as *mut HWND) = h;
                        return 0;
                    }
                }
                1
            }
        }
        let mut h: HWND = std::ptr::null_mut();
        // SAFETY: the callback only writes to `h` while EnumWindows runs.
        unsafe { EnumWindows(Some(each), &mut h as *mut HWND as LPARAM) };
        (!h.is_null()).then_some(h)
    }

    /// Foreground for `h` even without a recent input event of ours (the chord comes from another thread).
    fn front(h: HWND) {
        // SAFETY: plain window calls; the input attachment is undone right away.
        unsafe {
            let fg = GetForegroundWindow();
            let them = GetWindowThreadProcessId(fg, std::ptr::null_mut());
            let me = GetCurrentThreadId();
            let attach = them != 0 && them != me && AttachThreadInput(me, them, 1) != 0;
            BringWindowToTop(h);
            SetForegroundWindow(h);
            if attach {
                AttachThreadInput(me, them, 0);
            }
        }
    }

    pub fn place(game: Option<isize>, width: f32) {
        let Some(p) = panel() else {
            log::warn!("overlay: its window isn't there");
            return;
        };
        // SAFETY: plain window and monitor queries on valid handles.
        unsafe {
            let anchor = game.map(|g| g as HWND).unwrap_or_else(|| GetForegroundWindow());
            let mon = MonitorFromWindow(anchor, MONITOR_DEFAULTTOPRIMARY);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(mon, &mut mi);
            let r = mi.rcMonitor;
            // Per monitor: a DPI-unaware game's window always says 96.
            let (mut dx, mut dy) = (96u32, 96u32);
            GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let dpi = dx.max(96) as f32 / 96.0;
            let w = (width * dpi) as i32;
            let m = (24.0 * dpi) as i32;
            let h = (r.bottom - r.top - 2 * m).max(200);
            let (x, y) = (r.right - w - m, r.top + m);
            SetWindowPos(p, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            // Kept out of screenshots and recordings.
            SetWindowDisplayAffinity(p, WDA_EXCLUDEFROMCAPTURE);
            front(p);
            log::info!("overlay shown at {x},{y} {w}x{h} (scale {dpi}); in front: {}", GetForegroundWindow() == p);
        }
    }

    pub fn hide(game: Option<isize>) {
        if let Some(p) = panel() {
            // SAFETY: valid handle.
            unsafe { ShowWindow(p, SW_HIDE) };
        }
        if let Some(g) = game {
            // SAFETY: `front` checks nothing about `g` beyond being a window handle.
            if unsafe { IsWindow(g as HWND) } != 0 {
                front(g as HWND);
            }
        }
        log::info!("overlay hidden");
    }

    pub fn exclusive_fullscreen() -> bool {
        // SAFETY: plain query.
        let mut s = 0;
        unsafe { SHQueryUserNotificationState(&mut s) == 0 && s == QUNS_RUNNING_D3D_FULL_SCREEN }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn place(_: Option<isize>, _: f32) {}
    pub fn hide(_: Option<isize>) {}
    pub fn exclusive_fullscreen() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(can_shot: bool, volume: Option<f32>) -> Shared {
        Shared { open: true, snap: Snap { can_shot, hdr: Some(false), volume, ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn controller_moves_and_presses() {
        let mut s = shared(true, Some(0.5));
        assert_eq!(pad(&mut s, Pad::Confirm), Some(Act::Screenshot));
        pad(&mut s, Pad::Nav(Nav::Down));
        assert_eq!(pad(&mut s, Pad::Confirm), Some(Act::Hdr(true)));
        pad(&mut s, Pad::Nav(Nav::Down));
        assert_eq!(pad(&mut s, Pad::Nav(Nav::Right)), Some(Act::Volume(0.55)));
        assert_eq!(pad(&mut s, Pad::Back), Some(Act::Close { front: true }));
        for _ in 0..10 {
            pad(&mut s, Pad::Nav(Nav::Down));
        }
        assert_eq!(s.sel, Some(Item::Back));
    }

    #[test]
    fn force_close_needs_two_presses() {
        let mut s = shared(false, None);
        assert_eq!(items(&s.snap), [Item::Hdr, Item::Close, Item::Force, Item::Back]);
        s.sel = Some(Item::Force);
        assert_eq!(pad(&mut s, Pad::Confirm), None);
        assert_eq!(pad(&mut s, Pad::Back), None, "Back cancels first");
        assert_eq!(pad(&mut s, Pad::Confirm), None);
        assert_eq!(pad(&mut s, Pad::Confirm), Some(Act::ForceClose));
    }

    #[test]
    fn spans() {
        assert_eq!(span(5), "5 min");
        assert_eq!(span(125), "2h 05m");
    }
}
