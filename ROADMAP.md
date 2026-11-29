# Kyumus Roadmap

Kyumus is a native Linux music player for music you own, written in Rust with GTK4 and libadwaita. It aims for bit-perfect playback and puts album art at the centre of the design.

It was called Qobux until after Phase 6, so the phase reports in `docs/` use the old name and old crate paths.

Qobuz purchases are first-class: albums downloaded through Qobuz's own website or download manager can be imported, tagged and organised in one step. Kyumus does not connect to the Qobuz API. If Qobuz grants official API credentials later, a Qobuz integration can be added on top (see [Later](#later-qobuz-integration-if-credentials-are-granted)).

## Goals

1. **Library:** scan one or more music folders, keep up with changes, and browse by album, artist, composer, genre and track. It should stay fast with 100k+ tracks.
2. **Playback quality first:** bit-perfect output on request, with native sample-rate switching, gapless playback, and a visible signal path from file to output device.
3. **Formats:** FLAC, ALAC, WAV, AIFF, MP3, AAC, Ogg Vorbis and Opus, with DSD (DSF/DFF) as a stretch goal.
4. **Import and organise:** import Qobuz purchase downloads (zip or folder), any other music, and CDs ripped bit-perfect (Phase 7). Rename and file them with templates, and fix tags and artwork.
5. **Look good:** large cover art, colours taken from each album, smooth transitions, and a layout that adapts from phone width to desktop width.

## Non-goals (for v1)

- Any streaming service, and any use of the Qobuz API without official credentials.
- Windows or macOS builds. Linux and Flatpak come first, and nothing should rule the others out later.
- Network playback (UPnP/DLNA renderer, Chromecast, AirPlay). These are candidates for after v1.

---

## What we reuse from qobuz-dl

