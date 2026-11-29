//! Where each file of an album goes: the album folder from the folder
//! template, track files from the track template, the cover as `cover.*`,
//! and booklets and other files under their own names.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use kyumus_library::ScannedTrack;
use serde::{Deserialize, Serialize};

use crate::source::Album;
use crate::template::{Template, TemplateError, Var, clean_part};

/// The user's naming settings, as template sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamingSettings {
    pub folder: String,
    pub track: String,
    pub multi_disc_track: String,
    /// Avoid characters other systems refuse (`:` `?` `*` `"` `<` `>` `|`).
    pub portable: bool,
}

impl Default for NamingSettings {
    fn default() -> Self {
        Self {
            folder: "{album_artist}/{album_title} ({year})".into(),
            track: "{track_number} - {track_title}".into(),
            multi_disc_track: "{disc_number}-{track_number} - {track_title}".into(),
            portable: true,
        }
    }
}

/// Parsed, ready-to-use naming.
#[derive(Debug, Clone)]
pub struct Naming {
    pub folder: Template,
    pub track: Template,
    pub multi_disc_track: Template,
    pub portable: bool,
}

impl Naming {
    pub fn new(s: &NamingSettings) -> Result<Self, (&'static str, TemplateError)> {
        Ok(Self {
            folder: Template::parse(&s.folder).map_err(|e| ("folder", e))?,
            track: Template::parse(&s.track).map_err(|e| ("track", e))?,
            multi_disc_track: Template::parse(&s.multi_disc_track)
                .map_err(|e| ("multi-disc track", e))?,
            portable: s.portable,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    Track,
    Cover,
    Image,
    Booklet,
    Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileOp {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub kind: FileKind,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub album_dir: PathBuf,
    pub files: Vec<FileOp>,
}

impl Plan {
    /// Drop files already where they belong (reorganising an album that is
    /// partly named right).
    pub fn without_noops(mut self) -> Self {
        self.files.retain(|f| f.src != f.dst);
        self
    }

    /// Destination files that are already there.
    pub fn conflicts(&self) -> Vec<&FileOp> {
        self.files.iter().filter(|f| f.dst.exists()).collect()
    }
}

/// Album-wide values, worked out once.
struct AlbumValues {
    artist: String,
    title: String,
    title_base: String,
    version: String,
    year: String,
    release_date: String,
    track_count: String,
    disc_count: u32,
    release_type: String,
    genre: String,
    primary_genre: String,
    label: String,
    barcode: String,
    composer: String,
    bit_depth: String,
    rate: String,
    format: String,
}

/// `Title (Deluxe Edition)` → (`Title`, `Deluxe Edition`), when the bracket
/// reads like a version rather than part of the title.
pub fn split_version(title: &str) -> (String, String) {
    const WORDS: &[&str] = &[
        "remaster",
        "deluxe",
        "edition",
        "version",
        "live",
        "anniversary",
        "expanded",
        "bonus",
        "mono",
        "stereo",
        "mix",
        "edit",
        "acoustic",
        "demo",
        "instrumental",
        "reissue",
        "special",
        "collector",
        "bootleg",
        "session",
    ];
    let t = title.trim_end();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if t.ends_with(close)
            && let Some(start) = t.rfind(open)
        {
            let inner = &t[start + 1..t.len() - 1];
            let lower = inner.to_lowercase();
            if WORDS.iter().any(|w| lower.contains(w)) {
                return (t[..start].trim_end().to_owned(), inner.trim().to_owned());
            }
        }
    }
    (t.to_owned(), String::new())
}

fn khz(rate: u32) -> String {
    let k = rate as f64 / 1000.0;
    if k.fract() == 0.0 {
        format!("{k:.0}")
    } else {
        format!("{k}")
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

impl AlbumValues {
    fn new(a: &Album) -> Self {
        let first = a.tracks.first();
        let pick = |f: fn(&ScannedTrack) -> Option<&String>| {
            a.tracks.iter().find_map(f).cloned().unwrap_or_default()
        };
        let (title_base, version) = split_version(&a.group.title);
        let discs: HashSet<u32> = a.tracks.iter().map(|t| t.disc.unwrap_or(1)).collect();
        let disc_count = a
            .tracks
            .iter()
            .filter_map(|t| t.disc_total)
            .max()
            .unwrap_or(0)
            .max(discs.len() as u32);
        let composers: HashSet<&String> = a.tracks.iter().flat_map(|t| &t.composers).collect();
        let composer = if composers.len() == 1 && a.tracks.iter().all(|t| !t.composers.is_empty()) {
            composers.into_iter().next().cloned().unwrap_or_default()
        } else {
            String::new()
        };
        let best = a
            .tracks
            .iter()
            .max_by_key(|t| (t.stream.bit_depth, t.stream.sample_rate));
        let genres: Vec<String> = first.map(|t| t.genres.clone()).unwrap_or_default();
        Self {
            artist: a.group.artist_display.clone(),
            title: a.group.title.clone(),
            title_base,
            version,
            year: a.group.year.map(|y| y.to_string()).unwrap_or_default(),
            release_date: pick(|t| t.release_date.as_ref()),
            track_count: a.tracks.len().to_string(),
            disc_count,
            release_type: a
                .group
                .release_type
                .as_deref()
                .map(capitalise)
                .unwrap_or_else(|| "Album".into()),
            primary_genre: genres.first().cloned().unwrap_or_default(),
            genre: genres.join(", "),
            label: pick(|t| t.label.as_ref()),
            barcode: pick(|t| t.barcode.as_ref()),
            composer,
            bit_depth: best
                .filter(|t| t.stream.lossless)
                .and_then(|t| t.stream.bit_depth)
                .map(|b| b.to_string())
                .unwrap_or_default(),
            rate: best
                .and_then(|t| t.stream.sample_rate)
                .map(khz)
                .unwrap_or_default(),
            format: first.map(|t| t.stream.codec.to_owned()).unwrap_or_default(),
        }
    }

    fn get(&self, v: Var, t: Option<(usize, &ScannedTrack)>) -> String {
        let track = t.map(|(_, t)| t);
        let quality = |depth: &str, format: &str| {
            if depth.is_empty() {
                format.to_owned()
            } else {
                format!("{format} {depth}")
            }
        };
        match v {
            Var::AlbumArtist => self.artist.clone(),
            Var::TrackArtist => track
                .map(|t| t.artists.join(", "))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| self.artist.clone()),
            Var::AlbumComposer => self.composer.clone(),
            Var::TrackComposer => track.map(|t| t.composers.join(", ")).unwrap_or_default(),
            Var::Album => self.title.clone(),
            Var::AlbumTitleBase => self.title_base.clone(),
            Var::Version => self.version.clone(),
            Var::VersionTag => {
                if self.version.is_empty() {
                    String::new()
                } else {
                    format!(" - {}", self.version)
                }
            }
            Var::TrackTitle => track.map(|t| t.title.clone()).unwrap_or_default(),
            Var::TrackTitleBase => track.map(|t| split_version(&t.title).0).unwrap_or_default(),
            Var::TrackNumber => t
                .map(|(i, t)| format!("{:02}", t.track.unwrap_or(i as u32 + 1)))
                .unwrap_or_default(),
            Var::DiscNumber => format!("{:02}", track.and_then(|t| t.disc).unwrap_or(1)),
            Var::TrackCount => self.track_count.clone(),
            Var::DiscCount => self.disc_count.max(1).to_string(),
            Var::Year => self.year.clone(),
            Var::ReleaseDate => self.release_date.clone(),
            Var::BitDepth => match track {
                Some(t) => t
                    .stream
                    .bit_depth
                    .filter(|_| t.stream.lossless)
                    .map(|b| b.to_string())
                    .unwrap_or_default(),
                None => self.bit_depth.clone(),
            },
            Var::SamplingRate => match track {
                Some(t) => t.stream.sample_rate.map(khz).unwrap_or_default(),
                None => self.rate.clone(),
            },
            Var::Format => track.map_or(self.format.clone(), |t| t.stream.codec.to_owned()),
            Var::QualityTag => match track {
                Some(t) => quality(
                    &t.stream
                        .bit_depth
                        .filter(|_| t.stream.lossless)
                        .map(|b| b.to_string())
                        .unwrap_or_default(),
                    t.stream.codec,
                ),
                None => quality(&self.bit_depth, &self.format),
            },
            Var::ReleaseType => self.release_type.clone(),
            Var::AlbumGenre => self.genre.clone(),
            Var::PrimaryGenre => self.primary_genre.clone(),
            Var::Label => self.label.clone(),
            Var::Isrc => track.and_then(|t| t.isrc.clone()).unwrap_or_default(),
            Var::Barcode => self.barcode.clone(),
        }
    }
}

fn lower_ext(path: &Path) -> String {
    match path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("jpeg") => "jpg".into(),
        Some(e) => e.to_owned(),
        None => String::new(),
    }
}

fn with_ext(path: PathBuf, ext: &str) -> PathBuf {
    if ext.is_empty() {
        return path;
    }
    let mut s = path.into_os_string();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

/// Where `album` goes under `root`. `suffix` is added to the album folder
/// (used to keep a second copy apart, e.g. `[24-96]`).
pub fn plan(album: &Album, root: &Path, naming: &Naming, suffix: Option<&str>) -> Plan {
    let v = AlbumValues::new(album);
    let mut folder = naming
        .folder
        .render(|var| v.get(var, None), naming.portable);
    if let Some(sfx) = suffix {
        let last = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        folder.set_file_name(clean_part(&format!("{last} {sfx}"), naming.portable));
    }
    if folder.as_os_str().is_empty() {
        folder = PathBuf::from("Unknown Album");
    }
    let album_dir = root.join(folder);
    let track_tpl = if v.disc_count > 1 {
        &naming.multi_disc_track
    } else {
        &naming.track
    };

    let mut used: HashSet<PathBuf> = HashSet::new();
    let mut unique = |p: PathBuf| -> PathBuf {
        if used.insert(p.clone()) {
            return p;
        }
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ext = p.extension().map(|e| e.to_string_lossy().into_owned());
        for n in 2.. {
            let name = match &ext {
                Some(e) => format!("{stem} ({n}).{e}"),
                None => format!("{stem} ({n})"),
            };
            let q = p.with_file_name(name);
            if used.insert(q.clone()) {
                return q;
            }
        }
        unreachable!()
    };

    let mut files = Vec::new();
    for (i, t) in album.tracks.iter().enumerate() {
        let src = PathBuf::from(&t.path_str);
        let mut rel = track_tpl.render(|var| v.get(var, Some((i, t))), naming.portable);
        if rel.as_os_str().is_empty() {
            rel = PathBuf::from(format!("{:02}", i + 1));
        }
        let dst = unique(with_ext(album_dir.join(rel), &lower_ext(&src)));
        files.push(FileOp {
            src,
            dst,
            kind: FileKind::Track,
        });
    }
    let keep_name = |p: &Path| {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        album_dir.join(clean_part(&name, naming.portable))
    };
    if let Some(c) = &album.cover {
        files.push(FileOp {
            src: c.clone(),
            dst: unique(album_dir.join(format!("cover.{}", lower_ext(c)))),
            kind: FileKind::Cover,
        });
    }
    for (list, kind) in [
        (&album.images, FileKind::Image),
        (&album.booklets, FileKind::Booklet),
        (&album.extras, FileKind::Extra),
    ] {
        for p in list.iter().filter(|p| Some(*p) != album.cover.as_ref()) {
            files.push(FileOp {
                src: p.clone(),
                dst: unique(keep_name(p)),
                kind,
            });
        }
    }
    Plan { album_dir, files }
}

/// A short quality label to keep a second copy's folder apart: `[24-96]`,
/// `[16-44.1]`, `[MP3]`.
pub fn quality_suffix(album: &Album) -> String {
    let v = AlbumValues::new(album);
    if v.bit_depth.is_empty() {
        format!("[{}]", v.format)
    } else {
        format!("[{}-{}]", v.bit_depth, v.rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_split_only_when_they_look_like_versions() {
        assert_eq!(
            split_version("Abbey Road (Super Deluxe Edition)"),
            ("Abbey Road".into(), "Super Deluxe Edition".into())
        );
        assert_eq!(
            split_version("Songs (For a Friend)"),
            ("Songs (For a Friend)".into(), String::new())
        );
        assert_eq!(
            split_version("Get Lucky [Radio Edit]"),
            ("Get Lucky".into(), "Radio Edit".into())
        );
    }
}
