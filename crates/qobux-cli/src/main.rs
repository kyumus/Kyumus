mod library;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use qobux_player::gst;
use qobux_player::{Output, Player, SignalPath, Verdict, alsa, pipewire, testsignal};

#[derive(Parser)]
#[command(name = "qobux-cli", version, about = "Qobux command-line tools")]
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
        Command::Library(cmd) => library::run(cmd, &library::Paths::resolve(cli.data_dir)?),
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
    let player = Player::new(output.clone()).context("building player")?;
    player.load(files)?;

    if output == Output::PipeWire
        && let Some(s) = pipewire::clock_settings()
        && let Some(f) = s.force_rate
    {
        eprintln!(
            "warning: PipeWire clock.force-rate={f}; every stream will be resampled to {f} Hz"
        );
    }

    let bus = player.bus();
    player.play()?;

    let mut results: Vec<(String, SignalPath)> = Vec::new();
    let mut track_started = Instant::now();
    let mut skipped = false;
    let mut last_path: Option<SignalPath> = None;
    let mut current: Option<String> = None;

    loop {
        if let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(200)) {
            use gst::MessageView;
            match msg.view() {
                MessageView::Eos(_) => break,
                MessageView::Error(e) => {
                    let hint = if e.error().to_string().contains("busy") {
                        "\nhint: another program (usually PipeWire) holds the device; stop playback elsewhere or try --output pipewire"
                    } else {
                        ""
                    };
                    bail!(
                        "{}\n  debug: {}{hint}",
                        e.error(),
                        e.debug().unwrap_or_default()
                    );
                }
                MessageView::StreamStart(_) => {
                    track_started = Instant::now();
                    skipped = false;
                    last_path = None;
                    current = player.current_uri();
                    let name = current.as_deref().map(display_name).unwrap_or_default();
                    println!("\n▶ {name}");
                }
                _ => {}
            }
        }

        // Sample the signal path once the track has settled.
        if track_started.elapsed() > Duration::from_millis(600) {
            let path = player.signal_path();
            if last_path.as_ref() != Some(&path) && path.source.is_some() {
                print_path(&path);
                if let Some(uri) = &current {
                    results.retain(|(u, _)| u != uri);
                    results.push((uri.clone(), path.clone()));
                }
                last_path = Some(path);
            }
        }

        if let (Some(limit), false) = (preview, skipped)
            && track_started.elapsed() >= limit
        {
            if let Some(dur) = player.duration() {
                let target = dur.saturating_sub(gst::ClockTime::from_mseconds(2000));
                if player.position().is_some_and(|p| p < target) {
                    player.seek(target)?;
                }
            }
            skipped = true;
        }
    }
    player.stop()?;

    println!("\nSummary");
    let mut all_ok = true;
    for (uri, path) in &results {
        let verdict = path
            .verdict
            .as_ref()
            .map_or("unknown (no hardware state)".into(), ToString::to_string);
        all_ok &= matches!(path.verdict, Some(Verdict::BitPerfect));
        println!(
            "  {:<12} {}",
            if matches!(path.verdict, Some(Verdict::BitPerfect)) {
                "OK"
            } else {
                "CHECK"
            },
            display_name(uri)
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
        |v: &Option<qobux_player::AudioFormat>| v.as_ref().map_or("?".into(), ToString::to_string);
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

fn display_name(uri: &str) -> String {
    gst::glib::filename_from_uri(uri)
        .map(|(p, _)| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .unwrap_or_else(|_| uri.to_owned())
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
