# Phase 7 report: CD ripping

Date: 2026-11-29. Branch `phase-7`. Same machine as before.

- **Drive:** an LG GT32N ("HL-DT-ST DVDRAM GT32N", firmware AS01) over USB, at `/dev/sr0`.
- **Test disc:** Michelle Shocked, *The Texas Campfire Tapes* (Cooking Vinyl COOKCD 002, 1987): 15 tracks, 37:31, with no MCN, ISRCs or CD-Text on the disc.
- **Kept away from real data:**
  - The disc was only read.
  - Rips, libraries, settings and offsets went to scratch folders (`--data-dir`, a scratch music folder).
  - GUI runs used a headless compositor on a private D-Bus session.
  - The Flatpak was built but not installed.

## What was built

### `kyumus-cd`: reading the disc

- **Bindings to libcdio and libcdio-paranoia** (`sys.rs`, the only unsafe code; the crate otherwise denies it).
  - No maintained Rust crate exists, and GStreamer's `cdparanoiasrc` does no offset correction or verification. The spike confirmed this.
- **What is read from the disc:**
  - **Table of contents:** pregaps, hidden audio before track 1, data tracks (enhanced CD), pre-emphasis and copy flags.
  - **Codes:** the media catalogue number (barcode) and ISRCs.
  - **CD-Text:** every field, album-wide and per track.
  - **The drive:** vendor, model and firmware.
  - **Speed:** `Disc::read_toc` takes about 0.1 s. `read_codes` is slow: the drive scans the subchannel, about a second per track even when the disc has no codes (14.5 s for ISRCs and 4 s for CD-Text on this disc). The Import page shows the disc from the TOC and enables Rip once the codes are in.
