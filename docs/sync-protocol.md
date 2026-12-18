# The sync protocol

How the Kyumus desktop and a phone sync, as built in `crates/kyumus-sync`. The plan this follows is in [v2-plan.md](v2-plan.md#sync-design); the code's module docs give the detail.

Status: the protocol, pairing, manifest, merge rules and the phone's folder are built and tested end to end (`cargo test -p kyumus-sync --features library`, no phone needed). With the `library` feature, both ends run over the Kyumus library: the desktop's sync entries, sync IDs and per-phone playlist base (schema V10), and the phone's outbox of plays and favourites. The desktop's server (feature `server`) and its screens are built: pairing in Preferences → Phones, "Send to <phone>" in album, track and playlist menus, and the Phone page with each phone's copies setting. While files go to a phone, the foot of the desktop's sidebar shows "Sending to <phone>", the count and a progress bar (or "Making smaller copies" with a spinner), with Show for the Phone page; a toast, or a desktop notification when Kyumus isn't in front, says when sending starts and when the phone is up to date. The phone shows the same in a strip above its mini player and in a notification. The phone's side is in `kyumus-ffi` (`PhoneSync`), with Settings → Computer in the app. A phone pairs by scanning the code in Kyumus, or with its camera app, which opens the `kyumus://pair` link in Kyumus (it asks first). While Kyumus is open on Wi-Fi it syncs, then waits on the connection; a play or favourite syncs again half a minute later. With "Sync in the background" on (the default) it does the same while music plays, and otherwise syncs once every 15 minutes or so on Wi-Fi (WorkManager, with the battery not low). Plugged into the computer by USB, the phone syncs by cable instead (accessory mode; see "By cable"). `cargo run -p kyumus-sync --features server --example serve -- DATA_DIR MUSIC` serves a phone without the desktop app, by cable too.

## Who is who

Each device makes a key and a self-signed certificate once and keeps them. Its **ID** is the SHA-256 of its certificate. Pinning an ID pins the certificate.

## Pairing

1. The desktop shows a QR code: `kyumus://pair?v=1&id=<desktop ID>&s=<secret>&n=<name>&a=<host:port,…>`. The secret is 16 random bytes. It works once, for a few minutes.
2. The phone connects to an address from the code, over TLS 1.3. It presents its own certificate and accepts only the desktop's ID from the code.
3. The phone sends `pair` with its name and a proof: HMAC-SHA256, keyed by the secret, of both IDs. The desktop checks it.
4. On success, the desktop answers `paired` and keeps the phone's ID. A wrong proof also uses the code up, so guessing gets nowhere.

From then on, the phone pins the desktop's ID and the desktop accepts only paired IDs. There are no certificate authorities and no passwords.

## Finding each other

- The desktop listens on TCP port 47823, or any free port if that one is taken. It listens only while a phone is paired or a pairing code is on show.
- It announces `_kyumus._tcp` over mDNS, with its ID in the TXT record (`id=…`).
- The pairing code carries the desktop's addresses. The phone tries the addresses that last worked first, then looks for the ID over mDNS: its own lookup in Rust, then Android's (NsdManager). Some phones (the Honor tested) don't pass an app's own multicast replies along, but Android's service always sees them. An address found is tried first from then on.
- On Android 17 and later, reaching the home network needs the "nearby devices" permission (`ACCESS_LOCAL_NETWORK`). Kyumus asks for it when pairing, and Settings → Computer offers it again if it was refused.
- A firewall on the computer must let TCP 47823 and mDNS (UDP 5353) in from the home network.

## The connection

TLS 1.3 over any byte stream: TCP on the home network, or the USB cable (see below). Both sides present certificates.

Frames are a 4-byte big-endian length, a kind byte, then the body:
- kind 0 is a JSON message tagged by `type`;
- kind 1 is a piece of file data, 256 KiB at most.

## By cable

The desktop watches for phones plugged in by USB (once a second, from the device list, without opening anything).

- **Which phones.** Only a paired phone is touched: one whose USB serial number is the one it had when it last synced by cable, or whose USB product name (or maker and product) is its name as paired. Android names a phone after its model unless the user renames it, so the first time usually matches by name. Other devices (drives, DACs, keyboards, other phones) are never opened.
- **Accessory mode.** The desktop sends Android's accessory requests (AOA): manufacturer "Kyumus", model "Kyumus Sync", description "Kyumus on <computer>", URI `https://kyumus.app/`, and as serial number its own device ID. The phone comes back as Google's accessory device (`18d1:2d00`, or `2d01` with USB debugging). Kyumus's accessory filter matches; the phone checks the serial number against its paired computer before using the cable. While in accessory mode the phone isn't a USB drive. A phone switched back by hand (to file transfer, say) is left alone until it has been unplugged for a few seconds.
- **Sessions.** Each sync is a session on the cable, as each is a connection on the network. After a sync the phone waits on the cable for `changed`, and syncs again on the same cable.
- **A clean start.** Unlike a new TCP connection, a cable may still carry bytes of an earlier session (Kyumus on the phone restarted, or an attempt broke off). So each session starts with a hello before TLS: the phone sends `KYUMUS-CABLE-1 <32 hex digits>\n` with a fresh nonce, and skips everything it reads until that same line comes back. The desktop skips everything until a hello line, and sends back the last one it has.
- **Who went away.** Nothing on a cable says the other end has gone. A waiting phone answers each `ping` with `pong`. If the desktop reads anything else (a new hello: Kyumus on the phone started over), the old session ends and the hello starts the next. If the phone hears nothing for 75 seconds (two pings missed: Kyumus on the computer closed or restarted), it starts a new session, which waits until the desktop is back.
- **Speed.** On the Honor's USB 2 port, a 28 MB album went across in 1.7 seconds (about 17 MB/s, with TLS, the phone's hash checks and its storage writes), against about 4 seconds on Wi-Fi.
- **Permissions.** The desktop needs access to the phone's USB device. Most systems give it to the logged-in user through the phone's udev rules; the Flatpak's `--device=all` lets it through. Without access, the Phone page says so.

