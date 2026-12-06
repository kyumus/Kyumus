//! Tag editing through lofty. Only the fields being changed are touched, and
//! their old values are recorded in the [`Journal`](crate::Journal) first, so
//! any edit (including written ReplayGain values) can be undone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt;
use lofty::tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};
use serde::{Deserialize, Serialize};

use crate::apply::{Done, Journal};
use crate::{Error, Result};

/// The fields the editor offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Composer,
    Conductor,
    /// Ensembles and soloists.
    Performer,
    Work,
    Movement,
    MovementNumber,
    Genre,
    Date,
    TrackNumber,
    TrackTotal,
    DiscNumber,
    DiscTotal,
    Label,
    Comment,
    CatalogNumber,
    Barcode,
    ReleaseCountry,
    /// When the album first came out, for reissues.
    OriginalDate,
    /// "CD", "Vinyl", …
    Media,
    Producer,
    Engineer,
    Mixer,
    Arranger,
    Lyricist,
    Isrc,
    Copyright,
    TrackGain,
    TrackPeak,
    AlbumGain,
    AlbumPeak,
}

impl Field {
    /// Shown in the album-wide part of the editor.
    pub const ALBUM: &[Field] = &[
        Field::Album,
        Field::AlbumArtist,
        Field::Date,
        Field::Genre,
        Field::Label,
        Field::CatalogNumber,
        Field::Barcode,
        Field::ReleaseCountry,
        Field::OriginalDate,
        Field::Media,
        Field::Composer,
        Field::Conductor,
        Field::Performer,
        Field::Producer,
        Field::Engineer,
        Field::Mixer,
        Field::Copyright,
        Field::Work,
        Field::DiscTotal,
    ];
    /// Shown for each track.
    pub const TRACK: &[Field] = &[
        Field::Title,
        Field::Artist,
        Field::TrackNumber,
        Field::DiscNumber,
        Field::Composer,
        Field::Work,
        Field::Movement,
        Field::MovementNumber,
        Field::Lyricist,
        Field::Arranger,
        Field::Isrc,
        Field::Comment,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "Title",
            Field::Artist => "Artist",
            Field::Album => "Album",
            Field::AlbumArtist => "Album Artist",
            Field::Composer => "Composer",
            Field::Conductor => "Conductor",
            Field::Performer => "Performers",
            Field::Work => "Work",
            Field::Movement => "Movement",
            Field::MovementNumber => "Movement Number",
            Field::Genre => "Genre",
            Field::Date => "Date",
            Field::TrackNumber => "Track Number",
            Field::TrackTotal => "Track Total",
            Field::DiscNumber => "Disc Number",
            Field::DiscTotal => "Disc Total",
            Field::Label => "Label",
            Field::Comment => "Comment",
            Field::CatalogNumber => "Catalogue Number",
            Field::Barcode => "Barcode",
            Field::ReleaseCountry => "Release Country",
            Field::OriginalDate => "Original Date",
            Field::Media => "Media",
            Field::Producer => "Producer",
            Field::Engineer => "Engineer",
            Field::Mixer => "Mixed By",
            Field::Arranger => "Arranger",
            Field::Lyricist => "Lyricist",
            Field::Isrc => "ISRC",
            Field::Copyright => "Copyright",
            Field::TrackGain => "Track Gain",
            Field::TrackPeak => "Track Peak",
            Field::AlbumGain => "Album Gain",
            Field::AlbumPeak => "Album Peak",
        }
    }

    fn key(self, tag: TagType) -> ItemKey {
        match self {
            // ID3v2 has no label frame; TPUB is what taggers use.
            Field::Label if tag == TagType::Id3v2 => ItemKey::Publisher,
            Field::Title => ItemKey::TrackTitle,
            Field::Artist => ItemKey::TrackArtist,
            Field::Album => ItemKey::AlbumTitle,
            Field::AlbumArtist => ItemKey::AlbumArtist,
            Field::Composer => ItemKey::Composer,
            Field::Conductor => ItemKey::Conductor,
            Field::Performer => ItemKey::Performer,
            Field::Work => ItemKey::Work,
            Field::Movement => ItemKey::Movement,
            Field::MovementNumber => ItemKey::MovementNumber,
            Field::Genre => ItemKey::Genre,
            Field::Date => ItemKey::RecordingDate,
            Field::TrackNumber => ItemKey::TrackNumber,
            Field::TrackTotal => ItemKey::TrackTotal,
            Field::DiscNumber => ItemKey::DiscNumber,
            Field::DiscTotal => ItemKey::DiscTotal,
            Field::Label => ItemKey::Label,
            Field::Comment => ItemKey::Comment,
            Field::CatalogNumber => ItemKey::CatalogNumber,
            Field::Barcode => ItemKey::Barcode,
            Field::ReleaseCountry => ItemKey::ReleaseCountry,
            Field::OriginalDate => ItemKey::OriginalReleaseDate,
            Field::Media => ItemKey::OriginalMediaType,
            Field::Producer => ItemKey::Producer,
            Field::Engineer => ItemKey::Engineer,
            Field::Mixer => ItemKey::MixEngineer,
            Field::Arranger => ItemKey::Arranger,
            Field::Lyricist => ItemKey::Lyricist,
            Field::Isrc => ItemKey::Isrc,
            Field::Copyright => ItemKey::CopyrightMessage,
            Field::TrackGain => ItemKey::ReplayGainTrackGain,
            Field::TrackPeak => ItemKey::ReplayGainTrackPeak,
            Field::AlbumGain => ItemKey::ReplayGainAlbumGain,
            Field::AlbumPeak => ItemKey::ReplayGainAlbumPeak,
        }
    }

    /// Fields that can hold several values (entered separated by "; ").
    pub fn multi(self) -> bool {
        matches!(
            self,
            Field::Artist
                | Field::AlbumArtist
                | Field::Composer
                | Field::Conductor
                | Field::Performer
                | Field::Genre
                | Field::Label
                | Field::CatalogNumber
                | Field::Producer
                | Field::Engineer
                | Field::Mixer
                | Field::Arranger
                | Field::Lyricist
        )
    }
}

