//! Shared app state handed to every page: the library, the scanner, the
//! content navigation stack, and change notification.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use adw::glib;
use adw::prelude::*;

use crate::db::{Db, Scanner};
use crate::i18n::tr;
use crate::pages;
use crate::playback::Playback;

pub type Ctx = Rc<Inner>;

pub struct Inner {
    pub db: Db,
    pub scanner: Scanner,
    pub player: Playback,
    /// Where settings, journals and the index live.
    pub data_dir: PathBuf,
    pub import: RefCell<crate::import_settings::ImportSettings>,
    pub window: adw::ApplicationWindow,
    /// Content-side navigation: section root, then album/artist pages.
    pub nav: adw::NavigationView,
    pub toasts: adw::ToastOverlay,
    pub phones: crate::phone_ui::Phones,
    listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    playlist_listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    tag_listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
}

pub fn new(
    db: Db,
    scanner: Scanner,
    player: Playback,
    data_dir: PathBuf,
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
) -> Ctx {
    Rc::new(Inner {
        db,
        scanner,
        player,
        import: RefCell::new(crate::import_settings::ImportSettings::load(&data_dir)),
        data_dir,
        window,
        nav,
        toasts,
        phones: crate::phone_ui::Phones::default(),
        listeners: RefCell::default(),
        playlist_listeners: RefCell::default(),
        tag_listeners: RefCell::default(),
    })
}

impl Inner {
    /// Call `f` whenever the library changes. `f` returns false once its
    /// page is gone, which unregisters it.
    pub fn on_library_changed(&self, f: impl Fn() -> bool + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    pub fn library_changed(&self) {
        // Listeners may register new listeners, so run them unborrowed.
        let current = self.listeners.take();
        let kept: Vec<_> = current.into_iter().filter(|f| f()).collect();
        let mut listeners = self.listeners.borrow_mut();
        let added = std::mem::replace(&mut *listeners, kept);
        listeners.extend(added);
    }

    /// Call `f` whenever a playlist is made, changed or deleted, until it
    /// returns false.
    pub fn on_playlists_changed(&self, f: impl Fn() -> bool + 'static) {
        self.playlist_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn playlists_changed(&self) {
        let current = self.playlist_listeners.take();
        let kept: Vec<_> = current.into_iter().filter(|f| f()).collect();
        let mut listeners = self.playlist_listeners.borrow_mut();
        let added = std::mem::replace(&mut *listeners, kept);
        listeners.extend(added);
    }

    /// Call `f` whenever personal tags change (made, renamed, deleted, or
    /// put on or taken off an album), until it returns false.
    pub fn on_tags_changed(&self, f: impl Fn() -> bool + 'static) {
        self.tag_listeners.borrow_mut().push(Box::new(f));
    }

    pub fn tags_changed(&self) {
        let current = self.tag_listeners.take();
        let kept: Vec<_> = current.into_iter().filter(|f| f()).collect();
        let mut listeners = self.tag_listeners.borrow_mut();
        let added = std::mem::replace(&mut *listeners, kept);
        listeners.extend(added);
    }

    /// Push a page unless the same one is already on top.
    pub fn push_page(&self, page: &adw::NavigationPage) {
        self.push(page);
    }

    /// Show `text`, translated if it's in the catalog.
    pub fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(&tr(text)));
    }

    /// "What failed: why", with `what` translated.
    pub fn error(&self, what: &str, e: &anyhow::Error) {
        crate::diag::error(&format!("{what}: {e:#}"));
        self.toasts.add_toast(adw::Toast::new(&format!(
            "{}: {}",
            tr(what),
            glib::markup_escape_text(&e.to_string())
        )));
    }

