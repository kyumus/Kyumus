//! Play counts, kept as events.
//!
//! Each play is an event (path, when, which device), never a counter, so
//! sync can add the phone's plays to the desktop's: the same event sent
//! twice is kept once. Paths, like favourites, outlive rescans, and follow
//! a file that Kyumus moves.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::params;

use crate::playlists::now;
use crate::query::{ALBUM_SUMMARY_SQL, album_summary};
use crate::{AlbumSummary, Library, Result};

/// When a play counts: once half the track has played, or four minutes of
/// a long one, as most players and scrobblers judge it.
pub fn counts_as_played(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && position_ms >= (duration_ms / 2).min(240_000)
}

impl Library {
    /// Records a play of the track at `path`, on this device, now.
    pub fn record_play(&self, path: &Path) -> Result<()> {
        self.add_play(path, now(), "")
    }

    /// Records a play at `at` (unix seconds) on `device` ("" for this one).
    /// The same play added twice is kept once.
    pub fn add_play(&self, path: &Path, at: i64, device: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO play_events (path, at, device) VALUES (?1, ?2, ?3)",
            params![path.to_string_lossy(), at, device],
        )?;
        Ok(())
    }

    /// How often each of `ids` was played; tracks never played are left out.
    pub fn play_counts(&self, ids: &[i64]) -> Result<HashMap<i64, u32>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT COUNT(*) FROM play_events p JOIN tracks t ON t.path = p.path WHERE t.id = ?1",
        )?;
        let mut out = HashMap::new();
        for id in ids {
            let n: u32 = stmt.query_row([id], |r| r.get(0))?;
            if n > 0 {
                out.insert(*id, n);
            }
        }
        Ok(out)
    }

    /// The tracks played most, most first, up to `limit`.
    pub fn most_played_track_ids(&self, limit: u32) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.id FROM play_events p JOIN tracks t ON t.path = p.path
              GROUP BY t.id ORDER BY COUNT(*) DESC, MAX(p.at) DESC LIMIT ?1",
        )?;
        let ids = stmt
            .query_map([limit], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// The albums played lately, latest first, up to `limit`: for "Recently
    /// played" in the car.
    pub fn recently_played_albums(&self, limit: u32) -> Result<Vec<AlbumSummary>> {
        let sql = format!(
            "WITH last AS (SELECT v.album_id AS album, MAX(p.at) AS at, MAX(p.id) AS n
                             FROM play_events p JOIN tracks t ON t.path = p.path
                             JOIN variants v ON v.id = t.variant_id GROUP BY v.album_id
                            ORDER BY at DESC, n DESC LIMIT ?1)
             {ALBUM_SUMMARY_SQL} JOIN last ON last.album = a.id ORDER BY last.at DESC, last.n DESC"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([limit], album_summary)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The tracks played lately, latest first, each once, up to `limit`.
    pub fn recently_played_track_ids(&self, limit: u32) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.id FROM play_events p JOIN tracks t ON t.path = p.path
              GROUP BY t.id ORDER BY MAX(p.at) DESC, MAX(p.id) DESC LIMIT ?1",
        )?;
        let ids = stmt
            .query_map([limit], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::counts_as_played;
    use crate::Library;
    use std::path::Path;

    #[test]
    fn half_or_four_minutes_counts() {
        assert!(!counts_as_played(89_000, 180_000));
        assert!(counts_as_played(90_000, 180_000));
        // A long track counts after four minutes.
        assert!(counts_as_played(240_000, 1_200_000));
        assert!(!counts_as_played(0, 0));
    }

    #[test]
    fn plays_add_up_and_repeats_are_kept_once() {
        let tmp = std::env::temp_dir().join(format!("kyumus-plays-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let lib = Library::open(&tmp.join("l.db"), &tmp.join("covers")).unwrap();
        let p = Path::new("/music/a.flac");
        lib.add_play(p, 100, "").unwrap();
        lib.add_play(p, 200, "phone").unwrap();
        // Sync sending the phone's play again.
        lib.add_play(p, 200, "phone").unwrap();
        let n: u32 = lib
            .conn
            .query_row("SELECT COUNT(*) FROM play_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 2);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
