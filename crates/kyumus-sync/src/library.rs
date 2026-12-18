//! Both ends over the Kyumus library (feature `library`).
//!
//! [`LibraryDesktop`] is the desktop's side: what it sends comes from its
//! sync entries, and what comes back goes into its counts, favourites and
//! playlists. [`LibraryPhone`] is the phone's: its outbox of plays and
//! favourites, and its playlists of synced music.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use kyumus_library::{Library, SyncExtra, SyncPlaylist};

use crate::copies::{Copy, CopyMaker, Target};
use crate::folder::{Folder, hash_file};
use crate::merge::Merged;
use crate::paths;
use crate::session::{Desktop, PhoneLibrary, Progress, ReadSeek};
use crate::wire::{EventKind, PhoneEvent, Playlist, SendFile};
use crate::{DeviceId, Error, Result};

/// Told how a sync goes, with the phone it's for.
type DesktopProgress = Box<dyn FnMut(&DeviceId, &Progress) + Send>;
type PhoneProgress<'a> = Box<dyn FnMut(&Progress) + 'a>;

/// `<album artist>/<album>/<stem> (n).<ext>`, for a second file that
/// would land in one place.
fn renamed(album_artist: &str, album: &str, file_name: &str, n: u32) -> String {
    let name = Path::new(file_name);
    let stem = name
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let ext = name
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    paths::phone_path(&[album_artist, album, &format!("{stem} ({n}){ext}")])
}

fn lib_err(e: kyumus_library::Error) -> Error {
    Error::Protocol(format!("library: {e}"))
}

fn to_wire(p: SyncPlaylist) -> Playlist {
    Playlist {
        id: p.sync_id,
        name: p.name,
        entries: p.entries,
    }
}

fn from_wire(p: &Playlist) -> SyncPlaylist {
    SyncPlaylist {
        sync_id: p.id.clone(),
        name: p.name.clone(),
        entries: p.entries.clone(),
    }
}

/// The desktop's side, over its library. The library is locked for each
/// step, never while files are read or sent.
pub struct LibraryDesktop {
    lib: Arc<Mutex<Library>>,
    name: String,
    progress: Option<DesktopProgress>,
    copies: Option<Arc<CopyMaker>>,
    /// What each wanted file is sent from, when it isn't the library's
    /// file (a copy).
    sources: HashMap<String, PathBuf>,
    /// Files whose copies are being made.
    making: Vec<String>,
}

impl LibraryDesktop {
    pub fn new(lib: Arc<Mutex<Library>>, name: &str) -> Self {
        Self {
            lib,
            name: name.to_owned(),
            progress: None,
            copies: None,
            sources: HashMap::new(),
            making: Vec::new(),
        }
    }

    /// Makes smaller copies where a phone's setting asks, with `copies`;
    /// without, files go as they are.
    pub fn with_copies(mut self, copies: Option<Arc<CopyMaker>>) -> Self {
        self.copies = copies;
        self
    }

    /// Adds a cover or lyrics file at `path`, unless something is there.
    fn extra(
        &mut self,
        e: SyncExtra,
        path: String,
        taken: &mut HashSet<String>,
        out: &mut Vec<SendFile>,
    ) -> Result<()> {
        if out.iter().any(|w| w.sync_id == e.sync_id) || !taken.insert(path.to_lowercase()) {
            return Ok(());
        }
        let hash = match e.hash {
            Some(h) => h,
            None => {
                let Ok(h) = hash_file(&e.source) else {
                    return Ok(());
                };
                self.lock()
                    .set_sync_hash(&e.sync_id, e.size, e.mtime, &h)
                    .map_err(lib_err)?;
                h
            }
        };
        self.sources.insert(e.sync_id.clone(), e.source);
        out.push(SendFile {
            sync_id: e.sync_id,
            path,
            size: e.size,
            hash,
        });
        Ok(())
    }

    /// Calls `f` as a sync goes.
    pub fn on_progress(mut self, f: impl FnMut(&DeviceId, &Progress) + Send + 'static) -> Self {
        self.progress = Some(Box::new(f));
        self
    }

