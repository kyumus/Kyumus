//! Ripping a CD into a staging folder: secure reads, AccurateRip or
//! test-and-copy verification, FLAC encoding checked by decoding, full
//! tags, the cover, and a rip log. The folder is then imported like any
//! other (naming template, duplicates, undo).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use kyumus_cd::accuraterip::{self, Checksums, Match, Record};
use kyumus_cd::disc::{FRAMES_PER_SECTOR, msf};
use kyumus_cd::ids::{self, AccurateRipId};
use kyumus_cd::rip::{Read, Reader};
use kyumus_cd::{AlbumMeta, Credit, Disc, ReadEvents, TrackMeta};
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::tag::TagExt;

use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct RipOptions {
    pub device: PathBuf,
    /// The drive's read offset, in samples (AccurateRip's convention).
    pub offset: i32,
    pub retries: u32,
    /// The disc's AccurateRip record, if it was looked up and found.
    pub accuraterip: Option<Record>,
    /// Front cover to save beside the tracks.
    pub cover: Option<Vec<u8>>,
    /// Other scans (back, booklet, disc) as (file name, bytes).
    pub scans: Vec<(String, Vec<u8>)>,
    /// Rip only these tracks (to re-rip suspect ones into the same folder).
    pub only: Option<Vec<u8>>,
}

/// How sure we are that a track is a bit-perfect copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Matches other people's rips in AccurateRip.
    Accurate { v2: bool, confidence: u32 },
    /// Read twice with identical results (AccurateRip doesn't know the disc
    /// or this pressing).
    Copied,
    /// Reads disagreed or sectors never verified: the best read is kept.
    Unverified,
}

#[derive(Debug, Clone)]
pub struct TrackResult {
    pub number: u8,
    pub file: PathBuf,
    pub verdict: Verdict,
    pub checksums: Checksums,
    /// CRC32 of each read of the audio (two or more for test and copy).
    pub crcs: Vec<u32>,
    pub events: ReadEvents,
    pub suspect: Vec<i32>,
    /// AccurateRip knew the disc but nothing matched this track.
    pub accuraterip_mismatch: bool,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub folder: PathBuf,
    pub tracks: Vec<TrackResult>,
    pub log: PathBuf,
}

/// What the ripper is doing, for a progress display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// Reading a track: `pass` is 1 for the first read, 2+ for checks.
    Reading {
        track: u8,
        pass: u32,
        fraction: f64,
    },
    Encoding {
        track: u8,
    },
    /// A track is finished.
    Done {
        track: u8,
        verdict: Verdict,
    },
}

/// CRC-32 (IEEE), as rip logs show it.
fn crc32(frames: &[u32]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    });
    let mut c = !0u32;
    for f in frames {
        for b in f.to_le_bytes() {
            c = table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
        }
    }
    !c
}

