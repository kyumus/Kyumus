//! What's being imported: a zip (unpacked into a staging folder first) or a
//! folder, its files sorted into tracks, artwork, booklets and the rest, and
//! the tracks grouped into albums the way the library would group them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use kyumus_library::{AlbumGroup, Library, ScannedTrack, is_audio, read_path};
use rayon::prelude::*;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Folder,
}

/// An opened import. For a zip, `root` is the staging folder it was unpacked
/// into; call [`Source::discard`] (or let an import move the files out) when
/// done.
#[derive(Debug)]
pub struct Source {
    pub origin: PathBuf,
    pub kind: Kind,
    pub root: PathBuf,
    pub files: Files,
}

#[derive(Debug, Default, Clone)]
pub struct Files {
    pub tracks: Vec<ScannedTrack>,
    pub images: Vec<PathBuf>,
    pub booklets: Vec<PathBuf>,
    /// Logs, cue sheets, text: kept beside the tracks.
    pub extras: Vec<PathBuf>,
}

/// One album found in a source.
#[derive(Debug, Clone)]
pub struct Album {
    pub group: AlbumGroup,
    /// In disc and track order.
    pub tracks: Vec<ScannedTrack>,
    /// The folder holding all of this album's tracks.
    pub folder: PathBuf,
    pub cover: Option<PathBuf>,
    pub images: Vec<PathBuf>,
    pub booklets: Vec<PathBuf>,
    pub extras: Vec<PathBuf>,
    /// The library album with the same artist and title, if there is one.
    pub existing: Option<i64>,
}

pub fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

