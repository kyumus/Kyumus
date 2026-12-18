//! The desktop's sync server (feature `server`).
//!
//! It listens on the home network ([`network::PORT`] when free), announces
//! itself, pairs phones while a pairing code is on show, and serves syncs
//! over its library. With [`Server::watch_cables`] it also syncs phones
//! plugged in by USB. Each connection has its own thread; one phone syncs
//! once at a time. After a sync a phone may wait on its connection: the
//! server tells it when something changes for it ([`Server::changed`]).

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kyumus_library::Library;

use crate::cable::{self, Tap};
use crate::copies::{Converter, CopyMaker};
use crate::library::LibraryDesktop;
use crate::network::{self, Announcement};
use crate::pairing::{PairingCode, PairingOffer};
use crate::session::{self, DesktopSummary, Progress, Served};
use crate::wire::{self, Message};
use crate::{DeviceId, Identity, Result, tls, usb};

/// How long a silent connection lasts.
const IDLE: Duration = Duration::from_secs(120);
/// How often a waiting phone hears from the desktop.
const PING: Duration = Duration::from_secs(30);
/// How often to look for phones plugged in.
const CABLES: Duration = Duration::from_secs(1);
/// How long a port stays empty before its phone counts as unplugged.
const UNPLUGGED: Duration = Duration::from_secs(3);
/// How long before trying again an accessory that wouldn't open.
const UNOPENED: Duration = Duration::from_secs(10);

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
    /// A phone is connected by cable (or no longer is).
    Cable {
        phone: DeviceId,
        connected: bool,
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
    /// The cable watcher, once started.
    cables: Mutex<Option<JoinHandle<()>>>,
    /// How often a waiting phone is pinged, in milliseconds.
    ping_ms: std::sync::atomic::AtomicU64,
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
    /// Its connections now: one on the network and one by cable, say.
    connections: usize,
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
            cables: Mutex::new(None),
            ping_ms: std::sync::atomic::AtomicU64::new(PING.as_millis() as u64),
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

    /// Syncs phones plugged in by USB, from now on. A phone is asked to
    /// switch to accessory mode (see [`usb`]) only if it is recognised: by
    /// the USB serial number it had when it last synced by cable, or by its
    /// name (as Android calls it, and so as it paired) matching the name
    /// the phone gives on USB. Other devices aren't touched.
    pub fn watch_cables(&self) {
        let mut cables = self.shared.cables.lock().unwrap_or_else(|e| e.into_inner());
        if cables.is_some() {
            return;
        }
        let s = self.shared.clone();
        *cables = std::thread::Builder::new()
            .name("kyumus-cables".into())
            .spawn(move || watch(&s))
            .ok();
    }

    /// Serves a cable (or any stream like it) on this thread: one session
    /// after another, as the phone starts them, until the cable breaks or
    /// the server stops. `serial` is the phone's USB serial number,
    /// remembered once it proves to be a paired phone. The cable watcher
    /// uses this; so do tests.
    pub fn serve_cable<S: Read + Write>(&self, stream: S, serial: Option<&str>) {
        serve_cable(&self.shared, stream, serial);
    }

    /// Pings waiting phones this often (30 s unless changed): for tests.
    #[doc(hidden)]
    pub fn ping_every(&self, every: Duration) {
        self.shared
            .ping_ms
            .store(every.as_millis() as u64, Ordering::SeqCst);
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
        let cables = self
            .shared
            .cables
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(t) = cables {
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

/// Looks for phones plugged in, until the server stops: switches those it
/// recognises to accessory mode, and serves each accessory.
fn watch(s: &Arc<Shared>) {
    // Ports with a phone switched (or tried, or found in accessory mode),
    // until unplugged: when last seen. Gone for a moment (the phone
    // switching modes) isn't unplugged: a phone switched back to file
    // transfer by hand is left alone. Other ports are looked at again each
    // time: a phone may pair while plugged in.
    let mut seen: HashMap<String, Instant> = HashMap::new();
    // The serial number of the phone switched on each port, as it was
    // before switching: an accessory may have another.
    let mut switched: HashMap<String, (Option<String>, Instant)> = HashMap::new();
    // Accessories being served, by port: the token of the thread serving.
    let serving: Arc<Mutex<HashMap<String, u64>>> = Arc::default();
    // Ports whose accessory wouldn't open, said once until unplugged.
    let unopened: Arc<Mutex<HashSet<String>>> = Arc::default();
    let mut token = 0u64;
    while !s.stop.load(Ordering::SeqCst) {
        let devices: Vec<nusb::DeviceInfo> = {
            use nusb::MaybeFuture;
            nusb::list_devices()
                .wait()
                .map(Iterator::collect)
                .unwrap_or_default()
        };
        let ports: HashSet<String> = devices.iter().map(port).collect();
        for (p, at) in seen.iter_mut() {
            if ports.contains(p) {
                *at = Instant::now();
            }
        }
        seen.retain(|_, at| at.elapsed() < UNPLUGGED);
        switched.retain(|p, (_, at)| ports.contains(p) || at.elapsed() < Duration::from_secs(30));
        serving
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|p, _| ports.contains(p));
        unopened
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|p| ports.contains(p));
        let phones = if devices
            .iter()
            .any(|d| usb::may_be_phone(d) && !seen.contains_key(&port(d)))
        {
            let lib = s.lib.lock().unwrap_or_else(|e| e.into_inner());
            lib.phones().unwrap_or_default()
        } else {
            Vec::new()
        };
        for d in devices {
            let p = port(&d);
            if usb::is_accessory(&d) {
                seen.insert(p.clone(), Instant::now());
                let mut on = serving.lock().unwrap_or_else(|e| e.into_inner());
                if on.contains_key(&p) {
                    continue;
                }
                token += 1;
                on.insert(p.clone(), token);
                drop(on);
                let serial = switched
                    .get(&p)
                    .and_then(|(s, _)| s.clone())
                    .or_else(|| d.serial_number().map(str::to_owned));
                let (s, serving, unopened, mine) =
                    (s.clone(), serving.clone(), unopened.clone(), token);
                let _ = std::thread::Builder::new()
                    .name("kyumus-cable".into())
                    .spawn(move || {
                        // One cable for one session after another: opening
                        // it afresh could lose what the phone has just sent.
                        match usb::Cable::open(&d, IDLE) {
                            Ok(cable) => {
                                unopened
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&p);
                                serve_cable(&s, cable, serial.as_deref());
                                std::thread::sleep(CABLES);
                            }
                            Err(e) => {
                                if unopened
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(p.clone())
                                {
                                    (s.events)(Event::Failed {
                                        phone: None,
                                        error: usb_error(&d, &e),
                                    });
                                }
                                std::thread::sleep(UNOPENED);
                            }
                        }
                        // Broken off, or not opened: try again (Kyumus on
                        // the phone may start again).
                        let mut on = serving.lock().unwrap_or_else(|e| e.into_inner());
                        if on.get(&p) == Some(&mine) {
                            on.remove(&p);
                        }
                    });
            } else if usb::may_be_phone(&d)
                && !seen.contains_key(&p)
                && recognises(
                    &phones,
                    d.serial_number(),
                    d.manufacturer_string(),
                    d.product_string(),
                )
            {
                seen.insert(p.clone(), Instant::now());
                match usb::switch(&d, &s.identity.id(), &s.name) {
                    Ok(()) => {
                        switched.insert(p, (d.serial_number().map(str::to_owned), Instant::now()));
                    }
                    Err(e) => (s.events)(Event::Failed {
                        phone: None,
                        error: usb_error(&d, &e),
                    }),
                }
            }
        }
        std::thread::sleep(CABLES);
    }
}

