# Library health

**Health** in the top bar opens a dialog listing games that can't start and likely duplicates (`core/src/health.rs`, UI in `app/src/health_ui.rs`). The check runs on a thread (a sleeping or network drive can stall file checks) and re-runs after an edit or removal.

## Checks
- Only installed custom games are checked for files; Steam handles its own.
- **No launcher**: no exe/link set.
- **Exe / file / folder missing**: the exe, and every double-quoted absolute path in the arguments (emulator ROMs). If the parent folder is gone too, the folder is reported instead.
- **Drive missing**: the drive root doesn't exist (unplugged disk). Not ignorable, since it fixes itself.
- URLs (`goggalaxy://`), store names and Playnite `{placeholders}` aren't checked.
- **Not installed** (listed under "Show them"): custom games imported as not installed with no exe and no store (store entries like PlayStation are owned elsewhere).
- **Duplicates**: same name (letters/digits, accents folded) on the same platform; a name whose subtitle after ": " / " - " (8+ chars) is another game's name joins that group. A custom PC game whose install folder is named like another game joins that game (a copy renamed by metadata); a PC entry without a store whose exe is inside an installed store game's folder (a folder scan's copy) joins that game; generic shared folders ("Binaries", "Half-Life 2") don't match, and Steam games are left out (Steam counts as PC). The same game on different platforms is never a duplicate. Roman numerals II–IX count as digits ("Alan Wake II" = "Alan Wake 2"; X stays a letter). Hidden games are left out. A group where every copy is from a different store (Steam + GOG) isn't an issue (Settings → Stores lists those, see `stores.md`). Two Steam entries with different appids are separate products (Steam re-adds removed ones on every scan), so they never pair with each other.

## Dialog
- A card each for the settings, **Can't start** (Edit / Remove / Ignore), **Not installed** and **Possible duplicates**.
- "Keep only this" on a store-less PC row moves a removed copy's store link, state and launch to it (`sync::take_over`). Steam copies are hidden, since Steam scans would add them back.
- Each duplicate copy shows how it starts (emulator + ROM file, since copies share the emulator exe), where it came from (Playnite import, store, added in Gamut), added date, playtime and cover.
- "(suggested)" marks the copy to keep (the UI font has no ★) (`keep_score`: can start, playtime, cover, description, older). **Keep only this** removes the other copies after an inline confirm, optionally adding their playtime to the kept one. **Not a duplicate** ignores the group.

## Settings (`[health]` in config.toml)
- `skip_platforms`: platforms not checked at all (games played on the console).
- `ignored`: dismissed issue keys, `file:<game id>` or `dup:<platform>|<name>`. "Show N ignored again" clears them.

`gamut-cli health` prints the same report.
- "Keep only this": the confirmation shows only while the kept copy is still in that group; the library changes run in one transaction, then files are deleted. It says save backups of the removed copies are deleted.
