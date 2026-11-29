//! Carry out a [`Plan`]: copy or move every file, recording what was done in
//! a journal so it can be undone later. A failure part-way undoes what was
//! done so far. Replaced folders go to the desktop trash, never deleted.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::plan::Plan;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Copy,
    Move,
    /// Move out of a zip's staging folder: undo deletes the files (the zip
    /// still has them) rather than moving them back.
    MoveUnpacked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Done {
    /// A new file; undo removes it.
    Copied {
        dst: PathBuf,
    },
    Moved {
        src: PathBuf,
        dst: PathBuf,
    },
    /// A folder created on the way; removed on undo if empty.
    MadeDir {
        dir: PathBuf,
    },
    /// A replaced folder (or the imported zip, or an old cover), now in the
    /// trash.
    Trashed {
        path: PathBuf,
    },
    /// Sent to the desktop's trash through the Trash portal (in Flatpak).
    /// The portal can't take it back out: undo leaves it for the user to
    /// restore (see [`Journal::left_in_trash`]).
    TrashedOutside {
        path: PathBuf,
    },
    /// A text file's contents changed (a cue sheet's track file names);
    /// `before` is what it said.
    Rewrote {
        path: PathBuf,
        before: String,
    },
    /// Tags changed; `before` holds the old values of the fields touched.
    Retagged {
        path: PathBuf,
        before: Vec<(crate::tags::Field, Vec<String>)>,
    },
    /// A folder left empty by a move and removed; undo recreates it.
    RemovedDir {
        dir: PathBuf,
    },
}

/// What an import or reorganisation did.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Journal {
    /// Seconds since the epoch.
    pub at: u64,
    pub title: String,
    pub album_dir: PathBuf,
    pub done: Vec<Done>,
}

impl Journal {
    pub(crate) fn new(title: &str, album_dir: &Path) -> Self {
        Self {
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            title: title.to_owned(),
            album_dir: album_dir.to_owned(),
            done: Vec::new(),
        }
    }

    /// Files this change moved, as (from, to).
    pub fn moves(&self) -> Vec<(PathBuf, PathBuf)> {
        self.done
            .iter()
            .filter_map(|d| match d {
                Done::Moved { src, dst } => Some((src.clone(), dst.clone())),
                _ => None,
            })
            .collect()
    }

