//! Text normalisation for grouping keys, sorting and fallbacks.

use unicode_normalization::UnicodeNormalization;

/// Default album artist names that mark a compilation (from qobuz-dl's
/// `DEFAULT_VARIOUS_ARTISTS_ALIASES`), compared after [`key`].
pub const VARIOUS_ARTISTS_ALIASES: &[&str] = &[
    "various artists",
    "various",
    "va",
    "artistes divers",
    "verschiedene interpreten",
    "varios artistas",
    "artisti vari",
    "vari",
];

pub const VARIOUS_ARTISTS: &str = "Various Artists";
pub const UNKNOWN_ARTIST: &str = "Unknown Artist";

/// Grouping key: NFKC, lower-cased, whitespace collapsed, curly quotes
/// straightened. Two names with the same key are treated as the same thing.
pub fn key(s: &str) -> String {
    let folded: String = s
        .nfkc()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{02bc}' => '\'',
            '\u{201c}' | '\u{201d}' => '"',
            '\u{2010}'..='\u{2015}' => '-',
            c => c,
        })
        .flat_map(char::to_lowercase)
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Sort form: a leading English article moves out of the way.
pub fn sort_name(s: &str) -> String {
    let t = s.trim();
    let t = ["the ", "a ", "an "]
        .iter()
        .find_map(|article| {
            let head = t.get(..article.len())?;
            (head.eq_ignore_ascii_case(article) && t.len() > article.len())
                .then(|| &t[article.len()..])
        })
        .unwrap_or(t);
    // Accents don't move a name: Ólafur sorts with O.
    key(t)
        .nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect()
}

