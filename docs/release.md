# Releasing Kyumus

## Before a release

1. Bump `version` in the workspace `Cargo.toml` (and the `kyumus-*` dependency versions in each crate), and add a `<release>` entry at the top of `data/io.github.kyumus.Kyumus.metainfo.xml`. About → What's New shows that entry; a unit test checks the two versions match.
2. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`.
3. If `Cargo.lock` changed, regenerate the Flatpak's crate list:

   ```sh
   build-aux/flatpak-cargo-sources.py > build-aux/cargo-sources.json
   ```

4. If UI text changed, `po/update-pot.sh`.
5. Check the data files:

   ```sh
   desktop-file-validate data/io.github.kyumus.Kyumus.desktop
   appstreamcli validate --no-net data/io.github.kyumus.Kyumus.metainfo.xml
   ```

## Flatpak

`build-aux/io.github.kyumus.Kyumus.json` builds without network access, as Flathub requires: every crate is a source in `cargo-sources.json`, checked against `Cargo.lock`'s checksums. libcdio and libcdio-paranoia, which the GNOME runtime doesn't include, are built first from release tarballs pinned by SHA-256.

```sh
flatpak-builder --force-clean --user --install build-dir build-aux/io.github.kyumus.Kyumus.json
flatpak run io.github.kyumus.Kyumus
```

Lint as Flathub does (with the `org.flatpak.Builder` app installed):

```sh
flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest build-aux/io.github.kyumus.Kyumus.json
flatpak run --command=flatpak-builder-lint org.flatpak.Builder builddir build-dir
```

### Permissions

| Permission | Why |
|---|---|
| `--socket=wayland`, `--socket=fallback-x11`, `--share=ipc` | The window. |
| `--socket=pulseaudio` | Standard output, through the desktop's sound server. |
| `--filesystem=xdg-run/pipewire-0` | Rate-matched output, which talks to PipeWire directly. |
| `--device=all` | Bit-perfect output opens the DAC (`/dev/snd`) exclusively. Flatpak has no narrower permission for sound devices. Also covers the GPU, and CD drives (`/dev/sr*`) for ripping. |
| `--filesystem=xdg-music` | The library. Write access is needed for importing, renaming, tag editing and covers. |
| `--filesystem=xdg-download` | The Import page lists purchase zips in Downloads and can move them into the library. |
| `--share=network` | Optional lookups the user turns on or confirms: lyrics from LRCLIB, covers from the Cover Art Archive, and for CDs the disc ID and table of contents to MusicBrainz and AccurateRip. Nothing else is sent. |
| `--own-name=org.mpris.MediaPlayer2.Kyumus` | Media keys and the desktop's media controls (MPRIS). |

Music folders outside Music and Downloads are added through the folder chooser, which grants access through the document portal. Those folders are scanned, and Rescan (Ctrl+R) picks up changes, but changes made outside Kyumus aren't noticed automatically: file watching doesn't reach through the portal.

## Screenshots

The metainfo screenshots are made from an invented demo library (generated covers, silent tracks, made-up names and lyrics), so they can be published:

```sh
cargo build --release -p kyumus-gtk -p kyumus-cli
build-aux/screenshots/make-demo-library.py /tmp/kyumus-demo
build-aux/screenshots/take-screenshots.sh /tmp/kyumus-demo   # writes data/screenshots/
```

The second script runs Kyumus in a headless mutter on a private D-Bus session, so the shots are always 1200×800 and nothing appears on screen. Needs Pillow, ffmpeg, metaflac and mutter.

## Diagnostics

Kyumus keeps everything local:

- **Log:** warnings and errors go to `kyumus.log` in `$XDG_STATE_HOME/kyumus` (in the Flatpak, `~/.var/app/io.github.kyumus.Kyumus/.local/state/kyumus`). It is rotated at 1 MB.
- **Crashes:** a panic writes a backtrace to the log and leaves `last-crash.txt`. On the next start Kyumus says so and offers to copy the report.
- **About → Troubleshooting** shows the same report (versions, sandbox, output and devices, PipeWire clock settings, library size, recent log) with copy and save buttons. Paths under the home folder are written as `~`.

## Before submitting to Flathub

These need decisions or accounts that only the maintainer has:

- **App ID and URLs:** the homepage, bug tracker and screenshot URLs in the metainfo point at `github.com/FrasSmith/Kyumus`. Flathub only accepts an `io.github.<name>` app ID from whoever controls `github.com/<name>`, so `io.github.kyumus.Kyumus` needs a `kyumus` organisation (with the repository moved or mirrored there) before submitting. The alternative, `io.github.FrasSmith.Kyumus`, means renaming the desktop file, metainfo, icons and manifest, and moving existing users' Flatpak data from `~/.var/app/io.github.kyumus.Kyumus`.
- **Source:** the manifest builds from the local checkout (`"type": "dir"`). For Flathub, replace that with a `git` source pointing at the release tag and its commit.
- **Tag:** tag the release (`v1.0.0`) so the screenshot URLs resolve.
