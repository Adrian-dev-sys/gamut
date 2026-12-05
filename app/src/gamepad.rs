//! Controller input turned into UI actions on a background thread.
//! PlayStation pads are read over HID (like games do; Windows.Gaming.Input doesn't see DSX's virtual
//! DualSense); everything else (Xbox/XInput, …) through gilrs.
use crate::glyphs::Look;
use crate::ui::Nav;
use crossbeam_channel::{unbounded, Receiver, Sender};
use gilrs::{Axis, Button, EventType, Gilrs};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CString;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pad {
    Nav(Nav),
    /// South (A / Cross).
    Confirm,
    /// East (B / Circle).
    Back,
    /// West (X / Square).
    Favorite,
    /// LB / RB: previous/next tab.
    PrevTab,
    NextTab,
    /// View/Select (Xbox) or PS: toggle big screen.
    BigScreen,
    /// Start / Options (and Create on PlayStation): the game's menu.
    Menu,
    /// North (Y / Triangle).
    Search,
    /// Right stick pressed (R3): big screen's filters and sort.
    Filters,
    /// Right stick held up (-1) / down (1), repeated while held.
    Scroll(i8),
    /// PS/Guide or Create/View held + R1/RB (Steam's chord): screenshot, even while a game has focus.
    Screenshot,
    /// PS/Guide or Create/View held + L1/LB: the in-game overlay.
    Overlay,
}

/// A controller's charge: percent (0–100) and whether it's charging.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

static BATTERIES: std::sync::Mutex<Vec<Battery>> = std::sync::Mutex::new(Vec::new());

/// Charge of each connected controller that reports one.
pub fn batteries() -> Vec<Battery> {
    BATTERIES.lock().unwrap().clone()
}

/// Held-direction repeat: first repeat after `DELAY`, then every `RATE`.
const DELAY: Duration = Duration::from_millis(380);
const RATE: Duration = Duration::from_millis(95);
/// Right-stick scroll steps while held.
const SCROLL_RATE: Duration = Duration::from_millis(45);
/// After input from one device, others are ignored this long (a remapper's mirrored copy).
const LEAD: Duration = Duration::from_millis(400);
/// The same press from two devices this close together: one is the other's copy.
const TWIN: Duration = Duration::from_millis(100);
const STICK: f32 = 0.55;
const SONY: u16 = 0x054c;
const NINTENDO: u16 = 0x057e;
const MICROSOFT: u16 = 0x045e;
/// DualSense, DualSense Edge.
const DUALSENSE: [u16; 2] = [0x0ce6, 0x0df2];
/// DualShock 4 (v1, v2), its USB wireless adapter.
const DUALSHOCK4: [u16; 3] = [0x05c4, 0x09cc, 0x0ba0];

/// The `Look` of the controller in use.
static LOOK: AtomicU8 = AtomicU8::new(0);

pub fn look() -> Look {
    [Look::Xbox, Look::PlayStation, Look::Nintendo][LOOK.load(Ordering::Relaxed) as usize % 3]
}

pub fn start(ctx: egui::Context) -> Receiver<Pad> {
    let (tx, rx) = unbounded();
    std::thread::Builder::new()
        .name("gamepad".into())
        .spawn(move || run(tx, ctx))
        .ok();
    rx
}

/// Pressed buttons that map to actions, plus the direction a pad is pushing.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct PadState {
    buttons: [bool; 12],
    dir: Option<Nav>,
    /// Right stick vertical: -1 up, 1 down.
    scroll: i8,
}

/// Order of `PadState::buttons`.
const ACTIONS: [Pad; 12] = [
    Pad::Confirm,
    Pad::Back,
    Pad::Favorite,
    Pad::PrevTab,
    Pad::NextTab,
    Pad::Nav(Nav::PageUp),
    Pad::Nav(Nav::PageDown),
    Pad::Menu,
    Pad::BigScreen,
    Pad::Menu,
    Pad::Search,
    Pad::Filters,
];

/// One device's last state and when its held direction repeats next.
#[derive(Default)]
struct Src {
    state: PadState,
    due: Option<Instant>,
    scroll_due: Option<Instant>,
}

