//! What sync needs from the library, on either end.
//!
//! On the desktop:
//! - Paired phones, and what is sent to each ([`SyncItem`]s): an album
//!   (which follows its best copy, so a better copy added later replaces
//!   the old on the phone), a track, or a playlist.
//! - Each sent file's stable sync ID, kept across Kyumus's own moves (see
//!   [`Library::relink`]), and its hash, cached by size and time.
//! - Each playlist's sync ID, and each phone's playlists as last agreed.
//! - The phone's plays and favourites, kept once each.
//!
//! On the phone: the outbox of its own plays and favourites, filled once
//! [`Library::enable_sync_outbox`] is called, until acknowledged.
//!
//! The protocol itself is `kyumus-sync`; this only keeps the records.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use crate::playlists::now;
use crate::{Library, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncPhone {
    pub id: String,
    pub name: String,
    pub paired_at: i64,
    pub last_sync_at: Option<i64>,
    /// How its copies are made, unless an entry says otherwise.
    pub copies: Copies,
    /// Its USB serial number, once it has synced by cable.
    pub usb_serial: Option<String>,
    /// Free space where its music goes, after its last sync.
    pub free_bytes: Option<u64>,
    /// Albums sent to it but held back at its last sync: no room for them.
    pub waiting_albums: u32,
    pub waiting_bytes: u64,
}

/// How the files sent to a phone are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Copies {
    /// The files as they are.
    #[default]
    Original,
    /// Hi-res made CD quality: 16-bit FLAC at 44.1 or 48 kHz.
    CdQuality,
    /// Lossless made Opus; lossy files as they are.
    Smaller,
}

impl Copies {
    pub const ALL: [Copies; 3] = [Copies::Original, Copies::CdQuality, Copies::Smaller];

    pub fn as_str(self) -> &'static str {
        match self {
            Copies::Original => "original",
            Copies::CdQuality => "cd",
            Copies::Smaller => "small",
        }
    }

    /// Unknown values read as [`Copies::Original`].
    pub fn parse(s: &str) -> Copies {
        match s {
            "cd" => Copies::CdQuality,
            "small" => Copies::Smaller,
            _ => Copies::Original,
        }
    }
}

/// Something sent to a phone.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SyncItem {
    /// By album ID; kept by the album's key, so it survives rescans.
    Album(i64),
    Track(PathBuf),
    Playlist(i64),
}

/// A sync entry, as listed for a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncEntry {
    pub item: SyncItem,
    pub title: String,
    pub added_at: i64,
    /// Its own copies setting; `None` follows the phone's.
    pub copies: Option<Copies>,
}

/// A file a phone should have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncFile {
    pub sync_id: String,
    pub source: PathBuf,
    /// Its album's artist and title, and its file name: where it goes.
    pub album_artist: String,
    pub album: String,
    pub file_name: String,
    pub size: u64,
    pub mtime: i64,
    /// Cached, when the file is as it was when hashed.
    pub hash: Option<String>,
    pub codec: String,
    pub lossless: bool,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    /// How it is to be sent: its entry's setting, or the phone's.
    pub copies: Copies,
}

/// A file sent with the music: an album's cover or a track's lyrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncExtra {
    pub sync_id: String,
    pub source: PathBuf,
    pub size: u64,
    pub mtime: i64,
    /// Cached, when the file is as it was when hashed.
    pub hash: Option<String>,
}

/// What goes with a sent track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncExtras {
    /// Its folder's image (`cover.jpg`, `folder.png`…), if it has one.
    pub cover: Option<SyncExtra>,
    /// The `.lrc` file beside it.
    pub lyrics: Option<SyncExtra>,
}

/// A copy made for sending, as cached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncCopy {
    pub size: u64,
    pub hash: String,
}

/// A playlist as sync sees it: entries are file sync IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncPlaylist {
    pub sync_id: String,
    pub name: String,
    pub entries: Vec<String>,
}

/// One of the phone's own plays or favourites, waiting to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxEvent {
    pub seq: u64,
    pub path: PathBuf,
    pub at: i64,
    /// "played", "favourite" or "not-favourite".
    pub kind: String,
}

