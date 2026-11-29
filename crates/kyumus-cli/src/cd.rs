//! `kyumus-cli cd`: read a CD's details, find the drive's read offset, and
//! rip and verify tracks.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use kyumus_cd::accuraterip::{self, Match, Record};
use kyumus_cd::disc::msf;
use kyumus_cd::ids::{self, AccurateRipId};
use kyumus_cd::offsets::{self, Offsets, drive_key};
use kyumus_cd::rip::{self, DEFAULT_RETRIES, Reader};
use kyumus_cd::{AlbumMeta, CdText, Disc, musicbrainz};
use kyumus_import::artwork;
use kyumus_import::cdrip::{self, Progress, RipOptions, Verdict};
use kyumus_library::Paths;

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
        /// Save what was read as JSON (for `lookup --disc`).
        #[arg(long)]
        save: Option<PathBuf>,
    },
    /// Find the releases this disc belongs to on MusicBrainz (sends only
    /// the disc ID and TOC), and show one release's details.
    Lookup {
        #[arg(long)]
        device: Option<PathBuf>,
        /// Use a disc saved with `info --save` instead of reading the drive.
        #[arg(long)]
        disc: Option<PathBuf>,
        /// Show this release's full details (default: the first match).
        #[arg(long)]
        release: Option<String>,
    },
    /// Find the drive's read offset from a track AccurateRip knows, and
    /// remember it for this drive model.
    Offset {
        #[arg(long)]
        device: Option<PathBuf>,
        /// Track to measure (default: a short one from the middle).
        #[arg(long)]
        track: Option<u8>,
        /// Set the offset by hand instead of measuring.
        #[arg(long, allow_hyphen_values = true)]
        set: Option<i32>,
    },
    /// Rip the whole disc securely, tag it from MusicBrainz (or the disc's
    /// own CD-Text), and file it into the library.
    Import {
        #[arg(long)]
        device: Option<PathBuf>,
        /// The MusicBrainz release to tag with (default: the first that
        /// matches the disc exactly).
        #[arg(long)]
        release: Option<String>,
        /// Don't look anything up: tag from the disc alone, and verify by
        /// reading each track twice.
        #[arg(long)]
        offline: bool,
        /// Override the drive's read offset.
        #[arg(long, allow_hyphen_values = true)]
        offset: Option<i32>,
        /// Rip only these tracks (comma-separated).
        #[arg(long, value_delimiter = ',')]
        tracks: Option<Vec<u8>>,
        /// The library folder to file into (default: the first music folder).
        #[arg(long)]
        to: Option<PathBuf>,
        /// Rip into this folder and stop (don't file into the library).
        #[arg(long)]
        rip_only: Option<PathBuf>,
        /// Eject the disc when done.
        #[arg(long)]
        eject: bool,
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

pub fn run(cmd: CdCommand, data_dir: Option<PathBuf>) -> Result<()> {
    match cmd {
        CdCommand::Info {
            device,
            online,
            save,
        } => info(&drive(device)?, online, save.as_deref()),
        CdCommand::Lookup {
            device,
            disc,
            release,
        } => lookup(device, disc.as_deref(), release.as_deref()),
        CdCommand::Offset { device, track, set } => offset(
            &drive(device)?,
            track,
            set,
            &crate::library::resolve_paths(data_dir)?,
        ),
        CdCommand::Import {
            device,
            release,
            offline,
            offset,
            tracks,
            to,
            rip_only,
            eject,
        } => import(
            &drive(device)?,
            ImportOpts {
                release,
                offline,
                offset,
                tracks,
                to,
                rip_only,
                eject,
            },
            data_dir,
        ),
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

fn info(path: &Path, online: bool, save: Option<&Path>) -> Result<()> {
    let t = Instant::now();
    let disc = Disc::read(path)?;
    if let Some(f) = save {
        std::fs::write(f, serde_json::to_string_pretty(&disc)?)?;
    }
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

fn offsets_file(paths: &Paths) -> PathBuf {
    paths.db.with_file_name("drive-offsets.json")
}

fn offset(path: &Path, track: Option<u8>, set: Option<i32>, paths: &Paths) -> Result<()> {
    let disc = Disc::read(path)?;
    let drive = disc
        .drive
        .clone()
        .context("the drive didn't identify itself")?;
    let file = offsets_file(paths);
    let mut known = Offsets::load(&file);
    if let Some(o) = set {
        known.set_manual(&drive, o);
        known.save(&file)?;
        println!("{}: offset set to {o:+}", drive_key(&drive));
        return Ok(());
    }
    let Some(rec) = record(&disc.toc)? else {
        bail!("AccurateRip doesn't know this disc, so it can't find the offset; try another");
    };
    let found = offsets::calibrate(
        path,
        &disc,
        &rec,
        track,
        &AtomicBool::new(false),
        &mut progress("reading"),
    )?;
    if found.is_empty() {
        println!(
            "no offset within ±5880 samples matches (a different pressing?); try another disc"
        );
    }
    for (o, confidence) in &found {
        println!("offset {o:+} matches {confidence} rips");
    }
    let id = ids::musicbrainz(&disc.toc);
    if let Some(o) = known.learn(&drive, &id, &found) {
        known.save(&file)?;
        let k = known.get(&drive).expect("just learnt");
        println!(
            "{}: using {o:+} ({})",
            drive_key(&drive),
            if k.confirmed() {
                "confirmed".to_owned()
            } else {
                "from one disc; another disc will confirm it".to_owned()
            }
        );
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

fn lookup(device: Option<PathBuf>, saved: Option<&Path>, release: Option<&str>) -> Result<()> {
    let disc: Disc = match saved {
        Some(f) => serde_json::from_slice(&std::fs::read(f)?)?,
        None => Disc::read(&drive(device)?)?,
    };
    let found = musicbrainz::lookup(&disc)?;
    if found.is_empty() {
        println!(
            "MusicBrainz doesn't know this disc. Add it: {}",
            musicbrainz::submit_url(&disc)
        );
        return Ok(());
    }
    for c in &found {
        println!(
            "{} {}  {} — {}  [{}{}{}] {} {}{}",
            if c.exact { "=" } else { "~" },
            c.id,
            c.artist,
            c.title,
            c.date.as_deref().unwrap_or("?"),
            c.country
                .as_deref()
                .map(|s| format!(", {s}"))
                .unwrap_or_default(),
            c.format
                .as_deref()
                .map(|s| format!(", {s}"))
                .unwrap_or_default(),
            c.labels.join(" / "),
            c.catalog_numbers.join(" / "),
            c.edition
                .as_deref()
                .map(|s| format!(" ({s})"))
                .unwrap_or_default(),
        );
    }
    let id = release.unwrap_or(&found[0].id);
    let meta = musicbrainz::release(id, &disc)?;
    println!();
    println!("{}", serde_json::to_string_pretty(&meta)?);
    Ok(())
}

struct ImportOpts {
    release: Option<String>,
    offline: bool,
    offset: Option<i32>,
    tracks: Option<Vec<u8>>,
    to: Option<PathBuf>,
    rip_only: Option<PathBuf>,
    eject: bool,
}

fn import(device: &Path, o: ImportOpts, data_dir: Option<PathBuf>) -> Result<()> {
    let paths = crate::library::resolve_paths(data_dir)?;
    let disc = Disc::read(device)?;
    let drive = disc.drive.clone();
    let disc_id = ids::musicbrainz(&disc.toc);
    if disc.toc.audio_tracks().next().is_none() {
        bail!("no audio tracks on this disc");
    }

    // What the disc is.
    let mut meta = AlbumMeta::from_disc(&disc);
    if !o.offline {
        let found = musicbrainz::lookup(&disc)?;
        let chosen = match &o.release {
            Some(id) => Some(id.clone()),
            None => found
                .iter()
                .find(|c| c.exact)
                .or(found.first())
                .map(|c| c.id.clone()),
        };
        match chosen {
            Some(id) => meta = musicbrainz::release(&id, &disc)?,
            None => println!(
                "MusicBrainz doesn't know this disc; tagging from the disc itself. Add it: {}",
                musicbrainz::submit_url(&disc)
            ),
        }
    }
    println!("{} — {}", meta.artist, meta.title);
    let details: Vec<String> = [
        meta.labels.join(" / "),
        meta.catalog_numbers.join(" / "),
        meta.barcode.clone().unwrap_or_default(),
        meta.country.clone().unwrap_or_default(),
        meta.date.clone().unwrap_or_default(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect();
    if !details.is_empty() {
        println!("  {}", details.join(", "));
    }

    // Verification data and the read offset.
    let accuraterip = if o.offline { None } else { record(&disc.toc)? };
    let file = offsets_file(&paths);
    let mut known = Offsets::load(&file);
    let offset = match (o.offset, drive.as_ref().and_then(|d| known.get(d))) {
        (Some(x), _) => x,
        (None, Some(k)) => k.offset,
        (None, None) => {
            let (Some(rec), Some(d)) = (&accuraterip, &drive) else {
                bail!(
                    "this drive's read offset isn't known yet: rip a disc AccurateRip knows \
                     first, or give --offset"
                );
            };
            println!("finding this drive's read offset…");
            let found = offsets::calibrate(
                device,
                &disc,
                rec,
                None,
                &AtomicBool::new(false),
                &mut progress("  calibrating"),
            )?;
            let Some(x) = known.learn(d, &disc_id, &found) else {
                bail!("couldn't find the offset from this disc; give --offset");
            };
            known.save(&file)?;
            x
        }
    };
    println!("  read offset {offset:+}");

    // Artwork.
    let (cover, scans) = match meta.musicbrainz.as_ref().filter(|_| !o.offline) {
        Some(mb) => (
            artwork::release_front(&mb.release).unwrap_or_else(|e| {
                eprintln!("  no cover: {e}");
                None
            }),
            artwork::release_scans(&mb.release).unwrap_or_else(|e| {
                eprintln!("  no scans: {e}");
                Vec::new()
            }),
        ),
        None => (None, Vec::new()),
    };
    if cover.is_some() || !scans.is_empty() {
        println!(
            "  artwork: {}{} scans",
            if cover.is_some() { "front cover, " } else { "" },
            scans.len()
        );
    }

    // Where to rip to.
    let (folder, root) = match &o.rip_only {
        Some(f) => (f.clone(), None),
        None => {
            let lib = kyumus_library::Library::open_at(&paths)?;
            let root = match &o.to {
                Some(r) => std::fs::canonicalize(r)?,
                None => lib
                    .roots()?
                    .into_iter()
                    .next()
                    .context("no music folder: add one with `kyumus-cli library add`")?,
            };
            (
                root.join(".kyumus-import").join(format!("cd-{disc_id}")),
                Some(root),
            )
        }
    };
    if o.tracks.is_none() && folder.exists() && std::fs::read_dir(&folder)?.next().is_some() {
        bail!("{} isn't empty (an earlier rip?)", folder.display());
    }
    let opts = RipOptions {
        device: device.to_owned(),
        offset,
        retries: DEFAULT_RETRIES,
        accuraterip,
        cover,
        scans,
        only: o.tracks.clone(),
    };
    let start = Instant::now();
    let last = std::cell::Cell::new((0u8, 0u32, -1i64));
    let outcome = cdrip::rip(
        &disc,
        &meta,
        &opts,
        &folder,
        &AtomicBool::new(false),
        &|p| match p {
            Progress::Reading {
                track,
                pass,
                fraction,
            } => {
                let pct = (fraction * 100.0) as i64;
                if last.get() != (track, pass, pct) {
                    last.set((track, pass, pct));
                    let what = if pass == 1 {
                        "reading".to_owned()
                    } else {
                        format!("re-reading ({pass})")
                    };
                    eprint!("\r  track {track:>2}: {what} {pct:>3}%   ");
                    let _ = std::io::stderr().flush();
                }
            }
            Progress::Done { .. } => {}
            Progress::Encoding { track } => {
                eprint!("\r  track {track:>2}: encoding          ");
                let _ = std::io::stderr().flush();
            }
        },
    )?;
    eprintln!("\r{:40}", "");
    for r in &outcome.tracks {
        let v = match r.verdict {
            Verdict::Accurate { v2, confidence } => {
                format!(
                    "accurate (AccurateRip v{}, {confidence})",
                    if v2 { 2 } else { 1 }
                )
            }
            Verdict::Copied => "verified by re-reading".into(),
            Verdict::Unverified => format!("NOT VERIFIED ({} suspect sectors)", r.suspect.len()),
        };
        println!("  {:>2}  {v}", r.number);
    }
    println!(
        "  ripped in {:.0} min; log: {}",
        start.elapsed().as_secs_f64() / 60.0,
        outcome.log.display()
    );
    // Tracks that matched AccurateRip confirm the offset they were read at.
    if let Some(d) = &drive {
        let matched: Vec<(i32, u32)> = outcome
            .tracks
            .iter()
            .filter_map(|r| match r.verdict {
                Verdict::Accurate { confidence, .. } => Some((offset, confidence)),
                _ => None,
            })
            .take(1)
            .collect();
        if o.offset.is_none() && !matched.is_empty() {
            known.learn(d, &disc_id, &matched);
            known.save(&file)?;
        }
    }
    if o.eject {
        kyumus_cd::disc::eject(device);
    }
    let Some(root) = root else {
        return Ok(());
    };
    if o.tracks.is_some() {
        println!(
            "re-ripped into {}; run without --tracks… or import that folder",
            folder.display()
        );
        return Ok(());
    }
    crate::import::import_folder(folder.clone(), root, &paths)?;
    let _ = std::fs::remove_dir(&folder);
    Ok(())
}
