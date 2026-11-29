//! The keyboard shortcuts window (main menu → Keyboard Shortcuts, Ctrl+?).

use adw::prelude::*;

use crate::i18n::{N_, tr};

const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        N_("General"),
        &[
            ("<Ctrl>f", N_("Search the library")),
            ("<Ctrl>o", N_("Add a music folder")),
            ("<Ctrl>r", N_("Rescan the library")),
            ("<Ctrl>comma", N_("Preferences")),
            ("<Ctrl>question", N_("Keyboard shortcuts")),
            ("<Ctrl>w", N_("Close the window")),
        ],
    ),
    (
        N_("Playback"),
        &[
            ("<Ctrl>space", N_("Play or pause")),
            ("<Ctrl>n", N_("Next track")),
            ("<Ctrl>b", N_("Previous track")),
            ("<Ctrl>l", N_("Show or hide lyrics")),
        ],
    ),
    (
        N_("Navigation"),
        &[
            ("<Alt>Left", N_("Go back")),
            ("Escape", N_("Clear the search")),
        ],
    ),
    (
        N_("Queue and Playlists"),
        &[
            ("<Alt>Up", N_("Move the track up")),
            ("<Alt>Down", N_("Move the track down")),
            ("Delete", N_("Remove the track")),
        ],
    ),
];

pub fn show(parent: &adw::ApplicationWindow) {
    let section = gtk::ShortcutsSection::builder()
        .section_name("main")
        .visible(true)
        .build();
    for (title, keys) in GROUPS {
        let group = gtk::ShortcutsGroup::builder().title(tr(title)).build();
        for (accel, what) in *keys {
            group.add_shortcut(
                &gtk::ShortcutsShortcut::builder()
                    .accelerator(*accel)
                    .title(tr(what))
                    .build(),
            );
        }
        section.add_group(&group);
    }
    let w = gtk::ShortcutsWindow::builder()
        .transient_for(parent)
        .modal(true)
        .build();
    w.add_section(&section);
    w.present();
}
