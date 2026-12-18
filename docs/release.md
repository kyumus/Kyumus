# Releasing Kyumus

## Before a release

1. Bump `version` in the workspace `Cargo.toml` (and the `kyumus-*` dependency versions in each crate), and add a `<release>` entry at the top of `data/io.github.kyumus.Kyumus.metainfo.xml`, and change the tag in its screenshot URLs. About → What's New shows that entry; a unit test checks the two versions match.
   Update the version in the README's Status section, and its one-line summary when a minor or major version adds something notable.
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
| `--share=network` | Optional lookups the user turns on or confirms: lyrics from LRCLIB, covers from the Cover Art Archive, for CDs the disc ID and table of contents to MusicBrainz and AccurateRip, and, when the user presses Check on Discogs, the release's MusicBrainz ID, barcode or catalogue number to MusicBrainz and Discogs, with the user's own Discogs token. Nothing else is sent. |
| `--own-name=org.mpris.MediaPlayer2.Kyumus` | Media keys and the desktop's media controls (MPRIS). |

Music folders outside Music and Downloads are added through the folder chooser, which grants access through the document portal. Those folders are scanned, and Rescan (Ctrl+R) picks up changes, but changes made outside Kyumus aren't noticed automatically: file watching doesn't reach through the portal.

## Publishing a release

Kyumus is distributed from its own Flatpak repository at <https://kyumus.app/repo/> (the `kyumus/repo` GitHub repository, served by Pages), and as a bundle on each GitHub release. Users install with `flatpak install --user https://kyumus.app/kyumus.flatpakref` (or the bundle) and then get updates from the repository.

1. Commit the release, wait for CI to pass, then tag and push the tag:

   ```sh
   git tag -a v1.3.2 -m "Kyumus 1.3.2" && git push origin v1.3.2
   ```

2. Build the tag into the repository and make the bundle:

   ```sh
   build-aux/publish-repo.sh 1.3.2
   ```

   This expects the `kyumus/repo` checkout at `../flatpak-repo` (or `KYUMUS_REPO_DIR`) and the signing key in your GPG keyring. It signs every commit and the summary, keeps the last ten builds, and generates static deltas so updates download only what changed. The bundle (in `dist/`) carries the repository's URL and key, so a bundle install updates from the repository too.
3. Publish: commit and push `../flatpak-repo` (the script prints the commands), then create the GitHub release with `dist/Kyumus-1.3.2-x86_64.flatpak` and its `.sha256` attached.
4. The Android APK. CI builds and signs it for the tag (the `kyumus-android-release` artifact). Once CI has passed for the tag:

   ```sh
   build-aux/publish-android.sh 1.3.2
   ```

   It fetches that APK and checks that it is signed with Kyumus's release key (the SHA-256 in `build-aux/kyumus-android.fingerprint`) and carries the tag's version (2.0.0 is version code 20000). Then it writes `dist/Kyumus-1.3.2.apk` and its `.sha256`, and the website's `android/latest.json` (in `../kyumus.github.io`, or `KYUMUS_SITE_DIR`), with the first paragraph of the version's metainfo release entry as its notes. It prints the rest, in order: upload the APK to the GitHub release, check it is there, then commit and push `latest.json`. Kyumus on phones checks that file once a day, so it goes live last; no phone is offered a download that isn't there yet.
