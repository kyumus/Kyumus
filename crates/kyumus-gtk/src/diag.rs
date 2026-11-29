//! Local diagnostics. Nothing here leaves the computer.
//!
//! - A log file (`kyumus.log`, rotated at 1 MB) gets Kyumus's own warnings and
//!   errors, GLib/GTK warnings, and panics with a backtrace.
//! - A panic also leaves `last-crash.txt`; the next start offers to copy it.
//! - [`report`] puts together the "Debugging Information" shown in About,
//!   which libadwaita lets the user copy or save. Home folder paths are
//!   written as `~`.
//!
//! The log lives in `$XDG_STATE_HOME/kyumus` (in the Flatpak,
//! `~/.var/app/<id>/.local/state/kyumus`), or in `<data-dir>/logs` with
//! `--data-dir`.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use adw::glib;

const MAX_LOG: u64 = 1024 * 1024;
const LOG: &str = "kyumus.log";
const CRASH: &str = "last-crash.txt";

struct State {
    dir: PathBuf,
    file: Mutex<Option<File>>,
}

static STATE: OnceLock<State> = OnceLock::new();

/// Where the log goes for a given `--data-dir`.
pub fn log_dir(data_dir: Option<&Path>) -> PathBuf {
    match data_dir {
        Some(d) => d.join("logs"),
        None => std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| glib::home_dir().join(".local/state"))
            .join("kyumus"),
    }
}

/// Open the log and install the panic hook and GLib log writer. Call once,
/// early in `main`.
pub fn init(dir: PathBuf) {
    let file = open_log(&dir)
        .map_err(|e| eprintln!("kyumus: no log file in {}: {e}", dir.display()))
        .ok();
    if STATE
        .set(State {
            dir,
            file: Mutex::new(file),
        })
        .is_err()
    {
        return;
    }
    write_line(
        "INFO",
        &format!("Kyumus {} started", env!("CARGO_PKG_VERSION")),
    );

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current();
        let text = format!(
            "Kyumus {} panicked on thread '{}': {info}\n\n{backtrace}",
            env!("CARGO_PKG_VERSION"),
            thread.name().unwrap_or("unnamed"),
        );
        write_line("PANIC", &text);
        if let Some(s) = STATE.get() {
            let _ = std::fs::write(s.dir.join(CRASH), format!("{}\n{text}", now()));
        }
        default_hook(info);
    }));

    glib::log_set_writer_func(|level, fields| {
        let tag = match level {
            glib::LogLevel::Error => Some("ERROR"),
            glib::LogLevel::Critical => Some("CRITICAL"),
            glib::LogLevel::Warning => Some("WARN"),
            _ => None,
        };
        if let Some(tag) = tag {
            let field = |k: &str| {
                fields
                    .iter()
                    .find(|f| f.key() == k)
                    .and_then(|f| f.value_str())
                    .unwrap_or("")
            };
            write_line(
                tag,
                &format!("{}: {}", field("GLIB_DOMAIN"), field("MESSAGE")),
            );
        }
        glib::log_writer_default(level, fields)
    });
}

