# Phase 3 report: Playback

Date: 2026-11-28. Branch `phase-3`. Same machine as Phases 0–2: SMSL USB DAC on `hw:0,0`, GStreamer 1.28.9, GTK 4.24, libadwaita 1.10. PipeWire is set to `force-rate 96000` and `allowed-rates [48000]`, and was left that way.

## What was built

**Engine (`qobux-player`)**
- **`Queue<T>`** is a pure, unit-tested play queue:
  - insert next, append, move and remove;
  - repeat off, all or one;
  - entries carry unique IDs, so the same track can be queued twice.
  - Shuffle reorders only the *upcoming* entries in place, so the queue view always shows what will really play. Turning shuffle off restores the original order, including anything added meanwhile.
- **`Engine`** drives `playbin3` from the GLib main loop:
  - **Gapless:** `about-to-finish` hands the next file to playbin on its streaming thread, and the bus's stream-start message confirms the switch.
  - **Controls:** play, pause, next, previous (restarts the track if more than 3 s in), seek, play index, volume and output switching. Switching output keeps the queue and the position.
  - **Events:** state, track, queue, signal path, ended and error, delivered to listeners on the main thread.
  - **Resume:** `restore` loads the saved queue *stopped*, so no device is opened at start-up (an exclusive `hw:` device stays free for other programs). Play then resumes at the saved position.
  - Resuming at a position prerolls paused, seeks, then plays, so the start of the track is never heard first.
  - **Signal path:** measured 0.4 s and 1.5 s after each track starts. DSD files are reported as "DSD converted to PCM at N kHz" rather than as a lossy float source.
- **Outputs:**
  - `Output::Null` was added (a real-time fake sink) for tests and headless runs.
  - `Output::id()`/`from_id()` give stable strings for the settings file.
  - Standard mode can add `rgvolume` (track or album) and `rglimiter` in front of the converter. Bit-perfect modes never get them.
- **Removed:** the Phase 0 `Player`. `qobux-cli play` now runs on the engine, and its output is unchanged.

**Library**
- `queue_tracks(ids)` returns full details (path, names, album, quality, art) in the order given, skipping IDs that are gone.
- **DSF:** lofty can't read DSF files, so their stream format now comes from the DSF header (rate, channels, length).
  - Quality shows as `DSD64`/`DSD128`.
  - `GROUPING_VERSION` 9 re-reads files on the next full scan.

**App (`qobux-gtk`)**
- **Playback controller** (`playback.rs`):
  - wraps the engine and caches track details;
  - saves settings and the queue to `player.json` next to the index after changes (debounced), every 5 s while playing, and at shutdown;
  - restores the queue at start-up;
  - listeners unregister themselves when the page they update is gone.
- **Player bar:** an `AdwBottomSheet` bottom bar holding the cover, title and artist, previous/play/next, a seek bar with times, the signal-path badge, shuffle, repeat and volume. The bar is hidden until something is queued.
  - **Volume** is disabled in bit-perfect modes, with a tooltip saying why.
  - **Seeking** while dragging is coalesced (one seek per 80 ms).
- **Now-playing sheet** (click the bar or drag it up):
  - the album's art blurred full-bleed behind everything, with the album's accent colour;
  - a 340 px cover, title, artist and a link to the album;
  - large transport controls;
  - the badge plus the full signal path (source, device, verdict);
  - the queue: click to play, drag a row onto another to move it, × to remove, and Clear.
  - On narrow windows the columns stack.
- **Signal-path badge:**
  - green: `16/44.1 · Bit-perfect` on ALSA `hw:`, or `· Rate-matched` on PipeWire;
  - neutral: `· Unaltered` in standard mode when nothing is changed;
  - amber: the first conversion (`Resampled 44100 → 96000 Hz`, software volume, ReplayGain, DSD → PCM).
- **Album page:**
  - Play and Shuffle buttons, plus a menu with Play Next and Add to Queue for the whole album. All act on the copy currently shown.
  - Clicking a track plays the album from there; right-click or long-press offers Play Next and Add to Queue.
  - The playing track is highlighted.
- **Tracks table:** activating a row plays from it onward, in the table's current sort order (up to 1,000 tracks).
- **Preferences → Playback** (`Ctrl+,`):
  - **Mode:**
    - Standard (system);
    - Rate-matched (PipeWire);
    - Bit-perfect, one entry per ALSA card. A saved device that is unplugged stays listed.
  - **PipeWire guidance:** chosen with live `pw-metadata` values. On this machine it warns that `force-rate 96000` resamples everything.
  - **ReplayGain:** off, per track or per album. Standard mode only.
