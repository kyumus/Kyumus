//! The phone's side of syncing with the desktop: pairing from the QR
//! code, finding the computer, syncing into `Music/Kyumus` (over the home
//! network or a USB cable), and waiting on the connection for more.
//!
//! Everything here blocks: call it off the main thread. One computer is
//! paired at a time.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kyumus_sync::folder::Folder;
use kyumus_sync::library::LibraryPhone;
use kyumus_sync::pairing::PairingCode;
use kyumus_sync::tls::ClientStream;
use kyumus_sync::{DeviceId, Identity, network, session};

use crate::{KyumusError, MusicLibrary, Result};

/// How long to try each address.
const CONNECT: Duration = Duration::from_secs(3);
/// How long to look for the computer on the network.
const DISCOVER: Duration = Duration::from_secs(4);

impl From<kyumus_sync::Error> for KyumusError {
    fn from(e: kyumus_sync::Error) -> Self {
        Self::Sync(match e {
            kyumus_sync::Error::Refused(r) => r,
            e => e.to_string(),
        })
    }
}

fn io(e: std::io::Error) -> KyumusError {
    KyumusError::Sync(e.to_string())
}

/// The computer this phone syncs with.
#[derive(Debug, Clone, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct PairedComputer {
    pub id: String,
    pub name: String,
    /// "host:port", tried in order; the last that worked first.
    pub addrs: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncProgress {
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// The file on its way, in the sync folder.
    pub current: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncResult {
    pub added: u64,
    pub removed: u64,
    pub failed: u64,
    /// Held back on the computer: no room here.
    pub waiting_albums: u32,
    pub waiting_bytes: u64,
}

/// What [`PhoneSync::remove`] removed.
#[derive(uniffi::Record)]
pub struct Removed {
    /// Absolute paths, for the library to scan.
    pub paths: Vec<String>,
    pub freed_bytes: u64,
}

/// The sync folder's list is read and written by a sync, or a removal,
/// one at a time (the network's and the cable's `PhoneSync` share it).
static FOLDER: Mutex<()> = Mutex::new(());

#[uniffi::export(callback_interface)]
pub trait SyncListener: Send + Sync {
    fn progress(&self, progress: SyncProgress);
}

/// The phone's end of a USB cable to the computer: Android's accessory
/// file, read and written in Kotlin (Rust can't be handed the file).
#[uniffi::export(callback_interface)]
pub trait CableLink: Send + Sync {
    /// Up to `max` bytes, waiting for some; none once the cable is gone.
    fn read(&self, max: u32) -> Vec<u8>;
    /// All of `data`; false once the cable is gone.
    fn write(&self, data: Vec<u8>) -> bool;
}

/// Android returns at most 16 KB from each read of the accessory, and
/// wants room for that much.
const CABLE_READ: u32 = 16 * 1024;

/// A [`CableLink`] as a byte stream, keeping what a read brought beyond
/// what was asked for.
struct CableStream {
    link: Box<dyn CableLink>,
    got: Vec<u8>,
    at: usize,
}

impl Read for CableStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.got.len() {
            self.got = self.link.read(CABLE_READ);
            self.at = 0;
            if self.got.is_empty() {
                return Ok(0);
            }
        }
        let n = buf.len().min(self.got.len() - self.at);
        buf[..n].copy_from_slice(&self.got[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Write for CableStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.link.write(buf.to_vec()) {
            Ok(buf.len())
        } else {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// How the phone reaches the computer.
enum Link {
    Network(TcpStream),
    Cable(CableStream),
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Network(s) => s.read(buf),
            Self::Cable(s) => s.read(buf),
        }
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Network(s) => s.write(buf),
            Self::Cable(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Network(s) => s.flush(),
            Self::Cable(s) => s.flush(),
        }
    }
}

#[derive(uniffi::Object)]
pub struct PhoneSync {
    state: PathBuf,
    folder: PathBuf,
    name: String,
    /// The connection kept after a sync, for [`Self::wait_for_changes`].
    kept: Mutex<Option<ClientStream<Link>>>,
    /// Its socket, to break off a wait from another thread.
    socket: Mutex<Option<TcpStream>>,
    /// Sync again at the next ping ([`Self::sync_again`]).
    again: AtomicBool,
}

impl PhoneSync {
    fn computer_file(&self) -> PathBuf {
        self.state.join("computer.json")
    }

    fn save(&self, c: &PairedComputer) -> Result<()> {
        let tmp = self.state.join("computer.json.tmp");
        let json = serde_json::to_vec_pretty(c).map_err(|e| KyumusError::Sync(e.to_string()))?;
        std::fs::write(&tmp, json).map_err(io)?;
        std::fs::rename(tmp, self.computer_file()).map_err(io)
    }

    fn identity(&self) -> Result<Identity> {
        Ok(Identity::load_or_create(&self.state)?)
    }

    /// A connection to the paired computer: its known addresses first,
    /// then wherever it is found on the network (which is remembered).
    fn connect(&self, c: &mut PairedComputer) -> Result<ClientStream<Link>> {
        let id: DeviceId = c.id.parse()?;
        let sock = match network::connect_any(&c.addrs, CONNECT) {
            Ok(s) => s,
            Err(_) => {
                let found: Vec<String> = network::find(&id, DISCOVER)
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                if found.is_empty() {
                    return Err(KyumusError::Sync(format!(
                        "{} isn't on this network, or Kyumus isn't open there",
                        c.name
                    )));
                }
                let s = network::connect_any(&found, CONNECT)?;
                c.addrs = found;
                s
            }
        };
        // The address that worked goes first.
        if let Ok(peer) = sock.peer_addr() {
            let p = peer.to_string();
            c.addrs.retain(|a| *a != p);
            c.addrs.insert(0, p);
            let _ = self.save(c);
        }
        let _ = sock.set_read_timeout(Some(Duration::from_secs(120)));
        let _ = sock.set_write_timeout(Some(Duration::from_secs(120)));
        let _ = sock.set_nodelay(true);
        *self.socket.lock().unwrap_or_else(|e| e.into_inner()) = sock.try_clone().ok();
        Ok(kyumus_sync::tls::connect(
            Link::Network(sock),
            &self.identity()?,
            &id,
        )?)
    }

    /// A sync over `stream`, which is kept afterwards for a wait.
    fn sync_over(
        &self,
        mut stream: ClientStream<Link>,
        library: &MusicLibrary,
        free_bytes: u64,
        listener: &dyn SyncListener,
    ) -> Result<SyncResult> {
        // A connection of its own, as a scan has: browsing carries on.
        let mut lib = kyumus_library::Library::open(&library.db, &library.covers)?;
        let _only = FOLDER.lock().unwrap_or_else(|e| e.into_inner());
        let mut folder = Folder::open(&self.folder)?;
        let summary = {
            let mut phone = LibraryPhone::new(&mut lib)?.on_progress(|p| {
                listener.progress(SyncProgress {
                    files_done: p.files_done as u64,
                    files_total: p.files_total as u64,
                    bytes_done: p.bytes_done,
                    bytes_total: p.bytes_total,
                    current: p.current.clone(),
                });
            });
            session::sync(
                &mut stream,
                &self.name,
                &mut folder,
                &mut phone,
                Some(free_bytes),
            )?
        };
        // The sync folder is in the library's folders (it is, under
        // Music, unless the user chose others).
        if !lib.roots()?.iter().any(|r| self.folder.starts_with(r)) {
            lib.add_root(&self.folder)?;
        }
        *self.kept.lock().unwrap_or_else(|e| e.into_inner()) = Some(stream);
        Ok(SyncResult {
            added: summary.added.len() as u64,
            removed: summary.removed.len() as u64,
            failed: summary.failed.len() as u64,
            waiting_albums: summary.waiting.albums,
            waiting_bytes: summary.waiting.bytes,
        })
    }
}

#[uniffi::export]
impl PhoneSync {
    /// `state_dir` keeps this phone's identity and its computer (private
    /// to the app); `folder` is where music arrives (`Music/Kyumus`);
    /// `name` is how the computer lists this phone.
    #[uniffi::constructor]
    pub fn new(state_dir: String, folder: String, name: String) -> Result<Arc<Self>> {
        let state = PathBuf::from(state_dir);
        std::fs::create_dir_all(&state).map_err(io)?;
        Ok(Arc::new(Self {
            state,
            folder: PathBuf::from(folder),
            name,
            kept: Mutex::new(None),
            socket: Mutex::new(None),
            again: AtomicBool::new(false),
        }))
    }

    pub fn computer(&self) -> Option<PairedComputer> {
        let data = std::fs::read(self.computer_file()).ok()?;
        serde_json::from_slice(&data).ok()
    }

    /// Addresses where the computer was found by the app's own discovery
    /// (Android's NsdManager): tried first from now on.
    pub fn found(&self, addrs: Vec<String>) {
        let Some(mut c) = self.computer() else { return };
        c.addrs.retain(|a| !addrs.contains(a));
        let mut all = addrs;
        all.append(&mut c.addrs);
        c.addrs = all;
        let _ = self.save(&c);
    }

    /// Whether `text` (a scanned QR code) is a Kyumus pairing code.
    pub fn is_pairing_code(&self, text: String) -> bool {
        PairingCode::parse(&text).is_ok()
    }

    /// Pairs with the computer showing the code `uri`.
    pub fn pair(&self, uri: String) -> Result<PairedComputer> {
        let code = PairingCode::parse(&uri)?;
        let me = self.identity()?;
        let mut c = PairedComputer {
            id: code.desktop.to_string(),
            name: code.name.clone(),
            addrs: code.addrs.clone(),
        };
        let mut stream = self.connect(&mut c)?;
        c.name = session::pair(&mut stream, &code, &me.id(), &self.name)?;
        self.save(&c)?;
        Ok(c)
    }

    /// Forgets the computer. Music it sent stays.
    pub fn forget(&self) {
        self.cancel();
        let _ = std::fs::remove_file(self.computer_file());
    }

    /// Syncs with the computer: music arrives in the sync folder, plays,
    /// favourites and playlists go back. Afterwards the connection is kept
    /// for [`Self::wait_for_changes`]. Rescan the library after, if
    /// anything was added or removed.
    pub fn sync(
        &self,
        library: Arc<MusicLibrary>,
        free_bytes: u64,
        listener: Box<dyn SyncListener>,
    ) -> Result<SyncResult> {
        let Some(mut c) = self.computer() else {
            return Err(KyumusError::Sync("no computer is paired".into()));
        };
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).take();
        let stream = self.connect(&mut c)?;
        self.sync_over(stream, &library, free_bytes, listener.as_ref())
    }

    /// Whether a computer plugged in by cable, which gave `serial` as its
    /// accessory serial number, is the paired one.
    pub fn is_paired_computer(&self, serial: String) -> bool {
        self.computer().is_some_and(|c| c.id == serial)
    }

    /// [`Self::sync`] over a USB cable to the paired computer (Android's
    /// accessory mode). Afterwards [`Self::wait_for_changes`] waits on the
    /// cable. Use a `PhoneSync` of its own for the cable, so a sync on the
    /// network doesn't take its connection.
    pub fn sync_by_cable(
        &self,
        library: Arc<MusicLibrary>,
        free_bytes: u64,
        listener: Box<dyn SyncListener>,
        cable: Box<dyn CableLink>,
    ) -> Result<SyncResult> {
        let Some(c) = self.computer() else {
            return Err(KyumusError::Sync("no computer is paired".into()));
        };
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).take();
        let id: DeviceId = c.id.parse()?;
        let mut link = Link::Cable(CableStream {
            link: cable,
            got: Vec::new(),
            at: 0,
        });
        // Past whatever an earlier session left on the cable.
        kyumus_sync::cable::phone_hello(&mut link)?;
        let stream = kyumus_sync::tls::connect(link, &self.identity()?, &id)?;
        self.sync_over(stream, &library, free_bytes, listener.as_ref())
    }

    /// After [`Self::sync`]: waits on its connection until the computer has
    /// something new (true: sync again), or the connection ends (false).
    pub fn wait_for_changes(&self) -> bool {
        let Some(mut stream) = self.kept.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return false;
        };
        session::wait_until(&mut stream, || self.again.swap(false, Ordering::SeqCst)).is_ok()
    }

    /// Something to send back (plays, favourites) while waiting by cable,
    /// where a wait can't be broken off: at the computer's next ping (every
    /// 30 s), [`Self::wait_for_changes`] returns true instead, to sync.
    pub fn sync_again(&self) {
        self.again.store(true, Ordering::SeqCst);
    }

    /// Removes music the computer sent, to make room: the files of the
    /// tracks at `paths` (absolute), and the other synced files in their
    /// folders (cover, lyrics). The computer stops sending them at the next
    /// sync. Waits for a sync in progress to finish. Rescan after.
    pub fn remove(&self, paths: Vec<String>) -> Result<Removed> {
        let _only = FOLDER.lock().unwrap_or_else(|e| e.into_inner());
        let mut folder = Folder::open(&self.folder)?;
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let (gone, freed) = folder.remove(&paths)?;
        Ok(Removed {
            paths: gone
                .iter()
                .map(|p| self.folder.join(p).display().to_string())
                .collect(),
            freed_bytes: freed,
        })
    }

    /// Whether the file at `path` (absolute) came from the computer.
    pub fn is_synced(&self, path: String) -> bool {
        Folder::open(&self.folder)
            .is_ok_and(|f| f.sync_id_of(std::path::Path::new(&path)).is_some())
    }

    /// The bytes of music from the computer here.
    pub fn synced_bytes(&self) -> u64 {
        Folder::open(&self.folder).map_or(0, |f| f.bytes())
    }

    /// Breaks off a wait or a sync in progress.
    pub fn cancel(&self) {
        if let Some(s) = self.socket.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}
