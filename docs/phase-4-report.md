# Phase 4 report: Import and organise

Date: 2026-11-28. Branch `phase-4`. Same machine as before. All import, rename and tag tests used copies in a scratch folder. The test album was a stand-in purchase zip: a copy of *Dominique Fils-Aimé – Nameless* (24/88.2, from `1_Qobuz`) plus a placeholder booklet PDF. No real library folder, Downloads folder or app data was touched.

## What was built

**`qobux-import` (new crate)**
- **Naming templates** (`template.rs`) use qobuz-dl's syntax.
  - **Variables:** `{album_artist}`, `{album_title}`, `{year}`, `{bit_depth}`, `{sampling_rate}`, `{track_number}`, `{disc_number}`, `{version_tag}`, `{label}`, `{barcode}` and others, 26 in all with qobuz-dl's aliases.
  - **Syntax:** `{{`/`}}` escape braces, and `/` makes subfolders.
  - **Cleaning:** each path part is cleaned as qobuz-dl's `clean_filename` does: Unicode NFC, optional "portable" character replacement, empty brackets dropped, separators merged, and parts over 120 characters shortened.
  - Unlike qobuz-dl, trailing dots are kept, so "R.E.M." survives.
- **Sources** (`source.rs`): a zip or a folder.
  - **Unpacking:** zips are unpacked into `<music folder>/.qobux-import/<pid>-<time>/`, which is on the same disk as the library, so filing is a rename.
  - **Zip safety:** entries that would escape the folder are skipped, as are symlinks.
  - **Reading:** files are sorted into tracks, images, booklets (PDF) and extras (cue, log, txt, lrc), and tags are read in parallel.
  - **Grouping:** albums are grouped with the library's own grouping (`Library::import_groups`) and matched against the index by grouping key (`album_by_key`), so "already in the library" means exactly what the album grid would show.
  - **Cleanup:** staging folders left by a run that died are removed on the next import.
  - **Watcher:** the library watcher ignores `.qobux-*` folders.