impl Src {
    /// Applies a new state; presses and new directions become actions.
    fn update(&mut self, new: PadState, now: Instant, out: &mut Vec<Pad>) {
        for (i, a) in ACTIONS.iter().enumerate() {
            if new.buttons[i] && !self.state.buttons[i] {
                out.push(*a);
            }
        }
        // R1 (4) pressed while PS (8) or Create (7) is held.
        if new.buttons[4] && !self.state.buttons[4] && (new.buttons[8] || new.buttons[7]) {
            out.push(Pad::Screenshot);
        }
        // L1 (3) the same way.
        if new.buttons[3] && !self.state.buttons[3] && (new.buttons[8] || new.buttons[7]) {
            out.push(Pad::Overlay);
        }
        if new.dir != self.state.dir {
            self.due = new.dir.map(|d| {
                out.push(Pad::Nav(d));
                now + DELAY
            });
        }
        if new.scroll != self.state.scroll {
            self.scroll_due = (new.scroll != 0).then(|| {
                out.push(Pad::Scroll(new.scroll));
                now + SCROLL_RATE
            });
        }
        self.state = new;
    }

    /// Repeats a held direction when due.
    fn tick(&mut self, now: Instant, out: &mut Vec<Pad>) {
        if let (Some(d), Some(due)) = (self.state.dir, self.due) {
            if now >= due {
                out.push(Pad::Nav(d));
                self.due = Some(now + RATE);
            }
        }
        if let Some(due) = self.scroll_due.filter(|d| now >= *d && self.state.scroll != 0) {
            out.push(Pad::Scroll(self.state.scroll));
            self.scroll_due = Some(due.max(now - SCROLL_RATE) + SCROLL_RATE);
        }
    }
}

/// A remapper (DSX, DS4Windows, Steam) can show one controller twice (real + virtual). The device
/// that acts first leads; others are ignored until it has been quiet for `LEAD`.
#[derive(Default)]
struct Lead(Option<(u64, Instant)>);

impl Lead {
    fn accept(&mut self, src: u64, now: Instant) -> bool {
        if let Some((l, t)) = self.0 {
            if l != src && now - t < LEAD {
                return false;
            }
        }
        self.0 = Some((src, now));
        true
    }

    /// Keeps the lead while its device is still holding something.
    fn hold(&mut self, src: u64, now: Instant) {
        if self.0.is_some_and(|(l, _)| l == src) {
            self.0 = Some((src, now));
        }
    }
}

/// Most other controllers have Xbox's buttons.
fn look_of(vendor: Option<u16>, name: &str) -> Look {
    let name = name.to_lowercase();
    let named = |words: &[&str]| words.iter().any(|w| name.contains(w));
    match vendor {
        Some(SONY) => Look::PlayStation,
        Some(NINTENDO) => Look::Nintendo,
        Some(MICROSOFT) => Look::Xbox,
        _ if named(&["playstation", "dualsense", "dualshock", "ps3", "ps4", "ps5"]) => Look::PlayStation,
        _ if named(&["nintendo", "switch", "joy-con"]) => Look::Nintendo,
        _ => Look::Xbox,
    }
}

/// Finds out which buttons to show: those of the controller used last, or else of the first one connected.
#[derive(Default)]
struct Looks {
    used: Option<u64>,
    last: Option<(u64, Pad, Instant)>,
    /// Remappers' Xbox copies of a PlayStation pad: they show its buttons.
    copies: HashSet<u64>,
    known: HashMap<u64, Look>,
}

impl Looks {
    /// The connected devices, HID ones first.
    fn connected(&mut self, list: &[(u64, Look)]) {
        self.known = list.iter().copied().collect();
        let sony = list.iter().any(|(_, l)| *l == Look::PlayStation);
        self.copies.retain(|id| sony && self.known.contains_key(id));
        self.used = self.used.filter(|id| self.known.contains_key(id)).or(list.first().map(|l| l.0));
    }

    /// Every press, also the ones `Lead` ignores.
    fn press(&mut self, src: u64, p: Pad, now: Instant, accepted: bool) {
        if let Some((other, _, _)) = self.last.filter(|(id, q, t)| *id != src && *q == p && now - *t < TWIN) {
            let sony = |id: u64| self.known.get(&id) == Some(&Look::PlayStation);
            match (sony(src), sony(other)) {
                (true, false) => _ = self.copies.insert(other),
                (false, true) => _ = self.copies.insert(src),
                _ => {}
            }
        }
        self.last = Some((src, p, now));
        if accepted {
            self.used = Some(src);
        }
    }

