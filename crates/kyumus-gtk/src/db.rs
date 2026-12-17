//! The library, seen from the UI: read queries run on a worker thread and
//! are awaited from the GLib main loop; scanning and watching live on their
//! own thread with a second connection, so browsing never waits on a scan.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use kyumus_library::{Library, Paths, Phase, Progress, ScanReport, Watcher};

/// One Tokio runtime for blocking work and async I/O (the keyring talks
/// D-Bus through it). GTK owns the main thread.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("kyumus-worker")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// Read access to the index.
#[derive(Clone)]
pub struct Db {
    lib: Arc<Mutex<Library>>,
}

impl Db {
    /// The library itself, for work on other threads (syncing).
    pub fn shared(&self) -> Arc<Mutex<Library>> {
        self.lib.clone()
    }

    pub fn open(paths: &Paths) -> anyhow::Result<Self> {
        let lib =
            Library::open_at(paths).with_context(|| format!("opening {}", paths.db.display()))?;
        Ok(Self {
            lib: Arc::new(Mutex::new(lib)),
        })
    }

    /// Run `f` against the library off the main thread.
    pub async fn query<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Library) -> kyumus_library::Result<T> + Send + 'static,
    {
        let lib = self.lib.clone();
        let out = runtime()
            .spawn_blocking(move || {
                let lib = lib.lock().unwrap_or_else(|e| e.into_inner());
                f(&lib)
            })
            .await?;
        Ok(out?)
    }
}

impl Db {
    /// Run `f` with write access off the main thread.
    pub async fn write<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Library) -> kyumus_library::Result<T> + Send + 'static,
    {
        let lib = self.lib.clone();
        let out = runtime()
            .spawn_blocking(move || {
                let mut lib = lib.lock().unwrap_or_else(|e| e.into_inner());
                f(&mut lib)
            })
            .await?;
        Ok(out?)
    }
}

pub enum Command {
    ScanAll,
    ScanPaths(Vec<PathBuf>),
    AddRoot(PathBuf),
    RemoveRoot(PathBuf),
}

pub enum Event {
    /// The library's folders, sent at start and whenever they change.
    Roots(Vec<PathBuf>),
    Progress(Progress),
    Finished(ScanReport),
    Error(String),
}

/// Owns the writing connection and the file watcher.
#[derive(Clone)]
pub struct Scanner {
    tx: mpsc::Sender<Command>,
}

impl Scanner {
    pub fn start(paths: Paths) -> (Self, async_channel::Receiver<Event>) {
        let (tx, rx) = mpsc::channel::<Command>();
        let (events, events_rx) = async_channel::unbounded();
        let cmd_tx = tx.clone();
        std::thread::Builder::new()
            .name("kyumus-scanner".into())
            .spawn(move || run(paths, rx, cmd_tx, events))
            .expect("scanner thread");
        (Self { tx }, events_rx)
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

fn run(
    paths: Paths,
    rx: mpsc::Receiver<Command>,
    tx: mpsc::Sender<Command>,
    events: async_channel::Sender<Event>,
) {
    let emit = |e: Event| {
        let _ = events.send_blocking(e);
    };
    let mut lib = match Library::open_at(&paths) {
        Ok(lib) => lib,
        Err(e) => {
            return emit(Event::Error(crate::i18n::trf(
                "Could not open the library: {e}",
                &[("e", &e)],
            )));
        }
    };
    let mut watcher: Option<Watcher> = None;
    let mut roots_changed = true;

    while let Ok(first) = rx.recv() {
        // Coalesce whatever queued up meanwhile: one full scan covers all.
        let mut full = false;
        let mut dirs: Vec<PathBuf> = Vec::new();
        for cmd in std::iter::once(first).chain(rx.try_iter()) {
            match cmd {
                Command::ScanAll => full = true,
                Command::ScanPaths(d) => dirs.extend(d),
                Command::AddRoot(p) => match lib.add_root(&p) {
                    Ok(_) => {
                        roots_changed = true;
                        full = true;
                    }
                    Err(e) => emit(Event::Error(crate::i18n::trf(
                        "Could not add {0}: {e}",
                        &[("0", &p.display()), ("e", &e)],
                    ))),
                },
                Command::RemoveRoot(p) => match lib.remove_root(&p) {
                    Ok(_) => {
                        roots_changed = true;
                        full = true;
                    }
                    Err(e) => emit(Event::Error(crate::i18n::trf(
                        "Could not remove {0}: {e}",
                        &[("0", &p.display()), ("e", &e)],
                    ))),
                },
            }
        }

        let roots = lib.roots().unwrap_or_default();
        if roots_changed {
            roots_changed = false;
            emit(Event::Roots(roots.clone()));
            let tx = tx.clone();
            watcher = Watcher::new(&roots, Duration::from_secs(2), move |dirs| {
                let _ = tx.send(Command::ScanPaths(dirs));
            })
            .map_err(|e| {
                emit(Event::Error(crate::i18n::trf(
                    "Not watching for changes: {e}",
                    &[("e", &e)],
                )))
            })
            .ok();
        }
        let _ = &watcher;

        // At most ~10 progress events a second, plus every phase change.
        let last = Mutex::new((Instant::now(), None::<Phase>));
        let progress = |p: Progress| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if last.1 != Some(p.phase) || last.0.elapsed() > Duration::from_millis(100) {
                *last = (Instant::now(), Some(p.phase));
                let _ = events.send_blocking(Event::Progress(p));
            }
        };
        let result = if full {
            lib.scan(&progress)
        } else if !dirs.is_empty() {
            lib.scan_paths(&dirs, &progress)
        } else {
            continue;
        };
        match result {
            Ok(report) => emit(Event::Finished(report)),
            Err(e) => emit(Event::Error(crate::i18n::trf(
                "Scan failed: {e}",
                &[("e", &e)],
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    /// The keyring (oo7, over zbus) needs Tokio's I/O and timers: without
    /// them its tasks panic and the Discogs token can't be read.
    #[test]
    fn runtime_has_io_and_timers() {
        super::runtime().block_on(async {
            tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        });
    }
}
