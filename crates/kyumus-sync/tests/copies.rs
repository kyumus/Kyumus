//! Smaller copies: a phone set to "Smaller" keeps what it has while the
//! copies are made, then gets them in place of the originals; set back,
//! it gets the originals again.

#![cfg(feature = "library")]

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use kyumus_library::{Copies, Library, Progress, SyncItem};
use kyumus_sync::DeviceId;
use kyumus_sync::copies::{Converter, CopyMaker, Target};
use kyumus_sync::folder::Folder;
use kyumus_sync::library::{LibraryDesktop, LibraryPhone};
use kyumus_sync::session::{self, Served};

mod common;
use common::track;

fn quiet(_: Progress) {}

fn phone_id() -> DeviceId {
    "c".repeat(64).parse().unwrap()
}

/// Writes a made-up copy, once let go.
#[derive(Default)]
struct Fake {
    go: Mutex<bool>,
    cv: Condvar,
}

impl Fake {
    fn let_go(&self) {
        *self.go.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

impl Converter for Fake {
    fn convert(&self, src: &Path, target: Target, dst: &Path) -> Result<(), String> {
        let mut go = self.go.lock().unwrap();
        while !*go {
            go = self.cv.wait(go).unwrap();
        }
        let len = fs::metadata(src).map_err(|e| e.to_string())?.len();
        fs::write(dst, format!("{target:?} of {} ({len})", src.display()))
            .map_err(|e| e.to_string())
    }
}

fn sync(
    desktop: &Arc<Mutex<Library>>,
    copies: &Arc<CopyMaker>,
    phone: &mut Library,
    folder: &Path,
) {
    let (mut d, mut p) = UnixStream::pair().unwrap();
    let (lib, copies) = (desktop.clone(), copies.clone());
    let server = std::thread::spawn(move || {
        let mut desk = LibraryDesktop::new(lib, "Desk").with_copies(Some(copies));
        session::serve(&mut d, &phone_id(), &mut desk, None, 0)
    });
    let mut f = Folder::open(folder).unwrap();
    {
        let mut side = LibraryPhone::new(phone).unwrap();
        session::sync(&mut p, "Phone", &mut f, &mut side, None).unwrap();
    }
    drop(p);
    assert!(matches!(server.join().unwrap().unwrap(), Served::Synced(_)));
}

fn wait_for(copies: &CopyMaker) {
    let end = Instant::now() + Duration::from_secs(10);
    while copies.left() > 0 {
        assert!(Instant::now() < end, "copies made in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn smaller_copies_replace_the_originals() {
    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("desktop/Music");
    let one = music.join("Artist/Album/01.wav");
    let two = music.join("Artist/Album/02.wav");
    track(&one, "Album", "Artist", "One", "1");
    track(&two, "Album", "Artist", "Two", "2");
    fs::write(music.join("Artist/Album/01.lrc"), "[00:01.00]One").unwrap();
    let mut desk = Library::open(
        &tmp.path().join("desktop/l.db"),
        &tmp.path().join("desktop/c"),
    )
    .unwrap();
    desk.add_root(&music).unwrap();
    desk.scan(&quiet).unwrap();
    let phone = phone_id();
    desk.add_phone(phone.as_str(), "Phone").unwrap();
    let album = desk
        .albums(kyumus_library::AlbumSort::Title, 10, 0)
        .unwrap()[0]
        .id;
    desk.send_to_phone(phone.as_str(), &SyncItem::Album(album))
        .unwrap();
    let desk = Arc::new(Mutex::new(desk));
    let fake = Arc::new(Fake::default());
    let cache = tmp.path().join("desktop/copies");
    let copies = CopyMaker::new(&cache, desk.clone(), fake.clone());

    let folder = tmp.path().join("phone/Music/Kyumus");
    let mut ph =
        Library::open(&tmp.path().join("phone/l.db"), &tmp.path().join("phone/c")).unwrap();
    let at = |name: &str| folder.join("Artist/Album").join(name);

    // As they are.
    sync(&desk, &copies, &mut ph, &folder);
    assert_eq!(fs::read(at("01.wav")).unwrap(), fs::read(&one).unwrap());

    // Smaller: while the copies are made, the phone keeps the originals.
    desk.lock()
        .unwrap()
        .set_phone_copies(phone.as_str(), Copies::Smaller)
        .unwrap();
    sync(&desk, &copies, &mut ph, &folder);
    assert!(at("01.wav").exists() && at("02.wav").exists());
    assert!(at("01.lrc").exists());
    assert_eq!(copies.left(), 2);

    // Made: the copies replace them.
    fake.let_go();
    wait_for(&copies);
    sync(&desk, &copies, &mut ph, &folder);
    assert!(!at("01.wav").exists() && !at("02.wav").exists());
    let got = fs::read_to_string(at("01.opus")).unwrap();
    assert!(got.starts_with("Opus { kbps: 160 } of "), "{got}");
    assert!(at("02.opus").exists() && at("01.lrc").exists());
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 2);

    // An album of its own setting wins over the phone's.
    desk.lock()
        .unwrap()
        .set_entry_copies(
            phone.as_str(),
            &SyncItem::Album(album),
            Some(Copies::Original),
        )
        .unwrap();
    sync(&desk, &copies, &mut ph, &folder);
    assert!(at("01.wav").exists() && !at("01.opus").exists());
    assert_eq!(fs::read(at("02.wav")).unwrap(), fs::read(&two).unwrap());

    // The copies are no longer needed.
    copies.prune();
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
}