    /// None while no controller is connected: what was shown stays.
    fn look(&self) -> Option<Look> {
        let id = self.used?;
        if self.copies.contains(&id) { Some(Look::PlayStation) } else { self.known.get(&id).copied() }
    }
}

struct HidPad {
    dev: hidapi::HidDevice,
    path: CString,
    dualsense: bool,
    /// Connected over Bluetooth (with DSX, the real pad; its virtual copy is USB).
    bt: bool,
    src: Src,
    id: u64,
    battery: Option<Battery>,
}

fn run(tx: Sender<Pad>, ctx: egui::Context) {
    let mut gil = Gilrs::new().map_err(|e| log::warn!("gilrs unavailable: {e}")).ok();
    let mut hid = hidapi::HidApi::new().map_err(|e| log::warn!("HID unavailable: {e}")).ok();
    let mut pads: Vec<HidPad> = Vec::new();
    let mut next_id = 1u64 << 32;
    let mut gil_src: HashMap<usize, Src> = Default::default();
    let mut gil_looks: BTreeMap<usize, Look> = Default::default();
    let mut looks = Looks::default();
    let mut scanned = Instant::now() - Duration::from_secs(60);
    let mut lead = Lead::default();
    let mut out: Vec<(u64, Pad)> = Vec::new();
    loop {
        let now = Instant::now();
        // gilrs: button presses as events (no missed quick taps), direction from state.
        if let Some(g) = gil.as_mut() {
            while let Some(ev) = g.next_event() {
                if matches!(ev.event, EventType::Connected | EventType::Disconnected) {
                    gil_looks.remove(&ev.id.into());
                }
                if let EventType::ButtonPressed(b, _) = ev.event {
                    if let Some(p) = gilrs_action(b) {
                        out.push((usize::from(ev.id) as u64, p));
                    }
                    // Windows doesn't report an Xbox pad's Guide button; View + RB works there.
                    let pad = g.gamepad(ev.id);
                    if b == Button::RightTrigger && (pad.is_pressed(Button::Mode) || pad.is_pressed(Button::Select)) {
                        out.push((usize::from(ev.id) as u64, Pad::Screenshot));
                    }
                    if b == Button::LeftTrigger && (pad.is_pressed(Button::Mode) || pad.is_pressed(Button::Select)) {
                        out.push((usize::from(ev.id) as u64, Pad::Overlay));
                    }
                }
            }
            gil_looks.retain(|i, _| g.gamepads().any(|(id, _)| usize::from(id) == *i));
            for (id, p) in g.gamepads() {
                gil_looks.entry(id.into()).or_insert_with(|| {
                    let look = look_of(p.vendor_id(), p.os_name());
                    log::info!("controller: {} ({:04x}), {look:?} buttons", p.os_name(), p.vendor_id().unwrap_or(0));
                    look
                });
                let s = gil_src.entry(id.into()).or_default();
                let mut v = Vec::new();
                let ry = p.value(Axis::RightStickY);
                let scroll = if ry > STICK { -1 } else if ry < -STICK { 1 } else { 0 };
                s.update(PadState { buttons: s.state.buttons, dir: gilrs_dir(&p), scroll }, now, &mut v);
                s.tick(now, &mut v);
                out.extend(v.into_iter().map(|a| (usize::from(id) as u64, a)));
                if s.state.dir.is_some() {
                    lead.hold(usize::from(id) as u64, now);
                }
            }
        }

        // HID PlayStation pads: rescan every 2 s for (re)connects; every report counts (quick taps).
        if let Some(api) = hid.as_mut() {
            if scanned.elapsed() > Duration::from_secs(2) {
                scanned = Instant::now();
                open_new(api, &mut pads, &mut next_id);
            }
            // DSX & co. mirror a Bluetooth pad as a virtual USB one: use only the virtual one (it has the
            // remapper's mappings), and read the real one just to keep its buffer drained.
            let mirrored = pads.iter().any(|p| p.bt) && pads.iter().any(|p| !p.bt);
            pads.retain_mut(|p| {
                let muted = mirrored && p.bt;
                let mut buf = [0u8; 128];
                let mut v = Vec::new();
                loop {
                    match p.dev.read_timeout(&mut buf, 0) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Some(s) = parse(&buf[..n], p.dualsense) {
                                p.src.update(s, now, &mut v);
                            }
                            if let Some(b) = battery(&buf[..n], p.dualsense) {
                                p.battery = Some(b);
                            }
                        }
                        Err(e) => {
                            log::info!("controller disconnected ({e})");
                            return false;
                        }
                    }
                }
                p.src.tick(now, &mut v);
                if muted {
                    return true;
                }
                out.extend(v.into_iter().map(|a| (p.id, a)));
                if p.src.state != PadState::default() {
                    lead.hold(p.id, now);
                }
                true
            });
        }

        let mut list: Vec<(u64, Look)> = pads.iter().map(|p| (p.id, Look::PlayStation)).collect();
        list.extend(gil_looks.iter().map(|(id, l)| (*id as u64, *l)));
        looks.connected(&list);
        for (src, p) in out.drain(..) {
            let accepted = lead.accept(src, now);
            looks.press(src, p, now, accepted);
            if accepted {
                if p == Pad::Screenshot {
                    crate::shots::trigger();
                    continue;
                }
                if p == Pad::Overlay {
                    crate::overlay::trigger();
                    continue;
                }
                if crate::overlay::send_pad(p) {
                    continue;
                }
                let _ = tx.send(p);
                ctx.request_repaint();
            }
        }
        // With a remapper's mirror, the real (Bluetooth) pad has the true charge.
        let mirrored = pads.iter().any(|p| p.bt) && pads.iter().any(|p| !p.bt);
        let mut charge: Vec<Battery> = pads.iter().filter(|p| !mirrored || p.bt).filter_map(|p| p.battery).collect();
        if let Some(g) = gil.as_ref() {
            charge.extend(g.gamepads().filter_map(|(_, p)| match p.power_info() {
                gilrs::PowerInfo::Discharging(n) => Some(Battery { percent: n, charging: false }),
                gilrs::PowerInfo::Charging(n) => Some(Battery { percent: n, charging: true }),
                gilrs::PowerInfo::Charged => Some(Battery { percent: 100, charging: false }),
                _ => None,
            }));
        }
        *BATTERIES.lock().unwrap() = charge;
        if let Some(l) = looks.look().filter(|l| *l != look()) {
            LOOK.store(l as u8, Ordering::Relaxed);
            ctx.request_repaint();
        }
        let idle = pads.is_empty() && gil.as_ref().is_none_or(|g| g.gamepads().next().is_none());
        std::thread::sleep(Duration::from_millis(if idle { 250 } else { 8 }));
    }
}

