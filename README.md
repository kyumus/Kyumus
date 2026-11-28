# Qobux

An art-first, bit-perfect music player for Linux, written in Rust with GTK4 and libadwaita. It plays music you own, including Qobuz purchases downloaded from qobuz.com.

Status: Phase 3 (playback: gapless, bit-perfect output, MPRIS). See [ROADMAP.md](ROADMAP.md) and the reports in [docs/](docs/).

## Layout

| Crate | Purpose |
|---|---|
| `qobux-player` | Play queue and gapless GStreamer engine, output modes, signal-path / bit-perfect checks |
| `qobux-library` | Scanning, album/variant grouping, SQLite + FTS5 index, cover selection, folder watching |
| `qobux-art` | Cover finding, decoding, caching and palettes |
| `qobux-gtk` | The app (`qobux` binary): browsing, search, playback, queue, MPRIS |
| `qobux-cli` | Command-line tools: `library …`, `devices`, `play`, `gen-tones` |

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
```

Flatpak (development manifest):

```sh
flatpak-builder --force-clean build-dir build-aux/io.github.qobux.Qobux.Devel.json
flatpak-builder --run build-dir build-aux/io.github.qobux.Qobux.Devel.json qobux
```

The app ID `io.github.qobux.Qobux` is a placeholder until the project has a home.
