# In-game overlay

A panel over the running game (`app/src/overlay.rs` draws it, `app/src/ui/in_game.rs` feeds it). Nothing is injected into the game, so anti-cheat isn't involved and it costs nothing while closed. Works for Steam games too (their own overlay has a different key).

## Opening
- **Ctrl+Shift+O** (watched by the F12 hook in `shots.rs`, not swallowed) or **PS/Create + L1** / **Guide/View + LB** (`Pad::Overlay` on the gamepad thread). The same keys close it; so do Esc, Alt+F4, B/Circle and "Back to game" (focus goes back to the game), and switching to another window (focus stays there).
- Off with `no_overlay` (Settings → In-game overlay).
- Game: the running game whose exe/folder holds the foreground process (`shots::game_for`), else the one started last. Nothing running: nothing happens.
- Exclusive fullscreen (`SHQueryUserNotificationState` = `QUNS_RUNNING_D3D_FULL_SCREEN`): a popup says to switch the game to borderless instead.

## Window
- A deferred egui viewport (`overlay::register`), created hidden on every full pass so it already exists when Gamut's window is minimized or in the tray. eframe only runs `logic()` for a hidden root, and `logic()` can't create viewports, but it can show one; a visible child makes eframe run the root's full passes again.
- Shown with `SetWindowPos(HWND_TOPMOST)` at the right edge of the game window's monitor (440 pt wide, the monitor's DPI from `GetDpiForMonitor`; DPI-unaware games report 96), `WDA_EXCLUDEFROMCAPTURE`, then foreground through `AttachThreadInput` (the chord comes from another thread, with no input event of ours). Closing hides it and hands focus back to the game window saved at opening.
- The window is found by its title (`Gamut overlay`) among this process's windows.
- State is shared through `Arc<Mutex<overlay::Shared>>`: the app fills a `Snap` on opening; the panel runs its own buttons (hide, screenshot, HDR, volume) and leaves `Job`s (save notes, close the game) for the app's `overlay_tick`, waking the root with `request_repaint_of(ROOT)`. A hidden or minimized root repaints at most every 100 ms (eframe), and `ctx.request_repaint()` inside the panel's pass only repaints the panel.

## Contents
- **This session:** time since the game was first seen running (`seen_running`, any source), today's total (sessions since local midnight + this session), all-time total + this session, the clock, controller charge (`gamepad::batteries`: DualSense byte 52 / DualShock 4 byte 29 of the HID state report, SDL's layout; with DSX mirroring the real Bluetooth pad's; gilrs `power_info` for others).
- **Achievements:** unlocked of total, the 3 newest unlocks, the 3 locked (not hidden) ones most players have.
- **Notes:** editable; saved on close through `update_user_fields` when changed.
- **Actions:** screenshot (non-Steam games, F12 on in Settings: closes the panel, then `shots::trigger` after 400 ms; shows this session's count), HDR on/off (`hdr::set` on a thread), game volume, Close game / Force close (`stop_game`, shared with the Close game dialog; force asks for a second press), Back to game.

## Controller
- While open, the gamepad thread hands presses straight to the panel (`overlay::send_pad`), not to the library. Up/Down move between actions, Left/Right change the volume in 5% steps, A presses, B closes (or cancels a pending force close). The chord's own presses are dropped when it opens.

## Volume (`app/src/volume.rs`)
- The game's own mixer volume: audio sessions (`IAudioSessionManager2`) on the default output device whose process is one of the game's (processes under its folders + the started process). One COM worker thread; slider drags are coalesced. Hidden until the game has an audio session.

- Steam's hourly playtime scan during a long session can make Today/Total count part of the session twice.

## Testing
- Unit tests cover controller moves, force close, game pick, achievement summary, battery bytes and the chord. Window behaviour (showing over games, focus, tray/minimized roots, the game still reading the pad) needs a real game; `gamut.log` has an `overlay:` line for opening (Gamut's state, the foreground exe), placement (rect, scale, whether it got focus) and each action.