- **Disc IDs:** MusicBrainz (checked against libdiscid's test vector), FreeDB, and the AccurateRip ID and URL.
- **Secure reads:**
  - full paranoia, 20 retries per sector;
  - read offset correction in samples, with silence beyond the disc's edges (no overread);
  - per-sector events (corrections, read and cache errors);
  - sectors never verified are recorded as suspect;
  - cancellable.
- **AccurateRip:**
  - v1 and v2 checksums, with the first and last track rules;
  - parsing of the `dBAR` record;
  - matching per track, with confidence;
  - a sliding offset search.
- **Drive offsets** (`offsets.rs`):
  - **Calibration:** read a short track from the middle of a disc AccurateRip knows, and search ±10 sectors.
  - **Choosing:** one disc can match at several offsets (another pressing is shifted). The one nearest zero is used, and it counts as confirmed once a different disc matches at it too.
  - **Manual:** an offset set by hand is never replaced.
  - **Storage:** per drive model, in `drive-offsets.json` in the data folder.
  - **On the test disc:** +103 (15 rips) and +1902 (24 rips, another pressing). +103 was chosen; it is the GT32N's published offset.
- **MusicBrainz** (`musicbrainz.rs`):
  - **Lookup:** by disc ID, with the TOC sent too for fuzzy matches. Then the chosen release in full: label, catalogue number, barcode, country, release and original dates, format, edition (MusicBrainz's disambiguation), packaging, type and status, language and script, ASIN.
  - **Credits from relationships:** producers, engineers, mixing, mastering, studios ("recorded at" with its date), instruments and vocals per recording, composers, lyricists and arrangers from the works, and ℗/© holders.
  - **Etiquette:** one request a second, and waiting as long as `Retry-After` asks on 503 or 429. The first run hit three 503s in a row, which is what prompted this.
  - **What's sent:** the user agent names Kyumus and its project URL, and nothing personal is sent.
  - **Unknown discs:** `submit_url` builds MusicBrainz's prefilled "attach this TOC" page, which the user can open. Kyumus never submits anything.
- **Metadata model** (`meta.rs`):
  - `AlbumMeta` and `TrackMeta` hold all of the above.
  - `from_disc` builds them from CD-Text, ISRCs and the MCN when nothing is looked up, filling gaps with "Unknown Album" and "Track N".
  - After a lookup, the disc's own codes and flags take precedence over what the database says.

### `kyumus-player`: FLAC

- `flac::encode` feeds the samples through GStreamer's `flacenc` (libFLAC, level 8).
- `flac::verify` decodes the file and compares it with the samples that were read. A test confirms that changing a single bit, or dropping one frame, fails the check.

### `kyumus-import`: from disc to album

- **`cdrip::rip`, for each track:**
  - Read with offset correction.
  - Check against AccurateRip. If it doesn't match, read again, up to four times, until two reads agree with no suspect sectors. If none agree, the read with the fewest suspect sectors is kept and the track is marked **not verified**.
  - Encode, then verify by decoding.
  - Tag.
  - Report progress, including each track's verdict as it finishes.
  - **Re-ripping:** a rip can be limited to some tracks, which re-rips them into the same folder and adds to the log.
- **Tags** are written as Vorbis comments under the names Picard uses:
  - `LABEL`, `CATALOGNUMBER`, `BARCODE`, `RELEASECOUNTRY`, `DATE`, `ORIGINALDATE`, `MEDIA`, `RELEASETYPE`, `RELEASESTATUS`, `EDITION`, `PACKAGING`, `ASIN`, `ISRC`;
  - `COMPOSER`, `LYRICIST`, `WORK`, `PRODUCER`, `ENGINEER`, `MIXER`, `ARRANGER`, `PERFORMER` ("Name (instrument)"), `COPYRIGHT`;
  - studios as `RECORDED_AT` and similar;
  - the MusicBrainz IDs, `MUSICBRAINZ_DISCID`, and `PREEMPHASIS` for tracks flagged with pre-emphasis.
  - The encoder's vendor string is kept.
- **Rip log**, covering:
  - the drive, offset, read mode and output format;
  - the disc IDs and the TOC as a table with sectors and flags;
  - the barcode as read and the release's details;
  - CD-Text;
  - for each track: the CRC32 of every read, the AccurateRip v1 and v2 checksums, the read events, any suspect positions, and the verdict.
- **Cue sheet**, recording the catalogue number, ISRCs, `PRE`/`DCP` flags and disc IDs.
  - Importing renames tracks, so `apply` now rewrites a cue's `FILE` lines to the new names. It journals the old text as a new `Rewrote` step, so undo restores it.
  - Found during the end-to-end test: the cue pointed at the staging names.
- **Artwork:** the Cover Art Archive front at full size, plus every other scan (back, booklet pages, the disc) as "scan back 01.jpg", "scan booklet 02.jpg" and so on. The existing import keeps these beside the album.
- **Filing:** the rip goes to `<music folder>/.kyumus-import/cd-<disc id>`, and then through the existing import: naming templates, duplicates, undo. In this mode files are moved and the empty staging folder is removed. A cancelled rip deletes its staging folder.
- **Tag editor:** 12 new fields: catalogue number, barcode, release country, original date, media, producer, engineer, mixer, copyright (album-wide), and lyricist, arranger, ISRC (per track).
- **`tags::release_details`** reads them all back for display, including studios and other credits, from FLAC or from standard fields in other formats.

### The app

- **Import page, Audio CD section:**
  - shown while a drive is attached; it checks for drives and discs every 2 s using sysfs, without touching the drive;
  - shows the disc's tracks and length from the TOC straight away, then its CD-Text title;
  - Eject, Rip…, and Import Rip… for a finished rip that wasn't imported.
- **Rip dialog, Look Up:**
  - The first time, it asks before sending anything, then remembers the answer (`cd_online` in the import settings).
  - If several releases match, you pick one, or "None of these (use what's on the disc)".
  - If none match, there's an "Add to MusicBrainz" link.
- **Rip dialog, other sections:**
  - **Album:** editable title, artist, dates, label, catalogue number, barcode, country, edition and genre.
  - **Tracks:** editable titles and artists.
  - **Ripping:** the read offset (measured automatically when unknown and AccurateRip knows the disc, or typed in), and how tracks will be verified.
  - Rip stays disabled until the release details have loaded.
- **Progress:** current track, overall bar, and each track's state (percent, Saving, then "Accurate (matches N other rips)", "Verified by reading twice" or "Not verified"). Stop cancels.
- **When finished:** a summary; "Rip Unverified Tracks Again" if any track wasn't verified; "Import…", which opens the usual import preview.
- **Album page:** a collapsed Release Details row (label · catalogue number · date · country), listing every release field and credit. Values can be selected and copied.
- **Development options:** `--open cd:` opens the rip dialog for the disc in the drive; `--open press:LABEL` clicks a button.

### Command line

- `kyumus-cli cd info [--online] [--save disc.json]`
- `cd lookup [--disc disc.json] [--release ID]`
- `cd offset [--track N | --set N]`: stores the result.
- `cd rip --track N --offset N out.wav`: a single track, from the spike.
- `cd import [--release ID] [--offline] [--offset N] [--tracks 3,7] [--to DIR | --rip-only DIR] [--eject]`

### Flatpak

- New modules: libcdio 2.4.0 and libcdio-paranoia 10.2+2.0.2, from their GitHub release tarballs pinned by SHA-256. They're configured without their command-line tools, and `*.la` files are cleaned up.
- `cargo-sources.json` was regenerated: `sha1` and `pkg-config` are new.
- **Permissions:** no new ones. `--device=all` already covers `/dev/sr*`, and `--share=network` covers the lookups; the reasons for both are now written down.
- **Results:** the offline build succeeded, and `kyumus` links to the bundled libraries in `/app/lib`. The manifest linter reports only the known `appid-url-not-reachable`.

## Results

### End to end, command line

`kyumus-cli cd import` with the offset still unknown:

- **Calibration:** measured +103 and stored it.
- **Lookup:** found the release.
- **Artwork:** fetched the front cover and 8 scans.
- **Rip:** 15 tracks in 13 minutes, about 2.9×.
- **Verification:** **every track matched AccurateRip v2**, confidence 36–37.
- **Filed** as `Michelle Shocked/The Texas Campfire Tapes (1986)/`, with the tracks, cover, scans, log and cue. The staging folder was removed.
- **Tags:** included label, catalogue number, barcode, country, dates, type, language, composer, lyricist, work, the editor and editing studio credits, ℗ Cooking Vinyl, and every MusicBrainz ID.
- **Cue sheet:** after undoing and importing again with the rename fix, all 15 `FILE` entries point at real files.

### End to end, the app

These ran headless, with the disc in the drive and the scratch data folder:

- **Import page:** the Audio CD section showed "15 tracks · 37:31" within 3 s. Rip was enabled once the codes were read, about 20 s later.
- **Rip dialog:**
  - The first time, it asked before looking anything up. With lookups allowed, it chose the Cooking Vinyl release and filled in every field.
  - Rip stayed disabled until the release details had loaded.
- **Full rip from the dialog:** **all 15 tracks accurate** (v2, 36–37), the same as the command line, with each verdict shown as its track finished.
- **Import Rip…:** opened the usual preview (cover, destination, tracks). Import moved everything into `Michelle Shocked/The Texas Campfire Tapes (1986)/`, removed the staging folder, and opened the album page.
- **Read twice, on real hardware:** an offline rip of track 15 had to compare two reads. They had identical CRCs, and its AccurateRip checksums equal those of the AccurateRip-verified online rip, so the unverified path still produced a bit-perfect copy.

Bugs found and fixed during these runs:

- The finished summary was blank: an `AdwStatusPage` inside a box collapses. It's now plain widgets.
- Its icon didn't exist in the Adwaita theme.
- "Import Rip…" did nothing until the codes had been read.
- Re-ripping a track whose title had changed left the old file beside the new one. Earlier files for a track are now removed first.
- The import preview was titled after the staging folder ("Import cd-3E_mQ…"); it's now "Import CD".
- After installing, the first lookup in the Flatpak failed with HTTP 503 from MusicBrainz. Minutes later the same requests (including the full release with all its relationships) returned 200 from the command line, so it was MusicBrainz throttling or under load. Lookups now back off for about a minute (2, 4, 8, 16, 30 s, or longer if `Retry-After` asks), say "MusicBrainz is busy; try again in a minute" when it still refuses, and the dialog offers Try Again after a failed lookup or release fetch.

### Tests

114 tests pass, and clippy has no warnings. New tests cover:

- the FLAC round trip and its failure cases;
- learning and confirming offsets;
- MusicBrainz JSON with credits;
- metadata from CD-Text;
- the cue sheet;
- the tag list;
- a tagged rip read back through `release_details` and the tag reader;
- CRC32;
- rewriting cue `FILE` lines.

## Not done, or different from the plan

- **Offsets** are measured rather than taken from AccurateRip's drive database. That database is a separate download with its own format. The measurement needs a disc AccurateRip knows; otherwise the offset can be typed in.
- **Unknown discs:**
  - The rip dialog edits album and track fields, but not credits; those can be added later in the tag editor.
  - Inlay scans aren't added in the dialog; use Change Cover, or drop images into the folder before importing.
- **Hidden audio before track 1** is recorded in the log but not ripped.
- **Only one disc was tested**, and AccurateRip knows it. So:
  - test-and-copy and "not verified" are covered by unit tests and code paths, but not by a real unknown or damaged disc;
  - the offset is still "found from one disc" until a second disc confirms it.
- **Translations:** the labels in Release Details come from the import crate and aren't translated yet.
