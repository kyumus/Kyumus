//! `kyumus-cli playlist`: list, show, import and export playlists, and make
//! smart ones.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use kyumus_library::{Library, Paths, SmartFormat, SmartRule, SmartSort, read_m3u, write_m3u};

#[derive(Subcommand)]
pub enum PlaylistCommand {
    /// List playlists.
    List,
    /// Show a playlist's tracks.
    Show { id: i64 },
    /// Import an M3U/M3U8 file as a new playlist.
    Import { file: PathBuf },
    /// Write a playlist to an M3U8 file.
    Export { id: i64, file: PathBuf },
    /// Make a smart playlist.
    Smart {
        name: String,
        #[arg(long, value_enum, default_value_t = Format::Any)]
        format: Format,
        /// Only albums added in the last N days.
        #[arg(long)]
        days: Option<u32>,
        #[arg(long)]
        genre: Option<String>,
        #[arg(long)]
        artist: Option<String>,
        #[arg(long)]
        composer: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Delete a playlist (its music is not touched).
    Delete { id: i64 },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Format {
    Any,
    HiRes,
    Cd,
    Lossless,
    Lossy,
}

pub fn run(cmd: PlaylistCommand, paths: &Paths) -> Result<()> {
    let mut lib = Library::open_at(paths)?;
    match cmd {
        PlaylistCommand::List => {
            for p in lib.playlists()? {
                println!(
                    "{:>4}  {}{}  ({} tracks)",
                    p.id,
                    p.name,
                    if p.smart { " [smart]" } else { "" },
                    p.count
                );
            }
        }
        PlaylistCommand::Show { id } => {
            let d = lib.playlist(id)?.context("no such playlist")?;
            println!("{}", d.name);
            for (i, it) in d.items.iter().enumerate() {
                match &it.track {
                    Some(t) => println!("{:>4}. {} — {} ({})", i + 1, t.artist, t.title, t.album),
                    None => println!("{:>4}. [missing] {}", i + 1, it.path.display()),
                }
            }
        }
        PlaylistCommand::Import { file } => {
            let m = read_m3u(&file).with_context(|| format!("reading {}", file.display()))?;
            let id = lib.create_playlist(&m.name, None)?;
            lib.set_playlist_paths(id, &m.paths)?;
            let d = lib.playlist(id)?.context("playlist vanished")?;
            let missing = d.items.iter().filter(|i| i.track.is_none()).count();
            println!(
                "playlist {id} \"{}\": {} entries, {missing} not in the library",
                d.name,
                d.items.len()
            );
        }
        PlaylistCommand::Export { id, file } => {
            let d = lib.playlist(id)?.context("no such playlist")?;
            write_m3u(&file, &d.items).with_context(|| format!("writing {}", file.display()))?;
            println!("wrote {} entries to {}", d.items.len(), file.display());
        }
        PlaylistCommand::Smart {
            name,
            format,
            days,
            genre,
            artist,
            composer,
            limit,
        } => {
            let rule = SmartRule {
                format: match format {
                    Format::Any => SmartFormat::Any,
                    Format::HiRes => SmartFormat::HiRes,
                    Format::Cd => SmartFormat::Cd,
                    Format::Lossless => SmartFormat::Lossless,
                    Format::Lossy => SmartFormat::Lossy,
                },
                added_within_days: days,
                genre,
                artist,
                composer,
                limit,
                sort: SmartSort::RecentlyAdded,
                ..Default::default()
            };
            let n = lib.smart_track_ids(&rule)?.len();
            let id = lib.create_playlist(&name, Some(&rule))?;
            println!("smart playlist {id} \"{name}\": {n} tracks now");
        }
        PlaylistCommand::Delete { id } => {
            if lib.playlist(id)?.is_none() {
                bail!("no such playlist");
            }
            lib.delete_playlist(id)?;
        }
    }
    Ok(())
}
