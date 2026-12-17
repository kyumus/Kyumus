//! Smaller copies (feature `library`): files made smaller on the desktop
//! before they are sent, as each phone's setting says ([`Copies`]).
//!
//! - "CD quality" makes hi-res lossless files 16-bit FLAC at 44.1 kHz (or
//!   48 kHz, for rates of that family).
//! - "Smaller" makes lossless files Opus; lossy ones go as they are.
//!
//! Copies are made in the background, a few at a time, by a [`Converter`]
//! the app gives (the desktop's is GStreamer), into a cache folder; the
//! library remembers each one by the source's size and time, so nothing is
//! made twice. While a copy is being made the phone keeps what it has of
//! that file; when the queue is done (or every so often on a long one) the
//! app is told, and waiting phones sync again.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kyumus_library::{Copies as Setting, Library, SyncCopy, SyncFile};

use crate::folder::hash_file;

/// What a file is made into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// 16-bit FLAC at this rate.
    Flac16 { rate: u32 },
    /// Ogg Opus at this bit rate, in kbit/s.
    Opus { kbps: u32 },
}

/// Opus at 160 kbit/s is transparent for nearly everyone.
const OPUS_KBPS: u32 = 160;

impl Target {
    /// What `file` is made into under its setting; `None`: sent as it is.
    pub fn for_file(file: &SyncFile) -> Option<Target> {
        if !file.lossless {
            return None;
        }
        match file.copies {
            Setting::Original => None,
            Setting::Smaller => Some(Target::Opus { kbps: OPUS_KBPS }),
            Setting::CdQuality => {
                let rate = file.sample_rate.unwrap_or(44_100);
                let bits = file.bit_depth.unwrap_or(16);
                let dsd = file.codec == "DSD";
                if !dsd && bits <= 16 && rate <= 48_000 {
                    return None;
                }
                let rate = if rate.is_multiple_of(44_100) {
                    44_100
                } else if rate.is_multiple_of(48_000) || rate > 48_000 {
                    48_000
                } else {
                    rate
                };
                Some(Target::Flac16 { rate })
            }
        }
    }

    /// How the library knows a copy: what it was made as.
    pub fn kind(self) -> String {
        match self {
            Target::Flac16 { rate } => format!("flac-16-{rate}"),
            Target::Opus { kbps } => format!("opus-{kbps}"),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Target::Flac16 { .. } => "flac",
            Target::Opus { .. } => "opus",
        }
    }
}

/// Makes copies: `src` made as `target` at `dst`, with its tags and
/// pictures. An error is a sentence for the log.
pub trait Converter: Send + Sync {
    fn convert(&self, src: &Path, target: Target, dst: &Path) -> Result<(), String>;
}

/// Where a file to send comes from.
pub enum Copy {
    /// Made: send this file, of this size and hash.
    Ready(PathBuf, SyncCopy),
    /// Being made: the phone keeps what it has.
    Making,
    /// It couldn't be made: send the file as it is.
    Failed,
}

struct Job {
    sync_id: String,
    kind: String,
    source: PathBuf,
    size: u64,
    mtime: i64,
    target: Target,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// (sync ID, kind) queued or being made.
    queued: HashSet<(String, String)>,
    /// (sync ID, kind, source size, source time) that failed.
    failed: HashSet<(String, String, u64, i64)>,
    /// Threads making copies now.
    workers: usize,
    /// When phones were last told to sync, during this run of the queue.
    told: Option<Instant>,
}

/// Told how many copies are left to make, after each; `true` when phones
/// should sync again (the queue is done, or it's been a while).
pub type OnMade = Box<dyn Fn(usize, bool) + Send + Sync>;

/// How often a long queue lets phones sync what is made so far.
const SYNC_EVERY: Duration = Duration::from_secs(60);

/// Copies made at once: half the processors, up to four, so the desktop
/// stays responsive.
fn max_workers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 2)
        .clamp(1, 4)
}

pub struct CopyMaker {
    dir: PathBuf,
    lib: Arc<Mutex<Library>>,
    converter: Arc<dyn Converter>,
    queue: Mutex<Queue>,
    on_made: Mutex<Option<Arc<OnMade>>>,
}

impl CopyMaker {
    /// Copies go in `dir` (a cache folder), made by `converter`.
    pub fn new(
        dir: impl Into<PathBuf>,
        lib: Arc<Mutex<Library>>,
        converter: Arc<dyn Converter>,
    ) -> Arc<Self> {
        Arc::new(Self {
            dir: dir.into(),
            lib,
            converter,
            queue: Mutex::default(),
            on_made: Mutex::new(None),
        })
    }

