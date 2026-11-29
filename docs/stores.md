# Stores (GOG, Epic, Ubisoft Connect, Xbox, PlayStation, …)

`core/src/stores/` (one file per store + `sync.rs`), `app/src/ui/stores.rs` (Settings → Stores, review dialog), `workers.rs` (`store_review`, `sync_store`, `watch_install`).

## Model
- Store games are custom rows with `store` = the store's name (Playnite's source name, e.g. "GOG"). The link lives in `store_links (store, store_id, game_id)`; `store_skipped` remembers games the user chose not to import. Both survive `salvage`; `delete` turns a game's links into skips, so removed games don't come back on the next sync ("Offer them again" does).
- Installed: `exe`/`args`/`work_dir` from the store, `install_dir` its folder. Not installed: `exe` = the store link (e.g. `goggalaxy://openGameView/<id>`), `installed = 0`; `Game::needs_install` makes Play read "Install". Install opens the link (a missing protocol handler gives "needs GOG Galaxy"), and `watch_install` checks `Store::installed` (local only) every minute for up to 3 h, then syncs the store once the game is there.
- A linked row's launch only changes while it isn't a working exe of the user's (empty, a link, or a missing file), so custom launch setups survive.
- Linked rows missing from a sync's scan go back to Install unless their exe still works (`sync::missing`).
- `StoreGame.open` overrides the store link per game; `playtime_min` only ever raises a row's playtime.

- Each store has its own busy state (`Workers::store_busy`). A review that's ready while another is open is read again once that one closes (`reviews_next`).
- Expired sign-ins (`Store::account(..).expired`): after a store's sync, an error toast (stays until dismissed) says to sign in again, once per run and on manual actions (`sign_in_expired`). Only stores kept in sync are checked in the background.

