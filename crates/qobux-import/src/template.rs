//! Naming templates, in qobuz-dl's syntax: `{variable}` substitutes a
//! value, `{{` and `}}` are literal braces, and `/` starts a subfolder.
//! Each path part is cleaned like qobuz-dl's `clean_filename`: brackets left
//! empty by missing values are dropped, separators and spaces are merged, and
//! very long parts are shortened in the middle.

use std::fmt;
use std::path::PathBuf;

use unicode_normalization::UnicodeNormalization;

/// The values a template can use. Names (and their aliases) match qobuz-dl's
/// where the value can come from tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Var {
    AlbumArtist,
    TrackArtist,
    AlbumComposer,
    TrackComposer,
    Album,
    AlbumTitleBase,
    Version,
    VersionTag,
    TrackTitle,
    TrackTitleBase,
    TrackNumber,
    DiscNumber,
    TrackCount,
    DiscCount,
    Year,
    ReleaseDate,
    BitDepth,
    SamplingRate,
    Format,
    QualityTag,
    ReleaseType,
    AlbumGenre,
    PrimaryGenre,
    Label,
    Isrc,
    Barcode,
}

/// Name, aliases, description, example: shown in the template help.
pub const VARIABLES: &[(Var, &[&str], &str, &str)] = &[
    (
        Var::AlbumArtist,
        &["album_artist"],
        "Album artist",
        "Daft Punk",
    ),
    (
        Var::TrackArtist,
        &["artist", "track_artist"],
        "Track artist",
        "Pharrell Williams",
    ),
    (
        Var::AlbumComposer,
        &["album_composer"],
        "Composer of the whole album, if one",
        "Johann Sebastian Bach",
    ),
    (
        Var::TrackComposer,
        &["track_composer"],
        "Composer of the track",
        "Thomas Bangalter",
    ),
    (
        Var::Album,
        &["album", "album_title"],
        "Album title, with version",
        "Random Access Memories (Deluxe)",
    ),
    (
        Var::AlbumTitleBase,
        &["album_title_base"],
        "Album title without version",
        "Random Access Memories",
    ),
    (
        Var::Version,
        &["version", "album_version"],
        "Version only",
        "Deluxe",
    ),
    (
        Var::VersionTag,
        &["version_tag"],
        "\" - Version\" or nothing",
        " - Deluxe",
    ),
    (
        Var::TrackTitle,
        &["track_title", "tracktitle"],
        "Track title, with version",
        "Get Lucky (Radio Edit)",
    ),
    (
        Var::TrackTitleBase,
        &["track_title_base"],
        "Track title without version",
        "Get Lucky",
    ),
    (
        Var::TrackNumber,
        &["track_number", "tracknumber"],
        "Track number, two digits",
        "08",
    ),
    (
        Var::DiscNumber,
        &["disc_number", "discnumber"],
        "Disc number, two digits",
        "01",
    ),
    (
        Var::TrackCount,
        &["track_count"],
        "Tracks on the album",
        "13",
    ),
    (Var::DiscCount, &["disc_count"], "Discs in the album", "1"),
    (Var::Year, &["year"], "Release year", "2013"),
    (
        Var::ReleaseDate,
        &["release_date"],
        "Release date as tagged",
        "2013-05-17",
    ),
    (Var::BitDepth, &["bit_depth"], "Bit depth", "24"),
    (
        Var::SamplingRate,
        &["sampling_rate"],
        "Sample rate in kHz",
        "88.2",
    ),
    (Var::Format, &["format"], "File format", "FLAC"),
    (
        Var::QualityTag,
        &["quality_tag"],
        "Format and depth",
        "FLAC 24",
    ),
    (
        Var::ReleaseType,
        &["release_type", "media_type"],
        "Album, EP, Single, …",
        "Album",
    ),
    (
        Var::AlbumGenre,
        &["album_genre", "genre"],
        "Genre",
        "Electronic",
    ),
    (
        Var::PrimaryGenre,
        &["primary_genre"],
        "First genre only",
        "Electronic",
    ),
    (Var::Label, &["label"], "Record label", "Columbia"),
    (Var::Isrc, &["isrc"], "Track ISRC", "USSM11302305"),
    (
        Var::Barcode,
        &["barcode", "upc"],
        "Album barcode",
        "888837168618",
    ),
];

