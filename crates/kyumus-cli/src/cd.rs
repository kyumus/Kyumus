//! `kyumus-cli cd`: read a CD's details, find the drive's read offset, and
//! rip and verify tracks.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use kyumus_cd::accuraterip::{self, Match, Record};
use kyumus_cd::disc::{FRAMES_PER_SECTOR, msf};
use kyumus_cd::ids::{self, AccurateRipId};
use kyumus_cd::rip::{self, DEFAULT_RETRIES, Reader};
use kyumus_cd::{CdText, Disc};

#[derive(Subcommand)]
pub enum CdCommand {
    /// Show the drive and the disc: tracks, catalogue number, ISRCs, CD-Text
    /// and disc IDs. Reads nothing online unless asked.
    Info {
        #[arg(long)]
        device: Option<PathBuf>,
        /// Also look the disc up in AccurateRip.
        #[arg(long)]
        online: bool,
    },
    /// Find the drive's read offset from a track AccurateRip knows.
    Offset {
        #[arg(long)]
        device: Option<PathBuf>,
        /// Track to measure (default: one from the middle of the disc).
        #[arg(long)]
        track: Option<u8>,
    },
    /// Rip one track to a WAV file and verify it with AccurateRip.
    Rip {
        #[arg(long)]
        device: Option<PathBuf>,
        #[arg(long)]
        track: u8,
        /// The drive's read offset in samples (see `cd offset`).
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        offset: i32,
        /// Also check the result against AccurateRip.
        #[arg(long)]
        online: bool,
        out: PathBuf,
    },
}

pub fn run(cmd: CdCommand) -> Result<()> {
    match cmd {
        CdCommand::Info { device, online } => info(&drive(device)?, online),
        CdCommand::Offset { device, track } => offset(&drive(device)?, track),
        CdCommand::Rip {
            device,
            track,
            offset,
            online,
            out,
        } => rip_track(&drive(device)?, track, offset, online, &out),
    }
}

fn drive(device: Option<PathBuf>) -> Result<PathBuf> {
    match device {
        Some(d) => Ok(d),
        None => kyumus_cd::drives()
            .into_iter()
            .next()
            .context("no CD drive found (looked for /dev/sr*)"),
    }
}

fn show_text(indent: &str, t: &CdText) {
    let fields = [
        ("title", &t.title),
        ("performer", &t.performer),
        ("songwriter", &t.songwriter),
        ("composer", &t.composer),
        ("arranger", &t.arranger),
        ("message", &t.message),
        ("genre", &t.genre),
        ("isrc", &t.isrc),
        ("upc/ean", &t.upc_ean),
        ("disc id", &t.disc_id),
    ];
    for (name, v) in fields {
        if let Some(v) = v {
            println!("{indent}{name:<11} {v}");
        }
    }
}

fn info(path: &Path, online: bool) -> Result<()> {
    let t = Instant::now();
    let disc = Disc::read(path)?;
    if let Some(d) = &disc.drive {
        println!("drive       {} {} ({})", d.vendor, d.model, d.revision);
    }
    let toc = &disc.toc;
    let audio = toc.audio_tracks().count();
    println!(
        "disc        {audio} audio tracks{}, {}",
        if audio < toc.tracks.len() {
            " + data (enhanced CD)"
        } else {
            ""
        },
        msf(toc.audio_leadout() - toc.hidden_pregap())
    );
    if toc.hidden_pregap() > 0 {
        println!("pregap      {} before track 1", msf(toc.hidden_pregap()));
    }
    println!(
        "barcode     {}",
        disc.mcn.as_deref().unwrap_or("(none on disc)")
    );
    println!("musicbrainz {}", ids::musicbrainz(toc));
    println!("            toc {}", ids::musicbrainz_toc(toc));
    let ar = AccurateRipId::new(toc);
    println!("accuraterip {}", ar.name());
    println!("freedb      {:08x}", ids::freedb(toc));
    if !disc.cdtext.is_empty() {
        println!("cd-text");
        show_text("  ", &disc.cdtext);
    }
    println!();
    for track in &toc.tracks {
        let n = track.number;
        let len = toc.track_sectors(n).unwrap_or(0);
        let mut flags = Vec::new();
        if !track.audio {
            flags.push("data".to_owned());
        }
        if track.preemphasis == Some(true) {
            flags.push("pre-emphasis".to_owned());
        }
        if track.copy_permitted == Some(true) {
            flags.push("copy permitted".to_owned());
        }
        if let Some(c) = track.channels.filter(|&c| c != 2) {
            flags.push(format!("{c} channels"));
        }
        println!(
            "{n:>3}  {:>9}  {:>9}  {:<12} {}",
            msf(track.start),
            msf(len),
            disc.isrcs.get(&n).map_or("", String::as_str),
            flags.join(", ")
        );
        if let Some(t) = disc.track_cdtext.get(&n) {
            show_text("       ", t);
        }
    }
    eprintln!("\nread in {:.1} s", t.elapsed().as_secs_f64());
    if online {
        println!();
        match accuraterip::fetch(&ar)? {
            None => println!("AccurateRip doesn't know this disc"),
            Some(r) => {
                println!("AccurateRip: {} sets of checksums", r.sets.len());
                for pos in 1..=audio {
                    let best: Vec<String> = r
                        .entries(pos)
                        .map(|e| format!("{:08x}×{}", e.crc, e.confidence))
                        .collect();
                    println!("{pos:>3}  {}", best.join("  "));
                }
            }
        }
    }
    Ok(())
}

