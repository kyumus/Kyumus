//! Library to library: a desktop library sends an album and a playlist to
//! a phone's, plays and a favourite come back, a playlist made on the
//! phone comes across, and unsending an album takes it off the phone.
//! Covers and lyrics files go with the music.

#![cfg(feature = "library")]

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kyumus_library::{Library, Progress, SyncItem};
use kyumus_sync::DeviceId;
use kyumus_sync::folder::Folder;
use kyumus_sync::library::{LibraryDesktop, LibraryPhone};
use kyumus_sync::manifest::RESERVE;
use kyumus_sync::session::{self, DesktopSummary, PhoneSummary, Served};
use kyumus_sync::wire::Waiting;

mod common;
use common::track;

fn quiet(_: Progress) {}

fn phone_id() -> DeviceId {
    "b".repeat(64).parse().unwrap()
}

fn sync(desktop: &Arc<Mutex<Library>>, phone: &mut Library, folder: &Path, phone_music: &Path) {
    sync_with(desktop, phone, folder, phone_music, None);
}

/// A sync with the phone saying how much room it has.
fn sync_with(
    desktop: &Arc<Mutex<Library>>,
    phone: &mut Library,
    folder: &Path,
    phone_music: &Path,
    free: Option<u64>,
) -> (DesktopSummary, PhoneSummary) {
    let (mut d, mut p) = UnixStream::pair().unwrap();
    let lib = desktop.clone();
    let server = std::thread::spawn(move || {
        let mut desk = LibraryDesktop::new(lib, "Desk");
        session::serve(&mut d, &phone_id(), &mut desk, None, 0)
    });
    let mut f = Folder::open(folder).unwrap();
    let ps = {
        let mut side = LibraryPhone::new(phone).unwrap();
        session::sync(&mut p, "Phone", &mut f, &mut side, free).unwrap()
    };
    drop(p);
    let Served::Synced(ds) = server.join().unwrap().unwrap() else {
        panic!("not a sync")
    };
    // The phone's library finds what arrived.
    phone.add_root(phone_music).unwrap();
    phone.scan(&quiet).unwrap();
    (ds, ps)
}

fn playlist_named(lib: &Library, name: &str) -> Option<i64> {
    lib.playlists()
        .unwrap()
        .into_iter()
        .find(|p| p.name == name)
        .map(|p| p.id)
}

