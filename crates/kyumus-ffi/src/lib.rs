//! The library crates, as the Android app sees them.
//!
//! UniFFI turns the types and methods marked here into Kotlin. Everything
//! is plain data (records) or a shared object; paths cross as strings.

mod effects;
mod sync;
pub use effects::*;
pub use sync::*;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

uniffi::setup_scaffolding!();

/// Errors reach Kotlin as their message alone (`flat_error`), so
/// `e.message` reads as written here.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum KyumusError {
    #[error("{0}")]
    Library(String),
    #[error("{0}")]
    Decode(String),
    #[error("{0}")]
    Sync(String),
}

impl From<kyumus_library::Error> for KyumusError {
    fn from(e: kyumus_library::Error) -> Self {
        Self::Library(e.to_string())
    }
}

type Result<T> = std::result::Result<T, KyumusError>;

#[derive(uniffi::Enum)]
pub enum AlbumSort {
    Artist,
    Title,
    Year,
    RecentlyAdded,
}

impl From<AlbumSort> for kyumus_library::AlbumSort {
    fn from(s: AlbumSort) -> Self {
        match s {
            AlbumSort::Artist => Self::Artist,
            AlbumSort::Title => Self::Title,
            AlbumSort::Year => Self::Year,
            AlbumSort::RecentlyAdded => Self::RecentlyAdded,
        }
    }
}

#[derive(uniffi::Record)]
pub struct ScanSummary {
    pub files: u64,
    pub added: u64,
    pub updated: u64,
    pub removed: u64,
}

/// What a scan is doing, as the desktop words it.
#[derive(uniffi::Enum, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanPhase {
    /// Finding music.
    Walking,
    /// Reading tags.
    Reading,
    /// Updating the library.
    Writing,
    /// Caching covers.
    Artwork,
}

#[derive(uniffi::Record, Clone, Copy, Debug)]
pub struct ScanProgress {
    pub phase: ScanPhase,
    pub done: u64,
    /// 0 while the total isn't known yet.
    pub total: u64,
}

#[derive(uniffi::Record)]
pub struct Cover {
    /// The cached square cover, 512 px.
    pub path: String,
    /// Colours taken from the cover as 0xRRGGBB, most prominent first.
    pub palette: Vec<u32>,
    /// The accent colour the desktop app uses, as 0xRRGGBB.
    pub accent: Option<u32>,
}

#[derive(uniffi::Record)]
pub struct Album {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub year: Option<i32>,
    pub tracks: u32,
    /// How many copies of the album there are (formats, editions).
    pub copies: u32,
    /// The best quality among the copies, e.g. "FLAC 24/96".
    pub quality: String,
    pub hi_res: bool,
    /// For a hi-res album, the badge its tile shows: "24/96", "DSD64".
    pub badge: Option<String>,
    pub cover: Option<Cover>,
}

#[derive(uniffi::Record)]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub disc: Option<u32>,
    pub number: Option<u32>,
    pub title: String,
    pub artist: String,
    pub composer: Option<String>,
    pub duration_ms: u64,
    pub quality: String,
    /// The work this track is grouped under on the album page, if it is
    /// one of a run of movements; see `kyumus_library::work_groups`.
    pub work: Option<String>,
    /// The name to show within the work: the movement; else the title.
    pub movement: String,
}

#[derive(uniffi::Record)]
pub struct Copy {
    pub dir: String,
    pub quality: String,
    pub tracks: Vec<Track>,
}

#[derive(uniffi::Record)]
pub struct AlbumDetail {
    pub album: Album,
    /// The credited album artists, in credit order, as links to their
    /// pages. Empty for compilations.
    pub artists: Vec<Credit>,
    pub genres: Vec<String>,
    /// Best first.
    pub copies: Vec<Copy>,
}

#[derive(uniffi::Record)]
pub struct Credit {
    pub id: i64,
    pub name: String,
}

/// An artist, composer, genre or personal tag, with the albums it has.
#[derive(uniffi::Record)]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub albums: u32,
    /// A cover to show for it: the newest album's with art.
    pub cover: Option<Cover>,
}

