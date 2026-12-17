//! The desktop's server, on this machine: a phone pairs with the code it
//! shows, syncs, then waits and hears when something is sent to it.

#![cfg(feature = "server")]

use std::net::TcpStream;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kyumus_library::{AlbumSort, Library, Progress, SyncItem};
use kyumus_sync::folder::Folder;
use kyumus_sync::library::LibraryPhone;
use kyumus_sync::pairing::PairingCode;
use kyumus_sync::server::{Event, Server};
use kyumus_sync::{Error, Identity, session, tls};

mod common;
use common::track;

fn quiet(_: Progress) {}

#[test]
fn pairs_syncs_and_tells_a_waiting_phone() {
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

    let (tx, rx) = mpsc::channel();
    let server = Server::start(
        desk.clone(),
        Identity::load_or_create(&tmp.path().join("desktop/sync")).unwrap(),
        "Desk",
        false,
        move |e| {
            let _ = tx.send(e);
        },
    )
    .unwrap();
    let local = format!("127.0.0.1:{}", server.port());
    let connect = |me: &Identity, code: &PairingCode| {
        tls::connect(TcpStream::connect(&local).unwrap(), me, &code.desktop).unwrap()
    };

    // Pair, from the code the desktop shows.
    let phone = Identity::generate().unwrap();
    let code = PairingCode::parse(&server.offer_pairing(300).to_uri()).unwrap();
    let mut c = connect(&phone, &code);
    assert_eq!(
        session::pair(&mut c, &code, &phone.id(), "Phone").unwrap(),
        "Desk"
    );
    drop(c);
    let paired = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        matches!(paired, Event::Paired { ref name, .. } if name == "Phone"),
        "{paired:?}"
    );
    assert!(desk.lock().unwrap().is_paired(phone.id().as_str()).unwrap());

    // The code was good once.
    let mut c = connect(&Identity::generate().unwrap(), &code);
    let again = session::pair(&mut c, &code, &phone.id(), "Again");
    assert!(matches!(again, Err(Error::Refused(_))), "{again:?}");
    drop(c);

    // Send an album; sync; wait.
    desk.lock()
        .unwrap()
        .send_to_phone(phone.id().as_str(), &SyncItem::Album(album))
        .unwrap();
    let folder_dir = tmp.path().join("phone/Music/Kyumus");
    let mut phone_lib =
        Library::open(&tmp.path().join("phone/l.db"), &tmp.path().join("phone/c")).unwrap();
    let mut sync_once = |c: &mut _| {
        let mut f = Folder::open(&folder_dir).unwrap();
        let mut side = LibraryPhone::new(&mut phone_lib).unwrap();
        session::sync(c, "Phone", &mut f, &mut side, None).unwrap()
    };
    let mut c = connect(&phone, &code);
    assert_eq!(sync_once(&mut c).added, ["A/Album/01.wav"]);
    let waiter = std::thread::spawn(move || session::wait(&mut c).map(|()| c));
    // Until it's waiting, a change could be missed; the server says when.
    loop {
        if let Event::Waiting { waiting: true, .. } =
            rx.recv_timeout(Duration::from_secs(5)).unwrap()
        {
            break;
        }
    }
    assert!(server.is_connected(&phone.id()));
    desk.lock()
        .unwrap()
        .send_to_phone(phone.id().as_str(), &SyncItem::Album(other))
        .unwrap();
    server.changed(Some(&phone.id()));
    drop(waiter.join().unwrap().expect("told of the change"));

    let mut c = connect(&phone, &code);
    assert_eq!(sync_once(&mut c).added, ["B/Other/01.wav"]);
    drop(c);
    assert!(
        folder_dir.join("A/Album/01.wav").exists() && folder_dir.join("B/Other/01.wav").exists()
    );
    assert!(
        desk.lock().unwrap().phones().unwrap()[0]
            .last_sync_at
            .is_some()
    );
    drop(server);
}

/// Announcing and finding on the network needs multicast, which a CI
/// runner may not have: `cargo test --features server -- --ignored`.
#[test]
#[ignore]
fn found_on_the_network() {
    let id = Identity::generate().unwrap().id();
    let _a = kyumus_sync::network::Announcement::start(&id, "Desk & more", 40_001).unwrap();
    let found = kyumus_sync::network::find(&id, Duration::from_secs(5));
    assert!(found.iter().any(|a| a.port() == 40_001), "{found:?}");
}

