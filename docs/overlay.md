# In-game overlay

A panel over the running game (`app/src/overlay.rs` draws it, `app/src/ui/in_game.rs` feeds it). Nothing is injected into the game, so anti-cheat isn't involved and it costs nothing while closed. Works for Steam games too (their own overlay has a different key).

## Opening
- **Alt+G** (the keyboard hook in `shots.rs`; only while a game runs and the overlay is on, `overlay::armed`; AltGr = Ctrl+Alt doesn't count; the G is swallowed) or **PS/Create + L1** / **Guide/View + LB** (`Pad::Overlay` on the gamepad thread). The same keys close it; so do Esc (swallowed by the hook while open, so the game's menu doesn't open), B/Circle, "Back to game", and another window coming to front. Alt+F4 is swallowed while it's open. Swallowing the G leaves a lone Alt press, which would put the game's window in menu mode, so the hook injects the unassigned key 0xE8 (as AutoHotkey does).
- Off with `no_overlay` (Settings → In-game overlay); then its hidden window isn't registered either (one OpenGL window fewer).
- Game: the running game whose exe/folder holds the foreground process (`shots::game_for`), else the one started last. Nothing running: nothing happens.
- Exclusive fullscreen (`SHQueryUserNotificationState` = `QUNS_RUNNING_D3D_FULL_SCREEN`): a popup says to switch the game to borderless instead.

## Window
- A deferred egui viewport (`overlay::register`), created hidden on every full pass so it already exists when Gamut's window is minimized or in the tray. eframe only runs `logic()` for a hidden root, and `logic()` can't create viewports.
- **Takes focus while open** (`sys::front` after showing it with `SWP_NOACTIVATE`), and gives it back to the game on closing (`give_back`), unless another window came to front. Games reading Raw Input (mouse clicks and wheel slip past the low-level hook) or XInput stop while they're in the back; some pause, which is accepted. Shown and hidden with Win32 (`SetWindowPos(HWND_TOPMOST)`, `SW_HIDE`), not `ViewportCommand::Visible`. eframe still paints it: a viewport counts as visible unless minimized or occluded.
- **Input goes to the panel, not the game** (hooks in `shots.rs`):
  - Keyboard: while open, the keyboard hook swallows keys and hands them over (`overlay::send_key`, text via `ToUnicodeEx` with the game's layout). In Notes they become egui events (Ctrl+C/X/V as Copy/Cut/Paste, `arboard`); elsewhere arrows/Enter/Space/Backspace act like the controller. Still passed on: modifiers (Alt+Tab needs the real key state), Win combos, media/volume keys, Print Screen. A key pressed on the panel stays its own until released; one the game had down stays the game's. Swallowed keys under Alt inject 0xE8 (menu mode, as with Alt+G).
  - Mouse: a `WH_MOUSE_LL` hook, installed only while the panel is up (`shots::watch_mouse`), swallows clicks and wheel over the panel and posts them to its window; a release follows its press. Moves aren't touched, so a game reading raw mouse motion still sees them.
  - The mouse hook doesn't hold back Raw Input (seen with Trails from Zero), nor can anything outside the game stop XInput: taking focus is what keeps those from the game.
  - A game that hides/locks the cursor leaves the panel to the keyboard or controller.
- Placed at the right edge of the game window's monitor (440 pt wide, the monitor's DPI from `GetDpiForMonitor`), `WDA_EXCLUDEFROMCAPTURE`, Windows' show fade off (`DWMWA_TRANSITIONS_FORCEDISABLED`), Windows 11's own border and rounded corners off (they ignore the slide's clip region and showed before it); egui draws a 1 px border that slides with the content.
- **Slide** (0.2 s, `sys::slide`): the window stays in place; its visible part (`SetWindowRgn`, from the right edge) and the egui content shifted by the same amount move together. Moving the window would spill onto a monitor to the right (and take its DPI), resizing stretches GL frames, and it can't be transparent (the GL config's alpha comes from the root window). Closing slides out, then hides.
- The screenshot viewer widens the window to most of the monitor (`sys::expand`).
- State is shared through `Arc<Mutex<overlay::Shared>>`: the app fills a `Snap` on opening; the panel runs its own buttons and leaves `Job`s (save notes, close the game) for the app's `overlay_tick`, waking the root with `request_repaint_of(ROOT)`. A hidden or minimized root repaints at most every 100 ms (eframe), and `ctx.request_repaint()` inside the panel's pass only repaints the panel. Pictures load on threads (`overlay::load`), tagged with the opening's `generation` so late ones are dropped.

## Contents
- **Header:** the game's icon (else its cover thumbnail), name, clock, time this session. Colors: the game page's cover tint (`thumbs.page_color`, `tint::scoped`).
- **This session:** today's total (sessions since local midnight + this session) and all-time total + this session; controller charge (`gamepad::batteries`: DualSense byte 52 / DualShock 4 byte 29 of the HID state report, SDL's layout; with DSX mirroring the real Bluetooth pad's; gilrs `power_info` for others).
- **Achievements** (icons: the gray one for locked): unlocked of total; **Close to getting**: locked ones with the most progress, from Steam's local stats (`core/src/steam_stats.rs`: `appcache\stats\UserGameStatsSchema_<app>.bin` ties an achievement to a stat and range, `UserGameStats_<account>_<app>.bin` holds the value; only games with stat-based achievements, ~1 in 9); otherwise **Most players have**; then the 3 newest unlocks. Achievement icons are web images in the `page_images` group "overlay", freed when it closes.
- **Screenshots:** Take a screenshot (any game, Steam too: `shots::take_of` captures the saved game window; the panel stays up since it's kept out of captures), the 6 newest (`ShotsView::recent`), a viewer. New ones (from the button or F12) show up via `overlay_tick` comparing the count.
- **Notes:** editable; saved on close through `update_user_fields` when changed.
- **Actions:** system volume (`app/src/volume.rs`: the default output device's `IAudioEndpointVolume`, one COM thread, drags coalesced), Close game / Force close (`stop_game`, shared with the Close game dialog; both need a second press, at least 0.5 s after the first and within 5 s), Back to game.

## Controller
- While open, the gamepad thread hands presses straight to the panel (`overlay::send_pad`), not to the library. Up/Down move between rows, Left/Right change the volume (5% steps) or pick a screenshot, A presses or opens the viewer, B closes (or cancels a pending close, or leaves the viewer). The chord's own presses are dropped when it opens.

- Steam's hourly playtime scan during a long session can make Today/Total count part of the session twice.

## Testing
- Unit tests cover controller moves, the second-press rule, game pick, achievement summary, close-to-get order, Steam stats parsing, battery bytes and the chord. Window behaviour (showing over games, focus moving to the panel and back, slide, tray/minimized roots) needs a real game; `gamut.log` has an `overlay:` line for opening (Gamut's state, the foreground exe), placement (rect, scale, whether the panel took focus), the first frame drawn, the mouse hook and the first click it kept from the game, each action, and another window coming to front.
