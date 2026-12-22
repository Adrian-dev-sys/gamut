# Launching, closing, HDR

- **`Workers::play`** runs on a worker thread and does these in order:
  1. turn HDR on (`hdr::Guard`);
  2. install ReShade (docs/reshade.md);
  3. start Special K (docs/specialk.md);
  4. launch the game (`launch::launch_with`, which carries the Big Picture env var).

  The game counts as "running" from the click. For Steam games, `steam_starting` holds it until Steam reports the app running, or 90 s pass.
- **Choosing a disc** (`App::start`), after all other launch checks: a game whose arguments have "(Disc N)" gets its folder
  checked on a worker (`Workers::find_discs` → `Event::Discs`). With two or more discs a popup asks every time; otherwise it
  starts as usual. Discs that have their own entry aren't offered. The picked disc replaces the path for that launch only
  (`roms::with_disc`), nothing is saved. Extra actions don't ask, nor does Play when one of them is set for it (`Game::default_action`, game-details.md). From the tray, the popup brings the window up.
- **Game exit.**
  - Tracked exes (`launch::watch`): the spawned child exiting. Within 150 s of the start, anything still running in the game's
    folders is followed until it's gone. Under 90 s the child may be a launcher, so Gamut also waits for something to appear
    there: up to 180 s, as launchers can be slow (don't shorten it). After a game that was simply quit, the Close dialog ends the wait.
  - Steam games: `steam::running_appid` no longer naming the app, and no process left under `procs::game_dirs`. Steam names
    only one app, so a helper such as DSX's `DSX.Steam.exe` can take the spot mid-game (it used to end HDR and the display mode).
  - Shortcuts and URLs: no process under `procs::game_dirs` any more.

  `wait_exit` waits up to 10 minutes for the game to appear first.
- **Close dialog.** Clicking "Running" asks to close the game. Both actions target the processes whose image path is under the game's folders (`procs::game_dirs`: install folder, exe folder, and a folder its arguments name next to the exe's, as a recomp launcher's `builder\Launcher.exe --play "…\game"`; `procs::under_game`). Never drive roots, Windows, Program Files, ProgramData, Users or the profile's AppData folders, and never processes inside another library game's folder within this one's (a loose exe scanned in a library folder):
  - "Close game" posts WM_CLOSE to their visible windows;
  - "Force close" terminates them.

  The started program itself is included while it's alive (`Session::pid`; e.g. cmd.exe for a .bat). With nothing left to close,
  either button calls `Session::stop`, which ends the waits above. A Force close that ends everything does too. Each launch has its
  own `Session`, and only the tracking thread clears "running", after releasing HDR, the display mode, Special K and the after-script.
- **HDR.** A per-game `games.auto_hdr` setting.
  - `hdr::Guard` switches "Use HDR" on (DisplayConfigSetDeviceInfo, advanced color state) on HDR-capable displays, if it was off, then waits 2 s.
  - It turns HDR back off when the last HDR game exits, only on the displays Gamut turned on (one that fails to switch doesn't strand the others).
- **Second game.** Games may run side by side, except two Steam games: Steam runs one at a time, so
  starting one while another Steam game runs asks first (`play_window`, Cancel focused).

- **After the start** (Settings → General → When a game starts, `after_launch`): on `Event::Launched` (the launch call
  succeeded) Gamut minimizes or hides in the tray, not in big screen, and remembers the game (`away_for`). When that
  game is no longer running, the window comes back and takes focus, unless "Bring Gamut back when the game exits"
  is off (`stay_away`, read at the exit).
- **Store launchers** (`close_launchers`, `core/src/launchers.rs`): if the game's store (Epic, EA App, Ubisoft Connect,
  Battle.net, GOG) had no launcher running at the click, then 60 s after the game exits (cloud saves sync meanwhile),
  unless Gamut is running another game, its launcher windows get WM_CLOSE and what's left after 5 s is ended.
  Steam is never closed.

## Tray and autostart
- `app/src/tray.rs`: tray icon (tray-icon crate, created on the UI thread). Left click opens Gamut; the menu
  has Open Gamut, Big screen, the 10 most recently played games (not hidden ones or console games Gamut can't start), Exit.
- Closing the window hides it (`App::logic`, which eframe keeps calling while hidden: CancelClose +
  Visible(false)) unless Settings → General "keeps Gamut in the tray" is off (`quit_on_close`). Exit sets
  `quitting` and closes for real. While hidden, worker events are still handled and controller input is dropped.
- A second gamut.exe sets the named event `Local\GamutShowWindow` and exits; the running one shows its window.
- Start with Windows writes `HKCU\...\Run\Gamut = "<exe>" --tray`. `--tray` starts hidden: the window is
  DWM-cloaked, `keep_hidden` re-sends Visible(false) for a few frames (eframe shows the window after its first
  paint), then uncloaks; a saved maximize waits for the first show.
- `gamut.exe --quit` sets `Local\GamutQuit` so the running one exits for real (install.ps1 uses it), never asking.
- Exit in the tray menu, or closing the window with `quit_on_close`, asks first while Gamut is timing a game
  (`quit_window`); the time so far is kept either way (`docs/statistics.md`).
- egui's `viewport().visible()` only tracks minimized/occluded, so `GamutApp::hidden` tracks the tray state.
- Display mode: a saved screen that's off or renumbered is an error, never swapped for the main screen.
- Store-link/URL custom games are marked running again once their processes are seen (`wait_exit`'s `started`), so a second Play can't time the session twice. The launcher check (`procs::all`) runs on the launch thread.
