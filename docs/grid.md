# Library grid

## Top bar (`app/src/ui/toolbar.rs`)
- One row: tabs, search, the open collection (if any), Filters, sort, its direction arrow, Group by, cover size, Grid/List, game count, then the app buttons
  (Scan folders, Versions, Health and Refresh are under Tools, followed by the user's programs from Settings → General → "Tools menu": name, program or file, arguments; started with `ShellExecuteW` so admin programs get a UAC prompt, arguments passed as typed, never through a shell). `fit` folds it step by step from measured widths: shorter search, no count,
  app buttons in Menu, size and Grid/List in View, and last the controls in a row of their own. Search always stays visible.
- Status is `Game::status()` everywhere it's shown or filtered: a game with playtime or a last-played date and no status, or still Not Played, counts as Played. Saved statuses don't change. Launches don't count, as starting an install adds one.
- Search (`util::Query`, also in Versions and the Achievements tab) ignores case, accents, ™/® and punctuation; every word must be in the name, in any order, or the whole query with spaces removed ("spiderman" finds "Spider-Man").
- Changing the search, a filter, the sort or the collection jumps to the top and clears the cursor (`Shown` in `ui.rs`); game updates don't.
- Filters panel (`filters`, `panel`): quick filters, store, platform, tag, status, then `more_ui`: genre, developer, publisher, series
  (`multi_picker`: several values, any matches; the list stays open while picking), release years, playtime ranges and minimum score
  (`gamut_core::filters::More`, saved in config.toml as `more`). Those lists are counted when the panel opens (`more_items`).
  Playtime counts all versions on a folded tile. Clear filters, Save as collection (the extra filters go into the rule). The button is lit
  and shows how many are on (tooltip lists them); its X clears those only, not the search or the open collection.
- egui's memory holds one open popup, so the panel keeps its own state (`filters_open`) and closes itself; the `facet_picker` lists
  inside use the memory. Esc or a click elsewhere closes an open list first. While it's open, grid keys and the controller are off (B closes it).
- `bar` takes borrowed state (`Controls`) and returns `Ask`s, so tests draw and click it without the app.
- No games to show: `no_games` says why and offers to clear the search/filters.

## Sorting, cursor and selection
- Sort: names use `util::nat_key` (digit runs compare as numbers, case-insensitive) for the Name sort and
  every name tie-break. Versions of a game share one tile (`versions.md`). Install size sorts largest first.
- The arrow next to the sort reverses it (`Extra::desc`, config `sort_desc`); games without a release date, score or size stay last.
- Group by (`ui/groups.rs`, config `group`): platform, genre, series, developer, publisher, store, status or year. Only in the cover
  grid (not list or big screen). A game sits under its first genre/developer/… only; groups follow the sort inside. Headers fold a
  group away (`folded`, part of the view key, so folding doesn't jump to the top). The grid draws only visible rows from a `Rows`
  layout (`show_viewport`), which also moves the cursor: Up/Down go to the same column of the next tile row, across headers.
- Cursor (`GamutApp::cursor`, drawn white only while `kb_focus`): arrows, Home/End, PageUp/PageDown move it
  (`nav`, also the entry point for controller input), Enter opens the details popup, Space toggles it in the
  selection. Keys are ignored while typing, in another tab, or with any popup open. `nav` scrolls the cursor's
  row into view using last frame's layout (`grid_rows`, `grid_page`, `grid_scroll`).
- Multi-select (`multi`): Ctrl+click toggles, Shift+click / Shift+arrows add a range from `anchor`, Ctrl+A
  selects the view, Esc clears. A plain click clears it and opens the game. Games leaving the view
  (filter, hide) drop out of it.
- Bulk actions (bar above the grid, or right-click a selected card): favorite, hide (and undo), refresh
  metadata. Refresh asks first since `requeue(force)` replaces description/developer/publisher/date/genres.
- Edit N games… (`ui/bulk_edit.rs`): status, add tags (Enter adds a new one), remove tags, platform. Each starts at "Leave as it is";
  only changed fields are written, all games in one transaction (`lib.atomic`).

## Controller and big screen
- `app/src/gamepad.rs`: one thread polls PlayStation pads over HID (hidapi; DualSense/Edge/DS4, USB and BT
  report layouts in `parse`) and everything else through gilrs. Windows.Gaming.Input (gilrs' backend) sees no
  controller with DSX/HidHide, while HID sees DSX's virtual DualSense, like games do. Every HID report is
  edge-checked (`Src::update`), so quick taps between polls still count. Remappers show a pad twice (real +
  virtual): `Lead` follows the device that acted first and ignores others until it's quiet for 400 ms.
  When a Bluetooth pad and a non-Bluetooth one are both present (DSX: real BT pad + virtual USB copy), the
  Bluetooth one is muted so only the remapped copy counts (`mirrored`; bus types are logged on connect).
  D-pad/left stick repeat after 380 ms, every 95 ms. `GamutApp::handle_pad` ignores input while Gamut's
  window isn't focused (a game is in front). A = open/Play, B = back/clear, X = favorite, Y = search,
  Start/Options/Create = game menu (`game_menu_window`, the right-click menu as a dialog), LB/RB = top tabs
  (quick filters and then the pages in big screen), LT/RT = page, R3 = big screen's filters, View/PS = big
  screen. L3 does nothing: it's easy to press while moving.
- Button glyphs (`glyphs.rs`): drawn, not images, for Xbox, PlayStation and Nintendo. `Btn` is a place on the controller, as
  Gamut's actions are: the bottom button is A, Cross or Nintendo's B. `Looks` (`gamepad.rs`) picks the set: the controller
  used last, or the first one connected; by maker (USB vendor id), else by name, else Xbox. If an Xbox pad and a PlayStation pad
  send the same press within `TWIN`, the Xbox one is a remapper's copy (DSX) and shows PlayStation buttons until
  that pad is gone. If the real pad is hidden (HidHide), only the copy is seen. The app passes the set on each frame with `set_look`
  (kept per egui context, so tests don't share it).
- Dialogs with controller: `raw_input_hook` sends Tab/Shift+Tab for the D-pad (text fields keep arrows),
  Enter for A, Escape for B (closes the dialog on top, or its open dropdown first). A dialog opened from the controller
  gets a Tab so its first widget is focused; ✕ buttons aren't focusable. One focus move per frame; extra
  input waits in `pad_later`.
- Big screen (`toggle_big`, F11, top-bar button, View; `ui/big.rs`): full screen, zoom ×1.35, its own bar, a
  button-hint footer, cursor always placed. The bar's tabs are `BIG_TABS` (quick filters), Collections,
  Achievements, Statistics and Screenshots; the library adds a row with the search, Filters (lit and clearable),
  sort, "x of y games" and Random game. With no games shown, A clears the search and filters. Grid only, and no
  Save as collection. Leaving restores zoom and windowed mode; `track_window` pauses meanwhile so the saved
  placement isn't overwritten.
- Filters and sort popup (`FilterPop`, R3 or the bar's buttons): Store, Platform, Tag, Status and Sort by.
  Both popups use `dialog::show` with the controller's buttons in the footer (`footer_keys`) and the game count in the title (`header_note`).
  Left/right or LB/RB changes section, A picks (again to turn off), X clears the filters, B/R3 closes. It edits
  the same filters as the Filters panel. `handle_pad` gives it the controller first, like `search_pop`.
- Achievements, Statistics and Screenshots with controller (`ui/pages.rs`, in and out of big screen): the D-pad
  moves egui's focus, as in the details popup. The first move focuses an invisible anchor at the top middle and
  sends Down, so it lands on what's on screen; after a game or screenshot closes, it goes back to the last item.
  `PageFocus::after` outlines the focused item and scrolls to it (egui doesn't). Right stick and LT/RT scroll.
  Text fields keep the arrows, so there the D-pad sends Tab; B closes an open dropdown first.
- Screenshot viewer with controller: left/right or LB/RB browses, B closes; A does nothing, so it can't delete.
- Details popup with controller: `raw_input_hook` turns D-pad/A into arrow/Enter key events while it's open,
  so egui's own focus moves between its buttons/tabs and Enter clicks the focused one. Opening a game from the
  controller or keyboard focuses Play (`focus_play`); the focused widget gets a white border (`kb_focus`).
  L2/R2 page and the right stick scrolls (`scroll_details`); a D-pad up/down that finds nothing to focus
  that way scrolls instead (`nav_probe`: focus unchanged next frame).
- On-screen keyboard (`osk.rs`): A on any focused text field (and Y outside big screen, which focuses the
  search box) opens it at the bottom. It's painted, not focusable, and types by injecting `Event::Text` /
  Backspace / Ctrl+A into the focused field. A types, X deletes, Y space, LB/RB shift, B closes.
- Search: Y/Triangle focuses the search box; in big screen it opens `search_pop.rs`, a centered on-screen
  keyboard (A types, X deletes, B/Y close) that filters the grid live. Its keys give the focus back to the field, with the
  cursor at the end, so a real keyboard can go on typing.
- Cards show a "NEW TO LIBRARY" badge (top left, RUNNING wins) for 7 days after `added`; `added = 0` (first Steam scan) never does.
- Covers stretch from the slider's size to fill the row (`fit_row`, 25% at most), so there are no wide side margins. The slider picks how many fit.
- The grid keeps `GRID_MARGIN` above the first row and below the last so the cursor outline/glow isn't clipped.

## Animations
Kept cheap: they only repaint while running.
- `theme::popup` fades and slides every dialog in (frame drawn inside so it fades too); `theme::appear` is the
  shared 0→1 timer (restarts when an id wasn't drawn for 2 passes).
- Cards ease their lift/glow on hover and cursor (`animate_bool`); the glow uses the cover's dominant color
  (`ThumbCache::color`, computed off-thread from the thumbnail). A soft diagonal shine sweeps in from the
  bottom right, stops partway (`SHINE_REST`) and stays until the card isn't hot (`shine_uv` slides a window over one
  shared texture; tune with the `SHINE_*` constants). Covers fade in as they load; tab switches
  cross-fade.

## Random game
- "Random game" (top bar and big screen bar, Ctrl+R) opens a random game from the current view, so filters, search and tags narrow it; never the game already open. The grid cursor moves to it.

## List mode
- Grid / List buttons next to the cover-size slider (`Config::list_view`, saved with the other UI prefs). Big screen always uses the grid.
- `app/src/ui/list.rs`: one 44 px row per game (small cover crop, favorite star, RUNNING badge) with columns Name, Platform, Status, Time played, Last played, Added, Score. Clicking a header picks that sort (same `Sort` as the dropdown); Platform isn't sortable. Narrow windows drop Added, Score, Status, Last played, Platform in that order.
- With a game open, the list moves to a resizable left panel (`list_side`, 240–900 px, like Playnite) and the details fill the rest instead of the popup (`side()`; `popup()` is "the popup is up" for keys and controller). When only Name fits, rows get a second line (last played · time). Details wider than 1400 px grow the banner (28% of the width, up to half the height) and cover (up to 320 px). The open game follows the cursor (`nav`) and is scrolled into view when the list moves; Enter / A play; Esc / B close it.
- It's a one-column grid to `nav`: cursor, keys, controller, multi-select, context/bulk menus and clicks (`apply_clicks`) are shared with the grid.

## Top bar on small windows
- Widths are measured each frame (`bar_w`: tabs, library controls, app buttons). The library controls share the tab row only when all fits;
  otherwise they get a second row that wraps. When the tabs and buttons don't fit, the buttons fold into a "Menu" button.

## Store filter
On consoles with both emulator and store copies (`mixed_platforms`), the card and list platform adds which one it is: "X360 · Xenia", "X360 · Xbox" (`platform_tag`; entries with neither stay "X360"). Other consoles keep the short label, to keep them short. On cards it's a badge below the title. Details → Emulator shows it for every emulated game.

"All stores" next to the platform picker (`store_of`: Steam, the row's `store`, or "No store"). Saved in config (`store`) and available to dynamic collections (`Rule.store`).
- Drag and drop: programs and shortcuts (.exe, .bat, .cmd, .lnk, .url; not gamut:// links) dropped on the window open an Add game popup each (a `.lnk` is read with `IShellLinkW` for its program, arguments and working folder, so the game's folder isn't the Desktop), one after the other (`take_drops`, `next_drop`). A "Drop to add as a game" overlay shows while hovering. Ignored with a toast while a popup or big screen is open.
- Bulk Hide hides every version a selected tile folds. The big-screen bar lists the desktop's Genre/Year/… filters too.
- Flicker while scrolling (single half-drawn frames: top bar only, or the grid cut off after a few covers) came from NVIDIA's "Vulkan/OpenGL present method: Prefer layered on DXGI swapchain". Setting gamut.exe to **Prefer native** fixed it; G-SYNC (already Fixed Refresh) and the hidden overlay window weren't the cause.
- Filter "Steam Deck" (Filters panel only, shown when any game has Deck play): games played on the Deck.