5. Update the download links on the website (`kyumus/kyumus.github.io`, the bundle's file name in `index.html`).

**The signing key** is "Kyumus Flatpak repository", fingerprint `4C16 AA66 F4CB 960A 20F7 1257 A058 0C03 C2B8 E182`, RSA 4096, no expiry and no passphrase. The public key is `build-aux/kyumus-repo.gpg`; the website's `kyumus.flatpakref` and `kyumus.flatpakrepo` embed it, base64-encoded. Backups of the private key and a revocation certificate are kept off GitHub by the maintainer. Losing the key means every user has to re-add the repository with a new one; leaking it means anyone could sign updates, so revoke it and publish a new key.

**The Android signing key** (an upload key of our own; the APK isn't on Google Play) is held as the repository secrets `KYUMUS_KEYSTORE_BASE64`, `KYUMUS_KEYSTORE_PASSWORD`, `KYUMUS_KEY_ALIAS` and `KYUMUS_KEY_PASSWORD`, which CI uses; its certificate's SHA-256 is `build-aux/kyumus-android.fingerprint`. Keep a backup of the keystore off GitHub. Losing it means installed copies can't be updated: Android only installs an update signed with the same key, so everyone would have to uninstall and install again.

**Size:** each release adds about 10 MB to the repository (the app, its debug symbols and the deltas). GitHub Pages sites can be up to 1 GB, so pruning keeps the published repository small; the `kyumus/repo` Git history grows by about the same amount per release.

## Screenshots

The metainfo screenshots are made from an invented demo library (generated covers, silent tracks, made-up names and lyrics), so they can be published:

```sh
cargo build --release -p kyumus-gtk -p kyumus-cli
build-aux/screenshots/make-demo-library.py /tmp/kyumus-demo
build-aux/screenshots/take-screenshots.sh /tmp/kyumus-demo   # writes data/screenshots/
```

The second script runs Kyumus in a headless mutter on a private D-Bus session, so the shots are always 1200×800 and nothing appears on screen. Needs Pillow, ffmpeg, metaflac and mutter. The demo library includes a paired phone, "Pocket", with four albums and a playlist sent, for the Phone page; screenshot runs don't start the sync server, so nothing listens or announces itself.

The phone screenshots (`fastlane/metadata/android/en-US/images/phoneScreenshots/`, numbered in the order shown) come from the same demo library on the `kyumus-phone` emulator (1080×2400 at 420 dpi, dark mode), never from a real phone's music:

1. Start it (`emulator -avd kyumus-phone -no-window -no-audio`), install a debug build, and copy the demo music in, with the colons in names changed to " - " (Android's shared storage refuses them; the tags keep them): `adb push <copy>/. /sdcard/Music/`. Grant "All files access" (`adb shell appops set io.github.kyumus.Kyumus MANAGE_EXTERNAL_STORAGE allow`) and turn on dark mode (`adb shell cmd uimode night yes`).
2. Status bar demo mode, once: `adb shell settings put global sysui_demo_allowed 1`, then `am broadcast -a com.android.systemui.demo -e command` with `enter`, `clock -e hhmm 1200`, `battery -e level 100 -e plugged false`, `network -e wifi show -e level 4 -e fully true -e mobile hide` and `notifications -e visible false`. Repeating the network command stacks extra icons; `exit` and start again.
3. Take, with `adb exec-out screencap -p`: the Library; Saffron Hours; now playing on its first track, paused at 0:45 (Cover, then Lyrics, where "Stay a little longer" is the current line); and Settings scrolled to the equaliser, on, with Rock.

## Diagnostics

Kyumus keeps everything local:

- **Log:** warnings and errors go to `kyumus.log` in `$XDG_STATE_HOME/kyumus` (in the Flatpak, `~/.var/app/io.github.kyumus.Kyumus/.local/state/kyumus`). It is rotated at 1 MB.
- **Crashes:** a panic writes a backtrace to the log and leaves `last-crash.txt`. On the next start Kyumus says so and offers to copy the report.
- **About → Troubleshooting** shows the same report (versions, sandbox, output and devices, PipeWire clock settings, library size, recent log) with copy and save buttons. Paths under the home folder are written as `~`.

## Flathub

Kyumus isn't on Flathub. Flathub's [Generative AI policy](https://docs.flathub.org/docs/for-app-authors/requirements#generative-ai-policy) doesn't allow AI-generated or AI-assisted manifests or submission pull requests, and requires disclosure of AI-generated material in the app. Much of Kyumus, including this manifest, was written with an AI assistant. A Flathub submission would need a manifest and pull request written by hand, with that disclosure, and a longer development history than the project has so far.
