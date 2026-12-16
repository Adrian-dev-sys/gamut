# Gamut Replay

A year of play in the Statistics tab's **Replay** view: `app/src/replay.rs` computes it (pure, tested with `today` and the
UTC-offset function passed in), `app/src/replay_view.rs` draws it. Built when the view first opens, and again (keeping the year)
whenever the Statistics tab refreshes. Hidden games don't count; versions of one game (`versions` groups) count as one game, shown as the version played most that year (main on a tie):
its name, art, page, platform and store. Sets and rarest show the version that holds the achievements; finished games the
version whose status is Beaten/Completed. Release year and genres fall back to the main version's.

## Year
The current year opens on 1 December: before that it isn't in the year list (a note says when it opens; with no other
year, a "opens on 1 December" card). Past years are always open. The six newest years are buttons; older ones (from achievements) are in an "Older" menu. The "ready" toast is checked once per
local day while the window is shown, so a run in the tray from November still gets it; it fires from 1 December.
- Years with sessions or achievement unlocks, newest first; the header picks one. Default: the current year in December, the
  one just over in January (and otherwise when that one has data).
- From Dec 1 to Jan 31 the Overview shows a "Your Gamut Replay <year> is ready" banner. Once a year, starting 1 December, Gamut
  shows an info toast the first time its window is shown (meta `replay_notice` = the year it was shown for).

## Completeness notes
Shown at the top when they apply: recording started during the year (`stats_since`), nothing recorded (achievements only),
the year not over yet.
- Chart colors: accent, then `SERIES` (validated for color-blind separation on the default card color); the rest gray. Comparisons with last year only appear when last year was recorded from (nearly) its start.

## Sections
- **Share card** (`summary`): six big numbers (played, games, new to you, sessions, achievements, longest streak, with
  change from last year), the habit name, top platform and the top 5 covers. "Save as image" scrolls it into view, waits for
  its covers to decode and the scroll to stop (same rect two frames), takes a viewport screenshot (`Context::request_screenshot`), crops it by rect × pixels-per-point and saves
  `Pictures\Gamut\Replay\Gamut Replay <year>.png` on a worker thread. Gives up with a message when the card is taller than the
  view or nothing arrives in 6 s. The PNG's size follows the window width and display scale.
- **Games you played** (`timeline`, `played_grid`): Timeline = months with play down a dotted line, alternating sides at
  900 px and wider, each month's games by its playtime (8, then Show more); Grid = the year's games (24, then Show more).
  Tiles: cover, "FIRST PLAYED IN <year>" tag (new to you, in the month of its first play), share of the month/year, "~" when
  estimated. Data: `Replay::timeline` / `played`. Games played that year with no time known (finished then, or last
  played then before recording) are added too (`Played::no_time`), in the month of that day, with "?" for the share.
- **Share card**: the top game's hero behind it (shaded), part of the capture's readiness check.
- **Layout**: banners and moment cards share `art` (one 1600 px decode per image, cached in `Images`) and a dark ramp texture
  painted with the same corner radius, so no edge of the art shows past it. Games in lists are cover cards (`game_grid`) with a
  badge and two lines; rare achievements show their icon (`rare_row`, the Achievements tab's image loader).
- **Top games**: banner (hero, else cover) with share of the year, hours, sessions, longest session, best streak, achievements and
  a 12-month mini chart. Click opens the game.
- **Playtime by month**: stacked by the top 5 (colors) and the rest (gray); tooltip lists the month's games.
- **When you play**: weekday × hour heatmap and a label (Night owl ≥ 30% after 22:00, Early bird ≥ 15% before 9:00, Weekend warrior
  ≥ 45% on weekends). All sessions count; with Steam's (kind 1, approximate starts) the caption says so.
- **Longest daily streak** and its games. **Achievements**: unlocked, rare (< 10% of players), rarest 5, best day, completed sets
  (every achievement unlocked, the last one this year).
- **New, recent and classic**: release year = the Replay's year, up to 7 years before, older; undated is noted apart.
  **Genres** spider graph (top 6). **Platforms** and **stores**.
- **Backlog**: finished this year (status log, see below, with HowLongToBeat main-story comparison), finally started (first played
  this year, in the library since an earlier year), added this year and not played.
- **Moments**: biggest session (a Steam one over 16 h is days lumped together and skipped; Steam's show "About"), series of the year (≥ 2 of its games played), one and
  done (a game's only session, ≥ 1 h, no older playtime), welcome back (first session after ≥ 365 days away).
- **Screenshots**: up to 12 of the year's, spread over it: one big with two beside it, then rows of three, each with its game and
  date. A click opens the screenshot viewer on them (`ShotsView::open_paths`, asked through `stats_tab::take_shot`). **Against last year**: table with the change.

## Estimated play
Years (or the part of one) before Gamut recorded play: each version's untracked time (playtime minus its recorded sessions)
is spread evenly over its achievement days before its play began being recorded (its first session of any kind, or Gamut's
first Steam scan / timed session if earlier; one game's old Playnite history doesn't move another's), one kind-3 (`EST`) session per day at noon. Games
without dated achievements get nothing (no guessing from last played). Estimated sessions count toward playtime, top games,
months, platforms, genres and new/returning, never toward sessions, streaks, longest/biggest session, hours of the day or
the comparison with last year. Numbers with estimates show "~"; with no recorded session, "Sessions" and "Longest streak"
become "Active days" and "Games finished", and the When-you-play/streak pair is hidden.

## "New to you"
A game is new when its first recorded session is in the year and its total playtime (all versions) is at most 60 min more
than all its recorded sessions, i.e. there's no play from before recording began.

## Status log
- `status_log(game_id, status, at, quiet, old)`, written by the SQLite trigger `status_logged` on any change of
  `games.completion` (trimmed, so whitespace edits don't count); `old` is the status before. Inserts aren't logged. The trigger
  is made again on open when it predates `old`.
- `mark_beaten` (Steam's Finished collection) and `import_playnite` mark their rows `quiet` when they changed more than 3 at once.
- A finish is a non-quiet change to Beaten/Completed from a status that wasn't one (Beaten → Completed isn't). Games now done
  without one (before logging began, bulk imports, upgrades) are dated by their last play, unlock or `last_played` (approximate).
- Any edit in Gamut (one game, or a bulk edit of many) counts as a change that day. Logging start: meta `status_log_since`.

## Tests
`replay::tests` (year maths, a full year, late recording), `replay_view::tests::draws_a_full_year` (draws at four widths),
`stats_tab::tests::draws_every_view` (includes Replay), `db::tests::logs_status_changes`.
- "On the Steam Deck" card when the year has Deck sessions (`DeckYear`; `docs/steamdeck.md`). Deck history never counts as when Gamut began recording.
