//! Turning the tracks in one folder into albums and variants.
//!
//! - An **album** is the logical release: album artist + title. The same album
//!   ripped at CD quality and bought in hi-res is one album.
//! - A **variant** is one physical copy of it: the folder it lives in. Disc
//!   subfolders (`Disc 1`, `CD2`, …) belong to their parent's variant.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::normalize::{self, UNKNOWN_ARTIST, VARIOUS_ARTISTS, key};
use crate::tags::ScannedTrack;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumGroup {
    pub key: String,
    pub title: String,
    /// Album artists to link. Empty for compilations.
    pub artists: Vec<String>,
    pub artist_display: String,
    pub is_compilation: bool,
    pub year: Option<i32>,
    pub release_type: Option<String>,
    pub mb_release_id: Option<String>,
    pub variant_key: String,
    pub variant_dir: String,
    /// Indices into the slice passed to [`group_dir`].
    pub tracks: Vec<usize>,
}

/// The folder a track's variant lives in: its own folder, or the parent of a
/// disc subfolder.
pub fn variant_root(dir: &str) -> &str {
    let p = Path::new(dir);
    let is_disc = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        normalize::disc_folder_number(n).is_some() || normalize::disc_suffix_number(n).is_some()
    });
    match (is_disc, p.parent().and_then(Path::to_str)) {
        (true, Some(parent)) if !parent.is_empty() => parent,
        _ => dir,
    }
}

/// What grouping needs to know beyond the tracks themselves.
pub struct GroupContext<'a> {
    /// Compilation album-artist names, already passed through [`key`].
    pub aliases: &'a HashSet<String>,
    /// Library root folders; a root's own name is never taken as an artist.
    pub roots: &'a [String],
}

/// Group the tracks of one folder. All tracks must share the same `dir`.
pub fn group_dir(tracks: &[ScannedTrack], ctx: &GroupContext) -> Vec<AlbumGroup> {
    let Some(first) = tracks.first() else {
        return Vec::new();
    };
    let root = variant_root(&first.dir).to_owned();
    let root_name = Path::new(&root)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    // With no album tags at all, the folder layout is the only information:
    // `Artist - Title (Year) [..]`, or `…/Artist/Title/`.
    let untagged_dir = tracks.iter().all(|t| t.album.is_none());
    let (folder_artist, fallback_title) = folder_guess(&root, &root_name, ctx.roots);
    let folder_artist = folder_artist.filter(|_| untagged_dir);
    let aliases = ctx.aliases;

    // Untagged tracks join the folder's main album if it has one; otherwise
    // the folder name stands in for the title.
    let untagged_title =
        mode(tracks.iter().filter_map(|t| t.album.clone())).unwrap_or(fallback_title);

    // Partition by album title, keeping first-seen order.
    let mut order: Vec<String> = Vec::new();
    let mut parts: HashMap<String, (String, Vec<usize>)> = HashMap::new();
    for (i, t) in tracks.iter().enumerate() {
        let title = t.album.clone().unwrap_or_else(|| untagged_title.clone());
        let k = key(&title);
        parts
            .entry(k.clone())
            .or_insert_with(|| {
                order.push(k);
                (title, Vec::new())
            })
            .1
            .push(i);
    }

    order
        .into_iter()
        .filter_map(|k| parts.remove(&k))
        .map(|(title, idx)| {
            build_group(tracks, title, idx, &root, aliases, folder_artist.as_deref())
        })
        .collect()
}

/// `(artist, title)` guessed from a variant folder's name and position.
fn folder_guess(root: &str, name: &str, roots: &[String]) -> (Option<String>, String) {
    let clean: String = normalize::folder_title(name)
        .chars()
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}'))
        .collect();
    if let Some((left, right)) = clean.split_once(" - ") {
        let (left, right) = (left.trim(), right.trim());
        if !left.is_empty() && !right.is_empty() {
            // `1972 - Ziggy Stardust`: a year, not an artist.
            if left.chars().all(|c| c.is_ascii_digit()) {
                return (parent_artist(root, roots), right.to_owned());
            }
            return (Some(left.to_owned()), right.to_owned());
        }
    }
    (parent_artist(root, roots), clean)
}

/// The parent folder's name, if the parent is strictly inside a library root.
fn parent_artist(root: &str, roots: &[String]) -> Option<String> {
    let parent = Path::new(root).parent()?;
    let inside = roots
        .iter()
        .any(|r| parent.starts_with(r) && parent != Path::new(r));
    inside
        .then(|| parent.file_name().map(|n| n.to_string_lossy().into_owned()))
        .flatten()
}