    /// Calls `f` as copies are made (see [`OnMade`]), in place of any
    /// before.
    pub fn on_made(&self, f: impl Fn(usize, bool) + Send + Sync + 'static) {
        *self.on_made.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(Box::new(f)));
    }

    /// Copies still to make.
    pub fn left(&self) -> usize {
        self.queue().queued.len()
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lib(&self) -> MutexGuard<'_, Library> {
        self.lib.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path(&self, sync_id: &str, target: Target) -> PathBuf {
        self.dir.join(format!(
            "{sync_id}.{}.{}",
            target.kind(),
            target.extension()
        ))
    }

    /// `file` made as `target`: the copy if it's made, else it is queued.
    pub fn get(self: &Arc<Self>, file: &SyncFile, target: Target) -> Copy {
        let kind = target.kind();
        let path = self.path(&file.sync_id, target);
        let cached = self
            .lib()
            .sync_copy(&file.sync_id, &kind, file.size, file.mtime)
            .ok()
            .flatten();
        if let Some(c) = cached {
            if std::fs::metadata(&path).is_ok_and(|m| m.len() == c.size) {
                return Copy::Ready(path, c);
            }
            let _ = self.lib().remove_sync_copy(&file.sync_id, &kind);
        }
        let mut q = self.queue();
        if q.failed
            .contains(&(file.sync_id.clone(), kind.clone(), file.size, file.mtime))
        {
            return Copy::Failed;
        }
        if q.queued.insert((file.sync_id.clone(), kind.clone())) {
            q.jobs.push_back(Job {
                sync_id: file.sync_id.clone(),
                kind,
                source: file.source.clone(),
                size: file.size,
                mtime: file.mtime,
                target,
            });
        }
        while q.workers < max_workers() && q.workers < q.jobs.len() {
            let this = self.clone();
            let started = std::thread::Builder::new()
                .name("kyumus-copies".into())
                .spawn(move || this.work());
            if started.is_err() {
                break;
            }
            if q.workers == 0 {
                q.told = Some(Instant::now());
            }
            q.workers += 1;
        }
        Copy::Making
    }

    fn work(&self) {
        loop {
            let job = {
                let mut q = self.queue();
                match q.jobs.pop_front() {
                    Some(j) => j,
                    None => {
                        q.workers -= 1;
                        let last = q.workers == 0;
                        drop(q);
                        if last {
                            self.prune();
                        }
                        return;
                    }
                }
            };
            let made = self.make(&job);
            let (left, sync) = {
                let mut q = self.queue();
                q.queued.remove(&(job.sync_id.clone(), job.kind.clone()));
                if let Err(e) = &made {
                    eprintln!("kyumus-sync: couldn't copy {:?}: {e}", job.source);
                    q.failed
                        .insert((job.sync_id, job.kind, job.size, job.mtime));
                }
                let left = q.queued.len();
                let due = q.told.is_none_or(|t| t.elapsed() >= SYNC_EVERY);
                let sync = left == 0 || due;
                if sync {
                    q.told = Some(Instant::now());
                }
                (left, sync)
            };
            let f = self
                .on_made
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(f) = f {
                f(left, sync);
            }
        }
    }

    fn make(&self, job: &Job) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let dst = self.path(&job.sync_id, job.target);
        // Made beside it, then put in place: a half-made copy never counts.
        let tmp = self.dir.join(format!(
            ".making-{}.{}.{}",
            job.sync_id,
            job.kind,
            job.target.extension()
        ));
        let r = self
            .converter
            .convert(&job.source, job.target, &tmp)
            .and_then(|()| std::fs::rename(&tmp, &dst).map_err(|e| e.to_string()));
        if let Err(e) = r {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        let size = std::fs::metadata(&dst).map_err(|e| e.to_string())?.len();
        let hash = hash_file(&dst).map_err(|e| e.to_string())?;
        self.lib()
            .set_sync_copy(
                &job.sync_id,
                &job.kind,
                job.size,
                job.mtime,
                &SyncCopy { size, hash },
            )
            .map_err(|e| e.to_string())
    }

    /// Removes copies no phone needs now (made for files no longer sent,
    /// or under another setting).
    pub fn prune(&self) {
        let keep: HashSet<PathBuf> = {
            let lib = self.lib();
            let Ok(phones) = lib.phones() else { return };
            let mut keep = HashSet::new();
            for p in phones {
                let Ok(files) = lib.sync_files(&p.id) else {
                    return; // Unsure what's needed: keep everything.
                };
                for f in files {
                    if let Some(t) = Target::for_file(&f) {
                        keep.insert(self.path(&f.sync_id, t));
                    }
                }
            }
            keep
        };
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            // Not one being made (".making-…").
            let made = !e.file_name().to_string_lossy().starts_with('.');
            if made && !keep.contains(&p) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(codec: &str, lossless: bool, rate: u32, bits: u32, copies: Setting) -> SyncFile {
        SyncFile {
            sync_id: "a".into(),
            source: "/m/a.flac".into(),
            album_artist: String::new(),
            album: String::new(),
            file_name: "a.flac".into(),
            size: 1,
            mtime: 1,
            hash: None,
            codec: codec.into(),
            lossless,
            sample_rate: Some(rate),
            bit_depth: Some(bits),
            copies,
        }
    }

    #[test]
    fn cd_quality_only_shrinks_hi_res() {
        let t = |rate, bits| Target::for_file(&file("FLAC", true, rate, bits, Setting::CdQuality));
        assert_eq!(t(44_100, 16), None);
        assert_eq!(t(48_000, 16), None);
        assert_eq!(t(44_100, 24), Some(Target::Flac16 { rate: 44_100 }));
        assert_eq!(t(96_000, 24), Some(Target::Flac16 { rate: 48_000 }));
        assert_eq!(t(176_400, 24), Some(Target::Flac16 { rate: 44_100 }));
        assert_eq!(t(192_000, 24), Some(Target::Flac16 { rate: 48_000 }));
        assert_eq!(t(32_000, 24), Some(Target::Flac16 { rate: 32_000 }));
        let dsd = file("DSD", true, 2_822_400, 1, Setting::CdQuality);
        assert_eq!(
            Target::for_file(&dsd),
            Some(Target::Flac16 { rate: 44_100 })
        );
    }

    #[test]
    fn lossy_files_go_as_they_are() {
        for s in Setting::ALL {
            assert_eq!(Target::for_file(&file("MP3", false, 44_100, 16, s)), None);
        }
    }

    #[test]
    fn smaller_makes_lossless_opus() {
        let f = file("FLAC", true, 44_100, 16, Setting::Smaller);
        assert_eq!(Target::for_file(&f), Some(Target::Opus { kbps: 160 }));
        let f = file("FLAC", true, 96_000, 24, Setting::Original);
        assert_eq!(Target::for_file(&f), None);
    }
}
