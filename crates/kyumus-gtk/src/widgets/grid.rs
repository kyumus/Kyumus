//! Tile grids. Long lists (all albums, all artists) use a recycling
//! `GridView`, so only tiles near the viewport exist. Short ones inside a
//! scrolling page (an artist's albums) use a `WrapBox` of buttons.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};

use super::tile::Tile;

pub const TILE: i32 = 180;
pub const SMALL_TILE: i32 = 150;
/// The grid's side padding and each cell's (style.css: `gridview.tile-grid`).
const GRID_PADDING: i32 = 2 * 18;
const CELL_PADDING: i32 = 2 * 10;
/// Tiles grow to fill their columns, up to this much of their base size.
const MAX_GROWTH: f64 = 1.5;

/// The tile size that fills `width` with as many columns of at least `base`
/// as fit, rather than leaving the spare width between them.
fn fitted(width: i32, base: i32) -> i32 {
    let avail = width - GRID_PADDING;
    let cell = base + CELL_PADDING;
    if avail < cell {
        return base;
    }
    let columns = avail / cell;
    let size = avail / columns - CELL_PADDING;
    size.min((f64::from(base) * MAX_GROWTH) as i32)
}

/// A recycling grid over `store`, whose items are `BoxedAnyObject<T>`.
pub fn grid_view<T: 'static>(
    store: &gio::ListStore,
    size: i32,
    round: bool,
    show: fn(&Tile, &T),
    activate: impl Fn(&T) + 'static,
) -> gtk::GridView {
    let factory = gtk::SignalListItemFactory::new();
    let current = Rc::new(Cell::new(size));
    let c = current.clone();
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let tile = Tile::new(c.get(), round);
        // Centred when the size cap leaves its cell wider than the tile.
        tile.set_halign(gtk::Align::Center);
        // Remember the pressed (or focused) cover, so an album opened from
        // it can grow out of it.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let t = tile.downgrade();
        click.connect_pressed(move |_, _, _, _| {
            if let Some(t) = t.upgrade() {
                super::flight::set_origin(t.cover());
            }
        });
        tile.add_controller(click);
        item.set_child(Some(&tile));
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
    // Follow the visible width: the scrolled window's horizontal page.
    grid.connect_hadjustment_notify(move |grid| {
        let Some(adj) = grid.hadjustment() else {
            return;
        };
        let (grid, current) = (grid.downgrade(), current.clone());
        let fit = move |adj: &gtk::Adjustment| {
            let Some(grid) = grid.upgrade() else { return };
            let new = fitted(adj.page_size() as i32, size);
            if new == current.replace(new) {
                return;
            }
            // The page size changes while the grid is being allocated, when
            // a resize would be lost: resize the tiles once that is done.
            let grid = grid.downgrade();
            glib::idle_add_local_once(move || {
                let Some(grid) = grid.upgrade() else { return };
                let mut cell = grid.first_child();
                while let Some(c) = cell {
                    if let Some(tile) = c.first_child().and_downcast::<Tile>() {
                        tile.set_size(new);
                    }
                    cell = c.next_sibling();
                }
                grid.queue_resize();
            });
        };
        fit(&adj);
        adj.connect_page_size_notify(fit);
    });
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
        let t = tile.downgrade();
        button.connect_clicked(move |_| {
            if let Some(t) = t.upgrade() {
                super::flight::set_origin(t.cover());
            }
            activate(&item);
        });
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

#[cfg(test)]
mod tests {
    use super::fitted;

    #[test]
    fn tiles_grow_to_fill_their_columns() {
        // Narrower than one cell: the base size.
        assert_eq!(fitted(150, 180), 180);
        // 580 px: two columns of 272, so tiles of 252, not 180 with gaps.
        assert_eq!(fitted(580, 180), 252);
        // Wide: more columns rather than huge tiles.
        let size = fitted(1600, 180);
        assert!((180..=270).contains(&size));
        // Never past the cap, even with one wide column.
        assert_eq!(fitted(399, 180), 270);
    }
}
