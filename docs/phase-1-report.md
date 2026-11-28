# Phase 1 report: library core

Date: 2026-11-28. Branch `phase-1`. Measured on the same machine as Phase 0, against `~/Music` (a symlink to an ext4 NVMe volume, `/run/media/fraser/Data/HomeExtension/Music`).

## What was built

**`qobux-library`**
- **Scanner**
  - Walks the library folders, then reads tags and stream info in parallel with `lofty` (rayon).
  - Incremental: a folder is re-read only if one of its audio files is new, changed (mtime or size) or gone. Whole folders are re-read because grouping depends on all of a folder's tracks.
  - `scan_paths()` limits a scan to particular folders, which is what the watcher uses.
- **Grouping**
  - An **album** is album artist + title. A **variant** is one physical copy (a folder) of it, so a CD rip and a hi-res purchase are one album with two variants.
  - Disc subfolders (`Disc 1`, `CD2`, `… Disc 2`) join their parent's variant.
  - Compilations come from `COMPILATION`, `RELEASETYPE`, or an album artist in the qobuz-dl Various Artists alias list.
  - Albums tagged as compilations whose tracks are all by one artist (three or more tracks) are treated as that artist's album.
  - Untagged tracks join their folder's album. Untagged folders take the artist and title from `Artist - Title (Year) [..]` folder names, or from `…/Artist/Album/` paths.
  - A grouping version and the alias list are stored in the database. Changing either regroups everything once, on the next full scan.
- **Schema** (SQLite, WAL, migrations): roots, artists, albums, album_artists, variants, tracks, track_artists (performers and composers), genres, artwork, an FTS5 `search` table and `meta`.
  - Track and album IDs stay the same across rescans (upserts keyed by path and grouping key).
  - Albums, variants, artists, genres and artwork that nothing references are garbage-collected.
- **Artwork**
  - Candidates are tried best variant first: folder image in the variant folder, then in disc subfolders, then art embedded in the first track.
  - Folder images are tracked by a fingerprint, so a new `cover.jpg` is picked up without any audio change.
  - Empty or broken images fall through to the next candidate.
- **Queries:** album lists (sorted by artist, title, year or recently added), album detail with variants and tracks, prefix search across artists, albums and tracks (one hit per track title even when several variants hold it), and stats.
- **Watcher:** `notify` with a 2 s debounce. Access events are ignored, because without that the scanner's own reads triggered endless rescans. It handles adds, removals and folder renames.
- **Empty files:** 0-byte audio files are reported and skipped rather than indexed as broken tracks.

**`qobux-art`**
- A disk cache of square JPEG covers at 256 and 512 px (q88, never upscaled). Files are named by an FNV-1a hash of source, mtime and size.
- Each size is resampled from the one above it, which made cover caching about 1.6× faster.
- Median-cut palettes with an `accent()` pick.

**`qobux-cli library`:** `add`, `remove`, `roots`, `scan [DIR…]`, `stats`, `albums`, `album ID`, `search`, `watch`. `--data-dir` overrides the default locations, `~/.local/share/qobux/library.db` and `~/.cache/qobux/`.

## Results on the real library

| Measure | Result |
|---|---|
| Audio files | 16,909 (plus 52 empty 0-byte files, skipped) |
| Albums / variants | 1,384 / 1,445 (61 albums held in more than one copy) |
| Compilations | 24 (35 before the single-artist rule) |
| Hi-res albums | 178 |
| Albums without any cover | 56 |
| Unreadable tags | 0 (all 52 failures were the empty files) |
| **Cold full scan** (page cache evicted) | **5.0 s**: walk 0.03 s, tags 1.1 s, index 0.2 s, covers 3.6 s |
| Rescan, nothing changed | ~0.1 s, 0 files read |
| Full regroup (tags re-read, covers reused) | 0.5 s |
| Search | < 1 ms |
| Database / cover cache | 18 MB / 112 MB |

Against the exit criteria:
- **Scan time:** 50k tracks extrapolates to about 15 s cold on NVMe, so "50k under 2 minutes" is met. A spinning disk would be seek-bound and is untested.
- **Rescans** take well under a second.
- **Grouping:** correct on the synthetic test library (compilation, disc folders, the same album at two resolutions, untagged files, an empty file). On the real library, every sampled multi-variant album was a genuine duplicate.

## Known gaps

- **Folder layouts that fool the untagged fallback:**
  - `0_LossLess/Art of Noise` gives the artist "0_LossLess".
  - The *Beatles In Mono* box nests albums one level deeper, so the artist comes out as "The Beatles In Mono".
  - *Hitchhiker's Guide* has album tags but no artist tags.

  These need the Phase 4 tag editor and a merge/split fix in the UI.
- **WAV bit depth:** one WAV album shows `WAV 48 kHz` with no bit depth (not investigated).
- **Same title, same artist:** two different albums with an identical title by the same artist (e.g. two different *Greatest Hits*) would merge into one album with two variants. MusicBrainz release-group IDs could separate them later.
- **The GTK app** still uses the Phase 0 folder walk. Moving it onto the index, the cached covers and lazy loading is Phase 2.

## Tests

52 in total: 28 unit tests in `qobux-library`, 7 integration tests (`tests/scan.rs`, which builds a tagged WAV library in a temp folder), 8 in `qobux-art` and 9 in `qobux-player`. All pass, and `cargo clippy -- -D warnings` is clean.
