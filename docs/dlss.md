# DLSS files

Code: `core/src/dlss.rs` (scan, versions, swap, restore, download, driver override), `app/src/dlss_ui.rs` (worker jobs, game page card, Settings → DLSS). Replaces DLSS Swapper for DLSS (`nvngx_dlss.dll`), Ray Reconstruction (`nvngx_dlssd.dll`) and Frame Generation (`nvngx_dlssg.dll`).

## Source
- The newest release of NVIDIA's DLSS SDK on GitHub (`api.github.com/repos/NVIDIA/DLSS/releases/latest`), the three DLLs from `lib/Windows_x86_64/rel` at that tag (~115 MB), into `<data>\dlss\` with `version.txt`. Staged in `dlss.new`, swapped in only when all three pass.
- Each must be signed by "NVIDIA Corporation" with a chain Windows trusts (`signer::of(..).trusted`); anything else stops the download.
- Settings → DLSS looks up the newest release at most hourly and offers it. Updating a game downloads first when there's a newer release or nothing yet. Before a launch only what's downloaded is used.

## Finding files
- `dlss::scan`: the game's folders (`procs::game_dirs`), 8 levels down (engines keep them in plugin folders). Version from each file's version resource. Takes 0.1–0.5 s per game; done on a thread, once per game and session on its page, or for the whole library from Settings.

## Updating
- A file is replaced when the downloaded one of its kind is newer. Never downgraded; first-generation DLSS (1.x) is left alone (newer files don't work there).
- Backups next to the file: `<dll>.gamut-backup` holds the game's own file, `<dll>.gamut` the version Gamut put there (so a game update, which replaces the file, is told apart from Gamut's copy). DLSS Swapper's `<dll>.dlsss` counts as the game's own file when Gamut hasn't touched it. The marker is written before the swap; a `.gamut-backup` with no marker is never overwritten.
- Swap: copy to `<dll>.gamut-new`, back up when the file there is the game's own, rename over (fails cleanly when in use or read-only: logged and skipped).
- Restore: puts `.gamut-backup` (else `.dlsss`) back, removes the marker, and sets the game to "Keep the game's own" (`games.dlss = 0`). When the game updated the file since, the stale backup is deleted and the game's file stays.
- Before launch (`dlss_ui::before_launch`, before ReShade): when Settings → DLSS "before a game starts" is on or the game is set to "Update before each start"; a toast lists what changed.
- Skipped: games set to "Keep the game's own" (Edit → Launch, or the page card), and with "Skip games with EasyAntiCheat or BattlEye" on, games with those files within 4 levels.

## Driver override
- NVIDIA's driver (NVIDIA app → DLSS Override, or Profile Inspector) can load its own newest copy instead of the game's. Read-only through NvAPI's DRS functions (`nvapi64.dll`, `nvapi_QueryInterface`): the game exe's profile, else the global one. Settings `0x10E41E01` (DLSS), `0x10E41E02` (RR), `0x10E41E03` (FG) = 1 means on; presets `0x10E41DF3` / `0x10E41DF7` (`0xFFFFFF` = recommended). The setting's location says whether it's the game's profile or global.
- The driver's own version: `ProgramData\NVIDIA\NGX\models\nvngx_config.txt`, `app_E658700` in the `[dlss]`, `[dlssd]`, `[dlssg]` sections.
- Shown on the game's card ("3.7.10 → driver 310.9.16") and in Settings.

## Testing
- Unit tests: version parsing, update/downgrade/DLSS 1 rules, backup and restore plans (Gamut's, DLSS Swapper's, game updates), a swap in a temp folder, the driver's config file and presets.
- Read-only on real data: `GAMUT_DIR=<game folder> cargo test -p gamut-core --lib -- --ignored scan_folder --nocapture`, `GAMUT_EXE=<exe> ... driver_profile`.
