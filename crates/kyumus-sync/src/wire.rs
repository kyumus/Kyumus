//! Frames and messages.
//!
//! A frame is a 4-byte big-endian length, a kind byte, then that many bytes:
//! kind 0 is a [`Message`] as JSON, kind 1 is a piece of a file's contents.
//! Messages are small and readable; file data goes as it is.

use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// The protocol version. Both ends must speak the same one.
pub const PROTOCOL: u32 = 1;

/// The largest frame accepted: messages carry whole reports, which for a
/// big phone can run to a few megabytes.
const MAX_FRAME: usize = 64 << 20;

/// File data is sent in pieces of this size.
pub const CHUNK: usize = 256 << 10;

const KIND_MESSAGE: u8 = 0;
const KIND_DATA: u8 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Message {
    // --- pairing (a connection of its own) ---
    /// Phone: "I scanned your code"; `proof` from [`crate::pairing`].
    Pair { name: String, proof: String },
    /// Desktop: the phone is paired.
    Paired { name: String },

    // --- a sync ---
    /// Phone, first: who it is comes from its certificate.
    Hello { protocol: u32, name: String },
    /// Desktop: go ahead.
    Welcome { protocol: u32, name: String },
    /// Either side: no, and why. The connection then closes.
    Refused { reason: String },
    /// Phone: what it holds, and what happened on it.
    Report(Report),
    /// Desktop: what will change.
    Plan(Plan),
    /// Desktop: a file follows, from `offset` (an interrupted one resumes).
    FileStart { file: SendFile, offset: u64 },
    /// Desktop: that file's data is all sent.
    FileEnd,
    /// Phone: the file is in place, its hash checked (`ok`), or not.
    FileDone { sync_id: String, ok: bool },
    /// Desktop: nothing more; the sync is complete.
    Finished,
    /// Phone, after `finished`: keep the connection, and say when there is
    /// something new to sync.
    Wait,
    /// Desktop, while the phone waits: still here.
    Ping,
    /// Phone: still here too. Over a cable, nothing else would tell the
    /// desktop that Kyumus on the phone started over (it reads the pings).
    Pong,
    /// Desktop, while the phone waits: something new; sync again.
    Changed,
}

/// What the phone tells the desktop.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The synced files it has, complete.
    pub files: Vec<HaveFile>,
    /// Files part-received when a sync was interrupted.
    pub partial: Vec<PartialFile>,
    /// Plays and favourites on synced tracks, not yet acknowledged.
    pub events: Vec<PhoneEvent>,
    /// Playlists of synced tracks.
    pub playlists: Vec<Playlist>,
    /// Free space where the files go.
    pub free_bytes: Option<u64>,
    /// Synced files removed on the phone itself, to make room: the desktop
    /// stops sending what they came with. (Newer than protocol 1's first
    /// release; an older desktop ignores it.)
    #[serde(default)]
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HaveFile {
    pub sync_id: String,
    /// Relative to the sync folder (see [`crate::paths`]).
    pub path: String,
    pub size: u64,
    /// SHA-256 of the contents, hex.
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialFile {
    pub sync_id: String,
    /// The hash the whole file will have.
    pub hash: String,
    /// How much of it arrived.
    pub received: u64,
}

/// Something that happened on the phone, to a synced track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneEvent {
    /// The phone's own count, rising: the desktop acknowledges up to one.
    pub seq: u64,
    /// When, unix seconds (the phone's clock).
    pub at: i64,
    pub sync_id: String,
    pub kind: EventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    Played,
    Favourite,
    NotFavourite,
}

/// A playlist, its entries as sync IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    /// Stable across both devices.
    pub id: String,
    pub name: String,
    pub entries: Vec<String>,
}

/// What the desktop will do, in order: deletions, then moves, then the
/// files (each its own [`Message::FileStart`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub delete: Vec<String>,
    pub moves: Vec<Move>,
    pub send: Vec<SendFile>,
    /// The phone's synced playlists, as they now are; others it had from
    /// the desktop go.
    pub playlists: Vec<Playlist>,
    /// Events up to and including this `seq` are kept; forget them.
    pub events_ack: Option<u64>,
    /// Sent to the phone but held back for now: no room for them (whole
    /// albums, by folder). (Newer than protocol 1's first release.)
    #[serde(default)]
    pub waiting: Waiting,
}

