//! Read-side queries over the library index.

use std::fmt;
use std::path::PathBuf;

use kyumus_art::Palette;
use rusqlite::{OptionalExtension, Row, params};

use crate::{Library, Result};

/// The audio quality of a track or variant.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Quality {
    pub codec: String,
    pub lossless: bool,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
}

impl Quality {
    /// More than CD quality: lossless above 16-bit or above 48 kHz.
    /// 64 for DSD64 (2.8224 MHz), 128 for DSD128, …
    pub fn dsd_multiple(&self) -> Option<u32> {
        (self.codec == "DSD")
            .then(|| self.sample_rate.map(|r| (r + 22_050) / 44_100))
            .flatten()
            .filter(|n| *n > 0)
    }

    pub fn is_hi_res(&self) -> bool {
        self.lossless
            && (self.bit_depth.unwrap_or(0) > 16 || self.sample_rate.unwrap_or(0) > 48_000)
    }
}

impl Quality {
    /// The short form for badges: `24/96`, `16/44.1`, `DSD64`, or the
    /// codec for lossy files.
    pub fn short(&self) -> String {
        if let Some(n) = self.dsd_multiple() {
            return format!("DSD{n}");
        }
        match (self.lossless, self.bit_depth, self.sample_rate) {
            (true, Some(b), Some(r)) => format!("{b}/{}", khz(r)),
            _ => self.codec.clone(),
        }
    }
}

impl fmt::Display for Quality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(n) = self.dsd_multiple() {
            return write!(f, "DSD{n}");
        }
        write!(f, "{}", self.codec)?;
        match (self.lossless, self.bit_depth, self.sample_rate) {
            (true, Some(b), Some(r)) => write!(f, " {b}/{}", khz(r)),
            (_, _, Some(r)) => write!(f, " {} kHz", khz(r)),
            _ => Ok(()),
        }
    }
}

