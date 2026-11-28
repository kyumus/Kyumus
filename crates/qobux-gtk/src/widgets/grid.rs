//! Tile grids. Long lists (all albums, all artists) use a recycling
//! `GridView`, so only tiles near the viewport exist. Short ones inside a
//! scrolling page (an artist's albums) use a `WrapBox` of buttons.

use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};

use super::tile::Tile;

pub const TILE: i32 = 180;
pub const SMALL_TILE: i32 = 150;

/// A recycling grid over `store`, whose items are `BoxedAnyObject<T>`.
pub fn grid_view<T: 'static>(
    store: &gio::ListStore,
    size: i32,
    round: bool,
    show: fn(&Tile, &T),
    activate: impl Fn(&T) + 'static,
) -> gtk::GridView {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        item.set_child(Some(&Tile::new(size, round)));
    });
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let (Some(tile), Some(obj)) = (
            item.child().and_downcast::<Tile>(),
            item.item().and_downcast::<glib::BoxedAnyObject>(),
        ) else {
            return;
        };
        show(&tile, &obj.borrow::<T>());
    });

    let grid = gtk::GridView::builder()
        .model(&gtk::NoSelection::new(Some(store.clone())))
        .factory(&factory)
        .min_columns(1)
        .max_columns(24)
        .single_click_activate(true)
        .css_classes(["tile-grid"])
        .build();
    grid.connect_activate(move |grid, pos| {
        if let Some(obj) = grid
            .model()
            .and_then(|m| m.item(pos))
            .and_downcast::<glib::BoxedAnyObject>()
        {
            activate(&obj.borrow::<T>());
        }
    });
    grid
}

/// Replace a store's contents with `items`.
pub fn fill<T: 'static>(store: &gio::ListStore, items: Vec<T>) {
    let objs: Vec<glib::BoxedAnyObject> =
        items.into_iter().map(glib::BoxedAnyObject::new).collect();
    store.splice(0, store.n_items(), &objs);
}

/// A non-scrolling wrap of tiles, for short lists inside a page.
pub fn wrap<T: 'static>(
    items: Vec<T>,
    size: i32,
    round: bool,
    show: fn(&Tile, &T),
    activate: impl Fn(&T) + 'static,
) -> adw::WrapBox {
    let wrap = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(18)
        .css_classes(["tile-wrap"])
        .build();
    let activate = Rc::new(activate);
    for item in items {
        let tile = Tile::new(size, round);
        show(&tile, &item);
        let button = gtk::Button::builder()
            .child(&tile)
            .css_classes(["flat", "tile-button"])
            .build();
        let activate = activate.clone();
        button.connect_clicked(move |_| activate(&item));
        wrap.append(&button);
    }
    wrap
}

/// A heading above a page section.
pub fn section_title(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(["title-3", "section-title"])
        .build()
}