/// Which albums to list.
#[derive(uniffi::Enum)]
pub enum AlbumScope {
    All,
    Artist {
        id: i64,
    },
    /// Albums the artist performs on without being the album artist.
    AppearsOn {
        id: i64,
    },
    Composer {
        id: i64,
    },
    Genre {
        id: i64,
    },
    Tag {
        id: i64,
    },
}

impl From<AlbumScope> for kyumus_library::AlbumScope {
    fn from(s: AlbumScope) -> Self {
        match s {
            AlbumScope::All => Self::All,
            AlbumScope::Artist { id } => Self::Artist(id),
            AlbumScope::AppearsOn { id } => Self::AppearsOn(id),
            AlbumScope::Composer { id } => Self::Composer(id),
            AlbumScope::Genre { id } => Self::Genre(id),
            AlbumScope::Tag { id } => Self::UserTag(id),
        }
    }
}

/// An artist or composer, for the top of their page.
#[derive(uniffi::Record)]
pub struct ArtistInfo {
    pub id: i64,
    pub name: String,
    pub albums: u32,
    pub appears_on: u32,
    /// Tracks they composed; works are worth fetching only when above 0.
    pub composed_tracks: u32,
}

/// One album that records a work.
#[derive(uniffi::Record)]
pub struct WorkRecording {
    pub album_id: i64,
    pub album: String,
    pub artist: String,
    pub year: Option<i32>,
    pub cover: Option<Cover>,
    /// The work's tracks on this album (movements).
    pub tracks: u32,
}

/// A composition, gathered across every album that records it.
#[derive(uniffi::Record)]
pub struct Work {
    pub title: String,
    /// A work in parts, as opposed to a song whose versions were gathered.
    pub multi_part: bool,
    pub recordings: Vec<WorkRecording>,
}

/// A row of the Tracks list.
#[derive(uniffi::Record)]
pub struct ListTrack {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album_id: i64,
    pub album: String,
    /// The album's year.
    pub year: Option<i32>,
    pub duration_ms: u64,
    pub quality: String,
}

/// Everything needed to play a track from any list (playlists, search,
/// the Tracks list), with its album's name and cover.
#[derive(uniffi::Record)]
pub struct PlayableTrack {
    pub track: Track,
    pub album_id: i64,
    pub album: String,
    pub album_artist: String,
    pub cover: Option<Cover>,
}

#[derive(uniffi::Record)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub smart: bool,
    /// Entries; for a smart playlist, the tracks matching its rule.
    pub count: u32,
}

#[derive(uniffi::Record)]
pub struct PlaylistDetail {
    pub id: i64,
    pub name: String,
    pub smart: bool,
    /// The entries that can be played, in order.
    pub tracks: Vec<PlayableTrack>,
    /// Entries whose file isn't in the library.
    pub missing: u32,
}

#[derive(uniffi::Enum)]
pub enum SearchKind {
    Artist,
    Album,
    Track,
}

#[derive(uniffi::Record)]
pub struct SearchHit {
    pub kind: SearchKind,
    pub id: i64,
    pub label: String,
    pub detail: String,
    /// The album to open: the album itself, or a track's album.
    pub album_id: Option<i64>,
    pub cover: Option<Cover>,
    pub duration_ms: Option<u64>,
    pub quality: Option<String>,
}

/// The music library: one SQLite index and a cover cache. (Not called
/// `Library`: that would clash with JNA's `Library` in the bindings.)
#[derive(uniffi::Object)]
pub struct MusicLibrary {
    inner: Mutex<kyumus_library::Library>,
    db: PathBuf,
    covers: PathBuf,
    /// The running scan's progress, if one is running.
    progress: Mutex<Option<ScanProgress>>,
}

#[uniffi::export]
impl MusicLibrary {
    /// Opens (or creates) the library in `data_dir`, with covers cached in
    /// `cache_dir`.
    #[uniffi::constructor]
    pub fn open(data_dir: String, cache_dir: String) -> Result<Arc<Self>> {
        let data = PathBuf::from(data_dir);
        std::fs::create_dir_all(&data).map_err(|e| KyumusError::Library(e.to_string()))?;
        let db = data.join("library.db");
        let covers = PathBuf::from(cache_dir);
        let lib = kyumus_library::Library::open(&db, &covers)?;
        Ok(Arc::new(Self {
            inner: Mutex::new(lib),
            db,
            covers,
            progress: Mutex::new(None),
        }))
    }

