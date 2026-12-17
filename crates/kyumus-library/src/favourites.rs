//! Favourite tracks, kept as events.
//!
//! Each change is an event (path, favourite or not, when), never an
//! overwrite, so sync can send the phone's events to the desktop and both
//! sides end up agreeing on the latest. A track is a favourite when its
//! latest event says so. Paths, like playlist entries, outlive rescans.

use std::path::Path;

use rusqlite::params;

use crate::playlists::now;
use crate::{Library, Result};

impl Library {
    /// Marks the track at `path` a favourite, or not.
    pub fn set_favourite(&self, path: &Path, favourite: bool) -> Result<()> {
        self.conn.execute(
            "INSERT INTO favourite_events (path, favourite, at) VALUES (?1, ?2, ?3)",
            params![path.to_string_lossy(), favourite, now()],
        )?;
        Ok(())
    }

    /// The tracks in the library that are favourites, most recent first.
    pub fn favourite_track_ids(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.id FROM favourite_events e
               JOIN tracks t ON t.path = e.path
              WHERE e.id = (SELECT MAX(id) FROM favourite_events WHERE path = e.path)
                AND e.favourite = 1
              ORDER BY e.id DESC",
        )?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// Whether the track at `path` is a favourite.
    pub fn is_favourite(&self, path: &Path) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT favourite FROM favourite_events WHERE path = ?1 ORDER BY id DESC LIMIT 1",
                [path.to_string_lossy()],
                |r| r.get(0),
            )
            .unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {
    use crate::Library;
    use std::path::Path;

    #[test]
    fn the_latest_event_wins() {
        let tmp = std::env::temp_dir().join(format!("kyumus-fav-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let lib = Library::open(&tmp.join("l.db"), &tmp.join("covers")).unwrap();
        let p = Path::new("/music/a.flac");
        assert!(!lib.is_favourite(p).unwrap());
        lib.set_favourite(p, true).unwrap();
        assert!(lib.is_favourite(p).unwrap());
        lib.set_favourite(p, false).unwrap();
        assert!(!lib.is_favourite(p).unwrap());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
