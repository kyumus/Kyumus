//! A Qobuz-style purchase zip goes into a library that already holds a CD
//! copy of the same album: matched, named by template, moved in, scanned as a
//! second copy, then undone.

use std::fs;
use std::io::Write;
use std::path::Path;

use kyumus_import::{
    FileKind, Mode, Naming, NamingSettings, Source, apply, plan, quality_suffix, undo,
};
use kyumus_library::{Library, Paths};
use lofty::config::WriteOptions;
use lofty::tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};

fn wav(path: &Path, rate: u32, bits: u16) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let block = 2 * bits / 8;
    let data_len = (rate / 20) * u32::from(block);
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
    b.extend_from_slice(&block.to_le_bytes());
    b.extend_from_slice(&bits.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    b.resize(b.len() + data_len as usize, 0);
    fs::write(path, b).unwrap();
}

fn track(path: &Path, rate: u32, bits: u16, title: &str, n: &str) {
    wav(path, rate, bits);
    let mut t = Tag::new(TagType::Id3v2);
    for (k, v) in [
        (ItemKey::AlbumTitle, "Out of Time"),
        (ItemKey::AlbumArtist, "R.E.M."),
        (ItemKey::TrackArtist, "R.E.M."),
        (ItemKey::TrackTitle, title),
        (ItemKey::TrackNumber, n),
        (ItemKey::RecordingDate, "1991"),
        (ItemKey::Label, "Warner Records"),
    ] {
        t.push(TagItem::new(k, ItemValue::Text(v.to_owned())));
    }
    t.save_to_path(path, WriteOptions::default()).unwrap();
}