fn build_group(
    all: &[ScannedTrack],
    title: String,
    idx: Vec<usize>,
    root: &str,
    aliases: &HashSet<String>,
    folder_artist: Option<&str>,
) -> AlbumGroup {
    let tracks: Vec<&ScannedTrack> = idx.iter().map(|i| &all[*i]).collect();

    let flagged = tracks
        .iter()
        .any(|t| t.compilation || t.release_types.iter().any(|r| r == "compilation"));
    let tagged = mode(
        tracks
            .iter()
            .map(|t| t.album_artists.clone())
            .filter(|a| !a.is_empty()),
    )
    .unwrap_or_default();
    let tagged_is_va = tagged.iter().any(|a| aliases.contains(&key(a)));
    let distinct: HashSet<String> = tracks
        .iter()
        .filter_map(|t| t.artists.first().map(|a| key(a)))
        .collect();
    let single_artist = (distinct.len() == 1)
        .then(|| tracks.iter().find_map(|t| t.artists.first().cloned()))
        .flatten();

    let (artists, compilation): (Vec<String>, bool) = match single_artist {
        // Every track by one artist: whatever a compilation flag or a
        // "Various Artists" album artist says, it's that artist's album.
        Some(a)
            if tracks.len() >= 3
                && (flagged || tagged_is_va)
                && (tagged.is_empty() || tagged_is_va) =>
        {
            (vec![a], false)
        }
        _ if tagged_is_va => (Vec::new(), true),
        // An explicit album artist wins; a flagged compilation keeps it
        // (e.g. a DJ mix credited to the DJ).
        _ if !tagged.is_empty() => (tagged, flagged),
        _ if flagged => (Vec::new(), true),
        Some(a) => (vec![a], false),
        None if distinct.is_empty() => (
            folder_artist.map(str::to_owned).into_iter().collect(),
            false,
        ),
        None => (Vec::new(), true),
    };

    let (artist_display, artist_key) = match (artists.is_empty(), compilation) {
        (true, true) => (VARIOUS_ARTISTS.to_owned(), key(VARIOUS_ARTISTS)),
        (true, false) => (UNKNOWN_ARTIST.to_owned(), key(UNKNOWN_ARTIST)),
        (false, _) => (
            artists.join(", "),
            artists
                .iter()
                .map(|a| key(a))
                .collect::<Vec<_>>()
                .join("\u{1e}"),
        ),
    };
    let album_key = format!("{artist_key}\u{1f}{}", key(&title));

    let year = mode_min(tracks.iter().filter_map(|t| t.year));
    let release_type = tracks
        .iter()
        .flat_map(|t| t.release_types.iter())
        .find(|r| r.as_str() != "compilation")
        .cloned();
    let mb_release_id = mode(tracks.iter().filter_map(|t| t.mb_release_id.clone()));

    AlbumGroup {
        variant_key: format!("{album_key}\u{1f}{root}"),
        key: album_key,
        title,
        artists,
        artist_display,
        is_compilation: compilation,
        year,
        release_type,
        mb_release_id,
        variant_dir: root.to_owned(),
        tracks: idx,
    }
}

/// Most common value; ties go to the first seen.
fn mode<T: Eq + std::hash::Hash + Clone>(values: impl Iterator<Item = T>) -> Option<T> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    let mut pos: HashMap<T, usize> = HashMap::new();
    for v in values {
        match pos.get(&v) {
            Some(i) => counts[*i].1 += 1,
            None => {
                pos.insert(v.clone(), counts.len());
                counts.push((v, 1));
            }
        }
    }
    let best = counts.iter().map(|(_, c)| *c).max()?;
    counts.into_iter().find(|(_, c)| *c == best).map(|(v, _)| v)
}

