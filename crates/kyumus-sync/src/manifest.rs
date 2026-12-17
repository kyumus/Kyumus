//! What a sync changes on the phone's files: the desktop's list of what
//! should be there, against the phone's report of what is.
//!
//! - A file the desktop no longer wants is deleted.
//! - One that is right but in the wrong place (its album was renamed, or a
//!   better copy has new file names) is moved, not sent again.
//! - One whose contents changed (a better copy, new tags) is sent again.
//! - One missing is sent, resuming a part-received copy of the same
//!   contents where it stopped.
//!
//! Files are known by sync ID, which the desktop keeps for a file across
//! renames; contents by hash.

use std::collections::{HashMap, HashSet};

use crate::paths;
use crate::wire::{HaveFile, Move, PartialFile, SendFile};
use crate::{Error, Result};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FilePlan {
    pub delete: Vec<String>,
    pub moves: Vec<Move>,
    /// With where to start each: past the part already received.
    pub send: Vec<(SendFile, u64)>,
}

impl FilePlan {
    /// Bytes still to send.
    pub fn bytes(&self) -> u64 {
        self.send.iter().map(|(f, from)| f.size - from).sum()
    }
}

/// Plans the phone's files. Fails if `wanted` itself is wrong: two files
/// with one ID or one path, or an unsafe path.
pub fn plan(wanted: &[SendFile], have: &[HaveFile], partial: &[PartialFile]) -> Result<FilePlan> {
    let mut ids = HashSet::new();
    let mut paths_seen = HashSet::new();
    for w in wanted {
        paths::check(&w.path)?;
        if !ids.insert(&w.sync_id) {
            return Err(Error::Protocol(format!("{} wanted twice", w.sync_id)));
        }
        if !paths_seen.insert(w.path.to_lowercase()) {
            // Lower case: FAT and exFAT ignore case.
            return Err(Error::Protocol(format!("two files at {}", w.path)));
        }
    }
    let wanted_by_id: HashMap<&str, &SendFile> =
        wanted.iter().map(|w| (w.sync_id.as_str(), w)).collect();
    let mut plan = FilePlan::default();
    let mut placed = HashSet::new();
    for h in have {
        match wanted_by_id.get(h.sync_id.as_str()) {
            Some(w) if w.hash == h.hash && w.size == h.size && !placed.contains(&h.sync_id) => {
                placed.insert(h.sync_id.clone());
                if w.path != h.path {
                    plan.moves.push(Move {
                        sync_id: h.sync_id.clone(),
                        from: h.path.clone(),
                        to: w.path.clone(),
                    });
                }
            }
            // Unwanted, changed, or a second copy: it goes. A changed one
            // at the same path is simply replaced when it arrives.
            Some(w) if w.path == h.path && !placed.contains(&h.sync_id) => {}
            _ => plan.delete.push(h.path.clone()),
        }
    }
    let received: HashMap<(&str, &str), u64> = partial
        .iter()
        .map(|p| ((p.sync_id.as_str(), p.hash.as_str()), p.received))
        .collect();
    for w in wanted {
        if placed.contains(&w.sync_id) {
            continue;
        }
        let from = received
            .get(&(w.sync_id.as_str(), w.hash.as_str()))
            .copied()
            .filter(|n| *n <= w.size)
            .unwrap_or(0);
        plan.send.push((w.clone(), from));
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(id: &str, path: &str, hash: &str) -> SendFile {
        SendFile {
            sync_id: id.into(),
            path: path.into(),
            size: 100,
            hash: hash.into(),
        }
    }

    fn have(id: &str, path: &str, hash: &str) -> HaveFile {
        HaveFile {
            sync_id: id.into(),
            path: path.into(),
            size: 100,
            hash: hash.into(),
        }
    }

    #[test]
    fn keeps_moves_replaces_deletes_and_sends() {
        let wanted = [
            want("a", "X/Y/1.flac", "h1"),          // there already
            want("b", "X/Y (Deluxe)/2.flac", "h2"), // album renamed
            want("c", "X/Y/3.flac", "h3new"),       // new tags
            want("d", "X/Y/4.flac", "h4"),          // new
        ];
        let had = [
            have("a", "X/Y/1.flac", "h1"),
            have("b", "X/Y/2.flac", "h2"),
            have("c", "X/Y/3.flac", "h3old"),
            have("z", "Old/Gone/9.flac", "h9"), // no longer wanted
        ];
        let p = plan(&wanted, &had, &[]).unwrap();
        assert_eq!(p.delete, ["Old/Gone/9.flac"]);
        assert_eq!(
            p.moves,
            [Move {
                sync_id: "b".into(),
                from: "X/Y/2.flac".into(),
                to: "X/Y (Deluxe)/2.flac".into()
            }]
        );
        let sent: Vec<&str> = p.send.iter().map(|(f, _)| f.sync_id.as_str()).collect();
        assert_eq!(sent, ["c", "d"]);
        assert_eq!(p.bytes(), 200);
    }

    #[test]
    fn a_changed_file_somewhere_else_is_deleted_and_sent() {
        let p = plan(
            &[want("a", "New/1.flac", "h2")],
            &[have("a", "Old/1.flac", "h1")],
            &[],
        )
        .unwrap();
        assert_eq!(p.delete, ["Old/1.flac"]);
        assert_eq!(p.send.len(), 1);
        assert!(p.moves.is_empty());
    }

    #[test]
    fn resumes_only_the_same_contents() {
        let wanted = [want("a", "A/1.flac", "h1"), want("b", "A/2.flac", "h2")];
        let partial = [
            PartialFile {
                sync_id: "a".into(),
                hash: "h1".into(),
                received: 40,
            },
            // Part of an older version of b: start again.
            PartialFile {
                sync_id: "b".into(),
                hash: "old".into(),
                received: 70,
            },
        ];
        let p = plan(&wanted, &[], &partial).unwrap();
        assert_eq!(p.send[0].1, 40);
        assert_eq!(p.send[1].1, 0);
        assert_eq!(p.bytes(), 160);
    }

    #[test]
    fn a_wrong_list_is_refused() {
        assert!(
            plan(
                &[want("a", "A/1.flac", "h"), want("a", "A/2.flac", "h")],
                &[],
                &[]
            )
            .is_err()
        );
        assert!(
            plan(
                &[want("a", "A/1.flac", "h"), want("b", "a/1.FLAC", "h")],
                &[],
                &[]
            )
            .is_err()
        );
        assert!(plan(&[want("a", "../1.flac", "h")], &[], &[]).is_err());
    }

    #[test]
    fn a_duplicate_on_the_phone_goes() {
        let p = plan(
            &[want("a", "A/1.flac", "h")],
            &[have("a", "A/1.flac", "h"), have("a", "B/1.flac", "h")],
            &[],
        )
        .unwrap();
        assert_eq!(p.delete, ["B/1.flac"]);
        assert!(p.send.is_empty() && p.moves.is_empty());
    }
}
