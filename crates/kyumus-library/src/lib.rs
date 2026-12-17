//! Kyumus music library: scanning folders, grouping tracks into albums and
//! variants, an SQLite index with full-text search, cover-art caching and
//! live updates from the file system.

mod art;
mod browse;
mod favourites;
mod folders;
mod grouping;
#[cfg(feature = "online")]
pub mod lrclib;
pub mod lyrics;
pub mod normalize;
mod playlists;
mod plays;
mod query;
mod scan;
mod schema;
mod sync;
mod tags;
mod user_tags;
mod watch;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};

pub use browse::{
    AlbumQuery, AlbumScope, ArtistInfo, ArtistRole, ArtistSummary, FormatFilter, GenreSummary,
    QueueTrack, TrackListRow, Work, WorkRecording, movement_title, work_groups, work_title,
};
pub use folders::{AUDIO_EXTENSIONS, AlbumFolder, album_folders, is_audio};
pub use grouping::AlbumGroup;
pub use kyumus_art::{ArtCache, Palette};
pub use playlists::{
    FAVOURITES, M3u, PlaylistDetail, PlaylistItem, PlaylistSummary, SmartFormat, SmartRule,
    SmartSort, read_m3u, write_m3u,
};
pub use plays::counts_as_played;
pub use query::{
    AlbumDetail, AlbumSort, AlbumSummary, ArtRef, Quality, SearchHit, SearchKind, Stats, TrackRow,
    VariantDetail,
};
pub use scan::{Phase, Progress, ScanReport};
pub use sync::{
    Copies, OutboxEvent, SyncCopy, SyncEntry, SyncExtra, SyncExtras, SyncFile, SyncItem, SyncPhone,
    SyncPlaylist,
};
pub use tags::{ScannedTrack, StreamInfo, read_path};
pub use user_tags::{TagSummary, UserTag};
pub use watch::Watcher;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database migration: {0}")]
    Migration(#[from] rusqlite_migration::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("file watcher: {0}")]
    Notify(#[from] notify::Error),
    #[error("path is not valid UTF-8: {}", .0.display())]
    NonUtf8Path(PathBuf),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Bump whenever the rules in `grouping` or the way tags are read change, so
/// existing indexes are re-read and regrouped on their next full scan.
const GROUPING_VERSION: u32 = 9;

/// Where the library keeps its database and caches.
#[derive(Debug, Clone)]
pub struct Paths {
    pub db: PathBuf,
    pub cache: PathBuf,
}

impl Paths {
    /// `$XDG_DATA_HOME/kyumus/library.db` and `$XDG_CACHE_HOME/kyumus`, unless
    /// `data_dir` overrides both. `None` if there is no home directory.
    pub fn resolve(data_dir: Option<PathBuf>) -> Option<Self> {
        if let Some(d) = data_dir {
            return Some(Self {
                db: d.join("library.db"),
                cache: d.join("cache"),
            });
        }
        let dirs = directories::ProjectDirs::from("io.github", "kyumus", "Kyumus")?;
        // Before 1.0 the app was called Qobux: carry its library over once.
        if let Some(old) = directories::ProjectDirs::from("io.github", "qobux", "Qobux") {
            move_legacy(old.data_dir(), dirs.data_dir());
            move_legacy(old.cache_dir(), dirs.cache_dir());
        }
        Some(Self {
            db: dirs.data_dir().join("library.db"),
            cache: dirs.cache_dir().to_path_buf(),
        })
    }
}

/// Rename `old` to `new` if `old` is a folder and `new` doesn't exist yet.
/// Failure is not fatal: the app then starts with an empty library.
fn move_legacy(old: &Path, new: &Path) -> bool {
    if new.exists() || !old.is_dir() {
        return false;
    }
    let moved = new
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::rename(old, new));
    match moved {
        Ok(()) => true,
        Err(e) => {
            eprintln!(
                "kyumus: could not move {} to {}: {e}",
                old.display(),
                new.display()
            );
            false
        }
    }
}

pub struct Library {
    conn: Connection,
    art: ArtCache,
    aliases: HashSet<String>,
}

impl Library {
    /// Open (creating or migrating) the library database at `db_path`, with
    /// cached cover art under `cache_dir`.
    pub fn open(db_path: &Path, cache_dir: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(db_path)?;
        // The app reads through one connection while another scans.
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        schema::migrations().to_latest(&mut conn)?;
        Ok(Self {
            conn,
            art: ArtCache::new(cache_dir.join("covers"))?,
            aliases: normalize::VARIOUS_ARTISTS_ALIASES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        })
    }

    /// Open the library at `paths`.
    pub fn open_at(paths: &Paths) -> Result<Self> {
        Self::open(&paths.db, &paths.cache)
    }

    pub fn art_cache(&self) -> &ArtCache {
        &self.art
    }

    /// Replace the compilation alias list (album artist names, compared
    /// case-insensitively) used for grouping. Takes effect on the next scan.
    pub fn set_various_artists_aliases<I: IntoIterator<Item = S>, S: AsRef<str>>(
        &mut self,
        names: I,
    ) {
        self.aliases = names
            .into_iter()
            .map(|s| normalize::key(s.as_ref()))
            .collect();
    }

    pub fn roots(&self) -> Result<Vec<PathBuf>> {
        let mut stmt = self.conn.prepare("SELECT path FROM roots ORDER BY path")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(PathBuf::from)
            .collect())
    }

    /// Group tracks that aren't in the library yet exactly as a scan would,
    /// so an import can be matched against albums already indexed. Tracks
    /// may come from several folders (disc subfolders, say); groups with the
    /// same album key are merged. `AlbumGroup::tracks` index into `tracks`.
    pub fn import_groups(&self, tracks: &[ScannedTrack]) -> Result<Vec<AlbumGroup>> {
        let roots: Vec<String> = self
            .roots()?
            .iter()
            .filter_map(|p| p.to_str().map(str::to_owned))
            .collect();
        let ctx = grouping::GroupContext {
            aliases: &self.aliases,
            roots: &roots,
        };
        let mut by_dir: std::collections::BTreeMap<&str, Vec<usize>> = Default::default();
        for (i, t) in tracks.iter().enumerate() {
            by_dir.entry(t.dir.as_str()).or_default().push(i);
        }
        let mut out: Vec<AlbumGroup> = Vec::new();
        for idx in by_dir.into_values() {
            let subset: Vec<ScannedTrack> = idx.iter().map(|i| tracks[*i].clone()).collect();
            for mut g in grouping::group_dir(&subset, &ctx) {
                g.tracks = g.tracks.iter().map(|k| idx[*k]).collect();
                match out.iter_mut().find(|o| o.key == g.key) {
                    Some(o) => o.tracks.extend(g.tracks),
                    None => out.push(g),
                }
            }
        }
        Ok(out)
    }

    /// The indexed album with this grouping key, if any.
    pub fn album_by_key(&self, key: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT id FROM albums WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    /// Add a music folder. Returns false if it was already a root.
    pub fn add_root(&self, path: &Path) -> Result<bool> {
        let path = std::fs::canonicalize(path)?;
        let s = utf8(&path)?;
        Ok(self
            .conn
            .execute("INSERT OR IGNORE INTO roots(path) VALUES (?1)", [s])?
            > 0)
    }

    /// Remove a music folder and, on the next scan, everything under it.
    pub fn remove_root(&mut self, path: &Path) -> Result<bool> {
        let s = path.to_string_lossy();
        let existed = self
            .conn
            .query_row("SELECT id FROM roots WHERE path = ?1", [&s], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
            .is_some();
        self.conn
            .execute("DELETE FROM roots WHERE path = ?1", [&s])?;
        if existed {
            self.purge_under(Path::new(s.as_ref()))?;
        }
        Ok(existed)
    }
}

impl Library {
    /// Identifies the grouping rules and alias list the index was built with.
    fn grouping_signature(&self) -> String {
        let mut aliases: Vec<&str> = self.aliases.iter().map(String::as_str).collect();
        aliases.sort_unstable();
        let h = kyumus_art::fnv1a(aliases.join("\n").as_bytes());
        format!("v{GROUPING_VERSION}:{h:016x}")
    }

    pub(crate) fn needs_regroup(&self) -> Result<bool> {
        let stored: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'grouping'", [], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(stored.as_deref() != Some(self.grouping_signature().as_str()))
    }

    pub(crate) fn mark_grouped(&self) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES ('grouping', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [self.grouping_signature()],
        )?;
        Ok(())
    }
}

pub(crate) fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::NonUtf8Path(path.to_path_buf()))
}

/// SQL range bounds for every `dir` strictly under `prefix` (`prefix/…`).
/// `'0'` is the character after `'/'`, so `[prefix/, prefix0)` covers exactly
/// the subtree and can use the index.
pub(crate) fn subtree_bounds(prefix: &str) -> (String, String) {
    let p = prefix.trim_end_matches('/');
    (format!("{p}/"), format!("{p}0"))
}

#[cfg(test)]
mod legacy_tests {
    use super::move_legacy;

    #[test]
    fn moves_old_folder_once() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("qobux");
        let new = tmp.path().join("share/kyumus");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("library.db"), b"db").unwrap();

        assert!(move_legacy(&old, &new));
        assert!(!old.exists());
        assert_eq!(std::fs::read(new.join("library.db")).unwrap(), b"db");

        // A new folder that already exists is never replaced.
        std::fs::create_dir(&old).unwrap();
        assert!(!move_legacy(&old, &new));
        assert!(old.exists());
        // Nothing to move.
        assert!(!move_legacy(
            &tmp.path().join("missing"),
            &tmp.path().join("x")
        ));
    }
}
