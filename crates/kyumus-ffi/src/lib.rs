//! The library crates, as the Android app sees them.
//!
//! UniFFI turns the types and methods marked here into Kotlin. Everything
//! is plain data (records) or a shared object; paths cross as strings.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum KyumusError {
    #[error("{0}")]
    Library(String),
    #[error("{0}")]
    Decode(String),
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
    pub genres: Vec<String>,
    /// Best first.
    pub copies: Vec<Copy>,
}

/// The music library: one SQLite index and a cover cache. (Not called
/// `Library`: that would clash with JNA's `Library` in the bindings.)
#[derive(uniffi::Object)]
pub struct MusicLibrary {
    inner: Mutex<kyumus_library::Library>,
}

#[uniffi::export]
impl MusicLibrary {
    /// Opens (or creates) the library in `data_dir`, with covers cached in
    /// `cache_dir`.
    #[uniffi::constructor]
    pub fn open(data_dir: String, cache_dir: String) -> Result<Arc<Self>> {
        let data = PathBuf::from(data_dir);
        std::fs::create_dir_all(&data).map_err(|e| KyumusError::Library(e.to_string()))?;
        let lib = kyumus_library::Library::open(&data.join("library.db"), Path::new(&cache_dir))?;
        Ok(Arc::new(Self {
            inner: Mutex::new(lib),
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
    pub fn scan(&self) -> Result<ScanSummary> {
        let report = self.lock().scan(&|_| {})?;
        Ok(ScanSummary {
            files: report.files as u64,
            added: report.added as u64,
            updated: report.updated as u64,
            removed: report.removed as u64,
        })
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

    pub fn album(&self, id: i64) -> Result<Option<AlbumDetail>> {
        let lib = self.lock();
        let Some(d) = lib.album(id)? else {
            return Ok(None);
        };
        Ok(Some(AlbumDetail {
            album: album(d.summary, lib.art_cache()),
            genres: d.genres,
            copies: d
                .variants
                .into_iter()
                .map(|v| Copy {
                    dir: v.dir.display().to_string(),
                    quality: v.quality.to_string(),
                    tracks: v.tracks.into_iter().map(track).collect(),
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
    let l = kyumus_library::lyrics::read_local(Path::new(&path))?;
    Some(Lyrics {
        synced: l.synced(),
        lines: l
            .lines
            .into_iter()
            .map(|x| LyricLine {
                at_ms: x.at.map(|d| d.as_millis() as u64),
                text: x.text,
            })
            .collect(),
    })
}

/// The FFT length the spectrum uses at `rate`: about 90 ms of audio.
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
}

fn rgb([r, g, b]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, r, g, b])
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
        cover: a.art.map(|r| Cover {
            path: cache.path(&r.hash, 512).display().to_string(),
            palette: r.palette.colors.iter().copied().map(rgb).collect(),
            accent: r.palette.accent().map(rgb),
        }),
    }
}

fn track(t: kyumus_library::TrackRow) -> Track {
    Track {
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
        assert_eq!(lib.album_count().unwrap(), 0);
        assert!(lib.albums(AlbumSort::Artist, 10, 0).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