/// By cable (here a socket pair, as the USB link is a byte stream too): the
/// phone syncs and waits, and its serial number is remembered. A sync on
/// the network meanwhile, ending, doesn't stop the cable hearing of changes.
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
    let phone = Identity::generate().unwrap();
    desk.add_phone(phone.id().as_str(), "Phone").unwrap();
    desk.send_to_phone(phone.id().as_str(), &SyncItem::Album(album))
        .unwrap();
    let desk = Arc::new(Mutex::new(desk));

    let (tx, rx) = mpsc::channel();
    let server = Server::start(
        desk.clone(),
        Identity::load_or_create(&tmp.path().join("desktop/sync")).unwrap(),
        "Desk",
        false,
        move |e| {
            let _ = tx.send(e);
        },
    )
    .unwrap();
    let folder_dir = tmp.path().join("phone/Music/Kyumus");
    let mut phone_lib =
        Library::open(&tmp.path().join("phone/l.db"), &tmp.path().join("phone/c")).unwrap();
    fn sync_with<S: std::io::Read + std::io::Write>(
        c: &mut S,
        dir: &std::path::Path,
        lib: &mut Library,
    ) -> Vec<String> {
        let mut f = Folder::open(dir).unwrap();
        let mut side = LibraryPhone::new(lib).unwrap();
        session::sync(c, "Phone", &mut f, &mut side, None)
            .unwrap()
            .added
    }
    let until = |want: &dyn Fn(&Event) -> bool| loop {
        let e = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        if want(&e) {
            break;
        }
    };

    // Threads of their own, not scoped: if the change isn't heard, the
    // test fails rather than waiting for them.
    let server = Arc::new(server);
    let (desk_end, phone_end) = UnixStream::pair().unwrap();
    let s = server.clone();
    std::thread::spawn(move || s.serve_cable(desk_end, Some("SERIAL-1")));
    let mut phone_end = phone_end;
    kyumus_sync::cable::phone_hello(&mut phone_end).unwrap();
    let mut cable = tls::connect(phone_end, &phone, &server.id()).unwrap();
    assert_eq!(
        sync_with(&mut cable, &folder_dir, &mut phone_lib),
        ["A/Album/01.wav"]
    );
    until(&|e| {
        matches!(
            e,
            Event::Cable {
                connected: true,
                ..
            }
        )
    });
    let (told, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = told.send(session::wait(&mut cable).is_ok());
    });
    until(&|e| matches!(e, Event::Waiting { waiting: true, .. }));

    // A sync on the network too, which ends.
    let local = format!("127.0.0.1:{}", server.port());
    let mut c = tls::connect(TcpStream::connect(&local).unwrap(), &phone, &server.id()).unwrap();
    assert!(sync_with(&mut c, &folder_dir, &mut phone_lib).is_empty());
    drop(c);
    until(&|e| matches!(e, Event::Synced { .. }));
    std::thread::sleep(Duration::from_millis(200));
    assert!(server.is_connected(&phone.id()));

    desk.lock()
        .unwrap()
        .send_to_phone(phone.id().as_str(), &SyncItem::Album(other))
        .unwrap();
    server.changed(Some(&phone.id()));
    assert!(
        heard.recv_timeout(Duration::from_secs(5)).unwrap(),
        "the cable heard"
    );
    assert_eq!(
        desk.lock().unwrap().phones().unwrap()[0]
            .usb_serial
            .as_deref(),
        Some("SERIAL-1")
    );
    drop(server);
}

/// Kyumus on the phone starting over while it waits on the cable: the
/// desktop, still in the old session, hears the new hello instead of a
/// pong, and the new session goes ahead.
#[cfg(unix)]
#[test]
fn a_phone_starting_over_on_the_cable() {
    use std::os::unix::net::UnixStream;

    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("desktop/Music");
    track(&music.join("A/Album/01.wav"), "Album", "A", "One", "1");
    let mut desk = Library::open(
        &tmp.path().join("desktop/l.db"),
        &tmp.path().join("desktop/c"),
    )
    .unwrap();
    desk.add_root(&music).unwrap();
    desk.scan(&quiet).unwrap();
    let album = desk.albums(AlbumSort::Title, 10, 0).unwrap()[0].id;
    let phone = Identity::generate().unwrap();
    desk.add_phone(phone.id().as_str(), "Phone").unwrap();
    let desk = Arc::new(Mutex::new(desk));
    let (tx, rx) = mpsc::channel();
    let server = Arc::new(
        Server::start(
            desk.clone(),
            Identity::load_or_create(&tmp.path().join("desktop/sync")).unwrap(),
            "Desk",
            false,
            move |e| {
                let _ = tx.send(e);
            },
        )
        .unwrap(),
    );
    server.ping_every(Duration::from_millis(100));
    let (desk_end, phone_end) = UnixStream::pair().unwrap();
    let s = server.clone();
    std::thread::spawn(move || s.serve_cable(desk_end, None));
    let folder_dir = tmp.path().join("phone/Music/Kyumus");
    let phone_lib =
        Library::open(&tmp.path().join("phone/l.db"), &tmp.path().join("phone/c")).unwrap();
    let desk_id = server.id();
    let (tx2, rx2) = mpsc::channel();
    // The phone's side, all on a thread of its own: if it hangs, the test
    // fails rather than waiting.
    std::thread::spawn(move || {
        let mut phone_lib = phone_lib;
        let mut sync_on = |raw: UnixStream| {
            let mut raw = raw;
            kyumus_sync::cable::phone_hello(&mut raw).unwrap();
            let mut c = tls::connect(raw, &phone, &desk_id).unwrap();
            let mut f = Folder::open(&folder_dir).unwrap();
            let mut side = LibraryPhone::new(&mut phone_lib).unwrap();
            let added = session::sync(&mut c, "Phone", &mut f, &mut side, None)
                .unwrap()
                .added;
            (c, added)
        };
        // The first Kyumus syncs, says it will wait, and is gone: its end
        // of the cable stays, unread for a while, pings piling up.
        let (mut c, added) = sync_on(phone_end.try_clone().unwrap());
        assert!(added.is_empty());
        kyumus_sync::wire::send(&mut c, &kyumus_sync::wire::Message::Wait).unwrap();
        std::mem::forget(c);
        std::thread::sleep(Duration::from_millis(300));
        // The second starts over on the same cable, and gets what was sent.
        desk.lock()
            .unwrap()
            .send_to_phone(phone.id().as_str(), &SyncItem::Album(album))
            .unwrap();
        let _ = tx2.send(sync_on(phone_end).1);
    });
    let added = rx2
        .recv_timeout(Duration::from_secs(10))
        .expect("the new session went ahead");
    assert_eq!(added, ["A/Album/01.wav"]);
    drop(rx);
}
