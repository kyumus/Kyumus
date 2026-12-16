# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

Kyumus is one product on two systems, each in its own design language. The desktop app is GTK4 and libadwaita on Linux (GNOME's language). The Android app (`android/`, in progress for 2.0) is Jetpack Compose and Material 3. The website (kyumus.app) has its own `PRODUCT.md` in the `kyumus.github.io` repository.

## Users

One primary user: the maintainer, a music collector who owns their music (hi-res downloads such as Qobuz purchases, and CD rips) and listens through external DACs. Kyumus is built for their own listening first. Others with the same habits are welcome but are not designed for at the maintainer's expense.

On the phone, the confirmed situations are:
- **At home with a DAC:** sitting down, browsing the collection, reading lyrics, watching the spectrum. The phone acts as a small Kyumus.
- **In the car:** mostly through Android Auto, choosing music before setting off or at stops.

Out-and-about headphone listening and casting to the TV are secondary.

## Product Purpose

The best, most beautiful bit-perfect music player for owned music. On Linux, it plays files and CDs untouched to the DAC and proves it. On Android, it gives the same library, look and care within what Android allows. Version 2.0 adds sync: one button on the desktop sends an album, track or playlist to the phone, by Wi-Fi or cable. Play counts, favourites and playlists come back.

Success is the maintainer reaching for Kyumus, not another player, on both devices.

## Positioning

Kyumus shows what happens to the sound instead of asking for trust. The signal path readout states the format at each step, and says honestly when something (Android's mixer, Bluetooth, a TV) changes it.

The phone and desktop share one library engine (the same Rust crates), so albums group, sort and take their colours identically on both. Sync is a first-party feature between the two apps, not a file copy.

## Operating Context

- **Desktop:** GNOME or KDE, Flatpak from kyumus.app's own repository, a DAC on USB.
- **Phone:** an Honor Magic 8 Lite (Android 17). Tablet layouts are tested on a Samsung Galaxy Tab S9.
- **Music:** reaches the phone by sync from the desktop, or is found in the phone's Music folder.
- **Elsewhere:** Android Auto in the car, and Google Cast to a TCL Google TV.

## Capabilities and Constraints

- **Desktop capabilities**:
  - Playback and sound:
    - Three output modes (Bit-perfect, Rate-matched, Standard) and gapless playback.
    - EBU R128 / ReplayGain, opt-in.
    - A 10-band equaliser and an analogue character (tape, vinyl, tube), in Standard output only.
    - De-emphasis for pre-emphasised CDs.
  - Looking and listening:
    - A Spectrum pane: 20 Hz to 20 kHz in the cover's colours, sideways by default, and a click switches to a falling waterfall.
    - One accent colour taken from the playing cover, with an option to follow the system instead.
    - Synced lyrics: embedded, `.lrc`, or LRCLIB on request.
  - Library:
    - Browsing by album, artist, composer, work, genre, personal tag and track, with proper classical handling.
    - Every copy of an album grouped on one page, playing the best.
    - Manual and smart playlists, and type-ahead search.
  - Bringing music in: import of Qobuz zips and folders, tag and cover editing, and secure CD ripping verified against AccurateRip.
- **Android (decided for 2.0)**:
  - The same library, browsing, playlists, search, lyrics, spectrum, equaliser, analogue character and loudness levelling.
  - Not on the phone: CD ripping, tag and cover editing, Qobuz import, renaming.
  - Lossless audio is decoded in Rust (Symphonia) and reaches Android's output unchanged. Through the phone's speaker or Bluetooth, Android resamples, and the signal path must say so.
  - Bit-perfect USB DAC output is postponed until there is a DAC to test with.
  - Android Auto and Cast are planned; streaming from the desktop is a low priority.
  - Distribution: kyumus.app first, F-Droid maybe, Google Play later.
- **Privacy**: no accounts, no tracking, no cloud. Online lookups only when switched on or requested. Sync works only on the home network or a cable.
- **Never** present the equaliser or analogue character as part of bit-perfect playback.
- **Terminology**:
  - A "copy" is one version of an album (a format or edition).
  - "Send to phone" is the sync action.
  - The output modes are named as above.

## Brand Commitments

- **Name and voice:**
  - Kyumus, pronounced "Queue Muse".
  - Plain, concrete, British spelling ("colours", "equaliser", "analogue", "centre"). Short sentences that say what the software does. No hype words.
- **Written by Claude:** stated openly in the README, as a deliberate, permanent choice.
- **Visual commitments carried across both apps:**
  - Album art first.
  - Covers rounded at 8 px.
  - Colour taken from the cover.
  - Lyrics and the spectrum as first-class views.
  - Light and dark following the system.
- **Legal:** not affiliated with Qobuz. GPL-3.0-or-later.

## Evidence on Hand

- Desktop screenshots: `data/screenshots/` (albums, album, album light, now playing, playlist).
- Demo library for screenshots: made-up albums with generated covers. Its audio files are silent placeholders.
- Phase 8 measurements: `docs/phase-8-report.md`.
- Plan: `docs/v2-plan.md`.
- No user counts, reviews or press exist. Do not invent them.

## Product Principles

1. **Show, don't assert.** Quality claims point at something visible: the signal path, checksums, AccurateRip.
2. **The collection comes first.** Covers and the music lead; chrome recedes.
3. **One Kyumus, two native apps.** The same library and the same character, each speaking its system's design language rather than imitating the other.
4. **Honest about the sound.** Never imply a path is untouched when it isn't.
5. **Made for one listener's habits.** Decisions favour the maintainer's real use over broad appeal.
