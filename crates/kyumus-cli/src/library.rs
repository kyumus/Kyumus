//! `kyumus-cli library …`: drive the library index from the command line.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use kyumus_library::{
    AlbumQuery, AlbumScope, AlbumSort, ArtistRole, FormatFilter, Library, Phase, Progress,
    ScanReport, SearchKind, Watcher,
};

#[derive(Subcommand)]
pub enum LibraryCommand {
    /// Add a music folder to the library (then run `scan`).
    Add { dir: PathBuf },
    /// Remove a music folder and everything indexed under it.
    Remove { dir: PathBuf },
    /// List the library's music folders.
    Roots,
    /// Bring the index up to date. With folders, scan only those.
    Scan { dirs: Vec<PathBuf> },
    /// Summary counts.
    Stats,
    /// List albums.
    Albums {
        #[arg(long, value_enum, default_value_t = Sort::Artist)]
        sort: Sort,
        #[arg(long, default_value_t = 30)]
        limit: u32,
        #[arg(long, default_value_t = 0)]
        offset: u32,
        /// Only albums whose best copy is in this format class.
        #[arg(long, value_enum, default_value_t = Format::All)]
        format: Format,
        /// Only albums by this artist ID.
        #[arg(long)]
        artist: Option<i64>,
        /// Only albums with tracks in this genre ID.
        #[arg(long)]
        genre: Option<i64>,
    },
    /// List album artists (or composers) with album counts.
    Artists {
        #[arg(long)]
        composers: bool,
    },
    /// List genres with album counts.
    Genres,
    /// A composer's works and the albums recording them.
    Works { composer: i64 },
    /// Show one album with its variants and tracks.
    Album { id: i64 },
    /// Search artists, albums and tracks.
    Search {
        query: Vec<String>,
        #[arg(long, default_value_t = 8)]
        limit: u32,
    },
    /// Watch the music folders and rescan as files change (Ctrl-C to stop).
    Watch,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Format {
    All,
    Hires,
    Cd,
    Lossy,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Sort {
    Artist,
    Title,
    Year,
    Added,
}

pub use kyumus_library::Paths;

pub fn resolve_paths(data_dir: Option<PathBuf>) -> Result<Paths> {
    Paths::resolve(data_dir).context("no home directory to keep the library in")
}

pub fn run(cmd: LibraryCommand, paths: &Paths) -> Result<()> {
    let mut lib = Library::open(&paths.db, &paths.cache)
        .with_context(|| format!("opening {}", paths.db.display()))?;
    match cmd {
        LibraryCommand::Add { dir } => {
            if lib.add_root(&dir)? {
                println!("added {}; run `kyumus-cli library scan`", dir.display());
            } else {
                println!("{} is already in the library", dir.display());
            }
        }
        LibraryCommand::Remove { dir } => {
            let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
            if !lib.remove_root(&dir)? {
                bail!("{} is not a library folder", dir.display());
            }
            println!("removed {}", dir.display());
        }
        LibraryCommand::Roots => {
            for r in lib.roots()? {
                println!("{}", r.display());
            }
        }
        LibraryCommand::Scan { dirs } => {
            if dirs.is_empty() && lib.roots()?.is_empty() {
                bail!("no music folders yet: `kyumus-cli library add ~/Music`");
            }
            let progress = ProgressLine::new();
            let report = if dirs.is_empty() {
                lib.scan(&|p| progress.show(p))?
            } else {
                lib.scan_paths(&dirs, &|p| progress.show(p))?
            };
            progress.clear();
            print_report(&report);
        }
        LibraryCommand::Stats => stats(&lib)?,
        LibraryCommand::Albums {
            sort,
            limit,
            offset,
            format,
            artist,
            genre,
        } => {
            let sort = match sort {
                Sort::Artist => AlbumSort::Artist,
                Sort::Title => AlbumSort::Title,
                Sort::Year => AlbumSort::Year,
                Sort::Added => AlbumSort::RecentlyAdded,
            };
            let filter = match format {
                Format::All => FormatFilter::All,
                Format::Hires => FormatFilter::HiRes,
                Format::Cd => FormatFilter::Cd,
                Format::Lossy => FormatFilter::Lossy,
            };
            let scope = match (artist, genre) {
                (Some(id), _) => AlbumScope::Artist(id),
                (_, Some(id)) => AlbumScope::Genre(id),
                _ => AlbumScope::All,
            };
            let start = std::time::Instant::now();
            let all = lib.album_list(&AlbumQuery {
                sort,
                filter,
                scope,
            })?;
            let took = start.elapsed();
            let total = all.len();
            for a in all.into_iter().skip(offset as usize).take(limit as usize) {
                let year = a.year.map_or("    ".into(), |y| y.to_string());
                let hires = if a.best.is_hi_res() { "Hi-Res" } else { "" };
                let more = if a.variants > 1 {
                    format!(" +{}", a.variants - 1)
                } else {
                    String::new()
                };
                let art = if a.art.is_some() { ' ' } else { '·' };
                println!(
                    "{:>6} {art} {year}  {:<34.34} {:<40.40} {:>14}{more} {hires}",
                    a.id,
                    a.artist,
                    a.title,
                    a.best.to_string()
                );
            }
            eprintln!("{total} albums in {took:.2?}");
        }
        LibraryCommand::Artists { composers } => {
            let start = std::time::Instant::now();
            let role = if composers {
                ArtistRole::Composer
            } else {
                ArtistRole::AlbumArtist
            };
            let artists = lib.artists(role)?;
            let took = start.elapsed();
            for a in &artists {
                let art = if a.art.is_some() { ' ' } else { '·' };
                println!("{:>6} {art} {:<40.40} {:>4}", a.id, a.name, a.albums);
            }
            eprintln!("{} artists in {took:.2?}", artists.len());
        }
        LibraryCommand::Genres => {
            let start = std::time::Instant::now();
            let genres = lib.genres()?;
            let took = start.elapsed();
            for g in &genres {
                println!("{:>6}  {:<40.40} {:>4}", g.id, g.name, g.albums);
            }
            eprintln!("{} genres in {took:.2?}", genres.len());
        }
        LibraryCommand::Works { composer } => {
            let start = std::time::Instant::now();
            let works = lib.works(composer)?;
            let took = start.elapsed();
            for w in &works {
                println!("{}", w.title);
                for r in &w.recordings {
                    let year = r.year.map_or("    ".into(), |y| y.to_string());
                    println!(
                        "    {year}  {} — {}  ({} track{})",
                        r.artist,
                        r.album,
                        r.tracks,
                        if r.tracks == 1 { "" } else { "s" }
                    );
                }
            }
            eprintln!("{} works in {took:.2?}", works.len());
        }
        LibraryCommand::Album { id } => album(&lib, id)?,
        LibraryCommand::Search { query, limit } => {
            let q = query.join(" ");
            let t = Instant::now();
            let hits = lib.search(&q, limit)?;
            for h in &hits {
                let kind = match h.kind {
                    SearchKind::Artist => "artist",
                    SearchKind::Album => "album",
                    SearchKind::Track => "track",
                };
                println!("{kind:<7} {:>6}  {}  —  {}", h.id, h.label, h.detail);
            }
            eprintln!("{} results in {:.1?}", hits.len(), t.elapsed());
        }
        LibraryCommand::Watch => watch(lib)?,
    }
    Ok(())
}

fn stats(lib: &Library) -> Result<()> {
    let s = lib.stats()?;
    let hours = s.duration_ms / 3_600_000;
    let gib = s.bytes as f64 / (1u64 << 30) as f64;
    println!("tracks            {}", s.tracks);
    println!(
        "albums            {}  ({} compilations, {} with more than one copy)",
        s.albums,
        s.compilations,
        s.variants - s.albums
    );
    println!("hi-res albums     {}", s.hi_res_albums);
    println!("album artists     {}", s.artists);
    println!("composers         {}", s.composers);
    println!("genres            {}", s.genres);
    println!("without cover     {}", s.albums_without_art);
    println!("unreadable tags   {}", s.tag_errors);
    println!("playing time      {hours} h");
    println!("size              {gib:.1} GiB");
    let codecs: Vec<String> = s.codecs.iter().map(|(c, n)| format!("{c} {n}")).collect();
    println!("codecs            {}", codecs.join(", "));
    Ok(())
}

fn album(lib: &Library, id: i64) -> Result<()> {
    let Some(a) = lib.album(id)? else {
        bail!("no album with id {id}");
    };
    let s = &a.summary;
    println!("{} — {}", s.artist, s.title);
    let mut facts = Vec::new();
    if let Some(y) = s.year {
        facts.push(y.to_string());
    }
    if s.is_compilation {
        facts.push("compilation".into());
    }
    if let Some(t) = &a.release_type {
        facts.push(t.clone());
    }
    if !a.genres.is_empty() {
        facts.push(a.genres.join(", "));
    }
    println!("{}", facts.join(" · "));
    match &s.art {
        Some(art) => println!(
            "cover {}  palette {}",
            lib.art_cache().path(&art.hash, 512).display(),
            art.palette
        ),
        None => println!("no cover found"),
    }
    for v in &a.variants {
        println!("\n[{}]  {}", v.quality, v.dir.display());
        for t in &v.tracks {
            let n = match (t.disc, t.track) {
                (Some(d), Some(n)) if v.tracks.iter().any(|o| o.disc != t.disc) => {
                    format!("{d}.{n:02}")
                }
                (_, Some(n)) => format!("{n:02}"),
                _ => "  ".into(),
            };
            let secs = t.duration_ms / 1000;
            let artist = if t.artist != s.artist && !t.artist.is_empty() {
                format!("  ({})", t.artist)
            } else {
                String::new()
            };
            println!(
                "  {n:>5}  {:<50} {:>3}:{:02}{artist}",
                t.title,
                secs / 60,
                secs % 60
            );
        }
    }
    Ok(())
}

fn watch(mut lib: Library) -> Result<()> {
    let roots = lib.roots()?;
    if roots.is_empty() {
        bail!("no music folders yet: `kyumus-cli library add ~/Music`");
    }
    let (tx, rx) = std::sync::mpsc::channel::<Vec<PathBuf>>();
    let _watcher = Watcher::new(&roots, Duration::from_secs(2), move |dirs| {
        let _ = tx.send(dirs);
    })?;
    eprintln!("watching {} folder(s); Ctrl-C to stop", roots.len());
    for dirs in rx {
        for d in &dirs {
            eprintln!("changed: {}", d.display());
        }
        let report = lib.scan_paths(&dirs, &|_| {})?;
        print_report(&report);
    }
    Ok(())
}

fn print_report(r: &ScanReport) {
    println!(
        "{} files: {} added, {} updated, {} removed ({} read)",
        r.files, r.added, r.updated, r.removed, r.read
    );
    println!(
        "{} albums updated; covers: {} cached, {} not found",
        r.albums_touched, r.art_updated, r.art_missing
    );
    println!(
        "time: walk {:.2?}, tags {:.2?}, index {:.2?}, covers {:.2?}",
        r.walk_time, r.read_time, r.write_time, r.art_time
    );
    if r.skipped_non_utf8 > 0 {
        println!(
            "skipped {} paths that aren't valid UTF-8",
            r.skipped_non_utf8
        );
    }
    if !r.empty_files.is_empty() {
        println!(
            "skipped {} empty (0-byte) audio files, e.g.",
            r.empty_files.len()
        );
        for path in r.empty_files.iter().take(3) {
            println!("  {path}");
        }
    }
    if !r.tag_errors.is_empty() {
        println!(
            "{} files have unreadable tags (listed by file name):",
            r.tag_errors.len()
        );
        for (path, err) in r.tag_errors.iter().take(10) {
            println!("  {path}: {err}");
        }
        if r.tag_errors.len() > 10 {
            println!("  … and {} more", r.tag_errors.len() - 10);
        }
    }
}

/// A single self-overwriting progress line on stderr, throttled.
struct ProgressLine {
    last: Mutex<Instant>,
}

impl ProgressLine {
    fn new() -> Self {
        Self {
            last: Mutex::new(Instant::now() - Duration::from_secs(1)),
        }
    }

    fn show(&self, p: Progress) {
        let mut last = self.last.lock().expect("progress lock");
        if last.elapsed() < Duration::from_millis(100) && p.done != p.total {
            return;
        }
        *last = Instant::now();
        let phase = match p.phase {
            Phase::Walking => "finding files",
            Phase::Reading => "reading tags",
            Phase::Writing => "updating index",
            Phase::Artwork => "caching covers",
        };
        let count = if p.total > 0 {
            format!(" {}/{}", p.done, p.total)
        } else {
            String::new()
        };
        eprint!("\r\x1b[2K{phase}{count}");
        let _ = std::io::stderr().flush();
    }

    fn clear(&self) {
        eprint!("\r\x1b[2K");
    }
}
