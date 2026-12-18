//! End-to-end scanning over a small synthetic library of tagged WAV files.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use kyumus_library::{
    AlbumQuery, AlbumScope, AlbumSort, ArtistRole, FAVOURITES, FormatFilter, Library, Progress,
    SearchKind, SmartFormat, SmartRule, SmartSort, read_m3u, write_m3u,
};
use lofty::config::WriteOptions;
use lofty::tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};

fn wav(path: &Path, rate: u32, bits: u16) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let channels: u16 = 2;
    let frames = rate / 20; // 50 ms of silence
    let block = channels * bits / 8;
    let data_len = frames * u32::from(block);
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
    b.extend_from_slice(&block.to_le_bytes());
    b.extend_from_slice(&bits.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    b.resize(b.len() + data_len as usize, 0);
    fs::write(path, b).unwrap();
}

fn tag(path: &Path, items: &[(ItemKey, &str)]) {
    let mut t = Tag::new(TagType::Id3v2);
    for (k, v) in items {
        t.push(TagItem::new(*k, ItemValue::Text((*v).to_owned())));
    }
    t.save_to_path(path, WriteOptions::default()).unwrap();
}

fn track(path: &Path, rate: u32, bits: u16, album: &str, artist: &str, title: &str, n: &str) {
    wav(path, rate, bits);
    tag(
        path,
        &[
            (ItemKey::AlbumTitle, album),
            (ItemKey::TrackArtist, artist),
            (ItemKey::TrackTitle, title),
            (ItemKey::TrackNumber, n),
            (ItemKey::RecordingDate, "1991"),
        ],
    );
}

fn png(path: &Path) {
    image::RgbImage::from_pixel(64, 64, image::Rgb([200, 40, 40]))
        .save(path)
        .unwrap();
}

/// Push a file's mtime forward so the scanner sees it as changed even within
/// the same second.
fn touch_later(path: &Path) {
    let f = fs::File::options().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();
}

struct Fixture {
    _tmp: tempfile::TempDir,
    music: PathBuf,
    lib: Library,
}

fn quiet(_: Progress) {}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("Music");
    let m = |p: &str| music.join(p);

    // The same album twice: a CD rip and a hi-res purchase with a cover.
    track(
        &m("R.E.M./Out of Time/01 Radio Song.wav"),
        44_100,
        16,
        "Out of Time",
        "R.E.M.",
        "Radio Song",
        "1",
    );
    track(
        &m("R.E.M./Out of Time/02 Losing My Religion.wav"),
        44_100,
        16,
        "Out of Time",
        "R.E.M.",
        "Losing My Religion",
        "2",
    );
    let q = "Qobuz/R.E.M. - Out Of Time (1991) [24B-88.2kHz]";
    track(
        &m(&format!("{q}/01. Radio Song.wav")),
        88_200,
        24,
        "Out Of Time",
        "R.E.M.",
        "Radio Song",
        "1",
    );
    track(
        &m(&format!("{q}/02. Losing My Religion.wav")),
        88_200,
        24,
        "Out Of Time",
        "R.E.M.",
        "Losing My Religion",
        "2",
    );
    png(&m(&format!("{q}/cover.png")));

    // A compilation with no album artist tag.
    track(
        &m("Compilations/Testifyin'/01.wav"),
        44_100,
        16,
        "Testifyin'",
        "Otis Redding",
        "Respect",
        "1",
    );
    track(
        &m("Compilations/Testifyin'/02.wav"),
        44_100,
        16,
        "Testifyin'",
        "Aretha Franklin",
        "Think",
        "2",
    );

    // Disc subfolders.
    track(
        &m("10cc/Essential/Disc 1/01.wav"),
        44_100,
        16,
        "Essential",
        "10cc",
        "I'm Not in Love",
        "1",
    );
    track(
        &m("10cc/Essential/Disc 2/01.wav"),
        44_100,
        16,
        "Essential",
        "10cc",
        "Dreadlock Holiday",
        "1",
    );

    // An empty file, as left behind by an interrupted copy.
    fs::write(m("10cc/Essential/Disc 2/02 broken.wav"), b"").unwrap();

    // No tags at all.
    wav(
        &m("Untagged/Someone - Something (2000) [16B-44.1kHz]/track.wav"),
        44_100,
        16,
    );

    let lib = Library::open(&tmp.path().join("db/library.db"), &tmp.path().join("cache")).unwrap();
    lib.add_root(&music).unwrap();
    Fixture {
        _tmp: tmp,
        music,
        lib,
    }
}