- **MPRIS** (`mpris-server` 0.11): play/pause/stop/next/previous, seek, set position, shuffle, loop status, volume, raise, metadata (title, artist, album, album artist, length, cover file) and position. A jump of more than 1.5 s is announced with `Seeked`.
- **Keys:**
  - `Ctrl+Space` plays or pauses;
  - `Ctrl+N` and `Ctrl+B` skip to the next and previous track;
  - the hardware media keys work too.
- **Development options:** `--open play:ALBUM_ID`, `--open sheet:` and `--open prefs:`. Screenshots now include open dialogs. `QOBUX_DEBUG=1` logs track changes and signal paths.

## Exit criteria

| Criterion | Result |
|---|---|
| Gapless album playback | **Met.** <ul><li>Integration test: three files at different rates play back-to-back from a single start with no stop between them.</li><li>Tracks queued mid-play are picked up.</li></ul> |
| DAC changes native rate per track in bit-perfect mode | **Met**, from the app on the SMSL DAC (`hw:0,0`). <ul><li>Eight tone files at 44.1, 48, 88.2, 96, 176.4, 192, 352.8 and 384 kHz each reached the hardware at their own rate, all bit-perfect (16-bit padded into 32-bit, 24-in-32 into 32).</li><li>`qobux-cli play` on the engine gives the same 8/8.</li></ul> |
| MPRIS works | **Met.** Tested with `playerctl -p Qobux`: <ul><li>status;</li><li>metadata (title, album, length);</li><li>next;</li><li>pause and play;</li><li>set position.</li></ul> |

## Problems found and fixed

- **A seek after the hand-over landed in the next file.** Once `about-to-finish` has given playbin3 the next URI, a flushing seek is applied to *that* file. Seeking to 3.5 s near the end of track 1 cut track 2 to ~170 ms.
  - For short files, `about-to-finish` comes early (1.7 s into a 4 s file), because the decoder runs ahead.
  - **Fix:** a seek while a hand-over is pending reloads the current file at the target. Only that one transition loses gaplessness.
- **The reload could loop on very short files.** The reloaded file finished decoding during preroll and handed over again, so the post-preroll seek saw a pending hand-over and reloaded once more.
  - **Fix:** hand-overs are held from the reload until its seek completes.
  - If `about-to-finish` was skipped while held, EOS starts the next entry. The same path picks up tracks added after the hand-over.
- **`current-uri` is unreliable.** After a fresh start, playbin3 reports the *queued next* file as `current-uri` at the first stream-start. Matching on it skipped a track.
  - **Fix:** the first stream-start after `start` is always the loaded track. Later ones advance to the pending entry.
  - Regression test: `seek_after_handover_plays_every_track_in_full` passed 5/5 runs.
- **Holding a lock across a call that takes it again.** An `if let` on a `MutexGuard` temporary kept the guard alive through the block, so a `restore` that called `start` deadlocked. Each such value is now bound first.
- **Test isolation.** Engine timers used the global default main context, which parallel test threads fought over. They now use the thread-default context, and each test has its own.

## Notes and limits

- **DSD** plays as PCM:
  - GStreamer 1.28 demuxes DSF to `audio/x-dsd` and decodes it with `avdec_dsd_*` to 32-bit float at DSD rate ÷ 8 (DSD64 → 352.8 kHz).
  - The DAC received 32-bit int at 352.8 kHz.
  - Phase 0 found no parser emitting `audio/x-dsd`. On 1.28 one does, so native DSD/DoP may be closer than the roadmap assumed. Revisit after v1.
  - **DFF** has not been tested.
  - **DSF tags** (ID3v2 at the end of the file) aren't read yet: lofty exposes no stand-alone ID3v2 reader. DSD albums take their names from folders.
- **Device list:** read from `/proc/asound` (the Phase 0 code), not `GstDeviceMonitor`. It names exact `hw:` devices and their rates, which bit-perfect mode needs.
- **Standard-mode readout:** the device line shows the first open ALSA stream. Under PipeWire that is the sound server's real hardware format, so resampling to 96 kHz shows in amber.
- **StreamStart timing:** the message arrives when the sink *receives* the new stream, about 140 ms before it is heard (the sink's buffer). Track titles switch that much early.
- **Not checked by hand:**
  - dragging queue rows;
  - the narrow (stacked) sheet layout, because the compositor ignored `--size` for screenshots;
  - ReplayGain by ear. Its sink bin is built in a unit test, but standard mode wasn't played aloud.

## Verification

- `cargo test --workspace`: all pass. New tests:
  - 4 queue tests;
  - 2 engine integration tests (null sink: gapless order, mid-play append, restore and resume, seek after hand-over);
  - a sink-bin build test;
  - a DSF header test;
  - `queue_tracks` order.
- `cargo clippy --workspace --all-targets`: clean.
- **Screenshots, dark and light:**
  - the bar on an album page with the playing row highlighted;
  - the restored queue;
  - the now-playing sheet;
  - Preferences with the PipeWire warning.