/// Split composer credits, which taggers join with `/`, ` - ` or `, `
/// (`Jerry Leiber - Mike Stoller/Richard Penniman`). Name suffixes such as
/// `, Jr.` stay attached. `and` and `&` are left alone: they are too often
/// part of a name.
pub fn split_composers(credits: Vec<String>) -> Vec<String> {
    const SUFFIXES: [&str; 6] = ["jr", "jr.", "sr", "sr.", "ii", "iii"];
    let mut out: Vec<String> = Vec::new();
    for credit in credits {
        for part in credit.split('/').flat_map(|p| p.split(" - ")) {
            let mut names: Vec<String> = Vec::new();
            for piece in part.split(',') {
                let piece = piece.trim();
                if piece.is_empty() {
                    continue;
                }
                match names.last_mut() {
                    Some(prev) if SUFFIXES.contains(&piece.to_lowercase().as_str()) => {
                        prev.push_str(", ");
                        prev.push_str(piece);
                    }
                    _ => names.push(piece.to_owned()),
                }
            }
            for n in names {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    out
}

/// `Some(n)` if a folder name looks like a disc subfolder: `Disc 1`, `CD2`,
/// `Disk 03`, `Disc 1 - Hotel California`.
pub fn disc_folder_number(name: &str) -> Option<u32> {
    let lower = name.trim().to_lowercase();
    let rest = ["disc", "disk", "cd"]
        .iter()
        .find_map(|p| lower.strip_prefix(p))?;
    let rest = rest.trim_start_matches([' ', '_', '-', '.']);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    // "Discography" or "CDs" must not match.
    if digits.is_empty() || after.starts_with(|c: char| c.is_alphanumeric()) {
        return None;
    }
    digits.parse().ok()
}

/// `Some(n)` if a folder name ends with a disc marker: `Songs in the Key of
/// Life Disc 2`, `Album (CD 1)`, `Album - Disc 3`, `Album [Disk 2]`.
pub fn disc_suffix_number(name: &str) -> Option<u32> {
    split_disc_suffix(name).map(|(_, n)| n)
}

/// The disc number of a folder named for one disc of a set: `Disc 2`,
/// `Rites (CD2)`, `Director's Cut 2011 [Disc 1][EAC - FLAC]`. The marker
/// (`disc`, `disk` or `cd` plus one or two digits) may sit anywhere, but must
/// be its own word and not the whole name.
pub fn disc_folder_marker(name: &str) -> Option<u32> {
    if let Some(n) = disc_folder_number(name) {
        return Some(n);
    }
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for marker in ["disc", "disk", "cd"] {
        for (at, _) in lower.match_indices(marker) {
            if at == 0 || bytes[at - 1].is_ascii_alphanumeric() {
                continue;
            }
            let mut i = at + marker.len();
            while i < bytes.len() && matches!(bytes[i], b' ' | b'_' | b'-' | b'.') {
                i += 1;
            }
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let digits = i - start;
            let ends_word = i == bytes.len() || !bytes[i].is_ascii_alphanumeric();
            if (1..=2).contains(&digits) && ends_word {
                return lower[start..i].parse().ok();
            }
        }
    }
    None
}

/// `Some((title, n))` if a name ends in a disc marker: `Rites (Disc 2)`,
/// `Live In Poland CD1`, `The War of the Worlds, Disc 1`. The title has the
/// marker and its separators removed.
pub fn split_disc_suffix(name: &str) -> Option<(&str, u32)> {
    let body = name.trim().trim_end_matches([')', ']']).trim_end();
    let digits_start = body.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let digits = &body[digits_start..];
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let head = body[..digits_start].trim_end();
    let marker = ["disc", "disk", "cd"].iter().find(|m| {
        head.len() >= m.len()
            && head.is_char_boundary(head.len() - m.len())
            && head[head.len() - m.len()..].eq_ignore_ascii_case(m)
    })?;
    let before = &head[..head.len() - marker.len()];
    let title = before
        .trim_end_matches([' ', '(', '[', '-', '_', ','])
        .trim_end();
    // The marker must be its own word and not the whole name.
    let ok = before.ends_with([' ', '(', '[', '-', '_']) && !title.is_empty();
    ok.then(|| digits.parse().ok().map(|n| (title, n)))
        .flatten()
}

/// The first plausible four-digit year in a date string.
pub fn year(s: &str) -> Option<i32> {
    let bytes = s.as_bytes();
    (0..bytes.len().saturating_sub(3)).find_map(|i| {
        let w = &bytes[i..i + 4];
        let boundary_before = i == 0 || !bytes[i - 1].is_ascii_digit();
        let boundary_after = bytes.get(i + 4).is_none_or(|b| !b.is_ascii_digit());
        if boundary_before && boundary_after && w.iter().all(u8::is_ascii_digit) {
            let y: i32 = std::str::from_utf8(w).ok()?.parse().ok()?;
            (1000..=2999).contains(&y).then_some(y)
        } else {
            None
        }
    })
}

/// A folder name cleaned up for use as an album title: trailing `[...]` and
/// `(YYYY)` decorations removed, as in qobuz-dl's default
/// `{album_artist} - {album_title} ({year}) [{format} {bit_depth}]`.
pub fn folder_title(name: &str) -> String {
    let mut t = name.trim().to_owned();
    loop {
        let before = t.len();
        if t.ends_with(']')
            && let Some(i) = t.rfind(" [")
        {
            t.truncate(i);
        }
        if t.ends_with(')')
            && let Some(i) = t.rfind(" (")
            && year(&t[i..]).is_some()
            && t[i + 2..t.len() - 1].len() == 4
        {
            t.truncate(i);
        }
        t = t.trim_end().to_owned();
        if t.len() == before {
            return t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_fold_case_quotes_and_spacing() {
        assert_eq!(key("I’m  Not In Love"), key("i'm not in love"));
        assert_eq!(key("Beyoncé"), key("BEYONCÉ"));
        assert_ne!(key("Beyoncé"), key("Beyonce"));
    }

    #[test]
    fn sort_names_drop_articles() {
        assert_eq!(sort_name("The Beatles"), "beatles");
        assert_eq!(
            sort_name("A Winged Victory for the Sullen"),
            "winged victory for the sullen"
        );
        assert_eq!(sort_name("The"), "the");
        assert_eq!(sort_name("Ánimo"), "animo");
    }

    #[test]
    fn recognises_disc_folders() {
        assert_eq!(disc_folder_number("Disc 1"), Some(1));
        assert_eq!(disc_folder_number("CD2"), Some(2));
        assert_eq!(disc_folder_number("disk_03"), Some(3));
        assert_eq!(disc_folder_number("Disc 1 - Hotel California"), Some(1));
        assert_eq!(disc_folder_number("Discography"), None);
        assert_eq!(disc_folder_number("CDs"), None);
        assert_eq!(disc_folder_number("Disc"), None);
    }

    #[test]
    fn recognises_disc_suffixes() {
        assert_eq!(
            disc_suffix_number("Songs in the Key of Life Disc 2"),
            Some(2)
        );
        assert_eq!(disc_suffix_number("Album (CD 1)"), Some(1));
        assert_eq!(disc_suffix_number("Album - Disc 3"), Some(3));
        assert_eq!(disc_suffix_number("Album [Disk 2]"), Some(2));
        assert_eq!(disc_suffix_number("Disc 2"), None);
        assert_eq!(disc_suffix_number("Abacab"), None);
        assert_eq!(disc_suffix_number("Blink-182"), None);
        assert_eq!(disc_suffix_number("Discotheque 1999"), None);
        assert_eq!(split_disc_suffix("Rites (Disc 2)"), Some(("Rites", 2)));
        assert_eq!(
            disc_folder_marker("Kate Bush - Director's Cut 2011 [Disc 1][EAC - FLAC](oan)"),
            Some(1)
        );
        assert_eq!(disc_folder_marker("Live CD 1990"), None);
        assert_eq!(disc_folder_marker("Discipline"), None);
        assert_eq!(disc_folder_marker("CD2"), Some(2));
        assert_eq!(disc_folder_marker("Music for CDs"), None);
        assert_eq!(
            split_disc_suffix("The War of the Worlds, Disc 1"),
            Some(("The War of the Worlds", 1))
        );
        assert_eq!(
            split_disc_suffix("Seconds Out (Remaster) Disc 1"),
            Some(("Seconds Out (Remaster)", 1))
        );
        assert_eq!(
            split_disc_suffix("Live In Poland CD1"),
            Some(("Live In Poland", 1))
        );
        assert_eq!(
            split_disc_suffix("Live - The Way We Walk - 2009 Remaster - Disc 2"),
            Some(("Live - The Way We Walk - 2009 Remaster", 2))
        );
    }

    #[test]
    fn extracts_years() {
        assert_eq!(year("2014-06-02"), Some(2014));
        assert_eq!(year("1991"), Some(1991));
        assert_eq!(year("12345"), None);
        assert_eq!(year("Released 03/05/1980"), Some(1980));
        assert_eq!(year(""), None);
    }

    #[test]
    fn strips_folder_decorations() {
        assert_eq!(
            folder_title("R.E.M. - Out Of Time (1991) [24B-88.2kHz]"),
            "R.E.M. - Out Of Time"
        );
        assert_eq!(folder_title("Live (Deluxe)"), "Live (Deluxe)");
        assert_eq!(folder_title("Album [FLAC] [24-96]"), "Album");
    }

    #[test]
    fn composer_credits_split() {
        let v = |s: &str| super::split_composers(vec![s.to_owned()]);
        assert_eq!(
            v("Jerry Leiber - Mike Stoller/Richard Penniman"),
            ["Jerry Leiber", "Mike Stoller", "Richard Penniman"]
        );
        assert_eq!(
            v("John Lennon, Paul McCartney"),
            ["John Lennon", "Paul McCartney"]
        );
        assert_eq!(
            v("Rudolph Isley - O'Kelly Isley, Jr."),
            ["Rudolph Isley", "O'Kelly Isley, Jr."]
        );
        assert_eq!(
            v("Phil Medley and Bert Berns"),
            ["Phil Medley and Bert Berns"]
        );
        assert_eq!(v("Ludwig van Beethoven"), ["Ludwig van Beethoven"]);
    }
}
