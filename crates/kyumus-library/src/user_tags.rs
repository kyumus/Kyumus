//! Personal tags on albums: where a CD was bought, a place, a time of life.
//! They are the user's own and live only in the index, not in the files.
//!
//! A tag is attached to an album's folders (each copy's folder), not to the
//! album row, so it survives rescans, regrouping and edits to the album's
//! title or artist, which give the album a new identity. When Kyumus moves
//! files, [`Library::relink`](crate::Library::relink) moves the tags with
//! them. Tags are kept when no album has them, so they can be reused.
//!
//! Folders moved outside Kyumus are found again by what they hold: each
//! tagged folder keeps a fingerprint of its music, and when it disappears,
//! its tags go to the one untagged folder with the same fingerprint. Until
//! then they are kept, so a folder on a drive that comes back keeps them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use crate::query::{ArtRef, art_ref};
use crate::{Error, Library, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserTag {
    pub id: i64,
    pub name: String,
}

/// A tag with how many albums have it, and a cover to show for it.
#[derive(Debug, Clone)]
pub struct TagSummary {
    pub id: i64,
    pub name: String,
    pub albums: u32,
    pub art: Option<ArtRef>,
}

/// Trimmed, with inner runs of whitespace made single spaces.
fn clean(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Names compare without case: "Rough Trade" and "rough trade" are one tag.
fn key(name: &str) -> String {
    clean(name).to_lowercase()
}

impl Library {
    /// Every tag, by name, with album counts (0 for unused tags).
    pub fn user_tags(&self) -> Result<Vec<TagSummary>> {
        let sql = crate::browse::owners_with_art(
            "SELECT d.tag_id AS owner, v.album_id AS album
               FROM user_tag_dirs d JOIN variants v ON v.dir = d.dir",
        ) + " SELECT t.id, t.name, COALESCE(o.n, 0), o.hash, o.palette
                FROM user_tags t LEFT JOIN o ON o.owner = t.id
               ORDER BY t.key";
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok(TagSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                albums: r.get(2)?,
                art: art_ref(r.get(3)?, r.get(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The tags on an album (on any of its copies), by name.
    pub fn album_user_tags(&self, album: i64) -> Result<Vec<UserTag>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT t.id, t.name, t.key FROM user_tags t
               JOIN user_tag_dirs d ON d.tag_id = t.id
              WHERE d.dir IN (SELECT dir FROM variants WHERE album_id = ?1)
              ORDER BY t.key",
        )?;
        let rows = stmt.query_map([album], |r| {
            Ok(UserTag {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The tag called `name` (ignoring case), made if it's new.
    pub fn user_tag(&mut self, name: &str) -> Result<UserTag> {
        let name = clean(name);
        if name.is_empty() {
            return Err(Error::Invalid("a tag needs a name".into()));
        }
        let k = key(&name);
        if let Some(t) = self.find_user_tag(&k)? {
            return Ok(t);
        }
        self.conn.execute(
            "INSERT INTO user_tags(name, key, created_at) VALUES (?1, ?2, ?3)",
            params![name, k, crate::playlists::now()],
        )?;
        Ok(UserTag {
            id: self.conn.last_insert_rowid(),
            name,
        })
    }

    fn find_user_tag(&self, k: &str) -> Result<Option<UserTag>> {
        Ok(self
            .conn
            .query_row("SELECT id, name FROM user_tags WHERE key = ?1", [k], |r| {
                Ok(UserTag {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })
            .optional()?)
    }

    /// Put `tag` on every copy of `album`.
    pub fn tag_album(&mut self, album: i64, tag: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let prints = fingerprints(&tx, Some(album))?;
        let mut stmt = tx.prepare(
            "INSERT INTO user_tag_dirs(tag_id, dir, fingerprint) VALUES (?1, ?2, ?3)
             ON CONFLICT DO UPDATE SET fingerprint = excluded.fingerprint",
        )?;
        for (dir, print) in &prints {
            stmt.execute(params![tag, dir, print])?;
        }
        drop(stmt);
        tx.commit()?;
        Ok(())
    }

    /// Give folders the tags called `names`, making any that are new: for
    /// albums just imported, before they are indexed.
    pub fn tag_dirs(&mut self, dirs: &[PathBuf], names: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for name in names {
            let name = clean(name);
            if name.is_empty() {
                continue;
            }
            let k = key(&name);
            tx.execute(
                "INSERT OR IGNORE INTO user_tags(name, key, created_at) VALUES (?1, ?2, ?3)",
                params![name, k, crate::playlists::now()],
            )?;
            for d in dirs {
                tx.execute(
                    "INSERT OR IGNORE INTO user_tag_dirs(tag_id, dir)
                     SELECT id, ?2 FROM user_tags WHERE key = ?1",
                    params![k, d.to_string_lossy()],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Take `tag` off every copy of `album`.
    pub fn untag_album(&mut self, album: i64, tag: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM user_tag_dirs
              WHERE tag_id = ?2 AND dir IN (SELECT dir FROM variants WHERE album_id = ?1)",
            params![album, tag],
        )?;
        Ok(())
    }

    /// Rename a tag. Renaming it to another tag's name merges the two.
    pub fn rename_user_tag(&mut self, id: i64, name: &str) -> Result<UserTag> {
        let name = clean(name);
        if name.is_empty() {
            return Err(Error::Invalid("a tag needs a name".into()));
        }
        let k = key(&name);
        let tx = self.conn.transaction()?;
        let other: Option<i64> = tx
            .query_row(
                "SELECT id FROM user_tags WHERE key = ?1 AND id != ?2",
                params![k, id],
                |r| r.get(0),
            )
            .optional()?;
        let id = match other {
            Some(into) => {
                tx.execute(
                    "INSERT OR IGNORE INTO user_tag_dirs(tag_id, dir)
                     SELECT ?2, dir FROM user_tag_dirs WHERE tag_id = ?1",
                    params![id, into],
                )?;
                tx.execute("DELETE FROM user_tags WHERE id = ?1", [id])?;
                into
            }
            None => id,
        };
        tx.execute(
            "UPDATE user_tags SET name = ?2, key = ?3 WHERE id = ?1",
            params![id, name, k],
        )?;
        tx.commit()?;
        Ok(UserTag { id, name })
    }

    /// Delete a tag and take it off every album.
    pub fn delete_user_tag(&mut self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM user_tags WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Follow files that were moved: a tag on the folder a file left goes
    /// to the folder it went to.
    pub(crate) fn relink_user_tags(
        tx: &rusqlite::Transaction,
        moves: &[(PathBuf, PathBuf)],
    ) -> Result<usize> {
        // The album's folder: a file in "Album/CD1" belongs to "Album".
        let dir = |p: &Path| {
            p.parent()
                .map(|d| crate::grouping::variant_root(&d.to_string_lossy()).to_owned())
        };
        let mut n = 0;
        let mut copy = tx.prepare(
            "INSERT OR IGNORE INTO user_tag_dirs(tag_id, dir)
             SELECT tag_id, ?2 FROM user_tag_dirs WHERE dir = ?1",
        )?;
        let mut seen = std::collections::HashSet::new();
        for (from, to) in moves {
            if let (Some(a), Some(b)) = (dir(from), dir(to))
                && a != b
                && seen.insert((a.clone(), b.clone()))
            {
                n += copy.execute(params![a, b])?;
            }
        }
        // A folder the move emptied of music loses its tags, so an album
        // that later lands there doesn't inherit them. (The index still
        // lists the old folder until the next scan, so look on disk.)
        for (a, _) in &seen {
            let still_has_music = Path::new(a)
                .read_dir()
                .is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| crate::is_audio(&e.path()))));
            if !still_has_music {
                tx.execute("DELETE FROM user_tag_dirs WHERE dir = ?1", [a])?;
            }
        }
        Ok(n)
    }
}

/// Each folder's fingerprint: its codec and format, and the lengths of its
/// tracks. Moving or renaming a folder, or editing its tags, leaves this
/// alone. Every folder, or only those of `album`.
fn fingerprints(
    conn: &rusqlite::Connection,
    album: Option<i64>,
) -> Result<HashMap<String, String>> {
    let mut parts: HashMap<String, (Vec<String>, Vec<i64>)> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT v.dir, v.codec, v.max_sample_rate, v.max_bit_depth, t.duration_ms
           FROM variants v JOIN tracks t ON t.variant_id = v.id
          WHERE ?1 IS NULL OR v.dir IN (SELECT dir FROM variants WHERE album_id = ?1)",
    )?;
    let mut rows = stmt.query([album])?;
    while let Some(r) = rows.next()? {
        let entry = parts.entry(r.get(0)?).or_default();
        let format = format!(
            "{}/{}/{}",
            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            r.get::<_, Option<i64>>(3)?.unwrap_or(0),
        );
        if !entry.0.contains(&format) {
            entry.0.push(format);
        }
        entry.1.push(r.get(4)?);
    }
    Ok(parts
        .into_iter()
        .map(|(dir, (mut formats, mut lengths))| {
            formats.sort();
            lengths.sort_unstable();
            let lengths: Vec<String> = lengths.iter().map(i64::to_string).collect();
            (dir, format!("{} {}", formats.join(","), lengths.join(",")))
        })
        .collect())
}

/// After a scan: note what each tagged folder holds, and give the tags of
/// folders that have gone to the folder they were moved to, if it can be
/// told apart. Returns how many folders' tags were moved.
pub(crate) fn rematch(tx: &rusqlite::Transaction) -> Result<usize> {
    let live = fingerprints(tx, None)?;
    // Fingerprints of folders that are still there.
    {
        let mut stmt = tx.prepare("UPDATE user_tag_dirs SET fingerprint = ?2 WHERE dir = ?1")?;
        let mut dirs = tx.prepare("SELECT DISTINCT dir FROM user_tag_dirs")?;
        let tagged: Vec<String> = dirs
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for d in &tagged {
            if let Some(p) = live.get(d) {
                stmt.execute(params![d, p])?;
            }
        }
    }
    // Folders that have gone, with what they held.
    let gone: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT dir, fingerprint FROM user_tag_dirs
              WHERE fingerprint IS NOT NULL
                AND dir NOT IN (SELECT dir FROM variants)",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    if gone.is_empty() {
        return Ok(0);
    }
    // Where they could have gone: untagged folders, by fingerprint.
    let tagged: std::collections::HashSet<String> = {
        let mut stmt = tx.prepare("SELECT DISTINCT dir FROM user_tag_dirs")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut by_print: HashMap<&str, Vec<&str>> = HashMap::new();
    for (dir, print) in &live {
        if !tagged.contains(dir) {
            by_print.entry(print).or_default().push(dir);
        }
    }
    // Two gone folders that held the same music can't be told apart either.
    let mut gone_count: HashMap<&str, usize> = HashMap::new();
    for (_, p) in &gone {
        *gone_count.entry(p).or_default() += 1;
    }
    let mut n = 0;
    for (from, print) in &gone {
        let (Some([to]), Some(1)) = (
            by_print.get(print.as_str()).map(Vec::as_slice),
            gone_count.get(print.as_str()),
        ) else {
            continue;
        };
        tx.execute(
            "UPDATE OR IGNORE user_tag_dirs SET dir = ?2 WHERE dir = ?1",
            params![from, to],
        )?;
        tx.execute("DELETE FROM user_tag_dirs WHERE dir = ?1", [from])?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_names() {
        assert_eq!(clean("  Rough   Trade \n"), "Rough Trade");
        assert_eq!(key("Rough TRADE"), "rough trade");
    }
}
