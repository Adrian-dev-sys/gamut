//! In-game overlay: a topmost panel over the running game, opened with Alt+G or PS/Guide (View) + L1.
//! A hidden egui viewport made at startup, so it can be shown while Gamut's window is minimized or in the tray.
//! It never takes focus (games pause or drop input when they lose it): clicks and keys come through the hooks in `shots.rs`.
use crate::gamepad::Pad;
use crate::ui::Nav;
use egui::{vec2, Color32, ColorImage, RichText, TextureHandle, Ui, ViewportBuilder, ViewportCommand, ViewportId};
use gamut_core::screenshots::Shot;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

pub const TITLE: &str = "Gamut overlay";
/// Panel width in points.
const WIDTH: f32 = 440.0;
/// Slide in/out, seconds.
const SLIDE: f32 = 0.2;
/// Screenshots on the panel.
pub const SHOTS: usize = 6;
/// Close game / Force close: a second press counts after this long (not a double click) and until `ARM_FOR`.
const ARM_GAP: f64 = 0.5;
const ARM_FOR: f64 = 5.0;
const ICON: f32 = 40.0;

pub fn id() -> ViewportId {
    ViewportId::from_hash_of("gamut_overlay")
}

static REQ: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);
/// A game runs and the overlay is on: Alt+G is ours.
static ARMED: AtomicBool = AtomicBool::new(false);
/// Controller presses for the open panel (straight from the gamepad thread: a hidden root repaints slowly).
static PADS: Mutex<Vec<Pad>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();
/// Keys from the keyboard hook while the panel is open (the game doesn't get them).
static KEYS: Mutex<Vec<KeyIn>> = Mutex::new(Vec::new());

/// One key press or release for the panel.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyIn {
    pub key: Option<egui::Key>,
    pub down: bool,
    pub repeat: bool,
    pub mods: egui::Modifiers,
    /// What it types, with the current keyboard layout.
    pub text: Option<String>,
}

/// Hands a key to the open panel.
pub fn send_key(k: KeyIn) {
    KEYS.lock().unwrap().push(k);
    if let Some(c) = CTX.get() {
        c.request_repaint_of(id());
    }
}

/// The egui key for a Windows virtual-key code.
pub fn key_of(vk: u32) -> Option<egui::Key> {
    use egui::Key::*;
    let letters = [A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z];
    let digits = [Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9];
    Some(match vk {
        0x41..=0x5A => letters[(vk - 0x41) as usize],
        0x30..=0x39 => digits[(vk - 0x30) as usize],
        0x60..=0x69 => digits[(vk - 0x60) as usize],
        0x08 => Backspace,
        0x09 => Tab,
        0x0D => Enter,
        0x1B => Escape,
        0x20 => Space,
        0x21 => PageUp,
        0x22 => PageDown,
        0x23 => End,
        0x24 => Home,
        0x25 => ArrowLeft,
        0x26 => ArrowUp,
        0x27 => ArrowRight,
        0x28 => ArrowDown,
        0x2D => Insert,
        0x2E => Delete,
        _ => return None,
    })
}

/// A key as a controller press, when Notes isn't being typed in.
fn key_pad(k: egui::Key) -> Option<Pad> {
    use egui::Key::*;
    Some(match k {
        ArrowUp => Pad::Nav(Nav::Up),
        ArrowDown => Pad::Nav(Nav::Down),
        ArrowLeft => Pad::Nav(Nav::Left),
        ArrowRight => Pad::Nav(Nav::Right),
        Enter | Space => Pad::Confirm,
        Backspace => Pad::Back,
        _ => return None,
    })
}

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

pub fn armed() -> bool {
    ARMED.load(Ordering::Relaxed)
}

pub fn set_armed(on: bool) {
    ARMED.store(on, Ordering::Relaxed);
}

/// Gives a controller press (or Esc) to the open panel; false when it's closed.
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

/// Seconds on a steady clock.
fn clock() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

#[derive(Default, Clone, Debug)]
pub struct AchRow {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub percent: Option<f32>,
    /// (value, max) from Steam's stats.
    pub progress: Option<(f32, f32)>,
}

#[derive(Default, Clone)]
pub struct AchInfo {
    pub got: usize,
    pub total: usize,
    pub recent: Vec<AchRow>,
    /// Locked ones with the most progress (Steam stats; filled in after opening).
    pub close: Vec<AchRow>,
    /// Locked ones most players have.
    pub common: Vec<AchRow>,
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
    /// The game page's cover color.
    pub tint: Option<Color32>,
    /// Newest first, at most `SHOTS`.
    pub shots: Vec<Shot>,
    /// All of the game's screenshots (to notice new ones).
    pub shot_count: usize,
    /// None until read.
    pub volume: Option<f32>,
}

/// What the panel's controls ask for; run by the panel itself (`run`).
#[derive(Debug, PartialEq)]
enum Act {
    /// Put away; `front`: hand focus back to the game if the panel has it.
    Close { front: bool },
    Screenshot,
    Volume(f32),
    CloseGame,
    ForceClose,
    View(Option<usize>),
}

