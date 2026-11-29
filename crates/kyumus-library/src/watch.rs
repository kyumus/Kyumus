//! Live updates: watch the library roots and report which folders to rescan.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use notify::RecursiveMode;
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};

use crate::Result;

/// Keeps the watch alive; drop it to stop watching.
pub struct Watcher {
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
}

impl Watcher {
    /// Watch `roots` recursively. After `delay` without further changes,
    /// `on_change` receives the folders to pass to
    /// [`Library::scan_paths`](crate::Library::scan_paths). It runs on the
    /// watcher's thread, so forward the folders to wherever the library lives.
    pub fn new(
        roots: &[PathBuf],
        delay: Duration,
        mut on_change: impl FnMut(Vec<PathBuf>) + Send + 'static,
    ) -> Result<Self> {
        let mut debouncer = new_debouncer(delay, None, move |res: DebounceEventResult| {
            let Ok(events) = res else { return };
            // Reads (including the scanner's own) raise access events; only
            // creations, modifications and removals mean the library changed.
            let dirs = affected_dirs(
                events
                    .iter()
                    .filter(|e| !matches!(e.kind, notify::EventKind::Access(_)))
                    .flat_map(|e| e.paths.iter()),
            );
            if !dirs.is_empty() {
                on_change(dirs);
            }
        })?;
        for root in roots {
            debouncer.watch(root, RecursiveMode::Recursive)?;
        }
        Ok(Self {
            _debouncer: debouncer,
        })
    }
}

/// The smallest set of folders covering every relevant changed path: a file's
/// folder, or the folder itself for directory events. Paths that are neither
/// audio, images nor folders (logs, temp files) are ignored.
fn affected_dirs<'a>(paths: impl Iterator<Item = &'a PathBuf>) -> Vec<PathBuf> {
    let mut dirs = BTreeSet::new();
    for p in paths {
        // Hidden files, and Kyumus's own work folders (an import being
        // unpacked), are not part of the library.
        if p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            || p.components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with(".kyumus-"))
        {
            continue;
        }
        let relevant_file = crate::is_audio(p) || kyumus_art::is_image(p);
        if p.is_dir() {
            dirs.insert(p.clone());
        } else if relevant_file || p.extension().is_none() {
            // A path with no extension that no longer exists was probably a
            // folder that was deleted or renamed away: rescan its parent.
            if let Some(parent) = p.parent() {
                dirs.insert(parent.to_path_buf());
            }
        }
    }
    // Drop folders already covered by an ancestor in the set.
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if !out.iter().any(|a: &PathBuf| is_within(&d, a)) {
            out.push(d);
        }
    }
    out
}

fn is_within(path: &Path, ancestor: &Path) -> bool {
    path.starts_with(ancestor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapses_to_covering_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let album = tmp.path().join("Album");
        std::fs::create_dir_all(album.join("Disc 1")).unwrap();
        let paths = [
            album.join("Disc 1/01.flac"),
            album.join("cover.jpg"),
            album.join("rip.log"),
            album.join("Disc 1"),
            tmp.path().join(".kyumus-import/x/01.flac"),
        ];
        assert_eq!(affected_dirs(paths.iter()), vec![album]);
    }
}
