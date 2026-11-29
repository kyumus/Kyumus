//! What a disc says about itself: its table of contents, subcode data
//! (catalogue number, ISRCs, flags) and CD-Text. No network needed.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::sys::Device;
use crate::{Error, Result};

/// Sectors per second of audio.
pub const SECTORS_PER_SECOND: i32 = 75;
/// Stereo frames (sample pairs) per sector.
pub const FRAMES_PER_SECTOR: i64 = 588;
/// Sectors between sessions on a multisession (enhanced) CD: the gap that
/// separates the last audio track from a data track that follows it.
pub const SESSION_GAP: i32 = 11_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub number: u8,
    /// First sector, counted from the start of the program area (no lead-in).
    pub start: i32,
    pub audio: bool,
    pub preemphasis: Option<bool>,
    pub copy_permitted: Option<bool>,
    pub channels: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Toc {
    pub tracks: Vec<Track>,
    /// First sector after the last track.
    pub leadout: i32,
}

impl Toc {
    pub fn first(&self) -> u8 {
        self.tracks.first().map_or(1, |t| t.number)
    }

    pub fn last(&self) -> u8 {
        self.tracks.last().map_or(0, |t| t.number)
    }

    pub fn track(&self, number: u8) -> Option<&Track> {
        self.tracks.iter().find(|t| t.number == number)
    }

    /// The audio tracks; on an enhanced CD the data track that follows them
    /// is left out.
    pub fn audio_tracks(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(|t| t.audio)
    }

    /// Where the audio ends. On an enhanced CD (audio, then a data session)
    /// that is the data track's start less the gap between sessions; this is
    /// the lead-out MusicBrainz and AccurateRip use for such discs.
    pub fn audio_leadout(&self) -> i32 {
        match self.tracks.last() {
            Some(t) if !t.audio && self.tracks.iter().any(|t| t.audio) => t.start - SESSION_GAP,
            _ => self.leadout,
        }
    }

    /// One past a track's last sector.
    pub fn track_end(&self, number: u8) -> Option<i32> {
        let i = self.tracks.iter().position(|t| t.number == number)?;
        let track = &self.tracks[i];
        Some(match self.tracks.get(i + 1) {
            Some(next) if track.audio && !next.audio => self.audio_leadout(),
            Some(next) => next.start,
            None => self.leadout,
        })
    }

    pub fn track_sectors(&self, number: u8) -> Option<i32> {
        Some(self.track_end(number)? - self.track(number)?.start)
    }

    /// Audio before track 1 (a hidden track in the pregap), in sectors.
    pub fn hidden_pregap(&self) -> i32 {
        self.tracks.first().map_or(0, |t| t.start)
    }
}

/// CD-Text, as `cdtext_field_t` numbers to strings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdText {
    pub title: Option<String>,
    pub performer: Option<String>,
    pub songwriter: Option<String>,
    pub composer: Option<String>,
    pub arranger: Option<String>,
    pub message: Option<String>,
    pub genre: Option<String>,
    pub isrc: Option<String>,
    pub upc_ean: Option<String>,
    pub disc_id: Option<String>,
}

impl CdText {
    fn set(&mut self, field: u8, v: String) {
        let slot = match field {
            0 => &mut self.title,
            1 => &mut self.performer,
            2 => &mut self.songwriter,
            3 => &mut self.composer,
            4 => &mut self.message,
            5 => &mut self.arranger,
            6 => &mut self.isrc,
            7 => &mut self.upc_ean,
            8 => &mut self.genre,
            9 => &mut self.disc_id,
            _ => return,
        };
        *slot = Some(v);
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveInfo {
    pub vendor: String,
    pub model: String,
    pub revision: String,
}

impl DriveInfo {
    /// "VENDOR - MODEL", the form AccurateRip's drive offset list uses.
    pub fn accuraterip_name(&self) -> String {
        format!("{} - {}", self.vendor, self.model)
    }
}

/// Everything read from a disc without touching the audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disc {
    pub toc: Toc,
    /// Media catalogue number: the disc's UPC/EAN barcode, when mastered in.
    pub mcn: Option<String>,
    pub isrcs: BTreeMap<u8, String>,
    /// CD-Text for the whole disc.
    pub cdtext: CdText,
    pub track_cdtext: BTreeMap<u8, CdText>,
    pub drive: Option<DriveInfo>,
}

/// A catalogue number or ISRC of all zeros means "none".
fn meaningful(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty() && t.chars().any(|c| c != '0')).then(|| t.to_owned())
}