/// Work only the app can do (it owns the library and the game sessions).
#[derive(Debug, PartialEq)]
pub enum Job {
    SaveNotes(i64, String),
    Stop(i64, bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Slot {
    Icon,
    Thumb(usize),
    View(usize),
}

#[derive(Default)]
pub struct Shared {
    pub open: bool,
    /// The window is up (also while sliding out).
    shown: bool,
    pub snap: Snap,
    /// Bumped on every opening; late image loads for an older one are dropped.
    pub generation: u64,
    notes_before: String,
    /// The game window the panel was opened over (None: Gamut was in front).
    game: Option<isize>,
    /// The window in front at opening; another one coming to front puts the panel away.
    front: Option<isize>,
    pub jobs: Vec<Job>,
    sel: Option<Item>,
    shot_sel: usize,
    /// Close game / Force close waiting for a second press, since when.
    pending: Option<(Item, f64)>,
    /// Slide start and direction.
    slide: Option<(Instant, bool)>,
    last_pos: f32,
    /// Index into `snap.shots` shown full size.
    view: Option<usize>,
    loaded: Vec<(u64, Slot, ColorImage)>,
    tex: HashMap<Slot, TextureHandle>,
    /// The first frame of this opening was drawn (logged once).
    drawn: bool,
    /// Notes has egui's focus: keys go to it.
    typing: bool,
}

pub type Handle = Arc<Mutex<Shared>>;

impl Shared {
    pub fn reset(&mut self, snap: Snap, game: Option<isize>, front: Option<isize>) {
        let generation = self.generation + 1;
        *self = Shared { open: true, shown: true, notes_before: snap.notes.clone(), snap, game, front, generation, slide: Some((Instant::now(), true)), ..Default::default() };
        PADS.lock().unwrap().clear();
        KEYS.lock().unwrap().clear();
        OPEN.store(true, Ordering::Relaxed);
    }

    fn sel_index(&self, list: &[Item]) -> usize {
        self.sel.and_then(|s| list.iter().position(|i| *i == s)).unwrap_or(0)
    }

    /// The window is up (also while sliding out).
    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// New screenshot list; their thumbnails load again.
    pub fn set_shots(&mut self, shots: Vec<Shot>, count: usize) {
        self.snap.shots = shots;
        self.snap.shot_count = count;
        self.tex.retain(|s, _| *s == Slot::Icon);
        // Pictures still loading for the old list would land in the new list's slots.
        self.generation += 1;
        let g = self.generation;
        self.loaded.retain_mut(|(n, s, _)| (*s == Slot::Icon).then(|| *n = g).is_some());
        if self.view.take().is_some() {
            sys::expand(false);
        }
        self.shot_sel = self.shot_sel.min(self.snap.shots.len().saturating_sub(1));
    }

    /// 0 (hidden) to 1 (in place), and whether the slide is over.
    fn slide_pos(&self) -> (f32, bool) {
        let Some((start, inward)) = self.slide else { return (if self.open { 1.0 } else { 0.0 }, true) };
        let p = (start.elapsed().as_secs_f32() / SLIDE).clamp(0.0, 1.0);
        let pos = if inward { 1.0 - (1.0 - p).powi(3) } else { (1.0 - p).powi(3) };
        (pos, p >= 1.0)
    }
}

/// Loads pictures for opening `generation` of the panel (icon, thumbnails, a full-size shot) on a thread.
pub fn load(h: &Handle, generation: u64, jobs: Vec<(Slot, PathBuf, u32)>) {
    if jobs.is_empty() {
        return;
    }
    let h = h.clone();
    std::thread::spawn(move || {
        for (slot, path, w) in jobs {
            let Some(img) = crate::thumbs::load_large(&path, w) else { continue };
            let mut sh = h.lock().unwrap();
            if sh.generation != generation {
                return;
            }
            sh.loaded.push((generation, slot, img));
            drop(sh);
            if let Some(c) = CTX.get() {
                c.request_repaint_of(id());
            }
        }
    });
}

/// The thumbnails of `snap.shots`.
pub fn thumb_jobs(snap: &Snap) -> Vec<(Slot, PathBuf, u32)> {
    snap.shots.iter().enumerate().map(|(i, s)| (Slot::Thumb(i), s.thumb.clone().filter(|t| t.exists()).unwrap_or_else(|| s.path.clone()), 400)).collect()
}

/// Puts the panel away (sliding out); changed notes become a job for the app.
pub fn close(ctx: &egui::Context, sh: &mut Shared, front: bool) {
    if !sh.open {
        return;
    }
    sh.open = false;
    OPEN.store(false, Ordering::Relaxed);
    if sh.snap.notes != sh.notes_before {
        sh.jobs.push(Job::SaveNotes(sh.snap.id, sh.snap.notes.clone()));
    }
    if sh.view.take().is_some() {
        sys::expand(false);
    }
    if front {
        sys::give_back(sh.game);
    }
    sh.slide = Some((Instant::now(), false));
    ctx.request_repaint_of(id());
    wake_app();
}

/// Redraws the panel (after a worker filled something in).
pub fn send_repaint() {
    if let Some(c) = CTX.get() {
        c.request_repaint_of(id());
    }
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
        // The panel is kept out of captures, so it can stay up.
        Act::Screenshot => {
            if let Some(g) = sh.game {
                crate::shots::take_of(g, sh.snap.id);
            }
        }
        Act::Volume(v) => crate::volume::set(v),
        Act::CloseGame | Act::ForceClose => {
            let force = a == Act::ForceClose;
            close(ctx, sh, false);
            sh.jobs.push(Job::Stop(sh.snap.id, force));
            wake_app();
        }
        Act::View(v) => {
            if v.is_some() != sh.view.is_some() {
                sys::expand(v.is_some());
            }
            sh.view = v;
            if let Some(i) = v.filter(|i| !sh.tex.contains_key(&Slot::View(*i))) {
                if let Some(h) = HANDLE.get() {
                    load(h, sh.generation, vec![(Slot::View(i), sh.snap.shots[i].path.clone(), 2560)]);
                }
            }
        }
    }
}

/// The panel's handle, for loads started from inside it.
static HANDLE: OnceLock<Handle> = OnceLock::new();

/// Controller-reachable rows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Shot,
    Shots,
    Volume,
    Close,
    Force,
    Back,
}

