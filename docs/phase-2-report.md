# Phase 2 report: GTK shell and browsing

Date: 2026-11-28. Branch `phase-2`. Same machine as Phases 0–1 (165 Hz display), GTK 4.24, libadwaita 1.10. The app needs GTK ≥ 4.16 and libadwaita ≥ 1.7.

## What was built

**App structure (`qobux-gtk`)**
- **Window:** `AdwNavigationSplitView`.
  - The sidebar has a search field, the sections (Albums, Artists, Composers, Genres, Tracks, Playlists, Import) with counts, and scan progress.
  - The content side is an `AdwNavigationView` stack.
  - Below 640sp the split view collapses.
- **Library access:**
  - Reads go through `Db::query`, which runs on a worker thread and is awaited from the GLib main loop.
  - Scanning and the folder watcher run on their own thread with a second SQLite connection (WAL), so browsing never waits on a scan.
  - The startup scan is incremental, so it is fast. Pages reload whenever a scan changes the library.
- **Folders:**
  - First run shows a welcome page offering to add `~/Music` or choose a folder.
  - A Music Folders dialog adds and removes folders. Removing a folder never touches files.

**Image pipeline**
- `CoverImage` always takes its final size and draws the album's dominant colour until the art arrives, so grids never jump. The art then fades in over 220 ms. Covers already in memory appear at once.
- Covers come from the Phase 1 disk cache: 256 or 512 px, chosen from the on-screen size × scale factor.
- Three decoder threads take requests newest-first, so while scrolling the tiles now on screen decode first. Requests for recycled tiles are dropped before decoding.
- Decoded textures sit in a 192 MB least-recently-used cache.
- Covers shrunk a lot use trilinear (mipmapped) filtering.

**Pages**
- **Albums:** a recycling `GridView` of 180 px tiles. Sort by artist, title, year or recently added; filter by format (All / Hi-Res / CD / Lossy) from the album's best copy. Hi-Res tiles carry a `24/96`-style badge.
- **Album:**
  - The cover blurred into a faded backdrop under the header bar.
  - A 260 px hero cover.
  - The release kind, the title, and artist links to the artist pages.
  - Year, genres, track count and length.
  - Hi-Res, format and copies badges.
  - When there are several copies, a toggle switches between their track lists.
  - Per-track stream info, disc headings, and composers on classical albums.
  - The folder path, with an Open Folder button.
  - Accent colours come from the cover's palette and are adjusted to keep text at 4.5:1 contrast in light and dark mode.
- **Artist:**
  - A round portrait (the newest cover), then the artist's albums oldest first, and the albums they appear on.
  - For composers, their **works** gathered across recordings: a WORK tag, or the title before `: `, with version suffixes like `[Take 1]` or `- Remastered` stripped.
  - Composers with no albums of their own lead with their works.
- **Artists / Composers / Genres:** recycling grids with round artist tiles. A genre opens an album grid scoped to it.
- **Tracks:** a sortable `ColumnView` of every track from each album's best copy.
- **Search:** results update as you type: artists, albums (with covers), then tracks. Ctrl+F focuses search, and typing anywhere starts a search.
- **Playlists, Import:** placeholders until Phases 3 and 4.

**Library changes found by browsing real data**
- **Composer credits** are split on `/`, ` - ` and `, `, keeping `, Jr.` attached. "John Lennon/Paul McCartney" was one composer before.
- **Album titles with disc markers** are merged: `Rites (Disc 2)`, `Live In Poland CD1`, `The War of the Worlds, Disc 1`. Disc folders are now recognised with the marker anywhere in the name (`… [Disc 1][EAC - FLAC]`). Together these took the library from 1,384 to 1,353 albums.
- **Sorting ignores accents:** Ólafur Arnalds now sorts under O.
- **Stored per-album values:** each album's best copy, track count and copy count are now stored (migrations V3/V4) and refreshed after each scan, instead of being recalculated on every query.
- **Artist and genre counts with covers** are computed in one pass rather than one subquery per person or genre.
- **The track list** is fetched in pages.
- **Search** tells "appears on N" apart from "N albums" for artists.

## Measurements

The real library has 16,909 tracks and 1,353 albums. To test the exit criteria, it was copied six times into a synthetic index of 101,454 tracks and 8,118 albums, reusing the same covers. That run started with `--no-scan`.

| | Real library (17k) | Synthetic 100k |
|---|---|---|
| Album grid scroll, top to bottom in 10 s | 166 fps; 99% of frames ≤ 15.8 ms, worst 22 ms | 123 fps; 99% ≤ 16.7 ms, worst 22 ms |
| Memory after the scroll (resident) | 404 MB | 355 MB |
| Album page | 6 ms | 4 ms |
| Artist page (John Lennon, 157 works) | 45 ms | 41 ms |
| Search | 7–8 ms | 8–16 ms |
| Artists grid / composers grid | 27 ms / — | 35 ms / 76 ms |
| Album grid, first fill at startup | 60–90 ms | 52–98 ms |
| Tracks: first rows / complete | 42 ms (all at once) | 39 ms / 168 ms |

Timings run from the click to the page being built, including the database query, and are printed with `QOBUX_DEBUG=1`. Scrolling was measured with `--open bench:`, which drives the grid's scroll position from a frame-clock tick callback and records frame intervals.

Against the exit criteria:
- **Scrolling at 60 fps:** met. The 99th-percentile frame is within the 16.7 ms budget even at 100k tracks.
- **Pages open in under 100 ms:** met for every page. The album grid's first fill at startup sometimes takes 90–100 ms because it competes with app start-up. Later it takes 12 ms to query and about 40 ms to fill.
- **Search as you type:** under 16 ms.
- **Memory:** flat at 355–404 MB, compared with 1.3 GB in the Phase 0 spike with every cover resident.

## Development options

`qobux --data-dir DIR --size WxH --dark|--light --no-scan --open album:ID|artist:ID|genre:ID|section:NAME|search:TEXT|bench: --screenshot FILE.png`

`--screenshot` renders the window to a PNG and quits. This is how the UI was checked during development.

## Known gaps

- **The user's theme wins:** a user `~/.config/gtk-4.0/gtk.css` that pins colours (COSMIC writes one) overrides libadwaita. Forcing light mode under a pinned dark theme gives white text on light backgrounds. That is the theme's doing, but Qobux's own colour choices (backdrop strength, badges) assume stock libadwaita.
- **Hero cover resolution:** the hero cover uses the 512 px cache, which is slightly soft at 2× scale. Decoding the original image for the hero is left for Phase 5.
- **Grid zoom:** there is no tile-size control yet.
- **Keyboard navigation:** it works but hasn't had a dedicated pass. The accessibility review is in Phase 5.
- **Classical works** depend on WORK tags or `Work: Movement` titles. Works titled differently on different albums stay separate.
- **Tag-quality issues** from Phase 1 are still visible in the grid, e.g. "0_LossLess" as an artist. These wait for the Phase 4 tag editor.
