# Folder scanners

Emulator games have their own scanner (docs/emulators.md). ROMs the library starts count as known here too (`scanner::known`).

Find games in a folder and add them as custom entries (`core/src/scanner.rs`, UI `app/src/scan_ui.rs`).

## Scanners
- Saved in config (`scanners`, array of tables at the end of config.toml): name, folder, file types
  (comma separated, default `exe`), exclusions (one per line, `*`/`?`; a bare name matches any folder/file
  name, a pattern with `\` the path inside the scanned folder), platform (dropdown of library platforms) and
  tags (chips with suggestions) given to added games, and `ignored` folders.
- Tag rules (`tag_rules`, `Scanner::tags_for`): one per line, `word = Tag, Tag`; the word matches anywhere in the
  game folder's name (or a `*`/`?` pattern), e.g. `recomp = Recompilation`. Shown per row in the review.
- A tag typed in the Tags field without Enter is kept when you click Scan / Apply / Close.
- "Apply tags to added games": games whose exe is under the folder (not under a nested scanner's) get the
  scanner's tags plus rule tags matched on the exe's folders inside it (`Library::add_tags`, merges).
- No depth setting: each game folder is walked fully (safety stop `MAX_DEPTH` = 12, junk folders skipped).
- Top bar → "Scan folders" opens the list/editor; Scan runs `scanner::scan` on a thread.
- `gamut-cli scanfolder DIR [KNOWN]` prints what a default scanner finds (read-only, safe while Gamut runs);
  KNOWN is a file of library exe/install paths (one per line) to mark "[in library]".

## Finding games
- Each folder in the scanned folder is a game; loose matching files there are games too.
- Collections (`split`): a folder with no matching file at its top and several subfolders with files splits
  into one game per subfolder, recursively ("NEKOPARA Collection\Vol. 1"…). A single subfolder
  (`Game\Binaries\Win64`) stays one game named after the outer folder.
  Never splits when a subfolder is a part of one game (`PART_DIRS`: bin, build, extracted, lib, game, temp…),
  so recomp/dev folders stay one game. Hidden folders (`.venv`, `.git`) are skipped.
- Another scanner's folder inside this one (`nested_dirs`, e.g. `D:\Jocuri\VNs` under `D:\Jocuri`) is skipped,
  so each game is offered by one scanner only.
- Skipped: installers, redistributables, crash reporters, anti-cheat, updaters (`JUNK_FILES`) and folders like
  `_CommonRedist`, `Redist`, `DirectX`, `Engine`, `steamapps`, `llvm` (`JUNK_DIRS`).
- Main file (`rank`): named like the folder (+100, partial +40), shallower (−15 per level, so a root
  launcher stub beats `Binaries\Win64\*-Shipping.exe`), bigger (log size, up to +25), "launcher"/"config"/
  "settings" −20. The review lets you pick another.
- Already in the library: a candidate whose folder is a game's install folder or whose file is a game's exe
  is shown greyed (hidden by default). A known exe anywhere inside the folder counts too.

## Names (`clean_name`)
- Drops `[…]` always, `(…)` only when it holds tags/versions ("(GOG)", "(v1.2)", "(Win)") — "(The Final
  Cut)" stays.
- Store tags (GOG, repack, FitGirl…) anywhere; versions (`v1.5`, `1.2.7`, `Build 123`, `v1_1`); scene groups
  and "Setup" only when glued with a hyphen ("-CODEX"); language/platform words only at the end or glued
  ("…v1.13.ENG", "-pc") so "Minecraft for Windows" keeps "Windows".
- Run-together names: dots/underscores/hyphens become spaces; CamelCase splits only with 2+ humps
  ("HappyMemoriesISummonedAWhat", not "FlipWitch").

## Adding
- Ticked rows become custom games: exe, its folder as working dir, the scanner's platform/tags
  (`Library::add_scanned`, one transaction), then the usual pipeline fetches metadata and covers (docs/igdb.md).
- Unticked new games go to the scanner's `ignored` list (folder keys) and start unticked and hidden next time
  ("Show N skipped before"); ticking one later removes it from the list.
- After adding, the grid switches to Recently added with filters/search cleared, so the new games are on top.

## Startup scan
- Once per run, after the startup Steam scan and store syncs (`workers::scan_folders`, `scanner::auto_scan`), so Steam/GOG folders are already known.
- Every scanner without `manual` (dialog: "Scan when Gamut starts") adds what its review would show ticked: new, not in `ignored`, with a file; main file = the guess. `known` grows as it goes, so overlapping scanners don't add twice.
- Toast names the added games; they then get metadata and covers like any added game.
- Settings → Library → "Scan folders when Gamut starts" (`no_auto_scan`) turns it off for all.
- Dry run: `GAMUT_TEST_DB=<copy> GAMUT_TEST_CFG=<config.toml> cargo test -p gamut-core -- --ignored auto_scan_dry_run --nocapture`.
