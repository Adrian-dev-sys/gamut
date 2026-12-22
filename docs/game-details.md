# Game details: extra fields, actions, scripts, HowLongToBeat, saves

Columns on `games` (added in `db.rs` `ADDED_COLS`): `sort_name`, `user_score`, `notes`, `links` (JSON `[Link]`), `actions` (JSON `[PlayAction]`), `script_before`, `script_after`, `install_size` (bytes), `save_dir`, `display` (JSON `display::DisplayMode`), `manual`, `age_rating`, `region`, `features` (the last three comma-separated text, shown under Details). Icons are files at `Paths::icon(id)` (`icons/<id>.img`), no column.

## Boxes under Play
- `theme::tile` boxes (`details::tiles`) are painted at their exact size, so the row wraps. A dot colors Status, Completion (`theme::completion_color`; always shown: `Game::status()`, so "Played" for a played game without a status, else "Not set") and HDR. Completion's box is also tinted in its dot's color, unless that's gray.
- "HDR on launch" is `auto_hdr`, shown for games that can be started here. "No" means Gamut leaves Windows HDR alone, not that the game has no HDR.

## Colors
- The page gets the cover's main color (`docs/themes.md`). `tint::banner_fade`: the banner's art is drawn 1.3 times as tall as the banner, so it fades out behind the header into the same color (from `FADE_FROM` down, so most of the art stays clear; making it taller instead would crop its sides), which fades into `BG` over the next 800 px. Both fades are eased, with fine grain on top.
- Play goes from accent to accent 2 and Running is green (`tint::main_button`, still an egui button), darkened for white text.
- Scores are badges: green from 75, yellow from 50, red below. The achievement bar is a gradient, gold when complete.

## Layout
- `ui/details.rs`: the boxes, the info cards (`side`) and the column widths (`columns`): info on the left, at least 260 px wide, and the tab's content next to it. With less than 360 px left for the content, the info goes below it.
- Everything sits on `BG` (popup and list mode), in `theme::card`s. Achievements are `theme::item`s outside a card, unlocked ones lighter; DLC are lighter boxes inside one. Inside a card, use `well()` or `CARD_HI`: `CARD` wouldn't show.

## Edit game popup (`editor.rs`)
- Save writes only the fields edited since the popup opened onto a fresh read, so a sync or scrape meanwhile isn't undone.
- Also Add game. Same layers as the game page, but plain (see themes.md), not in the cover's colors; only the header (`tint::brand`) and the main buttons have a gradient. The header (small cover, name, completion, scores as typed) and the Save bar stay in place; only the tab scrolls.
- Each group of fields is a `theme::card`. Draw text fields and dropdowns inside `field_ui` (`field`, `text`, `short`, `combo`). It isn't a `ui.scope`: those don't wrap, so fields would push the popup wider. Dropdowns are truncated for the same reason. Widths that depend on text go through `scaled`.
- The header's cover is loaded by the popup itself: `small_thumbs` changes size with the page behind it.
- `every_tab_fits` draws every tab at several window sizes; nothing may make the popup wider.

