//! Playlists: ordered lists of files, and smart playlists defined by a rule.
//!
//! Entries are stored by path, not track ID, so they survive rescans and
//! keep their place while a file is missing (a disconnected drive, say).
//! When Kyumus moves files itself it calls [`Library::relink`].

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::browse::QueueTrack;
use crate::{Library, Result};

/// What a smart playlist matches. Every set condition must hold.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartRule {
    pub format: SmartFormat,
    /// Albums first seen within this many days.
    pub added_within_days: Option<u32>,
    /// Text found in the genre, artist or composer (case-insensitive).
    pub genre: Option<String>,
    pub artist: Option<String>,
    pub composer: Option<String>,
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    /// Only favourite tracks.
    pub favourites: bool,
    /// Tracks played at least this often.
    pub min_plays: Option<u32>,
    pub sort: SmartSort,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmartFormat {
    #[default]
    Any,
    /// Lossless above 16-bit or above 48 kHz.
    HiRes,
    /// Lossless at 16-bit, 48 kHz or below.
    Cd,
    Lossless,
    Lossy,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmartSort {
    #[default]
    RecentlyAdded,
    Album,
    Title,
    Random,
    MostPlayed,
    RecentlyPlayed,
}

#[derive(Debug, Clone)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub smart: bool,
    /// Entries (for a smart playlist, matching tracks).
    pub count: u32,
    pub updated_at: i64,
}

/// One place in a playlist: the file, and its track if it's in the index.
#[derive(Debug, Clone)]
pub struct PlaylistItem {
    pub path: PathBuf,
    pub track: Option<QueueTrack>,
}

#[derive(Debug, Clone)]
pub struct PlaylistDetail {
    pub id: i64,
    pub name: String,
    pub rule: Option<SmartRule>,
    pub items: Vec<PlaylistItem>,
}

impl PlaylistDetail {
    /// IDs of the entries that are playable, in order.
    pub fn track_ids(&self) -> Vec<i64> {
        self.items
            .iter()
            .filter_map(|i| i.track.as_ref().map(|t| t.id))
            .collect()
    }
}

