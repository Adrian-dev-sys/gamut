# Apollo (game streaming)

Settings → General → Apollo (off by default) lists Gamut's games as apps in [Apollo](https://github.com/ClassicOldSong/Apollo) on this PC, so Moonlight on any device can start them.

## What is listed
- `apollo::games`: not hidden, starts on this PC as it is (`versions::ready`: Steam installed, or its own exe; no install needed), one per version group (the main version, `Folds::fold`), optionally favorites only (a favorite version counts for its group). Last played first.
- Each app: `detached: ["gamut://play/<id>"]` (Apollo opens it through the registered protocol, so only the installed gamut.exe works; see links.md), empty `cmd`, box art, and `virtual-display: true` on new apps (streamed at the client's resolution and refresh rate).
- Box art: `<data>\apollo\<id>.png`, 600×900 from the cover (else the thumbnail), rewritten when the cover is newer. Removed with the app.
- Gamut's apps have uuids `6A3E7A11-0000-4000-8000-<id as 12 hex>` (`apollo::uuid`/`game_id`). Other apps are never changed; they keep their place and Gamut's follow.

## Sync (`apollo::plan`, `sync`)
- GET `/api/apps`; if `current_app` is set nothing changes: Apollo's every save/delete/reorder ends the running app (`proc::refresh` terminates). Retried later.
- New app → POST `/api/apps`. Changed name/art/link → POST the existing object with those fields replaced (the user's own edits in Apollo, like per-app display settings, are kept). Gone → POST `/api/apps/delete`. Order differs → POST `/api/apps/reorder`.
- App thread (`app/src/apollo.rs`): a minute after start, then every 5 minutes, only when the wanted list or the settings changed since the last good sync. Saving changed Apollo settings, Sync now and Remove (empty list) run at once and toast the result. Both buttons save the Apollo card first; Remove also turns it off, and is retried while Apollo streams (until Gamut exits); background failures only log. The card shows the last result.

## Apollo's web API
- `https://127.0.0.1:<port>` (default 47990), self-signed certificate (verification off, loopback only).
- POST `/api/login {username, password}` → `Set-Cookie: auth=…` (15 days). Apollo keeps **one** web session: Gamut signing in signs the browser out of the web UI, and the other way round (Gamut then signs in again on the next 401). The cookie is kept DPAPI-sealed in `<data>\apollo\session`; the password in config.toml (DPAPI).

## CLI
`gamut-cli [--data DIR] apollo [--dry-run|--remove]`: prints the wanted apps, then syncs (or removes Gamut's apps).
