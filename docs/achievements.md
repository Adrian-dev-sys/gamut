# Achievements

Per-game achievements on the details page, cached in the library DB. Steam games use the Steam Web API; custom (emulated) games use RetroAchievements, and games linked to GOG, Xbox or PlayStation use that store.

## Storage (`core/src/db.rs`)
- `achievements(game_id, key, ord, name, description, icon, icon_locked, hidden, unlocked, percent, points, trophy)`; `unlocked` is a unix time, 0 = locked, 1 = unlocked at an unknown time. `points` is RetroAchievements only (the tab adds them up as RA points); `trophy` is a PlayStation grade.
- `achievement_state(game_id, fetched, schema_at, total, unlocked, error, stamp)`: one row per fetched game; `stamp` is for stores. `total = 0` means "no achievements"; `error = 'private'` means Steam refused.
- Both are a cache: `delete` clears them with the game (ids get reused); a DB salvage copies them for recovered games.

## Steam (`core/src/achievements.rs`)
- `GetPlayerAchievements` (key + SteamID, `l=english`) gives unlocks plus names/descriptions. 400 = the game has no stats → `Fetched::None`.
- 403 "Profile is not public" comes back both for a private profile and for a game the account doesn't own, so one 403 only marks that game.
- `full` fetches add `GetSchemaForGame` (icons, hidden flag, order) and `GetGlobalAchievementPercentagesForApp` (rarity; `percent` is a string). The rarity list lags behind achievements a game update adds; those (and hidden ones' descriptions) come from `IPlayerService/GetGameAchievements` (`player_percent_unlocked`). DB v7 re-reads lists where only some have rarity.
  The schema's icon addresses (`steamcdn-a…/steamcommunity/public/images/apps/<app>/<hash>.jpg`) 404 for newer icons, which are only at `shared.akamai.steamstatic.com/community_assets/images/apps/…`: a 403/404 retries there (`http::steam_image_alt`, used by `web.rs` and the unlock popup).
- Neither of Steam's lists has hidden achievements' descriptions, even unlocked ones. When any are missing, `IPlayerService/GetGameAchievements` (no key, `localized_desc`) fills them in, also for local games. If that fails, descriptions saved before stay. Library version 6 made lists without them due once.
- Live: `SteamUnlockWatch` (`workers.rs`) checks the Steam games run since Gamut started (kept after a helper such as DSX's takes Steam's running-app spot): each one's `appcache\stats\UserGameStats_<account>_<appid>.bin` each 2 s (only the configured SteamID's file). Steam writes it at the unlock; `AchievementTimes` (stat, bit → time) plus the schema's `bits` names give the unlocks (`steam_stats::unlocks`), saved with `add_unlocks` and sent to PhoneBox. Only the last day's count. Every Web API fetch adds them again, as the API can lag. No Gamut popup: Steam shows its own.
- Error messages never include the URL (it carries the API key).

## RetroAchievements (`core/src/retro.rs`)
- Settings: `ra_user` + `ra_api_key`. Auth is `y=<key>`; `u=` is the user whose progress is read. Errors never include the URL.
- `games.ra_id`: NULL = not looked up, `-1` = platform not on RA (section hidden), `0` = not found (section offers "Pick the game…"), `>0` = RA game id. Editing a game's platform (or the name of an unmatched game) resets it to NULL.
- Lookup: `API_GetConsoleIDs` and `API_GetGameList` (f=1) are cached as JSON in the `ra` folder of the data dir for a week. Platform → system via `console_for` (Playnite names, aliases, maker prefix stripped; comma lists tried in order). Title match is exact on `title_key` (no tags in ()/[], articles, accents, punctuation); RA `~Hack~`/`~Homebrew~` and `[Subset …]` entries are skipped; ` | ` alternative titles count.
- The picker dialog lets the user choose the RA game by hand; a different game drops the cached list.
- `API_GetGameInfoAndUserProgress`: `Achievements` is an object keyed by id (or `[]` when empty). Unlock = `DateEarnedHardcore` else `DateEarned` (UTC). Rarity = NumAwarded / NumDistinctPlayers. Badges: `media.retroachievements.org/Badge/<BadgeName>.png`, locked `<BadgeName>_lock.png`.
- No ROM hashing yet; that would replace title matching for exact ids.

