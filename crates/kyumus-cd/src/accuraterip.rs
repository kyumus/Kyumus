//! AccurateRip: per-track checksums of the ripped audio, compared with the
//! checksums other people's rips of the same disc produced.

use std::time::Duration;

use crate::ids::AccurateRipId;
use crate::{Error, Result};

/// Checksums skip the first five sectors of the first track and the last
/// five of the last, which drives with different offsets can't all read.
const EDGE: usize = 5 * 588;

const USER_AGENT: &str = concat!(
    "Kyumus/",
    env!("CARGO_PKG_VERSION"),
    " (local music player)"
);

/// A stereo frame as AccurateRip sees it: the 4 bytes of a little-endian
/// 16-bit left/right pair, read as one little-endian 32-bit word.
pub fn frame(left: i16, right: i16) -> u32 {
    u32::from(left as u16) | u32::from(right as u16) << 16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Checksums {
    pub v1: u32,
    pub v2: u32,
}

/// The v1 and v2 checksums of one track's frames.
pub fn checksums(frames: &[u32], first: bool, last: bool) -> Checksums {
    let start = if first { EDGE - 1 } else { 0 };
    let end = if last {
        frames.len().saturating_sub(EDGE)
    } else {
        frames.len()
    };
    let (mut v1, mut v2) = (0u32, 0u32);
    for (i, &f) in frames.iter().enumerate().take(end).skip(start) {
        let m = i as u32 + 1;
        v1 = v1.wrapping_add(m.wrapping_mul(f));
        let p = u64::from(f) * u64::from(m);
        v2 = v2.wrapping_add((p >> 32) as u32).wrapping_add(p as u32);
    }
    Checksums { v1, v2 }
}

/// One submitted rip's checksum for a track, and how many rips agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub confidence: u8,
    pub crc: u32,
}

/// The database's record of a disc: one or more sets of per-track entries
/// (different pressings, and v1 and v2 checksums, come as separate sets).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub sets: Vec<Vec<Entry>>,
}

/// How a ripped track compares with the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// Matches; `confidence` is how many submitted rips agree.
    V2 {
        confidence: u32,
    },
    V1 {
        confidence: u32,
    },
    /// The disc is in the database, but nothing matches this track.
    NoMatch,
}

impl Record {
    /// Parse a `dBAR-…bin` file: repeated chunks of a 13-byte header
    /// (track count, then the three disc IDs) and 9 bytes per track
    /// (confidence, checksum, and the checksum of frame 450).
    pub fn parse(bytes: &[u8], id: &AccurateRipId) -> Result<Self> {
        let mut sets = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let corrupt = || Error::Net("malformed AccurateRip response".into());
            let header = rest.get(..13).ok_or_else(corrupt)?;
            let tracks = usize::from(header[0]);
            let word =
                |b: &[u8], at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
            if tracks != usize::from(id.tracks)
                || word(header, 1) != id.id1
                || word(header, 5) != id.id2
                || word(header, 9) != id.cddb
            {
                return Err(Error::Net("AccurateRip answered for another disc".into()));
            }
            let body = rest.get(13..13 + 9 * tracks).ok_or_else(corrupt)?;
            sets.push(
                body.chunks(9)
                    .map(|c| Entry {
                        confidence: c[0],
                        crc: word(c, 1),
                    })
                    .collect(),
            );
            rest = &rest[13 + 9 * tracks..];
        }
        Ok(Self { sets })
    }

    /// Every checksum recorded for a track (1-based position among the
    /// audio tracks).
    pub fn entries(&self, position: usize) -> impl Iterator<Item = Entry> + '_ {
        self.sets
            .iter()
            .filter_map(move |s| s.get(position.checked_sub(1)?).copied())
            .filter(|e| e.confidence > 0)
    }

    pub fn verify(&self, position: usize, sums: Checksums) -> Match {
        let total = |crc: u32| -> u32 {
            self.entries(position)
                .filter(|e| e.crc == crc)
                .map(|e| u32::from(e.confidence))
                .sum()
        };
        match (total(sums.v2), total(sums.v1)) {
            (c, _) if c > 0 && sums.v2 != 0 => Match::V2 { confidence: c },
            (_, c) if c > 0 && sums.v1 != 0 => Match::V1 { confidence: c },
            _ => Match::NoMatch,
        }
    }
}

/// Fetch a disc's record. `None` if AccurateRip doesn't know the disc.
pub fn fetch(id: &AccurateRipId) -> Result<Option<Record>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    match agent.get(id.url()).call() {
        Ok(mut r) => {
            let bytes = r
                .body_mut()
                .read_to_vec()
                .map_err(|e| Error::Net(e.to_string()))?;
            Record::parse(&bytes, id).map(Some)
        }
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(Error::Net(e.to_string())),
    }
}