fn safe_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if "/\\:*?\"<>|".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Rip every audio track into `folder` (created, and expected empty).
pub fn rip(
    disc: &Disc,
    meta: &AlbumMeta,
    opts: &RipOptions,
    folder: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Outcome> {
    std::fs::create_dir_all(folder)?;
    let cd = |e: kyumus_cd::Error| match e {
        kyumus_cd::Error::Cancelled => Error::Cancelled,
        e => Error::Cd(e.to_string()),
    };
    let toc = &disc.toc;
    let audio: Vec<u8> = toc.audio_tracks().map(|t| t.number).collect();
    let mut reader = Reader::open(&opts.device, toc).map_err(cd)?;
    let mut results = Vec::new();
    for (i, &number) in audio.iter().enumerate() {
        if opts.only.as_ref().is_some_and(|o| !o.contains(&number)) {
            continue;
        }
        let position = i + 1;
        let (first, last) = (position == 1, position == audio.len());
        let mut read_pass = |pass: u32| -> Result<Read> {
            reader
                .read_track(
                    toc,
                    number,
                    opts.offset,
                    opts.retries,
                    cancel,
                    &mut |done, total| {
                        progress(Progress::Reading {
                            track: number,
                            pass,
                            fraction: done as f64 / total.max(1) as f64,
                        });
                    },
                )
                .map_err(cd)
        };
        let mut best = read_pass(1)?;
        let sums = accuraterip::checksums(&best.frames, first, last);
        let mut crcs = vec![crc32(&best.frames)];
        let ar = opts.accuraterip.as_ref().map(|r| r.verify(position, sums));
        let verdict = match ar {
            Some(Match::V2 { confidence }) => Verdict::Accurate {
                v2: true,
                confidence,
            },
            Some(Match::V1 { confidence }) => Verdict::Accurate {
                v2: false,
                confidence,
            },
            // Not provable by AccurateRip: read again and compare. Up to
            // four reads; any two that agree (with no unverified sectors)
            // make a verified copy.
            _ => {
                let mut reads = vec![best];
                let mut agreed = None;
                for pass in 2..=4 {
                    let r = read_pass(pass)?;
                    crcs.push(crc32(&r.frames));
                    if let Some(prev) = reads.iter().find(|p| p.frames == r.frames)
                        && prev.suspect.is_empty()
                        && r.suspect.is_empty()
                    {
                        agreed = Some(r);
                        break;
                    }
                    reads.push(r);
                }
                match agreed {
                    Some(r) => {
                        best = r;
                        Verdict::Copied
                    }
                    None => {
                        // Keep the read with the fewest unverified sectors.
                        reads.sort_by_key(|r| r.suspect.len());
                        best = reads.swap_remove(0);
                        Verdict::Unverified
                    }
                }
            }
        };
        let track_meta = meta.tracks.iter().find(|t| t.number == number);
        let file = folder.join(track_file(meta, number));
        // Re-ripping: the earlier file may have another title.
        remove_track_files(folder, number)?;
        progress(Progress::Encoding { track: number });
        kyumus_player::flac::encode(&best.frames, &file).map_err(|e| Error::Cd(e.to_string()))?;
        if !kyumus_player::flac::verify(&file, &best.frames)
            .map_err(|e| Error::Cd(e.to_string()))?
        {
            return Err(Error::Cd(format!(
                "{} doesn't decode to the audio that was read",
                file.display()
            )));
        }
        write_tags(&file, tags(meta, track_meta, number, audio.len()))?;
        progress(Progress::Done {
            track: number,
            verdict,
        });
        results.push(TrackResult {
            number,
            file,
            verdict,
            checksums: sums,
            crcs,
            events: best.events,
            suspect: best.suspect,
            accuraterip_mismatch: ar == Some(Match::NoMatch),
        });
    }
    if let Some(bytes) = &opts.cover
        && let Some(ext) = crate::artwork::image_ext(bytes)
    {
        std::fs::write(folder.join(format!("cover.{ext}")), bytes)?;
    }
    for (name, bytes) in &opts.scans {
        std::fs::write(folder.join(safe_name(name)), bytes)?;
    }
    let stem = format!("{} - {}", safe_name(&meta.artist), safe_name(&meta.title));
    let log_path = folder.join(format!("{stem}.log"));
    let mut text = log(disc, meta, opts, &results);
    if opts.only.is_some() && log_path.exists() {
        // A re-rip: keep the first log and add this one after it.
        text = format!("{}\n\n{text}", std::fs::read_to_string(&log_path)?);
    } else {
        std::fs::write(folder.join(format!("{stem}.cue")), cue(disc, meta))?;
    }
    std::fs::write(&log_path, text)?;
    let log = log_path;
    Ok(Outcome {
        folder: folder.to_owned(),
        tracks: results,
        log,
    })
}

/// A credit's Vorbis comment: the standard field where one exists,
/// otherwise the relationship's name in capitals ("EDITED_AT").
fn credit_tag(c: &Credit) -> (String, String) {
    let with_detail = |name: &str, d: &Option<String>| match d {
        Some(d) => format!("{name} ({d})"),
        None => name.to_owned(),
    };
    let (key, value) = match c.role.as_str() {
        "producer" => ("PRODUCER", c.name.clone()),
        "engineer" | "audio" | "sound" | "recording" | "balance" => ("ENGINEER", c.name.clone()),
        "mix" => ("MIXER", c.name.clone()),
        "arranger" | "instrument arranger" | "vocal arranger" | "orchestrator" => {
            ("ARRANGER", c.name.clone())
        }
        "conductor" => ("CONDUCTOR", c.name.clone()),
        "remixer" => ("REMIXER", c.name.clone()),
        "instrument" | "performer" => ("PERFORMER", with_detail(&c.name, &c.detail)),
        "vocal" => (
            "PERFORMER",
            format!("{} ({})", c.name, c.detail.as_deref().unwrap_or("vocals")),
        ),
        "performing orchestra" => ("PERFORMER", format!("{} (orchestra)", c.name)),
        "phonographic copyright" => ("COPYRIGHT", format!("℗ {}", c.name)),
        "copyright" => ("COPYRIGHT", format!("© {}", c.name)),
        other => {
            return (
                other.to_uppercase().replace([' ', '-'], "_"),
                with_detail(&c.name, &c.detail),
            );
        }
    };
    (key.to_owned(), value)
}

/// The Vorbis comments for one ripped track: everything known about the
/// release and the track, under the names MusicBrainz Picard uses.
fn tags(
    meta: &AlbumMeta,
    track: Option<&TrackMeta>,
    number: u8,
    total: usize,
) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: &str| {
        let v = v.trim();
        if !v.is_empty() && !items.iter().any(|(ik, iv)| ik == k && iv == v) {
            items.push((k.to_owned(), v.to_owned()));
        }
    };
    put("ALBUM", &meta.title);
    put("ALBUMARTIST", &meta.artist);
    for (k, v) in [
        ("ALBUMARTISTSORT", &meta.artist_sort),
        ("DATE", &meta.date),
        ("ORIGINALDATE", &meta.original_date),
        ("RELEASECOUNTRY", &meta.country),
        ("BARCODE", &meta.barcode),
        ("MEDIA", &meta.media),
        ("GENRE", &meta.genre),
        ("COMMENT", &meta.comment),
        ("DISCSUBTITLE", &meta.disc_title),
        ("LANGUAGE", &meta.language),
        ("SCRIPT", &meta.script),
        ("RELEASETYPE", &meta.release_type),
        ("RELEASESTATUS", &meta.status),
        ("EDITION", &meta.edition),
        ("PACKAGING", &meta.packaging),
        ("ASIN", &meta.asin),
    ] {
        if let Some(v) = v {
            put(k, v);
        }
    }
    for l in &meta.labels {
        put("LABEL", l);
    }
    for c in &meta.catalog_numbers {
        put("CATALOGNUMBER", c);
    }
    put("DISCNUMBER", &meta.disc_number.max(1).to_string());
    put("DISCTOTAL", &meta.disc_total.max(1).to_string());
    put("TRACKNUMBER", &number.to_string());
    put("TRACKTOTAL", &total.to_string());
    for c in &meta.credits {
        let (k, v) = credit_tag(c);
        put(&k, &v);
    }
    match track {
        Some(t) => {
            put("TITLE", &t.title);
            put("ARTIST", &t.artist);
            if let Some(isrc) = &t.isrc {
                put("ISRC", isrc);
            }
            for c in &t.composers {
                put("COMPOSER", c);
            }
            for l in &t.lyricists {
                put("LYRICIST", l);
            }
            if let Some(w) = &t.work {
                put("WORK", w);
            }
            if let Some(d) = &t.recorded {
                put("RECORDINGDATE", d);
            }
            for c in &t.credits {
                let (k, v) = credit_tag(c);
                put(&k, &v);
            }
            if let Some(id) = &t.musicbrainz_recording {
                put("MUSICBRAINZ_TRACKID", id);
            }
            if let Some(id) = &t.musicbrainz_track {
                put("MUSICBRAINZ_RELEASETRACKID", id);
            }
            for id in &t.musicbrainz_artists {
                put("MUSICBRAINZ_ARTISTID", id);
            }
            if t.preemphasis {
                put("PREEMPHASIS", "1");
            }
        }
        None => {
            put("TITLE", &format!("Track {number}"));
            put("ARTIST", &meta.artist);
        }
    }
    if let Some(mb) = &meta.musicbrainz {
        put("MUSICBRAINZ_ALBUMID", &mb.release);
        if let Some(g) = &mb.release_group {
            put("MUSICBRAINZ_RELEASEGROUPID", g);
        }
        for a in &mb.album_artists {
            put("MUSICBRAINZ_ALBUMARTISTID", a);
        }
    }
    put("MUSICBRAINZ_DISCID", &meta.musicbrainz_disc_id);
    put(
        "ENCODER",
        concat!(
            "Kyumus ",
            env!("CARGO_PKG_VERSION"),
            " (libFLAC, secure rip)"
        ),
    );
    items
}