    fn lock(&self) -> MutexGuard<'_, Library> {
        self.lib.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Desktop for LibraryDesktop {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn is_paired(&self, phone: &DeviceId) -> bool {
        self.lock().is_paired(phone.as_str()).unwrap_or(false)
    }

    /// Each file at `<album artist>/<album>/<file name>`; two that would
    /// land in one place get " (2)", " (3)"… before the extension. Hashes
    /// are made for files new or changed since last time (this reads them).
    /// Where the phone's setting asks for smaller copies, the copy is sent,
    /// named for its format; one still being made is left out for now
    /// (see [`Desktop::making`]).
    fn wanted(&mut self, phone: &DeviceId) -> Result<Vec<SendFile>> {
        let files = self.lock().sync_files(phone.as_str()).map_err(lib_err)?;
        let mut taken = HashSet::new();
        let mut out = Vec::with_capacity(files.len());
        self.sources.clear();
        self.making.clear();
        // Album folders on the phone that have their cover.
        let mut covered = HashSet::new();
        for f in files {
            let extras = self.lock().sync_extras(&f).map_err(lib_err)?;
            let made = match (Target::for_file(&f), &self.copies) {
                (Some(t), Some(c)) => match c.get(&f, t) {
                    Copy::Ready(path, copy) => Some((t, path, copy)),
                    Copy::Making => {
                        // It, and what goes with it, stay as they are.
                        self.making.push(f.sync_id.clone());
                        self.making
                            .extend(extras.lyrics.into_iter().map(|e| e.sync_id));
                        self.making
                            .extend(extras.cover.into_iter().map(|e| e.sync_id));
                        continue;
                    }
                    Copy::Failed => None,
                },
                _ => None,
            };
            let (file_name, size, hash) = match made {
                Some((t, path, copy)) => {
                    self.sources.insert(f.sync_id.clone(), path);
                    let name = Path::new(&f.file_name).with_extension(t.extension());
                    (name.to_string_lossy().into_owned(), copy.size, copy.hash)
                }
                None => {
                    let hash = match f.hash {
                        Some(h) => h,
                        None => {
                            let Ok(h) = hash_file(&f.source) else {
                                continue; // Unreadable now: left out this time.
                            };
                            self.lock()
                                .set_sync_hash(&f.sync_id, f.size, f.mtime, &h)
                                .map_err(lib_err)?;
                            h
                        }
                    };
                    (f.file_name, f.size, hash)
                }
            };
            let mut path = paths::phone_path(&[&f.album_artist, &f.album, &file_name]);
            let mut n = 2;
            while !taken.insert(path.to_lowercase()) {
                path = renamed(&f.album_artist, &f.album, &file_name, n);
                n += 1;
            }
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d).to_owned();
            let stem = path
                .rsplit_once('.')
                .map_or(path.as_str(), |(s, _)| s)
                .to_owned();
            out.push(SendFile {
                sync_id: f.sync_id,
                path,
                size,
                hash,
            });
            if let Some(l) = extras.lyrics {
                self.extra(l, format!("{stem}.lrc"), &mut taken, &mut out)?;
            }
            if let Some(c) = extras.cover
                && covered.insert(dir.to_lowercase())
            {
                let ext = c
                    .source
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_else(|| "jpg".into());
                self.extra(c, format!("{dir}/cover.{ext}"), &mut taken, &mut out)?;
            }
        }
        Ok(out)
    }

    fn making(&mut self, _: &DeviceId) -> Vec<String> {
        self.making.clone()
    }

    fn open(&mut self, _: &DeviceId, sync_id: &str) -> Result<Box<dyn ReadSeek>> {
        if let Some(p) = self.sources.get(sync_id) {
            return Ok(Box::new(std::fs::File::open(p)?));
        }
        let path = self
            .lock()
            .path_for_sync_id(sync_id)
            .map_err(lib_err)?
            .ok_or_else(|| Error::Protocol(format!("{sync_id} isn't in the library")))?;
        Ok(Box::new(std::fs::File::open(path)?))
    }

    fn record_events(&mut self, phone: &DeviceId, events: &[PhoneEvent]) -> Result<()> {
        let mut lib = self.lock();
        let mut mapped = Vec::with_capacity(events.len());
        for e in events {
            // A track gone from the library: its event is passed over.
            let path = lib.path_for_sync_id(&e.sync_id).map_err(lib_err)?;
            let kind = match (e.kind, &path) {
                (_, None) => "",
                (EventKind::Played, _) => "played",
                (EventKind::Favourite, _) => "favourite",
                (EventKind::NotFavourite, _) => "not-favourite",
            };
            mapped.push((e.seq, e.at, path.unwrap_or_default(), kind.to_owned()));
        }
        lib.record_phone_events(phone.as_str(), &mapped)
            .map_err(lib_err)
    }

    fn playlists(&mut self, phone: &DeviceId) -> Result<(Vec<Playlist>, Vec<Playlist>)> {
        let (base, now) = self
            .lock()
            .sync_playlists(phone.as_str())
            .map_err(lib_err)?;
        Ok((
            base.into_iter().map(to_wire).collect(),
            now.into_iter().map(to_wire).collect(),
        ))
    }

    fn store_playlists(&mut self, phone: &DeviceId, m: &Merged) -> Result<()> {
        let changed: Vec<SyncPlaylist> = m.to_desktop.iter().map(from_wire).collect();
        let agreed: Vec<SyncPlaylist> = m.to_phone.iter().map(from_wire).collect();
        self.lock()
            .store_sync_playlists(phone.as_str(), &changed, &m.unsync, &agreed)
            .map_err(lib_err)
    }

