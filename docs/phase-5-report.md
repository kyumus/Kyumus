# Phase 5 report: Polish and lyrics

Date: 2026-11-28. Branch `phase-5`. Same machine as before. GUI tests used a copy of the library in a scratch folder, with `XDG_CONFIG_HOME` and `XDG_DATA_HOME` pointed at scratch folders and the null audio output. No real library, app data or audio settings were touched. The only network use was LRCLIB, for two tracks, while checking lyrics.

## What was built

### Playlists

- **Storage** (schema V4): `playlists` (name, optional smart rule as JSON, timestamps) and `playlist_entries` (playlist, position, path).
  - Entries are stored by **path**, not track ID, so a rescan can't break them and a playlist can keep a file that is currently missing.
  - Missing entries are shown dimmed as "Missing · path" and are kept.
- **Following moves:** when Qobux renames files, imports, or undoes either, the journal's moves are applied to playlist entries (`Library::relink`). This means playlists survive Rename Files and a "replace" import.
- **Smart playlists** are rules evaluated against each album's best copy:
  - format: any, hi-res, CD quality, lossless or lossy;
  - added within N days;
  - genre, artist or composer contains;
  - year range;
  - sort: recently added, album, title or random;
  - limit.
  - The edit dialog shows a live count of matching tracks.
- **M3U/M3U8:**
  - **Import** reads `#EXTM3U` or plain lists. It handles a BOM, falls back to Latin-1, resolves relative paths and `file://` URLs (percent-decoded), turns `\` into `/`, and skips other URLs.
  - **Export** writes `#EXTINF` lines with paths relative to the playlist file. The file is written atomically.
- **GTK:**
  - **Playlists section:** a list of playlists with an empty state and a "+" menu (New Playlist, New Smart Playlist, Import M3U).
  - **Playlist page:** each row shows the cover, title, artist, quality and time. Rows can be reordered by dragging. Page actions: play, shuffle, add to queue, rename, edit rule, export and delete.
  - **"Add to Playlist…"** is in the album's menu and the track context menu. The queue can be saved as a playlist.
- **CLI:** `qobux playlist list | show | import | export | smart | delete`.

### Lyrics

- **Parser** (`qobux_library::lyrics`) handles:
  - `[mm:ss.xx]` and `[mm:ss:xx]` stamps, including several stamps on one line;
  - `[offset:]`;
  - enhanced-LRC word stamps, which are removed;
  - plain text.
- **Sources, in order:**
  1. a sidecar `.lrc` file;
  2. embedded synced lyrics;
  3. embedded plain lyrics;
  4. LRCLIB, if it is switched on.
- **LRCLIB** (`qobux_import::lrclib`) is off by default, under Preferences → Playback → Find Lyrics Online.
  - It first tries `/api/get` with artist, title, album and length, then `/api/search` accepting results whose length is within ±2 s. Synced lyrics are preferred.
  - Nothing else is sent. The User-Agent is the generic "Qobux/0.1 (local music player)".
  - **Caching:** results are cached under `~/.cache/qobux/lyrics`. A "not found" result is retried after 14 days.
- **Lyrics view:** the player sheet has a Queue/Lyrics switch, and Ctrl+L opens it.
  - Synced lyrics highlight the current line and scroll smoothly to keep it in view. After the user scrolls by hand, following pauses for 4 s.
  - Clicking a line seeks to it.
  - Plain lyrics are shown as text.
  - When nothing is found, the view offers Search Online or Try Again.
- **CLI:** `qobux lyrics FILE [--online]`.

### Motion

- **Cover flight:** opening an album from a grid makes its cover grow from the tile into the album page's hero image (380 ms, ease-out) while the page fades in. A transparent layer over the window draws the moving cover.
  - The flight runs only if the press happened within the last second and the cover has art.
  - Otherwise the normal page transition is used.
- **Crossfades:** the player bar's cover, the sheet's cover and the blurred backdrop crossfade when the art changes (600 ms for the backdrop). The old image stays until the new one has loaded, so there's no flash.
- **Reduced motion:** all of this uses `adw::TimedAnimation`, which jumps to the end when animations are off. The flight checks the same setting and is skipped. The CSS has a reduced-motion query for its transitions.

### Themes and accent

- **Preferences → Appearance:**
  - style: system, light or dark;
  - **Accent from cover:** on by default. When it is off, the system accent colour is used.
