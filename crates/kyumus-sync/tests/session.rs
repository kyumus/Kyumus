//! Whole syncs, both ends: a fake desktop library on one side, a real
//! phone sync folder (in a temporary directory) on the other.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use kyumus_sync::folder::{Folder, hash_file};
use kyumus_sync::merge::Merged;
use kyumus_sync::pairing::{PairingCode, PairingOffer};
use kyumus_sync::session::{self, Desktop, PhoneLibrary, PhoneSummary, ReadSeek, Served};
use kyumus_sync::wire::{EventKind, PhoneEvent, Playlist, SendFile};
use kyumus_sync::{DeviceId, Error, Identity, Result, tls};

struct FakeDesktop {
    dir: PathBuf,
    wanted: Vec<(SendFile, PathBuf)>,
    paired: HashSet<DeviceId>,
    events: Vec<PhoneEvent>,
    base: Vec<Playlist>,
    /// The playlists sent to the phone.
    playlists: Vec<Playlist>,
    /// Playlists the phone deleted: kept here, no longer sent.
    kept: Vec<Playlist>,
}

impl FakeDesktop {
    fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            wanted: Vec::new(),
            paired: HashSet::new(),
            events: Vec::new(),
            base: Vec::new(),
            playlists: Vec::new(),
            kept: Vec::new(),
        }
    }

    /// A file to send: made in the desktop's folder, listed at `path`.
    fn add(&mut self, id: &str, path: &str, data: &[u8]) {
        let src = self.dir.join(id);
        fs::write(&src, data).unwrap();
        self.wanted.push((
            SendFile {
                sync_id: id.into(),
                path: path.into(),
                size: data.len() as u64,
                hash: hash_file(&src).unwrap(),
            },
            src,
        ));
    }

    fn remove(&mut self, id: &str) {
        self.wanted.retain(|(f, _)| f.sync_id != id);
    }

    fn rename(&mut self, id: &str, path: &str) {
        for (f, _) in &mut self.wanted {
            if f.sync_id == id {
                f.path = path.into();
            }
        }
    }
}

impl Desktop for FakeDesktop {
    fn name(&self) -> String {
        "Desk".into()
    }

    fn is_paired(&self, phone: &DeviceId) -> bool {
        self.paired.contains(phone)
    }

    fn wanted(&mut self, _: &DeviceId) -> Result<Vec<SendFile>> {
        Ok(self.wanted.iter().map(|(f, _)| f.clone()).collect())
    }

    fn open(&mut self, _: &DeviceId, sync_id: &str) -> Result<Box<dyn ReadSeek>> {
        let (_, src) = self
            .wanted
            .iter()
            .find(|(f, _)| f.sync_id == sync_id)
            .ok_or_else(|| Error::Protocol("unknown".into()))?;
        Ok(Box::new(fs::File::open(src)?))
    }

    fn record_events(&mut self, _: &DeviceId, events: &[PhoneEvent]) -> Result<()> {
        for e in events {
            if !self.events.iter().any(|k| k.seq == e.seq) {
                self.events.push(e.clone());
            }
        }
        Ok(())
    }

    fn playlists(&mut self, _: &DeviceId) -> Result<(Vec<Playlist>, Vec<Playlist>)> {
        Ok((self.base.clone(), self.playlists.clone()))
    }

    fn store_playlists(&mut self, _: &DeviceId, m: &Merged) -> Result<()> {
        for p in &m.to_desktop {
            match self.playlists.iter_mut().find(|d| d.id == p.id) {
                Some(d) => *d = p.clone(),
                None => self.playlists.push(p.clone()),
            }
        }
        for id in &m.unsync {
            if let Some(i) = self.playlists.iter().position(|d| &d.id == id) {
                self.kept.push(self.playlists.remove(i));
            }
        }
        self.base = m.to_phone.clone();
        Ok(())
    }
}

#[derive(Default)]
struct FakePhone {
    events: Vec<PhoneEvent>,
    playlists: Vec<Playlist>,
}

impl FakePhone {
    fn event(&mut self, sync_id: &str, kind: EventKind) {
        let seq = self.events.last().map_or(0, |e| e.seq) + 1;
        self.events.push(PhoneEvent {
            seq,
            at: 1_000 + seq as i64,
            sync_id: sync_id.into(),
            kind,
        });
    }
}

impl PhoneLibrary for FakePhone {
    fn events(&mut self, _: &Folder) -> Result<Vec<PhoneEvent>> {
        Ok(self.events.clone())
    }

    fn events_acked(&mut self, seq: u64) -> Result<()> {
        self.events.retain(|e| e.seq > seq);
        Ok(())
    }

    fn playlists(&mut self, _: &Folder) -> Result<Vec<Playlist>> {
        Ok(self.playlists.clone())
    }

    fn set_playlists(&mut self, _: &Folder, p: &[Playlist]) -> Result<()> {
        self.playlists = p.to_vec();
        Ok(())
    }
}

/// A stream that breaks after `left` bytes are written, as a dropped
/// connection would.
struct Cut {
    inner: UnixStream,
    left: usize,
}

