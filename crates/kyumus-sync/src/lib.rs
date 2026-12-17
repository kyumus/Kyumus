//! Sync between the Kyumus desktop and its phones.
//!
//! The desktop sends music to a paired phone; plays, favourites and
//! playlists come back. Everything here is plain Rust over a byte stream,
//! used by both ends, so the whole conversation is tested with `cargo test`.
//! See `docs/sync-protocol.md` for the protocol in words.
//!
//! - [`identity`]: each device's certificate, and its ID.
//! - [`tls`]: the encrypted connection, pinned by ID.
//! - [`pairing`]: the QR code and the one-time secret it carries.
//! - [`wire`]: frames and messages.
//! - [`paths`]: safe paths for files on the phone.
//! - [`manifest`]: what to send, move and delete.
//! - [`merge`]: playlists edited on both sides.
//! - [`folder`]: the phone's synced files, kept in its Music folder.
//! - [`session`]: one sync, from each end.
//! - [`cable`]: starting each session on a cable cleanly.
//! - `library` (feature `library`): both ends over the Kyumus library.
//! - `copies` (feature `library`): smaller copies, made before sending.
//! - `network` (feature `network`): finding each other on the home network.
//! - `usb` (feature `usb`): cable sync, from the desktop.
//! - `server` (feature `server`): the desktop's sync server.

pub mod cable;
#[cfg(feature = "library")]
pub mod copies;
pub mod folder;
pub mod identity;
#[cfg(feature = "library")]
pub mod library;
pub mod manifest;
pub mod merge;
#[cfg(feature = "network")]
pub mod network;
pub mod pairing;
pub mod paths;
#[cfg(feature = "server")]
pub mod server;
pub mod session;
pub mod tls;
#[cfg(feature = "usb")]
pub mod usb;
pub mod wire;

pub use identity::{DeviceId, Identity};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("encryption: {0}")]
    Tls(#[from] rustls::Error),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("refused: {0}")]
    Refused(String),
    #[error("unsafe path {0:?}")]
    BadPath(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
