//! `kyumus-cli replaygain`: measure an album's loudness (EBU R128) and,
//! with --write, store the results as ReplayGain 2.0 tags (undoable).

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Args;
use kyumus_import::tags::{self, Gain};
use kyumus_library::Paths;
use kyumus_player::loudness::{analyse_album, format_gain, format_peak};

#[derive(Args)]
pub struct ReplayGainArgs {
    /// The album's folder.
    dir: PathBuf,
    /// Write the results to the files' tags.
    #[arg(long)]
    write: bool,
}

pub fn run(a: ReplayGainArgs, paths: &Paths) -> Result<()> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(&a.dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| kyumus_library::is_audio(p))
        .collect();
    files.sort();
    anyhow::ensure!(!files.is_empty(), "no music in {}", a.dir.display());
    let t = Instant::now();
    let r = analyse_album(&files, &|done, total| eprint!("\r{done}/{total}"))?;
    eprintln!("\r{} tracks in {:.1?}", files.len(), t.elapsed());
    for t in &r.tracks {
        println!(
            "{:>7.2} LUFS  {:>9}  peak {}  {}",
            t.lufs,
            format_gain(t.gain()),
            format_peak(t.peak),
            t.path.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    println!(
        "{:>7.2} LUFS  {:>9}  peak {}  album",
        r.lufs,
        format_gain(r.gain()),
        format_peak(r.peak)
    );
    if a.write {
        let gains: Vec<Gain> = r
            .tracks
            .iter()
            .map(|t| Gain {
                path: t.path.clone(),
                gain: t.gain(),
                peak: t.peak,
            })
            .collect();
        let changes = tags::replaygain_changes(&gains, r.gain(), r.peak);
        let j = tags::write(&changes, "ReplayGain", &a.dir).context("writing tags")?;
        j.save(&paths.db.with_file_name("journal"))?;
        println!("written; undo with `kyumus-cli import --undo`");
    } else {
        println!("(not written: add --write to store these as ReplayGain tags)");
    }
    Ok(())
}
