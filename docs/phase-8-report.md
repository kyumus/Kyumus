# Phase 8 report: spikes for Kyumus 2.0 (in progress)

Started 2026-12-16. Tested on the Honor Magic 8 Lite (Android 17, Snapdragon SM6650) and an Android 17 emulator. The spike code is outside the repository, in `../kyumus-spikes/`: a throwaway Rust bridge (`ffi/`) and Android app (`android/`, package `io.github.kyumus.spike`).

## Toolchain

The Android SDK, NDK r30 and command-line tools are in `~/Android/Sdk`. The Rust targets are `aarch64-linux-android` and `x86_64-linux-android`, built with `cargo-ndk` 4.1.

The build stack: Gradle 9.9.4, the Android Gradle plugin 9.5.3 (with its built-in Kotlin), Kotlin 2.5.0, Compose BOM 2026.12.00 and Media3 1.11.1. `compileSdk` is 37.2 (Compose needs 37.1 or later), and `minSdk` is 29 for now.

## 1. Shared Rust core on Android: works

- `kyumus-library` and `kyumus-art` build for Android **unchanged**.
- The test app opens a library, scans, and lists albums with covers, cover colours and quality labels, all from the desktop's own code through UniFFI 0.33.
- A first scan of the demo library (56 files, 12 albums) took 1.1 s on the emulator. A rescan on the Honor took 68 ms.
- **Filenames:** Android's shared storage refuses names containing `: ? * " < > | \`. The demo library's "Brecht: Seven Tides" could not be copied as it is. Sync must map these characters, for example to their full-width forms (`：`), and keep the mapping so files still match.
- **Crossing into Rust:** UniFFI turns a list of floats into one boxed object per value. For audio, pass bytes. A 4096-sample spectrum window took 4.8 ms as a float list and 1.9 ms as bytes, out of 46 ms of audio. Later this can use direct buffers.

## 2. Playback: Media3 plays, but hi-res needs care

What the Honor's own decoders and Media3 do with each format:

| File | Default output | Float output |
|---|---|---|
| FLAC 16/44.1 | 16-bit | float |
| FLAC 24/96, 24/192, 24/384 | **cut to 16-bit by Android's FLAC decoder** | float: 24 bits kept exactly, all rates including 384 kHz |
| WAV 24/96 | 24-bit, then cut to 16-bit for processing | float |
| ALAC 24/96 | **no sound**: Android doesn't make the phone's Qualcomm ALAC decoders available to apps | same |
| AIFF 24/96 | **error**: Media3 has no AIFF reader | same |
| AAC, MP3, Opus, Vorbis | 16-bit | 16-bit |

- **Gapless works.** Moving from one track to the next restarted the decoder but kept the audio output open.
- **Media3's processor chain is skipped when output is float.** Kyumus's processing (spectrum, loudness, equaliser, analogue character) therefore can't use that chain. A wrapper around Media3's audio output sees every decoded buffer at full resolution (float for FLAC, 24-bit for WAV). It works and is the place for this processing, running in Rust.
- **Through the speaker**, Android mixes at 48 kHz (24-bit). Every rate is resampled to that, as expected, and the signal path must say so.
- **Rust decoding with Symphonia 0.6.1** handles every test file except Opus. On the Honor that includes ALAC and AIFF at 24-bit, at 225–3,600× real time.

**Decision** (proven below):
- Decode FLAC and ALAC in Rust with Symphonia, as a Media3 audio renderer. Read AIFF with Kyumus's own reader, and WAV with Media3's. Output is then the same on every phone, never cut to 16-bit, and covers ALAC and AIFF.
- Lossy formats use Android's decoders. Opus has to; AAC, MP3 and Vorbis are fine either way.
- Kyumus's processing goes in a wrapper around Media3's output, in float.

### Symphonia inside Media3: proven

The test app adds three pieces to Media3:
- **A decoder and audio renderer** (`SymphoniaDecoder`, `SymphoniaAudioRenderer`) that take the FLAC and ALAC packets Media3's own file readers produce and decode them with Symphonia, through a small Rust `PacketDecoder`. The decoder outputs float.
- **An AIFF file reader** (`AiffExtractor`, about 100 lines). It hands out little-endian PCM, and Media3 does the rest.
- **The output wrapper**, now also computing a CRC32 of 131,072 samples from the first sound, as 24-bit integers.

The test files are a 440 Hz tone and pink noise, made at 384 kHz (the demo library turned out to be silent placeholders). The same checksum computed from an FFmpeg decode on the desktop:

| File | Decoder on the phone | Checksum |
|---|---|---|
| FLAC 16/44.1, 24/96, 24/192 | Symphonia | identical to the desktop |
| ALAC 24/96 | Symphonia | identical |
| AIFF 24/96 | Kyumus's reader (PCM) | identical |
| WAV 24/96 | Media3's reader (PCM) | identical |
| AAC, MP3, Opus, Vorbis | Android | (lossy: no reference) |