    /// The music folders. Adding one that is already there changes nothing.
    pub fn add_folder(&self, path: String) -> Result<bool> {
        Ok(self.lock().add_root(Path::new(&path))?)
    }

    pub fn folders(&self) -> Result<Vec<String>> {
        Ok(self
            .lock()
            .roots()?
            .into_iter()
            .map(|p| p.display().to_string())
            .collect())
    }

    /// Reads new and changed files in every folder and drops missing ones.
    /// Blocks: call it off the main thread.
    /// Scans the music folders. It runs on its own connection to the
    /// index, as the desktop's scan does, so browsing and search carry on
    /// meanwhile; [`Self::scan_progress`] says how far it has got.
    pub fn scan(&self) -> Result<ScanSummary> {
        use kyumus_library::Phase;
        let mut scanner = kyumus_library::Library::open(&self.db, &self.covers)?;
        let report = scanner.scan(&|p| {
            let phase = match p.phase {
                Phase::Walking => ScanPhase::Walking,
                Phase::Reading => ScanPhase::Reading,
                Phase::Writing => ScanPhase::Writing,
                Phase::Artwork => ScanPhase::Artwork,
            };
            *self.progress_slot() = Some(ScanProgress {
                phase,
                done: p.done as u64,
                total: p.total as u64,
            });
        });
        *self.progress_slot() = None;
        let report = report?;
        Ok(ScanSummary {
            files: report.files as u64,
            added: report.added as u64,
            updated: report.updated as u64,
            removed: report.removed as u64,
        })
    }

    /// How far the running scan has got, or nothing between scans.
    pub fn scan_progress(&self) -> Option<ScanProgress> {
        *self.progress_slot()
    }

    pub fn album_count(&self) -> Result<u64> {
        Ok(self.lock().album_count()?)
    }

    pub fn albums(&self, sort: AlbumSort, limit: u32, offset: u32) -> Result<Vec<Album>> {
        let lib = self.lock();
        let cache = lib.art_cache();
        Ok(lib
            .albums(sort.into(), limit, offset)?
            .into_iter()
            .map(|a| album(a, cache))
            .collect())
    }

    /// The albums played lately, latest first, up to `limit`.
    pub fn recently_played(&self, limit: u32) -> Result<Vec<Album>> {
        let lib = self.lock();
        let cache = lib.art_cache();
        Ok(lib
            .recently_played_albums(limit)?
            .into_iter()
            .map(|a| album(a, cache))
            .collect())
    }

    /// Album artists (`composers` false) or composers.
    pub fn artists(&self, composers: bool) -> Result<Vec<Category>> {
        use kyumus_library::ArtistRole;
        let lib = self.lock();
        let role = if composers {
            ArtistRole::Composer
        } else {
            ArtistRole::AlbumArtist
        };
        Ok(lib
            .artists(role)?
            .into_iter()
            .map(|a| category(a.id, a.name, a.albums, a.art, lib.art_cache()))
            .collect())
    }

    pub fn artist(&self, id: i64) -> Result<Option<ArtistInfo>> {
        Ok(self.lock().artist(id)?.map(|a| ArtistInfo {
            id: a.id,
            name: a.name,
            albums: a.albums,
            appears_on: a.appears_on,
            composed_tracks: a.composed_tracks,
        }))
    }

    /// A composer's works, each with the albums that record it.
    pub fn works(&self, composer: i64) -> Result<Vec<Work>> {
        let lib = self.lock();
        Ok(lib
            .works(composer)?
            .into_iter()
            .map(|w| Work {
                title: w.title,
                multi_part: w.multi_part,
                recordings: w
                    .recordings
                    .into_iter()
                    .map(|r| WorkRecording {
                        album_id: r.album_id,
                        album: r.album,
                        artist: r.artist,
                        year: r.year,
                        cover: r.art.map(|a| cover(a, lib.art_cache())),
                        tracks: r.tracks,
                    })
                    .collect(),
            })
            .collect())
    }

