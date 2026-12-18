# Kyumus

*Pronounced "Queue Muse".*

An art-first, bit-perfect music player for Linux, written in Rust with GTK4 and libadwaita, with a companion app for Android phones and tablets. It plays music you own, including Qobuz purchases downloaded from qobuz.com, rips CDs to verified FLAC, and sends your music to your phone.

![Kyumus showing an album library](data/screenshots/albums.png)

## About this project

Kyumus is a personal project with a simple aim: to be the best, most beautiful bit-perfect music player on Linux, for my own listening. It is shaped around how I listen: music I own, on files and CDs, in high resolution where I can get it, reaching the DAC untouched. Decisions are made with that in mind.

You are very welcome to use it, read the source, or build on it under the GPL. But it isn't trying to suit everyone, so requests that would take it in another direction may well be politely declined.

### Written by Claude

Kyumus is written entirely by Claude, Anthropic's AI model. I decide what it should be, review what it does, and listen to the result; Claude writes the code, the tests and the documentation. This is a deliberate choice and central to how the project is made, and it won't change.

If you would rather not use or contribute to AI-written software, that is a perfectly reasonable view, and Kyumus is probably not for you. There are many fine hand-written players for Linux, and you will likely be happier with one of them. Debates about AI-written code are best had elsewhere; they won't change how this project is made.

## Status

Version 2.0.0 ([release notes](https://github.com/kyumus/Kyumus/releases)). Version 2.0 adds Kyumus for Android (in [android/](android/)), and sync: the desktop sends albums, tracks and playlists to the phone over the home network or a USB cable, and plays and favourites come back. The plan and its progress are in [docs/v2-plan.md](docs/v2-plan.md), the Android design in [docs/android-design.md](docs/android-design.md), and the earlier roadmap in [ROADMAP.md](ROADMAP.md) and the reports in [docs/](docs/). Releasing and the Flatpak are described in [docs/release.md](docs/release.md).

## Layout

| Crate | Purpose |
|---|---|
| `kyumus-player` | Play queue and gapless GStreamer engine, output modes, signal-path / bit-perfect checks, EBU R128 loudness |
| `kyumus-library` | Scanning, album/variant grouping, SQLite + FTS5 index, cover selection, folder watching |
| `kyumus-art` | Cover finding, decoding, caching and palettes |
| `kyumus-cd` | CD drives: table of contents, codes and CD-Text, secure reads (libcdio-paranoia) with offset correction, disc IDs, AccurateRip, MusicBrainz lookups |
| `kyumus-import` | Import from zips and folders, CD rips (verification, tags, log, cue), naming templates, tag and cover editing, journaled changes with undo |
| `kyumus-gtk` | The app (`kyumus` binary): browsing, search, playback, queue, MPRIS, import and editing |
| `kyumus-cli` | Command-line tools: `library …`, `import`, `cd …`, `tags`, `cover`, `replaygain`, `devices`, `play`, `gen-tones` |
| `kyumus-dsp` | Sound analysis shared by the desktop and Android apps: the spectrum's FFT and frequency columns |
| `kyumus-ffi` | The library crates exposed to the Android app (UniFFI); the Android app itself is in `android/`, in progress for 2.0 |

## Building

Needs GTK ≥ 4.16, libadwaita ≥ 1.7, GStreamer ≥ 1.24 (with base and good plugins), libcdio and libcdio-paranoia, and Rust ≥ 1.95.

```sh
cargo run --release -p kyumus-gtk   # first run asks for your music folder
cargo run -p kyumus-cli -- devices

# Library index (stored in ~/.local/share/kyumus and ~/.cache/kyumus)
cargo run --release -p kyumus-cli -- library add ~/Music
cargo run --release -p kyumus-cli -- library scan
cargo run --release -p kyumus-cli -- library albums --sort added
cargo run --release -p kyumus-cli -- library search losing religion

# Import a purchase zip or folder (preview first with --dry-run), and undo
cargo run --release -p kyumus-cli -- import --dry-run ~/Downloads/album.zip
cargo run --release -p kyumus-cli -- import ~/Downloads/album.zip
cargo run --release -p kyumus-cli -- import --undo
cargo run --release -p kyumus-cli -- replaygain ~/Music/Artist/Album   # add --write to tag

# Playlists (M3U/M3U8 in and out) and smart playlists
cargo run --release -p kyumus-cli -- playlist import ~/Evening.m3u8
cargo run --release -p kyumus-cli -- playlist smart "Hi-Res This Month" --format hi-res --days 30
cargo run --release -p kyumus-cli -- playlist export 1 ~/Evening.m3u8

# CDs: what's on the disc, the drive's read offset, then rip, verify and import
cargo run --release -p kyumus-cli -- cd info
cargo run --release -p kyumus-cli -- cd offset
cargo run --release -p kyumus-cli -- cd lookup   # sends only the disc ID and TOC
cargo run --release -p kyumus-cli -- cd import   # --offline to skip lookups

# Lyrics: embedded or .lrc, or ask LRCLIB with --online
cargo run --release -p kyumus-cli -- lyrics ~/Music/Artist/Album/01.flac --online
```

Translations live in `po/`. `po/update-pot.sh` regenerates `po/kyumus.pot` (needs GNU gettext ≥ 0.24 for Rust) and merges it into each language listed in `po/LINGUAS`; `po/build-mo.sh DIR` compiles them. The app looks for catalogs in `<prefix>/share/locale`, or in `$KYUMUS_LOCALEDIR`.

To install a release with automatic updates: `flatpak install --user https://kyumus.app/kyumus.flatpakref`. Releasing is described in [docs/release.md](docs/release.md).

To build the Flatpak from source (offline, from `build-aux/cargo-sources.json`):

```sh
flatpak-builder --force-clean --user --install build-dir build-aux/io.github.kyumus.Kyumus.json
flatpak run io.github.kyumus.Kyumus
```

Problems are logged to `~/.local/state/kyumus/kyumus.log` (in the Flatpak, under `~/.var/app/io.github.kyumus.Kyumus/`). About → Troubleshooting shows a diagnostics report to copy or save. Nothing is sent anywhere.

Discogs lookups happen only when you press "Check on Discogs" on an album page, and need your own Discogs token, kept in your desktop keyring. Discogs figures are kept in memory only, and dropped after six hours, as Discogs' API terms require. This application uses Discogs’ API but is not affiliated with, sponsored or endorsed by Discogs. ‘Discogs’ is a trademark of Zink Media, LLC.

Website: <https://kyumus.app>. Source: <https://github.com/kyumus/Kyumus>. The app ID is `io.github.kyumus.Kyumus`, matching the `kyumus` GitHub organisation.

Kyumus is free software under the GNU General Public License, version 3 or later (see [LICENSE](LICENSE)).

Kyumus was called Qobux during development. On first start it moves an existing library from `~/.local/share/qobux` and `~/.cache/qobux` to the new folders, unless those already exist.
