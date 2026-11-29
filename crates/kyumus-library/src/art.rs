//! Choosing and caching each album's cover.
//!
//! For every album flagged `art_dirty`, candidates are tried best variant
//! first (lossless, then bit depth, then sample rate). Within a variant the
//! order is: folder image in the variant folder, folder image in a disc
//! subfolder, then art embedded in the first track. The first candidate that
//! decodes wins.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use kyumus_art::{CachedArt, CoverSource, Palette};
use rayon::prelude::*;
use rusqlite::params;

use crate::scan::{Phase, Progress};
use crate::{Library, Result};

struct Job {
    album_id: i64,
    candidates: Vec<CoverSource>,
}

impl Library {
    /// Returns (albums given art, albums with none found).
    pub(crate) fn update_artwork(
        &mut self,
        progress: &(dyn Fn(Progress) + Sync),
    ) -> Result<(usize, usize)> {
        let jobs = self.art_jobs()?;
        let known: HashMap<String, Palette> = {
            let mut stmt = self.conn.prepare("SELECT source, palette FROM artwork")?;
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Palette::parse(&r.get::<_, String>(1)?),
                ))
            })?
            .collect::<rusqlite::Result<_>>()?
        };

        let total = jobs.len();
        let done = AtomicUsize::new(0);
        let cache = &self.art;
        let results: Vec<(i64, Option<(CoverSource, CachedArt)>)> = jobs
            .into_par_iter()
            .map(|job| {
                let found = job.candidates.into_iter().find_map(|source| {
                    let art = cache.store(&source, known.get(&source.descriptor())).ok()?;
                    Some((source, art))
                });
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_multiple_of(32) || n == total {
                    progress(Progress {
                        phase: Phase::Artwork,
                        done: n,
                        total,
                    });
                }
                (job.album_id, found)
            })
            .collect();

        let tx = self.conn.transaction()?;
        let (mut updated, mut missing) = (0, 0);
        for (album_id, found) in results {
            let art_id: Option<i64> = match found {
                Some((source, art)) => {
                    updated += 1;
                    Some(
                        tx.prepare_cached(
                            "INSERT INTO artwork(source, hash, palette) VALUES (?1, ?2, ?3)
                             ON CONFLICT(source) DO UPDATE SET hash = excluded.hash, palette = excluded.palette
                             RETURNING id",
                        )?
                        .query_row(params![source.descriptor(), art.hash, art.palette.to_string()], |r| r.get(0))?,
                    )
                }
                None => {
                    missing += 1;
                    None
                }
            };
            tx.prepare_cached("UPDATE albums SET art_id = ?1, art_dirty = 0 WHERE id = ?2")?
                .execute(params![art_id, album_id])?;
        }
        tx.execute(
            "DELETE FROM artwork WHERE NOT EXISTS (SELECT 1 FROM albums WHERE art_id = artwork.id)",
            [],
        )?;
        tx.commit()?;
        Ok((updated, missing))
    }

    fn art_jobs(&self) -> Result<Vec<Job>> {
        let mut variants = self.conn.prepare(
            "SELECT v.album_id, v.id, v.dir,
                    (SELECT path FROM tracks WHERE variant_id = v.id
                      ORDER BY disc IS NULL, disc, track IS NULL, track, path LIMIT 1)
               FROM variants v JOIN albums a ON a.id = v.album_id
              WHERE a.art_dirty = 1
              ORDER BY v.album_id, v.lossless DESC, v.max_bit_depth DESC, v.max_sample_rate DESC",
        )?;
        let mut track_dirs = self
            .conn
            .prepare("SELECT DISTINCT dir FROM tracks WHERE variant_id = ?1 ORDER BY dir")?;

        let mut jobs: Vec<Job> = Vec::new();
        let rows = variants.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            let (album_id, variant_id, dir, first_track) = row?;
            if jobs.last().is_none_or(|j| j.album_id != album_id) {
                jobs.push(Job {
                    album_id,
                    candidates: Vec::new(),
                });
            }
            let job = jobs.last_mut().expect("just pushed");
            let mut push = |s: CoverSource| {
                if !job.candidates.contains(&s) {
                    job.candidates.push(s);
                }
            };
            if let Some(img) = kyumus_art::folder_image(Path::new(&dir)) {
                push(CoverSource::File(img));
            }
            let dirs = track_dirs
                .query_map([variant_id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for d in dirs.iter().filter(|d| **d != dir) {
                if let Some(img) = kyumus_art::folder_image(Path::new(d)) {
                    push(CoverSource::File(img));
                }
            }
            if let Some(t) = first_track {
                push(CoverSource::Embedded(PathBuf::from(t)));
            }
        }
        Ok(jobs)
    }
}
