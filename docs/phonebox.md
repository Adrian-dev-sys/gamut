# PhoneBox

[PhoneBox](https://github.com/ersinkoc/phonebox) turns an Android phone into a dashboard for this PC. Settings → General →
PhoneBox (off by default) makes Gamut push to its local webhook API (`http://127.0.0.1:<port>`, default 8765; loopback
only, no token needed from this PC).

## What is pushed
- `gamut-game` while a game runs: `{value: name, sub, id, started (unix), cover}`; removed when it exits. The game is one
  Gamut started (`Workers::running`), else the Steam game that's running (`steam_running`).
- `gamut-stats`: `{value: today as text, today, week (minutes, last 7 days incl. today), recent: [{id, name, last}],
  unlocks: [{game, name, at}]}`. Every 5 minutes, 30 s after a game exits (its playtime is recorded then) and after new
  unlocks.
- `gamut-cover-0`…`7`: `{id, cover}` for each recent game, pushed with the stats; extra slots are removed. A cover is the
  300×450 thumbnail as a JPEG data URI, lower quality or smaller only if needed to fit (PhoneBox refuses values of 64 KB and more).
  `gamut-game` carries the same cover.
- `hdr`: `on` / `off` whenever Windows HDR changes (for an on/off key with state key `hdr`).
- `/api/notify` per new unlocked achievement (up to 3, then one "and N more"); the backlog at startup isn't announced.

## Code
- `core/src/phonebox.rs`: settings, the loopback-only client (Gamut's shared agent is HTTPS-only), payload builders, tests.
- `app/src/phonebox.rs`: one polling thread (2 s; unlocks every 20 s, the table has no index on unlock time) with its own `Library` handle; failures only log at debug level and are
  retried, so PhoneBox not running costs nothing.
- `gamut-cli [--data DIR] phonebox [--port N]` pushes `gamut-stats` once (for testing against a copy of the library).

## PhoneBox side (set up in PhoneBox, not by Gamut)
- A rule "a pushed value `gamut-game`" → go to the Game page, only while it lasts, priority high (outranks idle rules).
- Custom HTML widgets read the values with `phonebox.on('push', …)`; a key `gamut-play` with command
  `gamut://play/{value}` and a value range lets a widget launch a game with `phonebox.run('gamut-play', id)`.
- `phonebox.goto` and `phonebox.run` can't open a sub page from a widget; a native button widget for a key with a sub page can.
