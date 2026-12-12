# Emulator scanner

Finds emulators and their games, and compares them with the library (`core/src/roms.rs`, UI `app/src/rom_ui.rs`:
top bar → Scan folders → Emulator games). Settings are `roms` in config.toml, apart from the folder scanners.

## Emulators
- `KINDS` is Gamut's own table: exe names (best first), usual games folders, how games are read, default arguments.
- **Find emulators** (`find_emulators`) looks `EMU_DEPTH` folders deep. The exe that most games use wins, then the best
  name, then the least deep one. Arguments come from what most of its games use (`learned_args`), else the table.
  Emulators already listed keep their settings. One without a games folder starts turned off.
- Arguments: `{rom}`, `{id}` (Vita title id), `{core}` (RetroArch: the platform's most used core, else the first of
  `CORES` that's installed; without one, new games are left out). The working folder is the exe's.
- Switch 2: Lichii first, then Eglantine, with `-f -g "{rom}"` (Lichii's documented options). `.nup` files
  and unpacked games (below).
- An emulator whose exe or games folder is missing, or whose arguments have no `{rom}`/`{id}`, is skipped and shown in red.

## Games
- Only names, headers and marker files are read, `DEPTH` folders deep. Updates and DLC are always left out:
  - Switch: the title id in `[…]` (ends in 000 with an even digit before = game, 800 = update, else DLC); files without
    one are skipped when the name says update or DLC, unless it has a `+` ("Game + Update"). Copies of one id are one game.
  - Switch 2 (`unpacked`): an unpacked game has `exefs\main`, `exefs\main.npdm` and, beside `exefs`, `romfs` (or a `.romfs` file in
    `exefs`), at its top, in `base` or in `updates\<version>`. `exefs\main` is what's started. The game's own comes first, then the
    newest whole update: Lichii's source (`loader/nup.cpp`) says an update without its base holds everything, while one
    on top of a base may hold only changes. Lichii doesn't merge an unpacked update's files when the base is started; to start
    an update instead, change the path in Edit game (it still counts as the same game). Nothing inside (`romfs` can have
    200,000 files) is searched. `game_size` counts the whole folder (`unpacked_folder`).
  - PS3, PS4, Vita: PARAM.SFO category (a PS4 folder named `<id>-…` is a patch or mods). Vita allows `gp` too.
  - Wii U: `00050000` only (`0005000e` = updates, `0005000c` = DLC); name from meta.xml. 3DS: no `.cia`.
  - Xbox 360: `default.xex` (nothing inside its folder), disc images, and packages whose content type is a game.
    Folders with `assets` and `builds` are recompilation projects, not ROMs.
- Dolphin: GameCube or Wii comes from the disc header (RVZ/WIA, GCZ, WBFS, ISO).
- Multi-disc games are one game, the first disc: only "(Disc N)", "(Disk N)" or "(CD N)" in parentheses counts, with the
  same text before it, file type and folder.

## Matching (`Index::state`)
- Known: an entry starts this file, another disc of it, or the same title id. A DLC entry isn't the game.
- **Fix**, only for the one entry that starts it:
  - it starts an update and the game is there: the path in its arguments is replaced;
  - GameCube/Wii isn't what the disc says: the platform changes. If the right platform has exactly one entry with that name,
    and it has nothing to start, that one gets the launch instead and the wrong copy is removed. Playtime, sessions,
    favorite and collections move (`Library::move_launch`). Not offered when the wrong copy has notes, tags, a score,
    a status (other than Not Played), actions, scripts, a save folder or its own HDR, display, Special K or ReShade setting.
- **Link**: exactly one entry has the name (`health::name_key`) and platform, and it's visible, not installed, has no exe
  and no store. Anything else with that name: new, marked "Same name in library" and unticked.
- `roms::apply` checks every entry again and skips what changed since the scan.
- Unticked new games go to `ignored`; fixes and links are offered again.
- A Playnite re-import brings removed copies back (they match on `playnite_id`) and can undo links and fixes.

## Startup
- Off until a review was finished and "Add new games when Gamut starts" is ticked; Settings' startup scan switch applies too.
  Adds only new games that aren't ignored and have no namesake. Never fixes or links.

## Testing
`GAMUT_TEST_DB=<copy of library.db> GAMUT_TEST_DIR=<emulators> cargo test -p gamut-core -- --ignored rom_scan_dry_run --nocapture`
prints what a review would show. With `GAMUT_TEST_APPLY=1` it also applies it all **to that copy** and checks that a second scan
finds nothing left.
- Fixes that remove an entry are never pre-ticked; `roms::removable` also refuses entries with links, a manual, a sorting name, a DLSS choice or hidden.