[qobuz-dl](https://github.com/Sei969/qobuz-dl) (Sei969's fork, published as qobuz-dl-ultimate) is a separate Python project under the GPL-3.0, and none of its code is in this repository. Its networking is not used; its local-file knowledge is ported. The source paths below are in that project.

| Area | Python source | Use in Kyumus |
|---|---|---|
| Tag conventions | `metadata.py`: Vorbis/ID3 field mapping, classical fields (work, composer, performers), compilation detection via various-artists aliases, `RELEASETYPE`, disc/track totals, genre and copyright formatting | Read side: how the library groups albums, treats compilations and builds the Composer view. Write side: the tag editor and the import normaliser. Ported to `lofty`. |
| Naming templates | `downloader.py` `_get_album_attr` / `_get_track_attr` / `_get_filename_attr`, `utils.PartialFormatter`, `constants.py` defaults | The "Organise" feature. Same `{album_artist} - {album_title} ({year}) [{format} {bit_depth}]` syntax, so existing qobuz-dl users keep their layout. |
| Filename safety | `utils.clean_filename`, `apply_legacy_charmap`, `downloader._fit_name` / `_shorten_utf8` | Port as they are, with tests. |
| Album artist logic | `utils.get_album_artist` | Library grouping. |
| Lyrics | `lyrics_engine.py`: `.lrc` handling and LRCLIB lookup | Port the `.lrc`/embedded handling and the LRCLIB client. Leave out the Genius path: it scrapes lyrics pages, which Genius's terms don't allow. |

---

## Architecture

```
kyumus/                      (cargo workspace)
├── crates/
│   ├── kyumus-library/      scanner, folder watcher, tag read/write, SQLite index, import & organise
│   ├── kyumus-art/          cover extraction, disk + memory cache, palette extraction
│   ├── kyumus-player/       GStreamer playback engine, queue, gapless, output device control
│   ├── kyumus-gtk/          GTK4 + libadwaita application (the product)
│   └── kyumus-cli/          thin CLI over library + player (testing, scripting)
└── data/                   .desktop, metainfo, icons, GSettings schema, Flatpak manifest
```

**Key choices**

- **UI:** `gtk4-rs` + `libadwaita-rs`, with composite templates (Blueprint files compiled at build time). Plain gtk-rs subclassing is preferred over a framework like Relm4, because custom widgets (cover grid, now-playing view) are easier that way. Revisit after Phase 2 if the state plumbing gets painful.
- **Async:** a Tokio runtime on worker threads for scanning, decoding art and disk work. Results go back to the GTK main loop over `async-channel` and `glib::spawn_future_local`. Nothing blocks the UI thread.
- **Model:** GObject wrappers (`AlbumObject`, `TrackObject`, …) backed by SQLite queries, feeding `gio::ListModel` implementations that page lazily so a 100k-track library never loads into memory at once.
- **Tags:** `lofty`. **Watcher:** `notify`. **DB:** `rusqlite` with FTS5 for search and `rusqlite_migration`.
- **Art:** `image` for decoding and resizing into a disk cache of fixed sizes (e.g. 128, 256, 512 and full). Palettes come from k-means on a 64 px thumbnail, cached per album.
- **Playback:** `gstreamer-rs` with `playbin3` and an output sink chosen explicitly (see Phase 3).
- **Settings:** GSettings. Data and cache go under XDG dirs (`directories` crate).
- **Packaging:** Flatpak on the GNOME runtime is the main target. A cargo build should work for development.

---

## Phases

Each phase ends with a demoable build. Rough sizes assume one developer working part-time.

### Phase 0: Skeleton and spikes *(1–2 weeks)*: done 2026-11-28

> **Outcome** ([report](docs/phase-0-report.md)): exclusive ALSA output is bit-perfect from 44.1 to 384 kHz on the SMSL DAC, with per-track rate switching, including inside Flatpak (`--device=all`). PipeWire mode is limited by the system's `force-rate`/`allowed-rates` settings. Native DSD is deferred past v1: no DSF/DFF parser outputs `audio/x-dsd`. The cover grid works, but holding every texture costs 1.3 GB for 1,511 albums, so Phases 1–2 must cache and load lazily.

- Create the cargo workspace, CI (fmt, clippy, test) and a Flatpak manifest stub.
- **GTK spike:** one `GtkGridView` of covers from a local folder, to settle the Tokio ↔ GLib and GObject patterns early.
- **Bit-perfect spike** (the riskiest part, so it goes first):
  - `alsasink device=hw:X,Y` playing 16/44.1, 24/96 and 24/192 files, checking that the DAC reports each native rate.
  - The same through PipeWire with `default.clock.allowed-rates`, checking that the graph switches rate per track.
  - DSD: confirm what the GNOME runtime's GStreamer supports (native DSD vs. DoP) and decide whether DSD is in v1.
  - Confirm `hw:` device access works inside Flatpak.

**Exit:** a written decision on output strategy and DSD scope, plus a GTK window showing a scrolling grid of local covers.

### Phase 1: Library core *(3–4 weeks)*: core done 2026-11-28

> **Outcome** ([report](docs/phase-1-report.md)): incremental scanner, album/variant grouping, SQLite + FTS5 index, cover cache with palettes, watcher and `kyumus-cli library`. The real library (16,909 tracks) scans cold in 5.0 s and rescans in ~0.1 s. Covers are cached as 256/512 px JPEG rather than WebP: the `image` crate only encodes lossless WebP, which is far larger.

- Scanner: walk the configured folders in parallel and read tags and stream info (codec, bit depth, sample rate, channels, duration) with `lofty`. Incremental rescans use mtime and size.
- SQLite schema: files, tracks, albums, artists, composers, genres and artwork, plus an FTS5 search index.
- Album grouping that handles real-world mess: album artist vs. track artist, compilations (ported alias logic), multi-disc sets, and the same album in two formats or resolutions (shown as one album with format variants).
- Live updates: `notify` watcher with debouncing, so files added, removed or changed show up without a rescan.
- Artwork: folder images (`cover.jpg`, `folder.jpg`, `front.*`, also one level up for multi-disc sets), falling back to embedded pictures when the folder image is missing or broken. Pre-scaled into a disk cache (e.g. 256 and 512 px WebP), with a palette per album.
- `kyumus-cli library add|scan|stats|albums|album|search|watch`.

**Exit:** a 50k-track library scans cold in under 2 minutes and rescans in seconds. Grouping is correct on a test corpus that includes compilations, multi-disc classical sets and mixed-resolution albums.

### Phase 2: GTK shell and browsing *(4 weeks)*: done 2026-11-28

> **Outcome** ([report](docs/phase-2-report.md)): all sections, album/artist/composer/genre pages, works, search and the bounded cover pipeline are built. At 100k tracks the grid scrolls with 99% of frames under 16.7 ms, every page opens in under 100 ms, search takes under 16 ms, and memory stays at about 400 MB.

- An `AdwApplication` with `AdwNavigationSplitView`. Sidebar sections: **Albums** (the default), **Artists**, **Composers**, **Genres**, **Tracks**, **Playlists**, and **Import**.
- **Albums:** a large-tile cover grid, sortable (recently added, artist, year, title) and filterable by format (Hi-Res, CD quality, lossy).
- **Album page:** a large hero cover, a blurred cover backdrop, accent colours taken from the art, Hi-Res badges (24/192 etc.), format variants, and the track list with per-track stream info.
- **Artist and composer pages:** discography grids, and for classical, works grouped across recordings.
- **Search:** instant search across everything using FTS5.
- Image pipeline: load only on-screen and nearby tiles from the disk cache into a bounded texture cache, with a fade-in and placeholders of the right size so grids never jump. Phase 0 measured 1.3 GB with every cover resident, which is the reason for the bound.

**Exit:** with a 100k-track library, the album grid scrolls at 60 fps, any page opens in under 100 ms, and search results appear as you type.

### Phase 3: Playback *(4–5 weeks)*: done 2026-11-28

- A `kyumus-player` engine on `playbin3`: play queue, gapless playback (`about-to-finish` → next URI), seeking, shuffle and repeat, and resuming where you left off.
- **Quality-first output.** Each option is chosen in Preferences → Playback:
  - **Bit-perfect mode:** no software volume, no ReplayGain, no resampling, no mixing. The output is whichever the Phase 0 spike chose: PipeWire with per-track rate switching (guided setup explains `allowed-rates`), or exclusive ALSA `hw:` output.
  - **Standard mode:** the system default output, with software volume and optional ReplayGain (track/album).
  - Output device picker, using `GstDeviceMonitor`.
  - DSD files play converted to PCM (shown as such in the signal path). Native DSD/DoP is post-v1 (needs a custom DSF/DFF parser element).
  - PipeWire mode is labelled "rate-matched" unless stream volume and exclusivity can be confirmed.
- Signal-path readout in the now-playing view: *FLAC 24/192 → hw:1,0 24/192 (bit-perfect)*. If resampling or format conversion happens, show it in amber.
- MPRIS2 via `mpris-server` so media keys, GNOME Shell and KDE Connect work.
- UI: a bottom bar with the current track and a large now-playing page with full-bleed art and colour-adaptive controls. Queue view with drag to reorder.

**Exit:** gapless album playback works. With bit-perfect mode on, an external DAC shows the native sample rate changing per track, and MPRIS works.

> **Outcome** ([report](docs/phase-3-report.md)): queue, gapless engine, resume, bit-perfect/rate-matched/standard modes with ReplayGain, signal-path badge, MPRIS, player bar, now-playing sheet and queue are built. From the app, eight test tones (44.1–384 kHz) reached the SMSL DAC each at its own rate, bit-perfect and gapless, and `playerctl` controls it. A playbin3 quirk (a seek after the hand-over lands in the next file) is worked around. GStreamer 1.28 now demuxes DSF to `audio/x-dsd`, so native DSD may be reachable after v1.

### Phase 4: Import and organise *(3 weeks)*: done 2026-11-28

- **Import Qobuz purchases:** choose a zip or folder downloaded from qobuz.com. Kyumus unpacks it, reads it and shows a preview (cover, tracks, quality), then files it into the library with the naming template. Booklet PDFs are kept and shown on the album page.
- **Import anything else** the same way: folders or zips of FLAC, ALAC, MP3 and so on.
- **Organise:** naming templates with a live preview (ported syntax), dry run, then move or copy with undo. Duplicate detection: the same album at a lower resolution offers "replace" or "keep both as variants".
- **Tag editor:** per track and per album (bulk), covering the classical fields. Writes go through `lofty` with a backup of the original tags.
- **Artwork:** replace or add covers from a file. Missing covers can be fetched from the [Cover Art Archive](https://coverartarchive.org/) using MusicBrainz release IDs from tags, with the user confirming the choice.
- **ReplayGain scan** (EBU R128) for use in standard mode. Results are written to tags only if the user opts in.

**Exit:** a Qobuz purchase zip goes from Downloads to a correctly named, tagged, browsable album in under a minute, with no manual steps beyond confirming.

> **Outcome** ([report](docs/phase-4-report.md)): a 509 MB purchase zip goes from Downloads to a named, indexed album page in about 14 s, with one click on Import. Built: an Import page with a preview, duplicate handling (keep both, replace or skip, defaulting by quality) and booklets; qobuz-dl-compatible templates with a live preview; Rename Files; a tag editor covering classical fields; covers from a file or the Cover Art Archive; and EBU R128 ReplayGain that writes tags only on request. Every change is journaled and can be undone. Found and contained a Phase 3 playbin3 teardown deadlock that could freeze the UI.

### Phase 5: Polish and lyrics *(3 weeks)*

- **Lyrics:** embedded lyrics and `.lrc` files, plus optional lookup via LRCLIB. A synced view highlights the current line and auto-scrolls.
- **Playlists:** create, edit and reorder. M3U/M3U8 import and export. Smart playlists (e.g. "Hi-Res added this month").
- Motion: shared-element transition from a grid cover to the album hero, a crossfade on art changes, `prefers-reduced-motion` respected.
- Light, dark and high-contrast themes are all checked. Accent colour can follow the cover art or the system accent.
- Keyboard: full navigation, plus a shortcuts window (`GtkShortcutsWindow`).
- Accessibility: labels on every control, screen-reader checks with Orca.
- Translations via gettext.

> **Outcome** ([report](docs/phase-5-report.md)): playlists with drag or keyboard reordering, M3U/M3U8 import and export, and smart playlists built from rules (format, recently added, genre, artist, composer, years). Playlists follow files that Kyumus renames or imports. Lyrics come from a sidecar `.lrc`, embedded tags or, if switched on, LRCLIB. They are cached and shown in a synced view that highlights and scrolls with the music; clicking a line seeks. Covers fly from the grid into the album page, art changes crossfade, and both are skipped when animations are off. There is an Appearance page (system, light or dark style; accent from the cover or the system), and high contrast was checked. An AT-SPI audit found no unnamed controls on the main screens. All 278 UI strings go through gettext and were checked with a test French catalog. Not done: listening with Orca itself, and no translations are shipped yet.

### Phase 6: Release *(2 weeks)*

- Flathub-ready manifest and metainfo with screenshots. Portal-based access to music folders, and device access for `hw:` output.
- Crash and error reporting stays local (log file plus "copy diagnostics" in About).
- Version 1.0.

> **Outcome** ([report](docs/phase-6-report.md)): version 1.0.0. The Flatpak manifest builds with no network access, using a crate list generated from `Cargo.lock`. Its permissions are narrowed and documented, and it now owns the MPRIS name it was missing. Added: an app icon, AppStream metainfo that validates, and five screenshots taken from an invented demo library in a headless compositor. Diagnostics stay local: a rotating log, panic backtraces with a notice on the next start, and a report in About → Troubleshooting with home paths shortened to `~`. Checked inside the sandbox: ALSA devices and PipeWire settings are visible. Not done, because they need the maintainer: a public repository matching the app ID (Flathub's linter fails until it exists), a git source and tag in the manifest, and the Flathub submission itself.

### Phase 7: CD ripping *(3–4 weeks)*: done 2026-11-29

When a CD drive is attached, the Import page can rip any inserted audio CD to a bit-perfect copy and file it into the library like any other import. Some discs will be old or rare, so the rip keeps everything the disc and the release can tell us: catalogue numbers, barcodes and production details as well as titles.

- **Drives and discs:** the Import page shows a CD section while a drive is connected (USB drives come and go), and the disc's tracks and lengths as soon as one is inserted. Eject from the app.
- **Secure, bit-perfect reading:** libcdio-paranoia at full paranoia, re-reading sectors until reads agree, defeating the drive cache, and correcting the drive's read offset (from the AccurateRip drive database, or measured from a disc AccurateRip knows). No resampling or processing: 16-bit/44.1 kHz in, the same samples out.
- **Verification:** AccurateRip v1/v2 checksums per track, with the confidence shown (how many other rips match). For discs AccurateRip doesn't know, a test-and-copy pass compares two reads; rare discs often won't be in AccurateRip, so this is the usual path for them.
- **Bit-perfect where possible:** on a scratched or worn disc, a sector that still disagrees after the retry limit is kept as best read, and the rip carries on. The track is marked unverified, the log records where the suspect samples are, and that track can be re-ripped on its own later (after cleaning the disc, or in another drive). Nothing unverified is presented as verified.
- **Output:** FLAC, with the decoded audio checked against the rip. Pre-emphasis flags, ISRCs and CD-Text are kept in tags. An EAC-style rip log, plus an optional cue sheet, is saved beside the files.
- **Metadata from the disc itself:** the media catalogue number (UPC/EAN barcode), each track's ISRC, every CD-Text field (titles, performers, songwriters, composers, arrangers, the disc message and genre), pre-emphasis flags, the full table of contents with pregaps and any hidden track before track 1, and whether there is a data session (enhanced CD). This needs no network and works for discs no database knows.
- **Metadata from MusicBrainz:** the disc ID is computed from the table of contents and matching releases are offered for the user to pick (only the disc ID and TOC are sent). The chosen release supplies the label, catalogue number, barcode, country, release and original dates, format and packaging, edition notes, and credits from its relationships: producers, engineers, mixing and mastering, studios, recording dates and performers per track. Covers come from the Cover Art Archive (front, back and booklet scans where it has them). Lookups stay optional, like the existing ones.
- **Manual entry for rare discs:** when no database knows the disc, the release fields (label, catalogue number, barcode, country, dates, edition, credits) can be typed in from the inlay before ripping finishes, and photos or scans of the inlay can be added as covers. Optionally, the TOC and entered details can be submitted to MusicBrainz through its website, so the next copy is recognised; Kyumus only opens the prefilled page and never submits on its own.
- **Where it's kept:** everything goes into standard tags (`LABEL`, `CATALOGNUMBER`, `BARCODE`, `ISRC`, `RELEASECOUNTRY`, `ORIGINALDATE`, `MEDIA`, `PRODUCER`, `ENGINEER`, `MIXER`, the MusicBrainz IDs and so on), so other players can read it too. The rip log also records the raw TOC, CD-Text and drive details, so the disc can be identified again later. The tag editor gains these release fields, and the album page gains a Release Details section showing them.
- **Filing:** the existing import pipeline handles naming templates, duplicates (keep both, replace or skip) and undo. Ripping can be cancelled, and leaves nothing half-filed behind.
- **Flatpak:** `--device=all` already covers `/dev/sr*`, and `--share=network` covers the lookups. No new permissions.
- **Not supported:** copy-protected discs. Kyumus won't try to circumvent protection, in line with its rule on Qobuz streams.

**Spike first:** whether to bind libcdio-paranoia directly (no maintained Rust crate) or drive `cd-paranoia`, and how offset correction and AccurateRip fit with either. GStreamer's `cdparanoiasrc` does neither, so it is unlikely to be enough on its own. Test drive: an LG GT32N over USB, which can't report C2 errors, so verification rests on re-reads and AccurateRip.

**Exit:** insert a CD; within one confirmation it becomes a correctly tagged, AccurateRip-verified FLAC album in the library, with a rip log, and every track's checksum matches AccurateRip where the disc is in its database. The barcode, ISRCs and CD-Text read from the disc, and the label, catalogue number and credits from the chosen release, are all in the tags and shown under Release Details. A disc no database knows still rips, verified by two matching reads, with whatever was typed in from its inlay.

> **Outcome** ([report](docs/phase-7-report.md)): insert a CD and the Import page shows it. The rip dialog looks it up on MusicBrainz (only after asking once) and offers the matching releases. It fills in label, catalogue number, barcode, country, dates, edition and track titles, all editable. The rip uses libcdio-paranoia with the drive's offset, which is measured from AccurateRip and stored per drive. Each track is verified against AccurateRip, or by two identical reads when AccurateRip can't confirm it, and the decoded FLAC is checked against what was read. Then it's filed through the usual import. Files are tagged with release details and credits (producers, engineers, studios, instruments, composers, lyricists, ℗/©), plus a rip log, cue sheet, front cover and every Cover Art Archive scan. Release Details on the album page and 12 new tag editor fields show them. The test disc ripped in 13 minutes with all 15 tracks AccurateRip-accurate, from the command line and from the app. The Flatpak bundles libcdio and libcdio-paranoia and needs no new permissions. Not done: offsets from AccurateRip's drive database (measured instead), credits and inlay scans in the rip dialog, ripping hidden audio before track 1, and testing on a damaged or unknown disc.

**Total:** roughly 5–6 months part-time for Phases 0–6.

---

## Design direction

- **Art first.** Covers are the main navigation surface. Grids use large tiles (≥180 px, scaling up), the album page hero is 300–400 px, and the now-playing view is full-bleed. Text sits on the art only with a scrim.
- **Colour from the music.** Drive the page accent and the backdrop gradient from each cover's palette, and keep WCAG contrast for text.
- **Quiet chrome.** libadwaita defaults, flat header bars that blend into the content, and no borders where spacing does the job.
- **Quality is visible but restrained.** Small Hi-Res badges on tiles, with the full signal path one click away.
- **Adaptive.** Breakpoints for phone width (single column, bottom-sheet player) up to wide desktop (sidebar + content + queue pane).

---

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| Bit-perfect output depends on the system's PipeWire/ALSA setup and on the Flatpak sandbox. | Users see resampling when they expected none, or exclusive output fails under Flatpak. | Spike in Phase 0. The signal-path readout makes problems visible, and a guided setup page explains the PipeWire settings. |
| DSD: no GStreamer DSF/DFF parser outputs native `audio/x-dsd` (confirmed in Phase 0). | Native DSD slips past v1. | v1 plays DSD converted to PCM. Post-v1: a Rust GStreamer element for DSF/DFF → `audio/x-dsd` (native) or DoP. |
| Library scale (100k+ tracks) | Slow scans, janky grids. | Lazy, paged list models backed by SQLite. Incremental rescans. Performance targets in the exit criteria. |
| Messy tags in real libraries | Albums split or merged wrongly. | Port the proven qobuz-dl grouping logic, build a test corpus of awkward cases, and offer a "merge/split album" fix in the UI. |
| GTK on Rust: async plus GObject subclassing has a learning curve. | Slower Phases 2–3. | The Phase 0 GTK spike settles the patterns early. |

---

## Later: Qobuz integration (if credentials are granted)

Ask Qobuz for official API access at api@qobuz.com in parallel with v1. If it is granted, the earlier Qobuz design returns as a separate stream on top of the finished player:

- a `qobuz-api` crate (signing and auth, but with Kyumus's own app ID and secret, never ones scraped from the web player)
- browsing Qobuz feeds and the Qobuz Library alongside local music
- streaming through the same bit-perfect engine
- offline listening and purchase downloads, within whatever terms the credentials come with

Keep the player's source abstraction general (local file URI vs. remote stream) so this slots in without reworking Phase 3.

Other post-v1 candidates: UPnP/DLNA renderer output, CUE sheet support, MusicBrainz-assisted tagging, Windows and macOS builds.

## Prior art to study

- GNOME Circle apps built with gtk-rs: **Amberol** (cover-derived colour, a minimal player), **Shortwave** and **Fragments** (libadwaita patterns, Flatpak packaging).
- **Strawberry** and **DeaDBeeF**: library grouping edge cases and ALSA/PipeWire output options on Linux.
- [qobuz-dl](https://github.com/Sei969/qobuz-dl), a separate project: tag conventions and naming templates.

## Immediate next steps

1. Build a small test corpus of awkward albums (compilation, multi-disc classical, mixed resolution, a Qobuz purchase zip).
2. Start Phase 1: tag-based scanner and SQLite index in `kyumus-library`, and the disk cover cache in `kyumus-art`.
3. Email api@qobuz.com to ask about API access for the later Qobuz stream.
