//! Qobux music library.
//!
//! Phase 0 holds only a folder walk used by the GTK spike. The tag-based
//! scanner and SQLite index arrive in Phase 1.

use std::fs;
use std::path::{Path, PathBuf};

pub const AUDIO_EXTENSIONS: &[&str] = &[
    "flac", "alac", "m4a", "wav", "aif", "aiff", "mp3", "ogg", "oga", "opus", "dsf", "dff", "wv",
];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.iter().any(|a| a.eq_ignore_ascii_case(e)))
}

/// A folder that directly contains audio files.
#[derive(Debug, Clone)]
pub struct AlbumFolder {
    pub path: PathBuf,
    /// Folder name, used as a stand-in title until tags are read.
    pub name: String,
    pub first_track: PathBuf,
}

impl AlbumFolder {
    /// Best-effort `(artist, title)` from a `Artist - Title (Year) [...]` folder name.
    pub fn guess_artist_title(&self) -> (String, String) {
        match self.name.split_once(" - ") {
            Some((artist, title)) => (artist.trim().to_owned(), title.trim().to_owned()),
            None => (String::new(), self.name.clone()),
        }
    }
}

/// Every folder under `root` (inclusive) that directly contains audio files,
/// sorted by path. Symlinks are not followed.
pub fn album_folders(root: &Path) -> Vec<AlbumFolder> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut first_track: Option<PathBuf> = None;
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file()
                && is_audio(&path)
                && first_track.as_ref().is_none_or(|f| path < *f)
            {
                first_track = Some(path);
            }
        }
        if let Some(first_track) = first_track {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(AlbumFolder {
                path: dir,
                name,
                first_track,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_artist_and_title() {
        let f = AlbumFolder {
            path: PathBuf::new(),
            name: "R.E.M. - Out Of Time (1991) [24B-88.2kHz]".into(),
            first_track: PathBuf::new(),
        };
        assert_eq!(
            f.guess_artist_title(),
            ("R.E.M.".into(), "Out Of Time (1991) [24B-88.2kHz]".into())
        );
    }

    #[test]
    fn recognises_audio_extensions() {
        assert!(is_audio(Path::new("a/01.FLAC")));
        assert!(is_audio(Path::new("a/01.dsf")));
        assert!(!is_audio(Path::new("a/cover.jpg")));
    }
}
