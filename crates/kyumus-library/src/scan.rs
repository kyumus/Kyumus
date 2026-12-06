//! Incremental scanning.
//!
//! 1. **Walk** the requested folders, recording each audio file's mtime and
//!    size and the image files beside them.
//! 2. **Diff** against the index. A folder is *dirty* if any of its audio files
//!    is new, changed or gone.
//! 3. **Read** every audio file in dirty folders, in parallel. Whole folders are
//!    re-read because album grouping depends on all of a folder's tracks.
//! 4. **Write** in one transaction: upsert albums, variants and tracks (keeping
//!    IDs stable), delete what's gone, garbage-collect, rebuild search.
//! 5. **Artwork** for albums whose tracks or folder images changed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

use kyumus_art::fnv1a;
use rayon::prelude::*;
use rusqlite::{OptionalExtension, Transaction, params};

use crate::grouping::{self, AlbumGroup};
use crate::tags::{self, FileEntry, ScannedTrack};
use crate::{Library, Result, normalize, subtree_bounds, utf8};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Walking,
    Reading,
    Writing,
    Artwork,
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub phase: Phase,
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Default, Clone)]
pub struct ScanReport {
    /// Audio files found on disk in the scanned folders.
    pub files: usize,
    /// Files whose tags were (re-)read.
    pub read: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub albums_touched: usize,
    pub art_updated: usize,
    /// Albums for which no usable cover was found.
    pub art_missing: usize,
    /// Files listed without tags because they couldn't be read.
    pub tag_errors: Vec<(String, String)>,
    pub skipped_non_utf8: usize,
    /// Every folder was regrouped because the grouping rules or the
    /// compilation aliases changed since the index was built.
    pub regrouped: bool,
    /// 0-byte audio files: present on disk but unplayable, so not indexed.
    pub empty_files: Vec<String>,
    pub walk_time: Duration,
    pub read_time: Duration,
    pub write_time: Duration,
    pub art_time: Duration,
}

impl ScanReport {
    pub fn changed(&self) -> bool {
        self.regrouped || self.added + self.updated + self.removed > 0
    }
}

#[derive(Default)]
struct DiskScan {
    files: Vec<FileEntry>,
    /// dir → image files in it as (name, mtime, size)
    images: HashMap<String, Vec<(String, i64, i64)>>,
    audio_dirs: HashSet<String>,
    skipped_non_utf8: usize,
    empty: Vec<String>,
}