fn items(sh: &Shared) -> Vec<Item> {
    let mut v = Vec::new();
    if sh.game.is_some() {
        v.push(Item::Shot);
    }
    if !sh.snap.shots.is_empty() {
        v.push(Item::Shots);
    }
    if sh.snap.volume.is_some() {
        v.push(Item::Volume);
    }
    v.extend([Item::Close, Item::Force, Item::Back]);
    v
}

/// One controller press (or Esc) at time `now`; returns the action it asks for.
fn pad(sh: &mut Shared, p: Pad, now: f64) -> Option<Act> {
    if let Some(i) = sh.view {
        let n = sh.snap.shots.len();
        return match p {
            Pad::Nav(Nav::Left) if i > 0 => Some(Act::View(Some(i - 1))),
            Pad::Nav(Nav::Right) if i + 1 < n => Some(Act::View(Some(i + 1))),
            Pad::Back | Pad::Confirm => Some(Act::View(None)),
            Pad::Overlay => Some(Act::Close { front: true }),
            _ => None,
        };
    }
    let list = items(sh);
    let i = sh.sel_index(&list);
    let item = list[i];
    let act = match p {
        Pad::Nav(Nav::Up) => {
            sh.sel = Some(list[i.saturating_sub(1)]);
            None
        }
        Pad::Nav(Nav::Down) => {
            sh.sel = Some(list[(i + 1).min(list.len() - 1)]);
            None
        }
        Pad::Nav(d @ (Nav::Left | Nav::Right)) if item == Item::Volume => {
            let v = (sh.snap.volume.unwrap_or(1.0) + if d == Nav::Left { -0.05 } else { 0.05 }).clamp(0.0, 1.0);
            sh.snap.volume = Some(v);
            Some(Act::Volume(v))
        }
        Pad::Nav(d @ (Nav::Left | Nav::Right)) if item == Item::Shots => {
            let last = sh.snap.shots.len().saturating_sub(1);
            sh.shot_sel = if d == Nav::Left { sh.shot_sel.saturating_sub(1) } else { (sh.shot_sel + 1).min(last) };
            None
        }
        Pad::Confirm => return press(sh, item, now),
        Pad::Back if sh.pending.is_some() => {
            sh.pending = None;
            None
        }
        Pad::Back | Pad::Overlay => Some(Act::Close { front: true }),
        _ => None,
    };
    if sh.pending.is_some_and(|(it, _)| Some(it) != sh.sel.or(Some(item))) {
        sh.pending = None;
    }
    act
}

fn press(sh: &mut Shared, item: Item, now: f64) -> Option<Act> {
    if sh.pending.is_some_and(|(it, _)| it != item) {
        sh.pending = None;
    }
    match item {
        Item::Shot => Some(Act::Screenshot),
        Item::Shots => Some(Act::View(Some(sh.shot_sel))),
        Item::Volume => None,
        Item::Close | Item::Force => match sh.pending {
            Some((it, at)) if it == item => {
                if now - at < ARM_GAP {
                    return None;
                }
                sh.pending = None;
                Some(if item == Item::Close { Act::CloseGame } else { Act::ForceClose })
            }
            _ => {
                sh.pending = Some((item, now));
                None
            }
        },
        Item::Back => Some(Act::Close { front: true }),
    }
}

/// "1h 05m"-style duration.
pub fn span(min: i64) -> String {
    if min < 60 { format!("{min} min") } else { format!("{}h {:02}m", min / 60, min % 60) }
}

