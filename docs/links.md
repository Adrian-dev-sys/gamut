# gamut:// links and desktop shortcuts

- `gamut://play/<id>` plays a game; `gamut://open/<id>` shows its page. Nothing else is accepted
  (`gamut_core::links::parse`: two verbs, a positive number, at most a trailing `/`).
- Registration: the installed gamut.exe writes `HKCU\Software\Classes\gamut` at start (`app/src/link.rs`
  `register`), only when the command differs. Portable copies and builds under a `target` folder never do.
- Windows runs `"gamut.exe" "%1"`. `link::from_args`: a link must be the only argument, or nothing runs
  (a quote in a link would split it into more arguments). `--quit`, `--signin` and `--tray` are ignored with a link.
- Gamut already running: the second gamut.exe writes the link to `<data>\links\<ms>-<pid>.txt` and sets the
  `Local\GamutLink` event (`tray.rs`); the running one reads, deletes and re-checks every file
  (`links::take`), dropping ones older than 10 s. The folder is emptied at start.
- Not running: Gamut starts and handles the link after its first frame (`link::PENDING`).
- Handling (`GamutApp::open_link`): a game that isn't in the library gives a toast. Play goes through the normal
  play path (warnings, disc picker); a store game that needs installing opens its page instead.
- Shortcuts: right-click a game → Create desktop shortcut. A `.url` file on the real Desktop folder
  (`SHGetKnownFolderPath`) with the game's icon as `icons/<id>.ico` (its icon, else the middle of its cover;
  else gamut.exe's). Names are made safe (`links::file_name`); a file with that name that Gamut didn't make for
  this game is kept, and the shortcut gets " (2)". The `.ico` is removed with the game.
- Jump list: right-clicking Gamut on the taskbar shows "Recent games" (`link::jump_list`): up to 8, the one just
  started first, then by last played; hidden games aren't listed. Each is gamut.exe with a `gamut://play/<id>`
  argument and the shortcut icon. Filled once games load and after each launch, on a thread with COM; installed
  exe only, no explicit AppUserModelID (so existing taskbar pins keep working); failures are only logged.