fn gilrs_action(b: Button) -> Option<Pad> {
    Some(match b {
        Button::South => Pad::Confirm,
        Button::East => Pad::Back,
        Button::West => Pad::Favorite,
        Button::North => Pad::Search,
        Button::LeftTrigger => Pad::PrevTab,
        Button::RightTrigger => Pad::NextTab,
        Button::LeftTrigger2 => Pad::Nav(Nav::PageUp),
        Button::RightTrigger2 => Pad::Nav(Nav::PageDown),
        Button::Select | Button::Mode => Pad::BigScreen,
        Button::Start => Pad::Menu,
        Button::RightThumb => Pad::Filters,
        _ => return None,
    })
}

/// D-pad first, then the left stick.
fn gilrs_dir(p: &gilrs::Gamepad) -> Option<Nav> {
    let dpad = [
        (Button::DPadUp, Nav::Up),
        (Button::DPadDown, Nav::Down),
        (Button::DPadLeft, Nav::Left),
        (Button::DPadRight, Nav::Right),
    ];
    dpad.into_iter()
        .find(|(b, _)| p.is_pressed(*b))
        .map(|(_, n)| n)
        .or_else(|| stick_dir(p.value(Axis::LeftStickX), p.value(Axis::LeftStickY)))
}

/// `y` up is positive.
fn stick_dir(x: f32, y: f32) -> Option<Nav> {
    if x.abs() < STICK && y.abs() < STICK {
        None
    } else if x.abs() > y.abs() {
        Some(if x > 0.0 { Nav::Right } else { Nav::Left })
    } else {
        Some(if y > 0.0 { Nav::Up } else { Nav::Down })
    }
}