### Tabs
- **General**: the "Fill from" tools, Details, Progress & scores, Genres & tags, Description. Sorting name (grid "Name" sort and its tiebreaks use it; cleared when equal to the name), Your score.
- **Launch**: install folder (custom games only; Steam keeps its own), size (Steam fills it from the manifest's `SizeOnDisk`; other installed games are measured in the background after each Steam scan, `workers::sizes`; "Recalculate" redoes one), save folder (Browse or "Find" on PCGamingWiki).
- **Actions & scripts**: extra actions (name, path, args, working folder, "Counts as playing", "Use for Play button"); PowerShell before/after scripts.
- **Links & notes**: own links (shown after the automatic ones), notes (shown above the description).
- **Media**: icon (png/ico/jpg/webp copied in on Save, or "Search online…": the art picker in Icon mode, SteamGridDB icons plus Steam's cached client icon).

## Folders
- `Game::folder()`: install folder, else the ROM's folder (first quoted absolute path in the arguments), else the exe's. Used by Open install folder, `{{p|game}}` save paths and scripts.
- `game_size` (lib.rs): a ROM in a folder shared with other games (`shared_folders`) counts only its own files (`Name.*`, `Name (Track n).*`); otherwise the ROM's folder (PS3 `PS3_GAME\USRDIR` and Wii U `code` climb to the game root) or the install folder. An emulator's own folder is never measured. Launcher links (GOG Galaxy, Ubisoft) get no size.

## Launching
- Extra actions appear in the More / right-click menu. "Counts as playing" goes through `Workers::play` with `Game::with_action` (time tracked, Special K/ReShade/HDR, scripts); otherwise the file is just opened. A tracked action is refused while the game runs.
- "Use for Play button" (`PlayAction::default`, one per game; `Game::default_action`): Play, gamut:// links and Apollo start that action, always through `Workers::play_action` (tracked), without the disc question. It makes a game without an exe playable, and one that isn't installed isn't sent to its store. The action's `install_dir` falls back to the game's exe folder, so a wrapper elsewhere (Locale Emulator) still tracks the game; ReShade goes to the game, not such a wrapper (`reshade::target`).
- `scripts::before` runs `powershell -NoProfile -ExecutionPolicy Bypass -Command`, hidden, waited for up to 2 minutes; a failure is a toast and the game still starts. `scripts::After` runs on drop, i.e. when tracking sees the game exit. Env: `GAMUT_GAME_NAME`, `GAMUT_GAME_DIR`, `GAMUT_GAME_EXE`.
- Settings → General → "Scripts for every game" (`script_before_all`/`script_after_all` in config): every game's before-script runs first and shares the 2-minute limit with the game's (if it runs late, the game's own still starts); after the game exits its own after-script runs, then every game's, one after the other on a thread. Not for Install clicks (game not installed).
- Manual: a web link or a document file (`Game::manual_target`: http(s), or an absolute existing file with a document extension, never a program). The "Manual" chip on the details page and More → "Open manual" check it only on click (a file on a sleeping drive mustn't stall drawing); a bad one is a toast.

## Display mode (`core/src/display.rs`)
- Launch tab "Display": screen, resolution, refresh rate (0 = keep). Applied before launch with `ChangeDisplaySettingsExW(CDS_FULLSCREEN)` (temporary; Windows undoes it if Gamut dies), restored on exit by resetting to the registry mode. Skipped while another game holds a change. Shown in the details Install card.
- Playnite's Display Helper stores it as features `[RC] WxH`, `[RC] NHz`, `[RC] Display: \.\DISPLAYn`; read by the import and "Links, notes and more".

## HowLongToBeat (`core/src/hltb.rs`)
- Unofficial API: the search path is found in the site's `/_next/static/chunks/*.js` (a `fetch("/api/…", {method: "POST"})`), cached per session once found (the `api/s` fallback isn't cached, so one timeout doesn't stick). `GET <path>/init?t=<ms>` gives a token, reused for 5 minutes (a bad token gets 403; on any HTTP error the token is dropped and the search tried once more) (`x-auth-token`; a key/val pair, if present, goes in headers and body). POST the search JSON with a browser User-Agent and Referer/Origin. Times are seconds.
- Matching is strict (`scrape::same_game` on the name, its port variants, or the HLTB aliases). Not found is cached as id 0.
- Cache table `hltb`; fetched lazily when a game is opened, refreshed after 60 days (14 for not found). Shown in the details column; the HowLongToBeat link goes to the game's page once matched.
- Bulk fill-in (`Workers::hltb_bulk`): once per run, 60 s after the games load, every shown game with no `hltb` row is looked up, one at a time (1.2 s gap per request), installed and recently played first. Pauses while a game runs; skips a game the page is looking up (`hltb_busy`); stops for the run on 403/429 (`hltb::is_blocked`) or 3 failures in a row, and resumes at the next start. Stale rows are refreshed by the game page only.
- Tools → "What to play?" (`ui/play_pick.rs`): length buckets by main story (else main+extras or completionist), Not finished (not Beaten/Completed/Abandoned) / Never played / Any, Installed only; games without a time count for any length unless unticked. Three random picks as covers side by side (the grid's thumbnails; a game without one shows its name on a plain tile), each with its name, length and Play; clicking the cover shows the game. Shuffle draws again.
- `gamut-cli hltb NAME` checks it.

## Save folders (`core/src/pcgw.rs`)
- Page: Steam games by `api/appid.php?appid=` redirect, others by name. Cargo queries aren't allowed for anonymous clients; `action=parse&prop=wikitext` is.
- Reads `{{Game data/saves|Windows|…}}` (then `Steam` cloud) entries, expands `{{p|…}}` (game, steam, appdata, localappdata, userprofile\Documents with OneDrive fallback, uid as `*`), drops file patterns, picks the newest match for wildcards, keeps the first folder that exists.
- "Open save folder" uses `save_dir` if it exists, else looks it up, stores and opens it. `gamut-cli saves NAME [APPID]` checks it.

## Playnite
- Import reads SortingName, Notes, UserScore, InstallSize, Links, Icon (.ico decodes too), Manual, AgeRatingIds (`ageratings.db`), RegionIds (`regions.db`), Features (without the helper plugins' `[SK]`/`[RC]`/`#…` markers), every GameAction except the first play action, and Display Helper's `[RC]` features. Settings → Playnite → "Links, notes and more" fills these for already imported games, only where Gamut has none (`Library::import_extras`). Playnite must be closed (its files are locked). PreScript/PostScript are not imported: they use Playnite's runspace (`$Game`, `$PlayniteApi`) and would fail in plain PowerShell.

## Uninstall
`core/src/uninstall.rs`, `app/src/ui/uninstall.rs`. Menu item for installed Steam games and non-emulator games whose folder exists.
- Steam: `steam://uninstall/<appid>` (digits only); Steam confirms.
- Others: the Windows Uninstall key (HKCU, HKLM 64/32) whose `InstallLocation`, or the `UninstallString` exe's folder, is exactly the game's folder (no prefix matches: a folder like `D:\Games` would hit every app in it). Not offered when the game has no install folder and its exe is shared with other games (emulator/launcher). Gamut shows the command and confirms, then runs it via `cmd /C start "" "<exe>" args` (exe quoted: unquoted `C:\Program Files\…` strings are common) (ShellExecute, so UAC prompts work). Optional: remove from the library too. None found → error toast.
- Refresh metadata asks first for one game too (it replaces edited details). Edit → Save writes only the play stat that was edited; a picked cover file is stored on a worker; a failed icon copy doesn't stop the rest. A fill from another source drops an earlier IGDB pick.
