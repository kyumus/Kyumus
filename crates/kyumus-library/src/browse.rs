//! Browse queries for the app: album lists by scope and format, artists,
//! composers and their works, genres, and the flat track list.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, params};

use crate::query::{ALBUM_SUMMARY_SQL, album_summary, art_ref};
use crate::{AlbumSort, AlbumSummary, ArtRef, Library, Quality, Result};

/// Filter on an album's best variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormatFilter {
    #[default]
    All,
    /// Lossless above 16-bit or above 48 kHz.
    HiRes,
    /// Lossless at 16-bit, 48 kHz or below.
    Cd,
    Lossy,
}

/// Which albums a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlbumScope {
    #[default]
    All,
    /// Albums credited to the artist.
    Artist(i64),
    /// Albums the artist performs on without being the album artist.
    AppearsOn(i64),
    /// Albums with at least one track by the composer.
    Composer(i64),
    Genre(i64),
    /// Albums with the personal tag.
    UserTag(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlbumQuery {
    pub sort: AlbumSort,
    pub filter: FormatFilter,
    pub scope: AlbumScope,
}

impl Default for AlbumQuery {
    fn default() -> Self {
        Self {
            sort: AlbumSort::Artist,
            filter: FormatFilter::All,
            scope: AlbumScope::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistRole {
    /// Album artists.
    AlbumArtist,
    Composer,
}

#[derive(Debug, Clone)]
pub struct ArtistSummary {
    pub id: i64,
    pub name: String,
    /// Albums credited (album artists) or containing their works (composers).
    pub albums: u32,
    /// Cover of their most recent album with art.
    pub art: Option<ArtRef>,
}

#[derive(Debug, Clone)]
pub struct ArtistInfo {
    pub id: i64,
    pub name: String,
    pub albums: u32,
    pub appears_on: u32,
    /// Distinct works composed, counted as in [`Library::works`].
    pub composed_tracks: u32,
}

#[derive(Debug, Clone)]
pub struct GenreSummary {
    pub id: i64,
    pub name: String,
    pub albums: u32,
    pub art: Option<ArtRef>,
}

/// One album holding a recording of a work.
#[derive(Debug, Clone)]
pub struct WorkRecording {
    pub album_id: i64,
    pub album: String,
    pub artist: String,
    pub year: Option<i32>,
    pub art: Option<ArtRef>,
    /// Tracks of the work on this album (movements).
    pub tracks: u32,
}

/// A composition, gathered across every album that records it.
#[derive(Debug, Clone)]
pub struct Work {
    pub title: String,
    /// A work in parts (a WORK tag, or `Work: Movement` titles), as opposed
    /// to a song whose versions were gathered together.
    pub multi_part: bool,
    pub recordings: Vec<WorkRecording>,
}

/// A row of the flat track list: tracks of each album's best variant.
#[derive(Debug, Clone)]
pub struct TrackListRow {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album_id: i64,
    pub album: String,
    pub album_artist: String,
    pub year: Option<i32>,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub duration_ms: u64,
    pub quality: Quality,
    /// Mastered with pre-emphasis (tagged `PREEMPHASIS=1`).
    pub preemphasis: bool,
}

/// Everything the player shows about a queued track.
#[derive(Debug, Clone)]
pub struct QueueTrack {
    pub id: i64,
    pub path: std::path::PathBuf,
    pub title: String,
    pub artist: String,
    pub composer: Option<String>,
    pub album_id: i64,
    pub album: String,
    pub album_artist: String,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub duration_ms: u64,
    pub quality: Quality,
    pub art: Option<ArtRef>,
}

/// The work a track belongs to: its WORK tag, else the title up to the first
/// `: ` (`Symphony No. 5 in C minor, Op. 67: I. Allegro con brio`), else the
/// whole title.
pub fn work_title(work_tag: Option<&str>, title: &str) -> String {
    if let Some(w) = work_tag.map(str::trim).filter(|w| !w.is_empty()) {
        return w.to_owned();
    }
    let head = match title.split_once(": ") {
        Some((head, _)) if !head.trim().is_empty() => head,
        _ => title,
    };
    strip_version(head).to_owned()
}

/// How an album's track list groups into works: for each track, the work
/// it sits under, or `None` to stand alone.
///
/// Consecutive tracks of one work form a group when there are at least two
/// of them. A WORK tag always counts; a title of the form `Work: Movement`
/// counts only when `titles_name_works` (classical albums), so pop titles
/// such as `Song: Remix` stay alone.
pub fn work_groups(tracks: &[crate::TrackRow], titles_name_works: bool) -> Vec<Option<String>> {
    let named: Vec<Option<String>> = tracks
        .iter()
        .map(|t| {
            let tagged = t.work.as_deref().is_some_and(|w| !w.trim().is_empty());
            let titled = titles_name_works && t.title.contains(": ");
            (tagged || titled).then(|| work_title(t.work.as_deref(), &t.title))
        })
        .collect();
    let key = |w: &Option<String>| w.as_deref().map(crate::normalize::key);
    let mut out = vec![None; tracks.len()];
    let mut i = 0;
    while i < named.len() {
        let mut j = i + 1;
        while j < named.len() && named[i].is_some() && key(&named[j]) == key(&named[i]) {
            j += 1;
        }
        if j - i >= 2 {
            for o in &mut out[i..j] {
                o.clone_from(&named[i]);
            }
        }
        i = j;
    }
    out
}

/// A track's name inside its work's group: its MOVEMENT tag, else the
/// title after the work's name (`Symphony No. 5: I. Allegro` → `I. Allegro`),
/// else the whole title.
pub fn movement_title(t: &crate::TrackRow, work: &str) -> String {
    if let Some(m) = t
        .movement
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        return m.to_owned();
    }
    match t.title.split_once(": ") {
        Some((head, rest))
            if !rest.trim().is_empty()
                && crate::normalize::key(&work_title(None, head))
                    == crate::normalize::key(work) =>
        {
            rest.trim().to_owned()
        }
        _ => t.title.clone(),
    }
}

/// `Yesterday [Take 1]`, `Imagine (Ultimate Mix)`, `Help! - Remastered 2009`
/// → the song itself.
fn strip_version(title: &str) -> &str {
    const VERSION_WORDS: [&str; 12] = [
        "remaster", "mix", "version", "live", "mono", "stereo", "edit", "take", "demo", "mono",
        "acoustic", "session",
    ];
    let mut t = title.trim();
    loop {
        let before = t;
        if let Some(open) = t
            .strip_suffix(')')
            .and_then(|s| s.rfind('('))
            .or_else(|| t.strip_suffix(']').and_then(|s| s.rfind('[')))
            && open > 0
        {
            t = t[..open].trim_end();
        }
        if let Some((head, tail)) = t.rsplit_once(" - ") {
            let tail = tail.to_lowercase();
            if !head.trim().is_empty() && VERSION_WORDS.iter().any(|w| tail.contains(w)) {
                t = head.trim_end();
            }
        }
        if t == before {
            return t;
        }
    }
}

const BEST_IS_HI_RES: &str =
    "best.lossless AND (best.max_bit_depth > 16 OR best.max_sample_rate > 48000)";

/// A CTE prefix defining `o(owner, n, hash, palette)`: for each owner (an
/// artist or genre), how many albums it has and its newest album's cover.
/// `pairs` must select `(owner, album)` rows. One pass, no per-owner
/// subqueries, which matters at 100k tracks.
pub(crate) fn owners_with_art(pairs: &str) -> String {
    format!(
        "WITH p AS (SELECT DISTINCT owner, album FROM ({pairs})),
              counts AS (SELECT owner, COUNT(*) AS n FROM p GROUP BY owner),
              ranked AS (
                SELECT p.owner, art.hash, art.palette,
                       ROW_NUMBER() OVER (PARTITION BY p.owner
                           ORDER BY a.year IS NULL, a.year DESC, a.id) AS rn
                  FROM p JOIN albums a ON a.id = p.album
                  JOIN artwork art ON art.id = a.art_id),
              o AS (SELECT counts.owner, counts.n, r.hash, r.palette FROM counts
                      LEFT JOIN ranked r ON r.owner = counts.owner AND r.rn = 1)"
    )
}

impl Library {
    /// Every album matching `q`. Lists are small enough (a 100k-track library
    /// has ~8k albums) to load whole; the UI pages covers, not rows.
    pub fn album_list(&self, q: &AlbumQuery) -> Result<Vec<AlbumSummary>> {
        let mut conds: Vec<String> = Vec::new();
        match q.filter {
            FormatFilter::All => {}
            FormatFilter::HiRes => conds.push(BEST_IS_HI_RES.into()),
            FormatFilter::Cd => conds.push(format!("best.lossless AND NOT ({BEST_IS_HI_RES})")),
            FormatFilter::Lossy => conds.push("NOT best.lossless".into()),
        }
        let scope_id = match q.scope {
            AlbumScope::All => None,
            AlbumScope::Artist(id) => {
                conds.push(
                    "a.id IN (SELECT album_id FROM album_artists WHERE artist_id = ?1)".into(),
                );
                Some(id)
            }
            AlbumScope::AppearsOn(id) => {
                conds.push(
                    "a.id IN (SELECT v.album_id FROM track_artists ta
                                JOIN tracks t ON t.id = ta.track_id
                                JOIN variants v ON v.id = t.variant_id
                               WHERE ta.artist_id = ?1 AND ta.role = 0)
                     AND a.id NOT IN (SELECT album_id FROM album_artists WHERE artist_id = ?1)"
                        .into(),
                );
                Some(id)
            }
            AlbumScope::Composer(id) => {
                conds.push(
                    "a.id IN (SELECT v.album_id FROM track_artists ta
                                JOIN tracks t ON t.id = ta.track_id
                                JOIN variants v ON v.id = t.variant_id
                               WHERE ta.artist_id = ?1 AND ta.role = 1)"
                        .into(),
                );
                Some(id)
            }
            AlbumScope::UserTag(id) => {
                conds.push(
                    "a.id IN (SELECT v.album_id FROM variants v
                                JOIN user_tag_dirs d ON d.dir = v.dir
                               WHERE d.tag_id = ?1)"
                        .into(),
                );
                Some(id)
            }
            AlbumScope::Genre(id) => {
                conds.push(
                    "a.id IN (SELECT v.album_id FROM track_genres tg
                                JOIN tracks t ON t.id = tg.track_id
                                JOIN variants v ON v.id = t.variant_id
                               WHERE tg.genre_id = ?1)"
                        .into(),
                );
                Some(id)
            }
        };
        let order = match q.sort {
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
        let filter = if conds.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conds.join(" AND "))
        };
        let sql = format!("{ALBUM_SUMMARY_SQL}{filter} ORDER BY {order}");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = match scope_id {
            Some(id) => stmt.query_map([id], album_summary)?,
            None => stmt.query_map([], album_summary)?,
        };
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn artists(&self, role: ArtistRole) -> Result<Vec<ArtistSummary>> {
        let sql = match role {
            ArtistRole::AlbumArtist => {
                owners_with_art("SELECT artist_id AS owner, album_id AS album FROM album_artists")
            }
            ArtistRole::Composer => owners_with_art(
                "SELECT ta.artist_id AS owner, v.album_id AS album
                   FROM track_artists ta
                   JOIN tracks t ON t.id = ta.track_id
                   JOIN variants v ON v.id = t.variant_id
                  WHERE ta.role = 1",
            ),
        } + " SELECT ar.id, ar.name, o.n, o.hash, o.palette
                FROM o JOIN artists ar ON ar.id = o.owner ORDER BY ar.sort_name";
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok(ArtistSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                albums: r.get(2)?,
                art: art_ref(r.get(3)?, r.get(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn artist(&self, id: i64) -> Result<Option<ArtistInfo>> {
        let Some(name) = self
            .conn
            .query_row("SELECT name FROM artists WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        else {
            return Ok(None);
        };
        let albums: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM album_artists WHERE artist_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        let appears_on: u32 = self.conn.query_row(
            "SELECT COUNT(DISTINCT v.album_id) FROM track_artists ta
               JOIN tracks t ON t.id = ta.track_id
               JOIN variants v ON v.id = t.variant_id
              WHERE ta.artist_id = ?1 AND ta.role = 0
                AND v.album_id NOT IN (SELECT album_id FROM album_artists WHERE artist_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        let composed: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM track_artists WHERE artist_id = ?1 AND role = 1",
            [id],
            |r| r.get(0),
        )?;
        Ok(Some(ArtistInfo {
            id,
            name,
            albums,
            appears_on,
            composed_tracks: composed,
        }))
    }

    pub fn genres(&self) -> Result<Vec<GenreSummary>> {
        let sql = owners_with_art(
            "SELECT tg.genre_id AS owner, v.album_id AS album
               FROM track_genres tg
               JOIN tracks t ON t.id = tg.track_id
               JOIN variants v ON v.id = t.variant_id",
        ) + " SELECT g.id, g.name, o.n, o.hash, o.palette
                FROM o JOIN genres g ON g.id = o.owner ORDER BY lower(g.name)";
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok(GenreSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                albums: r.get(2)?,
                art: art_ref(r.get(3)?, r.get(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn genre_name(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT name FROM genres WHERE id = ?1", [id], |r| r.get(0))
            .optional()?)
    }

    /// A composer's works, each with the albums that record it. Several
    /// copies (variants) of one album count once.
    pub fn works(&self, composer: i64) -> Result<Vec<Work>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.work, t.title, a.id, a.title, a.artist_display, a.year, art.hash, art.palette,
                    v.id
               FROM track_artists ta
               JOIN tracks t ON t.id = ta.track_id
               JOIN variants v ON v.id = t.variant_id
               JOIN albums a ON a.id = v.album_id
               LEFT JOIN artwork art ON art.id = a.art_id
              WHERE ta.artist_id = ?1 AND ta.role = 1",
        )?;
        // work key → (title, album → (recording, variant counted))
        let mut works: HashMap<String, (String, Vec<WorkRecording>, Vec<i64>, bool)> =
            HashMap::new();
        let rows = stmt.query_map([composer], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<i32>>(5)?,
                art_ref(r.get(6)?, r.get(7)?),
                r.get::<_, i64>(8)?,
            ))
        })?;
        for row in rows {
            let (work, title, album_id, album, artist, year, art, variant) = row?;
            let multi_part =
                work.as_deref().is_some_and(|w| !w.trim().is_empty()) || title.contains(": ");
            let title = work_title(work.as_deref(), &title);
            let entry = works
                .entry(crate::normalize::key(&title))
                .or_insert_with(|| (title, Vec::new(), Vec::new(), false));
            entry.3 |= multi_part;
            match entry.1.iter().position(|r| r.album_id == album_id) {
                // Count movements from one copy of the album only.
                Some(i) if entry.2[i] == variant => entry.1[i].tracks += 1,
                Some(_) => {}
                None => {
                    entry.1.push(WorkRecording {
                        album_id,
                        album,
                        artist,
                        year,
                        art,
                        tracks: 1,
                    });
                    entry.2.push(variant);
                }
            }
        }
        let mut out: Vec<Work> = works
            .into_values()
            .map(|(title, mut recordings, _, multi_part)| {
                recordings.sort_by_key(|r| (r.year.is_none(), r.year, r.album_id));
                Work {
                    title,
                    multi_part,
                    recordings,
                }
            })
            .collect();
        out.sort_by_cached_key(|w| crate::normalize::sort_name(&w.title));
        Ok(out)
    }

    /// Tracks of every album's best variant, by album artist, album, disc
    /// and track: `limit` rows from `offset`. Rows stream in index order, so
    /// the first page of a 100k-track list takes about a millisecond.
    pub fn track_list(&self, offset: u32, limit: Option<u32>) -> Result<Vec<TrackListRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.id, t.title, t.artist_display, a.id, a.title, a.artist_display, a.year,
                    t.disc, t.track, t.duration_ms, t.codec, t.lossless, t.sample_rate, t.bit_depth,
                    t.preemphasis
               FROM albums a
               JOIN tracks t ON t.variant_id = a.best_variant_id
              ORDER BY a.sort_artist, a.year, a.sort_title, a.id, t.disc, t.track, t.path
              LIMIT ?1 OFFSET ?2",
        )?;
        let limit = limit.map_or(-1, i64::from);
        let rows = stmt.query_map(params![limit, offset], track_list_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Details for `ids`, in the order given. Missing IDs are skipped.
    pub fn queue_tracks(&self, ids: &[i64]) -> Result<Vec<QueueTrack>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.id, t.path, t.title, t.artist_display, t.composer_display,
                    a.id, a.title, a.artist_display, t.disc, t.track, t.duration_ms,
                    t.codec, t.lossless, t.sample_rate, t.bit_depth, art.hash, art.palette
               FROM tracks t
               JOIN variants v ON v.id = t.variant_id
               JOIN albums a ON a.id = v.album_id
               LEFT JOIN artwork art ON art.id = a.art_id
              WHERE t.id IN (SELECT value FROM json_each(?1))",
        )?;
        let json = format!(
            "[{}]",
            ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
        );
        let mut by_id: HashMap<i64, QueueTrack> = HashMap::with_capacity(ids.len());
        let rows = stmt.query_map(params![json], |r| {
            Ok(QueueTrack {
                id: r.get(0)?,
                path: std::path::PathBuf::from(r.get::<_, String>(1)?),
                title: r.get(2)?,
                artist: r.get(3)?,
                composer: r.get(4)?,
                album_id: r.get(5)?,
                album: r.get(6)?,
                album_artist: r.get(7)?,
                disc: r.get(8)?,
                track: r.get(9)?,
                duration_ms: r.get::<_, i64>(10)? as u64,
                quality: Quality {
                    codec: r.get(11)?,
                    lossless: r.get(12)?,
                    sample_rate: r.get(13)?,
                    bit_depth: r.get(14)?,
                },
                art: art_ref(r.get(15)?, r.get(16)?),
            })
        })?;
        for row in rows {
            let t = row?;
            by_id.insert(t.id, t);
        }
        Ok(ids.iter().filter_map(|id| by_id.get(id).cloned()).collect())
    }

    /// The album holding the track at `path`, if it's indexed.
    pub fn album_of_path(&self, path: &std::path::Path) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT v.album_id FROM tracks t JOIN variants v ON v.id = t.variant_id
                  WHERE t.path = ?1",
                params![path.to_string_lossy()],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn album_of_track(&self, track: i64) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT v.album_id FROM tracks t JOIN variants v ON v.id = t.variant_id
                  WHERE t.id = ?1",
                params![track],
                |r| r.get(0),
            )
            .optional()?)
    }
}

