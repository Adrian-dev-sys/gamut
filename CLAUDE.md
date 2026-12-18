# Gamut

Native Windows game library (Playnite alternative). Rust workspace: `core/` (lib + `gamut-cli`), `app/` (egui UI).

## Rules
- Don't build Gamut's UI on Electron or another web framework (bloat, RAM). Browser windows (WebView2, `app/src/signin.rs`) are fine for signing in to or syncing a store: in their own process, closed when done. eframe uses the `glow` backend (smaller/lighter than wgpu); keep it unless there's a reason.
- UI thread never blocks: network, disk scans and image decoding run on worker threads (`app/src/workers.rs`, `thumbs.rs`).
- Grid must stay virtualized (draw only visible rows: `show_rows`, or `show_viewport` with a row layout as in `ui/groups.rs`) and use pre-scaled thumbnails only.
- One SQLite handle per thread (`Library::open`), rollback journal (WAL got corrupted twice by a second process). Never open the live `library.db` from another process (Python, sqlite3, a second Gamut) while Gamut runs; the CLI refuses to. Scraped metadata never overwrites user edits (`COALESCE`).
- Verify egui/eframe APIs against the crate source in `~/.cargo/registry` — they change between releases.
- Keep comments to 1–2 lines.
- Claude's tools run MSIX-sandboxed: new files they create under `%LOCALAPPDATA%` go to `Packages\Claude_*\LocalCache\Local\` and the real Gamut never sees them. Never import/fetch/copy into the real data dir from tools; ask the user to run it in their own terminal.
- Never drive the user's desktop (mouse, keyboard, screenshots) without asking first; verify with tests/CLI/logs.
- Closing a running Gamut to install a new build is allowed: `install.ps1` runs `gamut.exe --quit` itself (closing the window or a plain `taskkill` only hides it in the tray).

## Test
`cargo test`; `gamut-cli --data <tmp> scan|fetch|list|seed N` exercises core against the real Steam install.
Debugging: the app logs to `<data>\gamut.log` (last run in `gamut.old.log`; `RUST_LOG=debug` for more). Use `log::` in code and `Toasts` (`app/src/notify.rs`) for user-facing success/error messages.
CI (`.github/workflows/ci.yml`, windows-latest) runs `cargo test --locked` and a no-warnings check on every push to main.
Build only in the repo's `target`: never set `CARGO_TARGET_DIR` or make other build folders (they grew to 25 GB).

## Docs
- `docs/playnite-import.md` – Playnite import: LiteDB reader, field mapping, emulator launch resolution, merge rules.
- `docs/specialk.md` – Special K helper: service start/stop, injection signal, per-game override, anti-cheat skip.
- `docs/reshade.md` – automatic per-game ReShade install (download, API detection, existing-setup skip).
- `docs/dlss.md` – DLSS / Ray Reconstruction / Frame Generation DLL updates: NVIDIA SDK download, backups (DLSS Swapper's too), restore, before-launch update, driver override reading.
- `docs/launching.md` – launch pipeline, exit detection, close/force-close, auto HDR, tray icon, start with Windows.
- `docs/descriptions.md` – description images (AVIF via WIC, alpha) and Steam clips (Media Foundation playback).
- `docs/achievements.md` – achievement cache, Steam, RetroAchievements and store (GOG, Xbox, PlayStation, EA App) fetching, refresh rules, Achievements tab.
- `docs/statistics.md` – Statistics tab, play session logging (Gamut-timed + Steam scan deltas), Steam as playtime master.
- `docs/steamdeck.md` – Steam Deck sessions via the Gamut Recorder Decky plugin: connection and rediscovery, keys and matching, review, Deck-only games, Steam double-count rules.
- `docs/replay.md` – Gamut Replay (Statistics → Replay): yearly recap, share PNG, status change log.
- `docs/grid.md` – top bar and Filters panel, grid sort order, list mode, keyboard cursor, multi-select, bulk actions, controller, big screen.
- `docs/backups.md` – backups: DB snapshot zip + settings, art mirror, rotation, schedule, staged restore on restart; save folder backups around play; data folder storage and clearing.
- `docs/themes.md` – theme.toml: palette, corner radius, spacing, text size, fonts, hot reload.
- `docs/security.md` – API key encryption (DPAPI), download checks, link/launch trust.
- `docs/stores.md` – store imports (GOG, Epic, Ubisoft Connect, EA App, Battle.net, Xbox, PlayStation): links table, matching/review, install button, sync, per-store notes.
- `docs/dlc.md` – DLC tab: owned DLC from Steam's, GOG Galaxy's, Epic's, Ubisoft Connect's, the EA App's, Xbox's and PlayStation's data.
- `docs/collections.md` – Collections tab: hand-filled and dynamic (filter) collections, storage, tiles.
- `docs/scanners.md` – folder scanners: finding game folders/collections, main exe guess, name cleanup, review and import.
- `docs/emulators.md` – emulator scanner: finding emulators, reading games per system, matching, fixes and links, multi-disc games.
- `docs/game-details.md` – sorting name, user score, notes, links, Edit game popup, extra actions, before/after scripts, install size, icon, save folder (PCGamingWiki), HowLongToBeat, Playnite extras, uninstall.
- `docs/versions.md` – versions of a game on one tile: groups, main version, folding rules, badges, switching, suggestions.
- `docs/health.md` – Library health: missing exe/ROM/folder/drive, no launcher, same-platform duplicates, skip/ignore settings.
- `docs/screenshots.md` – F12 capture for non-Steam games (HDR tone-mapping), Steam screenshot import, Screenshots tabs and viewer.
- `docs/gallery.md` – Gallery row on game pages: Steam/IGDB/JAST image sources, capped image cache, loading, viewer.
- `docs/igdb.md` – IGDB metadata/art for non-Steam games: Twitch credentials, strict matching, pipeline, manual fill (Steam, GOG, IGDB, VNDB, DLsite).
- `docs/overlay.md` – in-game overlay: Alt+G/chord, hidden child viewport that never takes focus, slide, contents, Steam achievement progress, screenshots viewer, system volume.
- `docs/links.md` – gamut:// links (play/open), protocol registration, hand-off to the running Gamut, desktop shortcuts, taskbar jump list.
- `docs/phonebox.md` – PhoneBox (phone dashboard) integration: pushed values, polling thread, CLI test command, PhoneBox-side setup.
- `docs/apollo.md` – Apollo app list sync: which games, uuids, box art, diff/no-change-while-streaming rules, web API login (one session), CLI.