/// Most common value; ties go to the smallest.
fn mode_min(values: impl Iterator<Item = i32>) -> Option<i32> {
    let mut counts: HashMap<i32, usize> = HashMap::new();
    for v in values {
        *counts.entry(v).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|(a, ca), (b, cb)| ca.cmp(cb).then(b.cmp(a)))
        .map(|(v, _)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::LazyLock;

    static ALIASES: LazyLock<HashSet<String>> = LazyLock::new(|| {
        normalize::VARIOUS_ARTISTS_ALIASES
            .iter()
            .map(|s| s.to_string())
            .collect()
    });
    static ROOTS: LazyLock<Vec<String>> = LazyLock::new(|| vec!["/m".to_string()]);

    fn ctx() -> GroupContext<'static> {
        GroupContext {
            aliases: &ALIASES,
            roots: &ROOTS,
        }
    }

    fn track(
        dir: &str,
        album: Option<&str>,
        artist: &str,
        album_artist: Option<&str>,
    ) -> ScannedTrack {
        ScannedTrack {
            dir: dir.into(),
            title: "t".into(),
            album: album.map(Into::into),
            artists: vec![artist.into()],
            album_artists: album_artist.map(|a| vec![a.into()]).unwrap_or_default(),
            ..Default::default()
        }
    }

    #[test]
    fn single_artist_album_without_album_artist_tag() {
        let t = vec![
            track("/m/REM/Out of Time", Some("Out of Time"), "R.E.M.", None),
            track("/m/REM/Out of Time", Some("Out of Time"), "R.E.M.", None),
        ];
        let g = group_dir(&t, &ctx());
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].artist_display, "R.E.M.");
        assert!(!g[0].is_compilation);
    }

    #[test]
    fn mixed_artists_without_album_artist_is_a_compilation() {
        let t = vec![
            track("/m/c", Some("Testifyin'"), "A", None),
            track("/m/c", Some("Testifyin'"), "B", None),
        ];
        let g = group_dir(&t, &ctx());
        assert!(g[0].is_compilation);
        assert_eq!(g[0].artist_display, VARIOUS_ARTISTS);
        assert!(g[0].artists.is_empty());
    }

    #[test]
    fn album_artist_tag_wins_over_featured_track_artists() {
        let t = vec![
            track("/m/x", Some("Cowboy Carter"), "Beyoncé", Some("Beyoncé")),
            track(
                "/m/x",
                Some("Cowboy Carter"),
                "Beyoncé feat. Miley Cyrus",
                Some("Beyoncé"),
            ),
        ];
        let g = group_dir(&t, &ctx());
        assert_eq!(g[0].artist_display, "Beyoncé");
        assert!(!g[0].is_compilation);
    }

    #[test]
    fn various_artists_alias_marks_compilation() {
        let t = vec![track(
            "/m/v",
            Some("Verve Unmixed"),
            "A",
            Some("Artistes Divers"),
        )];
        let g = group_dir(&t, &ctx());
        assert!(g[0].is_compilation);
        assert_eq!(g[0].artist_display, VARIOUS_ARTISTS);
    }

    #[test]
    fn disc_folders_share_a_variant_with_their_parent() {
        let d1 = group_dir(
            &[track(
                "/m/10cc/Essential/Disc 1",
                Some("Essential"),
                "10cc",
                None,
            )],
            &ctx(),
        );
        let d2 = group_dir(
            &[track(
                "/m/10cc/Essential/Disc 2",
                Some("Essential"),
                "10cc",
                None,
            )],
            &ctx(),
        );
        assert_eq!(d1[0].variant_key, d2[0].variant_key);
        assert_eq!(d1[0].variant_dir, "/m/10cc/Essential");
    }

    #[test]
    fn disc_suffix_folders_share_a_variant() {
        let a = group_dir(
            &[track(
                "/m/SW/Songs in the Key of Life/Songs in the Key of Life Disc 1",
                Some("Songs in the Key of Life"),
                "Stevie Wonder",
                None,
            )],
            &ctx(),
        );
        let b = group_dir(
            &[track(
                "/m/SW/Songs in the Key of Life/Songs in the Key of Life Disc 2",
                Some("Songs in the Key of Life"),
                "Stevie Wonder",
                None,
            )],
            &ctx(),
        );
        assert_eq!(a[0].variant_key, b[0].variant_key);
        assert_eq!(a[0].variant_dir, "/m/SW/Songs in the Key of Life");
    }

    #[test]
    fn same_album_in_two_folders_is_one_album_two_variants() {
        let cd = group_dir(
            &[track(
                "/m/a/Out of Time [CD]",
                Some("Out Of Time"),
                "R.E.M.",
                None,
            )],
            &ctx(),
        );
        let hr = group_dir(
            &[track(
                "/m/q/Out of Time [24-88]",
                Some("Out of Time"),
                "R.E.M.",
                None,
            )],
            &ctx(),
        );
        assert_eq!(cd[0].key, hr[0].key);
        assert_ne!(cd[0].variant_key, hr[0].variant_key);
    }

    #[test]
    fn untagged_files_use_the_folder_name() {
        let mut t = track(
            "/m/R.E.M. - Out Of Time (1991) [24B-88.2kHz]",
            None,
            "",
            None,
        );
        t.artists.clear();
        let g = group_dir(&[t], &ctx());
        assert_eq!(g[0].title, "Out Of Time");
        assert_eq!(g[0].artist_display, "R.E.M.");
    }

    #[test]
    fn single_artist_tagged_as_various_is_that_artists_album() {
        let mut t: Vec<_> = (0..4)
            .map(|_| {
                track(
                    "/m/b/Heroes",
                    Some("\"Heroes\""),
                    "David Bowie",
                    Some("Various Artists"),
                )
            })
            .collect();
        t[0].compilation = true;
        let g = group_dir(&t, &ctx());
        assert!(!g[0].is_compilation);
        assert_eq!(g[0].artist_display, "David Bowie");
    }

    #[test]
    fn short_single_artist_compilation_is_left_alone() {
        let t: Vec<_> = (0..2)
            .map(|_| track("/m/c", Some("Two Hits"), "A", Some("Various Artists")))
            .collect();
        assert!(group_dir(&t, &ctx())[0].is_compilation);
    }

    #[test]
    fn untagged_tracks_join_the_folders_album() {
        let mut stray = track("/m/JJ/Steppin Out", None, "", None);
        stray.artists.clear();
        let t = vec![
            track(
                "/m/JJ/Steppin Out",
                Some("Steppin' Out"),
                "Joe Jackson",
                None,
            ),
            track(
                "/m/JJ/Steppin Out",
                Some("Steppin' Out"),
                "Joe Jackson",
                None,
            ),
            stray,
        ];
        let g = group_dir(&t, &ctx());
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].artist_display, "Joe Jackson");
        assert_eq!(g[0].tracks.len(), 3);
    }

    fn untagged(dir: &str) -> ScannedTrack {
        let mut t = track(dir, None, "", None);
        t.artists.clear();
        t
    }

    #[test]
    fn untagged_folders_take_artist_from_layout() {
        let g = group_dir(&[untagged("/m/Steely Dan/Aja")], &ctx());
        assert_eq!(
            (g[0].artist_display.as_str(), g[0].title.as_str()),
            ("Steely Dan", "Aja")
        );

        let g = group_dir(
            &[untagged(
                "/m/Pink Floyd \u{200e}- The Final Cut (1983) [FLAC]",
            )],
            &ctx(),
        );
        assert_eq!(
            (g[0].artist_display.as_str(), g[0].title.as_str()),
            ("Pink Floyd", "The Final Cut")
        );

        let g = group_dir(&[untagged("/m/David Bowie/1972 - Ziggy Stardust")], &ctx());
        assert_eq!(
            (g[0].artist_display.as_str(), g[0].title.as_str()),
            ("David Bowie", "Ziggy Stardust")
        );

        // Disc folders: the artist is above the album folder.
        let g = group_dir(
            &[untagged("/m/Stevie Wonder/Songs in the Key of Life/Disc 1")],
            &ctx(),
        );
        assert_eq!(g[0].artist_display, "Stevie Wonder");
    }

    #[test]
    fn a_root_is_never_an_artist() {
        let g = group_dir(&[untagged("/m/Loose Tracks")], &ctx());
        assert_eq!(g[0].artist_display, UNKNOWN_ARTIST);
    }

    #[test]
    fn folder_layout_is_ignored_when_tags_exist() {
        let t = track(
            "/m/Radio/Hitchhiker",
            Some("Hitchhiker's Guide - Primary Phase"),
            "",
            None,
        );
        let mut t = t;
        t.artists.clear();
        let g = group_dir(&[t], &ctx());
        assert_eq!(g[0].title, "Hitchhiker's Guide - Primary Phase");
        assert_eq!(g[0].artist_display, UNKNOWN_ARTIST);
    }

    #[test]
    fn no_artist_information_is_unknown_not_various() {
        let mut t = track("/m/Mystery", None, "", None);
        t.artists.clear();
        let g = group_dir(&[t], &ctx());
        assert_eq!(g[0].artist_display, UNKNOWN_ARTIST);
        assert!(!g[0].is_compilation);
    }

    #[test]
    fn two_albums_in_one_folder_stay_apart() {
        let t = vec![
            track("/m/loose", Some("One"), "A", None),
            track("/m/loose", Some("Two"), "A", None),
        ];
        assert_eq!(group_dir(&t, &ctx()).len(), 2);
    }

    #[test]
    fn year_mode_prefers_earliest_on_tie() {
        assert_eq!(mode_min([1999, 2001].into_iter()), Some(1999));
        assert_eq!(mode_min([2001, 2001, 1999].into_iter()), Some(2001));
    }
}