fn zip_dir(dir: &Path, out: &Path) {
    let mut w = zip::ZipWriter::new(fs::File::create(out).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    let mut files: Vec<_> = walk(dir);
    files.sort();
    for p in files {
        let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
        w.start_file(rel, opts).unwrap();
        w.write_all(&fs::read(&p).unwrap()).unwrap();
    }
    w.finish().unwrap();
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            out.extend(walk(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}

#[test]
fn qobuz_zip_becomes_a_second_copy_then_undoes() {
    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("Music");
    // The CD copy already in the library.
    track(
        &music.join("R.E.M./Out of Time (1991)/01 - Radio Song.wav"),
        44_100,
        16,
        "Radio Song",
        "1",
    );
    let paths = Paths {
        db: tmp.path().join("data/library.db"),
        cache: tmp.path().join("cache"),
    };
    fs::create_dir_all(tmp.path().join("data")).unwrap();
    let mut lib = Library::open_at(&paths).unwrap();
    lib.add_root(&music).unwrap();
    lib.scan(&|_| {}).unwrap();
    let music = fs::canonicalize(&music).unwrap();

    // The purchase: a folder inside the zip, a cover and a booklet.
    let dl = tmp.path().join("dl/R.E.M. - Out Of Time");
    track(
        &dl.join("01. Radio Song.wav"),
        88_200,
        24,
        "Radio Song",
        "1",
    );
    track(
        &dl.join("02. Losing My Religion.wav"),
        88_200,
        24,
        "Losing My Religion",
        "2",
    );
    fs::write(dl.join("cover.jpg"), b"jpeg").unwrap();
    fs::write(dl.join("R.E.M. - Out Of Time.pdf"), b"%PDF").unwrap();
    let zip = tmp.path().join("Out Of Time.zip");
    zip_dir(&tmp.path().join("dl"), &zip);

    let staging = music.join(".kyumus-import");
    let src = Source::open(&zip, &staging, &|_, _| {}).unwrap();
    assert!(src.root.starts_with(&staging));
    let albums = src.albums(&lib).unwrap();
    assert_eq!(albums.len(), 1);
    let album = &albums[0];
    assert_eq!(album.tracks.len(), 2);
    assert!(album.existing.is_some(), "matched the CD copy");
    assert_eq!(album.booklets.len(), 1);

    // Keep both: the new copy's folder gets a quality suffix.
    let naming = Naming::new(&NamingSettings::default()).unwrap();
    let suffix = quality_suffix(album);
    assert_eq!(suffix, "[24-88.2]");
    let p = plan(album, &music, &naming, Some(&suffix));
    assert_eq!(
        p.album_dir,
        music.join("R.E.M./Out of Time (1991) [24-88.2]")
    );
    let names: Vec<String> = p
        .files
        .iter()
        .map(|f| {
            f.dst
                .strip_prefix(&p.album_dir)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        [
            "01 - Radio Song.wav",
            "02 - Losing My Religion.wav",
            "cover.jpg",
            "R.E.M. - Out Of Time.pdf"
        ]
    );
    assert_eq!(p.files[2].kind, FileKind::Cover);
    assert!(p.conflicts().is_empty());

    let journal = apply(&p, Mode::MoveUnpacked, "Out of Time", &[], &|_, _| {}).unwrap();
    src.discard();
    assert!(!staging.join(src.root.file_name().unwrap()).exists());
    for f in &p.files {
        assert!(f.dst.exists(), "{}", f.dst.display());
    }
    lib.scan(&|_| {}).unwrap();
    let id = album.existing.unwrap();
    let detail = lib.album(id).unwrap().unwrap();
    assert_eq!(detail.variants.len(), 2, "now two copies of one album");
    assert_eq!(
        detail.variants[0].quality.bit_depth,
        Some(24),
        "best copy first"
    );

    // Applying again would overwrite: refused.
    assert!(apply(&p, Mode::Copy, "again", &[], &|_, _| {}).is_err());

    // Undo: the imported files go (the zip still has them), the new folder
    // too, and nothing is put back into the discarded staging folder.
    let saved = journal.save(&tmp.path().join("journal")).unwrap();
    let journal = kyumus_import::Journal::load(&saved).unwrap();
    undo(&journal).unwrap();
    assert!(!p.album_dir.exists());
    assert!(
        music
            .join("R.E.M./Out of Time (1991)/01 - Radio Song.wav")
            .exists()
    );
    assert!(!src.root.exists(), "staging not recreated");
    assert!(zip.exists());
}

#[test]
fn folder_move_undoes_back_into_place() {
    let tmp = tempfile::tempdir().unwrap();
    let dl = tmp.path().join("dl/Some Album");
    track(&dl.join("01.wav"), 44_100, 16, "Radio Song", "1");
    fs::write(dl.join("notes.txt"), b"hi").unwrap();
    let music = tmp.path().join("Music");
    fs::create_dir_all(&music).unwrap();
    let paths = Paths {
        db: tmp.path().join("data/library.db"),
        cache: tmp.path().join("cache"),
    };
    fs::create_dir_all(tmp.path().join("data")).unwrap();
    let lib = Library::open_at(&paths).unwrap();
    let src = Source::open(&dl, &music.join(".kyumus-import"), &|_, _| {}).unwrap();
    let albums = src.albums(&lib).unwrap();
    let naming = Naming::new(&NamingSettings::default()).unwrap();
    let p = plan(&albums[0], &music, &naming, None);
    let j = apply(&p, Mode::Move, "x", &[], &|_, _| {}).unwrap();
    assert!(!dl.join("01.wav").exists());
    undo(&j).unwrap();
    assert!(dl.join("01.wav").exists());
    assert!(dl.join("notes.txt").exists());
    assert!(!music.join("R.E.M.").exists());
}

#[test]
fn tag_edits_record_old_values_and_undo() {
    use kyumus_import::tags::{self, Field};
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.wav");
    let b = tmp.path().join("b.wav");
    track(&a, 44_100, 16, "One", "1");
    track(&b, 44_100, 16, "Two", "2");
    let changes = vec![
        (
            a.clone(),
            vec![
                (
                    Field::Composer,
                    vec!["J. S. Bach".into(), "C. P. E. Bach".into()],
                ),
                (Field::Work, vec!["Goldberg Variations, BWV 988".into()]),
                (Field::Title, vec!["Aria".into()]),
            ],
        ),
        (b.clone(), vec![(Field::Label, vec!["Nonesuch".into()])]),
    ];
    let j = tags::write(&changes, "Tags", tmp.path()).unwrap();
    let va = tags::read(&a).unwrap();
    assert_eq!(va[&Field::Title], ["Aria"]);
    assert_eq!(va[&Field::Composer], ["J. S. Bach", "C. P. E. Bach"]);
    assert_eq!(va[&Field::Work], ["Goldberg Variations, BWV 988"]);
    assert_eq!(tags::read(&b).unwrap()[&Field::Label], ["Nonesuch"]);
    assert_eq!(
        kyumus_library::read_path(&b).label.as_deref(),
        Some("Nonesuch")
    );
    // The library sees the new values too.
    let t = kyumus_library::read_path(&a);
    assert_eq!(t.title, "Aria");

    let saved = j.save(&tmp.path().join("journal")).unwrap();
    undo(&kyumus_import::Journal::load(&saved).unwrap()).unwrap();
    let va = tags::read(&a).unwrap();
    assert_eq!(va[&Field::Title], ["One"]);
    assert!(!va.contains_key(&Field::Composer));
    assert_eq!(tags::read(&b).unwrap()[&Field::Label], ["Warner Records"]);
    assert_eq!(tags::split(Field::Genre, " Rock ;; Pop "), ["Rock", "Pop"]);
    assert_eq!(tags::split(Field::Title, "A; B"), ["A; B"]);
}

#[test]
fn cover_from_bytes_is_checked_saved_and_undone() {
    use kyumus_import::artwork;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Album");
    fs::create_dir_all(&dir).unwrap();
    let mut png = Vec::new();
    image::RgbImage::from_pixel(300, 300, image::Rgb([200, 30, 30]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    assert!(artwork::set_cover(&dir, b"not an image", "x").is_err());
    let mut tiny = Vec::new();
    image::RgbImage::new(10, 10)
        .write_to(
            &mut std::io::Cursor::new(&mut tiny),
            image::ImageFormat::Png,
        )
        .unwrap();
    assert!(artwork::set_cover(&dir, &tiny, "x").is_err(), "too small");
    let j = artwork::set_cover(&dir, &png, "Cover").unwrap();
    assert_eq!(fs::read(dir.join("cover.png")).unwrap(), png);
    assert!(!dir.join(".cover.kyumus-part").exists());
    undo(&j).unwrap();
    assert!(!dir.join("cover.png").exists());
}

#[test]
fn reorganise_renames_in_place_and_undoes() {
    let tmp = tempfile::tempdir().unwrap();
    let music = fs::canonicalize(tmp.path()).unwrap().join("Music");
    let old = music.join("misc/rem stuff");
    track(&old.join("track1.wav"), 44_100, 16, "Radio Song", "1");
    track(
        &old.join("track2.wav"),
        44_100,
        16,
        "Losing My Religion",
        "2",
    );
    fs::write(old.join("folder.jpg"), b"jpeg").unwrap();
    let paths = Paths {
        db: tmp.path().join("data/library.db"),
        cache: tmp.path().join("cache"),
    };
    fs::create_dir_all(tmp.path().join("data")).unwrap();
    let lib = Library::open_at(&paths).unwrap();
    let src = Source::open(&old, &music.join(".kyumus-import"), &|_, _| {}).unwrap();
    let album = &src.albums(&lib).unwrap()[0];
    let naming = Naming::new(&NamingSettings::default()).unwrap();
    let p = plan(album, &music, &naming, None).without_noops();
    let mut j = apply(&p, Mode::Move, "Rename", &[], &|_, _| {}).unwrap();
    kyumus_import::remove_emptied(&mut j, &music);
    let new = music.join("R.E.M./Out of Time (1991)");
    assert!(new.join("01 - Radio Song.wav").exists());
    assert!(new.join("cover.jpg").exists());
    assert!(!music.join("misc").exists(), "emptied folders removed");
    undo(&j).unwrap();
    assert!(old.join("track1.wav").exists());
    assert!(old.join("folder.jpg").exists());
    assert!(!music.join("R.E.M.").exists());

    // Already named right: nothing to do.
    let p2 = plan(album, &music, &naming, None);
    let again: Vec<_> = p2
        .files
        .iter()
        .map(|f| (f.dst.clone(), f.dst.clone(), f.kind))
        .collect();
    let noop = kyumus_import::Plan {
        album_dir: p2.album_dir.clone(),
        files: again
            .into_iter()
            .map(|(s, d, kind)| kyumus_import::FileOp {
                src: s,
                dst: d,
                kind,
            })
            .collect(),
    }
    .without_noops();
    assert!(noop.files.is_empty());
}
