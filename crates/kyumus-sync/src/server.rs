//! The desktop's sync server (feature `server`).
//!
//! It listens on the home network ([`network::PORT`] when free), announces
//! itself, pairs phones while a pairing code is on show, and serves syncs
//! over its library. Each connection has its own thread; one phone syncs
//! once at a time. After a sync a phone may wait on its connection: the
//! server tells it when something changes for it ([`Server::changed`]).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kyumus_library::Library;

use crate::copies::{Converter, CopyMaker};
use crate::library::LibraryDesktop;
use crate::network::{self, Announcement};
use crate::pairing::{PairingCode, PairingOffer};
use crate::session::{self, DesktopSummary, Progress, Served};
use crate::wire::{self, Message};
use crate::{DeviceId, Identity, Result, tls};

/// How long a silent connection lasts.
const IDLE: Duration = Duration::from_secs(120);
/// How often a waiting phone hears from the desktop.
const PING: Duration = Duration::from_secs(30);

/// What the server tells the app, from its threads.
#[derive(Debug, Clone)]
pub enum Event {
    Paired {
        phone: DeviceId,
        name: String,
    },
    /// A phone connected and is syncing.
    Syncing {
        phone: DeviceId,
    },
    Progress {
        phone: DeviceId,
        progress: Progress,
    },
    Synced {
        phone: DeviceId,
        summary: DesktopSummary,
    },
    /// A phone is connected, waiting for changes (or no longer is).
    Waiting {
        phone: DeviceId,
        waiting: bool,
    },
    Failed {
        phone: Option<DeviceId>,
        error: String,
    },
    /// Smaller copies still to make, after each is made.
    Copying {
        left: usize,
    },
}

type Events = Arc<dyn Fn(Event) + Send + Sync>;

struct Shared {
    identity: Identity,
    name: String,
    lib: Arc<Mutex<Library>>,
    offer: Mutex<Option<PairingOffer>>,
    stop: AtomicBool,
    events: Events,
    /// Per phone: syncing now, and how many changes it has been told of.
    phones: Mutex<HashMap<DeviceId, PhoneState>>,
    changed: Condvar,
    copies: Mutex<Option<Arc<CopyMaker>>>,
}

impl Shared {
    fn changed(&self, phone: Option<&DeviceId>) {
        let mut phones = self.phones.lock().unwrap_or_else(|e| e.into_inner());
        for (id, st) in phones.iter_mut() {
            if phone.is_none_or(|p| p == id) {
                st.generation += 1;
            }
        }
        self.changed.notify_all();
    }
}

#[derive(Default)]
struct PhoneState {
    syncing: bool,
    generation: u64,
}

pub struct Server {
    port: u16,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    _announcement: Option<Announcement>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Server {
    /// Starts serving `lib` as the desktop `name`. With `announce`, it is
    /// announced on the network (mDNS); without, only addresses from a
    /// pairing code reach it.
    pub fn start(
        lib: Arc<Mutex<Library>>,
        identity: Identity,
        name: &str,
        announce: bool,
        events: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", network::PORT))
            .or_else(|_| TcpListener::bind(("0.0.0.0", 0)))?;
        let port = listener.local_addr()?.port();
        let announcement = if announce {
            match Announcement::start(&identity.id(), name, port) {
                Ok(a) => Some(a),
                Err(e) => {
                    events(Event::Failed {
                        phone: None,
                        error: format!("announcing on the network: {e}"),
                    });
                    None
                }
            }
        } else {
            None
        };
        let shared = Arc::new(Shared {
            identity,
            name: name.to_owned(),
            lib,
            offer: Mutex::new(None),
            stop: AtomicBool::new(false),
            events: Arc::new(events),
            phones: Mutex::new(HashMap::new()),
            changed: Condvar::new(),
            copies: Mutex::new(None),
        });
        let s = shared.clone();
        let accept = std::thread::Builder::new()
            .name("kyumus-sync".into())
            .spawn(move || {
                for sock in listener.incoming() {
                    if s.stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(sock) = sock else { continue };
                    let s = s.clone();
                    let _ = std::thread::Builder::new()
                        .name("kyumus-sync-phone".into())
                        .spawn(move || connection(&s, sock));
                }
            })?;
        Ok(Self {
            port,
            shared,
            accept: Some(accept),
            _announcement: announcement,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn id(&self) -> DeviceId {
        self.shared.identity.id()
    }

    /// Shows a pairing code, good once for `ttl_secs`, in place of any
    /// before. It carries this desktop's addresses on the network.
    pub fn offer_pairing(&self, ttl_secs: i64) -> PairingCode {
        let addrs = network::local_addrs()
            .into_iter()
            .map(|ip| SocketAddr::new(ip, self.port).to_string())
            .collect();
        let offer = PairingOffer::new(self.id(), &self.shared.name, addrs, now(), ttl_secs);
        let code = offer.code().clone();
        *self.shared.offer.lock().unwrap_or_else(|e| e.into_inner()) = Some(offer);
        code
    }

    pub fn cancel_pairing(&self) {
        *self.shared.offer.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// What `phone` should have changed (something sent or unsent): a
    /// phone waiting on its connection syncs now. `None`: every phone.
    pub fn changed(&self, phone: Option<&DeviceId>) {
        self.shared.changed(phone);
    }

    /// Makes smaller copies, where a phone's setting asks for them, with
    /// `converter`, kept in `dir`. Until this is called files go as they
    /// are. Copies no phone needs any more are removed from `dir`.
    pub fn make_copies(&self, converter: Arc<dyn Converter>, dir: impl Into<PathBuf>) {
        let maker = CopyMaker::new(dir, self.shared.lib.clone(), converter);
        let weak: Weak<Shared> = Arc::downgrade(&self.shared);
        maker.on_made(move |left, sync| {
            let Some(s) = weak.upgrade() else { return };
            (s.events)(Event::Copying { left });
            if sync {
                s.changed(None);
            }
        });
        let m = maker.clone();
        let _ = std::thread::Builder::new()
            .name("kyumus-copies-prune".into())
            .spawn(move || m.prune());
        *self.shared.copies.lock().unwrap_or_else(|e| e.into_inner()) = Some(maker);
    }

    /// Smaller copies still to make.
    pub fn copies_left(&self) -> usize {
        self.shared
            .copies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |c| c.left())
    }

    /// Whether `phone` is connected now (syncing or waiting).
    pub fn is_connected(&self, phone: &DeviceId) -> bool {
        self.shared
            .phones
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(phone)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.changed.notify_all();
        // Wake the accept loop.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_secs(1),
        );
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
    }
}

fn connection(s: &Arc<Shared>, sock: TcpStream) {
    if s.stop.load(Ordering::SeqCst) {
        return;
    }
    let _ = sock.set_read_timeout(Some(IDLE));
    let _ = sock.set_write_timeout(Some(IDLE));
    let _ = sock.set_nodelay(true);
    let raw = sock.try_clone().ok();
    let (mut stream, phone) = match tls::accept(sock, &s.identity) {
        Ok(x) => x,
        Err(e) => {
            (s.events)(Event::Failed {
                phone: None,
                error: format!("a connection failed: {e}"),
            });
            return;
        }
    };
    let r = serve_phone(s, &mut stream, &phone);
    if let Err(e) = r {
        (s.events)(Event::Failed {
            phone: Some(phone),
            error: e.to_string(),
        });
    }
    if let Some(raw) = raw {
        let _ = raw.shutdown(Shutdown::Both);
    }
}

/// Marks `phone` connected while alive.
struct Connected<'a> {
    s: &'a Shared,
    phone: DeviceId,
}

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        self.s
            .phones
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.phone);
    }
}

