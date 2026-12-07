# Versions (one tile per game)

Versions of a game (recomp, PC, emulated, console) share one tile. Rules in `core/src/versions.rs`, UI in `app/src/ui/versions.rs`.
**Display only**: each version keeps its own entry, playtime, achievements, launch settings and store link. Nothing is grouped
without the user's say, and grouping or unfolding never removes or merges games.

## Storage
- `versions (game_id, grp, main)`: `main` is the version the user picked, if any. `versions_skip (game_id, key)`: not suggested
  under that name (`versions::key`), or with similar names (`~`). Both are cleared in `Library::delete` (ids get reused), which also drops groups left with
  one game, and copied by `salvage` for recovered games. Backups copy the whole database.
- `move_version(keep, gone)`: a kept duplicate takes the removed (or hidden) copy's place, unless it's in another group
  (`take_over`, `move_launch`, Health's *Keep only this*).

## What's shown (`Folds`, rebuilt with the view)
- Only visible versions count; a group with one is an ordinary game. Hidden games are never folded.
- Main version: the picked one, unless it's hidden, or nothing starts it while another version can be started or installed. That's
  worked out each time and never saved, so the pick comes back. Otherwise the best one: ready to play (as Play does, `needs_install`:
  an own exe counts even if it's marked not installed), then installable, then nothing to start; then recomp, other PC, emulated, console (`Kind`).
- `kind`: an emulator's exe counts whatever the platform says. Recomps and ports are PC games without a store, by name or tag.
- *Make main* (game page) and *Make this the main version* (menus) are there for versions that aren't main, unless
  nothing starts them while another can be started (`can_be_main`). `set_main_version` leaves hidden versions in the group.
- `Folds::fold` runs after the search and filters, and keeps the main version if it matched, else the best one that did (a Switch 2
  filter shows the Switch 2 version). For *Not Played* (filter or dynamic collection), groups with a played version or another
  status on one are left out.
- The same `fold` is behind the view, collection tiles and their counts (`tiles_in`) and the installed count. The game count is
  `game_count`. The filter lists and Statistics, Achievements and Screenshots count each version.
- Last played, playtime, play count and date added sort by all versions (`Folds::total`), and the list shows those numbers. Name,
  scores, release date, status and the favorite star are the shown version's. RUNNING covers all versions.
- `view_pos` (`tile_of`) finds a game's tile even if it shows another version. The cursor moves to the version its tile shows.
- Health doesn't list copies in one group as duplicates.

## UI
- Tiles: badges below the title, the shown version first and lit; what doesn't fit becomes "+2". `names` gives every version a
  different name, short on tiles ("PC") and long elsewhere ("PC recomp"), adding the emulator or store, or a number.
- Game page: version buttons above Play (the button says just "Play"; the picked version shows above it), "This version" and "All versions" time. Switching (`switch_version`) keeps the
  scroll position (one scroll id per group) and the tab, and the focus on the buttons for a controller.
- Right-click menu: *Play another version*; the controller's menu has those items without a submenu. All use `Action::Play`, so
  every launch check runs. *Hide*, *Remove*, *Favorite* and bulk actions are for the shown version only.
- *Group versions…* / *Edit versions…* (a game's menu) and *Group as versions…* (selected games): pick the main version, search for
  games to add, take some out, or unfold. What's taken out or unfolded isn't suggested again under its name or similar ones.

## Suggestions (Tools → Versions)
- Visible games with the same `key`: letters and digits, accents folded, II–IX as digits, without trailing "Recomp…", "Decomp…"
  or "PC port", and without brackets that have such a word or an emulator's name. Years, editions and "Remastered" stay.
- Then similar names (`similar`, always doubtful): sets of games linked by a shared title. One is needed with another name.
  - Same name without a format ("HD", "3DS", "DX") or edition at the end, on another platform. Remasters, remakes and "64" stay apart.
  - A title of a recomp or port, which is needed for these links (`titles`): the whole name, its last part after ": " or " - ", brackets, and the name
    without its series. Only ports also use first parts and drop "64", "Remake" and "Remaster". At least 2 words and 8 letters,
    always compared whole, and shared by at most `MAX_SHARED` names. A series ("X: …" twice or more) is never a title.
  - A sure same-name suggestion for one of the games comes first; a doubtful one becomes part of the set. Skips under a name don't
    stop a set, except for games kept out of its group that way.
- All start unticked. *Select all* leaves out doubtful ones (`Doubt`): similar names, two on the same platform and store, or releases 8+ years
  apart (recomps aside).
- Unticked versions and *Not the same* go to `versions_skip` (`Suggestion::skip`: its name, and for similar names also its own name and `~`); a new game with that name brings the suggestion back. A new
  version of a grouped game is offered for its group. Names split over two groups aren't suggested.

`GAMUT_TEST_DB=<copy of library.db> cargo test -p gamut-core -- --ignored versions_dry_run --nocapture` prints the suggestions. With
`GAMUT_TEST_APPLY=1` it also groups them **in that copy** (not the doubtful ones) and checks that no game changed.
