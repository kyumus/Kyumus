//! One connection, from each end.
//!
//! The desktop [`serve`]s: a connection either pairs a new phone (with the
//! code on show) or syncs a paired one. The phone [`pair`]s once, then
//! [`sync`]s:
//!
//! 1. Phone: `Hello`. Desktop: `Welcome` (or `Refused`).
//! 2. Phone: `Report`: its synced files, part-received files, plays and
//!    favourites not yet acknowledged, and playlists.
//! 3. Desktop: keeps the events, merges the playlists, plans the files
//!    ([`crate::manifest`]), and sends the `Plan`.
//! 4. Phone: deletes, moves, forgets the acknowledged events.
//! 5. Desktop: each file, `FileStart`, its data, `FileEnd`; the phone puts
//!    it in place once its hash checks out and answers `FileDone`.
//! 6. Desktop: `Finished`. Phone: takes the playlists.
//!
//! Interrupted anywhere, the next sync carries on: events stay until
//! acknowledged, files resume, and the plan is made afresh.
//!
//! Each end's own storage is behind a trait ([`Desktop`], [`PhoneLibrary`])
//! or is the [`Folder`]; the conversation itself is all here.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};

use crate::folder::Folder;
use crate::manifest;
use crate::merge::{self, Merged};
use crate::pairing::{PairingCode, PairingOffer};
use crate::wire::{
    self, CHUNK, Frame, Message, PROTOCOL, PhoneEvent, Plan, Playlist, Report, SendFile, Waiting,
};
use crate::{DeviceId, Error, Result};

/// How far a sync has got.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// The file on its way (its path on the phone).
    pub current: Option<String>,
}

pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// The desktop's library, as sync sees it.
pub trait Desktop {
    fn name(&self) -> String;

    fn is_paired(&self, phone: &DeviceId) -> bool;

    /// The files this phone should have (its sync entries' files).
    fn wanted(&mut self, phone: &DeviceId) -> Result<Vec<SendFile>>;

    /// A wanted file's contents.
    fn open(&mut self, phone: &DeviceId, sync_id: &str) -> Result<Box<dyn ReadSeek>>;
    /// Files left out of [`Desktop::wanted`] for now (a copy of each is
    /// being made): the phone keeps what it has of them.
    fn making(&mut self, _phone: &DeviceId) -> Vec<String> {
        Vec::new()
    }

    /// Keeps the phone's plays and favourites. The same event may come
    /// again (if a connection broke before it was acknowledged): keep it
    /// once (see [`PhoneEvent::seq`]).
    fn record_events(&mut self, phone: &DeviceId, events: &[PhoneEvent]) -> Result<()>;

    /// The playlists as last agreed with this phone (the base), and the
    /// desktop's playlists it should have now.
    fn playlists(&mut self, phone: &DeviceId) -> Result<(Vec<Playlist>, Vec<Playlist>)>;

    /// Takes the merge: changes `to_desktop` (creating playlists made on
    /// the phone), stops sending `unsync`, and keeps `to_phone` as the new
    /// base.
    fn store_playlists(&mut self, phone: &DeviceId, merged: &Merged) -> Result<()>;

    /// Files removed on the phone itself, by sync ID: stop sending what
    /// brought them.
    fn removed_on_phone(&mut self, _phone: &DeviceId, _removed: &[String]) -> Result<()> {
        Ok(())
    }

    fn progress(&mut self, _phone: &DeviceId, _p: &Progress) {}
}

/// The phone's library, as sync sees it. Its files are the [`Folder`].
pub trait PhoneLibrary {
    /// Plays and favourites on synced tracks not yet acknowledged, oldest
    /// first.
    fn events(&mut self, folder: &Folder) -> Result<Vec<PhoneEvent>>;

    /// The desktop has kept events up to and including `seq`.
    fn events_acked(&mut self, seq: u64) -> Result<()>;

    /// Playlists holding synced tracks: those from the desktop, and the
    /// phone's own, as sync IDs (the phone's own tracks left out).
    fn playlists(&mut self, folder: &Folder) -> Result<Vec<Playlist>>;

    /// The synced playlists as they now are. Any other the desktop sent
    /// before goes; the phone's own playlists of its own music stay.
    fn set_playlists(&mut self, folder: &Folder, playlists: &[Playlist]) -> Result<()>;