/// A file's size and modification time (seconds), if it can be read.
fn file_stamp(path: &Path) -> Option<(u64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    Some((meta.len(), mtime))
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Library {
    // ------------------------------------------------------------ phones

    pub fn add_phone(&self, id: &str, name: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_phones (id, name, paired_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            params![id, name, now()],
        )?;
        Ok(())
    }

    pub fn phones(&self) -> Result<Vec<SyncPhone>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, paired_at, last_sync_at, copies, usb_serial,
                    free_bytes, waiting_albums, waiting_bytes
             FROM sync_phones ORDER BY paired_at",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SyncPhone {
                id: r.get(0)?,
                name: r.get(1)?,
                paired_at: r.get(2)?,
                last_sync_at: r.get(3)?,
                copies: Copies::parse(&r.get::<_, String>(4)?),
                usb_serial: r.get(5)?,
                free_bytes: r.get::<_, Option<i64>>(6)?.map(|b| b.max(0) as u64),
                waiting_albums: r.get(7)?,
                waiting_bytes: r.get::<_, i64>(8)?.max(0) as u64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn is_paired(&self, phone: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM sync_phones WHERE id = ?1", [phone], |_| {
                Ok(())
            })
            .optional()?
            .is_some())
    }

    /// Forgets a phone, and what was sent to it. The files stay on it.
    pub fn remove_phone(&self, phone: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM sync_phones WHERE id = ?1", [phone])?;
        Ok(())
    }

    /// How `phone`'s copies are made, for entries without their own.
    pub fn set_phone_copies(&self, phone: &str, copies: Copies) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_phones SET copies = ?2 WHERE id = ?1",
            params![phone, copies.as_str()],
        )?;
        Ok(())
    }

    fn phone_copies(&self, phone: &str) -> Result<Copies> {
        Ok(self
            .conn
            .query_row(
                "SELECT copies FROM sync_phones WHERE id = ?1",
                [phone],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|c| Copies::parse(&c))
            .unwrap_or_default())
    }

    /// Remembers that `phone` synced by cable with this USB serial number
    /// (and no other phone has it).
    pub fn set_phone_usb_serial(&self, phone: &str, serial: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_phones SET usb_serial = NULL WHERE usb_serial = ?2 AND id != ?1",
            params![phone, serial],
        )?;
        self.conn.execute(
            "UPDATE sync_phones SET usb_serial = ?2 WHERE id = ?1",
            params![phone, serial],
        )?;
        Ok(())
    }

    pub fn mark_synced(&self, phone: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_phones SET last_sync_at = ?2 WHERE id = ?1",
            params![phone, now()],
        )?;
        Ok(())
    }

    /// Notes the space on `phone` after a sync: free (if it said), and what
    /// is waiting for room.
    pub fn set_phone_space(
        &self,
        phone: &str,
        free_bytes: Option<u64>,
        waiting_albums: u32,
        waiting_bytes: u64,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_phones SET free_bytes = ?2, waiting_albums = ?3, waiting_bytes = ?4
              WHERE id = ?1",
            params![
                phone,
                free_bytes.map(|b| b.min(i64::MAX as u64) as i64),
                waiting_albums,
                waiting_bytes.min(i64::MAX as u64) as i64
            ],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------ entries

    fn entry_key(&self, item: &SyncItem) -> Result<Option<(&'static str, String)>> {
        Ok(match item {
            SyncItem::Album(id) => self
                .conn
                .query_row("SELECT key FROM albums WHERE id = ?1", [id], |r| r.get(0))
                .optional()?
                .map(|k| ("album", k)),
            SyncItem::Track(p) => Some(("track", text(p))),
            SyncItem::Playlist(id) => self.playlist_sync_id(*id)?.map(|s| ("playlist", s)),
        })
    }

    /// Sends `item` to `phone`, from its next sync on.
    pub fn send_to_phone(&self, phone: &str, item: &SyncItem) -> Result<()> {
        if let Some((kind, r)) = self.entry_key(item)? {
            self.conn.execute(
                "INSERT OR IGNORE INTO sync_entries (phone_id, kind, ref, added_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![phone, kind, r, now()],
            )?;
        }
        Ok(())
    }

    /// Stops sending `item`: it goes from the phone at its next sync.
    pub fn unsend(&self, phone: &str, item: &SyncItem) -> Result<()> {
        if let Some((kind, r)) = self.entry_key(item)? {
            self.conn.execute(
                "DELETE FROM sync_entries WHERE phone_id = ?1 AND kind = ?2 AND ref = ?3",
                params![phone, kind, r],
            )?;
        }
        Ok(())
    }

    /// Tracks removed on `phone` itself (by Kyumus there, to make room): it
    /// no longer gets them as single tracks, nor the albums they are on.
    /// Playlists stay. Returns how many entries went.
    pub fn removed_on_phone(&self, phone: &str, tracks: &[PathBuf]) -> Result<usize> {
        let mut gone = 0;
        for t in tracks {
            gone += self.conn.execute(
                "DELETE FROM sync_entries WHERE phone_id = ?1 AND kind = 'track' AND ref = ?2",
                params![phone, text(t)],
            )?;
            gone += self.conn.execute(
                "DELETE FROM sync_entries WHERE phone_id = ?1 AND kind = 'album' AND ref IN
                   (SELECT a.key FROM tracks t JOIN variants v ON v.id = t.variant_id
                      JOIN albums a ON a.id = v.album_id WHERE t.path = ?2)",
                params![phone, text(t)],
            )?;
        }
        Ok(gone)
    }

    /// Gives an entry its own copies setting, or (`None`) the phone's.
    pub fn set_entry_copies(
        &self,
        phone: &str,
        item: &SyncItem,
        copies: Option<Copies>,
    ) -> Result<()> {
        if let Some((kind, r)) = self.entry_key(item)? {
            self.conn.execute(
                "UPDATE sync_entries SET copies = ?4 WHERE phone_id = ?1 AND kind = ?2 AND ref = ?3",
                params![phone, kind, r, copies.map(Copies::as_str)],
            )?;
        }
        Ok(())
    }

    pub fn is_sent(&self, phone: &str, item: &SyncItem) -> Result<bool> {
        let Some((kind, r)) = self.entry_key(item)? else {
            return Ok(false);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM sync_entries WHERE phone_id = ?1 AND kind = ?2 AND ref = ?3",
                params![phone, kind, r],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// What is sent to `phone`, newest first. Entries whose album, track or
    /// playlist is gone from the library are left out (and kept, in case
    /// it comes back).
    pub fn sync_entries(&self, phone: &str) -> Result<Vec<SyncEntry>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.kind, e.added_at,
                    a.id, a.title || ' · ' || a.artist_display,
                    t.path, t.title,
                    p.id, p.name, e.copies
               FROM sync_entries e
               LEFT JOIN albums a ON e.kind = 'album' AND a.key = e.ref
               LEFT JOIN tracks t ON e.kind = 'track' AND t.path = e.ref
               LEFT JOIN playlists p ON e.kind = 'playlist' AND p.sync_id = e.ref
              WHERE e.phone_id = ?1
              ORDER BY e.added_at DESC, e.id DESC",
        )?;
        let rows = stmt.query_map([phone], |r| {
            let kind: String = r.get(0)?;
            let added_at = r.get(1)?;
            let entry = match kind.as_str() {
                "album" => r
                    .get::<_, Option<i64>>(2)?
                    .map(|id| (SyncItem::Album(id), r.get(3))),
                "track" => r
                    .get::<_, Option<String>>(4)?
                    .map(|p| (SyncItem::Track(p.into()), r.get(5))),
                _ => r
                    .get::<_, Option<i64>>(6)?
                    .map(|id| (SyncItem::Playlist(id), r.get(7))),
            };
            let copies: Option<String> = r.get(8)?;
            Ok(match entry {
                Some((item, title)) => Some(SyncEntry {
                    item,
                    title: title?,
                    added_at,
                    copies: copies.as_deref().map(Copies::parse),
                }),
                None => None,
            })
        })?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    // ------------------------------------------------------------ files

    /// A file's sync ID, made the first time it is asked for.
    pub fn sync_id_for(&self, path: &Path) -> Result<String> {
        self.conn.execute(
            "INSERT OR IGNORE INTO sync_files (sync_id, path) VALUES (lower(hex(randomblob(16))), ?1)",
            [text(path)],
        )?;
        Ok(self.conn.query_row(
            "SELECT sync_id FROM sync_files WHERE path = ?1",
            [text(path)],
            |r| r.get(0),
        )?)
    }

    /// The file with `sync_id`, if it's still in the library.
    pub fn path_for_sync_id(&self, sync_id: &str) -> Result<Option<PathBuf>> {
        Ok(self
            .conn
            .query_row(
                "SELECT f.path FROM sync_files f JOIN tracks t ON t.path = f.path
                  WHERE f.sync_id = ?1",
                [sync_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(PathBuf::from))
    }

    /// Track IDs of what a playlist sends: its playable entries, or for a
    /// smart one what its rule matches now.
    fn playlist_track_ids(&self, playlist: i64) -> Result<Vec<i64>> {
        Ok(self
            .playlist(playlist)?
            .map(|d| d.track_ids())
            .unwrap_or_default())
    }

    /// The files `phone` should have, each once, in a steady order.
    pub fn sync_files(&self, phone: &str) -> Result<Vec<SyncFile>> {
        let default = self.phone_copies(phone)?;
        // Each with its entry's setting; a file in two takes the newer's.
        let mut ids: Vec<(i64, Copies)> = Vec::new();
        for e in self.sync_entries(phone)? {
            let copies = e.copies.unwrap_or(default);
            match e.item {
                SyncItem::Album(id) => {
                    let mut stmt = self.conn.prepare_cached(
                        "SELECT t.id FROM tracks t JOIN albums a ON a.best_variant_id = t.variant_id
                          WHERE a.id = ?1 ORDER BY t.disc, t.track, t.path",
                    )?;
                    let v = stmt
                        .query_map([id], |r| r.get(0))?
                        .collect::<rusqlite::Result<Vec<i64>>>()?;
                    ids.extend(v.into_iter().map(|id| (id, copies)));
                }
                SyncItem::Track(p) => {
                    if let Some(Some(id)) = self.track_ids_for_paths(&[p])?.first() {
                        ids.push((*id, copies));
                    }
                }
                SyncItem::Playlist(id) => ids.extend(
                    self.playlist_track_ids(id)?
                        .into_iter()
                        .map(|id| (id, copies)),
                ),
            }
        }
        let mut seen = HashSet::new();
        ids.retain(|(id, _)| seen.insert(*id));
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.path, t.size, t.mtime, a.artist_display, a.title,
                    t.codec, t.lossless, t.sample_rate, t.bit_depth
               FROM tracks t JOIN variants v ON v.id = t.variant_id
               JOIN albums a ON a.id = v.album_id
              WHERE t.id = ?1",
        )?;
        let mut out = Vec::with_capacity(ids.len());
        for (id, copies) in ids {
            let row = stmt.query_row([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, bool>(6)?,
                    r.get::<_, Option<u32>>(7)?,
                    r.get::<_, Option<u32>>(8)?,
                ))
            })?;
            let (path, _, _, album_artist, album, codec, lossless, sample_rate, bit_depth) = row;
            let source = PathBuf::from(&path);
            // As the file is now, not as last scanned: what is sent must
            // be what is listed. One that can't be read is left out.
            let Some((size, mtime)) = file_stamp(&source) else {
                continue;
            };
            let size = size as i64;
            let sync_id = self.sync_id_for(&source)?;
            let hash: Option<String> = self
                .conn
                .query_row(
                    "SELECT hash FROM sync_files WHERE sync_id = ?1 AND size = ?2 AND mtime = ?3",
                    params![sync_id, size, mtime],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            out.push(SyncFile {
                file_name: source
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                sync_id,
                source,
                album_artist,
                album,
                size: size as u64,
                mtime,
                hash,
                codec,
                lossless,
                sample_rate,
                bit_depth,
                copies,
            });
        }
        Ok(out)
    }

    /// A copy of `sync_id` made as `kind`, if one was made from the file
    /// as it is now (its size and time).
    pub fn sync_copy(
        &self,
        sync_id: &str,
        kind: &str,
        src_size: u64,
        src_mtime: i64,
    ) -> Result<Option<SyncCopy>> {
        Ok(self
            .conn
            .query_row(
                "SELECT size, hash FROM sync_copies
                  WHERE sync_id = ?1 AND kind = ?2 AND src_size = ?3 AND src_mtime = ?4",
                params![sync_id, kind, src_size as i64, src_mtime],
                |r| {
                    Ok(SyncCopy {
                        size: r.get::<_, i64>(0)? as u64,
                        hash: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Records a copy made of `sync_id` as `kind`, from the file at that
    /// size and time.
    pub fn set_sync_copy(
        &self,
        sync_id: &str,
        kind: &str,
        src_size: u64,
        src_mtime: i64,
        copy: &SyncCopy,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO sync_copies (sync_id, kind, src_size, src_mtime, size, hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                sync_id,
                kind,
                src_size as i64,
                src_mtime,
                copy.size as i64,
                copy.hash
            ],
        )?;
        Ok(())
    }

    /// Forgets a copy, as one whose file is gone.
    pub fn remove_sync_copy(&self, sync_id: &str, kind: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM sync_copies WHERE sync_id = ?1 AND kind = ?2",
            params![sync_id, kind],
        )?;
        Ok(())
    }

    /// The cover and lyrics files that go with `file`, each with a sync
    /// ID of its own.
    pub fn sync_extras(&self, file: &SyncFile) -> Result<SyncExtras> {
        let cover = file
            .source
            .parent()
            .and_then(kyumus_art::folder_image)
            .map(|p| self.sync_extra(p))
            .transpose()?
            .flatten();
        let lyrics = crate::lyrics::sidecar(&file.source)
            .map(|p| self.sync_extra(p))
            .transpose()?
            .flatten();
        Ok(SyncExtras { cover, lyrics })
    }

    fn sync_extra(&self, path: PathBuf) -> Result<Option<SyncExtra>> {
        let Some((size, mtime)) = file_stamp(&path) else {
            return Ok(None);
        };
        let sync_id = self.sync_id_for(&path)?;
        let hash: Option<String> = self
            .conn
            .query_row(
                "SELECT hash FROM sync_files WHERE sync_id = ?1 AND size = ?2 AND mtime = ?3",
                params![sync_id, size as i64, mtime],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(Some(SyncExtra {
            sync_id,
            source: path,
            size,
            mtime,
            hash,
        }))
    }

    /// Caches a file's hash, for its size and time.
    pub fn set_sync_hash(&self, sync_id: &str, size: u64, mtime: i64, hash: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_files SET size = ?2, mtime = ?3, hash = ?4 WHERE sync_id = ?1",
            params![sync_id, size as i64, mtime, hash],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------ events

    /// Keeps a phone's events with `seq` past those kept before: plays and
    /// favourites, each with the time the phone gave it. `events` are
    /// (seq, at, path, kind as in [`OutboxEvent`]).
    pub fn record_phone_events(
        &mut self,
        phone: &str,
        events: &[(u64, i64, PathBuf, String)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let kept: i64 = tx.query_row(
            "SELECT events_seq FROM sync_phones WHERE id = ?1",
            [phone],
            |r| r.get(0),
        )?;
        let mut last = kept;
        for (seq, at, path, kind) in events {
            let seq = *seq as i64;
            if seq <= kept {
                continue;
            }
            let p = text(path);
            match kind.as_str() {
                "played" => {
                    tx.execute(
                        "INSERT OR IGNORE INTO play_events (path, at, device) VALUES (?1, ?2, ?3)",
                        params![p, at, phone],
                    )?;
                }
                "favourite" | "not-favourite" => {
                    tx.execute(
                        "INSERT INTO favourite_events (path, favourite, at) VALUES (?1, ?2, ?3)",
                        params![p, kind == "favourite", at],
                    )?;
                }
                _ => {}
            }
            last = last.max(seq);
        }
        tx.execute(
            "UPDATE sync_phones SET events_seq = ?2 WHERE id = ?1",
            params![phone, last],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------ playlists

    /// A playlist's sync ID, made the first time it is asked for.
    pub fn playlist_sync_id(&self, playlist: i64) -> Result<Option<String>> {
        self.conn.execute(
            "UPDATE playlists SET sync_id = lower(hex(randomblob(16)))
              WHERE id = ?1 AND sync_id IS NULL",
            [playlist],
        )?;
        Ok(self
            .conn
            .query_row(
                "SELECT sync_id FROM playlists WHERE id = ?1",
                [playlist],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn playlist_by_sync_id(&self, sync_id: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM playlists WHERE sync_id = ?1",
                [sync_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The playlists sent to `phone`, as the desktop has them now, and as
    /// last agreed (the base).
    pub fn sync_playlists(&self, phone: &str) -> Result<(Vec<SyncPlaylist>, Vec<SyncPlaylist>)> {
        let mut now_lists = Vec::new();
        for e in self.sync_entries(phone)? {
            let SyncItem::Playlist(id) = e.item else {
                continue;
            };
            let Some(sync_id) = self.playlist_sync_id(id)? else {
                continue;
            };
            let mut entries = Vec::new();
            for t in self.queue_tracks(&self.playlist_track_ids(id)?)? {
                entries.push(self.sync_id_for(&t.path)?);
            }
            now_lists.push(SyncPlaylist {
                sync_id,
                name: e.title,
                entries,
            });
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT sync_id, name, entries FROM sync_playlist_base WHERE phone_id = ?1 ORDER BY rowid",
        )?;
        let base = stmt
            .query_map([phone], |r| {
                let entries: String = r.get(2)?;
                Ok(SyncPlaylist {
                    sync_id: r.get(0)?,
                    name: r.get(1)?,
                    entries: serde_json::from_str(&entries).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok((base, now_lists))
    }

    /// Takes a playlist merge: `changed` playlists (made new if their sync
    /// ID is unknown, and then sent to the phone too), `unsync` stops
    /// sending, and `agreed` is the new base. Smart playlists keep their
    /// rule: changes to them from the phone are not taken.
    pub fn store_sync_playlists(
        &mut self,
        phone: &str,
        changed: &[SyncPlaylist],
        unsync: &[String],
        agreed: &[SyncPlaylist],
    ) -> Result<()> {
        for p in changed {
            let paths: Vec<PathBuf> = p
                .entries
                .iter()
                .filter_map(|s| self.path_for_sync_id(s).transpose())
                .collect::<Result<_>>()?;
            match self.playlist_by_sync_id(&p.sync_id)? {
                Some(id) => {
                    let smart: Option<String> = self.conn.query_row(
                        "SELECT smart FROM playlists WHERE id = ?1",
                        [id],
                        |r| r.get(0),
                    )?;
                    if smart.is_some() {
                        continue;
                    }
                    self.rename_playlist(id, &p.name)?;
                    self.set_playlist_paths(id, &paths)?;
                }
                None => {
                    let id = self.create_playlist(&p.name, None)?;
                    self.conn.execute(
                        "UPDATE playlists SET sync_id = ?2 WHERE id = ?1",
                        params![id, p.sync_id],
                    )?;
                    self.set_playlist_paths(id, &paths)?;
                    self.send_to_phone(phone, &SyncItem::Playlist(id))?;
                }
            }
        }
        for s in unsync {
            self.conn.execute(
                "DELETE FROM sync_entries WHERE phone_id = ?1 AND kind = 'playlist' AND ref = ?2",
                params![phone, s],
            )?;
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM sync_playlist_base WHERE phone_id = ?1",
            [phone],
        )?;
        for p in agreed {
            tx.execute(
                "INSERT INTO sync_playlist_base (phone_id, sync_id, name, entries) VALUES (?1, ?2, ?3, ?4)",
                params![
                    phone,
                    p.sync_id,
                    p.name,
                    serde_json::to_string(&p.entries).unwrap_or_else(|_| "[]".into())
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------ the phone's side

    /// On the phone: keep its plays and favourites from now on, to send.
    pub fn enable_sync_outbox(&self) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES ('sync_outbox', '1')
             ON CONFLICT (key) DO UPDATE SET value = '1'",
            [],
        )?;
        Ok(())
    }

    pub fn outbox(&self) -> Result<Vec<OutboxEvent>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT seq, path, at, kind FROM sync_outbox ORDER BY seq")?;
        let rows = stmt.query_map([], |r| {
            Ok(OutboxEvent {
                seq: r.get::<_, i64>(0)? as u64,
                path: PathBuf::from(r.get::<_, String>(1)?),
                at: r.get(2)?,
                kind: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The desktop kept events up to and including `seq`.
    pub fn ack_outbox(&self, seq: u64) -> Result<()> {
        self.conn
            .execute("DELETE FROM sync_outbox WHERE seq <= ?1", [seq as i64])?;
        Ok(())
    }

    /// Sets a synced playlist on the phone (made if new): `entries` are
    /// paths of synced files; the playlist's other entries (the phone's own
    /// music) are kept, after them.
    pub fn set_synced_playlist(
        &mut self,
        sync_id: &str,
        name: &str,
        entries: &[PathBuf],
        synced_root: &Path,
    ) -> Result<i64> {
        let id = match self.playlist_by_sync_id(sync_id)? {
            Some(id) => {
                self.rename_playlist(id, name)?;
                id
            }
            None => {
                let id = self.create_playlist(name, None)?;
                self.conn.execute(
                    "UPDATE playlists SET sync_id = ?2 WHERE id = ?1",
                    params![id, sync_id],
                )?;
                id
            }
        };
        let own: Vec<PathBuf> = self
            .playlist_paths(id)?
            .into_iter()
            .filter(|p| !p.starts_with(synced_root))
            .collect();
        let all: Vec<PathBuf> = entries.iter().cloned().chain(own).collect();
        self.set_playlist_paths(id, &all)?;
        Ok(id)
    }

    /// On the phone: playlists with sync IDs, made from the desktop's or
    /// sent to it, as (playlist ID, sync ID).
    pub fn synced_playlists(&self) -> Result<Vec<(i64, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, sync_id FROM playlists WHERE sync_id IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