/// Opens Sony pads not open yet (the gamepad interface only; others are audio/touch).
fn open_new(api: &mut hidapi::HidApi, pads: &mut Vec<HidPad>, next_id: &mut u64) {
    if api.refresh_devices().is_err() {
        return;
    }
    for d in api.device_list() {
        let pid = d.product_id();
        let known = DUALSENSE.contains(&pid) || DUALSHOCK4.contains(&pid);
        if d.vendor_id() != SONY || !known || d.usage_page() != 1 || d.usage() != 5 {
            continue;
        }
        if pads.iter().any(|p| p.path.as_c_str() == d.path()) {
            continue;
        }
        if let Ok(dev) = d.open_device(api) {
            let bt = matches!(d.bus_type(), hidapi::BusType::Bluetooth);
            log::info!("controller connected: {} ({pid:04x}, {:?})", d.product_string().unwrap_or("PlayStation pad"), d.bus_type());
            *next_id += 1;
            pads.push(HidPad { dev, path: d.path().to_owned(), dualsense: DUALSENSE.contains(&pid), bt, src: Src::default(), id: *next_id, battery: None });
        }
    }
}

/// The charge in a full input report (SDL's layout): DualSense byte 52 of the state (high nibble 0 on battery,
/// 1 charging, 2 full; level 0–10), DualShock 4 byte 29 (0x10 = cable; level 0–10, 11 = full).
fn battery(r: &[u8], dualsense: bool) -> Option<Battery> {
    let (base, at) = match (r.first()?, dualsense) {
        (0x01, true) if r.len() >= 64 => (1, 52),
        (0x31, true) => (2, 52),
        (0x01, false) => (1, 29),
        (0x11, false) => (3, 29),
        _ => return None,
    };
    let v = *r.get(base + at)?;
    let level = (v & 0x0f).min(11);
    let pct = |l: u8| (l as u32 * 10 + 5).min(100) as u8;
    Some(if dualsense {
        match v >> 4 {
            0 => Battery { percent: pct(level), charging: false },
            1 => Battery { percent: pct(level), charging: true },
            2 => Battery { percent: 100, charging: false },
            _ => return None,
        }
    } else if v & 0x10 != 0 {
        if level == 11 { Battery { percent: 100, charging: false } } else { Battery { percent: pct(level), charging: true } }
    } else {
        Battery { percent: pct(level), charging: false }
    })
}