/// Where a USB device is plugged in: it stays there while switching.
fn port(d: &nusb::DeviceInfo) -> String {
    format!("{}-{:?}", d.bus_id(), d.port_chain())
}

fn usb_error(d: &nusb::DeviceInfo, e: &crate::Error) -> String {
    let what = d.product_string().unwrap_or("the phone");
    match e {
        crate::Error::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => format!(
            "Kyumus isn't allowed to use {what} over USB. Syncing by cable needs access to USB \
             devices (on most systems, the phone's udev rules give it)."
        ),
        e => format!("syncing with {what} by cable: {e}"),
    }
}

/// Whether a USB device with these strings is one of `phones`: by the
/// serial number it had when it last synced by cable, or by name.
fn recognises(
    phones: &[kyumus_library::SyncPhone],
    serial: Option<&str>,
    manufacturer: Option<&str>,
    product: Option<&str>,
) -> bool {
    let norm = |s: &str| s.trim().to_lowercase();
    let names: Vec<String> = [
        product.map(norm),
        manufacturer
            .zip(product)
            .map(|(m, p)| norm(&format!("{m} {p}"))),
    ]
    .into_iter()
    .flatten()
    .collect();
    phones.iter().any(|p| {
        serial.is_some_and(|s| p.usb_serial.as_deref() == Some(s)) || names.contains(&norm(&p.name))
    })
}