    pub fn genres(&self) -> Result<Vec<Category>> {
        let lib = self.lock();
        Ok(lib
            .genres()?
            .into_iter()
            .map(|g| category(g.id, g.name, g.albums, g.art, lib.art_cache()))
            .collect())
    }

    /// Personal tags.
    pub fn tags(&self) -> Result<Vec<Category>> {
        let lib = self.lock();
        Ok(lib
            .user_tags()?
            .into_iter()
            .map(|t| category(t.id, t.name, t.albums, t.art, lib.art_cache()))
            .collect())
    }

    /// The albums of an artist, composer, genre or tag.
    pub fn albums_in(&self, scope: AlbumScope, sort: AlbumSort) -> Result<Vec<Album>> {
        let lib = self.lock();
        let q = kyumus_library::AlbumQuery {
            sort: sort.into(),
            scope: scope.into(),
            ..Default::default()
        };
        Ok(lib
            .album_list(&q)?
            .into_iter()
            .map(|a| album(a, lib.art_cache()))
            .collect())
    }

    /// Every track, by artist, album and track number.
    pub fn tracks(&self) -> Result<Vec<ListTrack>> {
        Ok(self
            .lock()
            .track_list(0, None)?
            .into_iter()
            .map(|t| ListTrack {
                id: t.id,
                title: t.title,
                artist: t.artist,
                album_id: t.album_id,
                album: t.album,
                year: t.year,
                duration_ms: t.duration_ms,
                quality: t.quality.to_string(),
            })
            .collect())
    }

    /// The tracks with these IDs, in the same order, ready to play.
    pub fn playable(&self, ids: Vec<i64>) -> Result<Vec<PlayableTrack>> {
        let lib = self.lock();
        Ok(lib
            .queue_tracks(&ids)?
            .into_iter()
            .map(|t| playable(t, lib.art_cache()))
            .collect())
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        Ok(self
            .lock()
            .playlists()?
            .into_iter()
            .map(|p| Playlist {
                id: p.id,
                name: p.name,
                smart: p.smart,
                count: p.count,
            })
            .collect())
    }

    pub fn playlist(&self, id: i64) -> Result<Option<PlaylistDetail>> {
        let lib = self.lock();
        let Some(p) = lib.playlist(id)? else {
            return Ok(None);
        };
        let missing = p.items.iter().filter(|i| i.track.is_none()).count() as u32;
        Ok(Some(PlaylistDetail {
            id: p.id,
            name: p.name,
            smart: p.rule.is_some(),
            tracks: p
                .items
                .into_iter()
                .filter_map(|i| i.track)
                .map(|t| playable(t, lib.art_cache()))
                .collect(),
            missing,
        }))
    }

    /// Makes an empty playlist; returns its ID.
    pub fn create_playlist(&self, name: String) -> Result<i64> {
        Ok(self.lock().create_playlist(&name, None)?)
    }

    /// Adds tracks to the end of a playlist; returns how many were added.
    pub fn add_to_playlist(&self, id: i64, track_ids: Vec<i64>) -> Result<u32> {
        Ok(self.lock().add_to_playlist(id, &track_ids)? as u32)
    }

    /// Records a play of the track at `path`, now. Sync sends these to the
    /// desktop, which adds them to its counts.
    pub fn record_play(&self, path: String) -> Result<()> {
        Ok(self.lock().record_play(Path::new(&path))?)
    }

    /// Marks the track at `path` a favourite, or not.
    pub fn set_favourite(&self, path: String, favourite: bool) -> Result<()> {
        Ok(self.lock().set_favourite(Path::new(&path), favourite)?)
    }

    /// The favourite tracks' IDs, most recent first.
    pub fn favourite_ids(&self) -> Result<Vec<i64>> {
        Ok(self.lock().favourite_track_ids()?)
    }

    /// Artists, albums and tracks matching every word of `query` (as
    /// prefixes), up to `limit` of each.
    pub fn search(&self, query: String, limit: u32) -> Result<Vec<SearchHit>> {
        let lib = self.lock();
        Ok(lib
            .search(&query, limit)?
            .into_iter()
            .map(|h| SearchHit {
                kind: match h.kind {
                    kyumus_library::SearchKind::Artist => SearchKind::Artist,
                    kyumus_library::SearchKind::Album => SearchKind::Album,
                    kyumus_library::SearchKind::Track => SearchKind::Track,
                },
                id: h.id,
                label: h.label,
                detail: h.detail,
                album_id: h.album_id,
                cover: h.art.map(|r| cover(r, lib.art_cache())),
                duration_ms: h.duration_ms,
                quality: h.quality.map(|q| q.to_string()),
            })
            .collect())
    }

