//! The phone's synced files, in its sync folder (`Music/Kyumus`).
//!
//! The folder keeps a list of what the desktop sent (`.kyumus-sync.json`:
//! each file's sync ID, path, size and hash), so it can report without
//! reading everything again, and so it only ever deletes or moves files the
//! desktop sent: anything else in the folder is left alone.
//!
//! A file arrives in `.kyumus-partial/` (with a `.nomedia`, so Android's
//! media scanner skips it), is checked against its hash, then moved into
//! place. An interrupted one stays there, to resume.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::identity::hex;
use crate::paths;
use crate::wire::{HaveFile, Move, PartialFile, SendFile};
use crate::{Error, Result};

const STATE: &str = ".kyumus-sync.json";
const PARTIAL: &str = ".kyumus-partial";

#[derive(Default, Serialize, Deserialize)]
struct State {
    files: Vec<HaveFile>,
    /// Sync IDs of files removed here (not by the desktop), until the
    /// desktop has heard.
    #[serde(default)]
    removed: Vec<String>,
}

pub struct Folder {
    root: PathBuf,
    state: State,
}

/// Sync IDs become file names in the partial folder, so they must be plain.
fn check_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(Error::Protocol(format!("not a sync ID: {id:?}")))
    }
}

fn check_hash(h: &str) -> Result<()> {
    if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(Error::Protocol(format!("not a hash: {h:?}")))
    }
}

/// SHA-256 of a file's contents, hex.
pub fn hash_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

