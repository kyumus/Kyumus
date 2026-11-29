//! `kyumus-cli cover`: set an album's cover from a file, or find one online.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use kyumus_import::artwork::{self, Query};
use kyumus_library::{Paths, read_path};

#[derive(Subcommand)]
pub enum CoverCommand {
    /// Make IMAGE the cover of the album in DIR (the old one goes to the trash).
    Set { dir: PathBuf, image: PathBuf },
    /// Look for DIR's cover on the Cover Art Archive (via MusicBrainz). Saves
    /// it only with --save; otherwise writes it to --out to look at.
    Find {
        dir: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        save: bool,
    },
}

fn query(dir: &std::path::Path) -> Result<Query> {
    let track = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| kyumus_library::is_audio(p))
        .min()
        .context("no music in that folder")?;
    let t = read_path(&track);
    Ok(Query {
        musicbrainz_release: kyumus_import::tags::musicbrainz_release(&track),
        barcode: t.barcode.clone(),
        artist: t
            .album_artists
            .first()
            .or(t.artists.first())
            .cloned()
            .unwrap_or_default(),
        album: t.album.clone().unwrap_or_default(),
    })
}

pub fn run(cmd: CoverCommand, paths: &Paths) -> Result<()> {
    let journal = paths.db.with_file_name("journal");
    match cmd {
        CoverCommand::Set { dir, image } => {
            let bytes = artwork::read_image(&image)?;
            let j = artwork::set_cover(&dir, &bytes, "Cover")?;
            j.save(&journal)?;
            println!("cover set; undo with `kyumus-cli import --undo`");
        }
        CoverCommand::Find { dir, out, save } => {
            let q = query(&dir)?;
            println!("looking for {} — {}", q.artist, q.album);
            match artwork::find_online(&q)? {
                None => println!("no cover found"),
                Some(f) => {
                    println!(
                        "found via {}: {} — {} (release {}), {} KB",
                        f.via,
                        f.artist,
                        f.title,
                        f.release,
                        f.bytes.len() / 1024
                    );
                    if let Some(o) = out {
                        std::fs::write(&o, &f.bytes)?;
                        println!("written to {}", o.display());
                    }
                    if save {
                        artwork::set_cover(&dir, &f.bytes, "Cover")?.save(&journal)?;
                        println!("saved as the cover; undo with `kyumus-cli import --undo`");
                    }
                }
            }
        }
    }
    Ok(())
}