/// Decodes an input report. DualSense USB 0x01 (64 bytes) and BT 0x31 share one layout; DualShock 4
/// USB 0x01 / BT 0x11 and the DualSense's short BT 0x01 report share the other.
fn parse(r: &[u8], dualsense: bool) -> Option<PadState> {
    // (offset of the left stick X, DualSense layout?)
    let (base, ds) = match (r.first()?, dualsense) {
        (0x01, true) if r.len() >= 64 => (1, true),
        (0x31, true) => (2, true),
        (0x01, _) => (1, false),
        (0x11, false) => (3, false),
        _ => return None,
    };
    if r.len() < base + if ds { 10 } else { 7 } {
        return None;
    }
    let b = |i: usize| r[base + i];
    // Face buttons + hat, shoulders/menu, PS button.
    let (face, shoulder, ps) = if ds { (b(7), b(8), b(9)) } else { (b(4), b(5), b(6)) };
    let dpad = match face & 0x0f {
        0 | 1 | 7 => Some(Nav::Up),
        3..=5 => Some(Nav::Down),
        2 => Some(Nav::Right),
        6 => Some(Nav::Left),
        _ => None,
    };
    let axis = |v: u8| (v as f32 - 128.0) / 128.0;
    let dir = dpad.or_else(|| stick_dir(axis(b(0)), -axis(b(1))));
    let ry = axis(b(3));
    let scroll = if ry < -STICK { -1 } else if ry > STICK { 1 } else { 0 };
    let buttons = [
        face & 0x20 != 0,     // Cross
        face & 0x40 != 0,     // Circle
        face & 0x10 != 0,     // Square
        shoulder & 0x01 != 0, // L1
        shoulder & 0x02 != 0, // R1
        shoulder & 0x04 != 0, // L2
        shoulder & 0x08 != 0, // R2
        shoulder & 0x10 != 0, // Create / Share
        ps & 0x01 != 0,       // PS
        shoulder & 0x20 != 0, // Options
        face & 0x80 != 0,     // Triangle
        shoulder & 0x80 != 0, // R3
    ];
    Some(PadState { buttons, dir, scroll })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dualsense_usb_report() {
        let mut r = [0u8; 64];
        r[0] = 0x01;
        (r[1], r[2]) = (128, 0); // left stick fully up
        r[8] = 0x08 | 0x20; // hat released, Cross
        r[9] = 0x02; // R1
        let s = parse(&r, true).unwrap();
        assert_eq!(s.dir, Some(Nav::Up));
        assert!(s.buttons[0] && s.buttons[4] && !s.buttons[1]);
    }

    #[test]
    fn battery_levels() {
        let mut r = [0u8; 64];
        r[0] = 0x01;
        r[53] = 0x17; // charging, level 7
        assert_eq!(battery(&r, true), Some(Battery { percent: 75, charging: true }));
        r[53] = 0x2a;
        assert_eq!(battery(&r, true), Some(Battery { percent: 100, charging: false }));
        r[53] = 0x00;
        r[30] = 0x03; // DualShock 4 on battery, level 3
        assert_eq!(battery(&r, false), Some(Battery { percent: 35, charging: false }));
        r[30] = 0x1b;
        assert_eq!(battery(&r, false), Some(Battery { percent: 100, charging: false }));
        assert_eq!(battery(&r[..20], false), None);
    }

    #[test]
    fn overlay_chord() {
        let mut s = Src::default();
        let (now, mut out) = (Instant::now(), Vec::new());
        let mut held = PadState::default();
        held.buttons[8] = true; // PS
        s.update(held, now, &mut out);
        held.buttons[3] = true; // + L1
        s.update(held, now, &mut out);
        assert_eq!(out.last(), Some(&Pad::Overlay));
    }

    #[test]
    fn makers_and_names_give_the_buttons() {
        for (vendor, name, look) in [
            (Some(SONY), "Wireless Controller", Look::PlayStation),
            (Some(NINTENDO), "Pro Controller", Look::Nintendo),
            (Some(MICROSOFT), "Controller for a PS5", Look::Xbox),
            (Some(0x1234), "DualShock-like", Look::PlayStation),
            (None, "Wired Pad for Nintendo Switch", Look::Nintendo),
            (None, "unknown", Look::Xbox),
        ] {
            assert_eq!(look_of(vendor, name), look, "{name}");
        }
        for l in [Look::Xbox, Look::PlayStation, Look::Nintendo] {
            assert_eq!([Look::Xbox, Look::PlayStation, Look::Nintendo][l as usize], l, "as look() reads it");
        }
    }

    #[test]
    fn buttons_follow_the_controller_in_use() {
        const HID: u64 = 1 << 32;
        let (t, ms) = (Instant::now(), Duration::from_millis);
        let (sony, xbox, switch) = ((HID, Look::PlayStation), (0, Look::Xbox), (1, Look::Nintendo));
        let mut l = Looks::default();
        l.connected(&[]);
        assert_eq!(l.look(), None);
        l.connected(&[xbox]);
        assert_eq!(l.look(), Some(Look::Xbox), "connected, not used yet");
        l.connected(&[sony, xbox, switch]);
        assert_eq!(l.look(), Some(Look::Xbox), "another one connecting changes nothing");
        l.press(1, Pad::Confirm, t, true);
        assert_eq!(l.look(), Some(Look::Nintendo));
        l.press(HID, Pad::Confirm, t + ms(50), false);
        assert_eq!(l.look(), Some(Look::PlayStation), "a copy of the same press");
        l.press(0, Pad::Back, t + ms(1000), true);
        l.press(HID, Pad::Confirm, t + ms(1050), false);
        assert_eq!(l.look(), Some(Look::Xbox), "another button isn't a copy");
        l.press(0, Pad::Back, t + ms(2000), true);
        l.press(HID, Pad::Back, t + ms(2200), false);
        assert_eq!(l.look(), Some(Look::Xbox), "too late for a copy");
        l.press(HID, Pad::Back, t + ms(3000), true);
        assert_eq!(l.look(), Some(Look::PlayStation));
        l.press(0, Pad::Back, t + ms(3005), false);
        l.press(0, Pad::Back, t + ms(4000), true);
        assert_eq!(l.look(), Some(Look::PlayStation), "the copy came second");
        // Without the PlayStation pad, it's an ordinary Xbox one.
        l.connected(&[xbox, switch]);
        assert_eq!(l.look(), Some(Look::Xbox));
        l.connected(&[switch]);
        assert_eq!(l.look(), Some(Look::Nintendo), "the one in use is gone");
        l.connected(&[sony, xbox]);
        l.press(0, Pad::Back, t + ms(5000), true);
        l.press(0, Pad::Back, t + ms(5050), true);
        assert_eq!(l.look(), Some(Look::Xbox));
    }

    #[test]
    fn r3_opens_the_filters() {
        let (mut usb, mut short) = ([0u8; 64], [0u8; 10]);
        (usb[0], usb[9]) = (0x01, 0x80);
        (short[0], short[6]) = (0x01, 0x80);
        for s in [parse(&usb, true).unwrap(), parse(&short, false).unwrap()] {
            let mut out = Vec::new();
            Src::default().update(PadState { buttons: s.buttons, ..Default::default() }, Instant::now(), &mut out);
            assert_eq!(out, [Pad::Filters]);
        }
        // L3 is easy to press by accident while moving.
        usb[9] = 0x40;
        assert!(!parse(&usb, true).unwrap().buttons.contains(&true));
        assert_eq!(gilrs_action(Button::RightThumb), Some(Pad::Filters));
    }

    #[test]
    fn dualshock_bt_report() {
        let mut r = [0u8; 78];
        r[0] = 0x11;
        (r[3], r[4]) = (128, 128);
        r[7] = 0x02 | 0x40; // hat right, Circle
        let s = parse(&r, false).unwrap();
        assert_eq!(s.dir, Some(Nav::Right));
        assert!(s.buttons[1]);
    }

    #[test]
    fn quick_taps_within_one_poll_all_count() {
        let (t, mut s, mut out) = (Instant::now(), Src::default(), Vec::new());
        let right = PadState { dir: Some(Nav::Right), ..Default::default() };
        let mut cross = PadState::default();
        cross.buttons[0] = true;
        for st in [right, PadState::default(), right, PadState::default(), cross, PadState::default(), cross] {
            s.update(st, t, &mut out);
        }
        assert_eq!(out, [Pad::Nav(Nav::Right), Pad::Nav(Nav::Right), Pad::Confirm, Pad::Confirm]);
    }

    #[test]
    fn mirrored_device_is_ignored_but_fast_taps_pass() {
        let (t, mut l) = (Instant::now(), Lead::default());
        let ms = |n| t + Duration::from_millis(n);
        assert!(l.accept(1, t)); // tap on the real pad
        assert!(!l.accept(2, ms(30))); // its lagged copy from the virtual pad
        assert!(l.accept(1, ms(60))); // second quick tap
        assert!(!l.accept(2, ms(90)));
        assert!(l.accept(2, ms(1000))); // other device after the first went quiet
    }

    #[test]
    fn ps_plus_r1_is_a_screenshot() {
        let (t, mut s, mut out) = (Instant::now(), Src::default(), Vec::new());
        let mut ps = PadState::default();
        ps.buttons[8] = true;
        s.update(ps, t, &mut out);
        ps.buttons[4] = true;
        s.update(ps, t, &mut out);
        assert_eq!(out, [Pad::BigScreen, Pad::NextTab, Pad::Screenshot]);
    }

    #[test]
    fn held_direction_repeats() {
        let (t, mut s, mut out) = (Instant::now(), Src::default(), Vec::new());
        s.update(PadState { dir: Some(Nav::Down), ..Default::default() }, t, &mut out);
        s.tick(t + Duration::from_millis(100), &mut out);
        s.tick(t + DELAY, &mut out);
        s.tick(t + DELAY + RATE, &mut out);
        assert_eq!(out.len(), 3);
    }
}