/// Tag a ripped FLAC file, keeping the encoder's vendor string.
fn write_tags(path: &Path, items: Vec<(String, String)>) -> Result<()> {
    let err = |e: &dyn std::fmt::Display| Error::Tags(path.to_owned(), e.to_string());
    let mut f = std::fs::File::open(path)?;
    let flac = FlacFile::read_from(&mut f, ParseOptions::new()).map_err(|e| err(&e))?;
    drop(f);
    let mut vc = flac.vorbis_comments().cloned().unwrap_or_default();
    for (k, v) in items {
        vc.push(k, v);
    }
    vc.save_to_path(path, WriteOptions::default())
        .map_err(|e| err(&e))
}

/// Remove the files ripped for track `number` ("07 Title.flac").
fn remove_track_files(folder: &Path, number: u8) -> Result<()> {
    let prefix = format!("{number:02} ");
    for e in std::fs::read_dir(folder)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) && name.ends_with(".flac") {
            std::fs::remove_file(e.path())?;
        }
    }
    Ok(())
}

fn track_file(meta: &AlbumMeta, number: u8) -> String {
    let title = meta
        .tracks
        .iter()
        .find(|t| t.number == number)
        .map_or_else(|| format!("Track {number}"), |t| t.title.clone());
    format!("{number:02} {}.flac", safe_name(&title))
}

