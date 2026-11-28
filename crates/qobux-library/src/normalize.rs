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
    for article in ["the ", "a ", "an "] {
        if let Some(head) = t.get(..article.len())
            && head.eq_ignore_ascii_case(article)
            && t.len() > article.len()
        {
            return key(&t[article.len()..]);
        }
    }
    key(t)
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
    let lower = name.trim().to_lowercase();
    let body = lower.trim_end_matches([')', ']']).trim_end();
    let digits_start = body.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let digits = &body[digits_start..];
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let head = body[..digits_start].trim_end();
    let marker = ["disc", "disk", "cd"].iter().find(|m| head.ends_with(*m))?;
    let before = &head[..head.len() - marker.len()];
    // The marker must be its own word and not the whole name.
    let ok = before.ends_with([' ', '(', '[', '-', '_'])
        && !before.trim_matches([' ', '(', '[', '-', '_']).is_empty();
    ok.then(|| digits.parse().ok()).flatten()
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
        assert_eq!(sort_name("Ánimo"), "ánimo");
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
}