    /// What this change moved to the trash (replaced copies, a zip).
    pub fn trashed(&self) -> Vec<PathBuf> {
        self.done
            .iter()
            .filter_map(|d| match d {
                Done::Trashed { path } | Done::TrashedOutside { path } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    /// What undoing this change can't bring back by itself: items in the
    /// desktop's trash, for the user to restore.
    pub fn left_in_trash(&self) -> Vec<PathBuf> {
        self.done
            .iter()
            .filter_map(|d| match d {
                Done::TrashedOutside { path } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn save(&self, dir: &Path) -> io::Result<PathBuf> {
        fs::create_dir_all(dir)?;
        // Sortable and unique, even for several saves in one second.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = dir.join(format!("{nanos:020}-{}.json", std::process::id()));
        fs::write(&path, serde_json::to_vec_pretty(self)?)?;
        Ok(path)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    /// Saved journals in `dir`, most recent first.
    pub fn all(dir: &Path) -> Vec<(PathBuf, Self)> {
        let mut out: Vec<(PathBuf, Self, std::time::SystemTime)> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .filter_map(|p| {
                let j = Self::load(&p).ok()?;
                let m = fs::metadata(&p).and_then(|m| m.modified()).ok()?;
                Some((p, j, m))
            })
            .collect();
        // By time (file names are only unique, not ordered across versions).
        out.sort_by_key(|(_, j, m)| std::cmp::Reverse((j.at, *m)));
        out.into_iter().map(|(p, j, _)| (p, j)).collect()
    }

    /// The most recent saved journal in `dir`.
    pub fn latest(dir: &Path) -> Option<(PathBuf, Self)> {
        Self::all(dir).into_iter().next()
    }
}

/// Create `dir` and any missing parents, recording each one made.
fn make_dirs(dir: &Path, done: &mut Vec<Done>) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut d = dir;
    while !d.exists() {
        missing.push(d.to_path_buf());
        match d.parent() {
            Some(p) => d = p,
            None => break,
        }
    }
    for m in missing.into_iter().rev() {
        fs::create_dir(&m)?;
        done.push(Done::MadeDir { dir: m });
    }
    Ok(())
}

/// Copy through a temporary name so a half-written file never looks done.
fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    let mut tmp = dst.as_os_str().to_owned();
    tmp.push(".kyumus-part");
    let tmp = PathBuf::from(tmp);
    if let Err(e) = fs::copy(src, &tmp).and_then(|_| fs::rename(&tmp, dst)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        // Another disk: copy, then remove the original.
        Err(_) => {
            copy_file(src, dst)?;
            fs::remove_file(src)
        }
    }
}

/// Carry out `plan`. `replace` names folders (or the imported zip) to put in
/// the trash once every file is in place; undo restores them. `progress(done, total)`
/// counts files.
pub fn apply(
    plan: &Plan,
    mode: Mode,
    title: &str,
    replace: &[PathBuf],
    progress: &dyn Fn(usize, usize),
) -> Result<Journal> {
    if let Some(c) = plan.conflicts().first() {
        return Err(Error::Exists(c.dst.clone()));
    }
    let mut j = Journal::new(title, &plan.album_dir);
    let total = plan.files.len();
    for (i, f) in plan.files.iter().enumerate() {
        let step = (|| -> io::Result<Done> {
            if let Some(parent) = f.dst.parent() {
                make_dirs(parent, &mut j.done)?;
            }
            // Never overwrite, even if something appeared since planning.
            if f.dst.exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", f.dst.display()),
                ));
            }
            match mode {
                Mode::Copy => {
                    copy_file(&f.src, &f.dst).map(|()| Done::Copied { dst: f.dst.clone() })
                }
                Mode::Move => move_file(&f.src, &f.dst).map(|()| Done::Moved {
                    src: f.src.clone(),
                    dst: f.dst.clone(),
                }),
                Mode::MoveUnpacked => {
                    move_file(&f.src, &f.dst).map(|()| Done::Copied { dst: f.dst.clone() })
                }
            }
        })();
        match step {
            Ok(d) => j.done.push(d),
            Err(e) => {
                let _ = undo(&j);
                return Err(Error::Io(e));
            }
        }
        if is_cue(&f.dst)
            && let Some(d) = rename_in_cue(&f.dst, plan)
        {
            j.done.push(d);
        }
        progress(i + 1, total);
    }
    for path in replace {
        if path.exists() && *path != plan.album_dir {
            match crate::trash::delete(path) {
                Ok(d) => j.done.push(d),
                // The new copy is in place; say the old one couldn't go.
                Err(e) => return Err(Error::Trash(path.clone(), e.to_string())),
            }
        }
    }
    Ok(j)
}

fn is_cue(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue"))
}

/// Point a cue sheet's FILE lines at the tracks' new names. Returns what
/// it said before, if anything changed.
fn rename_in_cue(cue: &Path, plan: &Plan) -> Option<Done> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let renames: Vec<(String, String)> = plan
        .files
        .iter()
        .filter(|f| f.kind == crate::FileKind::Track)
        .filter_map(|f| Some((name(&f.src)?, name(&f.dst)?)))
        .filter(|(a, b)| a != b)
        .collect();
    let before = fs::read_to_string(cue).ok()?;
    let after = rewrite_cue(&before, &renames);
    if after == before {
        return None;
    }
    fs::write(cue, &after).ok()?;
    Some(Done::Rewrote {
        path: cue.to_owned(),
        before,
    })
}

fn rewrite_cue(text: &str, renames: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let replaced = trimmed.strip_prefix("FILE ").and_then(|rest| {
            let rest = rest.trim_start();
            // FILE "name" TYPE, or FILE name TYPE.
            let (file, tail) = match rest.strip_prefix('"') {
                Some(r) => {
                    let end = r.find('"')?;
                    (&r[..end], &r[end + 1..])
                }
                None => {
                    let end = rest.find(' ')?;
                    (&rest[..end], &rest[end..])
                }
            };
            let (_, new) = renames.iter().find(|(old, _)| old == file)?;
            let indent = &line[..line.len() - trimmed.len()];
            Some(format!("{indent}FILE \"{}\"{tail}", new.replace('"', "'")))
        });
        out.push_str(replaced.as_deref().unwrap_or(line));
    }
    out
}

