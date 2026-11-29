mod cd;
mod cover;
mod import;
mod library;
mod lyrics;
mod playlist;
mod replaygain;
mod tags;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use kyumus_player::gst;
use kyumus_player::{
    Engine, Event, Output, ReplayGain, SignalPath, Track, Verdict, alsa, pipewire, testsignal,
};

#[derive(Parser)]
#[command(name = "kyumus-cli", version, about = "Kyumus command-line tools")]
struct Cli {
    /// Keep the library database and cover cache here instead of the XDG
    /// data and cache folders.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Manage and query the music library index.
    #[command(subcommand)]
    Library(library::LibraryCommand),
    /// Measure an album's loudness for ReplayGain (writes tags only with --write).
    #[command(name = "replaygain")]
    ReplayGain(replaygain::ReplayGainArgs),
    /// Set or find an album's cover.
    #[command(subcommand)]
    Cover(cover::CoverCommand),
    /// Show or change tags (undo with `import --undo`).
    #[command(subcommand)]
    Tags(tags::TagsCommand),
    /// Playlists: list, show, import/export M3U, smart playlists.
    #[command(subcommand)]
    Playlist(playlist::PlaylistCommand),
    /// Show a track's lyrics (from an .lrc file, its tags, or --online).
    Lyrics(lyrics::LyricsArgs),
    /// File a zip or folder of music (a Qobuz purchase, say) into the library.
    Import(import::ImportArgs),
    /// Read and rip audio CDs.
    #[command(subcommand)]
    Cd(cd::CdCommand),
    /// List playback devices, their capabilities, and PipeWire clock settings.
    Devices,
    /// Play files gaplessly and report the signal path for each track.
    Play {
        #[arg(long, value_enum, default_value_t = OutputKind::Alsa)]
        output: OutputKind,
        /// ALSA device for `--output alsa`, e.g. hw:0,0 or hw:AUDIO,0.
        #[arg(long, default_value = "hw:0,0")]
        device: String,
        /// Play only this many seconds of each track, then skip to its last
        /// two seconds so the transition to the next track is still exercised.
        #[arg(long)]
        preview: Option<u64>,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Write quiet sine-tone FLAC files at a range of rates and depths.
    GenTones {
        dir: PathBuf,
        #[arg(long, default_value_t = 6)]
        seconds: u32,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputKind {
    System,
    Pipewire,
    Alsa,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Library(cmd) => library::run(cmd, &library::resolve_paths(cli.data_dir)?),
        Command::ReplayGain(a) => replaygain::run(a, &library::resolve_paths(cli.data_dir)?),
        Command::Cover(c) => cover::run(c, &library::resolve_paths(cli.data_dir)?),
        Command::Tags(c) => tags::run(c, &library::resolve_paths(cli.data_dir)?),
        Command::Playlist(c) => playlist::run(c, &library::resolve_paths(cli.data_dir)?),
        Command::Lyrics(a) => lyrics::run(a),
        Command::Import(a) => import::run(a, &library::resolve_paths(cli.data_dir)?),
        Command::Cd(c) => cd::run(c, cli.data_dir),
        Command::Devices => devices(),
        Command::Play {
            output,
            device,
            preview,
            files,
        } => {
            let output = match output {
                OutputKind::System => Output::System,
                OutputKind::Pipewire => Output::PipeWire,
                OutputKind::Alsa => Output::Alsa { device },
            };
            play(output, preview.map(Duration::from_secs), &files)
        }
        Command::GenTones { dir, seconds } => gen_tones(&dir, seconds),
    }
}

fn devices() -> Result<()> {
    println!("ALSA playback devices");
    for d in alsa::playback_devices() {
        let state = match alsa::hw_params(d.card, d.device) {
            Some(p) => format!("open: {} ({})", p.format, p.raw_format),
            None => "closed".into(),
        };
        println!("  {}  {} / {}  [{state}]", d.hw_name(), d.card_name, d.name);
        for c in &d.capabilities {
            let rates: Vec<String> = c
                .rates
                .iter()
                .map(|r| format!("{}", *r as f64 / 1000.0))
                .collect();
            println!(
                "      {:<18} {} kHz",
                c.format.to_string(),
                rates.join(", ")
            );
        }
    }
    println!();
    match pipewire::clock_settings() {
        Some(s) => {
            println!("PipeWire clock");
            println!("  rate           {}", opt(s.rate));
            println!("  allowed-rates  {:?}", s.allowed_rates);
            println!("  force-rate     {}", opt(s.force_rate));
            println!("  force-quantum  {}", opt(s.force_quantum));
        }
        None => println!("PipeWire: not reachable (pw-metadata failed)"),
    }
    Ok(())
}

fn opt(v: Option<u32>) -> String {
    v.map_or_else(|| "-".into(), |n| n.to_string())
}

fn play(output: Output, preview: Option<Duration>, files: &[PathBuf]) -> Result<()> {
    use std::cell::RefCell;
    use std::rc::Rc;

    if output == Output::PipeWire
        && let Some(s) = pipewire::clock_settings()
        && let Some(f) = s.force_rate
    {
        eprintln!(
            "warning: PipeWire clock.force-rate={f}; every stream will be resampled to {f} Hz"
        );
    }
    let tracks = files
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let path = std::fs::canonicalize(p).with_context(|| p.display().to_string())?;
            Ok(Track { id: i as i64, path })
        })
        .collect::<Result<Vec<_>>>()?;

