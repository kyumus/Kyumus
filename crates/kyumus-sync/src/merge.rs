//! Playlists edited on both sides.
//!
//! The desktop keeps, for each phone, the playlists as both last agreed
//! (the base). At the next sync each playlist is merged from three: the
//! base, the desktop's now, and the phone's now.
//!
//! - Tracks added on either side are kept. One added on the phone goes in
//!   after the track it follows there (or first, if it leads).
//! - A track removed on either side goes, wherever it is.
//! - The order otherwise is the desktop's.
//! - A name changed on the phone (and not on the desktop) is taken.
//! - A playlist made on the phone comes to the desktop as a new playlist.
//! - One deleted on the phone stops syncing, but the desktop keeps its
//!   copy: nothing the phone does deletes the desktop's playlists.
//! - One the desktop stops sending (or deletes) goes from the phone.
//!
//! Entries are sync IDs, so a playlist only ever holds tracks the desktop
//! sent; the phone leaves its own tracks out of what it reports.

use std::collections::{HashMap, HashSet};

use crate::wire::Playlist;

/// The result of merging a phone's playlists.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Merged {
    /// The desktop's playlists that change, made on the phone included
    /// (a playlist whose ID the desktop doesn't know).
    pub to_desktop: Vec<Playlist>,
    /// IDs the phone deleted: stop sending them (the desktop keeps them).
    pub unsync: Vec<String>,
    /// All the phone's synced playlists, as they now are. This is also the
    /// new base.
    pub to_phone: Vec<Playlist>,
}

/// Merges `phone`'s playlists with the `desktop`'s (those it sends this
/// phone), from their `base`.
pub fn playlists(base: &[Playlist], desktop: &[Playlist], phone: &[Playlist]) -> Merged {
    let by_id = |v: &[Playlist]| -> HashMap<String, Playlist> {
        v.iter().map(|p| (p.id.clone(), p.clone())).collect()
    };
    let (b, p) = (by_id(base), by_id(phone));
    let mut out = Merged::default();
    for d in desktop {
        match (b.get(&d.id), p.get(&d.id)) {
            (Some(base), Some(phone)) => {
                let entries = entries(&base.entries, &d.entries, &phone.entries);
                let name = if phone.name != base.name && d.name == base.name {
                    phone.name.clone()
                } else {
                    d.name.clone()
                };
                let merged = Playlist {
                    id: d.id.clone(),
                    name,
                    entries,
                };
                if merged != *d {
                    out.to_desktop.push(merged.clone());
                }
                out.to_phone.push(merged);
            }
            // Synced before, gone from the phone: deleted there.
            (Some(_), None) => out.unsync.push(d.id.clone()),
            // New to this phone.
            (None, _) => out.to_phone.push(d.clone()),
        }
    }
    let desktop_ids: HashSet<&str> = desktop.iter().map(|d| d.id.as_str()).collect();
    for ph in phone {
        // Made on the phone: never synced, unknown to the desktop. One the
        // desktop sent before (in the base) but sends no longer goes.
        if !desktop_ids.contains(ph.id.as_str()) && !b.contains_key(&ph.id) {
            out.to_desktop.push(ph.clone());
            out.to_phone.push(ph.clone());
        }
    }
    out
}

/// Merges one playlist's entries (see the module's rules). Repeats count:
/// a track in twice and removed once stays in once.
pub fn entries(base: &[String], desktop: &[String], phone: &[String]) -> Vec<String> {
    let removed_on_phone = minus(base, phone);
    let added_on_phone = minus(phone, base);
    // The desktop's list, less what the phone removed.
    let mut out = without(desktop, &removed_on_phone);
    // Then the phone's additions, each after the entry it follows there.
    let mut to_add = added_on_phone;
    for (i, e) in phone.iter().enumerate() {
        if !take(&mut to_add, e) {
            continue;
        }
        let after = phone[..i]
            .iter()
            .rev()
            .find_map(|prev| out.iter().rposition(|o| o == prev));
        let at = after.map_or(0, |a| a + 1);
        out.insert(at, e.clone());
    }
    out
}

/// `a` less `b`, as multisets, keeping `a`'s order.
fn minus(a: &[String], b: &[String]) -> Vec<String> {
    without(a, b)
}

fn without(a: &[String], remove: &[String]) -> Vec<String> {
    let mut remove = remove.to_vec();
    a.iter()
        .filter(|x| !take(&mut remove, x))
        .cloned()
        .collect()
}

/// Takes one `x` out of `v`, if there is one.
fn take(v: &mut Vec<String>, x: &str) -> bool {
    match v.iter().position(|y| y == x) {
        Some(i) => {
            v.remove(i);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    fn pl(id: &str, name: &str, e: &str) -> Playlist {
        Playlist {
            id: id.into(),
            name: name.into(),
            entries: l(e),
        }
    }

    #[test]
    fn additions_from_both_kept_and_removals_from_either_win() {
        // Desktop added x at the end and removed b; the phone added y after
        // c and removed d.
        let merged = entries(&l("a b c d"), &l("a c d x"), &l("a b c y"));
        assert_eq!(merged, l("a c y x"));
    }

    #[test]
    fn a_removal_wins_over_a_move() {
        // The desktop moved c first; the phone removed it.
        assert_eq!(entries(&l("a b c"), &l("c a b"), &l("a b")), l("a b"));
    }

    #[test]
    fn additions_keep_their_place_and_lead_when_first() {
        assert_eq!(entries(&l("a b"), &l("a b"), &l("z a q b")), l("z a q b"));
        // Following a track the desktop removed: after the one before it.
        assert_eq!(entries(&l("a b c"), &l("a c"), &l("a b n c")), l("a n c"));
    }

    #[test]
    fn repeats_count() {
        assert_eq!(entries(&l("a a b"), &l("a a b"), &l("a b")), l("a b"));
        assert_eq!(entries(&l("a"), &l("a"), &l("a a")), l("a a"));
    }

    #[test]
    fn unchanged_on_both_is_unchanged() {
        assert_eq!(entries(&l("a b c"), &l("a b c"), &l("a b c")), l("a b c"));
    }

    #[test]
    fn whole_playlists() {
        let base = [
            pl("p1", "Run", "a b"),
            pl("p2", "Gone on phone", "a"),
            pl("p3", "Dropped on desktop", "c"),
        ];
        let desktop = [
            pl("p1", "Run", "a b c"),
            pl("p2", "Gone on phone", "a"),
            pl("p4", "Newly sent", "d"),
        ];
        let phone = [
            pl("p1", "Morning run", "a b e"),
            pl("p3", "Dropped on desktop", "c"),
            pl("p9", "Made on phone", "a d"),
        ];
        let m = playlists(&base, &desktop, &phone);
        assert_eq!(m.unsync, ["p2"]);
        assert_eq!(
            m.to_desktop,
            [
                pl("p1", "Morning run", "a b e c"),
                pl("p9", "Made on phone", "a d")
            ]
        );
        assert_eq!(
            m.to_phone,
            [
                pl("p1", "Morning run", "a b e c"),
                pl("p4", "Newly sent", "d"),
                pl("p9", "Made on phone", "a d"),
            ]
        );
    }

    #[test]
    fn a_rename_on_the_desktop_wins() {
        let m = playlists(
            &[pl("p", "A", "x")],
            &[pl("p", "Desk", "x")],
            &[pl("p", "Phone", "x")],
        );
        assert_eq!(m.to_phone[0].name, "Desk");
        assert!(m.to_desktop.is_empty());
    }
}