- So every lossless format reaches Android's audio output sample-for-sample as the desktop decodes it, at full resolution.
- **Seeking** works in every lossless format.
- **Gapless playback** is kept: at a track change the audio output stays open.
- Media3 offers the same buffer to the output until it is consumed, and may reuse the same object for the next data. Code that watches the output must go by "the previous call consumed it" (and reset on flush), not by object identity.
- FLAC 24/384 fails on the emulator's audio output, but plays on the Honor.
  - With Android's decoder (first test): played, cut to 16-bit.
  - With Symphonia in the Kyumus app (2026-12-17, a 15-second 24/384 tone): played to the end without error. The signal path read "Decoder: Kyumus (Symphonia), exact · To Android: 384 kHz, 32-bit float, unchanged · Android mixer: resampled to 48 kHz". The 24 bits reach Android intact; the mixer then resamples for the speaker, as for every rate.

## 3. Cable sync with accessory mode: works, including from the Flatpak

- The desktop test (`kyumus-spikes/aoa`, Rust with `rusb` and a bundled libusb) runs the accessory handshake (AOA version 2) on the Honor.
  - The phone reappears as `18d1:2d01` (accessory plus USB debugging) 0.6 s later.
  - The test app opens through its accessory filter (manufacturer "Kyumus", model "Kyumus Sync").
- **Throughput** over the Honor's USB 2 port, sending 32 MB each way:

  | Direction | From the host | From inside the Kyumus Flatpak |
  |---|---|---|
  | Desktop to phone | 22.0 MB/s | 20.4 MB/s |
  | Phone to desktop | 41.3 MB/s | 39.3 MB/s |

  A 1.5 GB hi-res album takes about 75 s, before the phone's storage writes.
- **Permissions:** the desktop's udev rules give the logged-in user access to the phone in accessory mode as well as in its normal mode. The Flatpak's existing `--device=all` is enough. No new permission or udev rule is needed on this desktop. Other distributions may differ, so the real code must explain a refusal clearly.
- **Plug and play: confirmed.** After "always" was ticked on the first prompt, replugging opened the app by itself with no tap, and it answered 2.2 s after the phone appeared.
- **For the real app:**
  - A screen already open receives a new connection through `onNewIntent`, not `onCreate`.
  - Reads from the accessory need buffers of at least 16 KB.
  - The phone receives more slowly than it sends (about 21 against 40 MB/s), so the receiving side should read in large blocks and write to storage on another thread.

**Decision:** cable sync uses accessory mode. The MTP fallback isn't needed.

## Background connection on the Honor

**Test:** overnight, 2026-12-16 21:02 to 2026-12-17 07:15, about ten hours.
- The test app's foreground service (type `specialUse`) finds the desktop by mDNS (`_kyumus-spike._tcp`) and keeps one connection open. It sends a heartbeat every minute and answers a ping every five minutes.
- The desktop's `kyumus-spikes/background/listener.py` logged both, to `kyumus-spikes/background/overnight.log`. The phone's own log is `phone-background-log.txt` beside it.

**Results:**
- **The connection lasted the night.** There were 139 heartbeats and 118 answered pings, and no hour went without traffic.
- **One drop, at 23:59.** The phone reset the connection and found the desktop again at 00:15, 15 minutes later. That gap is the phone's discovery retry, slowed by light doze.
- **Light doze delays the heartbeats but doesn't stop them.** With the screen off on battery, the phone was in light doze much of the evening. Heartbeats asked for every minute came about every 5 minutes (median 298 s) and at worst 13 minutes apart. Pings were answered within 0.3 s, except once in 27.6 s.
- **Deep doze never happened.** From about midnight the phone was on its charger: 45% at 00:24, 80% at 02:03, 100% by morning. Android doesn't enter deep doze while charging, so the test says nothing about a night on battery.
- **Battery cost:** on battery from 21:02 to 23:59, the level stayed at 42–43%, so the service cost under 1% in three hours.
- **Discovery:** the desktop was found in 0.2–0.3 s, once in 4 s. Reconnection after a desktop restart worked.
- **Needed for this to work:**
  - Discovering with the screen off needs a Wi-Fi multicast lock. Without one, the phone stopped finding the desktop once its screen went off.
  - Android 17 has a local-network permission (`ACCESS_LOCAL_NETWORK`), which the app needs alongside `NEARBY_WIFI_DEVICES`.
- **For the real app:** a screen already open gets a new launch through `onNewIntent`. The test app had no `onNewIntent`, so the first stop command was ignored and the app had to be restarted to receive it.

**Decision:** "Ready to receive" can use a foreground service holding one connection, found by mDNS.
- Sync must not rely on prompt heartbeats. Plan for delays of 15 minutes and for reconnecting by itself.
- Starting a sync from the desktop works whenever the connection is up. If a transfer starts while the phone is in doze, expect it to start slowly.
- Still unknown: whether the connection survives deep doze on battery. Check this in Phase 13 with a night off the charger, before promising sync while the phone sleeps.

## Cast to the TCL

**Test:** 2026-12-17. The TV announces itself by mDNS as "Smart TV Pro" (TCL), now at 10.0.1.110.
- Each test file was served over HTTP from the laptop and loaded into Google's default media receiver, the receiver Media3's Cast player uses, with `pychromecast`. The TV was muted during the test and its setting restored afterwards.
- A format counts as playing when the TV reports PLAYING and the position moves on.
- The script is in the session's scratch folder; it is short enough to rewrite when Phase 14 needs it.