fn album_id(lib: &Library, title: &str) -> Option<i64> {
    lib.albums(AlbumSort::Title, 100, 0)
        .unwrap()
        .into_iter()
        .find(|a| a.title.eq_ignore_ascii_case(title))
        .map(|a| a.id)
}

#[test]
fn groups_albums_variants_and_compilations() {
    let mut f = fixture();
    let report = f.lib.scan(&quiet).unwrap();
    assert_eq!(report.files, 9);
    assert_eq!(report.added, 9);
    assert!(report.tag_errors.is_empty(), "{:?}", report.tag_errors);
    assert_eq!(
        report.empty_files.len(),
        1,
        "0-byte files are reported, not indexed"
    );

    let stats = f.lib.stats().unwrap();
    assert_eq!(stats.tracks, 9);
    assert_eq!(
        stats.albums, 4,
        "Out of Time, Testifyin', Essential, untagged"
    );
    assert_eq!(
        stats.variants, 5,
        "Out of Time has a CD and a hi-res variant"
    );
    assert_eq!(stats.compilations, 1);
    assert_eq!(stats.hi_res_albums, 1);

    let oot = f
        .lib
        .album(album_id(&f.lib, "Out of Time").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(oot.summary.artist, "R.E.M.");
    assert_eq!(oot.summary.year, Some(1991));
    assert_eq!(oot.variants.len(), 2);
    assert_eq!(
        oot.variants[0].quality.to_string(),
        "WAV 24/88.2",
        "best variant first"
    );
    assert_eq!(oot.variants[0].tracks.len(), 2);
    assert!(
        oot.summary.art.is_some(),
        "cover.png from the hi-res folder"
    );

    let comp = f
        .lib
        .album(album_id(&f.lib, "Testifyin'").unwrap())
        .unwrap()
        .unwrap();
    assert!(comp.summary.is_compilation);
    assert_eq!(comp.summary.artist, "Various Artists");

    let ess = f
        .lib
        .album(album_id(&f.lib, "Essential").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(ess.variants.len(), 1);
    let discs: Vec<_> = ess.variants[0].tracks.iter().map(|t| t.disc).collect();
    assert_eq!(
        discs,
        vec![Some(1), Some(2)],
        "disc numbers from folder names"
    );

    let untagged = f
        .lib
        .album(album_id(&f.lib, "Something").expect("folder name as title"))
        .unwrap()
        .unwrap();
    assert_eq!(untagged.summary.artist, "Someone");
}

#[test]
fn rescans_only_what_changed() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let oot = album_id(&f.lib, "Out of Time").unwrap();

    let again = f.lib.scan(&quiet).unwrap();
    assert!(!again.changed());
    assert_eq!(again.read, 0, "nothing re-read when nothing changed");

    // Retag one track: only its folder is re-read, and IDs survive.
    let p = f.music.join("R.E.M./Out of Time/01 Radio Song.wav");
    tag(
        &p,
        &[
            (ItemKey::AlbumTitle, "Out of Time"),
            (ItemKey::TrackArtist, "R.E.M."),
            (ItemKey::TrackTitle, "Radio Song (Remastered)"),
            (ItemKey::TrackNumber, "1"),
        ],
    );
    touch_later(&p);
    let r = f.lib.scan(&quiet).unwrap();
    assert_eq!((r.updated, r.read), (1, 2));
    assert_eq!(
        album_id(&f.lib, "Out of Time"),
        Some(oot),
        "album id is stable"
    );

    // Remove one disc: the album stays with one track.
    fs::remove_dir_all(f.music.join("10cc/Essential/Disc 2")).unwrap();
    let r = f.lib.scan(&quiet).unwrap();
    assert_eq!(r.removed, 1);
    let ess = f
        .lib
        .album(album_id(&f.lib, "Essential").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(ess.summary.tracks, 1);

    // Remove a whole album: it and its now-unused artists are gone.
    fs::remove_dir_all(f.music.join("Compilations")).unwrap();
    f.lib.scan(&quiet).unwrap();
    assert!(album_id(&f.lib, "Testifyin'").is_none());
    assert!(f.lib.search("aretha", 5).unwrap().is_empty());
}

#[test]
fn notices_new_cover_art_without_audio_changes() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let ess = album_id(&f.lib, "Essential").unwrap();
    assert!(f.lib.album(ess).unwrap().unwrap().summary.art.is_none());

    png(&f.music.join("10cc/Essential/folder.png"));
    let r = f.lib.scan(&quiet).unwrap();
    assert!(!r.changed());
    assert_eq!(r.art_updated, 1);
    let art = f.lib.album(ess).unwrap().unwrap().summary.art.unwrap();
    assert!(f.lib.art_cache().path(&art.hash, 256).exists());
    assert_eq!(art.palette.accent().map(|c| c[0] > 150), Some(true));
}

#[test]
fn scoped_scan_matches_full_scan() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let new = f.music.join("10cc/Essential/Disc 2/03.wav");
    track(
        &new,
        44_100,
        16,
        "Essential",
        "10cc",
        "Art for Art's Sake",
        "2",
    );
    let r = f
        .lib
        .scan_paths(&[f.music.join("10cc/Essential/Disc 2")], &quiet)
        .unwrap();
    assert_eq!((r.added, r.read), (1, 2));
    let ess = f
        .lib
        .album(album_id(&f.lib, "Essential").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(ess.summary.tracks, 3);
}

#[test]
fn searches_by_prefix_across_kinds() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let hits = f.lib.search("out tim", 5).unwrap();
    assert!(
        hits.iter()
            .any(|h| h.kind == SearchKind::Album && h.label.eq_ignore_ascii_case("out of time"))
    );
    let hits = f.lib.search("losing relig", 5).unwrap();
    let tracks: Vec<_> = hits
        .iter()
        .filter(|h| h.kind == SearchKind::Track)
        .collect();
    assert_eq!(
        tracks.len(),
        1,
        "one hit even though two variants hold the track"
    );
    let hits = f.lib.search("otis", 5).unwrap();
    assert!(
        hits.iter()
            .any(|h| h.kind == SearchKind::Artist && h.label == "Otis Redding")
    );
}

