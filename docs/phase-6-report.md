# Phase 6 report: Release

Date: 2026-11-29. Branch `phase-6`. Same machine as before. GUI tests used scratch data folders, and screenshots were taken in a headless compositor on a private D-Bus session, so nothing appeared on the desktop or touched the real session. Flatpak builds used a scratch state and build folder and were not installed.

## What was built

### Version 1.0.0

- The workspace version is now 1.0.0, including the `qobux-*` crates' dependencies on each other.
- The metainfo has a 1.0.0 release entry. About → What's New reads it from the metainfo file, which is embedded at build time, and a unit test checks that its version matches the crate version.

### Flatpak

- **Manifest:** `build-aux/io.github.qobux.Qobux.json` replaces the development manifest.
  - It builds with `--offline --locked` and has no network access during the build.
  - `build-aux/flatpak-cargo-sources.py` turns `Cargo.lock` into 356 crate archives from static.crates.io, each checked against the lock file's checksum, plus a Cargo config that points crates.io at the vendored folder. It uses only the Python standard library.
- **Installs** the binary, desktop file, metainfo, scalable and symbolic icons, and compiled translations.
- **Permissions:**
  - `--own-name=org.mpris.MediaPlayer2.Qobux` is new. Without it, media keys and desktop media controls wouldn't have worked in the Flatpak.
  - `--device=dri` was dropped, because `--device=all` (needed for bit-perfect ALSA output) already includes the GPU. The linter flagged this.
  - Network access during the build was removed.
  - Every permission is justified in [release.md](release.md).
- **Portals:** folders outside Music and Downloads come in through the folder chooser and the document portal.
- **Results:**
  - The offline build succeeded.
  - **Inside the sandbox:** the app opened the demo library, listed all six ALSA devices, read the PipeWire clock settings, and showed Preferences.
  - **Linter:** two errors remain. Both come from the project having no public home yet: `appid-url-not-reachable` and `appstream-missing-screenshots` (the screenshot URLs point at that missing repository). There are no warnings.

### Desktop integration

- **App icon:** an album cover with a record sliding out of it, in the same warm-to-plum gradient as the metainfo branding colours, plus a symbolic icon. Both are drawn as SVG by hand. GTK uses the icon from `data/icons` when running from the source tree.
- **Metainfo:**
  - description, features, release notes, OARS rating, branding colours, display and input requirements, URLs and keywords;
  - `appstreamcli validate --pedantic` reports only the uppercase letter in the app ID, which is normal for reverse-DNS IDs;
  - the desktop file passes `desktop-file-validate`.

### Screenshots

- **Demo library:** `build-aux/screenshots/make-demo-library.py` builds one with nothing borrowed from real releases:
  - 12 invented albums by invented artists, each with a generated cover;
  - silent tracks at real sample rates and depths (16/44.1, 24/48, 24/88.2, 24/96, 24/192, and one MP3 album);
  - invented synced lyrics for one track;
  - two playlists, and a queue paused in a chorus.
  - The music sits under a fake home folder, so paths show as `~/Music/…`.
- **Capture:** `take-screenshots.sh` runs Qobux in a headless mutter on a private D-Bus session that starts no services. Every screenshot is exactly 1200×800 and nothing appears on screen.
- **Results:** five screenshots in `data/screenshots/` (1.3 MB): albums, an album (dark and light), now playing with lyrics, and a playlist.

### Diagnostics, all local

- **`diag.rs`:**
  - **Log:** `qobux.log` in `$XDG_STATE_HOME/qobux`, or `<data-dir>/logs` when `--data-dir` is used. It is rotated at 1 MB.
  - **What it records:** Qobux's own warnings and errors (`ctx.error` and the failed saves that used to go only to stderr), GLib/GTK warnings and criticals (through a GLib log writer), and panics with a backtrace.
  - Home folder paths are written as `~`.
- **Crash notice:** a panic also leaves `last-crash.txt`. On the next start Qobux shows "Qobux Ran Into a Problem" and offers Copy Report. The wording doesn't say it quit, because GLib sometimes catches panics in callbacks and the app keeps running, as the test showed.
- **About → Troubleshooting:** libadwaita's built-in page, with copy and save buttons. The report contains:
  - Qobux, GTK, libadwaita and GStreamer versions;
  - the OS (the host's, also inside Flatpak) and the sandbox;
  - locale and style;
  - output and ReplayGain settings;
  - ALSA devices and PipeWire clock settings;
  - library counts (no folder paths);
  - the last 150 log lines.

### Smaller changes

- The album page shows its folder as `~/Music/…`.
- The translation template has 284 strings, including a translator comment for `translator-credits`.

## Problems found and fixed

- **Screenshot size:** the screenshot option asked for one size, but the desktop's tiling gave the window another (2536×1340 instead of 1100×760). Taking screenshots in headless mutter fixed this, and kept test windows off the desktop.
- **Demo generator hung:** ffmpeg's `-t` was placed before the cover image input, so it applied to the image and the silent audio source never ended. It is now an output option, and ffmpeg's stdin is closed.
- **Noisy private bus:** the private D-Bus session started the desktop's portal, which crashed in a loop. The screenshot bus now uses a config with no service directories.
- **Missing MPRIS permission:** the old manifest lacked `--own-name` for MPRIS.

## Limits and not done

- **Needs the maintainer:** Flathub submission needs a public repository that matches the app ID (`github.com/qobux/Qobux` is assumed), the manifest's `dir` source swapped for a git tag and commit, and the `v1.0.0` tag. [release.md](release.md) lists these steps.
- **Not tested in the sandbox:**
  - Playing audio. Tests use the null output, so bit-perfect playback through `--device=all` was not run in the Flatpak; only device enumeration was checked.
  - The folder chooser and document portal, which can't be driven without clicking.
- **Portal folders aren't watched:** folders added through the portal are scanned, but outside changes need a Rescan.
- **Crash path:** checked with a test panic (`--open panic:`, a development option). A real crash in another thread may end the process before the hook's file write finishes; the hook writes synchronously, which makes that unlikely.
- **Carried over from Phase 4:** the rare engine stall (about 1 in 150 test runs) is unchanged.
