# Kyumus for Android: design brief

Status: draft for review. This sets the look, layout and behaviour of the Android app before its screens are built. Product facts live in `PRODUCT.md`; the plan and phases are in `docs/v2-plan.md`.

## 1. Who and when

The listener is one person who owns their music. They use the phone in two situations:

- **At home, sitting down, often with a DAC.** They browse the collection, read lyrics and watch the spectrum. Unhurried, two hands, good light or a dim room. This is the scene the app is designed for.
- **In the car.** They pick music before setting off, then use Android Auto. The phone screen is barely seen while driving; Auto's own templates take over.

Library screens are for getting things done: finding an album quickly and recognising it by its cover. Now playing is for being inside the music: the cover, lyrics or spectrum fill the screen and the controls recede.

## 2. What it must achieve

- From opening the app to music playing takes **two taps**: an album in the grid, then Play.
- **It is recognisably Kyumus.** The cover leads, its colour carries the album and now-playing screens, art is rounded at 8 dp, and lyrics and the spectrum are full views, not extras.
- **It is honest about the sound.** Now playing states what happens between file and output, including when Android changes it.
- **It is native Material 3.** A fluent Android user should find nothing off-spec: navigation, Back, sheets, chips and sliders all behave as Android does. It is not a port of the GNOME app.

## 3. Direction

**One Kyumus, speaking Material.** The library chrome is plain Material You: wallpaper colours, Roboto and standard components, so it sits naturally on the phone. Opening an album or now playing switches into **the album's world**: a Material colour scheme generated from that cover's accent, a soft cover-tinted backdrop, and large rounded art. The moment of entering an album is the signature. The cover grows from its grid tile into the page while the colours change around it.

The rule that keeps this coherent: **the wallpaper's colours are for the app; the cover's colours are for the music.**

### Colour

- **Library screens**: the grid, lists, search, playlists, settings and the mini player.
  - On Android 12 and later, use dynamic colour from the wallpaper.
  - Otherwise, fall back to a static scheme seeded from the Kyumus icon's colour.
- **Album pages and now playing**:
  - The accent comes from the cover's palette, computed by kyumus-art exactly as on the desktop.
  - Material's content-based scheme generator turns it into a full scheme: primary, containers and surfaces, in both light and dark. Using Material's generator rather than raw cover colours guarantees readable contrast, which the desktop's `accent.rs` has to adjust by hand.
- **Backdrop** behind album pages and now playing:
  - The cover is heavily blurred and laid over the surface colour at low strength, echoing the desktop. Blur needs Android 12 or later.
  - Android 11 gets a gradient made from the cover's palette instead.
- **Edge to edge**: on a phone, an album page's colours reach both edges of the screen. The strip under the clock takes them, and so do the mini player and the navigation bar below the page, fading over 400 ms as the page opens and back as it closes. They take the open album's colours, not the playing one's, because they belong to the page. On a tablet the bars sit beside or under both panes, so they keep the library's colours.
- **Changing colour**: when the scheme changes (a track from another album starts, or another album opens), colours cross-fade over about 400 ms. With animations turned off, they switch instantly.
- **Light and dark** follow the system. Dark is designed in its own right, not inverted: the dim room at home is a main scene.
- **Signal path status never uses red or the error colour**: resampling is a fact, not a fault.

### Type

- Roboto, the system face, on the Material type scale, in sp so it follows the system font size.
- **Album title**:
  - On the album page: Headline Medium.
  - In now playing: Headline Small, bold, as heavy as the desktop.
  - Artist: Title Medium.
  - The metadata line: Body Medium in the on-surface-variant colour.
- **Durations, track numbers, the format line and the signal path** use tabular figures, as on the desktop.
- **Lyrics**:
  - The current line is Headline Small, bold.
  - The other lines are the same size, faded.
  - Lines are left-aligned with generous spacing, and the view scrolls smoothly to keep the current line in the upper third.

### Shape and art

- Covers are rounded at **8 dp** at every size, from list thumbnails to the full now-playing cover. This is the Kyumus mark, so it overrides Material's default shape scale for art only.
- Buttons, chips, cards and sheets keep Material 3's own shapes.
- **No cover** shows the album's accent colour with a centred music icon, the same placeholder as the grid has today.

## 4. Structure

### Phone (compact width)