    fn progress(&mut self, _p: &Progress) {}
}

/// What a connection to the desktop came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Served {
    /// A new phone, now paired: keep its ID and name.
    Paired {
        phone: DeviceId,
        name: String,
    },
    Synced(DesktopSummary),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopSummary {
    pub sent: usize,
    pub bytes: u64,
    /// Sync IDs that didn't arrive whole (sent again next time).
    pub failed: Vec<String>,
    pub deleted: usize,
    pub moved: usize,
    pub events: usize,
    /// Held back: no room on the phone.
    pub waiting: Waiting,
    /// Free on the phone after this sync (as it said before, less what was
    /// sent, plus what was deleted), if it said.
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneSummary {
    /// Paths (in the sync folder) that arrived, moved there, or went: for
    /// the phone's library to scan.
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub failed: Vec<String>,
    /// Held back on the desktop: no room here.
    pub waiting: Waiting,
}

/// The desktop's side of a connection from `phone` (its ID from the TLS
/// handshake). `offer` is the pairing code on show, if any.
pub fn serve<S: Read + Write>(
    stream: &mut S,
    phone: &DeviceId,
    desktop: &mut impl Desktop,
    offer: Option<&mut PairingOffer>,
    now: i64,
) -> Result<Served> {
    let mut offer = offer;
    serve_with(stream, phone, desktop, &mut |phone, proof| {
        offer.as_mut().is_some_and(|o| o.accept(phone, proof, now))
    })
}

/// [`serve`], with `pairing` deciding whether a phone's pairing proof is
/// good (and using the code up).
pub fn serve_with<S: Read + Write>(
    stream: &mut S,
    phone: &DeviceId,
    desktop: &mut impl Desktop,
    pairing: &mut dyn FnMut(&DeviceId, &str) -> bool,
) -> Result<Served> {
    match wire::receive(stream)? {
        Message::Pair { name, proof } => {
            let ok = pairing(phone, &proof);
            if !ok {
                return Err(wire::refuse(
                    stream,
                    "the pairing code is wrong or out of date",
                ));
            }
            wire::send(
                stream,
                &Message::Paired {
                    name: desktop.name(),
                },
            )?;
            Ok(Served::Paired {
                phone: phone.clone(),
                name,
            })
        }
        Message::Hello { protocol, .. } => {
            if protocol != PROTOCOL {
                return Err(wire::refuse(
                    stream,
                    "Kyumus on the phone and computer need updating to the same version",
                ));
            }
            if !desktop.is_paired(phone) {
                return Err(wire::refuse(stream, "this phone isn't paired"));
            }
            wire::send(
                stream,
                &Message::Welcome {
                    protocol: PROTOCOL,
                    name: desktop.name(),
                },
            )?;
            sync_desktop(stream, phone, desktop).map(Served::Synced)
        }
        other => Err(wire::refuse(stream, &format!("unexpected {other:?}"))),
    }
}

fn sync_desktop<S: Read + Write>(
    stream: &mut S,
    phone: &DeviceId,
    desktop: &mut impl Desktop,
) -> Result<DesktopSummary> {
    let Message::Report(report) = wire::receive(stream)? else {
        return Err(wire::refuse(stream, "expected a report"));
    };
    let mut summary = DesktopSummary {
        events: report.events.len(),
        ..Default::default()
    };
    desktop.record_events(phone, &report.events)?;
    let events_ack = report.events.iter().map(|e| e.seq).max();
    // Removed on the phone: not sent again (before what it wants is read).
    if !report.removed.is_empty() {
        desktop.removed_on_phone(phone, &report.removed)?;
    }

    let mut wanted = desktop.wanted(phone)?;
    let making: HashSet<String> = desktop.making(phone).into_iter().collect();
    if !making.is_empty() {
        let mut paths: HashSet<String> = wanted.iter().map(|w| w.path.to_lowercase()).collect();
        let mut kept: HashSet<&str> = HashSet::new();
        for h in &report.files {
            if making.contains(&h.sync_id)
                && kept.insert(&h.sync_id)
                && paths.insert(h.path.to_lowercase())
            {
                wanted.push(SendFile {
                    sync_id: h.sync_id.clone(),
                    path: h.path.clone(),
                    size: h.size,
                    hash: h.hash.clone(),
                });
            }
        }
    }
    let mut files = match manifest::plan(&wanted, &report.files, &report.partial) {
        Ok(f) => f,
        Err(e) => return Err(wire::refuse(stream, &e.to_string())),
    };
    let unsent: HashSet<String> = files.send.iter().map(|(f, _)| f.sync_id.clone()).collect();
    let waiting = match report.free_bytes {
        Some(free) => manifest::fit(&mut files, &report.files, free),
        None => Waiting::default(),
    };
    // Held back for want of room: not in playlists yet either, or the
    // phone's playlists, lacking them, would seem to have dropped them.
    let held: HashSet<&str> = unsent
        .iter()
        .map(String::as_str)
        .filter(|id| !files.send.iter().any(|(f, _)| f.sync_id == *id))
        .collect();
    let ids: HashSet<&str> = wanted
        .iter()
        .map(|w| w.sync_id.as_str())
        .filter(|id| !held.contains(id))
        .collect();
    let (base, now) = desktop.playlists(phone)?;
    let mut merged = merge::playlists(&base, &now, &report.playlists);
    // Only tracks the phone will have.
    for p in merged
        .to_phone
        .iter_mut()
        .chain(merged.to_desktop.iter_mut())
    {
        p.entries.retain(|e| ids.contains(e.as_str()));
    }
    desktop.store_playlists(phone, &merged)?;

    summary.deleted = files.delete.len();
    summary.moved = files.moves.len();
    summary.waiting = waiting;
    summary.free_bytes = report.free_bytes.map(|free| {
        let freed: u64 = report
            .files
            .iter()
            .filter(|h| files.delete.contains(&h.path))
            .map(|h| h.size)
            .sum();
        (free + freed).saturating_sub(files.bytes())
    });
    wire::send(
        stream,
        &Message::Plan(Plan {
            delete: files.delete.clone(),
            moves: files.moves.clone(),
            send: files.send.iter().map(|(f, _)| f.clone()).collect(),
            playlists: merged.to_phone.clone(),
            events_ack,
            waiting,
        }),
    )?;

    let mut progress = Progress {
        files_total: files.send.len(),
        bytes_total: files.bytes(),
        ..Default::default()
    };
    let mut buf = vec![0u8; CHUNK];
    for (file, offset) in &files.send {
        let Ok(mut src) = desktop.open(phone, &file.sync_id) else {
            // Gone since it was listed; it's dropped from the next plan.
            summary.failed.push(file.sync_id.clone());
            continue;
        };
        progress.current = Some(file.path.clone());
        desktop.progress(phone, &progress);
        src.seek(SeekFrom::Start(*offset))?;
        wire::send(
            stream,
            &Message::FileStart {
                file: file.clone(),
                offset: *offset,
            },
        )?;
        let mut left = file.size - offset;
        while left > 0 {
            let n = src.read(&mut buf[..left.min(CHUNK as u64) as usize])?;
            if n == 0 {
                break; // Shorter than listed: the phone's check fails.
            }
            wire::send_data(stream, &buf[..n])?;
            left -= n as u64;
            progress.bytes_done += n as u64;
            summary.bytes += n as u64;
            desktop.progress(phone, &progress);
        }
        wire::send(stream, &Message::FileEnd)?;
        match wire::receive(stream)? {
            Message::FileDone { sync_id, ok } if sync_id == file.sync_id => {
                if ok {
                    summary.sent += 1;
                } else {
                    summary.failed.push(sync_id);
                }
            }
            other => {
                return Err(Error::Protocol(format!(
                    "expected file-done, got {other:?}"
                )));
            }
        }
        progress.files_done += 1;
        progress.current = None;
        desktop.progress(phone, &progress);
    }
    wire::send(stream, &Message::Finished)?;
    Ok(summary)
}

/// The phone's side of pairing, over a connection made with the code's
/// desktop ID pinned ([`crate::tls::connect`]). Returns the desktop's name.
pub fn pair<S: Read + Write>(
    stream: &mut S,
    code: &PairingCode,
    me: &DeviceId,
    name: &str,
) -> Result<String> {
    wire::send(
        stream,
        &Message::Pair {
            name: name.to_owned(),
            proof: code.proof(me),
        },
    )?;
    match wire::receive(stream)? {
        Message::Paired { name } => Ok(name),
        other => Err(Error::Protocol(format!("expected paired, got {other:?}"))),
    }
}

/// The phone's side of a sync.
pub fn sync<S: Read + Write>(
    stream: &mut S,
    name: &str,
    folder: &mut Folder,
    library: &mut impl PhoneLibrary,
    free_bytes: Option<u64>,
) -> Result<PhoneSummary> {
    wire::send(
        stream,
        &Message::Hello {
            protocol: PROTOCOL,
            name: name.to_owned(),
        },
    )?;
    match wire::receive(stream)? {
        Message::Welcome { protocol, .. } if protocol == PROTOCOL => {}
        other => return Err(Error::Protocol(format!("expected welcome, got {other:?}"))),
    }
    wire::send(
        stream,
        &Message::Report(Report {
            files: folder.files().to_vec(),
            partial: folder.partial(),
            events: library.events(folder)?,
            playlists: library.playlists(folder)?,
            free_bytes,
            removed: folder.removed().to_vec(),
        }),
    )?;
    let removed = folder.removed().to_vec();
    let Message::Plan(plan) = wire::receive(stream)? else {
        return Err(Error::Protocol("expected a plan".into()));
    };
    // The plan comes after the desktop has taken the report.
    folder.heard(&removed)?;
    let mut summary = PhoneSummary {
        waiting: plan.waiting,
        ..PhoneSummary::default()
    };
    for path in &plan.delete {
        if folder.delete(path)? {
            summary.removed.push(path.clone());
        }
    }
    folder.apply_moves(&plan.moves)?;
    for m in &plan.moves {
        summary.removed.push(m.from.clone());
        summary.added.push(m.to.clone());
    }
    if let Some(seq) = plan.events_ack {
        library.events_acked(seq)?;
    }
    folder.clean_partials(&plan.send);

    let mut progress = Progress {
        files_total: plan.send.len(),
        bytes_total: plan.send.iter().map(|f| f.size).sum(),
        ..Default::default()
    };
    loop {
        match wire::receive(stream)? {
            Message::FileStart { file, offset } => {
                if !plan.send.contains(&file) {
                    return Err(Error::Protocol(format!(
                        "{} wasn't in the plan",
                        file.sync_id
                    )));
                }
                progress.current = Some(file.path.clone());
                progress.bytes_done += offset;
                let mut incoming = folder.receive(&file, offset)?;
                loop {
                    match wire::read(stream)? {
                        Frame::Data(d) => {
                            incoming.write(&d)?;
                            progress.bytes_done += d.len() as u64;
                            library.progress(&progress);
                        }
                        Frame::Message(Message::FileEnd) => break,
                        Frame::Message(m) => {
                            return Err(Error::Protocol(format!("expected file data, got {m:?}")));
                        }
                    }
                }
                let ok = folder.finish(incoming)?;
                if ok {
                    summary.added.push(file.path.clone());
                } else {
                    summary.failed.push(file.sync_id.clone());
                }
                wire::send(
                    stream,
                    &Message::FileDone {
                        sync_id: file.sync_id,
                        ok,
                    },
                )?;
                progress.files_done += 1;
                progress.current = None;
                library.progress(&progress);
            }
            Message::Finished => break,
            other => return Err(Error::Protocol(format!("unexpected {other:?}"))),
        }
    }
    library.set_playlists(folder, &plan.playlists)?;
    Ok(summary)
}

/// The phone, after a sync: waits on the same connection until the desktop
/// has something new (`Ok(())`: sync again), or the connection ends.
pub fn wait<S: Read + Write>(stream: &mut S) -> Result<()> {
    wait_until(stream, || false)
}

/// [`wait`], but at each ping, if `again()` (the phone has plays or
/// favourites to send), it returns `Ok(())` without answering, to sync
/// again. The desktop takes what comes instead of a pong as a new session
/// starting: on a cable, where the phone can't interrupt a wait otherwise.
pub fn wait_until<S: Read + Write>(stream: &mut S, again: impl Fn() -> bool) -> Result<()> {
    wire::send(stream, &Message::Wait)?;
    loop {
        match wire::receive(stream)? {
            Message::Ping if again() => return Ok(()),
            Message::Ping => wire::send(stream, &Message::Pong)?,
            Message::Changed => return Ok(()),
            other => return Err(Error::Protocol(format!("unexpected {other:?}"))),
        }
    }
}
