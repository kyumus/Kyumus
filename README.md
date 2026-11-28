# Qobux

An art-first, bit-perfect music player for Linux, written in Rust with GTK4 and libadwaita. It plays music you own, including Qobuz purchases downloaded from qobuz.com.

Status: Phase 1 (library core). See [ROADMAP.md](ROADMAP.md), [docs/phase-0-report.md](docs/phase-0-report.md) and [docs/phase-1-report.md](docs/phase-1-report.md).

## Layout

| Crate | Purpose |
|---|---|
| `qobux-player` | GStreamer playback, output modes, signal-path / bit-perfect checks |
| `qobux-library` | Scanning, album/variant grouping, SQLite + FTS5 index, cover selection, folder watching |
| `qobux-art` | Cover finding, decoding, caching and palettes |
| `qobux-gtk` | The app (`qobux` binary) |
| `qobux-cli` | Command-line tools: `library …`, `devices`, `play`, `gen-tones` |

## Building

Needs GTK ≥ 4.14, libadwaita ≥ 1.6, GStreamer ≥ 1.24 (with base and good plugins) and Rust ≥ 1.90.

```sh
cargo run --release -p qobux-gtk -- ~/Music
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