## A sync

| Step | From | Message | What it carries |
|---|---|---|---|
| 1 | phone | `hello` | protocol version, phone's name |
| 2 | desktop | `welcome`, or `refused` with a reason | not paired, or a version mismatch |
| 3 | phone | `report` | synced files (sync ID, path, size, hash), part-received files, unacknowledged events, playlists of synced tracks, free space, files removed on the phone |
| 4 | desktop | `plan` | deletions, moves, files to send, the playlists as they now are, "events up to *n* are kept", and what is waiting for room |
| 5 | desktop | `file-start`, data, `file-end` | one file, from an offset if part of it arrived before |
| 6 | phone | `file-done` | whether the hash checked out |
| 7 | desktop | `finished` | |

Steps 5 and 6 repeat for each file.

After `finished`, the phone may send `wait` to stay connected. The desktop then sends `ping` every 30 seconds, which the phone answers with `pong`, and `changed` when something is sent to that phone or taken off it. Anything but a `pong` ends the wait: over a cable, that is how the desktop learns that Kyumus on the phone started over. The phone then syncs again on a new connection. On a network the phone breaks off a wait itself when it has plays or favourites to send (half a minute after the first, so a few go together). A cable wait can't be broken off from the phone, so instead it doesn't answer the next `ping` and starts a new session, whose hello the desktop reads in place of the `pong`. A connection silent for two minutes is closed.

A phone syncs once at a time: a second connection from it while it syncs is refused.

The phone carries out the plan in order:
1. Deletions.
2. Moves, done in two steps so places can swap.
3. Forgetting the acknowledged events.
4. The files.
5. The playlists, last.

If the connection breaks anywhere, the next sync carries on:
- Events stay until acknowledged, and are kept once even if sent twice.
- A part-received file resumes from where it stopped, when it is still the same contents (the same hash).
- The plan is made afresh.

## The rules