#[test]
fn changing_aliases_regroups_everything_once() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    assert!(!f.lib.scan(&quiet).unwrap().regrouped);

    let before = f.lib.stats().unwrap();
    f.lib
        .set_various_artists_aliases(["various artists", "compilation"]);
    let r = f.lib.scan(&quiet).unwrap();
    assert!(r.regrouped);
    assert_eq!(r.read, 9, "every folder is re-read");
    let after = f.lib.stats().unwrap();
    assert_eq!(
        (after.albums, after.variants, after.tracks),
        (before.albums, before.variants, before.tracks)
    );

    assert!(!f.lib.scan(&quiet).unwrap().regrouped, "only once");
}

#[test]
fn removing_a_root_removes_its_music() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let root = fs::canonicalize(&f.music).unwrap();
    assert!(f.lib.remove_root(&root).unwrap());
    assert_eq!(f.lib.stats().unwrap().tracks, 0);
}

#[test]
fn browse_queries() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let list = |filter, scope| {
        f.lib
            .album_list(&AlbumQuery {
                sort: AlbumSort::Title,
                filter,
                scope,
            })
            .unwrap()
    };

    let all = list(FormatFilter::All, AlbumScope::All);
    assert_eq!(all.len(), 4);
    let hires = list(FormatFilter::HiRes, AlbumScope::All);
    assert_eq!(hires.len(), 1);
    assert_eq!(hires[0].title.to_lowercase(), "out of time");
    assert_eq!(hires[0].tracks, 2, "counted from the best copy");
    assert_eq!(hires[0].variants, 2);
    assert_eq!(list(FormatFilter::Cd, AlbumScope::All).len(), 3);
    assert!(list(FormatFilter::Lossy, AlbumScope::All).is_empty());

    let artists = f.lib.artists(ArtistRole::AlbumArtist).unwrap();
    let rem = artists.iter().find(|a| a.name == "R.E.M.").unwrap();
    assert_eq!(rem.albums, 1);
    assert!(rem.art.is_some(), "newest album cover");
    assert_eq!(list(FormatFilter::All, AlbumScope::Artist(rem.id)).len(), 1);

    // Otis Redding only appears on the compilation.
    let otis = f
        .lib
        .search("otis", 5)
        .unwrap()
        .into_iter()
        .find(|h| h.kind == SearchKind::Artist)
        .unwrap();
    assert_eq!(otis.detail, "appears on 1");
    let info = f.lib.artist(otis.id).unwrap().unwrap();
    assert_eq!((info.albums, info.appears_on), (0, 1));
    assert_eq!(
        list(FormatFilter::All, AlbumScope::AppearsOn(otis.id)).len(),
        1
    );

    // One row per track of each album's best copy, in album order.
    let tracks = f.lib.track_list(0, None).unwrap();
    assert_eq!(tracks.len(), 7, "the CD copy of Out of Time is skipped");
    let page = f.lib.track_list(2, Some(3)).unwrap();
    assert_eq!(
        page.iter().map(|t| t.id).collect::<Vec<_>>(),
        tracks[2..5].iter().map(|t| t.id).collect::<Vec<_>>()
    );
    let losing = tracks
        .iter()
        .find(|t| t.title == "Losing My Religion")
        .unwrap();

    // Queue details come back in the order asked, skipping unknown IDs.
    let ids = [tracks[4].id, 999_999, tracks[0].id];
    let q = f.lib.queue_tracks(&ids).unwrap();
    assert_eq!(
        q.iter().map(|t| t.id).collect::<Vec<_>>(),
        [tracks[4].id, tracks[0].id]
    );
    assert_eq!(q[0].title, tracks[4].title);
    assert!(q[0].path.is_absolute());
    assert_eq!(losing.quality.bit_depth, Some(24));
    assert_eq!(f.lib.album_of_track(losing.id).unwrap(), Some(hires[0].id));
}