/// Registers the (hidden) panel; call on every full pass so it always exists.
pub fn register(ctx: &egui::Context, h: &Handle) {
    let _ = HANDLE.set(h.clone());
    let builder = ViewportBuilder::default()
        .with_title(TITLE)
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_visible(false)
        .with_active(false)
        .with_inner_size([WIDTH, 760.0]);
    let h = h.clone();
    ctx.show_viewport_deferred(id(), builder, move |ui, _| draw(ui, &h));
}

fn draw(ui: &mut Ui, h: &Handle) {
    let ctx = ui.ctx().clone();
    let mut guard = h.lock().unwrap();
    let sh = &mut *guard;
    if !sh.shown {
        return;
    }
    let (pos, done) = sh.slide_pos();
    if pos != sh.last_pos {
        sys::slide(pos);
        sh.last_pos = pos;
    }
    if done {
        sh.slide = None;
        if !sh.open {
            sys::hide();
            crate::shots::watch_mouse(false);
            sh.shown = false;
            sh.tex.clear();
            return;
        }
    } else {
        ctx.request_repaint();
    }
    for (generation, slot, img) in std::mem::take(&mut sh.loaded) {
        if generation == sh.generation {
            let tex = ctx.load_texture(format!("overlay_{slot:?}"), img, egui::TextureOptions::LINEAR);
            sh.tex.insert(slot, tex);
        }
    }
    let now = clock();
    let mut acts: Vec<Act> = Vec::new();
    if sh.open {
        // Clock and session time; and noticing another window coming to front.
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let mut pads = std::mem::take(&mut *PADS.lock().unwrap());
        // Keys: typed into Notes, else they move like a controller.
        let keys = std::mem::take(&mut *KEYS.lock().unwrap());
        // The window never gets focus, but egui only shows a text cursor in a focused one.
        ctx.input_mut(|i| i.focused = true);
        if sh.typing {
            ctx.input_mut(|i| {
                for k in keys {
                    // Clipboard shortcuts are events of their own in egui.
                    let clip = match k.key.filter(|_| k.down && k.mods.command) {
                        Some(egui::Key::C) => Some(egui::Event::Copy),
                        Some(egui::Key::X) => Some(egui::Event::Cut),
                        Some(egui::Key::V) => arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok().map(egui::Event::Paste),
                        _ => None,
                    };
                    if let Some(e) = clip {
                        i.events.push(e);
                    } else if let Some(key) = k.key {
                        i.events.push(egui::Event::Key { key, physical_key: None, pressed: k.down, repeat: k.repeat, modifiers: k.mods });
                    }
                    if let Some(t) = k.text.filter(|_| k.down) {
                        i.events.push(egui::Event::Text(t));
                    }
                }
            });
        } else {
            pads.extend(keys.into_iter().filter(|k| k.down && k.mods.is_none()).filter_map(|k| key_pad(k.key?)));
        }
        acts.extend(pads.into_iter().filter_map(|p| pad(sh, p, now)));
        let fg = sys::foreground();
        if fg.is_some() && fg != sh.front && fg != sys::panel_id() {
            log::info!("overlay: another window came to front");
            acts.push(Act::Close { front: false });
        }
        if sh.pending.is_some_and(|(_, at)| now - at > ARM_FOR) {
            sh.pending = None;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            acts.push(Act::Close { front: true });
        }
    }
    let tint = sh.snap.tint;
    // Sliding: the window stays put, its visible part (`sys::slide`) and the content move together.
    let full = ui.max_rect();
    let shifted = full.translate(vec2(((1.0 - pos) * full.width()).round(), 0.0));
    let paint = |ui: &mut Ui, sh: &mut Shared, acts: &mut Vec<Act>| {
        let fill = crate::tint::mix(crate::theme::BG(), crate::tint::HEADER * 0.5);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(shifted));
        // Windows' own border is off (it showed before the slide); this one moves with the content.
        let stroke = egui::Stroke::new(1.0, Color32::from_white_alpha(40));
        egui::Frame::NONE.fill(fill).stroke(stroke).inner_margin(16.0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            if let Some(i) = sh.view {
                viewer(ui, sh, i, acts);
            } else {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| body(ui, sh, now, acts));
            }
        });
    };
    match tint {
        Some(c) => crate::tint::scoped(c, 1.0, || paint(ui, sh, &mut acts)),
        None => paint(ui, sh, &mut acts),
    }
    if !sh.drawn {
        sh.drawn = true;
        log::info!("overlay: first frame drawn ({:.0}x{:.0} pt)", full.width(), full.height());
    }
    for a in acts {
        if !sh.open {
            break;
        }
        run(&ctx, sh, a);
    }
}

/// An achievement's icon, or an empty square.
fn ach_icon(ui: &mut Ui, url: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ICON, ICON), egui::Sense::hover());
    if url.starts_with("http") {
        crate::page_images::keep(ui.ctx(), "overlay", url);
        egui::Image::new(url).corner_radius(6).paint_at(ui, rect);
    } else {
        ui.painter().rect_filled(rect, 6.0, crate::theme::well());
    }
}