- **Plans** (`plan.rs`) map every file to its destination:
  - tracks by the track template (the multi-disc one when there's more than one disc);
  - the chosen cover as `cover.<ext>`, picking files named cover/folder/front first, then the largest image;
  - booklets and extras under their own names.
  - Clashing names get " (2)". "Keep both" adds a quality suffix such as `[24-88.2]` to the folder.
  - `without_noops()` drops files already in the right place.
- **Apply and undo** (`apply.rs`):
  - **Modes:** copy, move, or move-from-unpacked.
  - **Never overwrites:** conflicts are checked first and again per file. Copies go through `.qobux-part` names. A failure part-way undoes what was done.
  - **Journal:** each change records a JSON journal in the data folder that undo replays backwards. It records:
    - moved and copied files;
    - folders created, and old folders that a move emptied and removed;
    - folders, zips and covers sent to the trash, which undo restores from it;
    - old tag values.
  - Undoing a zip import deletes the imported files rather than "moving them back" into a staging folder that no longer exists.
- **Tags** (`tags.rs`):
  - **Fields:** title, artist, album, album artist, composer, conductor, performers, work, movement, movement number, genre, date, track and disc number/total, label, comment, and the four ReplayGain fields.
  - Multi-value fields are entered separated by "; ".
  - **Writes:** only changed fields are written, and their old values go into the journal first.
  - **ID3:** Label maps to TPUB, since lofty has no label frame for ID3v2.
- **Artwork** (`artwork.rs`):
  - **Setting a cover:** a cover is checked (it must decode and be at least 100 px) before anything changes. The old folder cover goes to the trash.
  - **Online lookup:** the MusicBrainz release tagged in the files is used first, then a MusicBrainz search by barcode, then by artist and title (score ≥ 90). The image comes from the Cover Art Archive at 1200 px.
  - **What is sent:** the request carries no user details (a generic user agent), only the album's release ID, barcode or artist and title.
  - **Busy server:** MusicBrainz 503s are retried with back-off.

**`qobux-player`**
- `loudness.rs`: EBU R128 analysis for ReplayGain 2.0, with −18 LUFS as the reference.
  - **Pipeline:** GStreamer decodes (so DSD works too) through an appsink, and the `ebur128` crate measures integrated loudness and sample peak.
  - **Tracks** are measured in parallel. **Album loudness** combines the tracks' histograms.

**App (`qobux-gtk`)**
- **Import page:**
  - **Candidates:** zips and folders of music in Downloads, newest first, with track count, size and date.
  - **Other ways in:** Open Zip…, Open Folder…, and drag and drop onto the page.
  - **Preview dialog:**
    - cover, title, artist, year, track count, length, quality, "booklet", the track list;
    - "Goes to", with the exact folder and file names.
    - When the album is already in the library it says how the qualities compare and offers Keep Both, Replace or Skip. The default is Replace for a better copy, otherwise Skip.
    - For folders there is a choice to keep the original. For zips there is "Move the zip to the trash afterwards"; trashing the zip is journaled, so undo brings it back.
  - **After importing:** a progress bar, then the album's page opens once it is indexed.
  - **Recent Changes** lists imports, tag edits, cover changes, renames and ReplayGain writes, each with Undo.
- **Album page:**
  - a **Booklet** button opens the PDF (one button per booklet when there are several);
  - the ⋮ menu gains Edit Tags…, Change Cover…, Find Cover Online…, Measure Loudness… and Rename Files…, all acting on the copy shown.
  - After a change the page refreshes in place, and a toast offers Undo.
  - **Tag editor:** album-wide fields apply to every track. A field that differs between tracks is shown as "mixed" and is left alone unless edited. Below that, each track's own fields sit in an expander.
  - **Cover:** the image is shown with its size before anything is replaced.
  - **Loudness:** shows LUFS, gain and peak per track and for the album. "Write Tags" is the opt-in; nothing is written without it.
  - **Rename Files:** previews the folder change and each file's new name, refuses if a name is taken, and removes old folders left empty.
- **Preferences → Organise:**
  - import destination (one of the music folders);
  - trash zips after import;
  - the three templates with a live preview on a sample album (an error is shown and the template isn't saved until fixed);
  - portable names, Reset, and a variables reference.
- **Development options:** `--open import:PATH`, `confirm:` (press the dialog's main button), `action:album.NAME`, `wait:MS` and `prefs:organise`.

**CLI**
- `import [--dry-run] [--copy] [--existing keep-both|replace|skip] [--folder T] [--track T] PATH`, and `import --undo`, which undoes the latest change of any kind.
- `tags show|set --set FIELD=VALUE FILE…`.
- `cover set DIR IMAGE` and `cover find DIR [--out F] [--save]`.
- `replaygain DIR [--write]`.

**Flatpak:** the music folder is now read-write, and Downloads and network access were added (import, tag writes and cover lookup need them).

## Exit criterion

| Criterion | Result |
|---|---|
| A Qobuz purchase zip goes from Downloads to a correctly named, tagged, browsable album in under a minute, with no manual steps beyond confirming | **Met.** 509 MB zip (8 × 24/88.2 FLAC, cover, booklet): <ul><li>listed on the Import page;</li><li>preview;</li><li>Import;</li><li>filed as `Dominique Fils-Aimé/Nameless (2018)/01 - Strange Fruit.flac …` with `cover.jpg` and the booklet;</li><li>indexed, and its album page opened.</li></ul>The scripted GUI run took 13.8 s end to end, including 9 s of fixed waits in the script. The CLI import of the same zip took 0.15 s after unpacking. |

## Problems found and fixed

- **Undo picked the wrong entry.** Journal file names changed format mid-phase, and sorting by name put the newer ones first. Undo then reverted the import instead of the tag edit just made.
  - Journals are now ordered by their time and the file's modification time, and file names are unique to the nanosecond.
- **Undoing a zip import recreated the staging folder** and moved 500 MB back into it.
  - Moves out of an unpacked zip are now journaled as additions, which undo deletes.
- **lofty added `ENCODER=<vendor>` to FLACs.** Converting Vorbis comments to its generic tag turns the vendor string into an encoder field.
  - It is now removed unless the file really had an `ENCODER` field.
  - **Checked on a real Qobuz FLAC:**
    - decoded audio is bit-identical (`flac -d | md5sum`);
    - the cover picture block is untouched;
    - undo restores every value.
  - lofty rewrites the comment block, so field order and the padding block's position can change.
- **The Portable Names subtitle** contained `<` and `>`, which were parsed as markup. It is now escaped.
- **Playback engine deadlock** (from Phase 3, found here because the test suite hung):
  - **What happens:** going from PLAYING to READY while playbin3 has the next file queued can deadlock inside GStreamer 1.28. A streaming thread's pad probe and the state change take two locks in opposite orders.
  - **When it can happen:** any seek, "play this track" or Stop in the last seconds of a track. It froze the main thread, so the whole UI.
  - **How often:** 6 of 20 runs of the seek-after-handover test.
  - **Fix:** in that state the engine now retires the pipeline. The old one is stopped on a background thread, waiting at most 1 s, and a fresh one is built. A generation number stops a retired pipeline's `about-to-finish` from touching the queue.
  - **Result:** no freezes in 450+ runs.
  - **What remains:** in about 1 in 150 runs GStreamer still deadlocks in the retired pipeline, and the following track then stalls. The UI stays responsive, and the test reports that run as a failure rather than hiding it.
- **MusicBrainz rate limiting:** a second search within a few seconds got HTTP 503. Searches now back off and retry up to three times, then say "busy; try again in a minute".

## Notes and limits

- **Trash in Flatpak:** the `trash` crate writes to `~/.local/share/Trash`, which the sandbox can't see. Replace and cover changes will fail with a clear error there until Phase 6 moves to the trash portal.
- **DSF tags** are still not readable or writable through lofty, so the tag editor shows "These files can't be edited" for DSD albums. Import and rename work.
- **Renaming** refuses when a destination name is taken, including the case where two files swap names. That's rare, and it's reported rather than worked around.
- **Undo order:** undo can be run on any change from Recent Changes, not only the latest. Undoing an older tag edit after a newer one restores the older values, as asked.
- **Not checked by hand:**
  - drag and drop onto the Import page;
  - the file chooser buttons;
  - "Use This Cover" in the GUI. Setting a cover is tested in code, but pressing it here would have sent the scratch copy to a trash folder outside the scratch area.
  - The cover was found by search, because this album isn't tagged with a MusicBrainz ID or barcode.

## Verification

- `cargo test --workspace`: all 79 pass. New tests:
  - templates (4);
  - cover choice and common folder;
  - stale staging cleanup;
  - image detection and query escaping;
  - version splitting;
  - zip import as a second copy, with refused overwrite and undo;
  - folder move and undo;
  - tag edits with multi-value fields, label mapping and undo;
  - cover from bytes (rejecting bad and tiny images) and undo;
  - reorganise, including emptied folders and no-op plans;
  - EBU R128 on sines of known level (−20 and −10 dBFS measure −20/−10 LUFS ±0.3, peak 0.1).
- **ReplayGain against ffmpeg:** for the real album, ffmpeg's `ebur128` filter gives −10.5 LUFS on track 5, against our −10.47. All 8 tracks took 466 ms on 24 cores.
- `cargo clippy --workspace --all-targets`: clean.
- **Screenshots:**
  - the Import page;
  - the preview with the duplicate choice;
  - the imported album page with the Booklet button;
  - the tag editor;
  - the loudness results and, after writing, the Undo toast;
  - the rename preview and the renamed album;
  - the online cover confirmation;
  - Preferences → Organise.