    /// Point playlist entries at files a change moved (or, after `undo`,
    /// moved back).
    pub fn relink(&self, j: &kyumus_import::Journal, undo: bool) {
        let mut moves = j.moves();
        if moves.is_empty() {
            return;
        }
        if undo {
            moves = moves.into_iter().map(|(a, b)| (b, a)).collect();
        }
        let db = self.db.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = db.write(move |lib| lib.relink(&moves)).await {
                crate::diag::warn(&format!("could not update playlists after a move: {e:#}"));
            }
        });
    }

    /// After an undo: name what is still in the desktop's trash (sent
    /// there through the Trash portal, which can't take it back out).
    pub fn trash_note(&self, j: &kyumus_import::Journal) {
        let left = j.left_in_trash();
        if left.is_empty() {
            return;
        }
        let names: Vec<String> = left
            .iter()
            .map(|p| format!("• {}", p.file_name().unwrap_or_default().to_string_lossy()))
            .collect();
        let dialog = adw::AlertDialog::builder()
            .heading(crate::i18n::tr("Restore from the Trash"))
            .body(crate::i18n::trf(
                "To finish undoing, restore these from your Trash:\n\n{names}",
                &[("names", &names.join("\n"))],
            ))
            .build();
        dialog.add_response("close", &crate::i18n::tr("Close"));
        dialog.add_response("open", &crate::i18n::tr("Open Trash"));
        dialog.set_default_response(Some("open"));
        dialog.connect_response(None, |d, response| {
            if response == "open" {
                let window = d.root().and_downcast::<gtk::Window>();
                gtk::UriLauncher::new("trash:///").launch(
                    window.as_ref(),
                    gtk::gio::Cancellable::NONE,
                    |r| {
                        if let Err(e) = r {
                            crate::diag::warn(&format!("could not open the Trash: {e}"));
                        }
                    },
                );
            }
        });
        dialog.present(Some(&self.window));
    }

    /// Push a page unless the same one is already on top.
    fn push(&self, page: &adw::NavigationPage) {
        let tag = page.tag();
        if tag.is_some() && self.nav.visible_page().and_then(|p| p.tag()) == tag {
            return;
        }
        self.nav.push(page);
    }
}

pub fn add_toast(ctx: &Ctx, toast: adw::Toast) {
    ctx.toasts.add_toast(toast);
}

pub fn open_album(ctx: &Ctx, id: i64) {
    open_album_page(ctx, id, false);
}

/// Open an album. With `refresh`, an album page on top of the stack (the
/// one just edited) is swapped for the new one rather than stacked on.
pub fn open_album_page(ctx: &Ctx, id: i64, refresh: bool) {
    // Grow the album's cover out of the tile it was opened from.
    let origin = if refresh {
        None
    } else {
        crate::widgets::flight::take_origin()
    };
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let start = Instant::now();
        match ctx.db.query(move |lib| lib.album(id)).await {
            Ok(Some(detail)) => {
                let page = pages::album::page(&ctx, detail);
                let top = ctx.nav.visible_page();
                let on_album = top
                    .as_ref()
                    .and_then(|p| p.tag())
                    .is_some_and(|t| t.starts_with("album-"));
                if refresh && on_album {
                    let mut stack: Vec<adw::NavigationPage> = ctx
                        .nav
                        .navigation_stack()
                        .iter::<adw::NavigationPage>()
                        .flatten()
                        .collect();
                    stack.pop();
                    stack.push(page);
                    ctx.nav.replace(&stack);
                } else if let Some(from) = origin.filter(|o| o.is_mapped()) {
                    ctx.nav.set_animate_transitions(false);
                    ctx.push(&page);
                    ctx.nav.set_animate_transitions(true);
                    crate::widgets::flight::fly(&from, &page);
                } else if !refresh {
                    ctx.push(&page);
                }
                debug_timing("album page", start);
            }
            Ok(None) => ctx.toast("That album is no longer in the library"),
            Err(e) => ctx.error("Could not open the album", &e),
        }
    });
}

pub fn open_artist(ctx: &Ctx, id: i64) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let start = Instant::now();
        match pages::artist::page(&ctx, id).await {
            Ok(Some(page)) => {
                ctx.push(&page);
                debug_timing("artist page", start);
            }
            Ok(None) => ctx.toast("That artist is no longer in the library"),
            Err(e) => ctx.error("Could not open the artist", &e),
        }
    });
}

pub fn open_genre(ctx: &Ctx, id: i64, name: &str) {
    let page = pages::albums::page(
        ctx,
        kyumus_library::AlbumScope::Genre(id),
        name,
        &format!("genre-{id}"),
    );
    ctx.push(&page);
}

pub fn debug_timing(what: &str, start: Instant) {
    if std::env::var_os("KYUMUS_DEBUG").is_some() {
        eprintln!("{what}: {:.1?}", start.elapsed());
    }
}