fn serve_phone<S: Read + Write>(s: &Arc<Shared>, stream: &mut S, phone: &DeviceId) -> Result<()> {
    let generation = {
        let mut phones = s.phones.lock().unwrap_or_else(|e| e.into_inner());
        if phones.get(phone).is_some_and(|p| p.syncing) {
            return Err(wire::refuse(stream, "this phone is already syncing"));
        }
        let st = phones.entry(phone.clone()).or_default();
        st.syncing = true;
        st.generation
    };
    let _connected = Connected {
        s,
        phone: phone.clone(),
    };
    let events = s.events.clone();
    let copies = s.copies.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut desk = LibraryDesktop::new(s.lib.clone(), &s.name)
        .with_copies(copies)
        .on_progress(move |p, progress| {
            events(Event::Progress {
                phone: p.clone(),
                progress: progress.clone(),
            });
        });
    let mut pairing = |phone: &DeviceId, proof: &str| {
        s.offer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
            .is_some_and(|o| o.accept(phone, proof, now()))
    };
    if s.lib
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_paired(phone.as_str())
        .unwrap_or(false)
    {
        (s.events)(Event::Syncing {
            phone: phone.clone(),
        });
    }
    let served = session::serve_with(stream, phone, &mut desk, &mut pairing);
    if let Some(st) = s
        .phones
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(phone)
    {
        st.syncing = false;
    }
    match served? {
        Served::Paired { phone, name } => {
            let lib = s.lib.lock().unwrap_or_else(|e| e.into_inner());
            lib.add_phone(phone.as_str(), &name)
                .map_err(|e| crate::Error::Protocol(e.to_string()))?;
            drop(lib);
            (s.events)(Event::Paired { phone, name });
            Ok(())
        }
        Served::Synced(summary) => {
            let _ = s
                .lib
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark_synced(phone.as_str());
            (s.events)(Event::Synced {
                phone: phone.clone(),
                summary,
            });
            wait(s, stream, phone, generation)
        }
    }
}

/// After a sync: if the phone asks to wait, ping it now and then, and tell
/// it when something changes for it.
fn wait<S: Read + Write>(
    s: &Arc<Shared>,
    stream: &mut S,
    phone: &DeviceId,
    seen: u64,
) -> Result<()> {
    match wire::receive(stream) {
        Ok(Message::Wait) => {}
        // It hung up: fine.
        _ => return Ok(()),
    }
    (s.events)(Event::Waiting {
        phone: phone.clone(),
        waiting: true,
    });
    // Until something changes. A phone that goes away while waiting
    // (Kyumus closed, out of range) hasn't failed anything: its ping fails,
    // and that's all.
    let _ = (|| {
        let mut phones = s.phones.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if s.stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            let generation = phones.get(phone).map_or(seen, |p| p.generation);
            if generation != seen {
                drop(phones);
                return wire::send(stream, &Message::Changed);
            }
            let (guard, timeout) = s
                .changed
                .wait_timeout(phones, PING)
                .unwrap_or_else(|e| e.into_inner());
            phones = guard;
            if timeout.timed_out() {
                drop(phones);
                wire::send(stream, &Message::Ping)?;
                phones = s.phones.lock().unwrap_or_else(|e| e.into_inner());
            }
        }
    })();
    (s.events)(Event::Waiting {
        phone: phone.clone(),
        waiting: false,
    });
    Ok(())
}
