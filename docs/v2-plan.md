# Kyumus 2.0 plan: Android, and sync between desktop and phone

Status: agreed plan, 2026-12-16. Nothing here is built yet.

Kyumus 2.0 is two things that ship together:

1. **Kyumus for Android**, for phones and tablets: the desktop app's library, playback, lyrics, spectrum and colours, in a native Android design, with the best sound Android allows.
2. **Sync**: a button on any album, track or playlist on the desktop sends its files to the phone, over the home network or a cable. Play counts, favourites and playlists come back.

The desktop app moves to 2.0 at the same time, since sync is a large desktop feature too.

## Decisions so far

| Topic | Decision |
|---|---|
| Name and home | "Kyumus" on both. Same repository. Desktop and Android both become 2.0 when sync ships. |
| Look | Native Android (Material 3), made recognisably Kyumus: cover colours, rounded art, the spectrum, lyrics. |
| Features on the phone | Browsing (with classical handling), grouping copies of an album, manual and smart playlists, search, lyrics (embedded, `.lrc`, LRCLIB), spectrum, equaliser and analogue character, loudness levelling. |
| Not on the phone | CD ripping, tag and cover editing, Qobuz import, renaming. |
| Other music on the phone | Found and played as well (nice to have). It is not synced back. |
| Sync direction | Files go from the desktop to the phone. Deleting on the desktop deletes on the phone. Play counts, favourites and playlists come back, only for music the desktop sent. Playlists edited on both sides merge. |
| Where files go | The phone's shared Music folder. The kyumus.app build asks for "All files access", so deletions need no confirmation each time. |
| Smaller copies | One setting per phone (for example "hi-res becomes 16/44.1 FLAC"), with a per-album override. The desktop converts. |
| Network | Home network only. Streaming from the desktop without copying is a low-priority extra. |
| Cable | Plug and play, without USB debugging or tethering. |
| Casting | Google Cast to the TCL Google TV ("Smart TV Pro"): audio first, a Kyumus screen on the TV as a nice to have. DLNA is not needed. |
| Android Auto | Nice to have. |
| Bit-perfect USB DAC | **Postponed** until there is a DAC to test with. Dropping it is acceptable if it proves too hard. |
| Distribution | kyumus.app first. F-Droid maybe, Google Play later. |
| Timing | Not time-sensitive. |
| Order | The Android player first, tested with music copied across by hand. Sync after. |

Test devices: Honor Magic 8 Lite (Android 17, Snapdragon SM6650), Samsung Galaxy Tab S9 SM-X710 for tablet layouts, a car with Android Auto, and a TCL Google TV ("Smart TV Pro") that announces Google Cast on the home network.

## Architecture

```
kyumus/
├── crates/
│   ├── kyumus-library/   shared: SQLite index, scanning, album grouping, search, playlists, lyrics
│   ├── kyumus-art/       shared: covers and palettes
│   ├── kyumus-dsp/       NEW, shared: equaliser, analogue character, de-emphasis, spectrum analysis
│   ├── kyumus-sync/      NEW, shared: pairing, protocol, sync manifest, merge rules
│   ├── kyumus-ffi/       NEW: the shared crates exposed to Kotlin (UniFFI)
│   ├── kyumus-player/    desktop playback (GStreamer), now using kyumus-dsp
│   ├── kyumus-gtk/       desktop app, gains "Send to phone" and a Phone page
│   └── …
└── android/              NEW: Gradle project, Kotlin + Jetpack Compose + Media3
```

**What is shared, and what isn't.**
- `kyumus-library` and `kyumus-art` are plain Rust (lofty, rusqlite, image). They can run on the phone largely unchanged, so albums group, sort and colour exactly as on the desktop. The one change: data paths are passed in, not looked up with the desktop's XDG folders.
- The analogue character, de-emphasis and spectrum analysis are plain Rust already, inside GStreamer pad probes. Moving their maths into `kyumus-dsp` lets both apps use the same code. The desktop's equaliser uses GStreamer's `equalizer-nbands`, so it would be rewritten as Rust filters, and the desktop then uses those too, so both sound the same.
- Sync's protocol, manifest and merge rules live in `kyumus-sync`, used by both ends. The whole sync conversation can then be tested with `cargo test` on the desktop, no phone needed.
- The Android interface (Compose), playback (Media3/ExoPlayer), media session, notification, Android Auto and Cast are Kotlin, because they are Android's own systems.

**Playback on Android.**
- Media3 provides gapless playback, the media session (lock screen, headphones, Bluetooth, Android Auto) and casting.
- Kyumus inserts its own audio processor into Media3's chain. It feeds the spectrum, applies loudness, the equaliser and the analogue character through `kyumus-dsp`, and leaves the audio untouched when none of these is on.
- The signal-path readout stays honest. Over the phone's speaker or Bluetooth, Android resamples, and the readout will say so.