**Files** are known by sync ID, which the desktop keeps across renames. Their contents are known by hash.
- A file no longer wanted is deleted.
- A file in the wrong place is moved, not sent again.
- A file whose contents changed is sent again.
- A missing file is sent.
- A file that changed after it was listed fails its hash check on arrival and is sent next time.

**Covers and lyrics** go with the music. Each has a sync ID of its own, so they follow the same rules as the music.
- An album folder's image (`cover.*`, `folder.*`, `front.*`…) goes as `cover.<ext>` in the album's folder on the phone. The phone's library finds it as it would on the desktop.
- A track's `.lrc` file goes beside it, named after the phone's copy of the track (so `01.lrc` stays beside `01.opus`).
- Lyrics found on LRCLIB are not sent: the phone looks them up itself.

**Removing on the phone.** An album that came from the computer has Remove from Phone in its menu on the phone. Its files go at once, with the cover and lyrics in its folder, so the space is free even with the computer off. The phone lists their sync IDs in its next `report` (until a `plan` comes back, which shows the desktop took the report). The desktop then stops sending what brought them: the album, or the track sent on its own. A track that is also in a playlist sent to the phone comes back with the playlist; the phone says so before removing. On the desktop, the Phone page's remove button, or unticking "Send to <phone>", does the same from the other side. (`removed` in the report and `waiting` in the plan came after protocol 1's first release. Both default to empty, so an older app on either side ignores them.)

**Room on the phone.** The phone's report says how much space is free. The desktop sends only what fits in that space plus what the plan's deletions free, keeping 256 MB spare. It goes a whole album folder at a time and in order, so a smaller album may still go after one that didn't fit. The rest waits, and the `plan` says how much (albums, files, bytes). Playlists sent to the phone leave out tracks that are waiting, until they arrive. Both apps show the free space and anything waiting: the desktop on the Phone page (and in its notice when that changes), the phone in Settings → Computer.

**Smaller copies** follow a setting per phone, which an album, track or playlist sent can override:
- *As they are*: every file is sent unchanged.
- *CD quality*: hi-res lossless files go as 16-bit FLAC (dithered), at 44.1 kHz for rates of that family and 48 kHz otherwise. CD-quality and lossy files go as they are.
- *Smaller*: lossless files go as Opus at 160 kbit/s. Lossy files go as they are.

The desktop makes the copies with GStreamer in the background, up to four at once. Each copy carries the original's tags and pictures. Copies are cached in Kyumus's cache folder, by the original's size and time, and the cache keeps only copies some phone still needs. A copy has the same sync ID as its original, but a different hash and file extension, so a changed setting replaces the file on the phone. While a copy is being made, the phone keeps whatever it already has of that file. Once the queue is done (or every minute on a long one), waiting phones are told to sync again. A file that can't be converted is sent as it is.

**The phone's folder** is `Music/Kyumus`.
- Files arrive in `.kyumus-partial/`, with a `.nomedia` so Android's media scanner skips it, and are moved into place once their hash checks out.
- `.kyumus-sync.json` lists what the desktop sent.
- Only those files are ever moved or deleted. Anything else in the folder is left alone.
- Paths are `<album artist>/<album>/<file>`, made safe for FAT and exFAT. The phone refuses any path the desktop couldn't have made: absolute paths, `..`, hidden names, unsafe characters.

**Plays and favourites** are events (sync ID, kind, time, and the phone's own sequence number). The desktop keeps each one once and acknowledges up to a sequence number.
- Plays add to the desktop's counts.
- For favourites, the latest by time wins, not the latest to arrive, so a late-arriving old event can't undo a newer change.

**Playlists** are merged per phone from three versions:
- the base, as last agreed;
- the desktop's version now;
- the phone's version now.

The merge rules:
- Additions on either side are kept. One added on the phone goes in after the track it follows there.
- A removal on either side wins.
- The order is otherwise the desktop's.
- A rename on the phone is taken unless the desktop renamed the playlist too.
- A playlist made on the phone comes to the desktop as a new playlist.
- One deleted on the phone stops syncing. The desktop keeps its copy.
- One the desktop stops sending goes from the phone.
- Only tracks the desktop sent appear in synced playlists.