impl Var {
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        VARIABLES
            .iter()
            .find(|(_, names, _, _)| names.iter().any(|n| n.eq_ignore_ascii_case(name)))
            .map(|(v, ..)| *v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    Var(Var),
}

/// A parsed template. Each part becomes one path component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Vec<Piece>>,
    source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("unknown variable {{{0}}}")]
    UnknownVariable(String),
    #[error("a {{ is never closed")]
    Unclosed,
    #[error("a }} has no {{ (write }}}} for a literal brace)")]
    StrayClose,
    #[error("the template is empty")]
    Empty,
}

impl Template {
    pub fn parse(source: &str) -> Result<Self, TemplateError> {
        let mut parts: Vec<Vec<Piece>> = vec![Vec::new()];
        let mut text = String::new();
        let mut chars = source.chars().peekable();
        let flush = |text: &mut String, parts: &mut Vec<Vec<Piece>>| {
            if !text.is_empty() {
                parts
                    .last_mut()
                    .expect("one part")
                    .push(Piece::Text(std::mem::take(text)));
            }
        };
        while let Some(c) = chars.next() {
            match c {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    text.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    text.push('}');
                }
                '{' => {
                    let mut name = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(c) => name.push(c),
                            None => return Err(TemplateError::Unclosed),
                        }
                    }
                    let var = Var::from_name(&name)
                        .ok_or_else(|| TemplateError::UnknownVariable(name.trim().to_owned()))?;
                    flush(&mut text, &mut parts);
                    parts.last_mut().expect("one part").push(Piece::Var(var));
                }
                '}' => return Err(TemplateError::StrayClose),
                '/' | '\\' => {
                    flush(&mut text, &mut parts);
                    parts.push(Vec::new());
                }
                c => text.push(c),
            }
        }
        flush(&mut text, &mut parts);
        parts.retain(|p| !p.is_empty());
        if parts.is_empty() {
            return Err(TemplateError::Empty);
        }
        Ok(Self {
            parts,
            source: source.to_owned(),
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn uses(&self, var: Var) -> bool {
        self.parts.iter().flatten().any(|p| *p == Piece::Var(var))
    }

    /// Fill in values and clean each part. Parts that come out empty are
    /// dropped. `portable` also replaces characters Windows, exFAT and SMB
    /// shares refuse, so the library can be copied anywhere.
    pub fn render(&self, value: impl Fn(Var) -> String, portable: bool) -> PathBuf {
        let mut out = PathBuf::new();
        for part in &self.parts {
            let mut s = String::new();
            for piece in part {
                match piece {
                    Piece::Text(t) => s.push_str(t),
                    // A value can't add folders.
                    Piece::Var(v) => s.push_str(&value(*v).replace(['/', '\\'], "-")),
                }
            }
            let cleaned = clean_part(&s, portable);
            if !cleaned.is_empty() {
                out.push(cleaned);
            }
        }
        out
    }
}

impl fmt::Display for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

const MAX_PART: usize = 120;

/// Make one path component safe and tidy.
pub fn clean_part(s: &str, portable: bool) -> String {
    let mut s: String = s.nfc().collect();
    s.retain(|c| c != '\0' && !c.is_control());
    if portable {
        s = s
            .replace(':', " -")
            .replace('?', "")
            .replace('*', "-")
            .replace('"', "'")
            .replace('<', "[")
            .replace('>', "]")
            .replace('|', "-");
    }
    s = s.replace(['/', '\\'], "-");
    s = drop_empty_brackets(&s);
    s = merge_separators(&s);
    // Collapse whitespace.
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    // No hidden files. Trailing dots stay: stripping them mangles names
    // like "R.E.M." and Linux and exFAT accept them.
    let s = s.trim_start_matches(['.', ' ']).trim_end().to_owned();
    shorten(&s)
}

/// `Album [B-kHz]` stays, but `Album ()` and `Album [ - ]` lose the brackets.
fn drop_empty_brackets(s: &str) -> String {
    const PAIRS: &[(char, char)] = &[
        ('(', ')'),
        ('[', ']'),
        ('{', '}'),
        ('（', '）'),
        ('【', '】'),
    ];
    let mut s = s.to_owned();
    loop {
        let mut changed = false;
        for (open, close) in PAIRS {
            let chars: Vec<char> = s.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                if chars[i] == *open
                    && let Some(len) = chars[i + 1..].iter().position(|c| c == close)
                {
                    let inner = &chars[i + 1..i + 1 + len];
                    if inner.iter().all(|c| !c.is_alphanumeric()) {
                        let mut out: String = chars[..i].iter().collect();
                        out.extend(&chars[i + len + 2..]);
                        s = out;
                        changed = true;
                        break;
                    }
                }
                i += 1;
            }
        }
        if !changed {
            return s;
        }
    }
}