**Bit-perfect (postponed).** The phone's audio setup, read on 2026-12-16, shows:
- No support for Android's built-in bit-perfect mode.
- A Qualcomm "direct" output to USB DACs (up to 32-bit/384 kHz) that bypasses Android's mixer.

With a DAC, the order to try is:
1. The direct output. Confirm it is unaltered.
2. If it isn't, label the output "Native rate", not "Bit-perfect".
3. Only if really wanted: Kyumus drives the DAC itself over USB, as UAPP does. This is a large project of its own.

## Sync design

**Pairing.** On the desktop, Preferences → Phone shows a QR code. The phone scans it once. The code carries the desktop's identity and a one-time secret, so each side learns the other's certificate. From then on every connection is encrypted (TLS) and only paired devices are accepted. Several phones can be paired.

**Finding each other.** Both apps announce themselves on the home network (mDNS). This is done in Rust, so the desktop Flatpak needs no extra permission beyond the network access it has.

**Who connects.** The desktop holds the library and the "Send to phone" buttons, so it is the server.
- The phone connects whenever Kyumus is open on the home network.
- With "Ready to receive" on, the phone also stays connected in the background as a small ongoing notification. Honor's battery manager may need Kyumus set to "Manage manually".
- If the phone isn't connected when you press Send, the desktop queues the transfer and it runs on the next connection.

**What is sent.**
- Each sent item becomes a **sync entry** on the desktop: an album, track or playlist. An album entry follows the album's best copy, so a better copy added later replaces the old one on the phone.
- Files get a stable sync ID that survives renames and moves on the desktop (rematched by fingerprint, as personal tags already are).
- Files land in `Music/Kyumus/<album artist>/<album>/` on the phone, with the album's cover and `.lrc` files. They are checked against a hash on arrival.
- An interrupted transfer resumes where it stopped.
- "Smaller copies" converts on the desktop with GStreamer (FLAC at a lower rate or depth, or Opus), and caches the result so the same album isn't converted twice.

**What comes back.**
- Plays and favourites are recorded on the phone as events with times, sent back, and added to the desktop's counts. Events are added, never overwritten, so nothing is lost if both sides play the same track.
- Playlists merge per entry. Additions from either side are kept, and a removal on either side wins.
- Only music the desktop sent is synced back.

**Deletions.**
- Removing a sync entry on the desktop, or deleting its music there, deletes the files on the phone at the next connection.
- Files the phone found by itself are never touched.

**Over a cable: accessory mode.**
- When the phone is plugged in, the desktop asks it to switch to Android's accessory mode.
- The phone offers to open Kyumus; ticking "always" makes later connections automatic.
- The two apps then talk over the cable with the same encrypted protocol as Wi-Fi. Only the transport differs.
- While connected like this, the phone doesn't show up as a USB drive.
- Fallback, if accessory mode can't work from the Flatpak: copy over MTP and exchange the sync records as a file.

**Desktop changes this needs.**
- Play counts and favourites, which **the desktop doesn't have yet**: new database columns, a heart on tracks and albums, and sorting by most played.
- "Send to phone" on album, track and playlist pages.
- A Phone page showing what's on the phone, how much space it takes, the transfer queue, and the smaller-copies setting.
- Pairing in Preferences.

## Casting to a TV

- **Google Cast** (Chromecast, Google TV, many Sony, TCL and Philips sets): Media3 supports it directly. The phone serves the file over the home network and the TV plays it.
  - The TV decodes the audio, so it is not bit-perfect. Hi-res support varies by TV. The signal path will say "Cast: the TV decodes".
  - A Kyumus screen on the TV (cover in its colours, lyrics, perhaps the spectrum) means a small web page hosted on kyumus.app, registered with Google as a Cast receiver (a one-off US$5 developer fee).
  - Cast needs Google Play Services, which your phone has. An F-Droid build would leave Cast out.
- **DLNA/UPnP** reaches Samsung and LG TVs, which don't support Cast. Not needed for the TCL, so it is left for later, if ever.

## Phases

Numbering continues from the desktop roadmap. Sizes are rough, as before.

### Phase 8: Spikes *(1–2 weeks)*

