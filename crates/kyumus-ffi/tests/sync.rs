//! The phone's sync, through the FFI, against a real desktop server on this machine.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kyumus_ffi::{CableLink, MusicLibrary, PhoneSync, SyncListener, SyncProgress};
use kyumus_library::{AlbumSort, Library, Progress, SyncItem};
use kyumus_sync::Identity;
use kyumus_sync::server::Server;
use lofty::config::WriteOptions;
use lofty::tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};

fn track(path: &Path, album: &str, artist: &str, title: &str, n: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (rate, channels, bits) = (44_100u32, 2u16, 16u16);
    let block = channels * bits / 8;
    // A little sound that differs per track, so their hashes do.
    let data: Vec<u8> = (0..rate / 20 * u32::from(block))
        .map(|i| (i as u8).wrapping_mul(n.as_bytes()[0]))
        .collect();
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
    b.extend_from_slice(&block.to_le_bytes());
    b.extend_from_slice(&bits.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    fs::write(path, b).unwrap();
    let mut t = Tag::new(TagType::Id3v2);
    for (k, v) in [
        (ItemKey::AlbumTitle, album),
        (ItemKey::TrackArtist, artist),
        (ItemKey::TrackTitle, title),
        (ItemKey::TrackNumber, n),
    ] {
        t.push(TagItem::new(k, ItemValue::Text(v.to_owned())));
    }
    t.save_to_path(path, WriteOptions::default()).unwrap();
}

fn quiet(_: Progress) {}

struct Count(Arc<Mutex<u64>>);

impl SyncListener for Count {
    fn progress(&self, p: SyncProgress) {
        *self.0.lock().unwrap() = p.bytes_done;
    }
}

#[test]
fn pairs_syncs_waits_and_syncs_again() {
    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("desktop/Music");
    track(&music.join("A/Album/01.wav"), "Album", "A", "One", "1");
    track(&music.join("B/Other/01.wav"), "Other", "B", "Two", "2");
    let mut desk = Library::open(
        &tmp.path().join("desktop/l.db"),
        &tmp.path().join("desktop/c"),
    )
    .unwrap();
    desk.add_root(&music).unwrap();
    desk.scan(&quiet).unwrap();
    let albums = desk.albums(AlbumSort::Title, 10, 0).unwrap();
    let id_of = |t: &str| albums.iter().find(|a| a.title == t).unwrap().id;
    let (album, other) = (id_of("Album"), id_of("Other"));
    let desk = Arc::new(Mutex::new(desk));
    let server = Server::start(
        desk.clone(),
        Identity::generate().unwrap(),
        "Desk",
        false,
        |_| {},
    )
    .unwrap();
    // The code's addresses are this machine's on the network; on a
    // machine without one, the loopback address stands in.
    let mut code = server.offer_pairing(300);
    code.addrs.push(format!("127.0.0.1:{}", server.port()));

    let phone_music = tmp.path().join("phone/Music");
    let folder = phone_music.join("Kyumus");
    let lib = MusicLibrary::open(
        tmp.path().join("phone/data").display().to_string(),
        tmp.path().join("phone/covers").display().to_string(),
    )
    .unwrap();
    fs::create_dir_all(&phone_music).unwrap();
    lib.add_folder(phone_music.display().to_string()).unwrap();
    let sync = PhoneSync::new(
        tmp.path().join("phone/state").display().to_string(),
        folder.display().to_string(),
        "Phone".into(),
    )
    .unwrap();
    assert!(sync.computer().is_none());
    assert!(!sync.is_pairing_code("https://example.com".into()));
    assert!(sync.is_pairing_code(code.to_uri()));
    let c = sync.pair(code.to_uri()).unwrap();
    assert_eq!(c.name, "Desk");
    assert_eq!(sync.computer().unwrap().id, c.id);
    let phone_id = Identity::load_or_create(&tmp.path().join("phone/state"))
        .unwrap()
        .id();

    desk.lock()
        .unwrap()
        .send_to_phone(phone_id.as_str(), &SyncItem::Album(album))
        .unwrap();
    let bytes = Arc::new(Mutex::new(0));
    let r = sync
        .sync(lib.clone(), u64::MAX, Box::new(Count(bytes.clone())))
        .unwrap();
    assert_eq!((r.added, r.removed, r.failed), (1, 0, 0));
    assert!(*bytes.lock().unwrap() > 0, "progress reported");
    lib.scan().unwrap();
    assert_eq!(lib.album_count().unwrap(), 1);

    // Waiting: something more is sent.
    let s2 = sync.clone();
    let waiter = std::thread::spawn(move || s2.wait_for_changes());
    while !server.is_connected(&phone_id) {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Connected but perhaps not yet waiting: a change now still reaches it.
    std::thread::sleep(Duration::from_millis(200));
    desk.lock()
        .unwrap()
        .send_to_phone(phone_id.as_str(), &SyncItem::Album(other))
        .unwrap();
    server.changed(Some(&phone_id));
    assert!(waiter.join().unwrap(), "told of the change");
    let r = sync
        .sync(lib.clone(), u64::MAX, Box::new(Count(bytes)))
        .unwrap();
    assert_eq!(r.added, 1);
    lib.scan().unwrap();
    assert_eq!(lib.album_count().unwrap(), 2);
    assert!(fs::metadata(folder.join("B/Other/01.wav")).is_ok());

    // A wait broken off returns.
    let s2 = sync.clone();
    let waiter = std::thread::spawn(move || s2.wait_for_changes());
    std::thread::sleep(Duration::from_millis(200));
    sync.cancel();
    assert!(!waiter.join().unwrap());

    sync.forget();
    assert!(sync.computer().is_none());
}

/// The phone's end of a cable, as Kotlin has it, over one end of a socket
/// pair. Reads come back in whatever pieces the socket gives.
#[cfg(unix)]
struct FakeCable {
    read: Mutex<std::os::unix::net::UnixStream>,
    write: Mutex<std::os::unix::net::UnixStream>,
}

#[cfg(unix)]
impl CableLink for FakeCable {
    fn read(&self, max: u32) -> Vec<u8> {
        use std::io::Read;
        let mut buf = vec![0; max as usize];
        let n = self.read.lock().unwrap().read(&mut buf).unwrap_or(0);
        buf.truncate(n);
        buf
    }

    fn write(&self, data: Vec<u8>) -> bool {
        use std::io::Write;
        self.write.lock().unwrap().write_all(&data).is_ok()
    }
}

/// By cable: a sync, a wait, and another sync on the same cable.
#[cfg(unix)]
#[test]
fn syncs_by_cable() {
    use std::os::unix::net::UnixStream;

    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("desktop/Music");
    track(&music.join("A/Album/01.wav"), "Album", "A", "One", "1");
    track(&music.join("B/Other/01.wav"), "Other", "B", "Two", "2");
    let mut desk = Library::open(
        &tmp.path().join("desktop/l.db"),
        &tmp.path().join("desktop/c"),
    )
    .unwrap();
    desk.add_root(&music).unwrap();
    desk.scan(&quiet).unwrap();
    let albums = desk.albums(AlbumSort::Title, 10, 0).unwrap();
    let id_of = |t: &str| albums.iter().find(|a| a.title == t).unwrap().id;
    let (album, other) = (id_of("Album"), id_of("Other"));
    let desk = Arc::new(Mutex::new(desk));
    let server = Arc::new(
        Server::start(
            desk.clone(),
            Identity::generate().unwrap(),
            "Desk",
            false,
            |_| {},
        )
        .unwrap(),
    );
    let mut code = server.offer_pairing(300);
    code.addrs.push(format!("127.0.0.1:{}", server.port()));

    let phone_music = tmp.path().join("phone/Music");
    let folder = phone_music.join("Kyumus");
    let lib = MusicLibrary::open(
        tmp.path().join("phone/data").display().to_string(),
        tmp.path().join("phone/covers").display().to_string(),
    )
    .unwrap();
    fs::create_dir_all(&phone_music).unwrap();
    lib.add_folder(phone_music.display().to_string()).unwrap();
    let state = tmp.path().join("phone/state").display().to_string();
    let net = PhoneSync::new(state.clone(), folder.display().to_string(), "Phone".into()).unwrap();
    net.pair(code.to_uri()).unwrap();
    let phone_id = Identity::load_or_create(&tmp.path().join("phone/state"))
        .unwrap()
        .id();
    desk.lock()
        .unwrap()
        .send_to_phone(phone_id.as_str(), &SyncItem::Album(album))
        .unwrap();

    // The cable has a PhoneSync of its own.
    let cable = PhoneSync::new(state, folder.display().to_string(), "Phone".into()).unwrap();
    assert!(cable.is_paired_computer(server.id().to_string()));
    assert!(!cable.is_paired_computer("someone else".into()));
    let (desk_end, phone_end) = UnixStream::pair().unwrap();
    let s = server.clone();
    std::thread::spawn(move || s.serve_cable(desk_end, Some("SERIAL")));
    let link = || -> Box<dyn CableLink> {
        Box::new(FakeCable {
            read: Mutex::new(phone_end.try_clone().unwrap()),
            write: Mutex::new(phone_end.try_clone().unwrap()),
        })
    };
    let bytes = Arc::new(Mutex::new(0));
    let r = cable
        .sync_by_cable(
            lib.clone(),
            u64::MAX,
            Box::new(Count(bytes.clone())),
            link(),
        )
        .unwrap();
    assert_eq!((r.added, r.removed, r.failed), (1, 0, 0));

    let c2 = cable.clone();
    let waiter = std::thread::spawn(move || c2.wait_for_changes());
    std::thread::sleep(Duration::from_millis(300));
    desk.lock()
        .unwrap()
        .send_to_phone(phone_id.as_str(), &SyncItem::Album(other))
        .unwrap();
    server.changed(Some(&phone_id));
    assert!(waiter.join().unwrap(), "told of the change");
    let r = cable
        .sync_by_cable(lib.clone(), u64::MAX, Box::new(Count(bytes)), link())
        .unwrap();
    assert_eq!(r.added, 1);
    lib.scan().unwrap();
    assert_eq!(lib.album_count().unwrap(), 2);
    assert_eq!(
        desk.lock().unwrap().phones().unwrap()[0]
            .usb_serial
            .as_deref(),
        Some("SERIAL")
    );

    // A favourite while waiting: a cable wait can't be broken off, so it
    // goes at the next ping instead of a pong.
    server.ping_every(Duration::from_millis(200));
    let c2 = cable.clone();
    let waiter = std::thread::spawn(move || c2.wait_for_changes());
    let arrived = fs::read_dir(folder.join("A"))
        .unwrap()
        .flat_map(|d| fs::read_dir(d.unwrap().path()).unwrap())
        .map(|f| f.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "wav"))
        .unwrap();
    lib.set_favourite(arrived.display().to_string(), true)
        .unwrap();
    cable.sync_again();
    assert!(waiter.join().unwrap(), "woken at the next ping");
    cable
        .sync_by_cable(
            lib.clone(),
            u64::MAX,
            Box::new(Count(Arc::default())),
            link(),
        )
        .unwrap();
    assert!(
        desk.lock()
            .unwrap()
            .is_favourite(&music.join("A/Album/01.wav"))
            .unwrap(),
        "the favourite came back by cable"
    );
}