impl Library {
    /// Scan every root folder. Also prunes cover files no album uses.
    pub fn scan(&mut self, progress: &(dyn Fn(Progress) + Sync)) -> Result<ScanReport> {
        let roots = self.roots()?;
        let regroup = self.needs_regroup()?;
        let report = self.scan_inner(&roots, regroup, progress)?;
        self.mark_grouped()?;
        let keep: HashSet<String> = {
            let mut stmt = self.conn.prepare("SELECT hash FROM artwork")?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        self.art.prune(&keep)?;
        Ok(report)
    }

    /// Scan only `paths` (folders, recursively) and bring the index up to date
    /// for everything under them. Paths that no longer exist have their tracks
    /// removed.
    pub fn scan_paths(
        &mut self,
        paths: &[PathBuf],
        progress: &(dyn Fn(Progress) + Sync),
    ) -> Result<ScanReport> {
        self.scan_inner(paths, false, progress)
    }

    fn scan_inner(
        &mut self,
        paths: &[PathBuf],
        regroup: bool,
        progress: &(dyn Fn(Progress) + Sync),
    ) -> Result<ScanReport> {
        let mut report = ScanReport {
            regrouped: regroup,
            ..Default::default()
        };

        // 1. Walk.
        let t = Instant::now();
        progress(Progress {
            phase: Phase::Walking,
            done: 0,
            total: 0,
        });
        let mut disk = DiskScan::default();
        let mut scope: Vec<String> = Vec::new();
        for p in paths {
            let p = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            if p.is_dir() {
                walk(&p, &mut disk);
            }
            scope.push(utf8(&p)?.to_owned());
        }
        report.files = disk.files.len();
        report.skipped_non_utf8 = disk.skipped_non_utf8;
        report.empty_files = std::mem::take(&mut disk.empty);
        report.walk_time = t.elapsed();

        // 2. Diff against the index.
        let indexed = self.indexed_tracks(&scope)?;
        let on_disk: HashSet<&str> = disk.files.iter().map(|f| f.path_str.as_str()).collect();
        let mut dirty: HashSet<String> = if regroup {
            disk.audio_dirs.clone()
        } else {
            HashSet::new()
        };
        for f in &disk.files {
            match indexed.get(&f.path_str) {
                None => {
                    report.added += 1;
                    dirty.insert(f.dir.clone());
                }
                Some((_, mtime, size)) if *mtime != f.mtime || *size != f.size => {
                    report.updated += 1;
                    dirty.insert(f.dir.clone());
                }
                Some(_) => {}
            }
        }
        let gone: Vec<&str> = indexed
            .iter()
            .filter(|(path, _)| !on_disk.contains(path.as_str()))
            .map(|(path, (dir, ..))| {
                dirty.insert(dir.clone());
                path.as_str()
            })
            .collect();
        report.removed = gone.len();

        // 3. Read dirty folders.
        let t = Instant::now();
        let to_read: Vec<&FileEntry> = disk
            .files
            .iter()
            .filter(|f| dirty.contains(&f.dir))
            .collect();
        let total = to_read.len();
        let done = AtomicUsize::new(0);
        let scanned: Vec<ScannedTrack> = to_read
            .par_iter()
            .map(|f| {
                let track = tags::read(f);
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_multiple_of(128) || n == total {
                    progress(Progress {
                        phase: Phase::Reading,
                        done: n,
                        total,
                    });
                }
                track
            })
            .collect();
        report.read = scanned.len();
        report.tag_errors = scanned
            .iter()
            .filter_map(|t| t.error.as_ref().map(|e| (t.path_str.clone(), e.clone())))
            .collect();
        let mut by_dir: BTreeMap<String, Vec<ScannedTrack>> = BTreeMap::new();
        for t in scanned {
            by_dir.entry(t.dir.clone()).or_default().push(t);
        }
        let roots: Vec<String> = self
            .roots()?
            .iter()
            .filter_map(|p| p.to_str().map(str::to_owned))
            .collect();
        let ctx = grouping::GroupContext {
            aliases: &self.aliases,
            roots: &roots,
        };
        let grouped: Vec<(Vec<ScannedTrack>, Vec<AlbumGroup>)> = by_dir
            .into_values()
            .map(|tracks| {
                let groups = grouping::group_dir(&tracks, &ctx);
                (tracks, groups)
            })
            .collect();
        report.read_time = t.elapsed();

        // 4. Write.
        let t = Instant::now();
        progress(Progress {
            phase: Phase::Writing,
            done: 0,
            total: 0,
        });
        let sigs = ArtSigs::new(&disk);
        let tx = self.conn.transaction()?;
        let mut w = Writer::new(&tx);
        for path in &gone {
            tx.execute("DELETE FROM tracks WHERE path = ?1", [path])?;
        }
        let mut touched_albums = HashSet::new();
        for (tracks, groups) in &grouped {
            for g in groups {
                let added_at = g.tracks.iter().map(|i| tracks[*i].mtime).max().unwrap_or(0);
                let album_id = w.album(g, added_at)?;
                let (variant_id, new) = w.variant(g, album_id, &sigs.get(&g.variant_dir))?;
                if new {
                    // A new copy of an album already here (a CD rip replacing
                    // MP3s, a hi-res download): it's recently added too. Tag
                    // edits to an existing copy don't count.
                    w.bump_added(album_id, added_at)?;
                }
                for i in &g.tracks {
                    w.track(&tracks[*i], variant_id)?;
                }
                w.update_variant_aggregates(variant_id)?;
                touched_albums.insert(album_id);
            }
        }
        report.albums_touched = touched_albums.len();
        let art_changed = mark_changed_art(&tx, &scope, &sigs)?;
        if report.changed() {
            collect_garbage(&tx)?;
            rebuild_search(&tx)?;
            crate::user_tags::rematch(&tx)?;
        }
        drop(w);
        tx.commit()?;
        report.write_time = t.elapsed();

        // 5. Artwork.
        let t = Instant::now();
        if report.changed() || art_changed > 0 {
            let (updated, missing) = self.update_artwork(progress)?;
            report.art_updated = updated;
            report.art_missing = missing;
        }
        report.art_time = t.elapsed();
        Ok(report)
    }

    /// Everything indexed at or under each scope path: path → (dir, mtime, size).
    fn indexed_tracks(&self, scope: &[String]) -> Result<HashMap<String, (String, i64, i64)>> {
        let mut out = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT path, dir, mtime, size FROM tracks
             WHERE dir = ?1 OR (dir >= ?2 AND dir < ?3)",
        )?;
        for s in scope {
            let (lo, hi) = subtree_bounds(s);
            let rows = stmt.query_map(params![s, lo, hi], |r| {
                Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
            })?;
            for row in rows {
                let (path, v) = row?;
                out.insert(path, v);
            }
        }
        Ok(out)
    }