- **High contrast** was checked with `ADW_DEBUG_HIGH_CONTRAST=1`.
  - Cover accents are turned off, because their contrast can't be guaranteed.
  - The current lyrics line is underlined as well as coloured.
  - Lyrics lines that aren't current are less faint.
  - The `prefers-contrast` media query didn't take effect under libadwaita's debug switch. Instead, the window gets a `.high-contrast` class from `StyleManager::is_high_contrast`.
- **Screenshots checked:** the player sheet with synced lyrics in light, dark and high contrast.

### Keyboard

- **Shortcuts window** (Ctrl+? or the main menu) lists four groups: General, Playback, Navigation, and Queue and Playlists.
- **List keys:** in the queue and in playlists, **Alt+Up/Down** moves the focused track and **Delete** removes it. Focus follows the moved track.
  - In the queue, the playing track can't be deleted this way.
  - Smart playlists ignore these keys.
  - One key controller sits on each list; rows are registered when they are created.

### Accessibility

- **Labels:** every icon-only button has an accessible label. Sidebar rows, the search entry, and the seek and volume sliders are named too.
- **List rows** announce useful text:
  - album tracks: "3. Title, 4:12";
  - queue and playlist rows: "Title, Artist, time".
- **AT-SPI audit:** a script walks Qobux's accessibility tree on the session bus and lists interactive controls without a name.

  | Screen | Interactive | Unnamed |
  |---|---|---|
  | Album page | 38 | 0 |
  | Playlist page | 35 | 0 |
  | Player sheet | 46 | 0 |
  | Import page | — | 0 |
  | Preferences | — | 2 (libadwaita's own combo row popover items) |

### Translations

- **Setup:** gettext via `gettext-rs` (using the system libintl), with text domain `qobux`.
  - The catalog is found in `<exe>/../share/locale` (so `/app/share/locale` in the Flatpak) or in `$QOBUX_LOCALEDIR`.
  - GTK sets the locale itself.
- **Helpers:**
  - `tr`;
  - `N_` marks strings in constant tables, which are translated where they are used;
  - `trf` takes named placeholders (`"Could not import {name}: {e}"`), so translators can reorder them;
  - `ntr` handles plurals.
- **Counts** such as "8 tracks" and "1 copy" go through `ngettext` per noun, so languages with other plural rules work.
- **Catalog:** 278 strings (12 with plurals), extracted with xgettext's Rust support.
  - `po/update-pot.sh` regenerates and merges; `po/build-mo.sh` compiles; the Flatpak manifest installs the compiled catalogs.
  - `po/LINGUAS` is empty: no translations are shipped yet.
- **Checked:** a test French catalog (15 strings, kept out of the repo), with a French locale built locally (`localedef` + `LOCPATH`). The sidebar, search placeholder, page title and the "Intelligente · 8 morceaux" plural form showed in French.

## Problems found and fixed

- **GTK accessibility warnings:** the first version of the list keys added a key controller to every row while the row was being bound. When the restored queue filled at startup, GTK logged 35 `gtk_accessible_update_*` and `gtk_widget_insert_after` warnings. The Phase 4 build with the same queue logged none.
  - **Bisecting:** an empty queue gave none, and removing the per-row handlers together with the row labels gave none.
  - **Fix:** one controller per list. With the labels set directly, there are now 0 warnings on the playlists, playlist, album and sheet screens.
- **Text that must not be translated:** the automatic `tr()` wrapping caught three strings that aren't UI text: a page tag, a thread name and the lyrics cache file name. They were changed back, and empty strings were unwrapped (gettext treats `""` as the catalog header).
- **Flight start and end were the same:** the album page hadn't been laid out when the flight began. The flight now waits up to 10 frames for the hero's position.
- **Menu item with no target:** "Add to Playlist…" in the album's menu needed an explicit `()` target to trigger its action.

## Limits and not done

- **Orca** wasn't run by ear. The accessibility check is the AT-SPI audit above, which proves every control has a name but not that the reading order or announcements sound right.
- **Not exercised end to end:** keyboard moves in lists, because sending keystrokes system-wide could type into other windows. The focus logic has a unit test.
- **Not captured:**
  - the shortcuts window, which is a separate window that the screenshot option doesn't capture;
  - a frame from the middle of the flight. Its start and end positions were logged and the final page rendered correctly.
- **No translations shipped:** only the tooling and a test catalog.
- **Smart playlists** match albums by their best copy, so a smart playlist never lists two copies of the same album.
- **Engine stall:** the rare Phase 4 stall (about 1 in 150 seek-after-end test runs) is unchanged.