#[test]
fn playlists_and_smart_rules() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let id = album_id(&f.lib, "Out of Time").unwrap();
    let detail = f.lib.album(id).unwrap().unwrap();
    // Best copy first: the hi-res one.
    let hi: Vec<i64> = detail.variants[0].tracks.iter().map(|t| t.id).collect();
    let cd: Vec<i64> = detail.variants[1].tracks.iter().map(|t| t.id).collect();

    let pl = f.lib.create_playlist("Mix", None).unwrap();
    assert_eq!(
        f.lib.add_to_playlist(pl, &[hi[1], cd[0], 999_999]).unwrap(),
        2
    );
    f.lib.add_to_playlist(pl, &[hi[1]]).unwrap(); // duplicates allowed
    f.lib.move_in_playlist(pl, 2, 0).unwrap();
    f.lib.remove_from_playlist(pl, &[1]).unwrap();
    let d = f.lib.playlist(pl).unwrap().unwrap();
    let titles: Vec<&str> = d
        .items
        .iter()
        .map(|i| i.track.as_ref().unwrap().title.as_str())
        .collect();
    assert_eq!(titles, ["Losing My Religion", "Radio Song"]);
    assert_eq!(d.track_ids(), [hi[1], cd[0]]);

    // A missing file keeps its place but isn't playable.
    let gone = d.items[1].path.clone();
    let moved = gone.with_file_name("moved.wav");
    fs::rename(&gone, &moved).unwrap();
    f.lib.scan(&quiet).unwrap();
    let d = f.lib.playlist(pl).unwrap().unwrap();
    assert_eq!(d.items.len(), 2);
    assert!(d.items[1].track.is_none());
    // Relinking (as a Kyumus rename does) restores it.
    assert_eq!(f.lib.relink(&[(gone, moved.clone())]).unwrap(), 1);
    let d = f.lib.playlist(pl).unwrap().unwrap();
    assert_eq!(d.items[1].track.as_ref().unwrap().title, "Radio Song");

    // M3U round trip, relative to the file's folder.
    let m3u = f.music.join("Mix.m3u8");
    write_m3u(&m3u, &d.items).unwrap();
    let text = fs::read_to_string(&m3u).unwrap();
    assert!(text.starts_with("#EXTM3U\n#EXTINF:"), "{text}");
    assert!(!text.contains(&*f.music.to_string_lossy()), "{text}");
    let back = read_m3u(&m3u).unwrap();
    assert_eq!(back.name, "Mix");
    assert_eq!(
        back.paths,
        d.items.iter().map(|i| i.path.clone()).collect::<Vec<_>>()
    );

    // Smart: hi-res only lists the purchase's tracks, once per album.
    let rule = SmartRule {
        format: SmartFormat::HiRes,
        sort: SmartSort::Album,
        ..Default::default()
    };
    assert_eq!(f.lib.smart_track_ids(&rule).unwrap(), hi);
    let cd_rule = SmartRule {
        format: SmartFormat::Cd,
        artist: Some("aretha".into()),
        ..Default::default()
    };
    let think = f.lib.smart_track_ids(&cd_rule).unwrap();
    assert_eq!(think.len(), 1);
    let all = SmartRule {
        added_within_days: Some(36_500),
        limit: Some(3),
        ..Default::default()
    };
    assert_eq!(f.lib.smart_track_ids(&all).unwrap().len(), 3);
    let smart = f.lib.create_playlist("Hi-Res", Some(&rule)).unwrap();
    let list = f.lib.playlists().unwrap();
    let s = list.iter().find(|p| p.id == smart).unwrap();
    assert!(s.smart);
    assert_eq!(s.count, 2);
    f.lib.delete_playlist(pl).unwrap();
    assert!(f.lib.playlist(pl).unwrap().is_none());
    assert!(f.lib.playlist_paths(pl).unwrap().is_empty());
}

