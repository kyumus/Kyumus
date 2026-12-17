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