fn ext(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn is_image(path: &Path) -> bool {
    matches!(ext(path).as_str(), "jpg" | "jpeg" | "png" | "webp")
}

fn is_booklet(path: &Path) -> bool {
    ext(path) == "pdf"
}

fn is_extra(path: &Path) -> bool {
    matches!(ext(path).as_str(), "cue" | "log" | "txt" | "nfo" | "lrc")
}

/// How many audio files a zip or folder holds, without unpacking: used to
/// list candidates in Downloads. `None` if it can't be read or has none.
pub fn count_tracks(path: &Path) -> Option<usize> {
    let n = if is_zip(path) {
        let file = fs::File::open(path).ok()?;
        let zip = zip::ZipArchive::new(io::BufReader::new(file)).ok()?;
        zip.file_names()
            .flatten()
            .filter(|n| is_audio(Path::new(n.as_ref())))
            .count()
    } else if path.is_dir() {
        walk(path, 4).iter().filter(|p| is_audio(p)).count()
    } else {
        0
    };
    (n > 0).then_some(n)
}

/// Files under `dir`, `depth` levels down at most, skipping hidden entries
/// and symlinks.
fn walk(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, level)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() && level < depth {
                stack.push((e.path(), level + 1));
            } else if t.is_file() {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

/// Unpack `zip` into `into` (which must not exist yet). Entries that would
/// land outside it, and symlinks, are skipped. `progress(done, total)`
/// counts bytes.
pub fn unzip(zip_path: &Path, into: &Path, progress: &dyn Fn(u64, u64)) -> Result<()> {
    let file = fs::File::open(zip_path)?;
    let mut zip = zip::ZipArchive::new(io::BufReader::new(file))?;
    let total: u64 = (0..zip.len())
        .filter_map(|i| zip.by_index(i).ok().map(|f| f.size()))
        .sum();
    fs::create_dir_all(into)?;
    let mut done = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out = into.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if entry.is_symlink() {
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut w = io::BufWriter::new(fs::File::create(&out)?);
        io::copy(&mut entry, &mut w)?;
        done += entry.size();
        progress(done, total);
    }
    Ok(())
}

impl Source {
    /// Open a zip or folder. A zip is unpacked into a new folder inside
    /// `staging` (best on the same disk as the library, so files can be moved
    /// rather than copied).
    pub fn open(path: &Path, staging: &Path, progress: &dyn Fn(u64, u64)) -> Result<Self> {
        let (kind, root) = if is_zip(path) {
            let name = format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            clean_staging(staging);
            let root = staging.join(name);
            if let Err(e) = unzip(path, &root, progress) {
                let _ = fs::remove_dir_all(&root);
                return Err(e);
            }
            (Kind::Zip, root)
        } else if path.is_dir() {
            (Kind::Folder, path.to_path_buf())
        } else {
            return Err(Error::NotMusic(path.to_owned()));
        };
        let files = sort_files(&walk(&root, 6));
        if files.tracks.is_empty() {
            if kind == Kind::Zip {
                let _ = fs::remove_dir_all(&root);
            }
            return Err(Error::NotMusic(path.to_owned()));
        }
        Ok(Self {
            origin: path.to_path_buf(),
            kind,
            root,
            files,
        })
    }

    /// Group the tracks into albums, matching each against the library.
    pub fn albums(&self, lib: &Library) -> Result<Vec<Album>> {
        let groups = lib.import_groups(&self.files.tracks)?;
        let single = groups.len() == 1;
        let mut out = Vec::new();
        for g in groups {
            let mut tracks: Vec<ScannedTrack> = g
                .tracks
                .iter()
                .map(|i| self.files.tracks[*i].clone())
                .collect();
            tracks.sort_by(|a, b| {
                (
                    a.disc.unwrap_or(1),
                    a.track.unwrap_or(u32::MAX),
                    &a.path_str,
                )
                    .cmp(&(
                        b.disc.unwrap_or(1),
                        b.track.unwrap_or(u32::MAX),
                        &b.path_str,
                    ))
            });
            let folder = common_dir(tracks.iter().map(|t| Path::new(&t.dir)))
                .unwrap_or_else(|| self.root.clone());
            // With one album, everything in the source belongs to it.
            let mine = |p: &PathBuf| single || p.starts_with(&folder);
            let images: Vec<PathBuf> = self
                .files
                .images
                .iter()
                .filter(|p| mine(p))
                .cloned()
                .collect();
            let existing = lib.album_by_key(&g.key)?;
            out.push(Album {
                cover: pick_cover(&images),
                images,
                booklets: self
                    .files
                    .booklets
                    .iter()
                    .filter(|p| mine(p))
                    .cloned()
                    .collect(),
                extras: self
                    .files
                    .extras
                    .iter()
                    .filter(|p| mine(p))
                    .cloned()
                    .collect(),
                group: g,
                tracks,
                folder,
                existing,
            });
        }
        Ok(out)
    }

    /// Remove the staging folder of an unpacked zip.
    pub fn discard(&self) {
        if self.kind == Kind::Zip {
            let _ = fs::remove_dir_all(&self.root);
            // The staging folder itself, once nothing else is unpacking.
            if let Some(parent) = self.root.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
}

/// Remove folders left in `staging` by imports that never finished (the app
/// quit mid-preview, say): ones whose process is gone, or a day old.
pub fn clean_staging(staging: &Path) {
    let Ok(entries) = fs::read_dir(staging) else {
        return;
    };
    let me = std::process::id();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let pid = name.split('-').next().and_then(|p| p.parse::<u32>().ok());
        let alive = match pid {
            Some(p) if p == me => true,
            Some(p) if cfg!(target_os = "linux") => Path::new(&format!("/proc/{p}")).exists(),
            _ => false,
        };
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d.as_secs() > 24 * 3600);
        if !alive || (old && pid != Some(me)) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

fn sort_files(paths: &[PathBuf]) -> Files {
    let audio: Vec<&PathBuf> = paths.iter().filter(|p| is_audio(p)).collect();
    let tracks = audio.par_iter().map(|p| read_path(p)).collect();
    Files {
        tracks,
        images: paths.iter().filter(|p| is_image(p)).cloned().collect(),
        booklets: paths.iter().filter(|p| is_booklet(p)).cloned().collect(),
        extras: paths.iter().filter(|p| is_extra(p)).cloned().collect(),
    }
}

/// The deepest folder containing all of `dirs`.
fn common_dir<'a>(mut dirs: impl Iterator<Item = &'a Path>) -> Option<PathBuf> {
    let mut common = dirs.next()?.to_path_buf();
    for d in dirs {
        while !d.starts_with(&common) {
            if !common.pop() {
                return None;
            }
        }
    }
    Some(common)
}

/// The front cover: a file named like one, else the largest image.
fn pick_cover(images: &[PathBuf]) -> Option<PathBuf> {
    let named = |p: &&PathBuf| {
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        ["cover", "folder", "front", "album", "albumart"]
            .iter()
            .any(|n| {
                stem == *n
                    || stem.starts_with(&format!("{n} "))
                    || stem.starts_with(&format!("{n}_"))
            })
    };
    images
        .iter()
        .filter(named)
        .chain(images.iter())
        .max_by_key(|p| (named(p), fs::metadata(p).map_or(0, |m| m.len())))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_folder_and_cover_choice() {
        let dirs = [
            Path::new("/a/b/CD1"),
            Path::new("/a/b/CD2"),
            Path::new("/a/b"),
        ];
        assert_eq!(common_dir(dirs.into_iter()), Some(PathBuf::from("/a/b")));

        let tmp = tempfile::tempdir().unwrap();
        let big = tmp.path().join("scan-01.jpg");
        let cover = tmp.path().join("Cover.jpg");
        fs::write(&big, vec![0u8; 5000]).unwrap();
        fs::write(&cover, vec![0u8; 100]).unwrap();
        assert_eq!(pick_cover(&[big.clone(), cover.clone()]), Some(cover));
        assert_eq!(pick_cover(std::slice::from_ref(&big)), Some(big));
        assert_eq!(pick_cover(&[]), None);
    }

    #[test]
    fn stale_staging_is_cleared_and_live_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = tmp.path().join(format!("{}-1", std::process::id()));
        // Process ids don't go this high on Linux.
        let gone = tmp.path().join("4294967290-1");
        fs::create_dir_all(mine.join("a")).unwrap();
        fs::create_dir_all(gone.join("a")).unwrap();
        clean_staging(tmp.path());
        assert!(mine.exists());
        assert!(!gone.exists());
    }
}
