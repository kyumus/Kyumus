//! Reading one audio file's tags and stream properties.

use std::path::{Path, PathBuf};

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};

use crate::normalize;

/// A file found on disk, before its tags are read.
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub path_str: String,
    pub dir: String,
    pub mtime: i64,
    pub size: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamInfo {
    pub codec: &'static str,
    pub lossless: bool,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub channels: Option<u32>,
    /// kbit/s
    pub bitrate: Option<u32>,
    pub duration_ms: u64,
}

/// Everything the library needs from one file.
#[derive(Debug, Clone, Default)]
pub struct ScannedTrack {
    pub path_str: String,
    pub dir: String,
    pub mtime: i64,
    pub size: i64,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_artists: Vec<String>,
    pub track: Option<u32>,
    pub track_total: Option<u32>,
    pub disc: Option<u32>,
    pub disc_total: Option<u32>,
    pub year: Option<i32>,
    pub genres: Vec<String>,
    pub composers: Vec<String>,
    pub work: Option<String>,
    pub movement: Option<String>,
    pub compilation: bool,
    pub release_types: Vec<String>,
    pub mb_release_id: Option<String>,
    /// Not indexed; used by import naming templates.
    pub label: Option<String>,
    pub isrc: Option<String>,
    pub barcode: Option<String>,
    /// The full release date as tagged (`2013-05-17` or just `2013`).
    pub release_date: Option<String>,
    /// Mastered with pre-emphasis: `PREEMPHASIS=1`, as written by the CD
    /// ripper. FLAC only (it isn't a standard tag elsewhere).
    pub preemphasis: bool,
    pub stream: StreamInfo,
    /// Set when tags couldn't be read; the file is still listed.
    pub error: Option<String>,
}

/// Read one file that isn't (yet) in the library.
pub fn read_path(path: &Path) -> ScannedTrack {
    let meta = std::fs::metadata(path).ok();
    read(&FileEntry {
        path: path.to_owned(),
        path_str: path.to_string_lossy().into_owned(),
        dir: path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        mtime: meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64),
        size: meta.map_or(0, |m| m.len() as i64),
    })
}

