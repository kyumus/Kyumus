//! `kyumus-cli lyrics`: show a track's lyrics, from beside the file or its
//! tags, or (with --online) from LRCLIB.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::Args;
use kyumus_import::lrclib::{self, Found};
use kyumus_library::lyrics::{self, Lyrics, LyricsSource};

#[derive(Args)]
pub struct LyricsArgs {
    file: PathBuf,
    /// Look on LRCLIB if the file has none (sends artist, title, album and
    /// length to lrclib.net).
    #[arg(long)]
    online: bool,
}

pub fn run(a: LyricsArgs) -> Result<()> {
    let found = match lyrics::read_local(&a.file) {
        Some(l) => Some(l),
        None if a.online => {
            let t = kyumus_library::read_path(&a.file);
            let q = lrclib::Query {
                artist: t.artists.join(", "),
                title: t.title.clone(),
                album: t.album.clone().unwrap_or_default(),
                duration: Duration::from_millis(t.stream.duration_ms),
            };
            match lrclib::find(&q)? {
                Some(Found::Synced(s) | Found::Plain(s)) => Some(Lyrics {
                    lines: lyrics::parse(&s),
                    source: LyricsSource::Online,
                }),
                Some(Found::Instrumental) => {
                    println!("(instrumental)");
                    return Ok(());
                }
                None => None,
            }
        }
        None => None,
    };
    let Some(l) = found else {
        println!("no lyrics found");
        return Ok(());
    };
    eprintln!(
        "{} lyrics, {} lines, from {}",
        if l.synced() { "synced" } else { "plain" },
        l.lines.len(),
        match &l.source {
            LyricsSource::File(p) => p.display().to_string(),
            LyricsSource::Embedded => "the file's tags".into(),
            LyricsSource::Online => "LRCLIB".into(),
        }
    );
    for line in &l.lines {
        match line.at {
            Some(t) => println!(
                "[{:02}:{:05.2}] {}",
                t.as_secs() / 60,
                t.as_secs_f64() % 60.0,
                line.text
            ),
            None => println!("{}", line.text),
        }
    }
    Ok(())
}
