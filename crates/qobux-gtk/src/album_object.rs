use adw::glib;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::gdk;

mod imp {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::AlbumObject)]
    pub struct AlbumObject {
        #[property(get, set)]
        title: RefCell<String>,
        #[property(get, set)]
        artist: RefCell<String>,
        #[property(get, set, nullable)]
        cover: RefCell<Option<gdk::Texture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AlbumObject {
        const NAME: &'static str = "QobuxAlbumObject";
        type Type = super::AlbumObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for AlbumObject {}
}

glib::wrapper! {
    /// One album tile in the grid. `cover` starts empty and is filled in once
    /// the art has been decoded off the main thread.
    pub struct AlbumObject(ObjectSubclass<imp::AlbumObject>);
}

impl AlbumObject {
    pub fn new(artist: &str, title: &str) -> Self {
        glib::Object::builder()
            .property("artist", artist)
            .property("title", title)
            .build()
    }
}
