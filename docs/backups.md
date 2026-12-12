# Backups

Code: `core/src/backup.rs` (create, list, rotate, stage/apply restore), `app/src/ui/backups.rs` (Settings → Backups, restore dialog), `workers.rs` (`backup`, `spawn_backup_schedule`), `main.rs` (applies a staged restore).

- **Zip** `gamut-backup-YYYY-MM-DD_HHMMSS.zip` (local time): `library.db`, `config.toml` (API keys DPAPI-encrypted: another PC/user must enter them again), `local-ach.json`, `theme.toml`. Thumbs, logs, `ra`, `reshade`, `art-quarantine` and old `library.db.*` copies are left out. Screenshots live in `Pictures\Gamut` and aren't backed up.
- **Database snapshot**: `VACUUM INTO` through a read-only handle of its own (never a file copy of the live DB), then `PRAGMA integrity_check` + a `games` query on the snapshot. A failing check aborts before rotation, so good older backups stay.
- **Art**: `<backup dir>\art\{covers,heroes,icons}` is an incremental mirror (copied when missing or size/mtime differ; nothing deleted), shared by all zips.
- **Rotation**: newest `keep` zips stay (default 10). Names sort by time.
- **Schedule**: `backup.auto` (default on), every `days` (default 7): checked a minute after start, then hourly; due when the newest zip is older than that. Manual "Back up now" uses the settings as edited.
- **Folder**: `backup.dir`, default `<data>\backups`. Another drive also survives a dead disk.
- **Restore**: the dialog checks the zip and writes `<data>\restore.pending` (its path), then starts `gamut.exe --restarting` (waits up to 30 s for the lock) and quits. At start, after the lock and before anything opens the DB, `apply_pending` (marker removed first, never retried):
  - extracts and checks the DB; a damaged one changes nothing;
  - moves `library.db` (+ `-journal`/`-wal`/`-shm`, so a stale journal is never replayed into the restored DB) and each restored file to `*.pre-restore-<time>` (settings are read from the zip first; any failed step undoes every move, so the old library stays in place);
  - puts back art missing from the data folder, only for game ids in the restored DB, and drops those covers' thumbs.
  - The result shows as a toast (`main::RESTORED`).

## Storage (Settings → General)
`core/src/storage.rs`, `app/src/ui/storage.rs`: sizes measured on a thread each time Settings opens. Backups counts only `gamut-backup-*.zip` and `art` in the backup folder (it may be shared). Clearable: thumbnails (regenerated; loaded textures dropped), gallery images (`docs/gallery.md`), `art-quarantine`, old copies (`library.db.*` except `.restoring`, and `*.pre-restore-*`; asks twice).

## Save folder backups (`core/src/saves.rs`)
- Off by default (Settings → General → "Save folder backups": skip folders over N MB, keep N per game). Only games with a save folder (`Game::save_dir`), not for Install clicks.
- `<data>\save-backups\<id>\<ms>-<before|after|before-restore>.zip`: "before" is made in the play thread before scripts and launch, "after" when the game exits (`scripts::After::then`, after the after-scripts). Skipped when the folder's file list (names, sizes, times; FNV-1a in the zip comment) matches the newest backup, so deletions and old-dated files count as changes. The save folder check runs in the play thread, not the UI thread. Links/junctions aren't followed. A problem is a toast once per game per run, then only logged.
- Refused for folders too broad to be one game's (`saves::too_broad`: drive roots, the profile, Documents, Saved Games, AppData…).
- Restore (More → "Save backups…", asks first, refused while the game runs): the current saves are always backed up first (forced even if unchanged, no size limit, no pruning so the zip being restored can't go), the zip is unpacked next to the folder (`<name>.gamut-restore`, `enclosed_name` only), then folders are swapped by renaming (`<name>.gamut-old` removed after; put back on error). A `.gamut-old` left by an interrupted restore is renamed back if the save folder is missing, else backed up as before-restore, never just deleted.
- Removed with the game (ids get reused); the Remove dialog says so. Shown in Settings → Storage as "Save folder backups".