impl Disc {
    /// Read the disc in the drive at `path` (e.g. `/dev/sr0`). Reading
    /// ISRCs asks the drive about every track, so this takes a few seconds.
    /// Everything about the disc: [`read_toc`](Self::read_toc), then
    /// [`read_codes`](Self::read_codes).
    pub fn read(path: &Path) -> Result<Self> {
        let mut disc = Self::read_toc(path)?;
        disc.read_codes(path)?;
        Ok(disc)
    }

    /// The table of contents, catalogue number and drive: a fraction of a
    /// second. ISRCs and CD-Text are left empty.
    pub fn read_toc(path: &Path) -> Result<Self> {
        let dev = Device::open(path).ok_or(Error::NoDrive)?;
        let (first, last) = dev.track_range().ok_or(Error::NoDisc)?;
        let mut tracks = Vec::new();
        for n in first..=last {
            tracks.push(Track {
                number: n,
                start: dev.track_start(n).ok_or(Error::NoDisc)?,
                audio: dev.is_audio(n),
                preemphasis: dev.preemphasis(n),
                copy_permitted: dev.copy_permitted(n),
                channels: dev.channels(n),
            });
        }
        let toc = Toc {
            tracks,
            leadout: dev.leadout().ok_or(Error::NoDisc)?,
        };
        if !toc.audio_tracks().any(|_| true) {
            return Err(Error::NotAudio);
        }
        let mcn = dev.mcn().and_then(meaningful);
        let drive = dev.hardware().map(|(vendor, model, revision)| DriveInfo {
            vendor,
            model,
            revision,
        });
        Ok(Self {
            toc,
            mcn,
            isrcs: BTreeMap::new(),
            cdtext: CdText::default(),
            track_cdtext: BTreeMap::new(),
            drive,
        })
    }

    /// ISRCs and CD-Text. Slow: the drive scans for them, about a second
    /// per track, even when the disc has none.
    pub fn read_codes(&mut self, path: &Path) -> Result<()> {
        let mut dev = Device::open(path).ok_or(Error::NoDrive)?;
        self.isrcs = self
            .toc
            .audio_tracks()
            .filter_map(|t| Some((t.number, dev.isrc(t.number).and_then(meaningful)?)))
            .collect();
        self.cdtext = CdText::default();
        self.track_cdtext.clear();
        for (track, field, value) in dev.cdtext() {
            match track {
                0 => self.cdtext.set(field, value),
                n => self.track_cdtext.entry(n).or_default().set(field, value),
            }
        }
        Ok(())
    }
}

/// Open the tray (or ask a USB drive to eject).
pub fn eject(path: &Path) -> bool {
    crate::sys::eject(path)
}

/// Format sectors as m:ss.ff (frames are 1/75 s).
pub fn msf(sectors: i32) -> String {
    let s = sectors.max(0);
    format!(
        "{}:{:02}.{:02}",
        s / SECTORS_PER_SECOND / 60,
        s / SECTORS_PER_SECOND % 60,
        s % SECTORS_PER_SECOND
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn toc(starts: &[i32], leadout: i32) -> Toc {
        Toc {
            tracks: starts
                .iter()
                .enumerate()
                .map(|(i, &start)| Track {
                    number: i as u8 + 1,
                    start,
                    audio: true,
                    preemphasis: Some(false),
                    copy_permitted: Some(false),
                    channels: Some(2),
                })
                .collect(),
            leadout,
        }
    }

    #[test]
    fn enhanced_cd_audio_ends_before_the_session_gap() {
        let mut t = toc(&[0, 20_000, 40_000], 90_000);
        t.tracks[2].audio = false;
        t.tracks[2].start = 60_000;
        assert_eq!(t.audio_leadout(), 60_000 - SESSION_GAP);
        assert_eq!(t.track_end(2), Some(60_000 - SESSION_GAP));
        assert_eq!(t.audio_tracks().count(), 2);
    }

    #[test]
    fn formats_msf() {
        assert_eq!(msf(0), "0:00.00");
        assert_eq!(msf(75 * 61 + 3), "1:01.03");
    }

    #[test]
    fn all_zero_codes_are_none() {
        assert_eq!(meaningful("0000000000000".into()), None);
        assert_eq!(
            meaningful(" 5012345678900 ".into()),
            Some("5012345678900".into())
        );
    }
}
