//! Library to library: a desktop library sends an album and a playlist to
//! a phone's, plays and a favourite come back, a playlist made on the
//! phone comes across, and unsending an album takes it off the phone.

#![cfg(feature = "library")]

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kyumus_library::{Library, Progress, SyncItem};
use kyumus_sync::DeviceId;
use kyumus_sync::folder::Folder;
use kyumus_sync::library::{LibraryDesktop, LibraryPhone};
use kyumus_sync::session::{self, Served};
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

fn phone_id() -> DeviceId {
    "b".repeat(64).parse().unwrap()
}

fn sync(desktop: &Arc<Mutex<Library>>, phone: &mut Library, folder: &Path, phone_music: &Path) {
    let (mut d, mut p) = UnixStream::pair().unwrap();
    let lib = desktop.clone();
    let server = std::thread::spawn(move || {
        let mut desk = LibraryDesktop::new(lib, "Desk");
        session::serve(&mut d, &phone_id(), &mut desk, None, 0)
    });
    let mut f = Folder::open(folder).unwrap();
    {
        let mut side = LibraryPhone::new(phone).unwrap();
        session::sync(&mut p, "Phone", &mut f, &mut side, None).unwrap();
    }
    drop(p);
    assert!(matches!(server.join().unwrap().unwrap(), Served::Synced(_)));
    // The phone's library finds what arrived.
    phone.add_root(phone_music).unwrap();
    phone.scan(&quiet).unwrap();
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
    let ph_mix = playlist_named(&phone, "Mix").expect("the playlist arrived");
    assert_eq!(
        phone.playlist_paths(ph_mix).unwrap(),
        [p_two.clone(), p_other.clone()]
    );

    // On the phone: a play, a favourite, a playlist of its own.
    phone.record_play(&p_one).unwrap();
    phone.set_favourite(&p_two, true).unwrap();
    let mine = phone.create_playlist("On the bus", None).unwrap();
    phone.set_playlist_paths(mine, std::slice::from_ref(&p_one)).unwrap();
    sync(&desk, &mut phone, &folder, &phone_music);
    {
        let d = desk.lock().unwrap();
        let fav: Vec<PathBuf> = d
            .queue_tracks(&d.favourite_track_ids().unwrap())
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(fav, [two]);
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
    assert!(!p_one.exists(), "unsent");
    assert!(p_two.exists() && p_other.exists());
    let ph_bus = playlist_named(&phone, "On the bus").unwrap();
    assert!(phone.playlist_paths(ph_bus).unwrap().is_empty());
}
