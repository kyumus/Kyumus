# Qobux

An art-first, bit-perfect music player for Linux, written in Rust with GTK4 and libadwaita. It plays music you own, including Qobuz purchases downloaded from qobuz.com.

Status: Phase 5 (polish: playlists and smart playlists, synced lyrics, cover motion, themes and accent colour, keyboard and screen-reader support, gettext translations). See [ROADMAP.md](ROADMAP.md) and the reports in [docs/](docs/).

## Layout

| Crate | Purpose |
|---|---|
| `qobux-player` | Play queue and gapless GStreamer engine, output modes, signal-path / bit-perfect checks, EBU R128 loudness |
| `qobux-library` | Scanning, album/variant grouping, SQLite + FTS5 index, cover selection, folder watching |
| `qobux-art` | Cover finding, decoding, caching and palettes |
| `qobux-import` | Import from zips and folders, naming templates, tag and cover editing, journaled changes with undo |
| `qobux-gtk` | The app (`qobux` binary): browsing, search, playback, queue, MPRIS, import and editing |
| `qobux-cli` | Command-line tools: `library …`, `import`, `tags`, `cover`, `replaygain`, `devices`, `play`, `gen-tones` |

## Building

Needs GTK ≥ 4.16, libadwaita ≥ 1.7, GStreamer ≥ 1.24 (with base and good plugins) and Rust ≥ 1.90.

```sh
cargo run --release -p qobux-gtk   # first run asks for your music folder
cargo run -p qobux-cli -- devices

# Library index (stored in ~/.local/share/qobux and ~/.cache/qobux)
cargo run --release -p qobux-cli -- library add ~/Music
cargo run --release -p qobux-cli -- library scan
cargo run --release -p qobux-cli -- library albums --sort added
cargo run --release -p qobux-cli -- library search losing religion

# Import a purchase zip or folder (preview first with --dry-run), and undo
cargo run --release -p qobux-cli -- import --dry-run ~/Downloads/album.zip
cargo run --release -p qobux-cli -- import ~/Downloads/album.zip
cargo run --release -p qobux-cli -- import --undo
cargo run --release -p qobux-cli -- replaygain ~/Music/Artist/Album   # add --write to tag

# Playlists (M3U/M3U8 in and out) and smart playlists
cargo run --release -p qobux-cli -- playlist import ~/Evening.m3u8
cargo run --release -p qobux-cli -- playlist smart "Hi-Res This Month" --format hi-res --days 30
cargo run --release -p qobux-cli -- playlist export 1 ~/Evening.m3u8

# Lyrics: embedded or .lrc, or ask LRCLIB with --online
cargo run --release -p qobux-cli -- lyrics ~/Music/Artist/Album/01.flac --online
```

Translations live in `po/`. `po/update-pot.sh` regenerates `po/qobux.pot` (needs GNU gettext ≥ 0.24 for Rust) and merges it into each language listed in `po/LINGUAS`; `po/build-mo.sh DIR` compiles them. The app looks for catalogs in `<prefix>/share/locale`, or in `$QOBUX_LOCALEDIR`.

Flatpak (development manifest):

```sh
flatpak-builder --force-clean build-dir build-aux/io.github.qobux.Qobux.Devel.json
flatpak-builder --run build-dir build-aux/io.github.qobux.Qobux.Devel.json qobux
```

The app ID `io.github.qobux.Qobux` is a placeholder until the project has a home.