## Matching (`sync::plan`)
1. Linked before → follows the store.
2. Exact: an unlinked custom row whose exe/args contain the store link (`Store::launches`, e.g. Playnite's `openGameView/<id>`), or a row of this store whose Playnite `GameId` is the store id → linked. The second needs `Store::playnite_plugin` and Playnite's `games.db` in its default folder (`playnite::store_ids`), read only while some game and some row are still unlinked; if it can't be read (Playnite open, portable or gone), those rows are doubts by name.
3. Doubt: same name (`health::numeral_key`) or same folder as an unlinked custom PC row with no store or this one (never Steam, another store's or a console row: linking rewrites the row) → the user picks (same game / import / don't), never merged automatically.
4. New. `Planned.also` lists look-alikes on Steam, other stores or other editions (`health::loose_key`): unticked in the review, and left for it by syncs. For console games they include linked rows, and `Planned.twin` marks a second new game with the same name on that console: one game can have several ids (per region). Only `Planned::is_clear` games import on their own.

First import goes through the review dialog (Settings → Stores → Import games…), which turns on "Keep in sync" (`config.stores`). Synced on start, hourly and with Refresh after the Steam scan: links follow, new games without look-alikes import (only while the store's sync is on), the rest wait ("Review…").

## Store names and games on several stores
- `health::store` / `store_name` give the store to show and compare: "Origin" counts as "EA app", "Microsoft Store" as "Xbox" (rows keep their saved value).
- Owning a game on several stores is normal, not a Health issue. Settings → Stores → Choose copies… (`health::several_stores`, `several_window`) lists them: full names equal apart from edition words, visible copies with a store only. "Keep <store>" hides (never removes) the other stores' copies, per game or for all (asks first).

## GOG (`stores/gog.rs`)
- Owned: Galaxy's `C:\ProgramData\GOG.com\Galaxy\storage\galaxy-2.0.db`, read from a temp copy (with -wal/-shm). `LibraryReleases` ⨝ `ReleaseProperties` where `isDlc = 0 AND isVisibleInLibrary = 1` (drops DLCs, packs/bundles and duplicate editions, matching Playnite's list), title from `GamePieces` type `title`.
- Installed: `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\<id>` (`gameID`, `gameName`, `path`; `dependsOn` set = DLC, skipped). Launch: the primary `FileTask` in `<path>\goggame-<id>.info` (path, arguments, workingDir relative to the folder), else the registry `exe`.
- Launchers: a tracked exe that exits within 90 s (e.g. Cyberpunk's REDprelauncher) is followed by watching processes in the game's folder (up to 3 min to appear).
- Without Galaxy only registry-installed games are found. Uninstall uses the Windows uninstaller for the folder (GOG installers register one).

## Epic (`stores/epic.rs`)
- Follows Playnite's Epic plugin (same public launcher client). No local list of owned games exists, so owned games need a sign-in: the user opens `login_url()`, signs in and pastes the `authorizationCode` (or the whole JSON page). Without it only installed games are found. Signing in turns "Keep in sync" off and opens the review, so the newly visible games never import unasked. `/id/api/redirect` alone returns a null code without an Epic session, hence the `/id/login?redirectUrl=` wrapper (as Legendary does).
- `<data>\epic.json`: account, name and the DPAPI-encrypted refresh token. Each refresh rotates it, so `session` runs one at a time. Not in backups. Sign out deletes the file.
- Owned: library service pages (`nextCursor`), each item's catalog entry (cached for good in `epic-catalog.json` (each read also saves the owned DLC, see `docs/dlc.md`)), playtime in seconds by `artifactId` = app name. `is_game` uses Playnite's rules: `applications` only; no DLC (except `addons/launchable`), extras, plugins, Unreal assets (`ue`), or games the EA app / Ubisoft Connect manage.
- Installed: `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item`; incomplete installs, add-ons and plugins skipped. The store id is the `AppName`.
- Play: `com.epicgames.launcher://apps/<ns>%3A<item>%3A<app>?action=launch&silent=true`, timed by watching the install folder. Install: same link with `?action=install` (undocumented; Playnite opens `com.epicgames.launcher://store/library`, the fallback in `Store::open_uri`).
- A failed sync (offline, expired sign-in) changes nothing; only manual actions show the error, the rest log it. A refused refresh (HTTP 400–403) adds `expired: true` to `epic.json` and keeps the token; the next refresh that works clears it.

## Ubisoft Connect (`stores/ubisoft.rs`)
- No sign-in: everything comes from the client's files, which change only when it runs. Cache: `%LOCALAPPDATA%\Ubisoft Game Launcher\cache`, else the one in the client's folder (older versions; a stale copy can stay there).
- `configuration\configurations` (protobuf): field 1 = product (1 id, 2 install id, 3 YAML). `product` reads only the needed YAML keys, by indentation. Playnite's rules: needs `start_game`; no `third_party_platform` (Steam's copies etc.), `is_ulc` (rewards) or another product's `addons`. A name can be a key of `localizations.default`; placeholder keys without their text are never used as names.
- That file can also list games that aren't owned (Playnite doesn't check), so the id must be in `ownership\<account>` too, the newest file there: u32 + signature, u32 + body, field 1 = owned product (1 id). Never the unchecked list, or folders alone (they could be DLC or another id); only `installed`, which polls linked games, works without any list. The file's name is the account's id: never log it.
- Newer clients write only an encrypted `configurations.vdat` (reported for 13393, github.com/lutris/lutris/issues/6999; a Playnite add-on decrypts it with a key from the client's `store` folder that Windows protects for the user). Gamut doesn't decrypt it. Each scan saves the list as `<data>\ubisoft-games.json` (no account id or keys), used when the files can't be read or are older (`newest`), so installs are still followed; with neither, the scan fails. Settings says so when the `.vdat` exists (`encrypted`): new purchases aren't found.
- Steam comes first (`sync::steam_first`, after syncs and reviews): a linked copy is hidden when a visible Steam game has the same name (`numeral_key`, so other editions stay), unless it's the only installed one. Once per store id (`meta` key `steam_first:…`), so a copy shown again stays; ones ticked in the review stay too. Syncs neither import nor report new games that are on Steam (`leave_to_steam`); the review still lists them, unticked.
- Store id: the product id, also in links and Playnite's `GameId`, so imported rows (`uplay://launch/<id>/0`) match exactly.
- Installed: `HKLM\SOFTWARE\ubisoft\Launcher\Installs\<id>` (32-bit view first), `InstallDir` with forward slashes. The key can also be an owned game's install id. Skipped: folders under `steamapps`, products that aren't games, and a `uplay_install.state` that doesn't start with 0x0A (still installing, as GOG's Ubisoft plugin checks; no such file = installed). Installed games that aren't in the owned list are kept, as in Playnite.
- Play: `uplay://launch/<id>/0`, timed by watching the install folder. Install: `uplay://install/<id>` (Playnite's link). Uninstall: the Windows uninstaller for the folder, if there is one. DLC: `docs/dlc.md`; achievements: `docs/achievements.md`.
- No playtime: the local files had none. `settings\<account>` can hold recently played games with a time (github.com/UplayDB/Protobufs), but that list wasn't there; `ulcf` looks encrypted and was left alone. Ubisoft's service has it (GraphQL `playTime` by `space_id`, github.com/JosefNemec/PlayniteExtensions/issues/491), but needs a sign-in and unofficial requests. Never use the client's `user.dat` or `ConnectSecureStorage.dat`.
- Tested: the owned list and DLC against one PC's real cache; matching, the saved list and the Steam rule against a copied library. Installed games only with made-up data; Play, Install and Uninstall haven't been tried.

## Xbox / Microsoft Store (`stores/xbox.rs`)
- Installed games (found without an account): packages under `HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages` (`PackageRootFolder`) that have a `MicrosoftGame.config`. Older UWP games without that file are found only if the account's cached list has them. The highest version of a package wins.
- Store id: the package family name (`Name_publisherid`), the same across updates. Name: config `DefaultDisplayName`, else the manifest's; `ms-resource:` names are skipped. Comments are stripped before reading the XML.
- `install_dir` is the real folder behind the WindowsApps junction (`D:\Games\<game>\Content`), where the processes run, so playtime is timed there.
- Play: `shell:AppsFolder\<family>!<app id>` through explorer.exe (app id: the manifest's first `Application` not hidden by `AppListEntry="none"`), after checking the package is installed. A linked row's exe inside the package folder is replaced by this.
- Install: `ms-windows-store://pdp/?productid=<StoreId>`, or `?PFN=<family>` once the game is gone (`Store::open_uri`).
- Exact match: an AppsFolder launch, or a package folder of any version in `install_dir` (old Playnite rows); if a scanned copy matches too, it's a doubt.
- Ids ignore case (`Store::same_id`); the id already saved, or else the installed package's spelling, is kept.

### Xbox account (`stores/xbox_account.rs`, window in `app/src/signin.rs`)
- Same calls and client id as Playnite's plugin: Microsoft code → access/refresh tokens → Xbox user token → XSTS session → titlehub `titlehistory` (PC games with a package name) + userstats `MinutesPlayed` (missing for some accounts).
- Console games (`StoreGame.platform` set): titles for a console without a PC package; only types named like apps are left out. Games on both are PC games, unless Xbox gives no PC package (Playnite drops those). Id `CONSOLE_<titleId>`; platform: the oldest console in `devices` (newer ones run older games), named like Playnite's ("Microsoft Xbox 360"). Fields follow Playnite's code; they worked with a real account.
- Playtime: the one real account checked got minutes for most One and Series games, but none for Xbox 360 games.
- They match only rows of the same console (`sync::on_console`), ignoring its name at the end ("Banjo-Kazooie Xbox 360"), always as doubts. `follow` sets only store, playtime and a not-installed state for rows without an exe; never the launch, so emulator setups stay. `missing` skips them. Nothing starts or installs them, so Play is disabled.
- Syncs leave console games out until one was linked or imported in the review (`sync::consoles_wanted`; skipping them all isn't a yes), so the whole history never imports unasked.
- The list is *played* titles: not owned-but-never-started games or the Game Pass catalog. Some may no longer be in the Store or the subscription, so Install only opens their page.
- Why a window: device-code sign-in is refused for this client id, and the final page removes the code from the address (`removed=true`), so pasting isn't reliable. The code is taken from the navigation itself, which is cancelled.
- Window: `gamut.exe --signin xbox`, its own process (one winit event loop per process), started before the lock and the log. It prints `code:…`, `error:…` or an empty line (closed). It closes when its stdin closes, so it never outlives Gamut. Gamut exchanges the code.
- `<data>\xbox.json`: gamertag and the DPAPI-encrypted refresh token, which rotates (one refresh at a time); no token = expired. `<data>\xbox-games.json`: the last list read, used when the account can't be read so installed games still sync. Neither is in backups; sign out deletes both.
- `XErr` codes (no Xbox profile, country, child account) get their own messages; the code meanings aren't from Microsoft's docs.

## PlayStation (`stores/playstation.rs`)
- Every game is a console game (`console_id`): `follow` sets only store and playtime, nothing starts or installs it, and syncs add games only once one was linked. Without an account there's nothing to scan, so Import is disabled.
- Sign-in: the user signs in on playstation.com in their own browser, then pastes the NPSSO token (or the whole JSON) from `ca.account.sony.com/api/v1/ssocookie`, like Playnite's current plugin (PlayStation Library by XenorPLxx). No sign-in window: that plugin's users had captchas, connection errors and a locked account with embedded ones.
- NPSSO (only letters and digits, as it goes into a Cookie header) → `authorize` without following its redirect → the code in `Location` → access and refresh tokens, with the PlayStation App's client id. The NPSSO is never saved or logged. psn-api's docs say a sign-in lasts about two months.
- `<data>\playstation.json`: name, DPAPI-encrypted refresh token (one refresh at a time; a new one is saved if Sony sends it), `expired`, `problem`. Not in backups; sign out deletes it. Only HTTP 400–403 with Sony's own JSON error marks it expired (and keeps the token; a refresh that works clears it): not 429, outages or a firewall's 403 page. Sony answers a bad refresh token with `invalid_request`, so error names aren't checked.
- Purchased list (pre-orders left out): the website's GraphQL `getPurchasedGameList`, a saved query known by its hash; if Sony changes the query, the hash has to change too. Refusals come as HTTP 200 with a null list, so a missing list is an error. Sent with the app's token, as psn-api does (Playnite uses website cookies).
- Played list: `gamelist/v2` (`ps4_game`, `ps5_native_game`; not `pspc_game`), with `playDuration` ("PT12H3M4S"). Both are merged by title id (`CUSA…` = PS4, `PPSA…` = PS5), which is Playnite's `GameId`.
- PlayStation Plus (`StoreGame.subscription`): purchases say `membership` (or `subscriptionService`) `PS_PLUS`/`NONE`, played games `service` `ps_plus`/`none_purchased` (plain `none` doesn't say; field from psn-api's docs). A game counts as Plus if a list says so and none says bought. The purchased list is also read with `isActive: false`, as lapsed Plus games may only be there: it only marks Plus games, nothing is imported from it.
- The review's "Leave out PlayStation Plus games" (on unless `Config::psn_plus`; saved by Import, also used by syncs) leaves out new games and doubts (`Planned::can_leave_out`) and lists them. They aren't stored as skipped, so turning it off offers them again. Games already in the library still link and follow. While it's on and a list failed, syncs import nothing new. The log has each list's Plus count.
- If one list fails, the other is still used: `Account::problem` keeps why, shown in Settings and after a review. Only the purchased and played lists both failing fails the scan.
- PS3 and Vita: only purchased games, if Sony lists any. Playnite can also add games from trophy lists (optional); Gamut doesn't.
- Tested: Sony's refusal of a made-up NPSSO (`refuses_a_made_up_npsso`), the errors without a token, and matching against a copied library. The sign-in and import worked with a real account; PlayStation Plus detection hasn't been confirmed.

## Achievements
- GOG, Xbox and PlayStation: see `docs/achievements.md`.