/// A cue sheet for the ripped files (one file per track), recording the
/// disc's catalogue number, ISRCs, flags and disc ID.
pub fn cue(disc: &Disc, meta: &AlbumMeta) -> String {
    let q = |s: &str| s.replace('"', "'");
    let mut s = String::new();
    if let Some(g) = &meta.genre {
        let _ = writeln!(s, "REM GENRE \"{}\"", q(g));
    }
    if let Some(d) = &meta.date {
        let _ = writeln!(s, "REM DATE {d}");
    }
    let _ = writeln!(s, "REM DISCID {:08X}", ids::freedb(&disc.toc));
    let _ = writeln!(s, "REM MUSICBRAINZ_DISCID {}", meta.musicbrainz_disc_id);
    let _ = writeln!(s, "REM COMMENT \"Kyumus {}\"", env!("CARGO_PKG_VERSION"));
    if let Some(mcn) = &disc.mcn {
        let _ = writeln!(s, "CATALOG {mcn}");
    }
    let _ = writeln!(s, "PERFORMER \"{}\"", q(&meta.artist));
    let _ = writeln!(s, "TITLE \"{}\"", q(&meta.title));
    for t in disc.toc.audio_tracks() {
        let n = t.number;
        let tm = meta.tracks.iter().find(|m| m.number == n);
        let _ = writeln!(s, "FILE \"{}\" WAVE", q(&track_file(meta, n)));
        let _ = writeln!(s, "  TRACK {n:02} AUDIO");
        if let Some(tm) = tm {
            let _ = writeln!(s, "    TITLE \"{}\"", q(&tm.title));
            let _ = writeln!(s, "    PERFORMER \"{}\"", q(&tm.artist));
        }
        let mut flags = Vec::new();
        if t.copy_permitted == Some(true) {
            flags.push("DCP");
        }
        if t.preemphasis == Some(true) {
            flags.push("PRE");
        }
        if !flags.is_empty() {
            let _ = writeln!(s, "    FLAGS {}", flags.join(" "));
        }
        if let Some(isrc) = disc.isrcs.get(&n).or(tm.and_then(|m| m.isrc.as_ref())) {
            let _ = writeln!(s, "    ISRC {isrc}");
        }
        let _ = writeln!(s, "    INDEX 01 00:00:00");
    }
    s
}

