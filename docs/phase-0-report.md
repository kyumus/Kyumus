# Phase 0 report

Date: 2026-11-28. Test machine: CachyOS (Linux 7.3), GStreamer 1.28.9, GTK 4.24.2, libadwaita 1.10.0, PipeWire. DAC: SMSL USB AUDIO (card 0).

## Decisions

| Question | Decision |
|---|---|
| Bit-perfect output strategy | **Exclusive ALSA (`hw:`) is the primary bit-perfect mode.** PipeWire is a second mode, labelled bit-perfect only when the graph rate matches the track. Standard mode uses the system sink with resampling and software volume. |
| DSD in v1 | **No native DSD in v1.** DSF/DFF files play, converted to PCM by `avdec_dsd_*`, and the signal path says so. Native DSD and DoP need a DSF/DFF parser that outputs `audio/x-dsd`, which neither the host nor the GNOME 51 runtime has. That is a custom GStreamer element, planned for after v1. The DAC supports native DSD (`DSD_U32_BE`), and `alsasink` and `dsdconvert` already accept `audio/x-dsd`, so only the parser is missing. |
| Flatpak device access | **`--device=all`** is required. Flatpak 1.18 has no narrower `snd` device type. |
| UI construction | Plain gtk-rs in code for now. `blueprint-compiler` isn't installed. Revisit when Phase 2 adds real screens. |

## Bit-perfect spike

Tool: `qobux-cli play`. It reads the decoder's output caps, the sink's input caps and the DAC's actual `hw_params` from `/proc/asound`, then compares them.

### Exclusive ALSA (`--output alsa --device hw:0,0`)

Eight sine-tone FLACs (16/44.1, then 24-bit at 48, 88.2, 96, 176.4, 192, 352.8 and 384 kHz) were played as one gapless queue. Each was played for 1 s, then the player skipped to its last 2 s so every transition ran.

**All 8 bit-perfect.** The DAC switched to each track's native rate. The only conversion was zero-padding 16- and 24-bit samples into the DAC's 32-bit container, which is lossless. `audioconvert` runs with dithering and noise shaping off, and no resampler is present.

Not yet verified:
- **Sample-exact output.** There is no digital loopback, so the check confirms format and rate, not individual samples. A loopback test (S/PDIF out → in, or `snd-aloop` with checksums) would close this.
- **Gap at rate changes.** The DAC has to re-lock when the rate changes, and the length of any gap wasn't measured. Same-rate transitions use `playbin3`'s `about-to-finish` and should be seamless. Check by ear on real albums.

### PipeWire (`--output pipewire`)

| Track | Result |
|---|---|
| 16/44.1 | resampled 44.1 → 96 kHz |
| 24/96 | rate matched |
| 24/192 | resampled 192 → 96 kHz |

The cause is your PipeWire runtime settings: `clock.force-rate = 96000` and `clock.allowed-rates = [48000]`, with `clock.force-quantum = 2048` also set. These live in runtime metadata, not in a config file under `/etc/pipewire` or `~/.config/pipewire`, so something set them at runtime. With force-rate cleared and allowed-rates widened, the graph should follow each track:

```sh
pw-metadata -n settings 0 clock.force-rate 0
pw-metadata -n settings 0 clock.allowed-rates "[ 44100 48000 88200 96000 176400 192000 352800 384000 ]"
```

I haven't changed these on your system. Re-run `qobux-cli play --output pipewire` afterwards to confirm.

PipeWire also converts to 32-bit float internally for mixing. With one stream at 100% volume, that round trip is lossless for 24-bit audio. Qobux can't yet see the stream volume or other streams, so for now the PipeWire mode should be labelled "rate-matched" rather than "bit-perfect" in the UI.

### Flatpak

Inside `org.gnome.Platform//51` with `--device=all`, all the needed elements are present: `playbin3`, `alsasink`, `pipewiresink`, `flacdec`, `audioconvert`, `avdemux_dsf`, `avdec_dsd_*` and `dsdconvert`. A 24/192 tone played through `alsasink hw:0,0`, and the DAC reported S32_LE at 192000 Hz.

The manifest `build-aux/io.github.qobux.Qobux.Devel.json` builds with `flatpak-builder`. The sandboxed GUI couldn't reach the display when launched from the agent's shell, so that still needs checking from a normal terminal:

```sh
flatpak-builder --run build-dir build-aux/io.github.qobux.Qobux.Devel.json qobux
```

## GTK spike

Tool: `qobux [FOLDER]`. It shows a `GtkGridView` of covers from `~/Music`, using the patterns below.

- **Threading:** one Tokio runtime for background work. Results reach the GTK main loop through an `async_channel` drained by `glib::spawn_future_local`. Nothing blocks the UI thread.
- **Model:** a GObject `AlbumObject` with `glib::Properties`, held in a `gio::ListStore`.
- **Tiles:** `SignalListItemFactory` with property expressions (`item → cover/title/artist`), so recycled tiles need no manual bind/unbind code.
- **Covers:** folder image first, then embedded art via `lofty`. Decoded and crop-scaled to 400 px squares with 8 parallel decoders.

| Measure (release build) | Result |
|---|---|
| Album folders found | 1,511 in ~20 ms (warm cache) |
| All covers decoded | 2.7 s |
| Albums with no art anywhere | 111 |
| Empty 0-byte `cover.jpg`/`.png` files | 23, now handled by falling back to embedded art |
| Memory with every cover loaded | **1.3 GB RSS** |

What this means for Phases 1–2:
- **Memory is the main problem.** Holding every decoded texture doesn't scale. Phase 1's disk cache should store pre-scaled covers (e.g. 256 and 512 px WebP). Phase 2 should decode only tiles on screen and nearby, with a bounded texture cache, and release textures as tiles leave.
- **Multi-disc sets** (e.g. `Songs in the Key of Life/... Disc 1/`) often keep the cover in the parent folder. The art finder should look one level up.
- Scroll smoothness hasn't been measured. Check it by hand with the GTK inspector's FPS overlay (`GTK_DEBUG=interactive`).

## How to reproduce

```sh
cargo run -p qobux-cli -- devices
cargo run -p qobux-cli -- gen-tones /tmp/tones
cargo run -p qobux-cli -- play --output alsa --device hw:0,0 --preview 1 /tmp/tones/*.flac
cargo run -p qobux-cli -- play --output pipewire --preview 1 /tmp/tones/*.flac
cargo run --release -p qobux-gtk -- ~/Music
```

`play` exits with status 2 if any track wasn't bit-perfect. The test tones are about -50 dBFS, close to silent.