fn ach_row(ui: &mut Ui, r: &AchRow, right: Option<String>, progress: bool) {
    ui.horizontal(|ui| {
        ach_icon(ui, &r.icon);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&r.name).strong());
                if let Some(t) = right {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(crate::theme::note(&t)));
                }
            });
            if !r.description.is_empty() {
                ui.add(egui::Label::new(crate::theme::note(&r.description)).wrap());
            }
            if let (true, Some((v, max))) = (progress, r.progress) {
                ui.add(egui::ProgressBar::new(v / max).desired_height(5.0).desired_width(ui.available_width()));
            }
        });
    });
    ui.add_space(4.0);
}

/// "45 / 100".
fn amount(v: f32, max: f32) -> String {
    if max <= 10.0 && (v.fract() != 0.0 || max.fract() != 0.0) { format!("{v:.1} / {max:.1}") } else { format!("{v:.0} / {max:.0}") }
}

fn body(ui: &mut Ui, sh: &mut Shared, now: f64, acts: &mut Vec<Act>) {
    let unix = gamut_core::now();
    let local = unix + gamut_core::utc_offset();
    let live = ((unix - sh.snap.started) / 60).max(0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), egui::Sense::hover());
        match sh.tex.get(&Slot::Icon) {
            Some(t) => {
                egui::Image::new(t).corner_radius(8).fit_to_exact_size(rect.size()).paint_at(ui, rect);
            }
            None => {
                ui.painter().rect_filled(rect, 8.0, crate::theme::well());
            }
        }
        ui.vertical(|ui| {
            ui.add(egui::Label::new(RichText::new(&sh.snap.name).heading().strong()).wrap());
            let clock = format!("{:02}:{:02}", local.rem_euclid(86_400) / 3600, local.rem_euclid(3600) / 60);
            ui.label(RichText::new(format!("{clock}  ·  playing for {}", span(live))).size(15.0));
        });
    });
    ui.add_space(8.0);
    crate::theme::card(ui, "This session", |ui| {
        ui.label(format!("Today {}  ·  Total {}", span(sh.snap.today_min + live), span(sh.snap.total_min + live)));
        let pads = crate::gamepad::batteries();
        for (i, b) in pads.iter().enumerate() {
            let what = if b.charging { " (charging)" } else { "" };
            let n = if pads.len() > 1 { format!(" {}", i + 1) } else { String::new() };
            ui.label(format!("Controller{n}: {}%{what}", b.percent));
        }
    });
    if let Some(a) = &sh.snap.ach {
        ui.add_space(8.0);
        crate::theme::card(ui, "Achievements", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} of {}", a.got, a.total)).strong());
                ui.add(egui::ProgressBar::new(if a.total > 0 { a.got as f32 / a.total as f32 } else { 0.0 }).desired_height(6.0));
            });
            if !a.close.is_empty() {
                ui.add_space(6.0);
                ui.label(crate::theme::note("Close to getting"));
                for r in &a.close {
                    let (v, max) = r.progress.unwrap_or((0.0, 1.0));
                    ach_row(ui, r, Some(amount(v, max)), true);
                }
            } else if !a.common.is_empty() {
                ui.add_space(6.0);
                ui.label(crate::theme::note("Most players have"));
                for r in &a.common {
                    ach_row(ui, r, r.percent.map(|p| format!("{p:.0}%")), false);
                }
            }
            if !a.recent.is_empty() {
                ui.add_space(6.0);
                ui.label(crate::theme::note("Recently unlocked"));
                for r in &a.recent {
                    ach_row(ui, r, None, false);
                }
            }
        });
    }
    let list = items(sh);
    let sel = list[sh.sel_index(&list)];
    let mut clicked = None;
    let mark = |ui: &Ui, r: &egui::Response, it: Item| {
        if it == sel {
            ui.painter().rect_stroke(r.rect.expand(3.0), 6.0, ui.visuals().selection.stroke, egui::StrokeKind::Outside);
        }
    };
    let full = |ui: &mut Ui, text: String| ui.add_sized([ui.available_width(), 32.0], egui::Button::new(text));
    ui.add_space(8.0);
    crate::theme::card(ui, "Screenshots", |ui| {
        if sh.game.is_some() {
            let session = sh.snap.shots.iter().filter(|s| s.taken >= sh.snap.started).count();
            let extra = if session > 0 { format!("  ({session} this session)") } else { String::new() };
            let r = full(ui, format!("Take a screenshot{extra}"));
            mark(ui, &r, Item::Shot);
            if r.clicked() {
                clicked = Some(Item::Shot);
            }
            ui.add_space(6.0);
        }
        if sh.snap.shots.is_empty() {
            ui.label(crate::theme::note("None yet."));
            return;
        }
        let gap = 6.0;
        let w = ((ui.available_width() - 2.0 * gap) / 3.0).floor();
        let size = vec2(w, (w * 9.0 / 16.0).round());
        for row in 0..sh.snap.shots.len().div_ceil(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for i in row * 3..(row * 3 + 3).min(sh.snap.shots.len()) {
                    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
                    match sh.tex.get(&Slot::Thumb(i)) {
                        Some(t) => {
                            egui::Image::new(t).corner_radius(4).maintain_aspect_ratio(false).paint_at(ui, rect);
                        }
                        None => {
                            ui.painter().rect_filled(rect, 4.0, crate::theme::well());
                        }
                    }
                    if r.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if sel == Item::Shots && i == sh.shot_sel {
                        ui.painter().rect_stroke(rect.expand(2.0), 5.0, ui.visuals().selection.stroke, egui::StrokeKind::Outside);
                    }
                    if r.clicked() {
                        sh.sel = Some(Item::Shots);
                        sh.shot_sel = i;
                        acts.push(Act::View(Some(i)));
                    }
                }
            });
            ui.add_space(gap);
        }
    });
    ui.add_space(8.0);
    crate::theme::card(ui, "Notes", |ui| {
        let r = ui.add(egui::TextEdit::multiline(&mut sh.snap.notes).desired_rows(4).desired_width(f32::INFINITY).hint_text("Passwords, routes, where you stopped…"));
        // The keyboard hook sends keys here while it has focus; the game keeps the window focus.
        sh.typing = ui.memory(|m| m.has_focus(r.id));
    });
    ui.add_space(8.0);
    crate::theme::card(ui, "Actions", |ui| {
        if let Some(vol) = sh.snap.volume {
            let mut v = vol * 100.0;
            let r = ui.horizontal(|ui| {
                ui.label("Volume");
                ui.spacing_mut().slider_width = ui.available_width() - 60.0;
                ui.add(egui::Slider::new(&mut v, 0.0..=100.0).suffix("%").fixed_decimals(0))
            });
            if r.inner.changed() {
                sh.snap.volume = Some(v / 100.0);
                acts.push(Act::Volume(v / 100.0));
            }
            mark(ui, &r.response, Item::Volume);
            ui.add_space(6.0);
        }
        let waiting = |it: Item| sh.pending.is_some_and(|(p, _)| p == it);
        for (it, text, again) in [(Item::Close, "Close game", "Close game: press again to close it"), (Item::Force, "Force close", "Force close: press again to end it")] {
            let r = full(ui, if waiting(it) { again.into() } else { text.into() });
            mark(ui, &r, it);
            if r.clicked() {
                clicked = Some(it);
            }
            ui.add_space(4.0);
        }
        let r = full(ui, "Back to game".into());
        mark(ui, &r, Item::Back);
        if r.clicked() {
            clicked = Some(Item::Back);
        }
    });
    if let Some(it) = clicked {
        sh.sel = Some(it);
        acts.extend(press(sh, it, now));
    }
    ui.add_space(6.0);
    ui.label(crate::theme::note("Alt+G, Esc or PS/View + L1 to close"));
}