/// Today's date (UTC) as YYYY-MM-DD HH:MM.
fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    let days = secs.div_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let t = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        t / 3600,
        t / 60 % 60
    )
}

/// The rip log: drive and settings, the disc as read (TOC, codes, CD-Text),
/// and each track's checksums and verdict.
pub fn log(disc: &Disc, meta: &AlbumMeta, opts: &RipOptions, results: &[TrackResult]) -> String {
    let mut s = String::new();
    let toc = &disc.toc;
    let _ = writeln!(s, "Kyumus {} rip log, {}", env!("CARGO_PKG_VERSION"), now());
    let _ = writeln!(s);
    let _ = writeln!(s, "{} / {}", meta.artist, meta.title);
    if let Some(d) = &disc.drive {
        let _ = writeln!(
            s,
            "Drive:                 {} {} (firmware {})",
            d.vendor, d.model, d.revision
        );
    }
    let _ = writeln!(s, "Read offset correction: {:+}", opts.offset);
    let _ = writeln!(
        s,
        "Overread:              no (samples beyond the disc are silence)"
    );
    let _ = writeln!(
        s,
        "Read mode:             secure (cdparanoia, full paranoia), {} retries per sector",
        opts.retries
    );
    let _ = writeln!(s, "C2 pointers:           not used");
    let _ = writeln!(
        s,
        "Output:                FLAC (libFLAC, level 8), each file checked by decoding"
    );
    let _ = writeln!(s);
    let _ = writeln!(s, "MusicBrainz disc ID:   {}", ids::musicbrainz(toc));
    let _ = writeln!(s, "MusicBrainz TOC:       {}", ids::musicbrainz_toc(toc));
    if let Some(mb) = &meta.musicbrainz {
        let _ = writeln!(
            s,
            "MusicBrainz release:   https://musicbrainz.org/release/{}",
            mb.release
        );
    }
    let ar = AccurateRipId::new(toc);
    let _ = writeln!(s, "AccurateRip ID:        {}", ar.name());
    let _ = writeln!(s, "FreeDB ID:             {:08x}", ids::freedb(toc));
    let _ = writeln!(
        s,
        "Barcode (from disc):   {}",
        disc.mcn.as_deref().unwrap_or("none")
    );
    for (k, v) in [
        ("Label", meta.labels.join(" / ")),
        ("Catalogue number", meta.catalog_numbers.join(" / ")),
        (
            "Barcode (release)",
            meta.barcode.clone().unwrap_or_default(),
        ),
        ("Country", meta.country.clone().unwrap_or_default()),
        ("Release date", meta.date.clone().unwrap_or_default()),
        (
            "Original date",
            meta.original_date.clone().unwrap_or_default(),
        ),
        ("Edition", meta.edition.clone().unwrap_or_default()),
    ] {
        if !v.is_empty() {
            let _ = writeln!(s, "{:<22} {v}", format!("{k}:"));
        }
    }
    if !disc.cdtext.is_empty() {
        let _ = writeln!(s, "CD-Text:               {:?}", disc.cdtext);
    }
    let _ = writeln!(s);
    let _ = writeln!(s, "Table of contents");
    let _ = writeln!(
        s,
        "  Track |   Start   |  Length   | Start sector | End sector | Flags"
    );
    for t in &toc.tracks {
        let len = toc.track_sectors(t.number).unwrap_or(0);
        let mut flags = Vec::new();
        if !t.audio {
            flags.push("data");
        }
        if t.preemphasis == Some(true) {
            flags.push("pre-emphasis");
        }
        if t.copy_permitted == Some(true) {
            flags.push("copy permitted");
        }
        let _ = writeln!(
            s,
            "  {:>5} | {:>9} | {:>9} | {:>12} | {:>10} | {}",
            t.number,
            msf(t.start),
            msf(len),
            t.start,
            t.start + len - 1,
            flags.join(", ")
        );
    }
    let _ = writeln!(s, "  Lead-out sector: {}", toc.leadout);
    if toc.hidden_pregap() > 0 {
        let _ = writeln!(
            s,
            "  Audio before track 1 (pregap): {} (not ripped)",
            msf(toc.hidden_pregap())
        );
    }
    let _ = writeln!(s);
    for r in results {
        let _ = writeln!(s, "Track {:>2}", r.number);
        let _ = writeln!(
            s,
            "  File:            {}",
            r.file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        if let Some(isrc) = disc.isrcs.get(&r.number) {
            let _ = writeln!(s, "  ISRC:            {isrc}");
        }
        let crcs: Vec<String> = r.crcs.iter().map(|c| format!("{c:08X}")).collect();
        let _ = writeln!(s, "  Read CRC32:      {}", crcs.join(", "));
        let _ = writeln!(
            s,
            "  AccurateRip:     v1 {:08X}, v2 {:08X}",
            r.checksums.v1, r.checksums.v2
        );
        let _ = writeln!(
            s,
            "  Reading:         {} corrections, {} read errors, {} cache errors",
            r.events.fixed, r.events.read_errors, r.events.cache_errors
        );
        if !r.suspect.is_empty() {
            let at: Vec<String> = r
                .suspect
                .iter()
                .map(|&sec| {
                    let start = toc.track(r.number).map_or(0, |t| t.start);
                    format!("{} (sector {sec})", msf(sec - start))
                })
                .collect();
            let _ = writeln!(s, "  Suspect sectors: {}", at.join(", "));
        }
        let verdict = match r.verdict {
            Verdict::Accurate { v2, confidence } => format!(
                "accurately ripped (AccurateRip v{}, confidence {confidence})",
                if v2 { 2 } else { 1 }
            ),
            Verdict::Copied if r.accuraterip_mismatch => {
                "copy verified by identical reads; no AccurateRip match (another pressing?)".into()
            }
            Verdict::Copied => "copy verified by identical reads (not in AccurateRip)".into(),
            Verdict::Unverified => "NOT VERIFIED: reads disagreed; best read kept".into(),
        };
        let _ = writeln!(s, "  Result:          {verdict}");
        let _ = writeln!(s);
    }
    let accurate = results
        .iter()
        .filter(|r| matches!(r.verdict, Verdict::Accurate { .. }))
        .count();
    let copied = results
        .iter()
        .filter(|r| r.verdict == Verdict::Copied)
        .count();
    let bad = results
        .iter()
        .filter(|r| r.verdict == Verdict::Unverified)
        .count();
    let _ = writeln!(
        s,
        "{} tracks: {accurate} accurately ripped, {copied} verified by re-reading, {bad} not verified",
        results.len()
    );
    let frames: i64 = results
        .iter()
        .filter_map(|r| toc.track_sectors(r.number))
        .map(|sec| i64::from(sec) * FRAMES_PER_SECTOR)
        .sum();
    let _ = writeln!(s, "{frames} frames of audio");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        // "123456789" is the standard CRC-32 check; pack it into frames
        // (with one byte of padding that changes the value) instead.
        let bytes = b"12345678";
        let frames = [
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        ];
        // CRC-32 of "12345678".
        assert_eq!(crc32(&frames), 0x9AE0_DAAF);
    }

    #[test]
    fn credits_map_to_standard_tags() {
        let c = Credit::new("instrument", "Player", Some("bass guitar".into()));
        assert_eq!(
            credit_tag(&c),
            ("PERFORMER".into(), "Player (bass guitar)".into())
        );
        let c = Credit::new("edited at", "Studio", None);
        assert_eq!(credit_tag(&c), ("EDITED_AT".into(), "Studio".into()));
        let c = Credit::new("phonographic copyright", "Label", None);
        assert_eq!(credit_tag(&c).1, "℗ Label");
    }

    fn sample() -> (Disc, AlbumMeta) {
        use kyumus_cd::{CdText, Toc, Track};
        let track = |number, start| Track {
            number,
            start,
            audio: true,
            preemphasis: Some(number == 2),
            copy_permitted: Some(false),
            channels: Some(2),
        };
        let disc = Disc {
            toc: Toc {
                tracks: vec![track(1, 0), track(2, 15_000)],
                leadout: 30_000,
            },
            mcn: Some("5016578100221".into()),
            isrcs: [(1, "GBAAA8600001".to_owned())].into(),
            cdtext: CdText::default(),
            track_cdtext: Default::default(),
            drive: None,
        };
        let mut meta = AlbumMeta::from_disc(&disc);
        meta.title = "Album \"Live\"".into();
        meta.labels = vec!["Label".into()];
        meta.catalog_numbers = vec!["CAT 1".into()];
        meta.credits = vec![Credit::new("recorded at", "Studio", Some("1986".into()))];
        meta.tracks[1].composers = vec!["Writer".into()];
        (disc, meta)
    }

    #[test]
    fn cue_sheet_records_the_disc() {
        let (disc, meta) = sample();
        let cue = cue(&disc, &meta);
        assert!(cue.contains("CATALOG 5016578100221\n"));
        assert!(cue.contains("TITLE \"Album 'Live'\"\n"));
        assert!(cue.contains("FILE \"01 Track 1.flac\" WAVE\n  TRACK 01 AUDIO\n"));
        assert!(cue.contains("    ISRC GBAAA8600001\n"));
        assert!(cue.contains("  TRACK 02 AUDIO\n    TITLE \"Track 2\"\n    PERFORMER \"Unknown Artist\"\n    FLAGS PRE\n"));
    }

    #[test]
    fn tags_include_release_details_and_credits() {
        let (_, meta) = sample();
        let t = tags(&meta, meta.tracks.get(1), 2, 2);
        let has = |k: &str, v: &str| t.iter().any(|(a, b)| a == k && b == v);
        assert!(has("LABEL", "Label"));
        assert!(has("CATALOGNUMBER", "CAT 1"));
        assert!(has("BARCODE", "5016578100221"));
        assert!(has("RECORDED_AT", "Studio (1986)"));
        assert!(has("COMPOSER", "Writer"));
        assert!(has("PREEMPHASIS", "1"));
        assert!(has("TRACKNUMBER", "2"));
        assert!(has("MUSICBRAINZ_DISCID", &meta.musicbrainz_disc_id));
    }

    #[test]
    fn tagged_rip_shows_release_details() {
        let (_, meta) = sample();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("01.flac");
        kyumus_player::flac::encode(&[0u32; 4410], &path).unwrap();
        write_tags(&path, tags(&meta, meta.tracks.first(), 1, 2)).unwrap();
        let d = crate::tags::release_details(&path);
        let has = |k: &str, v: &str| d.iter().any(|(a, b)| a == k && b == v);
        assert!(has("Label", "Label"), "{d:?}");
        assert!(has("Catalogue number", "CAT 1"), "{d:?}");
        assert!(has("Barcode", "5016578100221"), "{d:?}");
        assert!(has("Recorded at", "Studio (1986)"), "{d:?}");
        // The ordinary reader sees the standard fields too.
        let v = crate::tags::read(&path).unwrap();
        assert_eq!(v[&crate::tags::Field::CatalogNumber], ["CAT 1"]);
        assert_eq!(v[&crate::tags::Field::Isrc], ["GBAAA8600001"]);
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(safe_name("AC/DC: Live?"), "AC_DC_ Live_");
    }
}