    pub fn album(&self, id: i64) -> Result<Option<AlbumDetail>> {
        let lib = self.lock();
        let Some(d) = lib.album(id)? else {
            return Ok(None);
        };
        let classical = d.genres.iter().any(|g| {
            let g = g.to_lowercase();
            g.contains("classical") || g.contains("classique")
        });
        Ok(Some(AlbumDetail {
            album: album(d.summary, lib.art_cache()),
            artists: d
                .artists
                .into_iter()
                .map(|(id, name)| Credit { id, name })
                .collect(),
            genres: d.genres,
            copies: d
                .variants
                .into_iter()
                .map(|v| Copy {
                    dir: v.dir.display().to_string(),
                    quality: v.quality.to_string(),
                    tracks: {
                        let works = kyumus_library::work_groups(&v.tracks, classical);
                        v.tracks
                            .into_iter()
                            .zip(works)
                            .map(|(t, w)| track(t, w))
                            .collect()
                    },
                })
                .collect(),
        }))
    }
}

/// One line of lyrics; `at_ms` is set for synced lyrics.
#[derive(uniffi::Record)]
pub struct LyricLine {
    pub at_ms: Option<u64>,
    pub text: String,
}

#[derive(uniffi::Record)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    pub synced: bool,
}

/// The lyrics stored with a track: embedded in its tags, or in an `.lrc`
/// (or `.txt`) file beside it. Online lookups are not made here.
#[uniffi::export]
pub fn local_lyrics(path: String) -> Option<Lyrics> {
    kyumus_library::lyrics::read_local(Path::new(&path)).map(lyrics)
}

fn lyrics(l: kyumus_library::lyrics::Lyrics) -> Lyrics {
    Lyrics {
        synced: l.synced(),
        lines: l
            .lines
            .into_iter()
            .map(|x| LyricLine {
                at_ms: x.at.map(|d| d.as_millis() as u64),
                text: x.text,
            })
            .collect(),
    }
}

/// What looking lyrics up online came to.
#[derive(uniffi::Enum)]
pub enum OnlineLyrics {
    Found { lyrics: Lyrics },
    Instrumental,
    NotFound,
    Failed { message: String },
}

/// The track a lookup is for: what LRCLIB is sent.
#[derive(uniffi::Record)]
pub struct LyricsQuery {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration_ms: u64,
}

fn lrclib_query(q: LyricsQuery) -> kyumus_library::lrclib::Query {
    kyumus_library::lrclib::Query {
        artist: q.artist,
        title: q.title,
        album: q.album,
        duration: std::time::Duration::from_millis(q.duration_ms),
    }
}

fn online_lyrics_answer(a: kyumus_library::lrclib::Answer) -> OnlineLyrics {
    use kyumus_library::lrclib::Answer;
    match a {
        Answer::Found(l) => OnlineLyrics::Found { lyrics: lyrics(l) },
        Answer::Instrumental => OnlineLyrics::Instrumental,
        Answer::None => OnlineLyrics::NotFound,
        Answer::Failed(message) => OnlineLyrics::Failed { message },
    }
}

/// An earlier online lookup's answer, kept in `cache_dir`; nothing is sent.
/// `None` when the track hasn't been looked up (recently).
#[uniffi::export]
pub fn cached_online_lyrics(q: LyricsQuery, cache_dir: String) -> Option<OnlineLyrics> {
    kyumus_library::lrclib::cached(&lrclib_query(q), Path::new(&cache_dir))
        .map(online_lyrics_answer)
}

/// Looks the track up on LRCLIB (lrclib.net), sending its artist, title,
/// album and length, and keeps the answer in `cache_dir`. Blocks.
#[uniffi::export]
pub fn find_online_lyrics(q: LyricsQuery, cache_dir: String) -> OnlineLyrics {
    online_lyrics_answer(kyumus_library::lrclib::lookup(
        &lrclib_query(q),
        Some(Path::new(&cache_dir)),
        true,
    ))
}