/// One screenshot over the whole (widened) window.
fn viewer(ui: &mut Ui, sh: &mut Shared, i: usize, acts: &mut Vec<Act>) {
    let n = sh.snap.shots.len();
    let Some(shot) = sh.snap.shots.get(i) else {
        acts.push(Act::View(None));
        return;
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(&sh.snap.name).strong());
        ui.label(crate::theme::note(&format!("{} / {n}  ·  {}  ·  Left/Right, B or Esc", i + 1, crate::achievements::unlock_date(shot.taken))));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Close").clicked() {
                acts.push(Act::View(None));
            }
            if ui.add_enabled(i + 1 < n, egui::Button::new("›")).clicked() {
                acts.push(Act::View(Some(i + 1)));
            }
            if ui.add_enabled(i > 0, egui::Button::new("‹")).clicked() {
                acts.push(Act::View(Some(i - 1)));
            }
        });
    });
    ui.add_space(8.0);
    let area = ui.available_rect_before_wrap();
    let r = ui.allocate_rect(area, egui::Sense::click());
    let tex = sh.tex.get(&Slot::View(i)).or_else(|| sh.tex.get(&Slot::Thumb(i)));
    match tex {
        Some(t) => {
            let s = t.size_vec2();
            let scale = (area.width() / s.x).min(area.height() / s.y);
            let rect = egui::Rect::from_center_size(area.center(), s * scale);
            egui::Image::new(t).corner_radius(6).paint_at(ui, rect);
        }
        None => {
            ui.put(area, egui::Spinner::new());
        }
    }
    if r.clicked() {
        acts.push(Act::View(None));
    }
}

/// Shows the panel on the game's monitor and gives it focus; `game` is the game's window.
pub fn show(game: Option<isize>) {
    sys::place(game, WIDTH);
    crate::shots::watch_mouse(true);
    if let Some(c) = CTX.get() {
        c.request_repaint_of(id());
    }
}