| Format | Result |
|---|---|
| FLAC 16/44.1, 24/96, 24/176.4, 24/192 | Plays |
| WAV 24/96, 24/192 | Plays |
| AAC 256k, MP3 320k, Opus, Vorbis | Play |
| FLAC 24/384, WAV 24/384 | Fail |
| ALAC (16/44.1 and 24/96) | Fails |
| AIFF (16/44.1 and 24/96) | Fails |

- The receiver is a Chromium-based web player, so it plays what Chrome plays: no ALAC, no AIFF, nothing above 192 kHz.
- Cast doesn't report a list of formats a receiver can play. The TV's capability flags say only that it has audio and video out, so the phone has to know the list in advance, from this test.
- Whether the TV keeps 24-bit or resamples inside can't be seen from the phone. As planned, the signal path says the TV decodes.

**Decision:** Kyumus casts with Media3's Cast player and Google's default receiver.
- The phone runs a small HTTP server on the home network to serve the playing file to the TV.
- FLAC and WAV up to 192 kHz, AAC, MP3, Opus and Vorbis are sent as they are.
- ALAC, AIFF, DSD and anything above 192 kHz are decoded on the phone (the Rust decoder already handles ALAC) and sent as FLAC, at 192 kHz or below.
- The signal path line reads, for example, "FLAC 24/96 · Cast to Smart TV Pro", and for converted files "ALAC 24/96 → FLAC · Cast to Smart TV Pro".
- Casting needs Google Play Services, so an F-Droid build would leave it out, as the plan says.

## USB DAC on the Honor

**Test:** 2026-12-17, with the user's SMSL USB DAC (USB `152a:85dd`, "SMSL USB AUDIO"). It takes 24- and 32-bit PCM at 44.1–768 kHz and native DSD.
- **How bit-perfection was judged:** a DoP test file. DoP packs DSD audio inside 24-bit PCM at 176.4 kHz, with marker bytes the DAC looks for. The DAC only decodes it as DSD if every bit arrives unchanged.
  - The file holds a DSD64 1 kHz tone (second-order sigma-delta, −6 dB), checked by decoding it on the desktop.
  - Decoded, it is a clean tone. Played as ordinary PCM, it is a rough tone buried in hiss.
  - A second file with the markers deliberately broken (so certainly not decoded) served as the reference for "not bit-perfect".
- **Desktop check:** played straight to the SMSL with `aplay` (PipeWire's hold released), the DoP file gave a clean tone. The SMSL decodes DoP.
- **On the phone**, with the SMSL on the USB-C port and adb over Wi-Fi (Wireless debugging):
  - Android sees it as a USB headset offering 32-bit and float at 48–384 kHz. It doesn't offer 44.1 kHz.
  - Its default output to the DAC is a mixer at 48 kHz, 24-bit.

| Test | Android's path | At the DAC |
|---|---|---|
| Kyumus as it is | Mixer at 48 kHz, 24-bit; the USB music volume (7/16) gave −25 dB | Resampled |
| Preferred mixer attributes, 176.4 kHz 32-bit, full volume, float from Symphonia | Mixer at 176.4 kHz, float inside, 32-bit to the HAL, track at 0 dB, no effects | Tone and hiss, the same as the broken-marker reference |
| The same with a raw 32-bit integer AudioTrack | As above | Tone and hiss |
| Direct or offloaded PCM (`getDirectPlaybackSupport`, `getPlaybackOffloadSupport`) | Not supported at any rate or format | — |
| Bit-perfect mixer behaviour | Not offered (all 7 mixer attributes are "default") | — |

- **Preferred mixer attributes need `MODIFY_AUDIO_SETTINGS`.** It is a normal permission, granted on install. Without it, `setPreferredMixerAttributes` returns false without saying why.
- **Volume matters.** Android keeps a music volume per output, and anything below the top scales the samples.
- **Where the bits change is out of reach:** Android reports a 0 dB, effect-free, native-rate, 32-bit path. The change happens below it, in Android's float mixer or, more likely, in Qualcomm's audio driver and signal processor, between Android and the USB port.

**Decision:** bit-perfect output is not possible through Android's audio system on the Honor.
- **What Kyumus can do through Android:** native rate. Ask for the USB mixer at the track's own rate, 32-bit, so 88.2–384 kHz files are not resampled to 48 kHz. 44.1 kHz isn't offered, so CD-rate files are still resampled.
  - The signal path would say so, for example "FLAC 24/96 · USB DAC at 96 kHz (Android mixer, not bit-perfect)".
- **True bit-perfect output** needs Kyumus to drive the DAC itself over USB, as USB Audio Player Pro does. That means its own USB audio driver: claiming the DAC's audio interface and sending isochronous transfers from native code through the USB file descriptor Android hands over. It is a large project of its own; whether to do it is the user's decision.

## Still to test

Nothing: Phase 8 is complete.