/// The FFT length the spectrum uses at `rate`: about 90 ms of audio.
/// Whether a track has played far enough to count as played: half of it,
/// or four minutes of a long one (the desktop's rule).
#[uniffi::export]
pub fn counts_as_played(position_ms: u64, duration_ms: u64) -> bool {
    kyumus_library::counts_as_played(position_ms, duration_ms)
}

#[uniffi::export]
pub fn spectrum_fft_len(rate: u32) -> u32 {
    kyumus_dsp::spectrum::fft_len(rate) as u32
}

/// One moment of the spectrum, as the desktop draws it: `pcm` is mono,
/// little-endian 32-bit float, [`spectrum_fft_len`] samples long. Returns
/// the level in dBFS of each of `count` columns spaced evenly on a log
/// scale from 20 Hz to `f_max`. (Bytes rather than a float list: UniFFI
/// copies them in one go, more than twice as fast on the phone.)
#[uniffi::export]
pub fn spectrum_columns(pcm: Vec<u8>, rate: u32, count: u32, f_max: f32) -> Vec<f32> {
    let samples: Vec<f32> = pcm
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let n = samples.len();
    if n < 2 || !n.is_power_of_two() || rate == 0 {
        return vec![f32::MIN; count as usize];
    }
    let db = kyumus_dsp::spectrum::spectrum(&samples);
    kyumus_dsp::spectrum::columns(&db, rate, n, count as usize, 20.0, f_max)
}

/// Decodes FLAC or ALAC one packet at a time, for Android's player, which
/// reads the file and hands over the packets.
#[derive(uniffi::Object)]
pub struct PacketDecoder {
    inner: Mutex<Box<dyn symphonia::core::codecs::audio::AudioDecoder>>,
}

#[uniffi::export]
impl PacketDecoder {
    /// `codec` is "flac" or "alac"; `extra` is the stream header (FLAC's
    /// 34-byte STREAMINFO, or ALAC's magic cookie).
    #[uniffi::constructor]
    pub fn new(codec: String, extra: Vec<u8>) -> Result<Arc<Self>> {
        use symphonia::core::codecs::audio::well_known::{CODEC_ID_ALAC, CODEC_ID_FLAC};
        use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoderOptions};
        let id = match codec.as_str() {
            "flac" => CODEC_ID_FLAC,
            "alac" => CODEC_ID_ALAC,
            other => return Err(KyumusError::Decode(format!("unsupported codec {other}"))),
        };
        let mut p = AudioCodecParameters::new();
        p.for_codec(id).with_extra_data(extra.into_boxed_slice());
        let dec = symphonia::default::get_codecs()
            .make_audio_decoder(&p, &AudioDecoderOptions::default())
            .map_err(|e| KyumusError::Decode(e.to_string()))?;
        Ok(Arc::new(Self {
            inner: Mutex::new(dec),
        }))
    }

    /// One packet in; interleaved little-endian 32-bit float samples out.
    pub fn decode(&self, packet: Vec<u8>) -> Result<Vec<u8>> {
        use symphonia::core::packet::Packet;
        use symphonia::core::units::{Duration, Timestamp};
        let mut dec = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let p = Packet::new(0, Timestamp::new(0), Duration::new(0), packet);
        let buf = dec
            .decode(&p)
            .map_err(|e| KyumusError::Decode(e.to_string()))?;
        let mut out: Vec<f32> = Vec::with_capacity(buf.frames() * 2);
        buf.copy_to_vec_interleaved(&mut out);
        Ok(out.iter().flat_map(|s| s.to_le_bytes()).collect())
    }

    /// Forgets decoder state, after a seek.
    pub fn reset(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).reset();
    }
}