/// What is held back for want of space on the phone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// Album folders.
    pub albums: u32,
    pub files: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub sync_id: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendFile {
    pub sync_id: String,
    pub path: String,
    pub size: u64,
    pub hash: String,
}

#[derive(Debug)]
pub enum Frame {
    Message(Message),
    Data(Vec<u8>),
}

fn header(w: &mut impl Write, kind: u8, len: usize) -> Result<()> {
    let len = u32::try_from(len).map_err(|_| Error::Protocol("frame too long".into()))?;
    w.write_all(&len.to_be_bytes())?;
    w.write_all(&[kind])?;
    Ok(())
}

pub fn send(w: &mut impl Write, m: &Message) -> Result<()> {
    let body = serde_json::to_vec(m).map_err(|e| Error::Protocol(e.to_string()))?;
    header(w, KIND_MESSAGE, body.len())?;
    w.write_all(&body)?;
    w.flush()?;
    Ok(())
}

/// Sends a piece of file data; not flushed, as more usually follows.
pub fn send_data(w: &mut impl Write, data: &[u8]) -> Result<()> {
    header(w, KIND_DATA, data.len())?;
    w.write_all(data)?;
    Ok(())
}

pub fn read(r: &mut impl Read) -> Result<Frame> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if len > MAX_FRAME {
        return Err(Error::Protocol(format!("a frame of {len} bytes")));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    match head[4] {
        KIND_MESSAGE => serde_json::from_slice(&body)
            .map(Frame::Message)
            .map_err(|e| Error::Protocol(format!("unreadable message: {e}"))),
        KIND_DATA => Ok(Frame::Data(body)),
        k => Err(Error::Protocol(format!("unknown frame kind {k}"))),
    }
}

/// Reads a message; file data here is a protocol error, and so is
/// [`Message::Refused`], which becomes [`Error::Refused`].
pub fn receive(r: &mut impl Read) -> Result<Message> {
    match read(r)? {
        Frame::Message(Message::Refused { reason }) => Err(Error::Refused(reason)),
        Frame::Message(m) => Ok(m),
        Frame::Data(_) => Err(Error::Protocol("file data out of place".into())),
    }
}

/// Says no, and why, before closing.
pub fn refuse(w: &mut impl Write, reason: &str) -> Error {
    let _ = send(
        w,
        &Message::Refused {
            reason: reason.to_owned(),
        },
    );
    Error::Refused(reason.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let mut buf = Vec::new();
        let hello = Message::Hello {
            protocol: PROTOCOL,
            name: "Phone".into(),
        };
        send(&mut buf, &hello).unwrap();
        send_data(&mut buf, b"\x00\x01music").unwrap();
        send(
            &mut buf,
            &Message::Refused {
                reason: "no".into(),
            },
        )
        .unwrap();
        let mut r = buf.as_slice();
        assert_eq!(receive(&mut r).unwrap(), hello);
        assert!(matches!(read(&mut r).unwrap(), Frame::Data(d) if d == b"\x00\x01music"));
        assert!(matches!(receive(&mut r), Err(Error::Refused(why)) if why == "no"));
        assert!(receive(&mut r).is_err(), "nothing left");
    }

    #[test]
    fn messages_read_as_documented() {
        let json = serde_json::to_string(&Message::FileDone {
            sync_id: "s1".into(),
            ok: true,
        })
        .unwrap();
        assert_eq!(json, r#"{"type":"file-done","sync_id":"s1","ok":true}"#);
        let ev = serde_json::to_string(&EventKind::NotFavourite).unwrap();
        assert_eq!(ev, r#""not-favourite""#);
    }

    #[test]
    fn oversized_or_unknown_frames_are_refused() {
        let mut huge = (u32::MAX).to_be_bytes().to_vec();
        huge.push(0);
        assert!(read(&mut huge.as_slice()).is_err());
        let odd = [0, 0, 0, 1, 7, 0];
        assert!(read(&mut odd.as_slice()).is_err());
    }
}