/// `A - - B` → `A - B`, `A , , B` → `A, B`; also trims separators left at the
/// ends by empty values.
fn merge_separators(s: &str) -> String {
    let tokens: Vec<&str> = s.split(' ').filter(|t| !t.is_empty()).collect();
    let is_sep = |t: &str| {
        !t.is_empty()
            && t.chars()
                .all(|c| matches!(c, '-' | ',' | ';' | '_' | '·' | '.' | '|'))
    };
    let mut out: Vec<&str> = Vec::new();
    for t in tokens {
        if is_sep(t) && out.last().is_some_and(|l| is_sep(l)) {
            continue;
        }
        out.push(t);
    }
    while out.first().is_some_and(|t| is_sep(t)) {
        out.remove(0);
    }
    while out.last().is_some_and(|t| is_sep(t)) {
        out.pop();
    }
    out.join(" ")
}

/// Keep the start and the end of very long names.
fn shorten(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= MAX_PART {
        return s.to_owned();
    }
    let head: String = chars[..60].iter().collect();
    let tail: String = chars[chars.len() - 50..].iter().collect();
    format!(
        "{}...{}",
        head.trim_end_matches([' ', '.', '-', '_', '\'']),
        tail.trim_start_matches([' ', '.', '-', '_', '\''])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(tpl: &str, f: impl Fn(Var) -> String) -> String {
        Template::parse(tpl)
            .unwrap()
            .render(f, true)
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn substitutes_and_nests() {
        let out = render("{album_artist}/{album} ({year})", |v| match v {
            Var::AlbumArtist => "Daft Punk".into(),
            Var::Album => "Discovery".into(),
            Var::Year => "2001".into(),
            _ => String::new(),
        });
        assert_eq!(out, "Daft Punk/Discovery (2001)");
    }

    #[test]
    fn empty_values_leave_no_debris() {
        let out = render(
            "{album_artist} - {album}{version_tag} ({year}) [{label}]",
            |v| match v {
                Var::AlbumArtist => "Björk".into(),
                Var::Album => "Post".into(),
                _ => String::new(),
            },
        );
        assert_eq!(out, "Björk - Post");
    }

    #[test]
    fn escapes_errors_and_portable_names() {
        assert_eq!(render("{{{year}}}", |_| "2001".into()), "{2001}");
        assert_eq!(
            Template::parse("{nope}"),
            Err(TemplateError::UnknownVariable("nope".into()))
        );
        assert_eq!(Template::parse("{year"), Err(TemplateError::Unclosed));
        assert_eq!(Template::parse("year}"), Err(TemplateError::StrayClose));
        assert_eq!(Template::parse(" / "), Ok(Template::parse(" / ").unwrap()));
        // A value can't create folders or hide the file.
        assert_eq!(
            render("{album}", |_| "AC/DC: Live? <1992>".into()),
            "AC-DC - Live [1992]"
        );
        assert_eq!(
            render("{album}", |_| "...And Justice".into()),
            "And Justice"
        );
        assert_eq!(render("{album}", |_| "R.E.M.".into()), "R.E.M.");
        let long = "x".repeat(200);
        let out = render("{album}", |_| long.clone());
        assert_eq!(out.chars().count(), 113);
    }

    #[test]
    fn aliases_resolve() {
        assert_eq!(Var::from_name("tracktitle"), Some(Var::TrackTitle));
        assert_eq!(Var::from_name("upc"), Some(Var::Barcode));
        assert!(Template::parse("{album_title}").unwrap().uses(Var::Album));
    }
}