As Phase 0 did for the desktop, the risky parts go first, each answered with a small test on the real devices.
- **Shared core on Android.** `kyumus-library` built for Android with UniFFI, scanning the phone's Music folder and returning albums to a bare Compose screen.
- **Playback.** Media3 on the Honor playing:
  - FLAC at 16/44.1, 24/96 and 24/192
  - ALAC, AIFF, WAV, AAC, MP3, Opus and Vorbis

  Gapless between tracks. A Kotlin audio processor calling Rust (latency and battery cost of the spectrum and DSP). Which formats need Media3's FFmpeg decoder.
- **Accessory mode from the Flatpak.** Switch the Honor into accessory mode from this desktop and exchange data, including any USB permission issue after the phone re-appears under Google's accessory ID.
- **Background connection on Honor.** Does a "Ready to receive" connection survive overnight? What does it cost in battery?
- **Cast** to the TCL: hi-res FLAC through Google's default receiver, and what the TV reports it can play.

**Exit:** a written report with a decision for each item, as `docs/phase-8-report.md`.

### Phase 9: Android skeleton and library *(3 weeks)*

- The `android/` Gradle project. `kyumus-ffi` built with `cargo-ndk`. CI builds a signed APK.
- Library on the phone: scans the Music folder, then albums, artists, composers, works and genres, album pages with copy grouping, and search.
- Covers and palettes from `kyumus-art`. Phone and tablet navigation from the start (bottom bar on phones, a side rail on tablets).
- Design pass: an Android `DESIGN.md` setting Kyumus's look in Material 3 terms (type, cover colours driving the colour scheme, rounded art, motion).

**Exit:** the phone shows its own music in a Kyumus-looking library on both the Honor and the Tab S9.

### Phase 10: Playback *(3–4 weeks)*

- Media3 session service: queue, gapless, the notification, lock screen, headphone and Bluetooth controls, and resuming where you left off.
- Now playing in the cover's colours, the queue, synced lyrics (embedded, `.lrc`, and LRCLIB on request), and the spectrum, sideways by default with a tap to switch.
- Loudness levelling. An honest signal-path readout.

**Exit:** daily-usable as a player for music already on the phone.

### Phase 11: Shared DSP, and desktop groundwork for sync *(3 weeks)*

- `kyumus-dsp`: the equaliser, analogue character, de-emphasis and spectrum moved out of GStreamer probes. The desktop switches to it, with tests showing identical output before and after.
- Equaliser and analogue character on the phone.
- Desktop play counts and favourites (this ships in a 1.x release, useful on its own).
- `kyumus-sync`: pairing, protocol, manifest and merge rules, fully tested on the desktop.

**Exit:** the phone has the equaliser and analogue character. The desktop has counts and favourites. The sync protocol passes its tests.