fn set_mtime_tree(dir: &Path, when: SystemTime) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            set_mtime_tree(&p, when);
        } else {
            fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
    }
}

fn newest_title(lib: &Library) -> String {
    lib.albums(AlbumSort::RecentlyAdded, 1, 0).unwrap()[0]
        .title
        .to_lowercase()
}

#[test]
fn a_new_copy_of_an_album_counts_as_recently_added() {
    let mut f = fixture();
    let now = SystemTime::now();
    // Out of Time has been here a year, as a CD rip only.
    let hires = f.music.join("Qobuz");
    let aside = f.music.parent().unwrap().join("aside");
    fs::rename(&hires, &aside).unwrap();
    set_mtime_tree(
        &f.music.join("R.E.M."),
        now - Duration::from_secs(365 * 86_400),
    );
    f.lib.scan(&quiet).unwrap();
    assert_ne!(newest_title(&f.lib), "out of time");

    // A hi-res copy arrives: the album is now the most recently added.
    fs::rename(&aside, &hires).unwrap();
    set_mtime_tree(&hires, now + Duration::from_secs(60));
    f.lib.scan(&quiet).unwrap();
    assert_eq!(newest_title(&f.lib), "out of time");

    // Editing a tag in an existing copy doesn't move that album up.
    let p = f.music.join("10cc/Essential/Disc 1/01.wav");
    tag(
        &p,
        &[
            (ItemKey::AlbumTitle, "Essential"),
            (ItemKey::TrackArtist, "10cc"),
            (ItemKey::TrackTitle, "I'm Not in Love (Edit)"),
            (ItemKey::TrackNumber, "1"),
        ],
    );
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(now + Duration::from_secs(120))
        .unwrap();
    f.lib.scan(&quiet).unwrap();
    assert_eq!(newest_title(&f.lib), "out of time");
}

#[test]
fn tracks_missing_a_disc_number_sort_with_disc_one() {
    let mut f = fixture();
    let dir = f.music.join("Pink Floyd/The Final Cut");
    // As some rippers leave it: only a few tracks carry "disc 1 of 2".
    for n in 1..=5u32 {
        let p = dir.join(format!("{n:02}.wav"));
        wav(&p, 44_100, 16);
        let title = format!("Song {n}");
        let num = n.to_string();
        let mut items = vec![
            (ItemKey::AlbumTitle, "The Final Cut"),
            (ItemKey::TrackArtist, "Pink Floyd"),
            (ItemKey::TrackTitle, title.as_str()),
            (ItemKey::TrackNumber, num.as_str()),
        ];
        if n % 2 == 1 {
            items.push((ItemKey::DiscNumber, "1"));
            items.push((ItemKey::DiscTotal, "2"));
        }
        tag(&p, &items);
    }
    f.lib.scan(&quiet).unwrap();
    let album = f
        .lib
        .album(album_id(&f.lib, "The Final Cut").unwrap())
        .unwrap()
        .unwrap();
    let order: Vec<Option<u32>> = album.variants[0].tracks.iter().map(|t| t.track).collect();
    assert_eq!(order, [Some(1), Some(2), Some(3), Some(4), Some(5)]);
}