impl Folder {
    /// Opens (or starts) the sync folder at `root`. Files the list names
    /// but that are gone, or have changed size, are dropped from it, so the
    /// desktop sends them again.
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root)?;
        let mut state: State = fs::read(root.join(STATE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        state.files.retain(|f| {
            paths::resolve(root, &f.path)
                .ok()
                .and_then(|p| fs::metadata(p).ok())
                .is_some_and(|m| m.is_file() && m.len() == f.size)
        });
        Ok(Self {
            root: root.to_path_buf(),
            state,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The synced files here.
    pub fn files(&self) -> &[HaveFile] {
        &self.state.files
    }

    /// Where a synced file is, by sync ID.
    pub fn path_of(&self, sync_id: &str) -> Option<PathBuf> {
        let f = self.state.files.iter().find(|f| f.sync_id == sync_id)?;
        paths::resolve(&self.root, &f.path).ok()
    }

    /// The sync ID of the file at `path` (absolute), if the desktop sent it.
    pub fn sync_id_of(&self, path: &Path) -> Option<&str> {
        self.state
            .files
            .iter()
            .find(|f| paths::resolve(&self.root, &f.path).is_ok_and(|p| p == path))
            .map(|f| f.sync_id.as_str())
    }

    /// Part-received files.
    pub fn partial(&self) -> Vec<PartialFile> {
        let Ok(dir) = fs::read_dir(self.root.join(PARTIAL)) else {
            return Vec::new();
        };
        dir.filter_map(|e| {
            let e = e.ok()?;
            let name = e.file_name().into_string().ok()?;
            let (sync_id, hash) = name.strip_suffix(".part")?.split_once('.')?;
            Some(PartialFile {
                sync_id: sync_id.to_owned(),
                hash: hash.to_owned(),
                received: e.metadata().ok()?.len(),
            })
        })
        .collect()
    }

    fn save(&self) -> Result<()> {
        let tmp = self.root.join(format!("{STATE}.new"));
        fs::write(
            &tmp,
            serde_json::to_vec(&self.state).map_err(|e| Error::Protocol(e.to_string()))?,
        )?;
        fs::rename(tmp, self.root.join(STATE))?;
        Ok(())
    }

    /// Removes now-empty folders from `dir` up, short of the root.
    fn prune(&self, mut dir: &Path) {
        while dir != self.root && dir.starts_with(&self.root) {
            if fs::remove_dir(dir).is_err() {
                break;
            }
            match dir.parent() {
                Some(p) => dir = p,
                None => break,
            }
        }
    }

    /// Deletes a synced file. A path the desktop didn't send is left alone.
    pub fn delete(&mut self, path: &str) -> Result<bool> {
        let full = paths::resolve(&self.root, path)?;
        let Some(i) = self.state.files.iter().position(|f| f.path == path) else {
            return Ok(false);
        };
        match fs::remove_file(&full) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        self.state.files.remove(i);
        self.save()?;
        if let Some(dir) = full.parent() {
            self.prune(dir);
        }
        Ok(true)
    }

    /// Removes synced files on the phone's own say-so (to make room): those
    /// at `paths` (absolute), with the other synced files in their folders
    /// (the album's cover and lyrics). They are reported as removed until
    /// [`Folder::heard`]. Returns the paths that went (relative to the
    /// folder) and the bytes freed.
    pub fn remove(&mut self, paths: &[PathBuf]) -> Result<(Vec<String>, u64)> {
        let dirs: HashSet<PathBuf> = paths
            .iter()
            .filter(|p| self.sync_id_of(p).is_some())
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        let going: Vec<HaveFile> = self
            .state
            .files
            .iter()
            .filter(|f| {
                paths::resolve(&self.root, &f.path)
                    .is_ok_and(|p| p.parent().is_some_and(|d| dirs.contains(d)))
            })
            .cloned()
            .collect();
        let mut gone = Vec::new();
        let mut freed = 0;
        for f in going {
            if self.delete(&f.path)? {
                freed += f.size;
                self.state.removed.push(f.sync_id);
                gone.push(f.path);
            }
        }
        self.save()?;
        Ok((gone, freed))
    }

    /// Synced files removed here that the desktop hasn't heard of yet.
    pub fn removed(&self) -> &[String] {
        &self.state.removed
    }

    /// The desktop has heard of these removals.
    pub fn heard(&mut self, removed: &[String]) -> Result<()> {
        self.state.removed.retain(|id| !removed.contains(id));
        self.save()
    }

    /// The bytes of synced music here.
    pub fn bytes(&self) -> u64 {
        self.state.files.iter().map(|f| f.size).sum()
    }

    /// Moves synced files, in two steps (each to a holding name, then to
    /// its place), so a move into a place another is leaving works.
    pub fn apply_moves(&mut self, moves: &[Move]) -> Result<()> {
        let hold = self.root.join(PARTIAL);
        fs::create_dir_all(&hold)?;
        let mut held = Vec::new();
        for (n, m) in moves.iter().enumerate() {
            let from = paths::resolve(&self.root, &m.from)?;
            paths::check(&m.to)?;
            let Some(i) = self
                .state
                .files
                .iter()
                .position(|f| f.path == m.from && f.sync_id == m.sync_id)
            else {
                continue;
            };
            let tmp = hold.join(format!("move-{n}"));
            fs::rename(&from, &tmp)?;
            if let Some(dir) = from.parent() {
                self.prune(dir);
            }
            held.push((i, tmp, m));
        }
        for (i, tmp, m) in held {
            let to = paths::resolve(&self.root, &m.to)?;
            if let Some(dir) = to.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::rename(&tmp, &to)?;
            self.state.files[i].path = m.to.clone();
        }
        self.save()
    }

    /// Starts receiving `file`, from `offset` (which a part already here
    /// must reach).
    pub fn receive(&mut self, file: &SendFile, offset: u64) -> Result<Incoming> {
        check_id(&file.sync_id)?;
        check_hash(&file.hash)?;
        paths::check(&file.path)?;
        let dir = self.root.join(PARTIAL);
        fs::create_dir_all(&dir)?;
        let nomedia = dir.join(".nomedia");
        if !nomedia.exists() {
            File::create(nomedia)?;
        }
        let part = dir.join(format!("{}.{}.part", file.sync_id, file.hash));
        // An older version's part is no use.
        for p in self.partial() {
            if p.sync_id == file.sync_id && p.hash != file.hash {
                let _ = fs::remove_file(dir.join(format!("{}.{}.part", p.sync_id, p.hash)));
            }
        }
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&part)?;
        let have = f.metadata()?.len();
        if offset > have {
            return Err(Error::Protocol(format!(
                "asked to resume {} at {offset}, but only {have} bytes are here",
                file.sync_id
            )));
        }
        f.set_len(offset)?;
        // Hash what is already here, to carry on from it.
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        f.seek(SeekFrom::Start(0))?;
        let mut left = offset;
        while left > 0 {
            let n = f.read(&mut buf[..left.min(1 << 16) as usize])?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            left -= n as u64;
        }
        f.seek(SeekFrom::Start(offset))?;
        Ok(Incoming {
            file: file.clone(),
            part,
            out: f,
            hasher,
            written: offset,
        })
    }

    /// Finishes a file: checks its size and hash and puts it in place
    /// (replacing what was at its path). False, and the part dropped, if it
    /// doesn't match.
    pub fn finish(&mut self, mut incoming: Incoming) -> Result<bool> {
        incoming.out.flush()?;
        incoming.out.sync_all()?;
        let f = &incoming.file;
        let hash = hex(&incoming.hasher.finalize());
        if incoming.written != f.size || hash != f.hash {
            let _ = fs::remove_file(&incoming.part);
            return Ok(false);
        }
        let to = paths::resolve(&self.root, &f.path)?;
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::rename(&incoming.part, &to)?;
        self.state
            .files
            .retain(|h| h.sync_id != f.sync_id && h.path != f.path);
        self.state.files.push(HaveFile {
            sync_id: f.sync_id.clone(),
            path: f.path.clone(),
            size: f.size,
            hash: f.hash.clone(),
        });
        self.save()?;
        Ok(true)
    }

    /// Drops parts that no longer match anything wanted.
    pub fn clean_partials(&self, keep: &[SendFile]) {
        let dir = self.root.join(PARTIAL);
        for p in self.partial() {
            if !keep
                .iter()
                .any(|k| k.sync_id == p.sync_id && k.hash == p.hash)
            {
                let _ = fs::remove_file(dir.join(format!("{}.{}.part", p.sync_id, p.hash)));
            }
        }
    }
}

/// A file arriving.
pub struct Incoming {
    file: SendFile,
    part: PathBuf,
    out: File,
    hasher: Sha256,
    written: u64,
}

impl Incoming {
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        if self.written + data.len() as u64 > self.file.size {
            return Err(Error::Protocol(format!(
                "{} is longer than said",
                self.file.sync_id
            )));
        }
        self.out.write_all(data)?;
        self.hasher.update(data);
        self.written += data.len() as u64;
        Ok(())
    }

    pub fn written(&self) -> u64 {
        self.written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    fn send(id: &str, path: &str, data: &[u8]) -> SendFile {
        SendFile {
            sync_id: id.into(),
            path: path.into(),
            size: data.len() as u64,
            hash: sha(data),
        }
    }

    #[test]
    fn receives_checks_resumes_moves_and_deletes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Kyumus");
        let mut f = Folder::open(&root).unwrap();
        let data = b"some music, honestly".to_vec();
        let file = send("s1", "A/B/01.flac", &data);

        // Interrupted after 5 bytes.
        let mut inc = f.receive(&file, 0).unwrap();
        inc.write(&data[..5]).unwrap();
        drop(inc);
        let mut f = Folder::open(&root).unwrap();
        assert_eq!(f.partial()[0].received, 5);
        assert!(f.files().is_empty());
        // Resumed.
        let mut inc = f.receive(&file, 5).unwrap();
        inc.write(&data[5..]).unwrap();
        assert!(f.finish(inc).unwrap());
        assert!(f.partial().is_empty());
        assert_eq!(fs::read(root.join("A/B/01.flac")).unwrap(), data);
        assert_eq!(hash_file(&root.join("A/B/01.flac")).unwrap(), file.hash);

        // Kept across opening again.
        let mut f = Folder::open(&root).unwrap();
        assert_eq!(f.files().len(), 1);
        assert_eq!(f.sync_id_of(&root.join("A/B/01.flac")), Some("s1"));

        // Moved; the old folders go when empty.
        f.apply_moves(&[Move {
            sync_id: "s1".into(),
            from: "A/B/01.flac".into(),
            to: "A/B (Deluxe)/01.flac".into(),
        }])
        .unwrap();
        assert!(!root.join("A/B").exists());
        assert!(root.join("A/B (Deluxe)/01.flac").exists());

        // The phone's own file is never touched.
        fs::write(root.join("A/mine.flac"), b"x").unwrap();
        assert!(!f.delete("A/mine.flac").unwrap());
        assert!(root.join("A/mine.flac").exists());
        assert!(f.delete("A/B (Deluxe)/01.flac").unwrap());
        assert!(!root.join("A/B (Deluxe)").exists());
        assert!(root.join("A").exists(), "still holds mine.flac");
        assert!(f.files().is_empty());
    }

    #[test]
    fn a_bad_file_is_dropped_and_bad_requests_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Folder::open(tmp.path()).unwrap();
        let mut file = send("s1", "A/1.flac", b"abcd");
        file.hash = sha(b"abce");
        let mut inc = f.receive(&file, 0).unwrap();
        inc.write(b"abcd").unwrap();
        assert!(!f.finish(inc).unwrap());
        assert!(f.partial().is_empty());
        assert!(!tmp.path().join("A/1.flac").exists());

        let mut inc = f.receive(&send("s2", "A/2.flac", b"ab"), 0).unwrap();
        assert!(inc.write(b"abc").is_err(), "longer than said");
        assert!(f.receive(&send("s3", "../x.flac", b"a"), 0).is_err());
        assert!(f.receive(&send("../s4", "A/x.flac", b"a"), 0).is_err());
        assert!(
            f.receive(&send("s5", "A/5.flac", b"abc"), 2).is_err(),
            "nothing to resume"
        );
    }

    #[test]
    fn a_missing_file_is_dropped_from_the_list() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Folder::open(tmp.path()).unwrap();
        let file = send("s1", "A/1.flac", b"abcd");
        let mut inc = f.receive(&file, 0).unwrap();
        inc.write(b"abcd").unwrap();
        f.finish(inc).unwrap();
        fs::remove_file(tmp.path().join("A/1.flac")).unwrap();
        assert!(Folder::open(tmp.path()).unwrap().files().is_empty());
    }
}
