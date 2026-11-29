//! Drive read offsets: finding one from a disc AccurateRip knows, and
//! remembering it per drive model.
//!
//! A single disc can match at more than one offset (another pressing of
//! the same album is shifted). The offset nearest zero is taken first; it
//! counts as confirmed once a second, different disc matches at it too.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::accuraterip::{self, Record};
use crate::disc::{Disc, DriveInfo, FRAMES_PER_SECTOR};
use crate::rip::Reader;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub offset: i32,
    /// MusicBrainz disc IDs that matched at this offset.
    #[serde(default)]
    pub discs: Vec<String>,
    /// Typed in by the user: never replaced by calibration.
    #[serde(default)]
    pub manual: bool,
}

impl Known {
    /// Set by hand, or found on two different discs.
    pub fn confirmed(&self) -> bool {
        self.manual || self.discs.len() >= 2
    }
}

/// Offsets per drive, keyed by "vendor model".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offsets(pub BTreeMap<String, Known>);

pub fn drive_key(d: &DriveInfo) -> String {
    format!("{} {}", d.vendor.trim(), d.model.trim())
}

impl Offsets {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, path)
    }

    pub fn get(&self, drive: &DriveInfo) -> Option<&Known> {
        self.0.get(&drive_key(drive))
    }

    pub fn set_manual(&mut self, drive: &DriveInfo, offset: i32) {
        self.0.insert(
            drive_key(drive),
            Known {
                offset,
                discs: Vec::new(),
                manual: true,
            },
        );
    }

    /// Record that `disc_id` matched AccurateRip at each of `found`
    /// (offset, confidence). Returns the offset now in use.
    pub fn learn(&mut self, drive: &DriveInfo, disc_id: &str, found: &[(i32, u32)]) -> Option<i32> {
        let key = drive_key(drive);
        match self.0.get_mut(&key) {
            Some(k) if k.manual => {}
            Some(k) if found.iter().any(|(o, _)| *o == k.offset) => {
                if !k.discs.iter().any(|d| d == disc_id) {
                    k.discs.push(disc_id.to_owned());
                }
            }
            // A guess from one disc that this disc contradicts: guess again.
            Some(k) if !k.confirmed() && !found.is_empty() => {
                *k = Known {
                    offset: nearest_zero(found),
                    discs: vec![disc_id.to_owned()],
                    manual: false,
                };
            }
            Some(_) => {}
            None if !found.is_empty() => {
                self.0.insert(
                    key.clone(),
                    Known {
                        offset: nearest_zero(found),
                        discs: vec![disc_id.to_owned()],
                        manual: false,
                    },
                );
            }
            None => {}
        }
        self.0.get(&key).map(|k| k.offset)
    }
}

fn nearest_zero(found: &[(i32, u32)]) -> i32 {
    found
        .iter()
        .map(|(o, _)| *o)
        .min_by_key(|o| (o.abs(), *o))
        .unwrap_or(0)
}

/// Find the drive's offset by reading one track AccurateRip knows and
/// sliding its checksum. Returns every (offset, confidence) that matches.
pub fn calibrate(
    device: &Path,
    disc: &Disc,
    record: &Record,
    track: Option<u8>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Vec<(i32, u32)>> {
    let toc = &disc.toc;
    let audio: Vec<u8> = toc.audio_tracks().map(|t| t.number).collect();
    if audio.len() < 3 {
        return Err(Error::Drive(
            "need a disc with at least three audio tracks".into(),
        ));
    }
    // A middle track: neither the first nor the last, whose checksums
    // skip samples at the disc's edges.
    let candidates: Vec<usize> = match track {
        Some(n) => vec![
            audio
                .iter()
                .position(|&a| a == n)
                .ok_or(Error::NoTrack(n))?
                + 1,
        ],
        None => (2..audio.len()).collect(),
    };
    let position = candidates
        .iter()
        .copied()
        .filter(|&p| p > 1 && p < audio.len())
        .filter(|&p| record.entries(p).next().is_some())
        // Prefer a short track near the middle: quicker to read.
        .min_by_key(|&p| {
            let n = audio[p - 1];
            toc.track_sectors(n).unwrap_or(i32::MAX)
                + (p as i32 - audio.len() as i32 / 2).abs() * 750
        })
        .ok_or_else(|| Error::Drive("AccurateRip has no checksums for a middle track".into()))?;
    let number = audio[position - 1];
    let entries: Vec<_> = record.entries(position).collect();
    // Offsets of real drives fall well within ±10 sectors.
    let margin = 10 * FRAMES_PER_SECTOR as usize;
    let t = toc.track(number).ok_or(Error::NoTrack(number))?;
    let len = toc.track_sectors(number).ok_or(Error::NoTrack(number))? as usize
        * FRAMES_PER_SECTOR as usize;
    let mut reader = Reader::open(device, toc)?;
    let read = reader.read_frames(
        i64::from(t.start) * FRAMES_PER_SECTOR - margin as i64,
        len + 2 * margin,
        crate::rip::DEFAULT_RETRIES,
        cancel,
        progress,
    )?;
    Ok(accuraterip::find_offsets(
        &read.frames,
        margin,
        len,
        &entries,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive() -> DriveInfo {
        DriveInfo {
            vendor: "HL-DT-ST".into(),
            model: "DVDRAM GT32N".into(),
            revision: "AS01".into(),
        }
    }

    #[test]
    fn learns_and_confirms_an_offset() {
        let mut o = Offsets::default();
        let d = drive();
        assert_eq!(o.learn(&d, "disc-a", &[(1902, 23), (103, 18)]), Some(103));
        assert!(!o.get(&d).unwrap().confirmed());
        // The same disc again doesn't confirm it.
        o.learn(&d, "disc-a", &[(103, 18)]);
        assert!(!o.get(&d).unwrap().confirmed());
        assert_eq!(o.learn(&d, "disc-b", &[(103, 5)]), Some(103));
        assert!(o.get(&d).unwrap().confirmed());
        // Once confirmed, a disc that disagrees doesn't change it.
        assert_eq!(o.learn(&d, "disc-c", &[(667, 2)]), Some(103));
    }

    #[test]
    fn an_unconfirmed_guess_is_replaced() {
        let mut o = Offsets::default();
        let d = drive();
        o.learn(&d, "a", &[(-30, 2)]);
        assert_eq!(o.learn(&d, "b", &[(103, 9), (6, 1)]), Some(6));
    }

    #[test]
    fn manual_offsets_stay() {
        let mut o = Offsets::default();
        let d = drive();
        o.set_manual(&d, 6);
        assert_eq!(o.learn(&d, "a", &[(103, 9)]), Some(6));
        assert!(o.get(&d).unwrap().confirmed());
    }
}