#[test]
fn personal_tags_follow_albums_through_edits_and_moves() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let rem = album_id(&f.lib, "Out of Time").unwrap();
    let tagged = |lib: &Library, album: i64| -> Vec<String> {
        lib.album_user_tags(album)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    let scoped = |lib: &Library, tag: i64| -> Vec<String> {
        lib.album_list(&AlbumQuery {
            scope: AlbumScope::UserTag(tag),
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .map(|a| a.title)
        .collect()
    };

    // Names are tidied, and match without case.
    let shop = f.lib.user_tag("  Rough   Trade ").unwrap();
    assert_eq!(shop.name, "Rough Trade");
    assert_eq!(f.lib.user_tag("rough trade").unwrap(), shop);
    assert!(f.lib.user_tag("   ").is_err());

    // Tagging an album tags both of its copies.
    f.lib.tag_album(rem, shop.id).unwrap();
    assert_eq!(tagged(&f.lib, rem), ["Rough Trade"]);
    assert_eq!(scoped(&f.lib, shop.id), ["Out of Time"]);
    let place = f.lib.user_tag("Glasgow").unwrap();
    let list = f.lib.user_tags().unwrap();
    let count = |name: &str| list.iter().find(|t| t.name == name).unwrap().albums;
    assert_eq!((count("Rough Trade"), count("Glasgow")), (1, 0));
    assert_eq!(f.lib.stats().unwrap().user_tags, 2);

    // Retitling the album gives it a new identity; the tag stays with it.
    let cd = f.music.join("R.E.M./Out of Time");
    let hires = f
        .music
        .join("Qobuz/R.E.M. - Out Of Time (1991) [24B-88.2kHz]");
    for (dir, file, rate, bits, title, n) in [
        (&cd, "01 Radio Song.wav", 44_100, 16, "Radio Song", "1"),
        (
            &cd,
            "02 Losing My Religion.wav",
            44_100,
            16,
            "Losing My Religion",
            "2",
        ),
        (&hires, "01. Radio Song.wav", 88_200, 24, "Radio Song", "1"),
        (
            &hires,
            "02. Losing My Religion.wav",
            88_200,
            24,
            "Losing My Religion",
            "2",
        ),
    ] {
        let p = dir.join(file);
        track(&p, rate, bits, "Out of Time (Deluxe)", "R.E.M.", title, n);
        touch_later(&p);
    }
    f.lib.scan(&quiet).unwrap();
    assert_eq!(album_id(&f.lib, "Out of Time"), None);
    let deluxe = album_id(&f.lib, "Out of Time (Deluxe)").unwrap();
    assert_ne!(deluxe, rem);
    assert_eq!(tagged(&f.lib, deluxe), ["Rough Trade"]);

    // Renaming a tag to another's name merges them.
    f.lib
        .tag_album(album_id(&f.lib, "Testifyin'").unwrap(), place.id)
        .unwrap();
    let merged = f.lib.rename_user_tag(place.id, "ROUGH TRADE").unwrap();
    assert_eq!(merged.id, shop.id);
    assert_eq!(f.lib.user_tags().unwrap().len(), 1);
    assert_eq!(scoped(&f.lib, shop.id).len(), 2);

    // Kyumus moves a folder: the tag follows it.
    let from = f.music.join("Compilations/Testifyin'");
    let to = f.music.join("Compilations/Testifyin' (1999)");
    fs::rename(&from, &to).unwrap();
    let moves: Vec<(PathBuf, PathBuf)> = ["01.wav", "02.wav"]
        .iter()
        .map(|n| (from.join(n), to.join(n)))
        .collect();
    f.lib.relink(&moves).unwrap();
    f.lib.scan(&quiet).unwrap();
    let comp = album_id(&f.lib, "Testifyin'").unwrap();
    assert_eq!(tagged(&f.lib, comp), ["ROUGH TRADE"]);

    // A multi-disc album, its files in disc folders, moves too.
    let essential = album_id(&f.lib, "Essential").unwrap();
    f.lib.tag_album(essential, shop.id).unwrap();
    let from = f.music.join("10cc/Essential");
    let to = f.music.join("10cc/The Essential 10cc");
    fs::rename(&from, &to).unwrap();
    let moves: Vec<(PathBuf, PathBuf)> = ["Disc 1/01.wav", "Disc 2/01.wav"]
        .iter()
        .map(|n| (from.join(n), to.join(n)))
        .collect();
    f.lib.relink(&moves).unwrap();
    f.lib.scan(&quiet).unwrap();
    let essential = album_id(&f.lib, "Essential").unwrap();
    assert_eq!(tagged(&f.lib, essential), ["ROUGH TRADE"]);

    // Moved outside Kyumus, with no relink: the next scan finds it by its
    // music. A tag on a folder that goes away entirely is kept for it.
    let from = f.music.join("10cc/The Essential 10cc");
    let to = f.music.join("Elsewhere/Essential");
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::rename(&from, &to).unwrap();
    f.lib.scan(&quiet).unwrap();
    let essential = album_id(&f.lib, "Essential").unwrap();
    assert_eq!(tagged(&f.lib, essential), ["ROUGH TRADE"]);
    let away = f.music.parent().unwrap().join("away");
    fs::rename(&to, &away).unwrap();
    f.lib.scan(&quiet).unwrap();
    assert_eq!(album_id(&f.lib, "Essential"), None);
    fs::rename(&away, &to).unwrap();
    f.lib.scan(&quiet).unwrap();
    let essential = album_id(&f.lib, "Essential").unwrap();
    assert_eq!(tagged(&f.lib, essential), ["ROUGH TRADE"]);

    // Untag one album; delete the tag entirely.
    f.lib.untag_album(comp, shop.id).unwrap();
    assert!(tagged(&f.lib, comp).is_empty());
    f.lib.delete_user_tag(shop.id).unwrap();
    assert!(tagged(&f.lib, deluxe).is_empty());
    assert!(f.lib.user_tags().unwrap().is_empty());
}

#[test]
fn personal_tags_are_not_guessed_between_identical_copies() {
    let mut f = fixture();
    // The fixture's tones are all the same length: keep only one album of
    // two tracks, so it's the only one with its fingerprint.
    fs::remove_dir_all(f.music.join("R.E.M.")).unwrap();
    fs::remove_dir_all(f.music.join("10cc")).unwrap();
    f.lib.scan(&quiet).unwrap();
    let tag = f.lib.user_tag("Mine").unwrap();
    let comp = album_id(&f.lib, "Testifyin'").unwrap();
    f.lib.tag_album(comp, tag.id).unwrap();

    // The tagged folder moves, and an identical copy appears beside it:
    // either could be the one that moved, so neither gets the tag.
    let from = f.music.join("Compilations/Testifyin'");
    for to in ["Moved/Testifyin'", "Copy/Testifyin'"] {
        let to = f.music.join(to);
        fs::create_dir_all(&to).unwrap();
        for n in ["01.wav", "02.wav"] {
            fs::copy(from.join(n), to.join(n)).unwrap();
        }
    }
    fs::remove_dir_all(&from).unwrap();
    f.lib.scan(&quiet).unwrap();
    let list = f.lib.user_tags().unwrap();
    assert_eq!(list[0].albums, 0);

    // Once the copy is gone, the one left is clearly the moved folder.
    fs::remove_dir_all(f.music.join("Copy")).unwrap();
    f.lib.scan(&quiet).unwrap();
    let list = f.lib.user_tags().unwrap();
    assert_eq!(list[0].albums, 1);
}

#[test]
fn imported_folders_can_be_tagged_before_they_are_indexed() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let dir = f.music.join("New/Album");
    f.lib
        .tag_dirs(
            std::slice::from_ref(&dir),
            &["Fopp, Glasgow".into(), "  fopp,  GLASGOW ".into()],
        )
        .unwrap();
    let from = f.music.join("Compilations/Testifyin'");
    fs::create_dir_all(f.music.join("New")).unwrap();
    fs::rename(&from, &dir).unwrap();
    f.lib.scan(&quiet).unwrap();
    let id = album_id(&f.lib, "Testifyin'").unwrap();
    let tags: Vec<String> = f
        .lib
        .album_user_tags(id)
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(tags, ["Fopp, Glasgow"]);
}

#[test]
fn plays_and_favourites() {
    let mut f = fixture();
    f.lib.scan(&quiet).unwrap();
    let id = album_id(&f.lib, "Out of Time").unwrap();
    let hi = f.lib.album(id).unwrap().unwrap().variants[0].tracks.clone();
    let (radio, losing) = (&hi[0], &hi[1]);

    // Plays: Losing My Religion twice, Radio Song once (and later).
    f.lib.add_play(&losing.path, 100, "").unwrap();
    f.lib.add_play(&losing.path, 200, "phone").unwrap();
    f.lib.add_play(&radio.path, 300, "").unwrap();
    assert_eq!(
        f.lib.most_played_track_ids(10).unwrap(),
        [losing.id, radio.id]
    );
    assert_eq!(
        f.lib.recently_played_track_ids(10).unwrap(),
        [radio.id, losing.id]
    );
    let counts = f.lib.play_counts(&[radio.id, losing.id]).unwrap();
    assert_eq!((counts[&radio.id], counts[&losing.id]), (1, 2));
    // The played album sorts first.
    assert_eq!(f.lib.albums(AlbumSort::MostPlayed, 1, 0).unwrap()[0].id, id);
    // Recently played albums: the latest first, each once.
    let other = album_id(&f.lib, "Essential").unwrap();
    let auto = f.lib.album(other).unwrap().unwrap().variants[0].tracks[0].clone();
    f.lib.add_play(&auto.path, 250, "").unwrap();
    let recent: Vec<i64> = f
        .lib
        .recently_played_albums(10)
        .unwrap()
        .iter()
        .map(|a| a.id)
        .collect();
    assert_eq!(recent, [id, other]);
    assert_eq!(f.lib.recently_played_albums(1).unwrap().len(), 1);

    // Smart rules on plays and favourites.
    let twice = SmartRule {
        min_plays: Some(2),
        ..Default::default()
    };
    assert_eq!(f.lib.smart_track_ids(&twice).unwrap(), [losing.id]);
    let most = SmartRule {
        sort: SmartSort::MostPlayed,
        limit: Some(2),
        ..Default::default()
    };
    assert_eq!(f.lib.smart_track_ids(&most).unwrap(), [losing.id, radio.id]);
    f.lib.set_favourite(&radio.path, true).unwrap();
    let favs = SmartRule {
        favourites: true,
        ..Default::default()
    };
    assert_eq!(f.lib.smart_track_ids(&favs).unwrap(), [radio.id]);

    // Favourites as a playlist; taking one out unmarks it.
    let d = f.lib.playlist(FAVOURITES).unwrap().unwrap();
    assert_eq!(d.track_ids(), [radio.id]);
    f.lib.move_in_playlist(FAVOURITES, 0, 1).unwrap();
    f.lib.remove_from_playlist(FAVOURITES, &[0]).unwrap();
    assert!(!f.lib.is_favourite(&radio.path).unwrap());
    assert!(
        f.lib
            .playlist(FAVOURITES)
            .unwrap()
            .unwrap()
            .items
            .is_empty()
    );

    // A move Kyumus makes carries plays and favourites with the file.
    f.lib.set_favourite(&losing.path, true).unwrap();
    let moved = losing.path.with_file_name("moved.wav");
    fs::rename(&losing.path, &moved).unwrap();
    f.lib
        .relink(&[(losing.path.clone(), moved.clone())])
        .unwrap();
    f.lib.scan(&quiet).unwrap();
    assert!(f.lib.is_favourite(&moved).unwrap());
    let new_id = f.lib.favourite_track_ids().unwrap()[0];
    assert_eq!(f.lib.play_counts(&[new_id]).unwrap()[&new_id], 2);
}
