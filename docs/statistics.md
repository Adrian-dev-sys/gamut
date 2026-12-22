# Statistics

Statistics tab (`app/src/stats_tab.rs`), next to Library and Achievements. Everything is computed on open,
when the period changes, and again (at most every 5 s) when the library, a game or achievements change; drawing only reads the results.
Hidden games don't count.

## Data
- `sessions(game_id, start, minutes, kind)` in the library DB, deleted with the game.
  - kind 0: games Gamut starts and times (`add_playtime`), exact start and length. Custom .exe games time the
    process; if it exits within 2 min (launcher stub) while something still runs from the game folder, timing
    continues until that folder is quiet. Waiting for a game that never appears isn't counted. Shortcuts/URLs/ROM associations are timed by `wait_exit` watching the
    game folders (`procs::game_dirs`); without a known folder they aren't timed.
  - Timed with `playing::Awake` (QueryUnbiasedInterruptTime), so time asleep or hibernated doesn't count.
  - While a game runs, `Ticker` writes its minutes so far each minute to `<data>\playing\<id>-<start>.txt`; it's
    deleted once the session is saved. Files left by a quit or crash are added as sessions at the next start
    (`recover_playtime`). `add_playtime` runs in one transaction and skips games deleted meanwhile.
  - kind 1: Steam playtime growth seen by a scan (`sync_steam`). Baseline per game in `steam_seen(game_id, minutes,
    since)`: the last API total and when it was first seen. Growth is a session only if it fits in the time since
    then (+10 min), so first sightings and imports never count, while a session still running during one scan is
    picked up whole at the next. Dated at Steam's `last_played` when that falls in the window, else back from now.
    With Gamut closed for days, the growth lands as one session on the last-played day.
    `steam_seen.running_at` is when a scan last saw Steam running the game (`sync_steam_running`, `continues`). Growth
    within 2 h of that while it still runs, or within 45 min after it stopped (Steam's total can lag), extends that
    session instead of starting a new one, so long play isn't cut at each hourly scan. Growth seen while it's not
    running ends the session (`running_at` = 0). Sessions logged before this stay split.
    A Steam game started through an extra action is timed by Gamut too (kind 0): growth takes those minutes' place
    (`take_timed`), and minutes a scan logged during the play aren't added at the exit (`add_playtime`).
  - kind 2: Playnite Game Activity history (`playnite::activity`, `Library::import_activity`), from Settings → Playnite → "Play history" and every full Playnite import. Matched on `playnite_id`; under a minute is skipped. Each run replaces a game's kind-2 rows, and a session overlapping a kind 0/1 one (an hour's slack around Steam's) is left out. Totals aren't touched (the import brought them).
  - kind 4: Steam Deck sessions from Gamut Recorder (`docs/steamdeck.md`): exact start and length; for Steam games they replace the scan's kind-1 minutes for that play, for custom games they add to the total.
- Steam is the source of truth for Steam playtime: every scan overwrites the total. The Steam watcher thread
  (`workers.rs`) rescans 30 s and 3 min after any Steam game stops running (started from Gamut or Steam), and hourly;
  these automatic scans log failures instead of toasting.
- Achievement unlock dates (`unlock_times`) go back as far as Steam, RA and the stores have them; playtime per day only starts
  when session logging did.
- Days and months are local time (`gamut_core::utc_offset`, today's offset for all dates).

## Views
- **Overview** (all time): total playtime, games played, median/average per played game, this month, play streak; most played
  (covers, then the next 10 on the same scale), playtime by platform and genre, completion status, games by playtime.
  Last month is shown only if it was recorded from its first day. The current streak keeps counting until today ends.
- **Activity**: one period (30 days / 12 months / all years, 20 at most) for its tiles, playtime, achievements, most played and
  weekday × hour (sessions are split over the hours they cover). The day-by-day calendar always shows the last year.
- **Replay**: one year's recap; see `docs/replay.md`.
- **Your games**: installed count and size (known sizes only), best rated not played yet, stores, biggest games, release years
  (40 at most, older ones share the first bar), playtime by series, games added per month.

## Counting
- Display only; the library isn't changed. `genre()` joins names that Steam and IGDB write differently; a genre counts once per game.
- Platform is the first one listed; Steam games without one count as PC (Windows). Stores come from `health::store`.
- Best rated (`best_unplayed`): no playtime, a status (`Game::status()`) of none / Not Played / Plan to Play, and both scores (one alone is often a
  few votes). Titles played on another platform are left out and copies shown once, both by `loose_key`.
- Left out: developers (several names for the same one), user scores and HowLongToBeat totals (few games have them), and what the
  Achievements tab shows.

## Look
- `theme::card` (title strip with a thin line, edge, shadow), raised tiles (`CARD_HI`), sunken tracks and empty cells (`theme::well`). Text follows
  the theme's body size. Two cards side by side get the same height (measured in the last frame); narrow windows stack them.
- One hue (accent). Heatmap steps split the non-zero values into four groups, so one huge day doesn't hide the rest.
  Every bar and cell has a tooltip; rows and covers of games open them.
- Covers use the Achievements tab's small-cover cache at `COVER_W`; its width is set while each tab is shown.

## Game page
- Sessions tab (`app/src/sessions_view.rs`, `Library::game_sessions`): tiles (count, recorded, average, longest, last 30 days)
  and sessions newest first; Steam ones show an approximate start. Reloaded when the game or library changes.

## Play count and manual edits
- `play_count` goes up by one per launch from Gamut (`Library::count_launch`, after a successful start), and is
  shown on the game page even at 0. Playnite imports bring their own count.
- Editor → General: "Time played" (h/m) and "Play count" are editable (`Library::set_play_stats`, only when
  changed). They change the totals only, never the sessions table. Steam games' time is read-only: Steam scans
  overwrite it and would log the difference as a session.
- Older Steam sessions were split at every scan; `Library::open` merges them once (`merge_split_steam_sessions`, meta key `steam_sessions_merged`): kind-1 rows of one game starting less than an hour after the previous end become one (Steam reported playtime late, leaving 30–45 min gaps).
- Dates use `gamut_core::local(t)`: the UTC offset in force at that moment (a July session stays in summer time when viewed in December). `util::date` itself is UTC.
- Activity has a device filter (All / PC / Steam Deck) when Deck sessions exist; see `docs/steamdeck.md`.