**Progress (2026-12-17):** all four parts are built. `kyumus-dsp` holds the processing, matching the old output (the equaliser sample for sample against GStreamer's). The phone has the equaliser and analogue character. The desktop has counts, favourites and a Favourites list. `kyumus-sync` passes its tests, including whole syncs over TLS with pairing; its protocol is written up in [sync-protocol.md](sync-protocol.md).

### Phase 12: Wi-Fi sync *(4 weeks)*

- Pairing by QR code. Discovery on the home network.
- "Send to phone" on albums, tracks and playlists. The desktop's Phone page. Transfer progress on both sides.
- Smaller copies. Deletions follow the desktop. Counts, favourites and playlists come back.

**Exit:** press Send on the desktop, and the album is on the phone moments later, ready to play.

**Progress (2026-12-17):** built, and the exit test passes on the Honor over Wi-Fi: "Send to <phone>" in the desktop app, and the album was on the phone about a second later, with its cover and lyrics. Pairing is by QR code or `kyumus://pair` link. The phone syncs while Kyumus is open or music plays, and every 15 minutes or so in the background. Smaller copies (CD quality or Opus) are made on the desktop with GStreamer and cached. Testing on the Honor found two things the emulator couldn't show: Android 17 needs the local network permission, and the phone has to find the computer with Android's NsdManager, as its own mDNS replies don't arrive. Plays and favourites go back to a running desktop on the Honor too (2026-12-18). Since then, an album can be removed on the phone (Remove from Phone in its menu; the desktop stops sending it), and the desktop sends only what fits on the phone, saying what waits for room; both apps show the phone's free space. By cable they at first waited for the next sync, as a cable wait couldn't be broken off; now the phone starts a new sync at the desktop's next ping (every 30 s). See [sync-protocol.md](sync-protocol.md).

### Phase 13: Cable sync *(2 weeks)*

- Accessory mode (or the MTP fallback, per the Phase 8 decision), using Phase 12's protocol.

**Exit:** plug in, and queued transfers run over the cable, with no settings to change on the phone.

**Progress (2026-12-17):** built, and the exit test passes on the Honor, with its Wi-Fi off: plugged in, it switched to accessory mode, Android asked once whether to open Kyumus (default ticked, then OK), and the two albums queued arrived within a second. Later, "Send to <phone>" in the desktop app reached it by cable about a second after the click. A 28 MB album takes 1.7 s (about 17 MB/s). The desktop uses `nusb` (pure Rust) and touches only phones it recognises, by name the first time and then by USB serial number. On the phone, Kotlin reads and writes the accessory file and Rust runs the same TLS session over it. Testing on the phone found two things to handle: a cable doesn't start empty like a TCP connection, so each session starts with a hello; and nothing on a cable says the other end has gone, so a waiting phone answers each ping, and gives up after 75 seconds of silence. Kyumus restarting on either side recovers within those times. From the Flatpak too (2026-12-18): "Send to <phone>" on a 248 MB album (8 tracks) switched the Honor to accessory mode and the album arrived in about 12 seconds, with the transfer strip and notification showing progress on the phone. Not yet tried: phones other than the Honor. See [sync-protocol.md](sync-protocol.md).

### Phase 14: Tablet, Android Auto and casting *(3 weeks)*

- Tablet layouts finished: library and album side by side, now playing with lyrics and queue together. *Done 2026-12-18 and checked on the Tab S9, both ways round: the rail and two panes were already in place; the queue now sits in now playing beside the view (landscape) or under the controls (portrait).*
- Android Auto: browse the library, playlists and recently played in the car. *Done 2026-12-18 and tried on the Desktop Head Unit with the Honor: tabs, album grids with covers, an album's tracks, playing from a track, the car's queue, and search. Voice wasn't tried (the head unit has no assistant here).*
- Casting audio to the TV with Google Cast, then the Kyumus screen on the TV (a Cast receiver page on kyumus.app). *Audio done 2026-12-18 with Google's default receiver, tried on the TCL with the Honor: 24/96 FLAC, skipping, seeking, and back to the phone at the same place. The phone serves only the cast queue's files and covers, under a random path, while casting. The Kyumus screen on the TV followed the same day: receiver E3795F13 at kyumus.app/cast/ (in the website repository), with the cover, its colours, progress and lyrics; the TCL draws it at 2560×1440. Before the release, publish the receiver in the Cast console: unpublished, only the registered TV can load it, so casting fails on any other TV.*

**Exit:** music in the car and on the TV from the phone.

### Phase 15: Release 2.0 *(2 weeks)*

*Started 18 December 2026. The update check is done and tested on the Honor against a test feed: the daily check and its notification, Settings' card, the download and its checks, Android's permission, Play Protect and install prompts, and the tidy-up after. The release APK shrank from 81 MB to 15 MB: R8 (with keep rules for JNA and the UniFFI bindings), arm64 only, and an LTO Rust profile for the phone; checked on the Honor. `build-aux/publish-android.sh` prepares the APK and `latest.json` for a tag. Everything is version 2.0.0, with the desktop's release notes in the metainfo (its date is set to the release day when tagging).*

- The APK on kyumus.app and on GitHub releases. Apps installed outside a store don't update themselves, so Kyumus checks kyumus.app for a new version and offers to install it. Obtainium also works.
- The desktop 2.0 through the existing Flatpak repository.
- Website, screenshots, README, store-style metadata (ready for F-Droid later).

### Later

- Bit-perfect USB DAC output, when there is a DAC (see Architecture).
- Streaming from the desktop without copying.
- F-Droid (a build without Cast), then Google Play (storage without "All files access").
- DLNA casting, for TVs without Google Cast.

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| Honor's battery manager stops the background connection. | Send waits until Kyumus is opened. | The queue makes waiting harmless. Phase 8 measures it. Guide the user to the battery setting. |
| Accessory mode needs USB permissions the Flatpak can't get on every desktop. | Cable sync not plug-and-play. | Phase 8 spike on this desktop. MTP fallback. |
| Android's codecs vary by phone (24-bit FLAC, ALAC, AIFF). | Some files don't play or lose depth. | Phase 8 format test. Media3's FFmpeg decoder bundled where needed. |
| The DSP crossing between Kotlin and Rust costs battery. | Spectrum or EQ drains the phone. | Measure in Phase 8. Process in large blocks. Spectrum only while visible. |
| Playlists and counts conflict between devices. | Lost edits. | Event-based counts and per-entry playlist merges, tested in `kyumus-sync`. |
| "All files access" isn't allowed on Google Play. | A Play build needs another storage approach. | Only the kyumus.app build uses it. Play is a later phase. |
| Two apps in two languages double the work. | Slower progress. | Everything that isn't interface or Android plumbing lives in shared Rust. |
