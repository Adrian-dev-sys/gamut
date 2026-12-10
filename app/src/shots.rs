//! F12 screenshots for non-Steam games: a low-level keyboard hook that watches F12 (never swallowed) and the
//! overlay's Alt+G and Esc (swallowed only while a game runs / the overlay is open),
//! the game in front, capture, save, and a popup. Steam games keep Steam's own F12; the overlay's button takes any.
use gamut_core::{screenshots, Game, Library, Paths, Source};
use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};

/// None: F12 (the game in front); Some: the overlay's button (game window, game id), also for Steam games.
static KEY: OnceLock<Sender<Option<(isize, i64)>>> = OnceLock::new();

/// Takes a screenshot as if F12 was pressed (the controller chord).
pub fn trigger() {
    if let Some(tx) = KEY.get() {
        let _ = tx.send(None);
    }
}

/// Takes a screenshot of `game`'s window, whatever the F12 setting and store.
pub fn take_of(window: isize, game: i64) {
    if let Some(tx) = KEY.get() {
        let _ = tx.send(Some((window, game)));
    }
}

/// Starts the hook; `on_saved` runs after each saved shot. `settings` (enabled, sound) is read at each press.
/// Clicks on the open overlay go only to it (a mouse hook while it's up).
pub fn watch_mouse(on: bool) {
    sys::watch_mouse(on);
}

pub fn start(paths: Paths, running: Arc<Mutex<HashSet<i64>>>, settings: impl Fn() -> (bool, bool) + Send + 'static, on_saved: impl Fn(i64) + Send + 'static) {
    let (tx, rx) = channel::<Option<(isize, i64)>>();
    if KEY.set(tx).is_err() {
        return;
    }
    std::thread::spawn(move || {
        for req in rx {
            let (on, sound) = settings();
            if on || req.is_some() {
                if let Some(id) = take(&paths, &running, sound, req) {
                    on_saved(id);
                }
            }
        }
    });
    std::thread::spawn(sys::hook);
}

/// The library game behind the foreground process: a game Gamut started (its exe, e.g. an emulator, or its
/// folder), else the game whose folder holds the exe (the deepest one).
pub(crate) fn game_for(exe: &Path, games: &[Game], running: &HashSet<i64>) -> Option<Game> {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let e = lower(exe);
    let in_dirs = |g: &Game| gamut_core::procs::game_dirs(g).iter().map(|d| lower(d)).filter(|d| e.starts_with(&format!("{}\\", d.trim_end_matches('\\')))).map(|d| d.len()).max();
    let same_exe = |g: &Game| g.exe.as_deref().is_some_and(|x| x.to_lowercase() == e);
    if let Some(g) = games.iter().filter(|g| running.contains(&g.id)).find(|g| same_exe(g) || in_dirs(g).is_some()) {
        return Some(g.clone());
    }
    // An exe several games share is an emulator: which game it runs is only known for ones Gamut started.
    let shared = |g: &Game| games.iter().filter(|o| o.exe.is_some() && o.exe == g.exe).count() > 1;
    games.iter().filter(|g| !shared(g)).filter_map(|g| Some((in_dirs(g)?, g))).max_by_key(|(n, _)| *n).map(|(_, g)| g.clone())
}

