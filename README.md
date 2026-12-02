# Gamut

> **Early alpha – personal hobby project.** Built for my own use and shared as-is. Expect missing features, rough
> edges and breaking changes. No support or roadmap promises; issues and PRs may go unanswered.

A small, fast, native game library for Windows — a lightweight alternative to launchers like Playnite.
Written in Rust with [egui](https://github.com/emilk/egui) (OpenGL) and SQLite. No Electron, no web stack:
one ~14 MB executable that opens in under half a second.

## Features
- **Every store in one place** – Steam (installed and owned, with playtime), GOG, Epic, Ubisoft Connect, EA App,
  Battle.net, Xbox and PlayStation, with an Install button that hands off to each store.
- **Emulators and PC games** – folder scanners for PC games, an emulator scanner that finds ROMs per system (multi-disc
  games included), and versions of one game (PC port, recomp, emulated) folded onto one tile.
- **Playtime and statistics** – Gamut times the games it starts (not time asleep, and kept through a crash), and shows
  play sessions, totals and trends.
- **Achievements and DLC** – from Steam, RetroAchievements, GOG, Xbox, PlayStation and the EA App, with unlock
  notifications; owned DLC per game.
- **Metadata and art** – Steam store, IGDB, SteamGridDB, HowLongToBeat and PCGamingWiki; a gallery of store images and
  your own screenshots (F12 capture, HDR tone-mapped) on each game page.
- **Collections** – hand-filled or dynamic (saved filters), plus search, filters, sorting and bulk actions.
- **Launch helpers** – automatic HDR, Special K and ReShade per game, scripts before and after a game.
- **Big screen mode** with controller support, a tray icon, start with Windows, themes and backups.
- **Playnite import** – games, emulator launch settings, playtime, statuses and art.
- **Fast** – one native executable; the grid only draws visible rows from pre-scaled thumbnails.

## Getting started
Requirements: Windows 10/11, [Rust](https://rustup.rs/) (stable, MSVC toolchain) and the Visual Studio C++ Build Tools.

```powershell
git clone https://github.com/Adrian-dev-sys/gamut
cd gamut
powershell -ExecutionPolicy Bypass -File .\install.ps1
```
`install.ps1` builds a release, copies it to `%LOCALAPPDATA%\Programs\Gamut\` and adds **Gamut** shortcuts to the
Desktop and Start Menu. Re-run it after pulling to update. (Or just `cargo build --release` and run
`target\release\gamut.exe`.)

Optional, in **Settings**:
- **Steam Web API key** ([get one](https://steamcommunity.com/dev/apikey)) – imports your whole owned library, not just
  installed games. Your SteamID is detected automatically.
- **SteamGridDB API key** ([get one](https://www.steamgriddb.com/profile/preferences/api)) – covers for non-Steam games
  and anything Steam has no art for.

Keys are stored locally in your data folder, encrypted for your Windows user, and never leave your machine except in requests to those services.

## Data
`%LOCALAPPDATA%\Gamut\data\` holds `library.db`, `config.toml` and the image cache.
Put an empty `portable.txt` next to `gamut.exe` to keep everything in a `data\` folder beside the exe instead.

## Development
```powershell
cargo test
cargo run -p gamut                      # debug build of the UI
cargo run -p gamut-core --bin gamut-cli -- scan
```
`gamut-cli [--data DIR] scan | list | fetch [N] | add NAME EXE | remove ID | launch ID | seed N | import-playnite [DIR] [--dry-run]` runs the core
without the UI (`seed` creates stress-test entries).

If the project lives in a very long path, the MSVC linker can fail with `LNK1104`; clone it to a shorter path.

### Layout
- `core/` – library: stores, scanners, metadata, launching, `db.rs` (SQLite). No UI.
- `app/` – egui UI: `ui.rs` and `ui/` (pages, dialogs), `thumbs.rs` (cover cache), `workers.rs` (background jobs).
- `docs/` – notes per feature (listed in `CLAUDE.md`).

See [TODO.md](TODO.md) for the roadmap.

## Disclaimer
Not affiliated with Valve, Steam, SteamGridDB or Playnite. Game names and artwork shown in the app are fetched at
runtime and belong to their respective owners; none are included in this repository.

## License
[MIT](LICENSE)