/// The ID [`Library::playlist`] answers with the favourite tracks, most
/// recently marked first. No stored playlist has it.
pub const FAVOURITES: i64 = -1;

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Library {
    pub fn playlists(&self) -> Result<Vec<PlaylistSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.name, p.smart, p.updated_at,
                    (SELECT COUNT(*) FROM playlist_entries e WHERE e.playlist_id = p.id)
               FROM playlists p ORDER BY p.name COLLATE NOCASE, p.id",
        )?;
        let rows: Vec<(i64, String, Option<String>, i64, u32)> = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (id, name, smart, updated_at, n) in rows {
            let rule = smart.and_then(|s| serde_json::from_str::<SmartRule>(&s).ok());
            let count = match &rule {
                Some(r) => self.smart_track_ids(r)?.len() as u32,
                None => n,
            };
            out.push(PlaylistSummary {
                id,
                name,
                smart: rule.is_some(),
                count,
                updated_at,
            });
        }
        Ok(out)
    }

    pub fn create_playlist(&self, name: &str, rule: Option<&SmartRule>) -> Result<i64> {
        let smart = rule.map(|r| serde_json::to_string(r).expect("rules serialise"));
        let t = now();
        self.conn.execute(
            "INSERT INTO playlists (name, smart, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![name, smart, t],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE playlists SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, name, now()],
        )?;
        Ok(())
    }

    pub fn set_playlist_rule(&self, id: i64, rule: &SmartRule) -> Result<()> {
        self.conn.execute(
            "UPDATE playlists SET smart = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                id,
                serde_json::to_string(rule).expect("rules serialise"),
                now()
            ],
        )?;
        Ok(())
    }

    pub fn delete_playlist(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM playlists WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The paths in a playlist, in order (empty for a smart one).
    pub fn playlist_paths(&self, id: i64) -> Result<Vec<PathBuf>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT path FROM playlist_entries WHERE playlist_id = ?1 ORDER BY position",
        )?;
        let v = stmt
            .query_map([id], |r| r.get::<_, String>(0))?
            .map(|r| r.map(PathBuf::from))
            .collect::<std::result::Result<_, _>>()?;
        Ok(v)
    }

    /// Replace a playlist's entries.
    pub fn set_playlist_paths(&mut self, id: i64, paths: &[PathBuf]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM playlist_entries WHERE playlist_id = ?1", [id])?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO playlist_entries (playlist_id, position, path) VALUES (?1, ?2, ?3)",
            )?;
            for (i, p) in paths.iter().enumerate() {
                ins.execute(params![id, i as i64, path_text(p)])?;
            }
        }
        tx.execute(
            "UPDATE playlists SET updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Append tracks (by ID) to a playlist; returns how many were added.
    pub fn add_to_playlist(&mut self, id: i64, track_ids: &[i64]) -> Result<usize> {
        let mut paths = self.playlist_paths(id)?;
        let added: Vec<PathBuf> = self
            .queue_tracks(track_ids)?
            .into_iter()
            .map(|t| t.path)
            .collect();
        let n = added.len();
        paths.extend(added);
        self.set_playlist_paths(id, &paths)?;
        Ok(n)
    }

    /// Remove the entries at `positions`.
    pub fn remove_from_playlist(&mut self, id: i64, positions: &[usize]) -> Result<()> {
        if id == FAVOURITES {
            // Taking a track out of Favourites unmarks it.
            let items = self.favourites_playlist()?.items;
            for (i, item) in items.iter().enumerate() {
                if positions.contains(&i) {
                    self.set_favourite(&item.path, false)?;
                }
            }
            return Ok(());
        }
        let paths: Vec<PathBuf> = self
            .playlist_paths(id)?
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !positions.contains(i))
            .map(|(_, p)| p)
            .collect();
        self.set_playlist_paths(id, &paths)
    }

    /// Move the entry at `from` so it ends up at `to`.
    pub fn move_in_playlist(&mut self, id: i64, from: usize, to: usize) -> Result<()> {
        // Favourites keep the order they were marked in.
        if id == FAVOURITES {
            return Ok(());
        }
        let mut paths = self.playlist_paths(id)?;
        if from >= paths.len() {
            return Ok(());
        }
        let p = paths.remove(from);
        paths.insert(to.min(paths.len()), p);
        self.set_playlist_paths(id, &paths)
    }

    pub fn playlist(&self, id: i64) -> Result<Option<PlaylistDetail>> {
        if id == FAVOURITES {
            return self.favourites_playlist().map(Some);
        }
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT name, smart FROM playlists WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((name, smart)) = row else {
            return Ok(None);
        };
        let rule = smart.and_then(|s| serde_json::from_str::<SmartRule>(&s).ok());
        let items = match &rule {
            Some(r) => self
                .queue_tracks(&self.smart_track_ids(r)?)?
                .into_iter()
                .map(|t| PlaylistItem {
                    path: t.path.clone(),
                    track: Some(t),
                })
                .collect(),
            None => {
                let paths = self.playlist_paths(id)?;
                let ids = self.track_ids_for_paths(&paths)?;
                let found =
                    self.queue_tracks(&ids.iter().flatten().copied().collect::<Vec<_>>())?;
                let by_id: std::collections::HashMap<i64, QueueTrack> =
                    found.into_iter().map(|t| (t.id, t)).collect();
                paths
                    .into_iter()
                    .zip(ids)
                    .map(|(path, id)| PlaylistItem {
                        track: id.and_then(|i| by_id.get(&i).cloned()),
                        path,
                    })
                    .collect::<Vec<_>>()
            }
        };
        Ok(Some(PlaylistDetail {
            id,
            name,
            rule,
            items,
        }))
    }

    pub(crate) fn track_ids_for_paths(&self, paths: &[PathBuf]) -> Result<Vec<Option<i64>>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id FROM tracks WHERE path = ?1")?;
        paths
            .iter()
            .map(|p| {
                stmt.query_row([path_text(p)], |r| r.get(0))
                    .optional()
                    .map_err(Into::into)
            })
            .collect()
    }

    /// The tracks a rule matches: each album's best copy only, so an album
    /// held in two qualities isn't listed twice.
    pub fn smart_track_ids(&self, r: &SmartRule) -> Result<Vec<i64>> {
        const HI_RES: &str = "t.lossless AND (t.bit_depth > 16 OR t.sample_rate > 48000)";
        let mut conds: Vec<String> = Vec::new();
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        match r.format {
            SmartFormat::Any => {}
            SmartFormat::HiRes => conds.push(HI_RES.into()),
            SmartFormat::Cd => conds.push(format!("t.lossless AND NOT ({HI_RES})")),
            SmartFormat::Lossless => conds.push("t.lossless".into()),
            SmartFormat::Lossy => conds.push("NOT t.lossless".into()),
        }
        if let Some(days) = r.added_within_days {
            args.push((now() - i64::from(days) * 86_400).into());
            conds.push(format!("a.added_at >= ?{}", args.len()));
        }
        let mut like = |col: &str, text: &Option<String>| {
            if let Some(t) = text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                args.push(format!("%{t}%").into());
                conds.push(format!("{col} LIKE ?{} ESCAPE '\\'", args.len()));
            }
        };
        like("t.genre_display", &r.genre);
        like("(t.artist_display || ' ' || a.artist_display)", &r.artist);
        like("t.composer_display", &r.composer);
        if let Some(y) = r.year_from {
            args.push(i64::from(y).into());
            conds.push(format!("COALESCE(t.year, a.year) >= ?{}", args.len()));
        }
        if let Some(y) = r.year_to {
            args.push(i64::from(y).into());
            conds.push(format!("COALESCE(t.year, a.year) <= ?{}", args.len()));
        }
        if r.favourites {
            conds.push(
                "(SELECT favourite FROM favourite_events WHERE path = t.path
                   ORDER BY at DESC, id DESC LIMIT 1) = 1"
                    .into(),
            );
        }
        if let Some(n) = r.min_plays.filter(|n| *n > 0) {
            args.push(i64::from(n).into());
            conds.push(format!(
                "(SELECT COUNT(*) FROM play_events WHERE path = t.path) >= ?{}",
                args.len()
            ));
        }
        let order = match r.sort {
            SmartSort::RecentlyAdded => "a.added_at DESC, a.id, t.disc, t.track",
            SmartSort::MostPlayed => {
                "(SELECT COUNT(*) FROM play_events WHERE path = t.path) DESC,
                 (SELECT MAX(at) FROM play_events WHERE path = t.path) DESC, t.id"
            }
            SmartSort::RecentlyPlayed => {
                "(SELECT MAX(at) FROM play_events WHERE path = t.path) IS NULL,
                 (SELECT MAX(at) FROM play_events WHERE path = t.path) DESC, t.id"
            }
            SmartSort::Album => "a.sort_artist, a.year, a.sort_title, a.id, t.disc, t.track",
            SmartSort::Title => "t.title COLLATE NOCASE, t.id",
            SmartSort::Random => "random()",
        };
        let sql = format!(
            "SELECT t.id FROM tracks t JOIN albums a ON a.best_variant_id = t.variant_id
              {} ORDER BY {order} LIMIT {}",
            if conds.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", conds.join(" AND "))
            },
            r.limit.map_or(-1, i64::from),
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let ids = stmt
            .query_map(rusqlite::params_from_iter(args), |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    /// Files moved by Kyumus (a rename, an undo): point playlist entries at
    /// their new paths, and move personal tags to the new folders.
    pub fn relink(&mut self, moves: &[(PathBuf, PathBuf)]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut n = 0;
        {
            let mut stmt = tx.prepare("UPDATE playlist_entries SET path = ?2 WHERE path = ?1")?;
            for (from, to) in moves {
                n += stmt.execute(params![path_text(from), path_text(to)])?;
            }
        }
        n += Self::relink_user_tags(&tx, moves)?;
        // Favourites, plays and sync records follow the file; they aren't
        // counted as entries moved. The sync ID stays, so the phone moves
        // its copy rather than getting it again.
        for (table, col, cond) in [
            ("favourite_events", "path", ""),
            ("play_events", "path", ""),
            ("sync_files", "path", ""),
            ("sync_entries", "ref", " AND kind = 'track'"),
        ] {
            let mut stmt = tx.prepare(&format!(
                "UPDATE OR IGNORE {table} SET {col} = ?2 WHERE {col} = ?1{cond}"
            ))?;
            for (from, to) in moves {
                stmt.execute(params![path_text(from), path_text(to)])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }
}

// ------------------------------------------------------------------ M3U

/// A parsed M3U/M3U8 file: its entries resolved to absolute paths.
#[derive(Debug, Clone)]
pub struct M3u {
    pub name: String,
    pub paths: Vec<PathBuf>,
}

/// Read an M3U or M3U8 playlist. Relative entries are resolved against the
/// file's folder; `file://` URLs are decoded; other URLs are skipped.
pub fn read_m3u(file: &Path) -> std::io::Result<M3u> {
    let bytes = std::fs::read(file)?;
    // M3U8 is UTF-8; old .m3u files are often Latin-1.
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => e.into_bytes().iter().map(|&b| b as char).collect(),
    };
    let base = file.parent().unwrap_or(Path::new("."));
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let p = if let Some(rest) = line.strip_prefix("file://") {
            PathBuf::from(percent_decode(rest))
        } else if line.contains("://") {
            continue;
        } else {
            let p = PathBuf::from(line.replace('\\', "/"));
            if p.is_absolute() { p } else { base.join(p) }
        };
        paths.push(normalise(&p));
    }
    let name = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Playlist".into());
    Ok(M3u { name, paths })
}