pub fn read(file: &FileEntry) -> ScannedTrack {
    let mut t = ScannedTrack {
        path_str: file.path_str.clone(),
        dir: file.dir.clone(),
        mtime: file.mtime,
        size: file.size,
        ..Default::default()
    };
    let is_dsf = file
        .path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dsf"));
    if is_dsf {
        // lofty doesn't read DSF. Take the stream format from its header;
        // its ID3v2 tag isn't read yet, so names come from the folders.
        match dsf_stream(&file.path) {
            Ok(s) => t.stream = s,
            Err(e) => {
                t.error = Some(e.to_string());
                t.stream.codec = "DSD";
                t.stream.lossless = true;
            }
        }
    } else if let Err(e) = read_into(&file.path, &mut t) {
        t.error = Some(e.to_string());
        t.stream.codec = codec_from_extension(&file.path);
        t.stream.lossless = matches!(t.stream.codec, "FLAC" | "WAV" | "AIFF" | "DSD" | "WavPack");
    }
    if t.title.is_empty() {
        t.title = file
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    // `Rites (Disc 2)`: one album, not one per disc.
    if let Some(album) = &t.album
        && let Some((title, n)) = normalize::split_disc_suffix(album)
    {
        t.album = Some(title.to_owned());
        t.disc = t.disc.or(Some(n));
    }
    if t.disc.is_none() {
        t.disc = Path::new(&t.dir)
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(normalize::disc_folder_marker);
    }
    t
}

fn read_into(path: &Path, t: &mut ScannedTrack) -> Result<(), Box<dyn std::error::Error>> {
    let options = ParseOptions::new().read_cover_art(false);
    let probe = Probe::open(path)?.options(options).guess_file_type()?;
    let tagged = if probe.file_type() == Some(FileType::Flac) {
        // The generic tag drops comments it has no key for, PREEMPHASIS
        // among them, so look before converting.
        let mut reader = probe.into_inner();
        let flac = FlacFile::read_from(&mut reader, options)?;
        t.preemphasis = flac
            .vorbis_comments()
            .and_then(|c| c.get("PREEMPHASIS"))
            .is_some_and(is_true);
        TaggedFile::from(flac)
    } else {
        probe.read()?
    };

    let props = tagged.properties();
    let file_type = tagged.file_type();
    let bit_depth = props.bit_depth().map(u32::from);
    let codec = match file_type {
        FileType::Flac => "FLAC",
        FileType::Mpeg => "MP3",
        // ALAC carries a bit depth; AAC doesn't.
        FileType::Mp4 if bit_depth.is_some() => "ALAC",
        FileType::Mp4 | FileType::Aac => "AAC",
        FileType::Wav => "WAV",
        FileType::Aiff => "AIFF",
        FileType::Opus => "Opus",
        FileType::Vorbis => "Vorbis",
        FileType::WavPack => "WavPack",
        FileType::Ape => "APE",
        FileType::Mpc => "Musepack",
        FileType::Speex => "Speex",
        _ => "Unknown",
    };
    t.stream = StreamInfo {
        codec,
        lossless: matches!(codec, "FLAC" | "ALAC" | "WAV" | "AIFF" | "WavPack" | "APE"),
        sample_rate: props.sample_rate(),
        bit_depth,
        channels: props.channels().map(u32::from),
        bitrate: props.audio_bitrate().or(props.overall_bitrate()),
        duration_ms: props.duration().as_millis() as u64,
    };

    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Ok(());
    };
    t.title = tag.title().map(|s| s.trim().to_owned()).unwrap_or_default();
    t.artists = first_non_empty(tag, &[ItemKey::TrackArtists, ItemKey::TrackArtist], &[]);
    t.album = tag
        .album()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    t.album_artists = strings(tag, ItemKey::AlbumArtist, &[]);
    t.track = tag.track();
    t.track_total = tag.track_total();
    t.disc = tag.disk();
    t.disc_total = tag.disk_total();
    t.year = [
        ItemKey::OriginalReleaseDate,
        ItemKey::ReleaseDate,
        ItemKey::RecordingDate,
        ItemKey::Year,
    ]
    .into_iter()
    .find_map(|k| tag.get_string(k).and_then(normalize::year));
    t.genres = strings(tag, ItemKey::Genre, &[';']);
    t.composers = normalize::split_composers(strings(tag, ItemKey::Composer, &[';']));
    t.work = text(tag, ItemKey::Work);
    t.movement = text(tag, ItemKey::Movement);
    t.compilation = tag
        .get_string(ItemKey::FlagCompilation)
        .is_some_and(is_true);
    t.release_types = strings(tag, ItemKey::MusicBrainzReleaseType, &[';', ',', '/'])
        .into_iter()
        .map(|s| s.to_lowercase())
        .collect();
    t.mb_release_id = text(tag, ItemKey::MusicBrainzReleaseId);
    t.label = text(tag, ItemKey::Label).or_else(|| text(tag, ItemKey::Publisher));
    t.isrc = text(tag, ItemKey::Isrc);
    t.barcode = text(tag, ItemKey::Barcode);
    t.release_date = [ItemKey::ReleaseDate, ItemKey::RecordingDate, ItemKey::Year]
        .into_iter()
        .find_map(|k| text(tag, k));
    Ok(())
}

fn is_true(v: &str) -> bool {
    matches!(v.trim(), "1" | "true" | "True" | "TRUE" | "yes")
}