/// The foreground app runs in exclusive fullscreen, where a window can't show over it.
pub fn exclusive_fullscreen() -> bool {
    sys::exclusive_fullscreen()
}

/// The window in front.
pub fn foreground() -> Option<isize> {
    sys::foreground()
}

/// The panel's window when the screen point is on it (for the mouse hook).
pub fn panel_at(x: i32, y: i32) -> Option<isize> {
    sys::panel_at(x, y)
}

pub fn panel_hwnd() -> Option<isize> {
    sys::panel_hwnd()
}

#[cfg(windows)]
mod sys {
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// Where the panel goes, and the viewer's rect.
    #[derive(Clone, Copy)]
    struct Spot {
        panel: RECT,
        big: RECT,
        wide: bool,
    }
    static SPOT: Mutex<Option<Spot>> = Mutex::new(None);
    static PANEL: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

    pub fn panel_hwnd() -> Option<isize> {
        Some(PANEL.load(std::sync::atomic::Ordering::Relaxed)).filter(|p| *p != 0)
    }

    /// The panel's window when (x, y) is on it, for the mouse hook.
    pub fn panel_at(x: i32, y: i32) -> Option<isize> {
        let s = (*SPOT.try_lock().ok()?)?;
        let r = if s.wide { s.big } else { s.panel };
        let p = PANEL.load(std::sync::atomic::Ordering::Relaxed);
        (p != 0 && x >= r.left && x < r.right && y >= r.top && y < r.bottom).then_some(p)
    }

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

    pub fn panel_id() -> Option<isize> {
        panel().map(|h| h as isize)
    }