    /// Remove everything indexed under `path` (used when a root is removed).
    pub(crate) fn purge_under(&mut self, path: &Path) -> Result<()> {
        let s = path.to_string_lossy();
        let (lo, hi) = subtree_bounds(&s);
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM tracks WHERE dir = ?1 OR (dir >= ?2 AND dir < ?3)",
            params![s, lo, hi],
        )?;
        collect_garbage(&tx)?;
        rebuild_search(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

fn walk(root: &Path, disk: &mut DiskScan) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let Some(dir_str) = dir.to_str().map(str::to_owned) else {
            disk.skipped_non_utf8 += 1;
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let is_audio = crate::is_audio(&path);
            let is_image = !is_audio && kyumus_art::is_image(&path);
            if !is_audio && !is_image {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            let size = meta.len() as i64;
            if is_image {
                disk.images.entry(dir_str.clone()).or_default().push((
                    name.to_string_lossy().into_owned(),
                    mtime,
                    size,
                ));
                continue;
            }
            let Some(path_str) = path.to_str().map(str::to_owned) else {
                disk.skipped_non_utf8 += 1;
                continue;
            };
            if size == 0 {
                disk.empty.push(path_str);
                continue;
            }
            disk.audio_dirs.insert(dir_str.clone());
            disk.files.push(FileEntry {
                path,
                path_str,
                dir: dir_str.clone(),
                mtime,
                size,
            });
        }
    }
}

/// Fingerprints of the image files belonging to each variant folder: images in
/// the folder itself plus any in its disc subfolders.
struct ArtSigs(HashMap<String, String>);

impl ArtSigs {
    fn new(disk: &DiskScan) -> Self {
        let mut members: HashMap<&str, Vec<&str>> = HashMap::new();
        for d in &disk.audio_dirs {
            let root = grouping::variant_root(d);
            let entry = members.entry(root).or_default();
            if d != root {
                entry.push(d);
            }
        }
        let sigs = members
            .into_iter()
            .map(|(root, subdirs)| {
                let mut lines: Vec<String> = Vec::new();
                for d in std::iter::once(root).chain(subdirs) {
                    for (name, mtime, size) in disk.images.get(d).into_iter().flatten() {
                        lines.push(format!("{d}/{name}:{mtime}:{size}"));
                    }
                }
                lines.sort();
                (
                    root.to_owned(),
                    format!("{:016x}", fnv1a(lines.join("\n").as_bytes())),
                )
            })
            .collect();
        Self(sigs)
    }

    fn get(&self, root: &str) -> String {
        self.0.get(root).cloned().unwrap_or_default()
    }
}

/// Flag albums whose folder images changed even though no audio file did.
fn mark_changed_art(tx: &Transaction, scope: &[String], sigs: &ArtSigs) -> Result<usize> {
    let mut changed = 0;
    let mut stmt = tx.prepare(
        "SELECT id, album_id, dir, art_sig FROM variants
         WHERE dir = ?1 OR (dir >= ?2 AND dir < ?3)",
    )?;
    let mut rows_to_fix = Vec::new();
    for s in scope {
        let (lo, hi) = subtree_bounds(s);
        let rows = stmt.query_map(params![s, lo, hi], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (id, album_id, dir, old) = row?;
            if let Some(new) = sigs.0.get(&dir)
                && *new != old
            {
                rows_to_fix.push((id, album_id, new.clone()));
            }
        }
    }
    for (id, album_id, sig) in rows_to_fix {
        tx.execute(
            "UPDATE variants SET art_sig = ?1 WHERE id = ?2",
            params![sig, id],
        )?;
        tx.execute("UPDATE albums SET art_dirty = 1 WHERE id = ?1", [album_id])?;
        changed += 1;
    }
    Ok(changed)
}

struct Writer<'a> {
    tx: &'a Transaction<'a>,
    artists: HashMap<String, i64>,
    genres: HashMap<String, i64>,
}

impl<'a> Writer<'a> {
    fn new(tx: &'a Transaction<'a>) -> Self {
        Self {
            tx,
            artists: HashMap::new(),
            genres: HashMap::new(),
        }
    }

