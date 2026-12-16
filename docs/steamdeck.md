# Steam Deck sessions

Play on the Steam Deck comes from [Gamut Recorder](https://github.com/Adrian-dev-sys/gamut-recorder), a Decky Loader plugin (its README has the API). Code: `core/src/deck.rs`, `app/src/ui/deck.rs` (Settings → Stores → Steam Deck card, review window), `workers.rs` (`deck_sync`, `deck_connect`, `deck_art`, `deck_pull`).

## Connection
- `Config::deck`: address, pairing code (DPAPI like the API keys), the recorder's device id and host name. Connect checks `/v1/info` and saves them at once (no Save).
- Plain HTTP with its own `ureq` agent (the shared one is HTTPS-only), only to home-network addresses (`deck::local`: private/link-local IPs, `.local`, bare host names).
- Pulled a minute after start, every 10 minutes and with Sync now. Background failures (Deck asleep) are only logged.
- A Deck at a new address (DHCP): `<name>.local`, then every /24 the PC is on is probed on port 47615 and the one whose `/v1/info` has the same device id wins; the new address is saved.

## Import
- `deck_sessions` keeps every Deck session (uid = the recorder's uuid, or `pt-<app>-<start>` for PlayTime history) with its app's key, platform and command line. `meta deck_seq:<device>` is the last recorder `seq` imported; `deck_playtime:<device>` marks PlayTime's history (the Deck's sessions before the recorder started) as imported.
- Keys (`deck::ident`), stable when a shortcut is re-created: `steam:<appid>`, `rom:<system>/<file or folder>` (EmuDeck's `/Emulation/roms/<system>/`, platform from the system folder), `vita:<title id>` (Vita3K), `exe:<path>`, else `name:<numeral key>`. PlayTime sessions get the shortcut's current exe/launch from `/v1/apps` when it still exists.
- Links reuse `store_links`/`store_skipped` with store "Steam Deck" (delete turns a link into a skip; `move_launch` moves them).

## First import
Until meta `deck_approved` is set, pulls only fill `deck_sessions`: nothing is linked, applied or reviewed. Connect and manual pulls open a preview (`deck::preview`, the same `plan` as `resolve` without writes): the apps that link on their own with their minutes (custom games: added to playtime; Steam games: replace scan sessions), and how many are left to review. Import (`deck::approve`) sets the meta key and applies it, then opens the review. Later pulls apply on their own.

## Matching (`deck::find`, `resolve`)
Linked → applied. Ignored → nothing. Certain → linked on its own: the Steam game with that app id; the one custom game whose ROM path has the same file/folder stem (same or unknown platform); Vita title id in its args; same exe file and folder; the only same-name game on the same platform; a `name:` app named like an app already linked (an old shortcut of a game). Otherwise a suggestion (same name elsewhere, or `loose_key`) or nothing, for the review. `deck::is_tool` marks emulators started alone, streaming apps (Moonlight, chiaki, GeForce NOW, …) and Steam tools: suggested Ignore.

Review (Settings → Stores → Steam Deck → Review N games): per app Same as …, Same as another game… (search), Add as a new game, Ignore, Decide later. New games are custom rows with store "Steam Deck", not installed, no exe (Play is disabled, Health skips them), platform from the ROM folder or PC; a Steam app gets its app id as `source_id`. Their cover and banner come from the shortcut's custom grid art (`/v1/art`), else the usual lookups.

## Sessions
- Kind 4 (`deck::KIND`), labelled "Steam Deck" in a game's sessions. Replay's "recording began" ignores them (PlayTime history is old), so it doesn't switch estimates off.
- Custom games: the Deck's minutes are added to `playtime_min` (`last_played` raised). Undone when relinked or ignored.
- Steam games keep Steam's total. A Deck session takes its minutes off the game's Steam scan sessions (kind 1) dated from an hour before it to 3 days after (offline play reaches Steam late); minutes not found yet are `covered` later: `sync_steam_running` subtracts uncovered Deck minutes (sessions ended in the last 3 days) from the growth before logging it. Relinking gives taken minutes back as a Steam session.

## Where it shows
- Statistics → Activity: All devices / PC / Steam Deck (only when there are Deck sessions); the day-by-day calendar stays all devices. Replay: an "On the Steam Deck" card (hours, share of the year, sessions, days, top games); a year with only Deck play says so in its notes.
- Library Filters: "Steam Deck" (games with kind-4 sessions; `Game::on_deck`, filled by `Library::all`/`get`, not stored). Collections can use it.

## Screenshots
Non-Steam apps only (Steam games' shots reach the PC's Steam folder another way, e.g. Syncthing). After each pull once imported, `deck::pull_shots` lists `/v1/shots` (recorder 0.2+, older ones are skipped) and copies those of apps linked to a game (folder = the shortcut's app id & 0xFFFFFF, as Steam names it; the full id is accepted too) into `Pictures\Gamut\<folder_name>` as `YYYY-MM-DD HH-MM-SS Deck N.jpg`, dated by the Deck file's time. `deck_shots` remembers what was copied, so a deleted one isn't fetched again. Unlinked app ids are logged at debug.
- Review rows merge same-name apps only when their platforms agree (or one is unknown). Merging duplicate games (`move_launch`) unlinks the copy's Deck apps and links them to the kept game, so its Steam/custom rules apply.
- PlayTime history that can't be read (recorder answers 503) is tried again next pull; Deck-only games' shortcut art is fetched on pulls until the Deck has answered for it (meta `deck_art:<id>`).
- The first import is approved without a preview only when a pull worked and found no sessions.
