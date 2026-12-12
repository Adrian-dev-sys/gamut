# Gallery

Store screenshots on a game's About tab (Steam, IGDB, JAST) (not the user's own: those are in `screenshots.md`).

## Finding images (`core/src/gallery.rs`)
- A JAST Store product picked in the editor (`jast_match`, see `igdb.md`) comes before every other step, its images straight from `jast::product`.
- `steps` gives the sources in order; the first with images wins, for the game and then its other versions (`Family`, from the fold).
  - The game's Steam app id (also the one `fetch_meta` matched), from the same `appdetails` call as the details.
  - IGDB first for console games and games with an IGDB match, then a Steam link from the game's links. A console game's Steam version may be a remake, so the link comes after IGDB.
  - IGDB (`sync::igdb_entry`: strict, saved in `igdb_match`). Steam games use a match the user picked, else a search as "PC (Windows)" that isn't saved.
  - PC games without any of those, after IGDB: Steam by name (`steam_search`), only if both years are within one year when known. A name alone often finds an unrelated Steam game.
  - Last, `igdb::exact`: the same title on any platform, if it's the only one or the only one from that year. Never saved, and never used for details.
- A wrong or missing gallery: Edit game → Fill from IGDB picks the entry. A Steam app id still comes first.
- Only `*.steamstatic.com`, `images.igdb.com` and `app.jaststore.com/media/image/` over HTTPS (`allowed`).

## Cache (`<data>\gallery`, not in backups)
- `lists\<game id>.json`: the list, when it expires, and a key of all it depends on (names, platforms, ids, links, matches, versions, whether IGDB is set up). Another key means a new search. Lists last 30 days, "no images" 7 days, and 1 day if a better source failed. Errors are never saved as "no images".
- `<hash of the address>.img`: saved only if it decodes and isn't cut off (`whole`: the JPEG decoder accepts half a file), under another name first. Views must never get a path before its file exists: they don't retry a failed read.
- Using an image updates its modified time. After a download, `prune` deletes the oldest ones past 300 MB (`CAP`), down to 90%, but none of the open game's.
- Settings → General → Storage clears it; `gallery::cleared` then makes the app look again.

## Loading (`app/src/gallery.rs`)
- One thread for lists and three for images, started by the first game opened. Only the latest game counts. Saved lists show at once; a search starts after the game was open for 400 ms.
- Images are asked for again each frame and dropped otherwise, so only those in view are downloaded: small ones (about 600 px) in the row, the full size only for the one open in the viewer (not its neighbours).
- Opening another game drops the last one's textures (`ShotsView::tiles`, and the `.img` ones in `tex`).
- A failed image is tried again when the game is opened again.

## Views (`app/src/shots_view.rs`)
- `gallery`: one row (2–6 images by width) above the description, "Show all N" in the title for the rest. While searching, empty boxes of the same size keep the page from moving. No images: no card.
- Row images are cropped and resized (Lanczos3) to exactly the pixels they cover, without mipmaps, as in the viewer (`sharp::Look::Tile`, a `Sharp` of their own). Downloaded ones stay loaded while scrolled away.
- All gallery images are then sharpened a bit (`sharpen`, contrast adaptive): `TILE` in the row, more in the viewer (`VIEWER`), where 1080p images are often enlarged and IGDB's are strongly compressed. More than that shows jagged edges and compression marks. The user's screenshots are never sharpened.
- The screenshot viewer shows them (`Viewer::gallery`), without Delete, Open or Show in folder. `set_all` leaves it alone.
- Art writes use a unique temp name per write; rebuilding a deleted thumbnail writes only the thumbnail. Background art sync re-reads the game before storing and skips art the user picked meanwhile. The thumbnail cache drops decodes started before a game's cover changed (`ThumbCache::changed`).