impl MusicLibrary {
    fn lock(&self) -> MutexGuard<'_, kyumus_library::Library> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn progress_slot(&self) -> MutexGuard<'_, Option<ScanProgress>> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn rgb([r, g, b]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

fn cover(r: kyumus_library::ArtRef, cache: &kyumus_library::ArtCache) -> Cover {
    Cover {
        path: cache.path(&r.hash, 512).display().to_string(),
        palette: r.palette.colors.iter().copied().map(rgb).collect(),
        accent: r.palette.accent().map(rgb),
    }
}

fn category(
    id: i64,
    name: String,
    albums: u32,
    art: Option<kyumus_library::ArtRef>,
    cache: &kyumus_library::ArtCache,
) -> Category {
    Category {
        id,
        name,
        albums,
        cover: art.map(|r| cover(r, cache)),
    }
}

fn playable(t: kyumus_library::QueueTrack, cache: &kyumus_library::ArtCache) -> PlayableTrack {
    PlayableTrack {
        track: Track {
            id: t.id,
            path: t.path.display().to_string(),
            disc: t.disc,
            number: t.track,
            movement: t.title.clone(),
            work: None,
            title: t.title,
            artist: t.artist,
            composer: t.composer,
            duration_ms: t.duration_ms,
            quality: t.quality.to_string(),
        },
        album_id: t.album_id,
        album: t.album,
        album_artist: t.album_artist,
        cover: t.art.map(|r| cover(r, cache)),
    }
}

fn album(a: kyumus_library::AlbumSummary, cache: &kyumus_library::ArtCache) -> Album {
    Album {
        id: a.id,
        title: a.title,
        artist: a.artist,
        year: a.year,
        tracks: a.tracks,
        copies: a.variants,
        quality: a.best.to_string(),
        hi_res: a.best.is_hi_res(),
        badge: a.best.is_hi_res().then(|| a.best.short()),
        cover: a.art.map(|r| cover(r, cache)),
    }
}

fn track(t: kyumus_library::TrackRow, work: Option<String>) -> Track {
    let movement = match &work {
        Some(w) => kyumus_library::movement_title(&t, w),
        None => t.title.clone(),
    };
    Track {
        work,
        movement,
        id: t.id,
        path: t.path.display().to_string(),
        disc: t.disc,
        number: t.track,
        title: t.title,
        artist: t.artist,
        composer: t.composer,
        duration_ms: t.duration_ms,
        quality: t.quality.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_reaches_its_column() {
        let rate = 48_000;
        let n = spectrum_fft_len(rate) as usize;
        let pcm: Vec<u8> = (0..n)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / rate as f32).sin() * 0.5)
            .flat_map(f32::to_le_bytes)
            .collect();
        let cols = spectrum_columns(pcm, rate, 100, 20_000.0);
        let loudest = cols
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        // 1 kHz on a 20 Hz to 20 kHz log axis of 100 columns: column 56.
        assert!(loudest.0.abs_diff(56) <= 1, "column {}", loudest.0);
        assert!(*loudest.1 > -10.0);
    }

    #[test]
    fn an_empty_library_opens_and_scans() {
        let dir = std::env::temp_dir().join(format!("kyumus-ffi-test-{}", std::process::id()));
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let lib = MusicLibrary::open(
            dir.join("data").display().to_string(),
            dir.join("cache").display().to_string(),
        )
        .unwrap();
        assert!(lib.add_folder(music.display().to_string()).unwrap());
        assert_eq!(lib.folders().unwrap().len(), 1);
        assert_eq!(lib.scan().unwrap().files, 0);
        // Progress is cleared once a scan ends.
        assert!(lib.scan_progress().is_none());
        assert_eq!(lib.album_count().unwrap(), 0);
        assert!(lib.albums(AlbumSort::Artist, 10, 0).unwrap().is_empty());
        assert!(lib.artists(false).unwrap().is_empty());
        assert!(lib.artists(true).unwrap().is_empty());
        assert!(lib.genres().unwrap().is_empty());
        assert!(lib.artist(1).unwrap().is_none());
        assert!(lib.works(1).unwrap().is_empty());
        assert!(lib.tags().unwrap().is_empty());
        assert!(lib.tracks().unwrap().is_empty());
        assert!(lib.playlists().unwrap().is_empty());
        assert!(lib.search("anything".into(), 5).unwrap().is_empty());
        assert!(
            lib.albums_in(AlbumScope::Genre { id: 1 }, AlbumSort::Title)
                .unwrap()
                .is_empty()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