/// A cable, one session after another, until it breaks or the server
/// stops; while a paired phone is on it, the app hears so.
fn serve_cable<S: Read + Write>(s: &Arc<Shared>, stream: S, serial: Option<&str>) {
    let mut tap = Tap::new(stream);
    let mut on: Option<DeviceId> = None;
    let mut got = Vec::new();
    while let Some(left) = cable_session(s, &mut tap, serial, &mut on, got) {
        got = left;
    }
    if let Some(phone) = on {
        (s.events)(Event::Cable {
            phone,
            connected: false,
        });
    }
}

fn timed_out(e: &crate::Error) -> bool {
    matches!(e, crate::Error::Io(e)
        if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock))
}

/// The cable is gone (unplugged, or failing), not just quiet or confused.
fn cable_gone(e: &crate::Error) -> bool {
    matches!(e, crate::Error::Io(_)) && !timed_out(e)
}

/// One session by cable, from its hello (`got`: what was read of it
/// already): quietly nothing until Kyumus on the phone starts one and
/// proves who it is. `on` is the paired phone on the cable, once one is.
/// Unless the cable is gone: what was read of the next session.
fn cable_session<S: Read + Write>(
    s: &Arc<Shared>,
    tap: &mut Tap<S>,
    serial: Option<&str>,
    on: &mut Option<DeviceId>,
    got: Vec<u8>,
) -> Option<Vec<u8>> {
    if s.stop.load(Ordering::SeqCst) {
        return None;
    }
    if let Err(e) = cable::desktop_hello(tap, got) {
        return (!cable_gone(&e)).then(Vec::new);
    }
    let (mut stream, phone) = match tls::accept(&mut *tap, &s.identity) {
        Ok(x) => x,
        // A bad start: the phone says hello again.
        Err(e) => return (!cable_gone(&e)).then(Vec::new),
    };
    let paired = {
        let lib = s.lib.lock().unwrap_or_else(|e| e.into_inner());
        let paired = lib.is_paired(phone.as_str()).unwrap_or(false);
        if let (true, Some(serial)) = (paired, serial) {
            let _ = lib.set_phone_usb_serial(phone.as_str(), serial);
        }
        paired
    };
    if paired && on.as_ref() != Some(&phone) {
        (s.events)(Event::Cable {
            phone: phone.clone(),
            connected: true,
        });
        *on = Some(phone.clone());
    }
    match serve_phone(s, &mut stream, &phone) {
        Ok(left) => Some(left),
        Err(e) => {
            (s.events)(Event::Failed {
                phone: Some(phone),
                error: e.to_string(),
            });
            (!cable_gone(&e)).then(Vec::new)
        }
    }
}

/// The link under a session. A cable keeps what is read while a pong is
/// due: if it is a new session's hello instead, that isn't lost.
trait Link: Read + Write {
    fn keep_read(&mut self) {}
    fn kept_read(&mut self) -> Vec<u8> {
        Vec::new()
    }
}

impl Link for TcpStream {}

impl<S: Read + Write> Link for &mut Tap<S> {
    fn keep_read(&mut self) {
        Tap::keep(self);
    }

    fn kept_read(&mut self) -> Vec<u8> {
        Tap::take(self)
    }
}

/// Marks `phone` connected while alive.
struct Connected<'a> {
    s: &'a Shared,
    phone: DeviceId,
}

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        let mut phones = self.s.phones.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = phones.get_mut(&self.phone) {
            st.connections = st.connections.saturating_sub(1);
            if st.connections == 0 {
                phones.remove(&self.phone);
            }
        }
    }
}