    pub fn foreground() -> Option<isize> {
        // SAFETY: plain query.
        let h = unsafe { GetForegroundWindow() };
        (!h.is_null()).then_some(h as isize)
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

    fn set_style(p: HWND, no_activate: bool) {
        // SAFETY: plain style change on our own window.
        unsafe {
            let ex = GetWindowLongPtrW(p, GWL_EXSTYLE);
            let flag = WS_EX_NOACTIVATE as isize;
            SetWindowLongPtrW(p, GWL_EXSTYLE, if no_activate { ex | flag } else { ex & !flag });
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
            let panel = RECT { left: r.right - w - m, top: r.top + m, right: r.right - m, bottom: r.top + m + h };
            let big = RECT { left: r.left + m, top: r.top + m, right: r.right - m, bottom: r.bottom - m };
            *SPOT.lock().unwrap() = Some(Spot { panel, big, wide: false });
            set_style(p, false);
            PANEL.store(p as isize, std::sync::atomic::Ordering::Relaxed);
            // Our own slide instead of Windows' fade. Windows 11's border and corners ignore the slide's
            // clip region (the border showed up first), so they're off and egui draws the border.
            let off: i32 = 1;
            DwmSetWindowAttribute(p, DWMWA_TRANSITIONS_FORCEDISABLED as u32, &off as *const i32 as _, 4);
            let square = DWMWCP_DONOTROUND;
            DwmSetWindowAttribute(p, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &square as *const _ as _, 4);
            let none = DWMWA_COLOR_NONE;
            DwmSetWindowAttribute(p, DWMWA_BORDER_COLOR as u32, &none as *const u32 as _, 4);
            // Kept out of screenshots and recordings.
            SetWindowDisplayAffinity(p, WDA_EXCLUDEFROMCAPTURE);
            slide(0.0);
            SetWindowPos(p, HWND_TOPMOST, panel.left, panel.top, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            // Focus moves to the panel: games reading Raw Input or the controller stop while they're in the back.
            front(p);
            log::info!("overlay shown at {},{} {w}x{h} (scale {dpi}); took focus: {}", panel.left, panel.top, GetForegroundWindow() == p);
        }
    }

    /// How much of the panel shows, from its right edge: 0 = none, 1 = all. The window itself never moves
    /// (no stretched GL frames, never onto the next monitor).
    pub fn slide(pos: f32) {
        let (Some(p), Some(s)) = (panel(), *SPOT.lock().unwrap()) else { return };
        if s.wide {
            return;
        }
        let r = s.panel;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let vis = (w as f32 * pos).round() as i32;
        // SAFETY: our own window; the region belongs to the window afterwards.
        unsafe { SetWindowRgn(p, if vis < w { CreateRectRgn(w - vis, 0, w, h) } else { std::ptr::null_mut() }, 1) };
    }

    /// The viewer's size (most of the monitor) or the panel's.
    pub fn expand(on: bool) {
        let (Some(p), Some(s)) = (panel(), SPOT.lock().unwrap().as_mut().map(|s| { s.wide = on; *s })) else { return };
        let r = if on { s.big } else { s.panel };
        // SAFETY: our own window.
        unsafe {
            SetWindowRgn(p, std::ptr::null_mut(), 1);
            SetWindowPos(p, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
        }
    }

    /// Focus back to the game, if the panel took it.
    pub fn give_back(game: Option<isize>) {
        let (Some(p), Some(g)) = (panel(), game) else { return };
        // SAFETY: plain window queries; `front` only needs a window handle.
        unsafe {
            if GetForegroundWindow() == p && IsWindow(g as HWND) != 0 {
                front(g as HWND);
            }
        }
    }

    pub fn hide() {
        if let Some(p) = panel() {
            // SAFETY: valid handle.
            unsafe {
                ShowWindow(p, SW_HIDE);
                SetWindowRgn(p, std::ptr::null_mut(), 0);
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
    pub fn slide(_: f32) {}
    pub fn expand(_: bool) {}
    pub fn panel_at(_: i32, _: i32) -> Option<isize> {
        None
    }
    pub fn panel_hwnd() -> Option<isize> {
        None
    }
    pub fn give_back(_: Option<isize>) {}
    pub fn hide() {}
    pub fn panel_id() -> Option<isize> {
        None
    }
    pub fn foreground() -> Option<isize> {
        None
    }
    pub fn exclusive_fullscreen() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(game: bool, shots: usize, volume: Option<f32>) -> Shared {
        let shot = |i: i64| Shot { game_id: 1, path: format!("{i}.webp").into(), thumb: None, taken: i, steam: false };
        let snap = Snap { volume, shots: (0..shots as i64).map(shot).collect(), ..Default::default() };
        Shared { open: true, game: game.then_some(1), snap, ..Default::default() }
    }

    #[test]
    fn controller_moves_and_presses() {
        let mut s = shared(true, 3, Some(0.5));
        assert_eq!(items(&s), [Item::Shot, Item::Shots, Item::Volume, Item::Close, Item::Force, Item::Back]);
        assert_eq!(pad(&mut s, Pad::Confirm, 0.0), Some(Act::Screenshot));
        pad(&mut s, Pad::Nav(Nav::Down), 0.0);
        pad(&mut s, Pad::Nav(Nav::Right), 0.0);
        assert_eq!(pad(&mut s, Pad::Confirm, 0.0), Some(Act::View(Some(1))));
        s.view = Some(1);
        assert_eq!(pad(&mut s, Pad::Nav(Nav::Right), 0.0), Some(Act::View(Some(2))));
        assert_eq!(pad(&mut s, Pad::Back, 0.0), Some(Act::View(None)), "Back leaves the viewer first");
        s.view = None;
        pad(&mut s, Pad::Nav(Nav::Down), 0.0);
        assert_eq!(pad(&mut s, Pad::Nav(Nav::Right), 0.0), Some(Act::Volume(0.55)));
        assert_eq!(pad(&mut s, Pad::Back, 0.0), Some(Act::Close { front: true }));
        for _ in 0..10 {
            pad(&mut s, Pad::Nav(Nav::Down), 0.0);
        }
        assert_eq!(s.sel, Some(Item::Back));
    }

    #[test]
    fn closing_the_game_needs_a_second_press() {
        let mut s = shared(false, 0, None);
        assert_eq!(items(&s), [Item::Close, Item::Force, Item::Back]);
        assert_eq!(pad(&mut s, Pad::Confirm, 10.0), None);
        assert_eq!(pad(&mut s, Pad::Confirm, 10.1), None, "too soon: a double click");
        assert_eq!(pad(&mut s, Pad::Confirm, 11.0), Some(Act::CloseGame));
        s.sel = Some(Item::Force);
        assert_eq!(pad(&mut s, Pad::Confirm, 20.0), None);
        assert_eq!(pad(&mut s, Pad::Back, 20.5), None, "Back cancels first");
        assert_eq!(pad(&mut s, Pad::Confirm, 21.0), None);
        pad(&mut s, Pad::Nav(Nav::Up), 21.5);
        assert_eq!(s.pending, None, "moving away cancels");
        pad(&mut s, Pad::Nav(Nav::Down), 22.0);
        assert_eq!(pad(&mut s, Pad::Confirm, 22.0), None);
        assert_eq!(pad(&mut s, Pad::Confirm, 23.0), Some(Act::ForceClose));
    }

    #[test]
    fn keys_map_to_egui_and_the_controller() {
        assert_eq!(key_of(0x41), Some(egui::Key::A));
        assert_eq!(key_of(0x65), Some(egui::Key::Num5), "numpad");
        assert_eq!(key_of(0x08), Some(egui::Key::Backspace));
        assert_eq!(key_of(0x10), None, "Shift itself");
        assert_eq!(key_pad(egui::Key::ArrowDown), Some(Pad::Nav(Nav::Down)));
        assert_eq!(key_pad(egui::Key::Enter), Some(Pad::Confirm));
        assert_eq!(key_pad(egui::Key::A), None);
    }

    #[test]
    fn spans_and_amounts() {
        assert_eq!(span(5), "5 min");
        assert_eq!(span(125), "2h 05m");
        assert_eq!(amount(45.0, 100.0), "45 / 100");
        assert_eq!(amount(2.5, 10.0), "2.5 / 10.0");
    }
}