/// Takes and saves one screenshot; Some(game id) when saved.
fn take(paths: &Paths, running: &Arc<Mutex<HashSet<i64>>>, sound: bool, req: Option<(isize, i64)>) -> Option<i64> {
    let (hwnd, g, games) = match req {
        Some((hwnd, id)) => {
            let games = Library::open(&paths.db).and_then(|l| l.all()).ok()?;
            let g = games.iter().find(|g| g.id == id)?.clone();
            (hwnd, g, games)
        }
        None => {
            let (hwnd, exe) = sys::foreground()?;
            let name = exe.file_name()?.to_string_lossy().to_lowercase();
            if name == "gamut.exe" || exe.to_string_lossy().to_lowercase().contains(r"\steamapps\common\") {
                return None;
            }
            let games = Library::open(&paths.db).and_then(|l| l.all()).ok()?;
            let ids = running.lock().unwrap().clone();
            let Some(g) = game_for(&exe, &games, &ids) else {
                log::info!("screenshot: {name} isn't a library game; F12 left alone");
                return None;
            };
            if g.source == Source::Steam {
                return None;
            }
            (hwnd, g, games)
        }
    };
    let shot = crate::capture::grab(hwnd).and_then(|img| {
        if sound {
            sys::shutter();
        }
        let path = screenshots::save(&img, &screenshots::root().join(screenshots::folder_name(&g, &games)))?;
        Ok((img, path))
    });
    match shot {
        Ok((img, path)) => {
            log::info!("screenshot: {} saved to {}", g.name, path.display());
            // Square preview for the popup.
            let s = img.width().min(img.height());
            let crop = image::imageops::crop_imm(&img, (img.width() - s) / 2, (img.height() - s) / 2, s, s).to_image();
            let icon = image::imageops::thumbnail(&crop, 120, 120);
            crate::popup::show(crate::popup::Popup {
                caption: "Screenshot saved".into(),
                title: g.name.clone(),
                text: path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                icon: Some((icon.into_raw(), 120, 120)),
                ..Default::default()
            });
            Some(g.id)
        }
        Err(e) => {
            log::warn!("screenshot of {} failed: {e:#}", g.name);
            crate::popup::show(crate::popup::Popup { caption: "Screenshot failed".into(), title: g.name, text: format!("{e:#}"), ..Default::default() });
            None
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn hook() {}
    pub fn watch_mouse(_: bool) {}
    pub fn shutter() {}
    pub fn foreground() -> Option<(isize, std::path::PathBuf)> {
        None
    }
}

#[cfg(windows)]
mod sys {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub use gamut_core::screenshots::foreground;

    static DOWN: AtomicBool = AtomicBool::new(false);
    static OVERLAY_DOWN: AtomicBool = AtomicBool::new(false);
    static ESC_DOWN: AtomicBool = AtomicBool::new(false);
    /// The hook thread, for installing the mouse hook while the panel is up.
    static THREAD: AtomicU32 = AtomicU32::new(0);
    /// Mouse buttons pressed on the panel: their release goes there too.
    static CAUGHT: AtomicU32 = AtomicU32::new(0);
    /// The first click taken from the game this opening was logged.
    static LOGGED: AtomicBool = AtomicBool::new(false);
    const MOUSE_ON: u32 = WM_APP + 1;
    const MOUSE_OFF: u32 = WM_APP + 2;

    /// A short synthesized shutter click (two decaying noise bursts), played without waiting.
    pub fn shutter() {
        static WAV: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let wav = WAV.get_or_init(|| {
            const RATE: u32 = 44_100;
            let (mut seed, mut prev) = (0x1234_5678u32, 0f32);
            let pcm: Vec<i16> = (0..RATE * 14 / 100)
                .map(|i| {
                    let t = i as f32 / RATE as f32;
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let noise = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
                    let env = |at: f32, len: f32| if t >= at { (-(t - at) / len).exp() } else { 0.0 };
                    // High-passed noise sounds like a click, not a hiss.
                    let v = noise * (env(0.0, 0.008) + 0.7 * env(0.06, 0.012));
                    let out = v - prev * 0.6;
                    prev = v;
                    (out * 0.3 * i16::MAX as f32) as i16
                })
                .collect();
            crate::sound::wav(&pcm)
        });
        crate::sound::play(wav);
    }

    /// Only compares the key and hands off: a slow hook lags all typing and Windows drops it.
    unsafe extern "system" fn proc_(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // SAFETY: for HC_ACTION, lp points to a KBDLLHOOKSTRUCT.
        unsafe {
            if code == HC_ACTION as i32 {
                let k = &*(lp as *const KBDLLHOOKSTRUCT);
                if k.vkCode == VK_F12 as u32 && k.flags & LLKHF_INJECTED == 0 {
                    let down = wp == WM_KEYDOWN as usize || wp == WM_SYSKEYDOWN as usize;
                    // Key repeat sends more key-downs; one shot per press.
                    if down && !DOWN.swap(true, Ordering::Relaxed) {
                        if let Some(tx) = super::KEY.get() {
                            let _ = tx.send(None);
                        }
                    } else if !down {
                        DOWN.store(false, Ordering::Relaxed);
                    }
                } else if k.vkCode == 'G' as u32
                    && k.flags & LLKHF_INJECTED == 0
                    && crate::overlay::armed()
                    && (OVERLAY_DOWN.load(Ordering::Relaxed) || ((k.flags & LLKHF_ALTDOWN != 0 || held(VK_MENU)) && ![VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(held)))
                {
                    // Alt+G (not AltGr, which is Ctrl+Alt): the in-game overlay. The G doesn't reach the game.
                    // Alt still held from opening comes without LLKHF_ALTDOWN once focus moved to the panel.
                    let down = wp == WM_KEYDOWN as usize || wp == WM_SYSKEYDOWN as usize;
                    if down {
                        if !OVERLAY_DOWN.swap(true, Ordering::Relaxed) {
                            crate::overlay::trigger();
                            // With the G gone, a lone Alt press would put the game's window in menu mode.
                            std::thread::spawn(|| {
                                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP};
                                keybd_event(0xE8, 0, 0, 0);
                                keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                            });
                        }
                        return 1;
                    } else if !down && OVERLAY_DOWN.swap(false, Ordering::Relaxed) {
                        return 1;
                    }
                } else if k.vkCode == VK_ESCAPE as u32 && k.flags & LLKHF_INJECTED == 0 {
                    // Esc puts the open overlay away instead of reaching the game.
                    let down = wp == WM_KEYDOWN as usize || wp == WM_SYSKEYDOWN as usize;
                    if down && crate::overlay::is_open() {
                        if !ESC_DOWN.swap(true, Ordering::Relaxed) {
                            crate::overlay::send_pad(crate::gamepad::Pad::Back);
                        }
                        return 1;
                    } else if !down && ESC_DOWN.swap(false, Ordering::Relaxed) {
                        return 1;
                    }
                } else if k.flags & LLKHF_INJECTED == 0 && !passes(k) {
                    // The open panel gets the keyboard. A key pressed on it stays its own until released (no repeats
                    // into the game after it closes); one the game got pressed (async state already down) stays the game's.
                    let down = wp == WM_KEYDOWN as usize || wp == WM_SYSKEYDOWN as usize;
                    let ours = PRESSED.lock().unwrap()[k.vkCode as usize & 0xFF];
                    if ours || (down && crate::overlay::is_open() && !held(k.vkCode as u16)) {
                        to_panel(k, down);
                        return 1;
                    }
                }
            }
            CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
        }
    }

    fn held(vk: u16) -> bool {
        // SAFETY: plain query.
        unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
    }

    /// Keys that still reach Windows and the game while the panel is open: modifiers (Alt+Tab and the
    /// key state need them), Win combos, Alt+Tab, media and volume keys, Print Screen.
    fn passes(k: &KBDLLHOOKSTRUCT) -> bool {
        let vk = k.vkCode as u16;
        matches!(vk, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN | VK_CAPITAL | VK_NUMLOCK | VK_SNAPSHOT)
            || (VK_BROWSER_BACK..=VK_LAUNCH_APP2).contains(&vk)
            || (vk == VK_TAB && k.flags & LLKHF_ALTDOWN != 0)
            || held(VK_LWIN)
            || held(VK_RWIN)
    }

    static PRESSED: std::sync::Mutex<[bool; 256]> = std::sync::Mutex::new([false; 256]);

    fn to_panel(k: &KBDLLHOOKSTRUCT, down: bool) {
        let vk = k.vkCode as usize & 0xFF;
        let repeat = {
            let mut p = PRESSED.lock().unwrap();
            std::mem::replace(&mut p[vk], down) && down
        };
        let (ctrl, alt, shift) = (held(VK_CONTROL), k.flags & LLKHF_ALTDOWN != 0 || held(VK_MENU), held(VK_SHIFT));
        // AltGr (Ctrl+Alt) types characters rather than shortcuts.
        let altgr = ctrl && alt;
        let mods = egui::Modifiers { alt: alt && !altgr, ctrl: ctrl && !altgr, shift, mac_cmd: false, command: ctrl && !altgr };
        let text = (down && !(ctrl && !altgr)).then(|| typed(k, ctrl, alt, shift)).flatten();
        crate::overlay::send_key(crate::overlay::KeyIn { key: crate::overlay::key_of(k.vkCode), down, repeat, mods, text });
        if alt && down {
            // The game saw Alt alone: keep its window out of menu mode, as with Alt+G.
            std::thread::spawn(|| unsafe {
                keybd_event(0xE8, 0, 0, 0);
                keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
            });
        }
    }

    /// The character(s) a key types with the game's keyboard layout, without touching dead-key state.
    fn typed(k: &KBDLLHOOKSTRUCT, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
        let mut state = [0u8; 256];
        for (vk, on) in [(VK_SHIFT, shift), (VK_CONTROL, ctrl), (VK_MENU, alt)] {
            state[vk as usize] = if on { 0x80 } else { 0 };
        }
        let mut buf = [0u16; 8];
        // SAFETY: plain queries; flag 4 leaves the keyboard state alone (Windows 10 1607+).
        let n = unsafe {
            state[VK_CAPITAL as usize] = (GetKeyState(VK_CAPITAL as i32) & 1) as u8;
            let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut()));
            ToUnicodeEx(k.vkCode, k.scanCode, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, 4, layout)
        };
        let s = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        (!s.is_empty() && !s.chars().any(char::is_control)).then_some(s)
    }

    /// While the panel is up: clicks and the wheel on it go only to it (posted to its window), not the game.
    unsafe extern "system" fn mouse_(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // SAFETY: for HC_ACTION, lp points to an MSLLHOOKSTRUCT.
        unsafe {
            if code == HC_ACTION as i32 {
                let m = &*(lp as *const MSLLHOOKSTRUCT);
                let msg = wp as u32;
                let bit = match msg {
                    WM_LBUTTONDOWN | WM_LBUTTONUP => 1,
                    WM_RBUTTONDOWN | WM_RBUTTONUP => 2,
                    WM_MBUTTONDOWN | WM_MBUTTONUP => 4,
                    WM_XBUTTONDOWN | WM_XBUTTONUP => 8,
                    _ => 0,
                };
                let down = matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN);
                let wheel = matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
                if m.flags & LLMHF_INJECTED == 0 && (bit != 0 || wheel) {
                    let on = crate::overlay::panel_at(m.pt.x, m.pt.y);
                    let caught = !down && bit != 0 && CAUGHT.fetch_and(!bit, Ordering::Relaxed) & bit != 0;
                    // Releases go where the press went.
                    let target = if down || wheel { on } else if caught { crate::overlay::panel_hwnd() } else { None };
                    if let Some(p) = target {
                        let p = p as HWND;
                        let hi = (m.mouseData & 0xFFFF_0000) as usize;
                        if wheel {
                            // Wheel messages carry screen coordinates.
                            PostMessageW(p, msg, hi, (m.pt.x & 0xFFFF) as isize | (((m.pt.y & 0xFFFF) as isize) << 16));
                        } else {
                            if down {
                                CAUGHT.fetch_or(bit, Ordering::Relaxed);
                                if !LOGGED.swap(true, Ordering::Relaxed) {
                                    log::info!("overlay: a click went only to the panel");
                                }
                            }
                            let mut pt = m.pt;
                            ScreenToClient(p, &mut pt);
                            let mk = if down { [0usize, 1, 2, 0, 0x10, 0, 0, 0, 0][bit as usize] } else { 0 };
                            PostMessageW(p, msg, hi | mk, (pt.x & 0xFFFF) as isize | (((pt.y & 0xFFFF) as isize) << 16));
                        }
                        return 1;
                    }
                }
            }
            CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
        }
    }

    /// The mouse hook runs only while the panel is up (a mouse hook costs every mouse move system-wide).
    pub fn watch_mouse(on: bool) {
        let t = THREAD.load(Ordering::Relaxed);
        if t != 0 {
            // SAFETY: a plain thread message to our hook thread.
            unsafe { PostThreadMessageW(t, if on { MOUSE_ON } else { MOUSE_OFF }, 0, 0) };
        }
        if on {
            *PRESSED.lock().unwrap() = [false; 256];
        }
    }

    pub fn hook() {
        // SAFETY: the hook lives as long as this thread's message loop.
        unsafe {
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc_), std::ptr::null_mut(), 0);
            if h.is_null() {
                log::warn!("screenshot key: couldn't watch the keyboard");
                return;
            }
            THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Ordering::Relaxed);
            let mut mouse: HHOOK = std::ptr::null_mut();
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                match msg.message {
                    MOUSE_ON if mouse.is_null() => {
                        mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_), std::ptr::null_mut(), 0);
                        LOGGED.store(false, Ordering::Relaxed);
                        if mouse.is_null() {
                            log::warn!("overlay: couldn't watch the mouse");
                        } else {
                            log::info!("overlay: watching the mouse");
                        }
                    }
                    MOUSE_OFF if !mouse.is_null() => {
                        UnhookWindowsHookEx(mouse);
                        mouse = std::ptr::null_mut();
                        CAUGHT.store(0, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_game_in_front() {
        let mut emu = Game::new_custom("Xenoblade X".into(), Some(r"D:\Emu\Cemu\Cemu.exe".into()));
        emu.id = 1;
        let mut pc = Game::new_custom("XC2".into(), Some(r"D:\Jocuri\XC2\extracted\xc2.exe".into()));
        pc.id = 2;
        pc.install_dir = Some(r"D:\Jocuri\XC2".into());
        let games = [emu.clone(), pc.clone()];
        let none = HashSet::new();
        assert_eq!(game_for(Path::new(r"d:\jocuri\xc2\extracted\xc2.exe"), &games, &none).map(|g| g.id), Some(2));
        assert_eq!(game_for(Path::new(r"D:\Emu\Cemu\Cemu.exe"), &games, &HashSet::from([1])).map(|g| g.id), Some(1));
        assert!(game_for(Path::new(r"C:\Windows\explorer.exe"), &games, &none).is_none());
    }
}