impl Read for Cut {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.inner.read(b)
    }
}

impl Write for Cut {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if b.len() > self.left {
            let _ = self.inner.shutdown(Shutdown::Both);
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.left -= b.len();
        self.inner.write(b)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn phone_id() -> DeviceId {
    "a".repeat(64).parse().unwrap()
}

/// One sync over a socket pair, the desktop breaking after `cut` bytes.
fn run(
    mut desktop: FakeDesktop,
    folder: &Path,
    phone: &mut FakePhone,
    cut: usize,
) -> (FakeDesktop, Result<Served>, Result<PhoneSummary>) {
    let (d, mut p) = UnixStream::pair().unwrap();
    let server = std::thread::spawn(move || {
        let mut d = Cut {
            inner: d,
            left: cut,
        };
        let r = session::serve(&mut d, &phone_id(), &mut desktop, None, 0);
        (desktop, r)
    });
    let mut f = Folder::open(folder).unwrap();
    let r = session::sync(&mut p, "Phone", &mut f, phone, None);
    drop(p);
    let (desktop, served) = server.join().unwrap();
    (desktop, served, r)
}

fn synced(s: Result<Served>) -> session::DesktopSummary {
    match s.unwrap() {
        Served::Synced(s) => s,
        other => panic!("{other:?}"),
    }
}

fn pl(id: &str, name: &str, e: &[&str]) -> Playlist {
    Playlist {
        id: id.into(),
        name: name.into(),
        entries: e.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn music(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

#[test]
fn syncs_then_follows_changes_both_ways() {
    let tmp = tempfile::tempdir().unwrap();
    let phone_dir = tmp.path().join("phone/Music/Kyumus");
    let src = tmp.path().join("desktop");
    fs::create_dir_all(&src).unwrap();
    let mut desk = FakeDesktop::new(&src);
    desk.paired.insert(phone_id());
    // Over a chunk, so it goes in pieces.
    desk.add("a", "Artist/Album/01 One.flac", &music(700_000, 1));
    desk.add("b", "Artist/Album/02 Two.flac", &music(1_000, 2));
    desk.playlists.push(pl("p1", "Mix", &["a", "b"]));
    let mut phone = FakePhone::default();

    // First sync: everything arrives.
    let (mut desk, served, got) = run(desk, &phone_dir, &mut phone, usize::MAX);
    let s = synced(served);
    let got = got.unwrap();
    assert_eq!((s.sent, s.bytes), (2, 701_000));
    assert_eq!(got.added.len(), 2);
    assert_eq!(
        fs::read(phone_dir.join("Artist/Album/01 One.flac")).unwrap(),
        music(700_000, 1)
    );
    assert_eq!(phone.playlists, [pl("p1", "Mix", &["a", "b"])]);

    // On the phone: plays and a favourite, a new playlist. On the desktop:
    // the album renamed, b no longer sent, c sent.
    phone.event("a", EventKind::Played);
    phone.event("b", EventKind::Favourite);
    phone.playlists.push(pl("p9", "Phone mix", &["a"]));
    desk.rename("a", "Artist/Album (Remaster)/01 One.flac");
    desk.remove("b");
    desk.add("c", "Other/Thing/01.flac", &music(10, 3));

    let (desk, served, got) = run(desk, &phone_dir, &mut phone, usize::MAX);
    let s = synced(served);
    let got = got.unwrap();
    assert_eq!((s.sent, s.moved, s.deleted, s.events), (1, 1, 1, 2));
    assert!(
        phone_dir
            .join("Artist/Album (Remaster)/01 One.flac")
            .exists()
    );
    assert!(
        !phone_dir.join("Artist/Album").exists(),
        "emptied folder pruned"
    );
    assert!(phone_dir.join("Other/Thing/01.flac").exists());
    assert!(got.removed.contains(&"Artist/Album/02 Two.flac".to_owned()));
    assert_eq!(desk.events.len(), 2);
    assert!(phone.events.is_empty(), "acknowledged");
    // b left the playlist with its file; the phone's playlist came across.
    assert_eq!(
        phone.playlists,
        [pl("p1", "Mix", &["a"]), pl("p9", "Phone mix", &["a"])]
    );
    assert!(desk.playlists.contains(&pl("p9", "Phone mix", &["a"])));

    // Nothing changed: nothing happens.
    let (desk, served, _) = run(desk, &phone_dir, &mut phone, usize::MAX);
    let s = synced(served);
    assert_eq!(
        (s.sent, s.moved, s.deleted, s.events, s.bytes),
        (0, 0, 0, 0, 0)
    );

    // The phone deletes p9: the desktop stops sending it but keeps it.
    phone.playlists.retain(|p| p.id != "p9");
    let (desk, served, _) = run(desk, &phone_dir, &mut phone, usize::MAX);
    synced(served);
    assert_eq!(desk.kept.len(), 1);
    assert_eq!(phone.playlists, [pl("p1", "Mix", &["a"])]);
}

#[test]
fn an_interrupted_file_resumes_where_it_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let phone_dir = tmp.path().join("phone");
    let src = tmp.path().join("desktop");
    fs::create_dir_all(&src).unwrap();
    let mut desk = FakeDesktop::new(&src);
    desk.paired.insert(phone_id());
    let data = music(2_000_000, 9);
    desk.add("big", "A/B/big.flac", &data);
    let mut phone = FakePhone::default();
    phone.event("big", EventKind::Played);

    // The connection drops part-way through the file.
    let (desk, served, got) = run(desk, &phone_dir, &mut phone, 900_000);
    assert!(served.is_err() && got.is_err());
    let had = Folder::open(&phone_dir).unwrap().partial();
    assert_eq!(had.len(), 1);
    assert!(had[0].received > 0 && had[0].received < 900_000);
    // The plan acknowledged the play before the files: kept, and forgotten.
    assert_eq!(desk.events.len(), 1);
    assert!(phone.events.is_empty());

    let (_, served, _) = run(desk, &phone_dir, &mut phone, usize::MAX);
    let s = synced(served);
    assert_eq!(s.sent, 1);
    assert_eq!(
        s.bytes,
        data.len() as u64 - had[0].received,
        "only the rest"
    );
    assert_eq!(fs::read(phone_dir.join("A/B/big.flac")).unwrap(), data);
    assert!(Folder::open(&phone_dir).unwrap().partial().is_empty());
}

#[test]
fn a_file_that_changed_after_listing_comes_next_time() {
    let tmp = tempfile::tempdir().unwrap();
    let phone_dir = tmp.path().join("phone");
    let src = tmp.path().join("desktop");
    fs::create_dir_all(&src).unwrap();
    let mut desk = FakeDesktop::new(&src);
    desk.paired.insert(phone_id());
    desk.add("a", "A/1.flac", b"original");
    // Retagged after it was hashed.
    fs::write(src.join("a"), b"retagged").unwrap();
    let mut phone = FakePhone::default();
    let (mut desk, served, got) = run(desk, &phone_dir, &mut phone, usize::MAX);
    assert_eq!(synced(served).failed, ["a"]);
    assert_eq!(got.unwrap().failed, ["a"]);
    assert!(!phone_dir.join("A/1.flac").exists());

    // Listed again, with its new hash, it arrives.
    desk.remove("a");
    desk.add("a", "A/1.flac", b"retagged");
    let (_, served, _) = run(desk, &phone_dir, &mut phone, usize::MAX);
    assert_eq!(synced(served).sent, 1);
    assert_eq!(fs::read(phone_dir.join("A/1.flac")).unwrap(), b"retagged");
}

#[test]
fn pairs_over_tls_then_syncs_and_refuses_strangers() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("desktop");
    fs::create_dir_all(&src).unwrap();
    let desktop_id = Identity::generate().unwrap();
    let phone = Identity::generate().unwrap();
    let stranger = Identity::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut offer = PairingOffer::new(desktop_id.id(), "Desk", vec![addr.to_string()], 0, 300);
    let uri = offer.code().to_uri();

    let mut desk = FakeDesktop::new(&src);
    desk.add("a", "A/1.flac", b"music");
    let d_ident = desktop_id.clone();
    let server = std::thread::spawn(move || {
        let mut results = Vec::new();
        for _ in 0..3 {
            let (sock, _) = listener.accept().unwrap();
            let (mut s, peer) = tls::accept(sock, &d_ident).unwrap();
            let r = session::serve(&mut s, &peer, &mut desk, Some(&mut offer), 10);
            if let Ok(Served::Paired { phone, .. }) = &r {
                desk.paired.insert(phone.clone());
            }
            results.push(r.map(|s| matches!(s, Served::Paired { .. })));
        }
        results
    });

    // Scan the code, pair.
    let code = PairingCode::parse(&uri).unwrap();
    let connect = |me: &Identity| {
        tls::connect(
            TcpStream::connect(&code.addrs[0]).unwrap(),
            me,
            &code.desktop,
        )
        .unwrap()
    };
    let mut c = connect(&phone);
    assert_eq!(
        session::pair(&mut c, &code, &phone.id(), "Phone").unwrap(),
        "Desk"
    );
    drop(c);

    // Then sync.
    let mut c = connect(&phone);
    let mut folder = Folder::open(&tmp.path().join("phone")).unwrap();
    let got = session::sync(
        &mut c,
        "Phone",
        &mut folder,
        &mut FakePhone::default(),
        None,
    )
    .unwrap();
    assert_eq!(got.added, ["A/1.flac"]);
    drop(c);

    // Someone else, even with the old code, is turned away.
    let mut c = connect(&stranger);
    let mut folder = Folder::open(&tmp.path().join("stranger")).unwrap();
    let refused = session::sync(
        &mut c,
        "Stranger",
        &mut folder,
        &mut FakePhone::default(),
        None,
    );
    assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
    drop(c);

    let results = server.join().unwrap();
    assert!(matches!(results[0], Ok(true)), "paired");
    assert!(matches!(results[1], Ok(false)), "synced");
    assert!(results[2].is_err());
}