/// Serves `phone`. Afterwards, what was read of a session that started
/// meanwhile (on a cable: see [`Link`]).
fn serve_phone<L: Link>(
    s: &Arc<Shared>,
    stream: &mut tls::ServerStream<L>,
    phone: &DeviceId,
) -> Result<Vec<u8>> {
    let generation = {
        let mut phones = s.phones.lock().unwrap_or_else(|e| e.into_inner());
        if phones.get(phone).is_some_and(|p| p.syncing) {
            return Err(wire::refuse(stream, "this phone is already syncing"));
        }
        let st = phones.entry(phone.clone()).or_default();
        st.syncing = true;
        st.connections += 1;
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
            Ok(Vec::new())
        }
        Served::Synced(summary) => {
            {
                let lib = s.lib.lock().unwrap_or_else(|e| e.into_inner());
                let _ = lib.mark_synced(phone.as_str());
                let _ = lib.set_phone_space(
                    phone.as_str(),
                    summary.free_bytes,
                    summary.waiting.albums,
                    summary.waiting.bytes,
                );
            }
            (s.events)(Event::Synced {
                phone: phone.clone(),
                summary,
            });
            wait(s, stream, phone, generation)
        }
    }
}

/// After a sync: if the phone asks to wait, ping it now and then, and tell
/// it when something changes for it. Afterwards, what was read of a new
/// session instead of a pong.
fn wait<L: Link>(
    s: &Arc<Shared>,
    stream: &mut tls::ServerStream<L>,
    phone: &DeviceId,
    seen: u64,
) -> Result<Vec<u8>> {
    match wire::receive(stream) {
        Ok(Message::Wait) => {}
        // It hung up: fine.
        _ => return Ok(Vec::new()),
    }
    (s.events)(Event::Waiting {
        phone: phone.clone(),
        waiting: true,
    });
    // Until something changes. A phone that goes away while waiting
    // (Kyumus closed, out of range) hasn't failed anything: its ping fails,
    // or goes unanswered, and that's all. Any answer but a pong (on a
    // cable, Kyumus on the phone starting over) ends the wait too.
    let mut left = Vec::new();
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
            let ping = Duration::from_millis(s.ping_ms.load(Ordering::SeqCst));
            let (guard, timeout) = s
                .changed
                .wait_timeout(phones, ping)
                .unwrap_or_else(|e| e.into_inner());
            phones = guard;
            if timeout.timed_out() {
                drop(phones);
                wire::send(stream, &Message::Ping)?;
                stream.sock.keep_read();
                let answer = wire::receive(stream);
                let read = stream.sock.kept_read();
                match answer {
                    Ok(Message::Pong) => {}
                    other => {
                        left = read;
                        return other.map(|_| ());
                    }
                }
                phones = s.phones.lock().unwrap_or_else(|e| e.into_inner());
            }
        }
    })();
    (s.events)(Event::Waiting {
        phone: phone.clone(),
        waiting: false,
    });
    Ok(left)
}

#[cfg(test)]
mod tests {
    use kyumus_library::{Copies, SyncPhone};

    use super::recognises;

    fn phone(name: &str, serial: Option<&str>) -> SyncPhone {
        SyncPhone {
            id: "p".into(),
            name: name.into(),
            paired_at: 0,
            last_sync_at: None,
            copies: Copies::Original,
            usb_serial: serial.map(Into::into),
            free_bytes: None,
            waiting_albums: 0,
            waiting_bytes: 0,
        }
    }

    #[test]
    fn recognises_phones_by_name_or_serial() {
        let honor = [phone("HONOR Magic8 Lite", None)];
        // The name Android gives it is the name it gives on USB.
        assert!(recognises(
            &honor,
            Some("X1"),
            Some("HONOR"),
            Some("HONOR Magic8 Lite")
        ));
        // Or the maker and model together.
        let pixel = [phone("Google Pixel 8", None)];
        assert!(recognises(&pixel, None, Some("Google"), Some("Pixel 8")));
        // Renamed, by the serial number from its last sync by cable.
        let renamed = [phone("My phone", Some("X1"))];
        assert!(recognises(
            &renamed,
            Some("X1"),
            Some("HONOR"),
            Some("HONOR Magic8 Lite")
        ));
        // Anything else is left alone.
        assert!(!recognises(
            &renamed,
            Some("X2"),
            Some("HONOR"),
            Some("HONOR Magic8 Lite")
        ));
        assert!(!recognises(
            &honor,
            None,
            Some("SMSL"),
            Some("SMSL USB AUDIO")
        ));
        assert!(!recognises(&[], Some("X1"), None, None));
    }
}