#[test]
fn library_to_library() {
    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("desktop/Music");
    let one = music.join("Artist/Album/01.wav");
    let two = music.join("Artist/Album/02.wav");
    let other = music.join("Other/Thing/01.wav");
    track(&one, "Album", "Artist", "One", "1");
    track(&two, "Album", "Artist", "Two", "2");
    track(&other, "Thing", "Other", "Else", "3");
    fs::write(music.join("Artist/Album/Folder.JPG"), b"a cover").unwrap();
    fs::write(music.join("Artist/Album/01.lrc"), "[00:01.00]One").unwrap();

    let mut desk = Library::open(
        &tmp.path().join("desktop/l.db"),
        &tmp.path().join("desktop/c"),
    )
    .unwrap();
    desk.add_root(&music).unwrap();
    desk.scan(&quiet).unwrap();
    desk.add_phone(phone_id().as_str(), "Phone").unwrap();
    let album = desk
        .albums(kyumus_library::AlbumSort::Title, 10, 0)
        .unwrap()
        .into_iter()
        .find(|a| a.title == "Album")
        .unwrap()
        .id;
    desk.send_to_phone(phone_id().as_str(), &SyncItem::Album(album))
        .unwrap();
    let mix = desk.create_playlist("Mix", None).unwrap();
    desk.set_playlist_paths(mix, &[two.clone(), other.clone()])
        .unwrap();
    desk.send_to_phone(phone_id().as_str(), &SyncItem::Playlist(mix))
        .unwrap();
    let desk = Arc::new(Mutex::new(desk));

    let phone_music = tmp.path().join("phone/Music");
    let folder = phone_music.join("Kyumus");
    let mut phone =
        Library::open(&tmp.path().join("phone/l.db"), &tmp.path().join("phone/c")).unwrap();

    // First sync: the album and the playlist's tracks, and the playlist.
    sync(&desk, &mut phone, &folder, &phone_music);
    let p_one = folder.join("Artist/Album/01.wav");
    let p_two = folder.join("Artist/Album/02.wav");
    let p_other = folder.join("Other/Thing/01.wav");
    for p in [&p_one, &p_two, &p_other] {
        assert!(p.exists(), "{p:?}");
    }
    assert_eq!(fs::read(&p_two).unwrap(), fs::read(&two).unwrap());
    let p_cover = folder.join("Artist/Album/cover.jpg");
    let p_lyrics = folder.join("Artist/Album/01.lrc");
    assert_eq!(fs::read(&p_cover).unwrap(), b"a cover");
    assert_eq!(fs::read_to_string(&p_lyrics).unwrap(), "[00:01.00]One");
    assert!(!folder.join("Other/Thing/cover.jpg").exists());
    let ph_mix = playlist_named(&phone, "Mix").expect("the playlist arrived");
    assert_eq!(
        phone.playlist_paths(ph_mix).unwrap(),
        [p_two.clone(), p_other.clone()]
    );

    // On the phone: a play, a favourite, a playlist of its own.
    phone.record_play(&p_one).unwrap();
    phone.set_favourite(&p_two, true).unwrap();
    let mine = phone.create_playlist("On the bus", None).unwrap();
    phone
        .set_playlist_paths(mine, std::slice::from_ref(&p_one))
        .unwrap();
    sync(&desk, &mut phone, &folder, &phone_music);
    {
        let d = desk.lock().unwrap();
        let fav: Vec<PathBuf> = d
            .queue_tracks(&d.favourite_track_ids().unwrap())
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(fav, std::slice::from_ref(&two));
        let id_one = d
            .queue_tracks(&d.most_played_track_ids(5).unwrap())
            .unwrap();
        assert_eq!(id_one[0].path, one);
        let bus = playlist_named(&d, "On the bus").expect("came to the desktop");
        assert_eq!(d.playlist_paths(bus).unwrap(), std::slice::from_ref(&one));
    }
    assert!(phone.outbox().unwrap().is_empty(), "acknowledged");

    // Nothing changed: the same again, and nothing doubles.
    sync(&desk, &mut phone, &folder, &phone_music);
    assert_eq!(
        desk.lock().unwrap().most_played_track_ids(5).unwrap().len(),
        1
    );

    // A file changed since the last scan goes as it is now.
    let mut longer = fs::read(&two).unwrap();
    longer.extend_from_slice(&[0u8; 4096]);
    fs::write(&two, &longer).unwrap();
    sync(&desk, &mut phone, &folder, &phone_music);
    assert_eq!(fs::read(&p_two).unwrap(), longer);

    // The album is no longer sent; track two stays, through the playlist.
    desk.lock()
        .unwrap()
        .unsend(phone_id().as_str(), &SyncItem::Album(album))
        .unwrap();
    // But "On the bus" holds track one: it came from the phone and is sent
    // back, so take track one out of it on the desktop first.
    {
        let mut d = desk.lock().unwrap();
        let bus = playlist_named(&d, "On the bus").unwrap();
        d.set_playlist_paths(bus, &[]).unwrap();
    }
    sync(&desk, &mut phone, &folder, &phone_music);
    assert!(!p_one.exists() && !p_lyrics.exists(), "unsent");
    assert!(p_two.exists() && p_other.exists());
    assert!(p_cover.exists(), "track two is still there");
    let ph_bus = playlist_named(&phone, "On the bus").unwrap();
    assert!(phone.playlist_paths(ph_bus).unwrap().is_empty());
}