    let engine = Engine::new(output, ReplayGain::Off).context("building player")?;
    let main_loop = gst::glib::MainLoop::new(None, false);
    // (track index, last signal path) per track, and any error.
    let results: Rc<RefCell<Vec<(usize, SignalPath)>>> = Rc::default();
    let error: Rc<RefCell<Option<String>>> = Rc::default();
    let current: Rc<RefCell<Option<(usize, Instant)>>> = Rc::default();
    {
        let main_loop = main_loop.clone();
        let results = results.clone();
        let error = error.clone();
        let current = current.clone();
        let tracks = tracks.clone();
        engine.connect(move |e| match e {
            Event::Track(Some(i)) => {
                current.replace(Some((*i, Instant::now())));
                println!("\n▶ {}", display_name(&tracks[*i].path));
            }
            Event::SignalPath(p) => {
                let Some((i, _)) = *current.borrow() else {
                    return;
                };
                let mut r = results.borrow_mut();
                if r.last().is_some_and(|(j, last)| *j == i && last == p) {
                    return;
                }
                print_path(p);
                r.retain(|(j, _)| *j != i);
                r.push((i, p.clone()));
            }
            Event::Ended => main_loop.quit(),
            Event::Error(m) => {
                error.replace(Some(m.clone()));
                main_loop.quit();
            }
            _ => {}
        });
    }
    engine.play_tracks(tracks.clone(), 0);

    // Preview: after `preview` of each track, jump to its last two seconds so
    // every transition still runs.
    if let Some(limit) = preview {
        let engine = engine.clone();
        let current = current.clone();
        let skipped: RefCell<Option<usize>> = RefCell::default();
        gst::glib::timeout_add_local(Duration::from_millis(100), move || {
            if let Some((i, started)) = *current.borrow()
                && *skipped.borrow() != Some(i)
                && started.elapsed() >= limit
                && let Some(dur) = engine.duration()
            {
                let target = dur.saturating_sub(Duration::from_secs(2));
                if engine.position().is_some_and(|p| p < target) {
                    engine.seek(target);
                }
                skipped.replace(Some(i));
            }
            gst::glib::ControlFlow::Continue
        });
    }
    main_loop.run();
    engine.stop();
    if let Some(e) = error.borrow().as_ref() {
        bail!("{e}");
    }

    println!("\nSummary");
    let mut all_ok = true;
    for (i, path) in results.borrow().iter() {
        let ok = matches!(path.verdict, Some(Verdict::BitPerfect));
        all_ok &= ok;
        let verdict = path
            .verdict
            .as_ref()
            .map_or("unknown (no hardware state)".into(), ToString::to_string);
        println!(
            "  {:<12} {}",
            if ok { "OK" } else { "CHECK" },
            display_name(&tracks[*i].path)
        );
        println!("               {verdict}");
    }
    if !all_ok {
        std::process::exit(2);
    }
    Ok(())
}

fn print_path(p: &SignalPath) {
    let f =
        |v: &Option<kyumus_player::AudioFormat>| v.as_ref().map_or("?".into(), ToString::to_string);
    println!("  source    {}", f(&p.source));
    println!("  to sink   {}", f(&p.sink));
    match &p.hardware {
        Some((dev, fmt)) => println!("  hardware  {fmt}  [{dev}]"),
        None => println!("  hardware  ? (no open ALSA playback stream found)"),
    }
    if let Some(v) = &p.verdict {
        println!("  verdict   {v}");
    }
}

fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn gen_tones(dir: &std::path::Path, seconds: u32) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let set = [
        (44_100, 16),
        (48_000, 24),
        (88_200, 24),
        (96_000, 24),
        (176_400, 24),
        (192_000, 24),
        (352_800, 24),
        (384_000, 24),
    ];
    for (i, (rate, depth)) in set.into_iter().enumerate() {
        let path = dir.join(format!(
            "{:02}-tone-{depth}bit-{}k.flac",
            i + 1,
            rate as f64 / 1000.0
        ));
        testsignal::write_flac(&path, rate, depth, seconds)?;
        println!("{}", path.display());
    }
    Ok(())
}
