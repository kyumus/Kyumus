//! Disc identifiers computed from the table of contents: MusicBrainz's
//! disc ID, the old FreeDB/CDDB ID, and AccurateRip's IDs.

use sha1::{Digest, Sha1};

use crate::disc::Toc;

/// The 2-second lead-in that TOC addresses (LBAs) include and sector
/// numbers here (LSNs) don't.
const LEAD_IN: i32 = 150;

/// MusicBrainz's disc ID: base64 of the SHA-1 of the audio TOC, with the
/// `.`, `_` and `-` substitutions MusicBrainz uses so it fits in a URL.
pub fn musicbrainz(toc: &Toc) -> String {
    let audio: Vec<_> = toc.audio_tracks().collect();
    let first = audio.first().map_or(1, |t| t.number);
    let last = audio.last().map_or(0, |t| t.number);
    let mut s = format!("{first:02X}{last:02X}{:08X}", toc.audio_leadout() + LEAD_IN);
    for i in 1..=99u8 {
        let offset = audio
            .iter()
            .find(|t| t.number == i)
            .map_or(0, |t| t.start + LEAD_IN);
        s.push_str(&format!("{offset:08X}"));
    }
    let digest = Sha1::digest(s.as_bytes());
    base64_musicbrainz(&digest)
}

/// The TOC in the form MusicBrainz's lookup and submission URLs take:
/// first track, track count, lead-out, then each track's offset.
pub fn musicbrainz_toc(toc: &Toc) -> String {
    let audio: Vec<_> = toc.audio_tracks().collect();
    let mut parts = vec![
        audio.first().map_or(1, |t| t.number).to_string(),
        audio.len().to_string(),
        (toc.audio_leadout() + LEAD_IN).to_string(),
    ];
    parts.extend(audio.iter().map(|t| (t.start + LEAD_IN).to_string()));
    parts.join("+")
}

fn base64_musicbrainz(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('-');
            }
        }
    }
    out
}

/// The FreeDB/CDDB disc ID (all tracks, data ones included).
pub fn freedb(toc: &Toc) -> u32 {
    let digit_sum = |mut n: i32| {
        let mut s = 0;
        while n > 0 {
            s += n % 10;
            n /= 10;
        }
        s
    };
    let n: i32 = toc
        .tracks
        .iter()
        .map(|t| digit_sum((t.start + LEAD_IN) / 75))
        .sum();
    let first = toc.tracks.first().map_or(0, |t| t.start);
    let length = (toc.leadout + LEAD_IN) / 75 - (first + LEAD_IN) / 75;
    ((n % 0xff) as u32) << 24 | (length as u32) << 8 | toc.tracks.len() as u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccurateRipId {
    pub tracks: u8,
    pub id1: u32,
    pub id2: u32,
    pub cddb: u32,
}

impl AccurateRipId {
    pub fn new(toc: &Toc) -> Self {
        let audio: Vec<_> = toc.audio_tracks().collect();
        let (mut id1, mut id2) = (0u32, 0u32);
        for t in &audio {
            let offset = t.start as u32;
            id1 = id1.wrapping_add(offset);
            id2 = id2.wrapping_add(offset.max(1).wrapping_mul(u32::from(t.number)));
        }
        let leadout = toc.audio_leadout() as u32;
        id1 = id1.wrapping_add(leadout);
        id2 = id2.wrapping_add(leadout.wrapping_mul(audio.len() as u32 + 1));
        Self {
            tracks: audio.len() as u8,
            id1,
            id2,
            cddb: freedb(toc),
        }
    }

    /// The `dBAR-…` file name, as used in the database URL and in logs.
    pub fn name(&self) -> String {
        format!(
            "dBAR-{:03}-{:08x}-{:08x}-{:08x}",
            self.tracks, self.id1, self.id2, self.cddb
        )
    }

    pub fn url(&self) -> String {
        format!(
            "http://www.accuraterip.com/accuraterip/{:x}/{:x}/{:x}/{}.bin",
            self.id1 & 0xf,
            self.id1 >> 4 & 0xf,
            self.id1 >> 8 & 0xf,
            self.name()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disc::tests::toc;

    /// libdiscid's test disc: first 1, last 6, lead-out 95462 (LBA).
    fn libdiscid_disc() -> Toc {
        let lba = [150, 15363, 32314, 46592, 63414, 80489];
        toc(&lba.map(|o| o - LEAD_IN), 95462 - LEAD_IN)
    }

    #[test]
    fn musicbrainz_disc_id_matches_libdiscid() {
        assert_eq!(
            musicbrainz(&libdiscid_disc()),
            "49HHV7Eb8UKF3aQiNmu1GR8vKTY-"
        );
    }

    #[test]
    fn musicbrainz_toc_string() {
        assert_eq!(
            musicbrainz_toc(&libdiscid_disc()),
            "1+6+95462+150+15363+32314+46592+63414+80489"
        );
    }

    #[test]
    fn freedb_id_has_track_count_and_length() {
        let id = freedb(&libdiscid_disc());
        assert_eq!(id & 0xff, 6);
        // (95462 - 150) / 75 = 1270 s, less the first track's 2 s start.
        assert_eq!(id >> 8 & 0xffff, 95462 / 75 - 150 / 75);
    }

    #[test]
    fn accuraterip_url_uses_the_low_nibbles_of_id1() {
        let id = AccurateRipId {
            tracks: 3,
            id1: 0x0012_3abc,
            id2: 1,
            cddb: 2,
        };
        assert_eq!(
            id.url(),
            "http://www.accuraterip.com/accuraterip/c/b/a/dBAR-003-00123abc-00000001-00000002.bin"
        );
    }
}