    fn artist(&mut self, name: &str) -> Result<i64> {
        let key = normalize::key(name);
        if let Some(id) = self.artists.get(&key) {
            return Ok(*id);
        }
        let id = self
            .tx
            .prepare_cached(
                "INSERT INTO artists(key, name, sort_name) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET sort_name = excluded.sort_name RETURNING id",
            )?
            .query_row(params![key, name, normalize::sort_name(name)], |r| r.get(0))?;
        self.artists.insert(key, id);
        Ok(id)
    }

    fn genre(&mut self, name: &str) -> Result<i64> {
        let key = normalize::key(name);
        if let Some(id) = self.genres.get(&key) {
            return Ok(*id);
        }
        let id = self
            .tx
            .prepare_cached(
                "INSERT INTO genres(key, name) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET key = key RETURNING id",
            )?
            .query_row(params![key, name], |r| r.get(0))?;
        self.genres.insert(key, id);
        Ok(id)
    }

    fn album(&mut self, g: &AlbumGroup, added_at: i64) -> Result<i64> {
        let id: i64 = self
            .tx
            .prepare_cached(
                "INSERT INTO albums(key, title, artist_display, sort_title, sort_artist, year,
                                is_compilation, release_type, mb_release_id, added_at, art_dirty)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)
             ON CONFLICT(key) DO UPDATE SET
                title = excluded.title, artist_display = excluded.artist_display,
                sort_title = excluded.sort_title, sort_artist = excluded.sort_artist,
                year = COALESCE(excluded.year, year), is_compilation = excluded.is_compilation,
                release_type = COALESCE(excluded.release_type, release_type),
                mb_release_id = COALESCE(excluded.mb_release_id, mb_release_id),
                art_dirty = 1
             RETURNING id",
            )?
            .query_row(
                params![
                    g.key,
                    g.title,
                    g.artist_display,
                    normalize::sort_name(&g.title),
                    normalize::sort_name(&g.artist_display),
                    g.year,
                    g.is_compilation,
                    g.release_type,
                    g.mb_release_id,
                    added_at,
                ],
                |r| r.get(0),
            )?;
        self.tx
            .prepare_cached("DELETE FROM album_artists WHERE album_id = ?1")?
            .execute([id])?;
        for (pos, name) in g.artists.iter().enumerate() {
            let artist = self.artist(name)?;
            self.tx
                .prepare_cached("INSERT OR IGNORE INTO album_artists(album_id, artist_id, position) VALUES (?1, ?2, ?3)")?
                .execute(params![id, artist, pos as i64])?;
        }
        Ok(id)
    }

    /// Move an album's "added" time forward (never back).
    fn bump_added(&mut self, album_id: i64, added_at: i64) -> Result<()> {
        self.tx
            .prepare_cached("UPDATE albums SET added_at = MAX(added_at, ?2) WHERE id = ?1")?
            .execute(params![album_id, added_at])?;
        Ok(())
    }

    /// The variant's id, and whether it is new.
    fn variant(&mut self, g: &AlbumGroup, album_id: i64, art_sig: &str) -> Result<(i64, bool)> {
        let new = self
            .tx
            .prepare_cached("SELECT 1 FROM variants WHERE key = ?1")?
            .query_row([&g.variant_key], |_| Ok(()))
            .optional()?
            .is_none();
        let id = self
            .tx
            .prepare_cached(
                "INSERT INTO variants(key, album_id, dir, art_sig) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(key) DO UPDATE SET album_id = excluded.album_id, dir = excluded.dir,
                                            art_sig = excluded.art_sig
             RETURNING id",
            )?
            .query_row(
                params![g.variant_key, album_id, g.variant_dir, art_sig],
                |r| r.get(0),
            )?;
        Ok((id, new))
    }

    fn track(&mut self, t: &ScannedTrack, variant_id: i64) -> Result<i64> {
        let s = &t.stream;
        let artist_display = t.artists.join(", ");
        let genre_display = (!t.genres.is_empty()).then(|| t.genres.join(", "));
        let composer_display = (!t.composers.is_empty()).then(|| t.composers.join(", "));
        let id: i64 = self.tx.prepare_cached(
            "INSERT INTO tracks(path, dir, mtime, size, variant_id, title, artist_display, disc,
                                disc_total, track, track_total, year, duration_ms, codec, lossless,
                                sample_rate, bit_depth, channels, bitrate, work, movement,
                                genre_display, composer_display, tag_error, preemphasis)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                     ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)
             ON CONFLICT(path) DO UPDATE SET
                dir = excluded.dir, mtime = excluded.mtime, size = excluded.size,
                variant_id = excluded.variant_id, title = excluded.title,
                artist_display = excluded.artist_display, disc = excluded.disc,
                disc_total = excluded.disc_total, track = excluded.track,
                track_total = excluded.track_total, year = excluded.year,
                duration_ms = excluded.duration_ms, codec = excluded.codec,
                lossless = excluded.lossless, sample_rate = excluded.sample_rate,
                bit_depth = excluded.bit_depth, channels = excluded.channels,
                bitrate = excluded.bitrate, work = excluded.work, movement = excluded.movement,
                genre_display = excluded.genre_display,
                composer_display = excluded.composer_display, tag_error = excluded.tag_error,
                preemphasis = excluded.preemphasis
             RETURNING id",
        )?
        .query_row(
            params![
                t.path_str, t.dir, t.mtime, t.size, variant_id, t.title, artist_display, t.disc,
                t.disc_total, t.track, t.track_total, t.year, s.duration_ms as i64, s.codec,
                s.lossless, s.sample_rate, s.bit_depth, s.channels, s.bitrate, t.work, t.movement,
                genre_display, composer_display, t.error, t.preemphasis,
            ],
            |r| r.get(0),
        )?;

        self.tx
            .prepare_cached("DELETE FROM track_artists WHERE track_id = ?1")?
            .execute([id])?;
        for (role, names) in [(0, &t.artists), (1, &t.composers)] {
            for (pos, name) in names.iter().enumerate() {
                let artist = self.artist(name)?;
                self.tx
                    .prepare_cached(
                        "INSERT OR IGNORE INTO track_artists(track_id, artist_id, role, position)
                         VALUES (?1, ?2, ?3, ?4)",
                    )?
                    .execute(params![id, artist, role, pos as i64])?;
            }
        }
        self.tx
            .prepare_cached("DELETE FROM track_genres WHERE track_id = ?1")?
            .execute([id])?;
        for name in &t.genres {
            let genre = self.genre(name)?;
            self.tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO track_genres(track_id, genre_id) VALUES (?1, ?2)",
                )?
                .execute(params![id, genre])?;
        }
        Ok(id)
    }

    fn update_variant_aggregates(&mut self, variant_id: i64) -> Result<()> {
        self.tx
            .prepare_cached(
                "UPDATE variants SET
                    codec = (SELECT codec FROM tracks WHERE variant_id = variants.id
                             GROUP BY codec ORDER BY COUNT(*) DESC LIMIT 1),
                    lossless = COALESCE((SELECT MIN(lossless) FROM tracks WHERE variant_id = variants.id), 0),
                    max_sample_rate = (SELECT MAX(sample_rate) FROM tracks WHERE variant_id = variants.id),
                    max_bit_depth = (SELECT MAX(bit_depth) FROM tracks WHERE variant_id = variants.id)
                 WHERE id = ?1",
            )?
            .execute([variant_id])?;
        Ok(())
    }
}