fn text(tag: &Tag, key: ItemKey) -> Option<String> {
    tag.get_string(key)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// All values for `key`, split on NUL (ID3v2.4) and `extra` separators,
/// trimmed and de-duplicated in order.
fn strings(tag: &Tag, key: ItemKey, extra: &[char]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in tag.get_strings(key) {
        for part in v.split(|c| c == '\0' || extra.contains(&c)) {
            let part = part.trim();
            if !part.is_empty() && !out.iter().any(|o| o == part) {
                out.push(part.to_owned());
            }
        }
    }
    out
}

fn first_non_empty(tag: &Tag, keys: &[ItemKey], extra: &[char]) -> Vec<String> {
    keys.iter()
        .map(|k| strings(tag, *k, extra))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

/// The stream format from a DSF file's header (DSD chunk, then fmt chunk).
fn dsf_stream(path: &Path) -> std::io::Result<StreamInfo> {
    use std::io::Read;
    let mut head = [0u8; 28 + 52];
    std::fs::File::open(path)?.read_exact(&mut head)?;
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "not a DSF file");
    if &head[0..4] != b"DSD " || &head[28..32] != b"fmt " {
        return Err(bad());
    }
    let u32_at = |o: usize| u32::from_le_bytes(head[o..o + 4].try_into().expect("4 bytes"));
    let u64_at = |o: usize| u64::from_le_bytes(head[o..o + 8].try_into().expect("8 bytes"));
    let channels = u32_at(28 + 24);
    let rate = u32_at(28 + 28);
    let samples = u64_at(28 + 36);
    if rate == 0 {
        return Err(bad());
    }
    Ok(StreamInfo {
        codec: "DSD",
        lossless: true,
        sample_rate: Some(rate),
        bit_depth: Some(1),
        channels: Some(channels),
        bitrate: Some(((rate as u64 * channels as u64) / 1000) as u32),
        duration_ms: samples * 1000 / rate as u64,
    })
}

fn codec_from_extension(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("flac") => "FLAC",
        Some("mp3") => "MP3",
        Some("m4a" | "alac") => "AAC",
        Some("wav") => "WAV",
        Some("aif" | "aiff") => "AIFF",
        Some("opus") => "Opus",
        Some("ogg" | "oga") => "Vorbis",
        Some("dsf" | "dff") => "DSD",
        Some("wv") => "WavPack",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A FLAC file with no audio frames: STREAMINFO and Vorbis comments.
    fn flac(path: &Path, comments: &[&str]) {
        let mut b = b"fLaC".to_vec();
        b.extend_from_slice(&[0, 0, 0, 34]); // STREAMINFO
        b.extend_from_slice(&4096u16.to_be_bytes());
        b.extend_from_slice(&4096u16.to_be_bytes());
        b.extend_from_slice(&[0; 6]); // frame sizes unknown
        let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36); // 2 ch, 16 bit
        b.extend_from_slice(&packed.to_be_bytes());
        b.extend_from_slice(&[0; 16]); // MD5
        let mut vc = Vec::new();
        vc.extend_from_slice(&4u32.to_le_bytes());
        vc.extend_from_slice(b"test");
        vc.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for c in comments {
            vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
            vc.extend_from_slice(c.as_bytes());
        }
        b.push(0x80 | 4); // last block: VORBIS_COMMENT
        b.extend_from_slice(&(vc.len() as u32).to_be_bytes()[1..]);
        b.extend_from_slice(&vc);
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn reads_preemphasis_from_flac() {
        let dir = tempfile::tempdir().unwrap();
        let flagged = dir.path().join("a.flac");
        flac(&flagged, &["TITLE=Flagged", "PREEMPHASIS=1"]);
        let plain = dir.path().join("b.flac");
        flac(&plain, &["TITLE=Plain"]);

        let t = read_path(&flagged);
        assert_eq!(t.error, None);
        assert_eq!(t.title, "Flagged");
        assert_eq!(t.stream.codec, "FLAC");
        assert!(t.preemphasis);
        let t = read_path(&plain);
        assert_eq!(t.title, "Plain");
        assert!(!t.preemphasis);
    }

    #[test]
    fn reads_dsf_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.dsf");
        let mut b = Vec::new();
        b.extend_from_slice(b"DSD ");
        b.extend_from_slice(&28u64.to_le_bytes());
        b.extend_from_slice(&[0; 16]);
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&52u64.to_le_bytes());
        for v in [1u32, 0, 2, 2, 5_644_800, 1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&(5_644_800u64 * 3).to_le_bytes()); // 3 s of DSD128
        b.extend_from_slice(&[0; 8]);
        std::fs::write(&path, b).unwrap();
        let s = dsf_stream(&path).unwrap();
        assert_eq!(s.codec, "DSD");
        assert_eq!(s.sample_rate, Some(5_644_800));
        assert_eq!(s.channels, Some(2));
        assert_eq!(s.duration_ms, 3000);
        let q = crate::Quality {
            codec: "DSD".into(),
            lossless: true,
            sample_rate: s.sample_rate,
            bit_depth: s.bit_depth,
        };
        assert_eq!(q.to_string(), "DSD128");
        assert!(dsf_stream(&dir.path().join("missing.dsf")).is_err());
    }
}