fn track_list_row(r: &Row) -> rusqlite::Result<TrackListRow> {
    Ok(TrackListRow {
        id: r.get(0)?,
        title: r.get(1)?,
        artist: r.get(2)?,
        album_id: r.get(3)?,
        album: r.get(4)?,
        album_artist: r.get(5)?,
        year: r.get(6)?,
        disc: r.get(7)?,
        track: r.get(8)?,
        duration_ms: r.get::<_, i64>(9)? as u64,
        quality: Quality {
            codec: r.get(10)?,
            lossless: r.get(11)?,
            sample_rate: r.get(12)?,
            bit_depth: r.get(13)?,
        },
        preemphasis: r.get(14)?,
    })
}

#[cfg(test)]
mod tests {
    use super::{movement_title, work_groups, work_title};
    use crate::{Quality, TrackRow};

    fn row(title: &str, work: Option<&str>) -> TrackRow {
        TrackRow {
            id: 0,
            path: "x".into(),
            disc: None,
            track: None,
            title: title.into(),
            artist: String::new(),
            composer: None,
            duration_ms: 0,
            quality: Quality::default(),
            preemphasis: false,
            work: work.map(Into::into),
            movement: None,
        }
    }

    #[test]
    fn groups_runs_of_a_work() {
        let tracks = [
            row("Symphony No. 5: I. Allegro con brio", None),
            row("Symphony No. 5: II. Andante con moto", None),
            row("Overture: Egmont", None),
            row("Aria", Some("Goldberg Variations")),
            row("Variatio 1", Some("Goldberg Variations")),
        ];
        let g = work_groups(&tracks, true);
        assert_eq!(
            g,
            [
                Some("Symphony No. 5".into()),
                Some("Symphony No. 5".into()),
                None,
                Some("Goldberg Variations".into()),
                Some("Goldberg Variations".into()),
            ]
        );
        assert_eq!(
            movement_title(&tracks[1], "Symphony No. 5"),
            "II. Andante con moto"
        );
        assert_eq!(
            movement_title(&tracks[4], "Goldberg Variations"),
            "Variatio 1"
        );
        // Off a classical album, only WORK tags group.
        let g = work_groups(&tracks, false);
        assert_eq!(g[0], None);
        assert_eq!(g[3].as_deref(), Some("Goldberg Variations"));
    }

    #[test]
    fn works_from_titles() {
        assert_eq!(
            work_title(
                None,
                "Symphony No. 5 in C minor, Op. 67: I. Allegro con brio"
            ),
            "Symphony No. 5 in C minor, Op. 67"
        );
        assert_eq!(work_title(None, "Yesterday"), "Yesterday");
        assert_eq!(
            work_title(Some("Goldberg Variations"), "Aria"),
            "Goldberg Variations"
        );
        assert_eq!(work_title(Some("  "), "Aria"), "Aria");
        assert_eq!(work_title(None, "Yesterday [Take 1]"), "Yesterday");
        assert_eq!(
            work_title(None, "Instant Karma! (We All Shine On) (Ultimate Mix)"),
            "Instant Karma!"
        );
        assert_eq!(work_title(None, "Help! - Remastered 2009"), "Help!");
        assert_eq!(
            work_title(None, "(I Can't Get No) Satisfaction"),
            "(I Can't Get No) Satisfaction"
        );
    }
}