## Local (`core/src/local_ach.rs`)
- Custom games on PC (or no platform) whose unlocks a Steam emulator keeps on disk: `%APPDATA%\GSE Saves` / `Goldberg SteamEmu Saves` (`<appid>\achievements.json`), `%PUBLIC%\Documents\Steam\CODEX|RUNE` and `%APPDATA%\Steam\CODEX` (`achievements.ini`), `%PUBLIC%\Documents\OnlineFix` (`Stats\Achievements.ini`). Files for one appid are merged; ini sections other than `[SteamAchievements]` with `Achieved=1`/`true` count.
- Appid: the game's Steam id, a `steam_appid.txt` (or `steam_settings\steam_appid.txt`) in its folder, else the store name of an appid folder (`same_game` on the name variants). Store names are cached in `<data>\local-ach.json`. Duplicates all get the list.
- The list, names, icons and rarity come from `GetSchemaForGame` (Steam key needed, ownership not), the unlocks from the files (keys case-insensitive). Checked before RetroAchievements.
- Popup: one thread (`UnlockWatch`) checks every unlock file's mtime each 2 s and looks for new ones each 10 s, so games not started from Gamut and a game's first unlock (which creates its file) count too. A new file's game is found then. Only unlocks from the last day (or undated) pop up, at most 3 at once (`local_ach::fresh`), so restored saves stay quiet; seen keys are never forgotten. It also refreshes the game's list, even with popups off. Names not in the cache come from Steam's schema.
- The card (`app/src/popup.rs`, shared with screenshots, which get a smaller one) is a topmost, click-through, no-focus layered window drawn in code: icon scaled to its exact size (Steam's can be only 64 px), glow, rarity, description, game and progress. It slides in at the top right of the foreground window's monitor for 7 s (screenshots 5 s), queued, with a chime made in code (`sound.rs`). Not visible over exclusive fullscreen. Never pass empty text to `DrawTextW` (it crashes). `GAMUT_POPUP_DIR=<dir> cargo test -p gamut save_pictures -- --ignored` saves pictures of it. Settings: `no_ach_popup`, `no_ach_sound`, Preview.
- The worker keeps `Workers::local_ach` (game id → appid), rebuilt at start and when the sweep resumes after a scan. `gamut-cli local-ach` prints the matches and counts.

## Stores (`core/src/stores/achievements.rs`)
- Which games: `store_achievement_games`: custom rows in `store_links` for GOG, Xbox, PlayStation or the EA App. Local emulator files and a RetroAchievements match (`ra_id > 0`) come first; otherwise they're never looked up on RA. One store per game, its own first. With several ids there (editions, regions), the list with the most unlocks is kept; they aren't merged, as the same achievements would count twice.
- `Reader` is one session: `stamps` gives a text per game that changes with new unlocks, `fetch` reads one game's full list. `Fetched::None` only when the store clearly says there are none; anything missing or partial is an error, so cached lists stay. A store that had a list for that store id and now sends none is an error too.
- Own worker thread (`spawn_store_achievements`): 45 s after start and every 6 h (30 min when offline), each signed-in store's stamps are read once and only changed games are fetched. Playtime doesn't matter (Xbox 360 has none). Opening a game (over 6 h old) and game exits go first. New links or sign-ins start a pass early. Signed-out and expired stores are skipped without saving an error; only opening a game saves one.
- Failures (`trouble`): offline, HTTP 401 or 429, a session that can't be opened, or 5 × HTTP 403/5xx in a row stop that store until the next pass and drop its session. Anything else only skips that game and keeps the session. Failed games go last in the next pass.
- The saved stamp includes the store ids and is always older than the list, so nothing in between is missed. Sessions are reused for up to 10 minutes, never across accounts.
- Rarity and names only update when a game is fetched again.
- GOG: all from a copy of Galaxy's database (`Achievements`, `LocalizedAchievements`, `UserAchievements`; `myAchievementsCount` tells "none" from "not loaded"), so it's as new as Galaxy's last sync. English names first, then untranslated ones, then any language. `unlockTime` is text (UTC) or unix. Checked against a real database, but one without unlocks.
- Xbox: title history with the `achievement` decoration gives the title id and stamp (unlocked count, gamerscore, last played). One, Series and PC: contract version 2. 360: version 1, `titleachievements` (all) plus `achievements` (unlocked). The kind the title's console suggests is tried first, then the other. No rarity. Icons from the image service are scaled down (`w=128`). Only games the account has played.
- PlayStation: `users/me/titles/trophyTitles?npTitleIds=` (5 at a time) gives each title's sets, their `npServiceName` and the stamp (last update and earned counts). Each set needs its trophies and the account's progress; a trophy without progress is an error. Keys are `<set>:<trophy id>`, as a title can have several sets. A PS4 and a PS5 game that share a set each count it.
- EA App: `achievements(offerId, playerPsd)`, as in PlayniteAchievements; `psd` comes from `me.player`. There's nothing cheaper to compare, so `stamps` reads every list (its stamp: unlocked/total and the latest unlock) and `fetch` reads again (a kept list could be from before an unlock). A game EA refuses is skipped and logged. Keys are `<set>:<id>`; `awardCount` above 0 means unlocked, null locked. No icons, rarity or points. Anything unexpected is an error. Reading lists worked with a real account (checked in the log only).
- Xbox and PlayStation worked with a real account. The log has one line per store and pass with counts.
- Ubisoft Connect: not supported yet, as there were no unlocks to check a reader against. Lists are public: `https://static3.cdn.ubi.com/orbit/uplay_launcher_3_0/assets/<achievements>` (the YAML's `uplay: achievements`, with its `.zip` if it has one) is a zip with `<lang>_loc.txt` (id, name and description, split by tabs) and `<id>.png`; three were checked. Unlocks are said to be in `%LOCALAPPDATA%\Ubisoft Game Launcher\spool\<account>\<product id>.spool` (protobuf `Spool` in github.com/UplayDB/Protobufs; reader: github.com/Shirowwww/Achievement-Watcher-Next). It may lack unlocks made elsewhere. Never show a list without its spool file: everything would look locked.
- Epic: not supported. Its achievement server answers Gamut with a CAPTCHA check; only a request with the launcher's User-Agent isn't asked. Gamut won't change its User-Agent to get past a bot check.

## When it fetches (`app/src/workers.rs`, one thread)
- Opening a game's details: when never fetched or older than 6 h (RA: also when not looked up yet). Errors from these show in the section.
- 15 s after a launched game exits (Steam games are watched via the registry's RunningAppID; custom games via their process).
- Background sweep (`achievements_due`), one game at a time, 30 s after start and after each rescan: played Steam games never fetched or played since; custom games with a platform that were never looked up on RA, and matched ones that were played and never fetched or played since. A source without credentials is skipped.
- Refreshes fetch unlocks only; names, icons and rarity are re-fetched weekly or when the cached list doesn't match.
- 8 refusals in a row pause the sweep (private profile) until settings are saved.
- Only `Source::Steam` games get Steam achievements; a custom entry matched to a Steam appid (e.g. a console copy) doesn't.

CLI: `gamut-cli --data <dir> achievements APPID` prints what Steam returns, without saving.

Locked icons are drawn in greyscale, also the stores' own locked ones: `gray+<url>` goes to a texture loader (`app/src/gray.rs`), since egui can only tint.

## Achievements tab (`app/src/ach_tab.rs`)
- Reads only the cache: `achievement_progress` (one `Progress` per game) and `unlocked_achievements` (latest / rarest). Hidden games are left out; clicking an achievement or a game opens the game on its Achievements tab.
- Everything shown is worked out in `Overview::build`; the game list again when a filter or the sort changes. Drawing only reads the results. Library, game and achievement changes mark it dirty; it rereads at most every 3 s and keeps the `View` (tab, search, filters, sort). Leaving the tab resets it.
- **Overview**: tiles, latest and rarest unlocks, almost finished games (60%+), latest perfect games, started games by completion, unlocks by rarity, unlocks by store, PlayStation trophies and RA points (only if there are any). Unlocks over time are in Statistics.
- **Games**: search, status, store, ten sorts in both directions. Games without a value (no rarity, unknown date, never played, nothing left) go last in both. Each card also shows what it's sorted by.
- Percentages are rounded down, so only perfect games show 100%; started ones show at least 1%.
- Unlocks at an unknown time (1) don't count as recent. Rarity counts only achievements with a `percent` (Xbox and the EA App have none); 0 shows as "under 0.1%".
- A game whose achievements have points counts as RetroAchievements; others go by `health::store`, or "Other".
- Tiles, cards, charts and rankings are shared with `stats_tab.rs`, and both have the same plain look without a tint (see themes.md).

## Details page and Settings
- The game page has About / Achievements tabs (the choice sticks while browsing games); the header tile shows the count.
- Settings shows a live Status line per key (`app/src/keycheck.rs` + `core/src/status.rs`): checked on open and 1 s after an edit. Steam: GetPlayerSummaries (persona, profile visibility); SteamGridDB: an autocomplete call; RA: API_GetUserProfile (`TotalSoftcorePoints`; `TotalPoints` is hardcore only). `gamut-cli status` runs the same checks.
- RA systems with no achievement sets yet (empty game list: Wii U, 3DS, PS3) count as unsupported; a "Version" suffix is optional when matching titles.