fn khz(rate: u32) -> String {
    let k = rate as f64 / 1000.0;
    if k.fract() == 0.0 {
        format!("{k:.0}")
    } else {
        format!("{k}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtRef {
    pub hash: String,
    pub palette: Palette,
}

#[derive(Debug, Clone)]
pub struct AlbumSummary {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub year: Option<i32>,
    pub is_compilation: bool,
    pub tracks: u32,
    pub variants: u32,
    /// The best quality among the album's variants.
    pub best: Quality,
    pub art: Option<ArtRef>,
}

#[derive(Debug, Clone)]
pub struct TrackRow {
    pub id: i64,
    pub path: PathBuf,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub title: String,
    pub artist: String,
    pub composer: Option<String>,
    pub duration_ms: u64,
    pub quality: Quality,
    /// Mastered with pre-emphasis (tagged `PREEMPHASIS=1`).
    pub preemphasis: bool,
    /// The WORK and MOVEMENT tags, as read.
    pub work: Option<String>,
    pub movement: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VariantDetail {
    pub id: i64,
    pub dir: PathBuf,
    pub quality: Quality,
    pub tracks: Vec<TrackRow>,
}

#[derive(Debug, Clone)]
pub struct AlbumDetail {
    pub summary: AlbumSummary,
    /// Credited album artists as (artist ID, name), in credit order. Empty
    /// for compilations.
    pub artists: Vec<(i64, String)>,
    pub genres: Vec<String>,
    pub release_type: Option<String>,
    /// Best variant first.
    pub variants: Vec<VariantDetail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumSort {
    Artist,
    Title,
    Year,
    RecentlyAdded,
    /// Its tracks' plays added up, most first.
    MostPlayed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Artist,
    Album,
    Track,
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub kind: SearchKind,
    pub id: i64,
    pub label: String,
    pub detail: String,
    /// The album to open: the album itself, or a track's album.
    pub album_id: Option<i64>,
    /// The album's cover, or an artist's newest cover.
    pub art: Option<ArtRef>,
    /// Tracks only: length and format, as other track lists show them.
    pub duration_ms: Option<u64>,
    pub quality: Option<Quality>,
}

#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub tracks: u64,
    pub albums: u64,
    pub variants: u64,
    pub artists: u64,
    pub composers: u64,
    pub genres: u64,
    /// Personal tags.
    pub user_tags: u64,
    pub compilations: u64,
    pub hi_res_albums: u64,
    pub albums_without_art: u64,
    pub tag_errors: u64,
    pub duration_ms: u64,
    pub bytes: u64,
    /// (codec, tracks), most common first.
    pub codecs: Vec<(String, u64)>,
}

pub(crate) const ALBUM_SUMMARY_SQL: &str = "
    SELECT a.id, a.title, a.artist_display, a.year, a.is_compilation,
           a.track_count, a.variant_count,
           best.codec, best.lossless, best.max_sample_rate, best.max_bit_depth,
           art.hash, art.palette
      FROM albums a
      JOIN variants best ON best.id = a.best_variant_id
      LEFT JOIN artwork art ON art.id = a.art_id";

pub(crate) fn art_ref(hash: Option<String>, palette: Option<String>) -> Option<ArtRef> {
    hash.map(|hash| ArtRef {
        hash,
        palette: Palette::parse(palette.as_deref().unwrap_or("")),
    })
}

/// `hash U+001F palette`, as packed by a scalar subquery.
fn packed_art(packed: Option<String>) -> Option<ArtRef> {
    let packed = packed?;
    let (hash, palette) = packed.split_once('\u{1f}')?;
    art_ref(Some(hash.to_owned()), Some(palette.to_owned()))
}

pub(crate) fn album_summary(r: &Row) -> rusqlite::Result<AlbumSummary> {
    let hash: Option<String> = r.get(11)?;
    let palette: Option<String> = r.get(12)?;
    Ok(AlbumSummary {
        id: r.get(0)?,
        title: r.get(1)?,
        artist: r.get(2)?,
        year: r.get(3)?,
        is_compilation: r.get(4)?,
        tracks: r.get(5)?,
        variants: r.get(6)?,
        best: Quality {
            codec: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
            lossless: r.get(8)?,
            sample_rate: r.get(9)?,
            bit_depth: r.get(10)?,
        },
        art: hash.map(|hash| ArtRef {
            hash,
            palette: Palette::parse(palette.as_deref().unwrap_or("")),
        }),
    })
}

impl Library {
    pub fn albums(&self, sort: AlbumSort, limit: u32, offset: u32) -> Result<Vec<AlbumSummary>> {
        let order = match sort {
            AlbumSort::Artist => "a.sort_artist, a.year, a.sort_title",
            AlbumSort::Title => "a.sort_title, a.sort_artist",
            AlbumSort::Year => "a.year IS NULL, a.year DESC, a.sort_artist, a.sort_title",
            AlbumSort::RecentlyAdded => "a.added_at DESC, a.sort_artist, a.sort_title",
            AlbumSort::MostPlayed => {
                "(SELECT COUNT(*) FROM play_events p JOIN tracks t2 ON t2.path = p.path
                   JOIN variants v2 ON v2.id = t2.variant_id WHERE v2.album_id = a.id) DESC,
                 a.sort_artist, a.sort_title"
            }
        };
        let sql = format!("{ALBUM_SUMMARY_SQL} ORDER BY {order} LIMIT ?1 OFFSET ?2");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![limit, offset], album_summary)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn album_count(&self) -> Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM albums", [], |r| r.get::<_, i64>(0))?
            as u64)
    }

    pub fn album(&self, id: i64) -> Result<Option<AlbumDetail>> {
        let sql = format!("{ALBUM_SUMMARY_SQL} WHERE a.id = ?1");
        let Some(summary) = self.conn.query_row(&sql, [id], album_summary).optional()? else {
            return Ok(None);
        };
        let release_type: Option<String> =
            self.conn
                .query_row("SELECT release_type FROM albums WHERE id = ?1", [id], |r| {
                    r.get(0)
                })?;
        let genres = self
            .conn
            .prepare_cached(
                "SELECT g.name FROM genres g
                  WHERE g.id IN (SELECT tg.genre_id FROM track_genres tg
                                   JOIN tracks t ON t.id = tg.track_id
                                   JOIN variants v ON v.id = t.variant_id
                                  WHERE v.album_id = ?1)
                  ORDER BY g.name",
            )?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;

        let mut variants: Vec<VariantDetail> = self
            .conn
            .prepare_cached(
                "SELECT id, dir, codec, lossless, max_sample_rate, max_bit_depth FROM variants
                  WHERE album_id = ?1
                  ORDER BY lossless DESC, max_bit_depth DESC, max_sample_rate DESC",
            )?
            .query_map([id], |r| {
                Ok(VariantDetail {
                    id: r.get(0)?,
                    dir: PathBuf::from(r.get::<_, String>(1)?),
                    quality: Quality {
                        codec: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        lossless: r.get(3)?,
                        sample_rate: r.get(4)?,
                        bit_depth: r.get(5)?,
                    },
                    tracks: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut stmt = self.conn.prepare_cached(
            "SELECT id, path, disc, track, title, artist_display, composer_display, duration_ms,
                    codec, lossless, sample_rate, bit_depth, preemphasis, work, movement
               FROM tracks WHERE variant_id = ?1
              ORDER BY COALESCE(disc, 1), track IS NULL, track, path",
        )?;
        for v in &mut variants {
            v.tracks = stmt
                .query_map([v.id], |r| {
                    Ok(TrackRow {
                        id: r.get(0)?,
                        path: PathBuf::from(r.get::<_, String>(1)?),
                        disc: r.get(2)?,
                        track: r.get(3)?,
                        title: r.get(4)?,
                        artist: r.get(5)?,
                        composer: r.get(6)?,
                        duration_ms: r.get::<_, i64>(7)? as u64,
                        quality: Quality {
                            codec: r.get(8)?,
                            lossless: r.get(9)?,
                            sample_rate: r.get(10)?,
                            bit_depth: r.get(11)?,
                        },
                        preemphasis: r.get(12)?,
                        work: r.get(13)?,
                        movement: r.get(14)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
        }
        let artists = self
            .conn
            .prepare_cached(
                "SELECT ar.id, ar.name FROM album_artists aa JOIN artists ar ON ar.id = aa.artist_id
                  WHERE aa.album_id = ?1 ORDER BY aa.position",
            )?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(AlbumDetail {
            summary,
            artists,
            genres,
            release_type,
            variants,
        }))
    }

    /// Prefix search over artists, albums and tracks. Every word must match.
    pub fn search(&self, query: &str, limit_per_kind: u32) -> Result<Vec<SearchHit>> {
        let fts: Vec<String> = query
            .split_whitespace()
            .map(|w| {
                w.chars()
                    .filter(|c| c.is_alphanumeric())
                    .collect::<String>()
            })
            .filter(|w| !w.is_empty())
            .map(|w| format!("\"{w}\"*"))
            .collect();
        if fts.is_empty() {
            return Ok(Vec::new());
        }
        let fts = fts.join(" ");
        let mut out = Vec::new();

        let mut artists = self.conn.prepare_cached(
            "SELECT ar.id, ar.name,
                    (SELECT COUNT(*) FROM album_artists aa WHERE aa.artist_id = ar.id),
                    (SELECT COUNT(DISTINCT v.album_id) FROM track_artists ta
                       JOIN tracks t ON t.id = ta.track_id JOIN variants v ON v.id = t.variant_id
                      WHERE ta.artist_id = ar.id),
                    COALESCE(
                      (SELECT art.hash || char(31) || art.palette
                         FROM album_artists aa JOIN albums a2 ON a2.id = aa.album_id
                         JOIN artwork art ON art.id = a2.art_id
                        WHERE aa.artist_id = ar.id
                        ORDER BY a2.year IS NULL, a2.year DESC LIMIT 1),
                      (SELECT art.hash || char(31) || art.palette
                         FROM track_artists ta JOIN tracks t ON t.id = ta.track_id
                         JOIN variants v ON v.id = t.variant_id
                         JOIN albums a2 ON a2.id = v.album_id
                         JOIN artwork art ON art.id = a2.art_id
                        WHERE ta.artist_id = ar.id LIMIT 1))
               FROM search s JOIN artists ar ON ar.id = s.ref_id
              WHERE search MATCH ?1 AND s.kind = 'artist'
              ORDER BY rank LIMIT ?2",
        )?;
        for row in artists.query_map(params![fts, limit_per_kind], |r| {
            let albums: u32 = r.get(2)?;
            let appears: u32 = r.get(3)?;
            Ok(SearchHit {
                kind: SearchKind::Artist,
                id: r.get(0)?,
                label: r.get(1)?,
                detail: if albums > 0 || appears == 0 {
                    format!("{albums} album{}", if albums == 1 { "" } else { "s" })
                } else {
                    format!("appears on {appears}")
                },
                album_id: None,
                art: packed_art(r.get(4)?),
                duration_ms: None,
                quality: None,
            })
        })? {
            out.push(row?);
        }

        let mut albums = self.conn.prepare_cached(
            "SELECT a.id, a.title, a.artist_display, a.year, art.hash, art.palette
               FROM search s JOIN albums a ON a.id = s.ref_id
               LEFT JOIN artwork art ON art.id = a.art_id
              WHERE search MATCH ?1 AND s.kind = 'album'
              ORDER BY rank LIMIT ?2",
        )?;
        for row in albums.query_map(params![fts, limit_per_kind], |r| {
            let year: Option<i32> = r.get(3)?;
            let artist: String = r.get(2)?;
            Ok(SearchHit {
                kind: SearchKind::Album,
                id: r.get(0)?,
                label: r.get(1)?,
                detail: year.map_or(artist.clone(), |y| format!("{artist} · {y}")),
                album_id: Some(r.get(0)?),
                art: art_ref(r.get(4)?, r.get(5)?),
                duration_ms: None,
                quality: None,
            })
        })? {
            out.push(row?);
        }

        // One hit per (title, album) even when several variants hold the track.
        let mut tracks = self.conn.prepare_cached(
            "SELECT MIN(t.id), t.title, t.artist_display, a.title, a.id, art.hash, art.palette,
                    t.duration_ms, t.codec, t.lossless, t.sample_rate, t.bit_depth
               FROM search s
               JOIN tracks t ON t.id = s.ref_id
               JOIN variants v ON v.id = t.variant_id
               JOIN albums a ON a.id = v.album_id
               LEFT JOIN artwork art ON art.id = a.art_id
              WHERE search MATCH ?1 AND s.kind = 'track'
              GROUP BY lower(t.title), a.id
              ORDER BY MIN(rank) LIMIT ?2",
        )?;
        for row in tracks.query_map(params![fts, limit_per_kind], |r| {
            Ok(SearchHit {
                kind: SearchKind::Track,
                id: r.get(0)?,
                label: r.get(1)?,
                detail: format!("{} · {}", r.get::<_, String>(2)?, r.get::<_, String>(3)?),
                album_id: Some(r.get(4)?),
                art: art_ref(r.get(5)?, r.get(6)?),
                // From the MIN(t.id) row: SQLite takes bare columns from it.
                duration_ms: r.get::<_, Option<i64>>(7)?.map(|d| d as u64),
                quality: Some(Quality {
                    codec: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
                    lossless: r.get(9)?,
                    sample_rate: r.get(10)?,
                    bit_depth: r.get(11)?,
                }),
            })
        })? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn stats(&self) -> Result<Stats> {
        let one = |sql: &str| -> Result<u64> {
            Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as u64)
        };
        let codecs = self
            .conn
            .prepare("SELECT codec, COUNT(*) FROM tracks GROUP BY codec ORDER BY COUNT(*) DESC")?
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Stats {
            tracks: one("SELECT COUNT(*) FROM tracks")?,
            albums: one("SELECT COUNT(*) FROM albums")?,
            variants: one("SELECT COUNT(*) FROM variants")?,
            artists: one("SELECT COUNT(DISTINCT artist_id) FROM album_artists")?,
            composers: one("SELECT COUNT(DISTINCT artist_id) FROM track_artists WHERE role = 1")?,
            genres: one("SELECT COUNT(*) FROM genres")?,
            user_tags: one("SELECT COUNT(*) FROM user_tags")?,
            compilations: one("SELECT COUNT(*) FROM albums WHERE is_compilation")?,
            hi_res_albums: one("SELECT COUNT(DISTINCT album_id) FROM variants
                  WHERE lossless AND (max_bit_depth > 16 OR max_sample_rate > 48000)")?,
            albums_without_art: one("SELECT COUNT(*) FROM albums WHERE art_id IS NULL")?,
            tag_errors: one("SELECT COUNT(*) FROM tracks WHERE tag_error IS NOT NULL")?,
            duration_ms: one("SELECT COALESCE(SUM(duration_ms), 0) FROM tracks")?,
            bytes: one("SELECT COALESCE(SUM(size), 0) FROM tracks")?,
            codecs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_labels() {
        let q = |codec: &str, lossless, rate, depth| Quality {
            codec: codec.into(),
            lossless,
            sample_rate: Some(rate),
            bit_depth: depth,
        };
        assert_eq!(q("FLAC", true, 96_000, Some(24)).to_string(), "FLAC 24/96");
        assert_eq!(
            q("FLAC", true, 44_100, Some(16)).to_string(),
            "FLAC 16/44.1"
        );
        assert_eq!(q("MP3", false, 44_100, None).to_string(), "MP3 44.1 kHz");
        assert!(q("FLAC", true, 44_100, Some(24)).is_hi_res());
        assert!(!q("FLAC", true, 48_000, Some(16)).is_hi_res());
    }
}