**Navigation**: a Material navigation bar with three destinations: **Library, Playlists, Search**. The app opens to Library on Albums.
- Icons are filled when selected and outlined otherwise. Switching destinations fades through.
- Each destination keeps its own pages: an album opened from Search is still there after a visit to Library.
- Choosing the destination already shown closes its pages and returns to its top level.
- Back closes the top page. At the top level of Playlists or Search, Back goes to Library; at Library's, it leaves the app.
- The mini player sits directly above the bar.

**Library**
- A top app bar titled "Library". On the right: sort, then the overflow menu (Settings, Rescan).
  - Sort appears for Albums and Tracks; artists, composers, genres and tags are always A–Z. It opens a menu headed "Sort albums" or "Sort tracks", with the current order ticked.
  - Albums sort as on the desktop: **Artist, Title, Year** (newest first) and **Recently added**.
  - Tracks sort by **Artist** (the library's own order: artist, then year, album and track), **Title**, **Album** or **Year** (newest first). Within each group, an album's tracks stay in order.
  - Both choices are remembered. A new order starts at the top of the list.
- Below it, a single row of filter chips: **Albums · Artists · Composers · Genres · Tags · Tracks**. One is selected, and the app remembers the choice.
- **Albums** is an adaptive grid of covers, 2 columns on the Honor, with the title and artist beneath each.
  - Hi-res albums get the desktop's quality pill after the artist's name, with the short form ("24/96", "DSD64") in bold tabular figures. Only hi-res albums get one. TalkBack reads it as "Hi-Res" and the full quality.
  - Albums with several copies get a small "2 copies" line under the artist. It has its own line because a 152 dp tile has no room beside the name and the pill.
- **Artists, Composers, Genres and Tags** are lists with a thumbnail made from one of their covers: round for people (artists, composers), rounded like every cover for genres and tags. Each row says how many albums.
  - A genre or tag opens a page of its albums, with Back, the name and the count at the top.
  - An artist or composer opens their page, laid out as the desktop's artist page:
    - At the top: Back, the name, and *N albums · appears on M · K works*.
    - **Albums**: their own albums, oldest first, as a discography reads, each tile showing its year.
    - **Works**, for anyone who composed: each work with its first recording's cover and *N recordings · M movements*. Tapping a work opens the albums that record it (album, *artist · year*); tapping one opens the album. Works stay open while an album is open over the page.
    - **Appears On**: albums they perform on without being the album artist, each tile naming whose album it is.
    - A composer with no albums of their own leads with Works.
    - An artist found in Search opens the same page.
  - With none, the list says where they come from: the Composer or Genre tags, or for personal tags, the desktop once sync arrives.
- **Tracks** is a long list: title, then *artist · album*, and the length. Tapping a track plays on through the list from it, in the order shown, up to 200 tracks.
- **Scanning** shows a line under the chips in the desktop's words, "Reading tags · 340 of 1,240", over a progress bar. The other steps ("Finding music", "Updating library", "Caching covers") have no count, so their bar runs without one.
  - It appears only once a scan has run for half a second, so the quick check at every launch doesn't flash a bar.
  - Scanning never blocks browsing: it runs on its own connection to the index, as the desktop's does.

**Playlists**
- The playlists, each with a queue icon (a sparkle for smart playlists) and its track count.
- A playlist page has Back, the name and *tracks · length*, plus "N missing" when entries point at files not in the library.
- Then Play and Shuffle, and the tracks with their own covers and *artist · album*. Tapping one plays the playlist from it.
- **Favourites** always leads the list, with a heart, and opens like a playlist, most recent first.
- With no playlists, it says one can be made from a track's menu, or the desktop's brought over with sync.

**Search**
- A rounded search field at the top, focused when you arrive with nothing typed, so the keyboard is ready.
- Results update as you type, in three groups: **Artists**, **Albums** and **Tracks**, each matching every word as a prefix, as the desktop's search does.
- An artist opens their albums; an album opens its page; a track plays within its album, so the album carries on after it.
- Results scroll clear of the keyboard. Back from a result returns to them with the query kept.
- No match says "Nothing matches "…"".

**Album page** (it opens over Library, and predictive Back returns to the grid):
1. The cover, full width with 16 dp margins, square.
2. Title, the album artists, and the line *year · format · genre*.
   - Each credited artist is a link to their page, as on the desktop; a compilation's "Various Artists" is plain text.
3. A **Play** button (filled) and a **Shuffle** button (tonal) side by side.
   - When several copies exist, a chip above them names the copy shown, e.g. "FLAC 24/96 · 2 copies", and the quality leaves the metadata line.
   - Tapping it opens a "Copies" sheet in the album's colours, best first, marked "Best". Each copy shows its tracks, length and folder.
   - Choosing a copy shows its tracks. Play, Shuffle and the track rows then play that copy.
   - The page opens on the copy that is playing if it's this album, otherwise on the best, as the desktop's "Copies" switch does.
4. The track list:
   - Each row shows the number, title, then the duration aligned right.
   - Under the title, as on the desktop: the track's artist when it differs from the album's (a guest), and on classical albums the composer.
   - Multi-disc albums get "Disc 1" headers. A track with no disc number goes with disc 1.
   - Movements group under their work's name, with the composer under it once instead of under every movement. Each movement row then shows only the movement ("I. Allegro"). The desktop's album page doesn't do this; the phone does.
     - Two or more consecutive tracks of one work make a group. A WORK tag always counts. A title like "Symphony No. 5: I. Allegro" counts only on classical albums, so pop titles such as "Song: Remix" stay alone.
   - A track's overflow menu offers **Play next**, **Add to queue**, **Add to playlist** and **Favourite** (or **Remove from favourites**), each confirmed by a snackbar ("Playing next: …"). With nothing playing, Play next and Add to queue play the track.
   - Add to playlist opens a sheet: **New playlist** first (a dialog asks the name), then the playlists that take tracks; smart playlists don't.
   - A favourite shows a small heart before its length.
   - Favourites are kept as events (track, on or off, when), so sync can send them to the desktop and both sides agree on the latest.
   - Plays are kept the same way: a track counts as played once half of it has played (or four minutes of a long one), once each time it starts, by the desktop's rule. Sync adds them to the desktop's counts.
   - The page keeps its scroll position while another destination is shown.
5. Lyrics and spectrum do not appear here: they belong to now playing.

**Mini player**:
- A bar above the navigation bar while something plays: a small cover, title, artist, a play/pause button, and a thin progress line along its top edge.
- It uses the library's (wallpaper) colours, except under an album page on a phone (see below).
- Tapping it, or swiping it up, opens now playing.

**Now playing** is full screen and opens by growing from the mini player.
- The top bar holds:
  - collapse (a down chevron, plus Back),
  - the cast button. It opens a sheet: "Cast to" with the TVs and speakers found (a spinner and "Looking for TVs and speakers on this network…" until one is), and a note that the TV fetches the music from the phone and that levelling and the equaliser don't apply. While casting, the button shows as connected and the sheet shows "Casting to <TV>", the TV's volume and Stop Casting.
  - the overflow menu (Sleep timer, Go to album, Go to artist, Equaliser and sound).
- The centre holds three views, switched by swiping or by a small three-segment control under the top bar: **Cover · Lyrics · Spectrum**.
  - Cover is the default. The app remembers the last choice per session.
  - **Cover**: as large as fits, with 8 dp corners.
  - **Lyrics**: synced lines over the cover backdrop. Tapping a line seeks to it.
    - Lyrics come from the track's tags or an .lrc beside it, else from an earlier online lookup, kept in the app's cache, one answer per track. The desktop keeps them the same way, and both share the LRCLIB code in kyumus-library.
    - With none, it says "No lyrics for this track", with a tonal **Search online** button. A note under it says what is sent: the artist, title, album and length of the album's tracks, to lrclib.net. Nothing is looked up until it is tapped. Tapping it also looks up the album's other tracks in the background, one at a time, skipping any with lyrics of their own or an answer already cached, and stopping if LRCLIB can't be reached; so the next tracks are ready, on the phone and on a TV being cast to.
    - While asking: "Searching LRCLIB…" with a spinner. Then the lyrics, ending with a small "Lyrics from LRCLIB"; or "LRCLIB has no lyrics for this track" with **Search again**; "Instrumental"; or "Couldn't reach LRCLIB" with **Try again**.
    - A "not found" answer is asked again by itself after two weeks, as on the desktop.
  - **Spectrum**: the desktop's sideways spectrum, 20 Hz to 20 kHz, frequency rising up the screen and scrolling in from the right, in the cover's colours.
    - Tapping switches it to the falling waterfall, as on the desktop.
    - It draws only while visible.
- Below the views:
  - title (bold) and artist,
  - **the signal path line**,
  - the seek slider with elapsed and remaining times,
  - the transport row: shuffle, previous, a large play/pause, next, repeat.
- **Queue**: a button at the right of the top bar, balancing the close button, opens the queue as a bottom sheet.
  - It lists the tracks in the order they will play, with the playing track in the album's colour and earlier tracks dimmed, and the tracks and time left at the top.
  - Tapping a track plays it. Dragging its handle reorders; swiping left removes. TalkBack gets "Move up", "Move down" and "Remove from queue" as actions.
  - While shuffling the order is random, so the sheet says so and hides the drag handles.

### The signal path line

One line in Body Small with tabular figures. Examples:

- `FLAC 24/96 · Android mixer 48 kHz · Speaker`
- `FLAC 16/44.1 · Bluetooth LDAC 96 kHz` (Android reports the codec)
- `FLAC 24/96 · Cast to Smart TV Pro` (casting to Kyumus's own receiver, a page at kyumus.app/cast/ that shows the cover large over a blurred, accent-tinted backdrop of it, the title, progress and the lyrics, which the phone sends for each track, and again when it finds them later; the album folder's full-size cover is sent, as the TCL draws the page at 2560×1440; the TV fetches the file from the phone and decodes it, so the sheet says Kyumus's levelling and effects are off)
- `FLAC 24/96 · Android mixer 96 kHz · USB: SMSL USB AUDIO` (a USB DAC at the track's own rate)

**USB DACs: native rate, not bit-perfect.** On Android 14 and later, with a USB DAC attached, Kyumus asks Android to run the DAC's output at each track's own rate, 32-bit (preferred mixer attributes, which need the ordinary `MODIFY_AUDIO_SETTINGS` permission).
- If the DAC's exact rate isn't offered, Kyumus picks the lowest whole multiple. On the Honor, Android doesn't offer 44.1 kHz, so CD-rate files play at 88.2 kHz.
- Android still mixes, and the Phase 8 DAC test showed the bits don't reach the DAC unchanged. So the sheet's mixer step says "96 kHz, the track's own rate; mixed, so not bit-perfect", or "Resampled to 88.2 kHz" when the rate differs. The line never says "bit-perfect" or "untouched".
- Bit-perfect output would need Kyumus to drive the DAC itself over USB, a large project not planned.

When nothing changes the sound, the line shows a small check icon and uses the primary colour. Otherwise it uses the on-surface-variant colour. Tapping the line opens a bottom sheet with the full path, one step per row, worded like the desktop's readout. Processing (equaliser, analogue character, loudness levelling) appears there as its own steps when switched on.

### Settings

Opened from the Library's overflow menu, as a page with a back arrow, like an artist's page. Grouped under small primary-coloured headings, at a readable width on tablets.

- **Computer** (first): syncing with Kyumus on the desktop.
  - Not paired: a line on what syncing does, and Pair with a Computer, which opens the QR scanner. The desktop's code can also be scanned with the camera app: the `kyumus://pair` link opens Kyumus, which asks "Pair with <computer>?" first.
  - Paired: the computer's name with its status ("Connecting…", "Syncing · 3 of 12 · 40 MB of 210 MB" with a progress bar, "Connected · up to date", "Waiting for Wi-Fi", "Not connected · last synced 5 minutes ago", or what went wrong), Sync Now and Forget (confirmed), and where the music goes (Music/Kyumus).
  - It syncs while Kyumus is open on Wi-Fi, then stays connected so what the desktop sends arrives at once. Arrivals are scanned into the library.
  - On Android 17 and later, pairing first asks for the "nearby devices" permission, which reaching the home network needs. Without it the status reads "Not allowed onto the local network", with an Allow Local Network Access button (which opens the app's settings once the question was refused).
  - Sync in the background (on by default): the same while music plays, and otherwise a sync every 15 minutes or so on Wi-Fi, when Android allows. What arrives meanwhile is scanned when Kyumus next opens.
  - Space: under the folder line, how much music from the computer is here and how much is free on the phone. If the computer held albums back for want of room: "No room for 2 albums (1.4 GB) from <computer>: they come once there is."
  - An album from the computer has a More button beside Play and Shuffle, with Remove from Phone. It asks first ("This frees 248 MB. <computer> stops sending the album…"), then removes it, goes back, and says how much was freed.
  - While music arrives, from anywhere in the app: a strip above the mini player, "Receiving music · 2 of 4" with the size so far and a progress bar; a tap opens Settings. Outside the app, a quiet notification (channel "Music from the computer") with the same progress, then "Music has arrived" (from where, how many files, how much) or "Receiving music stopped" (the rest comes next time). Android 13 on asks once for notifications: on pairing, or when music first arrives with Kyumus open.
  - By cable: plugged into the paired computer, Kyumus syncs over the cable instead, Wi-Fi or not. The first time, Android asks whether to open Kyumus for it ("Use by default for this USB accessory", then OK); after that, plugging in is enough. Nothing opens on screen. A foreground service (type `connectedDevice`) keeps the cable while it is plugged in, with a quiet notification, "Connected to <computer> by cable". The status reads "Connected by cable · up to date" (or "Syncing by cable · …"), and Sync Now is off, as what's sent arrives at once. A line explains this under the background switch. Plugged into another computer, or not yet paired, Kyumus says so in a toast and lets go of the cable.

- **Loudness levelling:** Off (the default), By track, or By album, as radio rows with a line explaining each.
  - It uses the files' ReplayGain tags. By album falls back to the track's values.
  - A file without tags plays unchanged.
  - The gain is held back where the tags' peak says it would clip. The desktop uses a soft limiter instead; Android has no stage for one.
  - When it changes the sound, the signal path line adds "Levelled −6.5 dB". The sheet adds a Levelling step with the gain, and whether it was held back.
- **Equaliser:** a switch, the desktop's presets as chips (a Custom chip appears once a band is moved by hand), and ten band sliders from −24 to +12 dB in half-decibel steps, labelled with the frequency and the gain.
  - The tracks are one neutral colour, with no fill from the left: −24 dB isn't a baseline, and a fill would make 0 dB look like a boost.
  - Bands change live, without a gap.
- **Analogue character:** a switch, Tape, Vinyl or Tube as a segmented button with the character's description beneath, and a drive slider in 5% steps.
- Both are the desktop's own processing (`kyumus-dsp`), in its order: levelling, analogue character, then the equaliser. Off, the audio isn't touched. Their settings are kept in the desktop's format, ready for sync. When on, they are steps in the signal path sheet ("Analogue character: Tube, drive 85%", "Equaliser: Rock"); the line keeps to the format and the device.
- A boost can take a track already levelled to full scale over the top, where Android's output limits it. The desktop's equaliser clips in the same way.
- **Updates** (last): the version ("Kyumus 2.0.0"), Check for updates (on by default), a line on what it does, and Check now with the result ("Up to date · checked 2 minutes ago", or what went wrong).
  - Once a day, when Kyumus is opened, it fetches `kyumus.app/android/latest.json`: the newest version, its code, the APK's GitHub address, SHA-256, size and notes. Nothing else is sent; the user agent is "Kyumus/<version> (Android)".
  - A newer version: a quiet notification once per version (channel "Updates"), "Kyumus 2.0.1 is available", which opens Settings. At the top of Settings, a card with the notes and Install · 28 MB, then the download's progress.
  - Before installing, the APK must match the SHA-256, be the newer version code, and be signed with the same key as the installed app. Then Android's installer asks. The first time, Android asks to allow installs from Kyumus first, and Play Protect may offer to scan an app it hasn't seen; both are Android's own steps. A download Android interrupted is reused on the next try.
  - After the update, Kyumus deletes the download and the notification.
  - Version names come from the workspace `Cargo.toml`, so the desktop and phone match; 2.0.0 is version code 20000.

### Carrying on where you left off

Kyumus saves the queue, the track and the place in it. When it is opened again, after being closed or the phone restarting, the queue is back, paused at that place. A headset's or car's play button, or Android's media controls, can also wake Kyumus with it, and it plays.

### Tablet, and a phone turned sideways (expanded width)

- A **navigation rail** on the left with the same three destinations, from 600 dp wide. The library chips stay at the top of the content.
- **Two panes** from 840 dp: lists and pages (an artist's albums, a playlist, search results) on the left, and the open album on the right at about 420 dp. Nothing open shows the left pane only, full width.
- **Now playing** opens as a large panel over the right side, taking at least half the screen and the full height (about two thirds from 1100 dp wide). The library stays visible and usable beside it. The panel has the same three views, with the controls below the view.
- **The queue is part of now playing** on a tablet rather than a sheet: beside the view in landscape (a 360 dp column, from 720 dp wide), and under the controls in portrait (from 1000 dp tall). So lyrics and the queue show together. The queue button hides and shows it; the view then takes the room. A phone keeps the queue in a sheet.
- Medium width (600–840 dp, a tablet in portrait or split-screen) uses the rail with one pane; albums open over the grid as on the phone.
- A phone in landscape has little height, so now playing becomes the cover or view on the left with the controls on the right.

The layout follows window size classes, never device models, so split-screen on the Tab S9 works automatically.

### Android Auto

Auto draws its own screens; Kyumus provides the browse tree and art:

- **Top level** (Auto shows these as tabs): Recent · Albums · Playlists · Favourites. "Recent" because Auto cuts "Recently played" short in its tab bar.
- Recent and Albums are grids of covers; Albums go A–Z by title, a page at a time. An album, playlist or Favourites opens as its tracks, and picking a track plays the whole list from there, so the queue in the car is the album.
- Search (the car's keyboard, when parked) uses the same search as the app: albums, artists (opening as their albums) and tracks, with covers.
- Voice ("play Saffron Hours on Kyumus") plays the best-matching album, else the matching tracks, else the artist's albums. "Play music on Kyumus" plays the album played last.
- Covers reach Auto through a read-only content provider over Kyumus's cover cache, since Auto can't open Kyumus's files.

None of this needs design beyond names and order.

## 5. States and ranges

| State | Behaviour |
|---|---|
| First run | The access screen (exists), then the first scan with progress. |
| Empty library | "No music in your Music folder yet". Then one sentence on sending music from Kyumus on the desktop (once sync exists) or copying files into Music. No illustrations. |
| Scanning | Linear progress plus a count; the grid fills in as albums are found. |
| No cover | Accent-colour placeholder with a music icon. |
| Long titles | Grid: two lines, then ellipsis. Album page and now playing: wrap in full. |
| Large libraries | Plan for 5,000 albums and 60,000 tracks: lazy grids and lists, covers loaded at 512 px from the cache. |
| Albums | 1 to 100+ tracks; disc headers; box sets. |
| Classical | Composer and work grouping as on the desktop; the performer shows under the title. |
| No lyrics | As above. |
| Output busy or lost | A snackbar says what happened ("Bluetooth disconnected, paused"). |
| Track missing on disk | The row is dimmed; tapping it explains, in a snackbar, that the file has moved. |

## 6. Motion

- **Grid → album**: a container transform from the cover tile into the album page's cover. The colour scheme cross-fades at the same time. This is the signature moment.
- **Mini player → now playing**: a container transform. Collapsing with predictive Back previews the return.
- **Library chips**: fade-through between sections.
- **Lyrics**: smooth scrolling to the current line.
- With the system's "Remove animations" setting, all of these become instant cuts or cross-fades.

## 7. Accessibility

- Touch targets at least 48 dp.
- Checked at font scale 1.3 and 2.0, and in TalkBack:
  - covers are labelled "Album title, by Artist";
  - the signal path line is read in full.
- Cover-derived schemes are generated with Material's tone contrast, so text always meets the minimum contrast. Covers that are mostly grey or white fall back to a neutral scheme.
- Lyrics stay readable without colour: the current line is bold, the others faded.

## 8. Not doing

- No "For you" shelves or anything resembling a streaming service's home page. The collection is the home.
- No glass panels, neon glows or gradient decoration. The only gradient is the Android 11 backdrop fallback.
- No iOS idioms such as back chevrons that ignore the Back gesture, or Cupertino switches.
- The GNOME layout is not copied: same character, Android's grammar.
- No red or warning styling for resampled audio.
- The library chrome is not coloured from the cover. That was decided: the wallpaper owns it.

## 9. Open decisions

- **Material 3 Expressive.** Its newer components (button groups, wavy progress, the larger play button) fit now playing. Use them if the Compose version in use ships them as stable; otherwise use standard Material 3. Decide at the start of the now-playing work.
- **Scheme generator.** Use Google's material-color-utilities, or the MaterialKolor port, to make the cover scheme. Both are open source; pick whichever is smaller once the dependency is checked for F-Droid.
- **Brand face.** Roboto throughout for now. The desktop uses the system face too (Adwaita Sans), so there is nothing to carry over.
- **"Send to phone" items on the phone.** How synced albums are marked, if at all, waits for the sync design (Phase 13).