    fn removed_on_phone(&mut self, phone: &DeviceId, removed: &[String]) -> Result<()> {
        let lib = self.lock();
        // Tracks only: covers and lyrics go with their tracks.
        let mut tracks = Vec::new();
        for id in removed {
            if let Some(p) = lib.path_for_sync_id(id).map_err(lib_err)? {
                tracks.push(p);
            }
        }
        lib.removed_on_phone(phone.as_str(), &tracks)
            .map_err(lib_err)?;
        Ok(())
    }

    fn progress(&mut self, phone: &DeviceId, p: &Progress) {
        if let Some(f) = &mut self.progress {
            f(phone, p);
        }
    }
}

/// The phone's side, over its library.
pub struct LibraryPhone<'a> {
    lib: &'a mut Library,
    progress: Option<PhoneProgress<'a>>,
}

impl<'a> LibraryPhone<'a> {
    /// Also starts the library's outbox (see
    /// [`Library::enable_sync_outbox`]): plays and favourites from now on
    /// are kept to send.
    pub fn new(lib: &'a mut Library) -> Result<Self> {
        lib.enable_sync_outbox().map_err(lib_err)?;
        Ok(Self {
            lib,
            progress: None,
        })
    }

    pub fn on_progress(mut self, f: impl FnMut(&Progress) + 'a) -> Self {
        self.progress = Some(Box::new(f));
        self
    }
}

impl PhoneLibrary for LibraryPhone<'_> {
    fn events(&mut self, folder: &Folder) -> Result<Vec<PhoneEvent>> {
        let mut out = Vec::new();
        let mut last_unsynced = None;
        for e in self.lib.outbox().map_err(lib_err)? {
            let Some(sync_id) = folder.sync_id_of(&e.path) else {
                // The phone's own music: not sent back.
                last_unsynced = Some(e.seq);
                continue;
            };
            let kind = match e.kind.as_str() {
                "played" => EventKind::Played,
                "favourite" => EventKind::Favourite,
                _ => EventKind::NotFavourite,
            };
            out.push(PhoneEvent {
                seq: e.seq,
                at: e.at,
                sync_id: sync_id.to_owned(),
                kind,
            });
        }
        // With nothing synced to send, events about the phone's own music
        // are let go now; otherwise the acknowledgement covers them.
        if let (true, Some(seq)) = (out.is_empty(), last_unsynced) {
            self.lib.ack_outbox(seq).map_err(lib_err)?;
        }
        Ok(out)
    }

    fn events_acked(&mut self, seq: u64) -> Result<()> {
        self.lib.ack_outbox(seq).map_err(lib_err)
    }

    /// Playlists from the desktop, and the phone's own that hold synced
    /// tracks (which get a sync ID, and so go to the desktop).
    fn playlists(&mut self, folder: &Folder) -> Result<Vec<Playlist>> {
        let mut out = Vec::new();
        for p in self.lib.playlists().map_err(lib_err)? {
            if p.smart {
                continue;
            }
            let entries: Vec<String> = self
                .lib
                .playlist_paths(p.id)
                .map_err(lib_err)?
                .iter()
                .filter_map(|path| folder.sync_id_of(path).map(str::to_owned))
                .collect();
            let synced = self
                .lib
                .synced_playlists()
                .map_err(lib_err)?
                .into_iter()
                .any(|(id, _)| id == p.id);
            if entries.is_empty() && !synced {
                continue;
            }
            let Some(sync_id) = self.lib.playlist_sync_id(p.id).map_err(lib_err)? else {
                continue;
            };
            out.push(Playlist {
                id: sync_id,
                name: p.name,
                entries,
            });
        }
        Ok(out)
    }

    fn set_playlists(&mut self, folder: &Folder, playlists: &[Playlist]) -> Result<()> {
        let paths: HashMap<&str, PathBuf> = folder
            .files()
            .iter()
            .filter_map(|f| Some((f.sync_id.as_str(), folder.path_of(&f.sync_id)?)))
            .collect();
        let mut keep = HashSet::new();
        for p in playlists {
            let entries: Vec<PathBuf> = p
                .entries
                .iter()
                .filter_map(|s| paths.get(s.as_str()).cloned())
                .collect();
            let id = self
                .lib
                .set_synced_playlist(&p.id, &p.name, &entries, folder.root())
                .map_err(lib_err)?;
            keep.insert(id);
        }
        // Synced before, not now: its synced tracks go, and the playlist
        // too unless the phone's own music is in it.
        for (id, _) in self.lib.synced_playlists().map_err(lib_err)? {
            if keep.contains(&id) {
                continue;
            }
            let own: Vec<PathBuf> = self
                .lib
                .playlist_paths(id)
                .map_err(lib_err)?
                .into_iter()
                .filter(|p| !p.starts_with(folder.root()))
                .collect();
            if own.is_empty() {
                self.lib.delete_playlist(id).map_err(lib_err)?;
            } else {
                self.lib.set_playlist_paths(id, &own).map_err(lib_err)?;
            }
        }
        Ok(())
    }

    fn progress(&mut self, p: &Progress) {
        if let Some(f) = &mut self.progress {
            f(p);
        }
    }
}
