//! Paths of synced files on the phone, relative to its sync folder
//! (`Music/Kyumus`): `<album artist>/<album>/<file>`.
//!
//! The desktop makes them with [`phone_path`]; the phone accepts only paths
//! [`check`] passes, which are exactly those [`phone_path`] can make, so
//! nothing the desktop sends can reach outside the folder, or clash with
//! the folder's own hidden files (which start with a dot, as no part of a
//! synced path can).

use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// Longest part, in bytes (FAT, exFAT and ext4 all allow 255).
const MAX_PART: usize = 255;
/// Longest whole path, in bytes.
const MAX_PATH: usize = 1024;

/// One part of a path, made safe for the phone's storage (including SD
/// cards formatted FAT or exFAT): characters those reject become `_`, a
/// leading dot (a hidden file) becomes `_`, trailing dots and spaces go,
/// and long names are shortened, keeping a file's extension.
pub fn component(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = out.trim_end_matches(['.', ' ']).trim_start_matches(' ');
    out = trimmed.to_owned();
    if out.starts_with('.') {
        out.replace_range(..1, "_");
    }
    if out.is_empty() {
        out.push('_');
    }
    if out.len() > MAX_PART {
        // Keep a short extension; shorten the stem.
        let ext = out
            .rfind('.')
            .map(|i| out[i..].to_owned())
            .filter(|e| e.len() <= 16)
            .unwrap_or_default();
        let mut stem = out[..out.len() - ext.len()].to_owned();
        while stem.len() + ext.len() > MAX_PART {
            stem.pop();
        }
        out = component(&(stem + &ext));
    }
    out
}

/// A path on the phone from its parts, each made safe with [`component`].
pub fn phone_path(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|p| component(p))
        .collect::<Vec<_>>()
        .join("/")
}

/// Checks a path from the desktop: relative, `/`-separated, each part one
/// [`component`] would leave as it is.
pub fn check(path: &str) -> Result<()> {
    let ok = !path.is_empty()
        && path.len() <= MAX_PATH
        && path
            .split('/')
            .all(|p| p != "." && p != ".." && component(p) == p);
    if ok {
        Ok(())
    } else {
        Err(Error::BadPath(path.to_owned()))
    }
}

/// Where `path` (checked) lives under `root`.
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf> {
    check(path)?;
    Ok(path.split('/').fold(root.to_path_buf(), |p, c| p.join(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_made_safe() {
        assert_eq!(component("AC/DC"), "AC_DC");
        assert_eq!(component("What? Me: \"Worry\"*"), "What_ Me_ _Worry__");
        assert_eq!(component("..."), "_");
        assert_eq!(component(".hidden"), "_hidden");
        assert_eq!(component("Live... "), "Live");
        assert_eq!(component("  Lead"), "Lead");
        assert_eq!(component("tab\there"), "tab_here");
        assert_eq!(component(""), "_");
        assert_eq!(
            component("Sigur Rós – Ágætis byrjun"),
            "Sigur Rós – Ágætis byrjun"
        );
        let long = format!("{}.flac", "é".repeat(300));
        let short = component(&long);
        assert!(
            short.len() <= MAX_PART && short.ends_with(".flac"),
            "{short}"
        );
        assert_eq!(component(&short), short);
    }

    #[test]
    fn only_safe_paths_pass() {
        let p = phone_path(&["AC/DC", "Back in Black", "01 Hells Bells.flac"]);
        assert_eq!(p, "AC_DC/Back in Black/01 Hells Bells.flac");
        assert!(check(&p).is_ok());
        for bad in [
            "",
            "/etc/passwd",
            "../outside.flac",
            "a/../../b",
            "a//b",
            "a/./b",
            ".kyumus-sync.json",
            "a\\b",
            "a/b/",
            "a\0b",
        ] {
            assert!(check(bad).is_err(), "{bad:?} passed");
        }
        let root = Path::new("/sdcard/Music/Kyumus");
        assert_eq!(
            resolve(root, "A/B/c.flac").unwrap(),
            Path::new("/sdcard/Music/Kyumus/A/B/c.flac")
        );
        assert!(resolve(root, "../x").is_err());
    }
}