/// After moving files out, remove the source folders (and their parents, up
/// to `stop`) that are now empty, recording each so undo recreates them.
pub fn remove_emptied(j: &mut Journal, stop: &Path) {
    let mut dirs: Vec<PathBuf> = j
        .done
        .iter()
        .filter_map(|d| match d {
            Done::Moved { src, .. } => src.parent().map(Path::to_path_buf),
            _ => None,
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    // Deepest first.
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        let mut dir = d.as_path();
        while dir.starts_with(stop) && dir != stop {
            if fs::remove_dir(dir).is_err() {
                break; // not empty
            }
            j.done.push(Done::RemovedDir {
                dir: dir.to_path_buf(),
            });
            match dir.parent() {
                Some(p) => dir = p,
                None => break,
            }
        }
    }
}

/// Reverse a journal: remove copies, move files back, remove folders that
/// were created and are now empty, and restore trashed folders.
pub fn undo(j: &Journal) -> Result<()> {
    let mut errors = Vec::new();
    for d in j.done.iter().rev() {
        let r = match d {
            Done::Copied { dst } => fs::remove_file(dst),
            Done::Moved { src, dst } => src
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| move_file(dst, src)),
            Done::MadeDir { dir } => match fs::remove_dir(dir) {
                // Something else was put there since: leave it.
                Err(e) if e.kind() != io::ErrorKind::NotFound && dir.exists() => Ok(()),
                r => r,
            },
            Done::Trashed { path } => restore_from_trash(path),
            // Only the user can take it out of the desktop's trash.
            Done::TrashedOutside { .. } => Ok(()),
            Done::Retagged { path, before } => crate::tags::restore(path, before),
            Done::Rewrote { path, before } => fs::write(path, before),
            Done::RemovedDir { dir } => fs::create_dir_all(dir),
        };
        if let Err(e) = r
            && e.kind() != io::ErrorKind::NotFound
        {
            errors.push(e.to_string());
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::Undo(errors.join("; ")))
    }
}

fn restore_from_trash(path: &Path) -> io::Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let other = |e: trash::Error| io::Error::other(e.to_string());
        let items: Vec<_> = trash::os_limited::list()
            .map_err(other)?
            .into_iter()
            .filter(|i| i.original_parent.join(&i.name) == path)
            .collect();
        // The most recent one, if trashed more than once.
        if let Some(item) = items.into_iter().max_by_key(|i| i.time_deleted) {
            trash::os_limited::restore_all([item]).map_err(other)?;
        }
        Ok(())
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        Err(io::Error::other(format!(
            "restore {} from the trash by hand",
            path.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cue_file_names_follow_renames() {
        let cue = "TITLE \"X\"\nFILE \"01 One.flac\" WAVE\r\n  TRACK 01 AUDIO\nFILE 02.flac WAVE\nFILE \"03.flac\" WAVE\n";
        let renames = vec![
            ("01 One.flac".to_owned(), "01 - One.flac".to_owned()),
            ("02.flac".to_owned(), "02 - Two.flac".to_owned()),
        ];
        assert_eq!(
            rewrite_cue(cue, &renames),
            "TITLE \"X\"\nFILE \"01 - One.flac\" WAVE\r\n  TRACK 01 AUDIO\nFILE \"02 - Two.flac\" WAVE\nFILE \"03.flac\" WAVE\n"
        );
    }

    #[test]
    fn undo_leaves_portal_trash_to_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&b, b"x").unwrap();
        let mut j = Journal::new("t", dir.path());
        j.done.push(Done::Moved {
            src: a.clone(),
            dst: b.clone(),
        });
        j.done.push(Done::TrashedOutside {
            path: dir.path().join("Old Album"),
        });
        // Survives being saved and read back.
        let j: Journal = serde_json::from_str(&serde_json::to_string(&j).unwrap()).unwrap();
        assert_eq!(j.left_in_trash(), [dir.path().join("Old Album")]);
        assert_eq!(j.trashed(), [dir.path().join("Old Album")]);
        // Undo moves the file back and doesn't fail on the trashed folder.
        undo(&j).unwrap();
        assert!(a.exists() && !b.exists());
    }
}