/// A field's values as shown in one text box.
pub fn join(values: &[String]) -> String {
    values.join("; ")
}

/// Text from the editor back into values.
pub fn split(field: Field, text: &str) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    if field.multi() {
        text.split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        vec![text.to_owned()]
    }
}

pub type Values = BTreeMap<Field, Vec<String>>;

/// Fields to set in one file (an empty list removes the field).
pub type FileChanges = (PathBuf, Vec<(Field, Vec<String>)>);

fn primary(path: &Path) -> Result<lofty::file::TaggedFile> {
    lofty::read_from_path(path).map_err(|e| Error::Tags(path.to_owned(), e.to_string()))
}

fn values_of(tag: &Tag, field: Field) -> Vec<String> {
    tag.get_strings(field.key(tag.tag_type()))
        .flat_map(|s| s.split('\0'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Every editable field's current values in `path`'s main tag.
pub fn read(path: &Path) -> Result<Values> {
    let file = primary(path)?;
    let mut out = Values::new();
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        for f in Field::TRACK.iter().chain(Field::ALBUM).chain(&[
            Field::TrackTotal,
            Field::TrackGain,
            Field::TrackPeak,
            Field::AlbumGain,
            Field::AlbumPeak,
        ]) {
            let v = values_of(tag, *f);
            if !v.is_empty() {
                out.insert(*f, v);
            }
        }
    }
    Ok(out)
}

/// Release details for the album page, as (label, value) pairs in a fixed
/// order: label, catalogue number, barcode, dates, edition, credits and
/// studios. Read from one track; empty when the file has none.
pub fn release_details(path: &Path) -> Vec<(String, String)> {
    // (Vorbis key, label). Keys ending in "_AT" (studios) and other
    // credits written by the CD ripper are added after these.
    const KNOWN: &[(&str, &str)] = &[
        ("LABEL", "Label"),
        ("ORGANIZATION", "Label"),
        ("CATALOGNUMBER", "Catalogue number"),
        ("BARCODE", "Barcode"),
        ("RELEASECOUNTRY", "Country"),
        ("DATE", "Release date"),
        ("ORIGINALDATE", "First released"),
        ("MEDIA", "Format"),
        ("EDITION", "Edition"),
        ("PACKAGING", "Packaging"),
        ("RELEASETYPE", "Type"),
        ("RELEASESTATUS", "Status"),
        ("PRODUCER", "Producer"),
        ("ENGINEER", "Engineer"),
        ("MIXER", "Mixed by"),
        ("MASTERING", "Mastered by"),
        ("COPYRIGHT", "Copyright"),
        ("ASIN", "ASIN"),
    ];
    const CREDITS: &[(&str, &str)] = &[
        ("EDITOR", "Edited by"),
        ("REMASTER", "Remastered by"),
        ("LINER_NOTES", "Liner notes"),
        ("DESIGN", "Design"),
        ("ARTWORK", "Artwork"),
        ("PHOTOGRAPHY", "Photography"),
        ("ART_DIRECTION", "Art direction"),
        ("GRAPHIC_DESIGN", "Graphic design"),
        ("ILLUSTRATION", "Illustration"),
        ("PROGRAMMING", "Programming"),
        ("MUSICBRAINZ_DISCID", "MusicBrainz disc ID"),
    ];
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |label: &str, value: &str| {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        match out.iter_mut().find(|(l, _)| l == label) {
            Some((_, v)) if v.split("; ").any(|x| x == value) => {}
            Some((_, v)) => {
                v.push_str("; ");
                v.push_str(value);
            }
            None => out.push((label.to_owned(), value.to_owned())),
        }
    };
    let flac = std::fs::File::open(path).ok().and_then(|mut f| {
        use lofty::config::ParseOptions;
        use lofty::file::AudioFile;
        lofty::flac::FlacFile::read_from(&mut f, ParseOptions::new()).ok()
    });
    if let Some(vc) = flac.as_ref().and_then(|f| f.vorbis_comments()) {
        let items: Vec<(String, &str)> = vc.items().map(|(k, v)| (k.to_uppercase(), v)).collect();
        for (key, label) in KNOWN {
            for (_, v) in items.iter().filter(|(k, _)| k == key) {
                add(label, v);
            }
        }
        // Studios: "RECORDED_AT" → "Recorded at".
        for (k, v) in &items {
            if let Some(what) = k.strip_suffix("_AT")
                && !what.is_empty()
                && what.chars().all(|c| c.is_ascii_uppercase() || c == '_')
            {
                let mut label = what.to_lowercase().replace('_', " ");
                label[..1].make_ascii_uppercase();
                add(&format!("{label} at"), v);
            }
        }
        for (key, label) in CREDITS {
            for (_, v) in items.iter().filter(|(k, _)| k == key) {
                add(label, v);
            }
        }
        return out;
    }
    // Other formats: the standard fields.
    let Ok(values) = read(path) else {
        return out;
    };
    for (field, label) in [
        (Field::Label, "Label"),
        (Field::CatalogNumber, "Catalogue number"),
        (Field::Barcode, "Barcode"),
        (Field::ReleaseCountry, "Country"),
        (Field::Date, "Release date"),
        (Field::OriginalDate, "First released"),
        (Field::Media, "Format"),
        (Field::Producer, "Producer"),
        (Field::Engineer, "Engineer"),
        (Field::Mixer, "Mixed by"),
        (Field::Copyright, "Copyright"),
    ] {
        for v in values.get(&field).into_iter().flatten() {
            add(label, v);
        }
    }
    out
}

/// Set `fields` in `path` (an empty list removes the field), returning the
/// values they had.
fn write_one(path: &Path, fields: &[(Field, Vec<String>)]) -> Result<Vec<(Field, Vec<String>)>> {
    let mut file = primary(path)?;
    let kind = file.primary_tag_type();
    // lofty turns a Vorbis comment block's vendor string into an ENCODER
    // field when converting; don't write one the file didn't have.
    let spurious_encoder = kind == TagType::VorbisComments && !has_vorbis_encoder(path);
    if file.primary_tag().is_none() {
        file.insert_tag(Tag::new(kind));
    }
    let tag = file.primary_tag_mut().expect("just inserted");
    let mut before = Vec::new();
    for (field, values) in fields {
        before.push((*field, values_of(tag, *field)));
        let key = field.key(tag.tag_type());
        tag.remove_key(key);
        for v in values {
            tag.push(TagItem::new(key, ItemValue::Text(v.clone())));
        }
    }
    if spurious_encoder {
        tag.remove_key(ItemKey::EncoderSoftware);
    }
    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| Error::Tags(path.to_owned(), e.to_string()))?;
    Ok(before)
}

/// Whether the file's own Vorbis comments include an ENCODER field.
fn has_vorbis_encoder(path: &Path) -> bool {
    use lofty::config::ParseOptions;
    use lofty::file::AudioFile;
    let Ok(mut f) = std::fs::File::open(path) else {
        return true;
    };
    match lofty::flac::FlacFile::read_from(&mut f, ParseOptions::new()) {
        Ok(flac) => flac
            .vorbis_comments()
            .is_some_and(|vc| vc.get("ENCODER").is_some()),
        // Not FLAC (Ogg): leave lofty's behaviour alone.
        Err(_) => true,
    }
}

/// Make `changes` (per file: the fields to set), recording the old values in
/// a journal. If a file can't be written, those already written are put
/// back and the error returned.
pub fn write(changes: &[FileChanges], title: &str, album_dir: &Path) -> Result<Journal> {
    let mut j = Journal::new(title, album_dir);
    for (path, fields) in changes {
        if fields.is_empty() {
            continue;
        }
        match write_one(path, fields) {
            Ok(before) => j.done.push(Done::Retagged {
                path: path.clone(),
                before,
            }),
            Err(e) => {
                let _ = crate::undo(&j);
                return Err(e);
            }
        }
    }
    Ok(j)
}

/// Put back values recorded by [`write`].
pub(crate) fn restore(path: &Path, before: &[(Field, Vec<String>)]) -> std::io::Result<()> {
    write_one(path, before)
        .map(|_| ())
        .map_err(|e| std::io::Error::other(e.to_string()))
}

/// What identifies the release `path` belongs to, for finding it on Discogs.
pub fn release_ids(path: &Path) -> crate::discogs::ReleaseIds {
    let details = release_details(path);
    // Several values are joined with "; ": the first will do.
    let first = |label: &str| {
        details
            .iter()
            .find(|(l, _)| l == label)
            .and_then(|(_, v)| v.split("; ").next())
            .map(str::to_owned)
    };
    crate::discogs::ReleaseIds {
        musicbrainz: musicbrainz_release(path),
        barcode: first("Barcode"),
        catalogue_number: first("Catalogue number").filter(|c| !c.eq_ignore_ascii_case("none")),
    }
}

/// The MusicBrainz release ID tagged in `path`, if any.
pub fn musicbrainz_release(path: &Path) -> Option<String> {
    let file = lofty::read_from_path(path).ok()?;
    let tag = file.primary_tag().or_else(|| file.first_tag())?;
    tag.get_string(ItemKey::MusicBrainzReleaseId)
        .map(str::trim)
        .filter(|s| s.len() == 36)
        .map(str::to_owned)
}

/// Measured loudness for one file, ready to write as ReplayGain tags.
#[derive(Debug, Clone)]
pub struct Gain {
    pub path: PathBuf,
    /// Track gain, dB.
    pub gain: f64,
    /// Track peak, linear.
    pub peak: f64,
}

/// The tag changes that write ReplayGain 2.0 values for an album.
pub fn replaygain_changes(tracks: &[Gain], album_gain: f64, album_peak: f64) -> Vec<FileChanges> {
    tracks
        .iter()
        .map(|t| {
            (
                t.path.clone(),
                vec![
                    (Field::TrackGain, vec![format!("{:+.2} dB", t.gain)]),
                    (Field::TrackPeak, vec![format!("{:.6}", t.peak)]),
                    (Field::AlbumGain, vec![format!("{album_gain:+.2} dB")]),
                    (Field::AlbumPeak, vec![format!("{album_peak:.6}")]),
                ],
            )
        })
        .collect()
}