fn open_log(dir: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(LOG);
    if path.metadata().is_ok_and(|m| m.len() > MAX_LOG) {
        std::fs::rename(&path, dir.join(format!("{LOG}.1")))?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

fn now() -> String {
    glib::DateTime::now_local()
        .and_then(|d| d.format("%F %T"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn write_line(level: &str, msg: &str) {
    let Some(s) = STATE.get() else { return };
    // A panic while holding the lock must not stop later lines.
    let mut guard = s.file.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(f) = guard.as_mut() {
        let _ = writeln!(f, "{} {level:<5} {}", now(), redact(msg));
    }
}

/// Note a problem in the log and on stderr.
pub fn warn(msg: &str) {
    eprintln!("{msg}");
    write_line("WARN", msg);
}

/// Note an error the user was told about.
pub fn error(msg: &str) {
    eprintln!("{msg}");
    write_line("ERROR", msg);
}

/// The report left by a crash in the previous run, if any. Taking it
/// removes the marker; the log keeps the text.
pub fn take_crash() -> Option<String> {
    let path = STATE.get()?.dir.join(CRASH);
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    Some(redact(&text))
}

/// Replace the home folder with `~`.
fn redact(s: &str) -> String {
    let home = glib::home_dir();
    let home = home.to_string_lossy();
    if home.len() > 1 {
        s.replace(home.as_ref(), "~")
    } else {
        s.to_owned()
    }
}

/// The end of the log, at most `n` lines.
fn log_tail(n: usize) -> String {
    let Some(s) = STATE.get() else {
        return "(no log)".into();
    };
    let text = std::fs::read_to_string(s.dir.join(LOG)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn os_name() -> String {
    // Inside Flatpak, /etc/os-release describes the runtime; the host's is
    // in /run/host.
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let field = |text: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map(|v| v.trim_matches('"').to_owned())
    };
    read("/run/host/os-release")
        .or_else(|| read("/etc/os-release"))
        .and_then(|t| field(&t))
        .unwrap_or_else(|| "unknown".into())
}

fn sandbox() -> String {
    match std::fs::read_to_string("/.flatpak-info") {
        Ok(info) => {
            let runtime = info
                .lines()
                .find_map(|l| l.strip_prefix("runtime="))
                .unwrap_or("?");
            format!("Flatpak ({runtime})")
        }
        Err(_) => "none".into(),
    }
}

/// Facts the window knows that this module doesn't.
pub struct Context {
    pub output: String,
    pub replaygain: String,
    pub albums: Option<u64>,
    pub tracks: Option<u64>,
    pub folders: Option<u64>,
}

/// The text for About → Troubleshooting → Debugging Information.
pub fn report(c: &Context) -> String {
    let mut r = String::new();
    let style = adw::StyleManager::default();
    let opt = |n: Option<u64>| n.map_or("?".to_owned(), |n| n.to_string());
    let _ = writeln!(r, "Kyumus {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(r, "OS: {}", os_name());
    let _ = writeln!(r, "Sandbox: {}", sandbox());
    let _ = writeln!(
        r,
        "GTK {}.{}.{}, libadwaita {}.{}.{}, {}",
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version(),
        adw::major_version(),
        adw::minor_version(),
        adw::micro_version(),
        kyumus_player::gstreamer_version(),
    );
    let _ = writeln!(
        r,
        "Locale: {}",
        glib::language_names().first().map_or("C", |s| s.as_str())
    );
    let _ = writeln!(
        r,
        "Style: dark {}, high contrast {}, animations {}",
        style.is_dark(),
        style.is_high_contrast(),
        crate::widgets::flight::animations_on()
    );
    let _ = writeln!(r);
    let _ = writeln!(r, "Output: {}", c.output);
    let _ = writeln!(r, "ReplayGain: {}", c.replaygain);
    let devices = kyumus_player::alsa::playback_devices();
    if devices.is_empty() {
        let _ = writeln!(r, "ALSA devices: none visible");
    }
    for d in devices {
        let _ = writeln!(r, "ALSA device: {} ({})", d.hw_name(), d.card_name);
    }
    match kyumus_player::pipewire::clock_settings() {
        Some(c) => {
            let _ = writeln!(
                r,
                "PipeWire clock: force-rate {}, allowed rates {:?}",
                c.force_rate
                    .filter(|f| *f != 0)
                    .map_or("off".to_owned(), |f| f.to_string()),
                c.allowed_rates
            );
        }
        None => {
            let _ = writeln!(r, "PipeWire clock: not readable");
        }
    }
    let _ = writeln!(r);
    let _ = writeln!(
        r,
        "Library: {} albums, {} tracks, {} folders",
        opt(c.albums),
        opt(c.tracks),
        opt(c.folders)
    );
    let _ = writeln!(r);
    let _ = writeln!(r, "Recent log:");
    let _ = writeln!(r, "{}", log_tail(150));
    redact(&r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_home() {
        let home = glib::home_dir();
        let s = format!("could not read {}/Music/a.flac", home.display());
        assert_eq!(redact(&s), "could not read ~/Music/a.flac");
    }
}
