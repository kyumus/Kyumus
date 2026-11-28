//! Shared app state handed to every page: the library, the scanner, the
//! content navigation stack, and change notification.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use adw::glib;
use adw::prelude::*;

use crate::db::{Db, Scanner};
use crate::pages;
use crate::playback::Playback;

pub type Ctx = Rc<Inner>;

pub struct Inner {
    pub db: Db,
    pub scanner: Scanner,
    pub player: Playback,
    pub window: adw::ApplicationWindow,
    /// Content-side navigation: section root, then album/artist pages.
    pub nav: adw::NavigationView,
    pub toasts: adw::ToastOverlay,
    listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
}

pub fn new(
    db: Db,
    scanner: Scanner,
    player: Playback,
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
) -> Ctx {
    Rc::new(Inner {
        db,
        scanner,
        player,
        window,
        nav,
        toasts,
        listeners: RefCell::default(),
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

    pub fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }

    pub fn error(&self, what: &str, e: &anyhow::Error) {
        eprintln!("{what}: {e:#}");
        self.toast(&format!("{what}: {e}"));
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

pub fn open_album(ctx: &Ctx, id: i64) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let start = Instant::now();
        match ctx.db.query(move |lib| lib.album(id)).await {
            Ok(Some(detail)) => {
                let page = pages::album::page(&ctx, detail);
                ctx.push(&page);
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
        qobux_library::AlbumScope::Genre(id),
        name,
        &format!("genre-{id}"),
    );
    ctx.push(&page);
}

pub fn debug_timing(what: &str, start: Instant) {
    if std::env::var_os("QOBUX_DEBUG").is_some() {
        eprintln!("{what}: {:.1?}", start.elapsed());
    }
}