/// Remove `.` and `..` components without touching the disk.
fn normalise(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Write an extended M3U8. Paths inside `file`'s folder are written
/// relative to it, so the folder can be moved as a whole.
pub fn write_m3u(file: &Path, items: &[PlaylistItem]) -> std::io::Result<()> {
    use std::fmt::Write as _;
    let base = file.parent().unwrap_or(Path::new("."));
    let mut s = String::from("#EXTM3U\n");
    for it in items {
        if let Some(t) = &it.track {
            let _ = writeln!(
                s,
                "#EXTINF:{},{} - {}",
                t.duration_ms.div_ceil(1000),
                t.artist.replace('\n', " "),
                t.title.replace('\n', " ")
            );
        }
        let p = it.path.strip_prefix(base).unwrap_or(&it.path);
        let _ = writeln!(s, "{}", p.display());
    }
    let tmp = file.with_extension("m3u8.kyumus-part");
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, file)
}

impl Library {
    /// The favourite tracks as a playlist (see [`FAVOURITES`]).
    pub fn favourites_playlist(&self) -> Result<PlaylistDetail> {
        let items = self
            .queue_tracks(&self.favourite_track_ids()?)?
            .into_iter()
            .map(|t| PlaylistItem {
                path: t.path.clone(),
                track: Some(t),
            })
            .collect();
        Ok(PlaylistDetail {
            id: FAVOURITES,
            name: "Favourites".into(),
            rule: None,
            items,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_m3u_variants() {
        let tmp = std::env::temp_dir().join(format!("kyumus-m3u-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("lists")).unwrap();
        let f = tmp.join("lists/Mix.m3u");
        std::fs::write(
            &f,
            "\u{feff}#EXTM3U\n#EXTINF:123,A - B\n../Music/A/01 B.flac\n\n\
             /abs/x.flac\nfile:///abs/with%20space.flac\nhttp://radio/stream\n\
             ..\\Music\\Win\\02.flac\n",
        )
        .unwrap();
        let m = read_m3u(&f).unwrap();
        assert_eq!(m.name, "Mix");
        assert_eq!(
            m.paths,
            [
                tmp.join("Music/A/01 B.flac"),
                PathBuf::from("/abs/x.flac"),
                PathBuf::from("/abs/with space.flac"),
                tmp.join("Music/Win/02.flac"),
            ]
        );
        // Latin-1.
        std::fs::write(&f, b"/m\xfasica.mp3\n").unwrap();
        assert_eq!(read_m3u(&f).unwrap().paths, [PathBuf::from("/música.mp3")]);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
