//! The heart: marks the playing track a favourite, or not, and the shared
//! way to change a favourite from anywhere (menus included), so every heart
//! and the Favourites list follow.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use kyumus_player::Event;

use crate::ctx::Ctx;
use crate::i18n::tr;

/// Marks the track at `path` a favourite, or not, then tells pages.
pub fn set(ctx: &Ctx, path: PathBuf, favourite: bool) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        match ctx
            .db
            .query(move |lib| lib.set_favourite(&path, favourite))
            .await
        {
            Ok(()) => ctx.playlists_changed(),
            Err(e) => ctx.error("Could not change the favourite", &e),
        }
    });
}

/// A heart for the playing track.
pub fn button(ctx: &Ctx) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::builder()
        .icon_name("kyumus-heart-outline-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular", "favourite-button"])
        .sensitive(false)
        .build();
    // Set while the button shows what's stored, so that isn't taken as a
    // click.
    let showing = Rc::new(Cell::new(false));
    let show = {
        let (ctx, b, showing) = (ctx.clone(), b.downgrade(), showing.clone());
        move || {
            let current = ctx.player.current().map(|(_, t)| t.path);
            let (ctx, b, showing) = (ctx.clone(), b.clone(), showing.clone());
            glib::spawn_future_local(async move {
                let fav = match current.clone() {
                    Some(p) => ctx
                        .db
                        .query(move |lib| lib.is_favourite(&p))
                        .await
                        .unwrap_or(false),
                    None => false,
                };
                let Some(b) = b.upgrade() else { return };
                // Only if it's still the same track.
                if ctx.player.current().map(|(_, t)| t.path) != current {
                    return;
                }
                showing.set(true);
                b.set_sensitive(current.is_some());
                b.set_active(fav);
                b.set_icon_name(heart(fav));
                b.set_tooltip_text(Some(&if fav {
                    tr("Remove from Favourites")
                } else {
                    tr("Add to Favourites")
                }));
                showing.set(false);
            });
        }
    };
    let show = Rc::new(show);
    {
        let (ctx, showing) = (ctx.clone(), showing.clone());
        b.connect_toggled(move |b| {
            b.set_icon_name(heart(b.is_active()));
            if showing.get() {
                return;
            }
            if let Some((_, t)) = ctx.player.current() {
                set(&ctx, t.path, b.is_active());
            }
        });
    }
    {
        let (show, weak) = (show.clone(), b.downgrade());
        ctx.player.connect(move |e| {
            if weak.upgrade().is_none() {
                return false;
            }
            if matches!(e, Event::Track(_)) {
                show();
            }
            true
        });
    }
    {
        let (show, weak) = (show.clone(), b.downgrade());
        ctx.on_playlists_changed(move || {
            let alive = weak.upgrade().is_some();
            if alive {
                show();
            }
            alive
        });
    }
    show();
    b
}

/// Filled once marked; an outline until then.
fn heart(favourite: bool) -> &'static str {
    if favourite {
        "kyumus-heart-symbolic"
    } else {
        "kyumus-heart-outline-symbolic"
    }
}
