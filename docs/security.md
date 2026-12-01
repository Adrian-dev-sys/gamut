# Security notes

Review (2026-11): what Gamut trusts and how.

- **API keys** (Steam, SteamGridDB, RetroAchievements, IGDB secret): `config.toml` stores them DPAPI-encrypted for the Windows user (`core/src/secret.rs`, `dpapi:<hex>`). Plain values from older configs load and are encrypted on the next save. Another user/PC (a restored backup) can't decrypt them: they load empty with a log warning. Keys never go into logs; Steam's and RA's APIs need them in the query string, SteamGridDB and IGDB get a Bearer header.
- **Epic sign-in**: the user signs in on Epic's site and pastes a one-time code; Gamut never sees the password. The refresh token is DPAPI-encrypted in `epic.json`, left out of backups, and deleted on sign out (not revoked at Epic).
- **Microsoft (Xbox) sign-in**: Microsoft's page in a separate WebView2 process with a fixed address (no address argument), InPrivate, with a temporary profile deleted afterwards (left in `%TEMP%` only if that process is killed or its files stay locked). Only HTTPS pages; no new windows, downloads or devtools; the title shows the current site. The one-time code goes to Gamut through a pipe. The refresh token is DPAPI-encrypted in `xbox.json`; it and the games list in `xbox-games.json` are left out of backups and deleted on sign out (access isn't revoked at Microsoft).
- **PlayStation sign-in**: the user signs in on Sony's site and pastes the NPSSO token, which works like a password for the account. The field is masked and cleared when used; Gamut exchanges the token for its own over HTTPS and never saves or logs it. Only the refresh token is kept, DPAPI-encrypted in `playstation.json`, left out of backups and deleted on sign out (not revoked at Sony).
- **Downloads**: all HTTPS. Special K's installer is checked against the release's checksum before running. ReShade's setup comes from reshade.me (version page, then the linked exe) with no signature check; only its DLLs are extracted (`enclosed_name`, so no zip path escapes) and they're only ever loaded by games.
- **Gallery images** come only from Steam's and IGDB's image servers, and are kept only if they decode (`docs/gallery.md`).
- **Links** on the details page open only when they're `http(s)://` (imported links could be file paths or other protocols).
- **Launching**: games, extra actions and before/after scripts run what the library says; that comes from the user, Steam or their Playnite import. Uninstall runs the registry's `UninstallString` only after showing it. `steam://` ids must be digits.
- **Restores** extract only fixed file names from the zip.
