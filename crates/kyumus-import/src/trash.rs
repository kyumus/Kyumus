//! Moving files and folders to the trash.
//!
//! Inside Flatpak the app sees music folders through the document portal
//! (`/run/flatpak/doc/…`), which hides the drive they're really on, so the
//! `trash` crate would fall back to a private trash inside the sandbox that
//! the file manager never shows. There, the desktop's Trash portal is used
//! instead: the item lands in the real trash for its drive. The portal is
//! one-way, so such items can't be restored by undo; the journal records
//! them as [`Done::TrashedOutside`] and the user restores them by hand.

use std::io;
use std::path::Path;

use crate::apply::Done;

/// Whether this process runs inside Flatpak.
fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// Ask the desktop's Trash portal to trash `path`.
fn portal_trash(path: &Path) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    // zbus runs its own small runtime per thread (its default), so this is
    // safe from the import's worker thread.
    zbus::block_on(async {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| e.to_string())?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Trash"),
                "TrashFile",
                &(zbus::Fd::from(&file),),
            )
            .await
            .map_err(|e| e.to_string())?;
        let result: u32 = reply.body().deserialize().map_err(|e| e.to_string())?;
        // 1 means trashed; 0 means the portal (or the file system) refused.
        if result == 1 {
            Ok(())
        } else {
            Err("the Trash portal refused".to_owned())
        }
    })
}

/// Move `path` to the trash, returning the journal step that records it.
pub(crate) fn delete(path: &Path) -> io::Result<Done> {
    if in_flatpak() {
        match portal_trash(path) {
            Ok(()) => {
                return Ok(Done::TrashedOutside {
                    path: path.to_owned(),
                });
            }
            Err(e) => {
                // Better the sandbox's own trash than failing the import.
                eprintln!(
                    "Trash portal failed for {}: {e}; using the app's own trash",
                    path.display()
                );
            }
        }
    }
    trash::delete(path).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(Done::Trashed {
        path: path.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to the session's real Trash portal; run by hand with
    /// `--ignored`. The file is on tmpfs, where trashing is refused, so
    /// this checks the call is well formed without filling a real trash.
    #[test]
    #[ignore]
    fn portal_call_is_well_formed() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let f = dir.path().join("x.txt");
        std::fs::write(&f, b"x").unwrap();
        match portal_trash(&f) {
            Ok(()) => assert!(!f.exists()),
            Err(e) => assert_eq!(e, "the Trash portal refused", "D-Bus error: {e}"),
        }
    }
}
