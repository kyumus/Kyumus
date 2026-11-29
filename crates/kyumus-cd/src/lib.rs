//! Bit-perfect CD reading for Kyumus: the disc's table of contents and
//! subcode data, secure audio reads through cdparanoia with the drive's
//! read offset corrected, disc IDs, and AccurateRip verification.

pub mod accuraterip;
pub mod disc;
pub mod ids;
pub mod meta;
pub mod musicbrainz;
pub mod offsets;
pub mod rip;
mod sys;

pub use disc::{CdText, Disc, DriveInfo, Toc, Track};
pub use meta::{AlbumMeta, Credit, TrackMeta};
pub use sys::ReadEvents;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no CD drive there")]
    NoDrive,
    #[error("no disc in the drive")]
    NoDisc,
    #[error("the disc has no audio tracks")]
    NotAudio,
    #[error("the disc has no track {0}")]
    NoTrack(u8),
    #[error("{0}")]
    Drive(String),
    #[error("network: {0}")]
    Net(String),
    /// MusicBrainz kept answering 503 or 429 (overloaded, or rate limiting).
    #[error("MusicBrainz is busy; try again in a minute")]
    Busy,
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, Error>;

/// CD drives on this system (`/dev/sr0`, `/dev/sr1`, …).
pub fn drives() -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.strip_prefix("sr")
                    .is_some_and(|d| d.parse::<u32>().is_ok())
            })
        })
        .collect();
    v.sort();
    v
}