/// Removed on the phone to make room: gone at once, and not sent again,
/// while what else was sent stays. Then, with little room, an album waits.
#[test]
fn removed_on_the_phone_and_waiting_for_room() {
    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("desktop/Music");
    let one = music.join("Artist/Album/01.wav");
    track(&one, "Album", "Artist", "One", "1");
    track(
        &music.join("Artist/Album/02.wav"),
        "Album",
        "Artist",
        "Two",
        "2",
    );
    track(
        &music.join("Other/Thing/01.wav"),
        "Thing",
        "Other",
        "Else",
        "3",
    );
    track(
        &music.join("Third/Later/01.wav"),
        "Later",
        "Third",
        "Late",
        "4",
    );
    fs::write(music.join("Artist/Album/Folder.jpg"), b"a cover").unwrap();

    let mut desk = Library::open(
        &tmp.path().join("desktop/l.db"),
        &tmp.path().join("desktop/c"),
    )
    .unwrap();
    desk.add_root(&music).unwrap();
    desk.scan(&quiet).unwrap();
    desk.add_phone(phone_id().as_str(), "Phone").unwrap();
    let albums = desk
        .albums(kyumus_library::AlbumSort::Title, 10, 0)
        .unwrap();
    let id = |t: &str| albums.iter().find(|a| a.title == t).unwrap().id;
    for a in ["Album", "Thing"] {
        desk.send_to_phone(phone_id().as_str(), &SyncItem::Album(id(a)))
            .unwrap();
    }
    let desk = Arc::new(Mutex::new(desk));
    let phone_music = tmp.path().join("phone/Music");
    let folder = phone_music.join("Kyumus");
    let mut phone =
        Library::open(&tmp.path().join("phone/l.db"), &tmp.path().join("phone/c")).unwrap();
    sync(&desk, &mut phone, &folder, &phone_music);
    let p_one = folder.join("Artist/Album/01.wav");
    let p_cover = folder.join("Artist/Album/cover.jpg");
    assert!(p_one.exists() && p_cover.exists());

    // Removed on the phone (one track named: its album folder goes).
    let (gone, freed) = Folder::open(&folder)
        .unwrap()
        .remove(std::slice::from_ref(&p_one))
        .unwrap();
    assert_eq!(gone.len(), 3, "both tracks and the cover: {gone:?}");
    assert!(freed > 0);
    assert!(!p_one.exists() && !p_cover.exists());
    assert!(!folder.join("Artist").exists(), "empty folders go");
    assert_eq!(Folder::open(&folder).unwrap().removed().len(), 3);

    sync(&desk, &mut phone, &folder, &phone_music);
    assert!(!p_one.exists(), "not sent again");
    assert!(folder.join("Other/Thing/01.wav").exists());
    assert!(Folder::open(&folder).unwrap().removed().is_empty(), "heard");
    let entries = desk
        .lock()
        .unwrap()
        .sync_entries(phone_id().as_str())
        .unwrap();
    assert_eq!(entries.len(), 1, "only Thing is still sent");
    assert_eq!(entries[0].item, SyncItem::Album(id("Thing")));

    // No room for another album: it waits, and goes once there is.
    desk.lock()
        .unwrap()
        .send_to_phone(phone_id().as_str(), &SyncItem::Album(id("Later")))
        .unwrap();
    let (ds, ps) = sync_with(&desk, &mut phone, &folder, &phone_music, Some(RESERVE));
    let late = folder.join("Third/Later/01.wav");
    assert!(!late.exists());
    assert_eq!(ds.waiting.albums, 1);
    assert_eq!(ps.waiting, ds.waiting);
    assert_eq!(ds.free_bytes, Some(RESERVE));
    let (ds, _) = sync_with(&desk, &mut phone, &folder, &phone_music, Some(RESERVE * 2));
    assert!(late.exists());
    assert_eq!(ds.waiting, Waiting::default());
}
