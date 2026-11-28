//! Keyboard equivalents of dragging and the × button in reorderable lists
//! (the queue, playlists): Alt+Up/Down moves the focused row, Delete
//! removes it.
//!
//! One key controller sits on the list. Rows are registered when the
//! factory sets them up, so the focused row can be traced to its list item
//! without touching GTK's own row widgets.

use std::cell::RefCell;
use std::rc::Rc;

use adw::glib;
use adw::prelude::*;
use gtk::gdk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKey {
    Remove,
    Up,
    Down,
}

type Rows = Vec<(glib::WeakRef<gtk::Widget>, glib::WeakRef<gtk::ListItem>)>;

#[derive(Clone, Default)]
pub struct RowKeys {
    rows: Rc<RefCell<Rows>>,
}

impl RowKeys {
    /// Note a row (the list item's child) from the factory's setup.
    pub fn register(&self, row: &impl IsA<gtk::Widget>, item: &gtk::ListItem) {
        let mut rows = self.rows.borrow_mut();
        rows.retain(|(r, i)| r.upgrade().is_some() && i.upgrade().is_some());
        rows.push((
            row.upcast_ref::<gtk::Widget>().downgrade(),
            item.downgrade(),
        ));
    }

    /// Handle the keys on `list`; `f` gets the key and the focused row's
    /// position.
    pub fn attach(&self, list: &gtk::ListView, f: impl Fn(RowKey, u32) + 'static) {
        let keys = gtk::EventControllerKey::new();
        let rows = self.rows.clone();
        let weak = list.downgrade();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let alt = mods.contains(gdk::ModifierType::ALT_MASK);
            let action = match key {
                gdk::Key::Delete | gdk::Key::KP_Delete => RowKey::Remove,
                gdk::Key::Up | gdk::Key::KP_Up if alt => RowKey::Up,
                gdk::Key::Down | gdk::Key::KP_Down if alt => RowKey::Down,
                _ => return glib::Propagation::Proceed,
            };
            // The focused row widget holds our row as its child.
            let Some(row) = weak
                .upgrade()
                .and_then(|l| l.focus_child())
                .and_then(|c| c.first_child())
            else {
                return glib::Propagation::Proceed;
            };
            let item = rows
                .borrow()
                .iter()
                .find(|(r, _)| r.upgrade().as_ref() == Some(&row))
                .and_then(|(_, i)| i.upgrade());
            match item {
                Some(item) => {
                    f(action, item.position());
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        list.add_controller(keys);
    }
}

/// Where focus should go after `key` on row `pos` of a list `len` long.
pub fn focus_after(key: RowKey, pos: u32, len: u32) -> Option<u32> {
    match key {
        RowKey::Up => Some(pos.saturating_sub(1)),
        RowKey::Down => Some((pos + 1).min(len.saturating_sub(1))),
        RowKey::Remove => (len > 1).then(|| pos.min(len - 2)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_follows() {
        assert_eq!(focus_after(RowKey::Up, 0, 3), Some(0));
        assert_eq!(focus_after(RowKey::Down, 2, 3), Some(2));
        assert_eq!(focus_after(RowKey::Remove, 2, 3), Some(1));
        assert_eq!(focus_after(RowKey::Remove, 0, 1), None);
    }
}
