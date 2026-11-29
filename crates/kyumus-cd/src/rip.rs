//! Reading audio securely, with the drive's read offset corrected.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::accuraterip::frame;
use crate::disc::{FRAMES_PER_SECTOR, Toc};
use crate::sys::{Paranoia, ReadEvents};
use crate::{Error, Result};

/// How often paranoia may re-read one sector before giving up on it and
/// keeping its best read (the sector is then reported as suspect).
pub const DEFAULT_RETRIES: u32 = 20;

/// Frames read from the disc, and what it took to read them.
#[derive(Debug, Clone, Default)]
pub struct Read {
    /// Stereo frames, packed as AccurateRip reads them (see [`frame`]).
    pub frames: Vec<u32>,
    pub events: ReadEvents,
    /// Sectors that never read the same twice: kept as best read, but not
    /// verified. Counted from the start of the disc.
    pub suspect: Vec<i32>,
    /// Frames outside the disc (before its start or past its end) that the
    /// drive couldn't read and were filled with silence.
    pub zero_filled: usize,
}

pub struct Reader {
    paranoia: Paranoia,
    /// One past the last readable sector.
    end: i32,
}

impl Reader {
    pub fn open(path: &Path, toc: &Toc) -> Result<Self> {
        Ok(Self {
            paranoia: Paranoia::open(path).map_err(Error::Drive)?,
            end: toc.leadout,
        })
    }

    /// Read `len` frames starting at frame `start` (counted from the start
    /// of the disc's first sector, before offset correction). Frames the
    /// drive can't reach are zero-filled. `progress` gets (done, total).
    pub fn read_frames(
        &mut self,
        start: i64,
        len: usize,
        retries: u32,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Read> {
        let mut out = Read {
            frames: vec![0; len],
            ..Read::default()
        };
        let end = start + len as i64;
        let first = start.div_euclid(FRAMES_PER_SECTOR).max(0) as i32;
        let last =
            ((end + FRAMES_PER_SECTOR - 1).div_euclid(FRAMES_PER_SECTOR) as i32).min(self.end);
        out.zero_filled = (0..len as i64)
            .filter(|i| {
                let f = start + i;
                f < 0 || f >= i64::from(self.end) * FRAMES_PER_SECTOR
            })
            .count();
        if first >= last {
            return Ok(out);
        }
        if !self.paranoia.seek(first) {
            return Err(Error::Drive(format!("cannot seek to sector {first}")));
        }
        let total = (last - first) as usize;
        for (done, sector) in (first..last).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let (samples, events) = self
                .paranoia
                .read(retries)
                .ok_or_else(|| Error::Drive(format!("read failed at sector {sector}")))?;
            let e = &mut out.events;
            e.fixed += events.fixed;
            e.skipped += events.skipped;
            e.read_errors += events.read_errors;
            e.cache_errors += events.cache_errors;
            if events.skipped > 0 || events.read_errors > 0 {
                out.suspect.push(sector);
            }
            let base = i64::from(sector) * FRAMES_PER_SECTOR;
            for (k, pair) in samples.as_chunks::<2>().0.iter().enumerate() {
                let at = base + k as i64 - start;
                if (0..len as i64).contains(&at) {
                    out.frames[at as usize] = frame(pair[0], pair[1]);
                }
            }
            progress(done + 1, total);
        }
        Ok(out)
    }

    /// Read one track with the drive's read `offset` (frames, AccurateRip's
    /// sign convention) corrected.
    pub fn read_track(
        &mut self,
        toc: &Toc,
        number: u8,
        offset: i32,
        retries: u32,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Read> {
        let track = toc.track(number).ok_or(Error::NoTrack(number))?;
        let sectors = toc.track_sectors(number).ok_or(Error::NoTrack(number))?;
        let start = i64::from(track.start) * FRAMES_PER_SECTOR + i64::from(offset);
        let len = sectors as usize * FRAMES_PER_SECTOR as usize;
        self.read_frames(start, len, retries, cancel, progress)
    }
}

/// Write frames as a 16-bit/44.1 kHz stereo WAV file.
pub fn write_wav(path: &Path, frames: &[u32]) -> std::io::Result<()> {
    use std::io::Write;
    let data = (frames.len() * 4) as u32;
    let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // PCM
    w.write_all(&2u16.to_le_bytes())?; // channels
    w.write_all(&44_100u32.to_le_bytes())?;
    w.write_all(&(44_100u32 * 4).to_le_bytes())?;
    w.write_all(&4u16.to_le_bytes())?; // block align
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data.to_le_bytes())?;
    for f in frames {
        w.write_all(&f.to_le_bytes())?;
    }
    w.flush()
}