fn collect_garbage(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "DELETE FROM variants WHERE NOT EXISTS (SELECT 1 FROM tracks WHERE variant_id = variants.id);
         DELETE FROM albums WHERE NOT EXISTS (SELECT 1 FROM variants WHERE album_id = albums.id);
         DELETE FROM artists
          WHERE NOT EXISTS (SELECT 1 FROM album_artists WHERE artist_id = artists.id)
            AND NOT EXISTS (SELECT 1 FROM track_artists WHERE artist_id = artists.id);
         DELETE FROM genres WHERE NOT EXISTS (SELECT 1 FROM track_genres WHERE genre_id = genres.id);
         DELETE FROM artwork WHERE NOT EXISTS (SELECT 1 FROM albums WHERE art_id = artwork.id);",
    )?;
    tx.execute_batch(crate::schema::REFRESH_ALBUM_AGGREGATES)?;
    Ok(())
}

fn rebuild_search(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "DELETE FROM search;
         INSERT INTO search(kind, ref_id, text)
              SELECT 'album', id, title || ' ' || artist_display FROM albums;
         INSERT INTO search(kind, ref_id, text)
              SELECT 'artist', id, name FROM artists;
         INSERT INTO search(kind, ref_id, text)
              SELECT 'track', t.id, t.title || ' ' || t.artist_display || ' ' || a.title
                FROM tracks t
                JOIN variants v ON v.id = t.variant_id
                JOIN albums a ON a.id = v.album_id;",
    )?;
    Ok(())
}
