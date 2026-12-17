# The sync protocol

How the Kyumus desktop and a phone sync, as built in `crates/kyumus-sync`. The plan this follows is in [v2-plan.md](v2-plan.md#sync-design); the code's module docs give the detail.

Status: the protocol, pairing, manifest, merge rules and the phone's folder are built and tested end to end (`cargo test -p kyumus-sync --features library`, no phone needed). With the `library` feature, both ends run over the Kyumus library: the desktop's sync entries, sync IDs and per-phone playlist base (schema V10), and the phone's outbox of plays and favourites. The desktop's server (feature `server`) and its screens are built: pairing in Preferences → Phones, "Keep on <phone>" in album, track and playlist menus, and the Phone page with each phone's copies setting. The phone's side is in `kyumus-ffi` (`PhoneSync`), with Settings → Computer in the app. A phone pairs by scanning the code in Kyumus, or with its camera app, which opens the `kyumus://pair` link in Kyumus (it asks first). While Kyumus is open on Wi-Fi it syncs, then waits on the connection; a play or favourite syncs again half a minute later. With "Sync in the background" on (the default) it does the same while music plays, and otherwise syncs once every 15 minutes or so on Wi-Fi (WorkManager, with the battery not low). `cargo run -p kyumus-sync --features server --example serve -- DATA_DIR MUSIC` serves a phone without the desktop app.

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

TLS 1.3 over any byte stream: TCP on the home network, or the USB accessory link later. Both sides present certificates.

Frames are a 4-byte big-endian length, a kind byte, then the body:
- kind 0 is a JSON message tagged by `type`;
- kind 1 is a piece of file data, 256 KiB at most.

## A sync

| Step | From | Message | What it carries |
|---|---|---|---|
| 1 | phone | `hello` | protocol version, phone's name |
| 2 | desktop | `welcome`, or `refused` with a reason | not paired, or a version mismatch |
| 3 | phone | `report` | synced files (sync ID, path, size, hash), part-received files, unacknowledged events, playlists of synced tracks, free space |
| 4 | desktop | `plan` | deletions, moves, files to send, the playlists as they now are, and "events up to *n* are kept" |
| 5 | desktop | `file-start`, data, `file-end` | one file, from an offset if part of it arrived before |
| 6 | phone | `file-done` | whether the hash checked out |
| 7 | desktop | `finished` | |

Steps 5 and 6 repeat for each file.

After `finished`, the phone may send `wait` to stay connected. The desktop then sends `ping` every 30 seconds, and `changed` when something is sent to that phone or taken off it. The phone then syncs again on a new connection. A connection silent for two minutes is closed.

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