fn progress(label: &str) -> impl FnMut(usize, usize) + '_ {
    let start = Instant::now();
    move |done, total| {
        if done % 75 == 0 || done == total {
            let secs = start.elapsed().as_secs_f64().max(0.001);
            // 75 sectors are one second of audio.
            let speed = done as f64 / 75.0 / secs;
            eprint!("\r{label}: {:>3}%  {speed:4.1}×", done * 100 / total.max(1));
            let _ = std::io::stderr().flush();
            if done == total {
                eprintln!();
            }
        }
    }
}

fn record(toc: &kyumus_cd::Toc) -> Result<Option<Record>> {
    Ok(accuraterip::fetch(&AccurateRipId::new(toc))?)
}

fn offset(path: &Path, track: Option<u8>) -> Result<()> {
    let disc = Disc::read(path)?;
    let toc = &disc.toc;
    let audio: Vec<u8> = toc.audio_tracks().map(|t| t.number).collect();
    if audio.len() < 3 {
        bail!("need a disc with at least three audio tracks");
    }
    let number = track.unwrap_or(audio[audio.len() / 2]);
    let position = audio
        .iter()
        .position(|&n| n == number)
        .context("no such audio track")?
        + 1;
    if position == 1 || position == audio.len() {
        bail!("use a track that is neither the first nor the last");
    }
    let Some(rec) = record(toc)? else {
        bail!("AccurateRip doesn't know this disc, so it can't find the offset");
    };
    let entries: Vec<_> = rec.entries(position).collect();
    if entries.is_empty() {
        bail!("AccurateRip has no checksums for track {number}");
    }
    // Offsets of real drives fall well within ±10 sectors.
    let margin = 10 * FRAMES_PER_SECTOR as usize;
    let t = &toc.track(number).context("no such track")?;
    let len =
        toc.track_sectors(number).context("no such track")? as usize * FRAMES_PER_SECTOR as usize;
    let mut reader = Reader::open(path, toc)?;
    let read = reader.read_frames(
        i64::from(t.start) * FRAMES_PER_SECTOR - margin as i64,
        len + 2 * margin,
        DEFAULT_RETRIES,
        &AtomicBool::new(false),
        &mut progress(&format!("reading track {number}")),
    )?;
    let found = accuraterip::find_offsets(&read.frames, margin, len, &entries);
    if found.is_empty() {
        println!(
            "no offset within ±{margin} samples matches (a different pressing?); try another track"
        );
    }
    for (o, confidence) in found {
        println!("offset {o:+} matches {confidence} rips of track {number}");
    }
    Ok(())
}

fn rip_track(path: &Path, number: u8, offset: i32, online: bool, out: &Path) -> Result<()> {
    let disc = Disc::read(path)?;
    let toc = &disc.toc;
    let audio: Vec<u8> = toc.audio_tracks().map(|t| t.number).collect();
    let position = audio
        .iter()
        .position(|&n| n == number)
        .context("no such audio track")?
        + 1;
    let mut reader = Reader::open(path, toc)?;
    let read = reader.read_track(
        toc,
        number,
        offset,
        DEFAULT_RETRIES,
        &AtomicBool::new(false),
        &mut progress(&format!("ripping track {number}")),
    )?;
    rip::write_wav(out, &read.frames)?;
    let sums = accuraterip::checksums(&read.frames, position == 1, position == audio.len());
    println!("wrote {} ({} frames)", out.display(), read.frames.len());
    println!(
        "read        {} fixed, {} suspect sectors, {} read errors, {} zero-filled frames",
        read.events.fixed,
        read.suspect.len(),
        read.events.read_errors,
        read.zero_filled
    );
    println!("accuraterip v1 {:08x}  v2 {:08x}", sums.v1, sums.v2);
    if online {
        match record(toc)? {
            None => println!("AccurateRip doesn't know this disc"),
            Some(r) => match r.verify(position, sums) {
                Match::V2 { confidence } => {
                    println!("accurately ripped (v2, confidence {confidence})")
                }
                Match::V1 { confidence } => {
                    println!("accurately ripped (v1, confidence {confidence})")
                }
                Match::NoMatch => println!("no match in AccurateRip"),
            },
        }
    }
    Ok(())
}