/// Find the drive's read offset from one track whose AccurateRip checksums
/// are known. `raw` is the track read with no offset correction plus
/// `margin` frames either side; `len` is the track's length in frames.
/// Returns every offset (in frames, AccurateRip's sign convention) whose v1
/// checksum matches, with its confidence. Use a track that is neither the
/// first nor the last: their checksums skip the edges, these don't.
pub fn find_offsets(raw: &[u32], margin: usize, len: usize, entries: &[Entry]) -> Vec<(i32, u32)> {
    assert!(raw.len() >= len + 2 * margin, "raw read too short");
    let n = len as u32;
    // Window starting at `b`: s = Σ (i+1)·x[b+i], t = Σ x[b+i].
    let (mut s, mut t) = (0u32, 0u32);
    for (i, &x) in raw[..len].iter().enumerate() {
        s = s.wrapping_add((i as u32 + 1).wrapping_mul(x));
        t = t.wrapping_add(x);
    }
    let mut found = Vec::new();
    for b in 0..=2 * margin {
        let confidence: u32 = entries
            .iter()
            .filter(|e| e.crc == s)
            .map(|e| u32::from(e.confidence))
            .sum();
        if confidence > 0 {
            found.push((b as i32 - margin as i32, confidence));
        }
        if b < 2 * margin {
            let out = raw[b];
            let inn = raw[b + len];
            s = s.wrapping_sub(t).wrapping_add(n.wrapping_mul(inn));
            t = t.wrapping_sub(out).wrapping_add(inn);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u32) -> Vec<u32> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x
            })
            .collect()
    }

    #[test]
    fn checksums_weight_each_frame_by_position() {
        let f = [3, 5, 7];
        let c = checksums(&f, false, false);
        assert_eq!(c.v1, 3 + 2 * 5 + 3 * 7);
        assert_eq!(c.v2, c.v1, "no overflow, so v2 = v1");
    }

    #[test]
    fn first_and_last_tracks_skip_five_sectors() {
        let mut f = vec![0u32; 3 * EDGE];
        f[EDGE - 2] = 1; // skipped on a first track
        f[EDGE - 1] = 1; // counted
        f[3 * EDGE - EDGE] = 1; // skipped on a last track
        assert_eq!(
            checksums(&f, true, false).v1,
            EDGE as u32 + (2 * EDGE + 1) as u32
        );
        assert_eq!(
            checksums(&f, false, true).v1,
            (EDGE - 1) as u32 + EDGE as u32
        );
        assert_eq!(checksums(&f, true, true).v1, EDGE as u32);
    }

    #[test]
    fn v2_folds_the_high_word_back_in() {
        let f = [u32::MAX, u32::MAX];
        let c = checksums(&f, false, false);
        let p1 = u64::from(u32::MAX);
        let p2 = u64::from(u32::MAX) * 2;
        let want = ((p1 >> 32) as u32)
            .wrapping_add(p1 as u32)
            .wrapping_add((p2 >> 32) as u32)
            .wrapping_add(p2 as u32);
        assert_eq!(c.v2, want);
    }

    #[test]
    fn frame_packs_left_low_right_high() {
        assert_eq!(frame(1, -1), 0xffff_0001);
    }

    #[test]
    fn finds_the_offset_a_track_was_read_at() {
        let (len, margin, offset) = (20_000, 1_500, 667i32);
        let raw = noise(len + 2 * margin, 7);
        let start = (margin as i32 + offset) as usize;
        let crc = checksums(&raw[start..start + len], false, false).v1;
        let found = find_offsets(
            &raw,
            margin,
            len,
            &[Entry {
                confidence: 12,
                crc,
            }],
        );
        assert_eq!(found, vec![(offset, 12)]);
    }

    #[test]
    fn parses_and_verifies_a_record() {
        let id = AccurateRipId {
            tracks: 2,
            id1: 1,
            id2: 2,
            cddb: 3,
        };
        let mut bytes = vec![2u8];
        for w in [1u32, 2, 3] {
            bytes.extend(w.to_le_bytes());
        }
        for (conf, crc) in [(5u8, 0xaaaa_aaaau32), (4, 0xbbbb_bbbb)] {
            bytes.push(conf);
            bytes.extend(crc.to_le_bytes());
            bytes.extend(0u32.to_le_bytes());
        }
        let r = Record::parse(&bytes, &id).unwrap();
        assert_eq!(
            r.verify(
                1,
                Checksums {
                    v1: 0xaaaa_aaaa,
                    v2: 0x1234
                }
            ),
            Match::V1 { confidence: 5 }
        );
        assert_eq!(
            r.verify(
                2,
                Checksums {
                    v1: 1,
                    v2: 0xbbbb_bbbb
                }
            ),
            Match::V2 { confidence: 4 }
        );
        assert_eq!(r.verify(2, Checksums { v1: 1, v2: 2 }), Match::NoMatch);
        let other = AccurateRipId { id1: 9, ..id };
        assert!(Record::parse(&bytes, &other).is_err());
    }
}
