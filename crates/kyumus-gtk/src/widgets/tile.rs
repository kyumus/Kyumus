//! A grid tile: cover, then one or two lines of caption. Used for albums,
//! artists (round) and genres.

use adw::glib;
use adw::prelude::*;
use adw::subclass::prelude::*;
use kyumus_library::{AlbumSummary, ArtRef, ArtistSummary, GenreSummary, TagSummary};

use super::cover::CoverImage;

mod imp {
    use std::cell::OnceCell;

    use super::*;

    #[derive(Default)]
    pub struct Tile {
        pub cover: OnceCell<CoverImage>,
        pub title: OnceCell<gtk::Label>,
        pub subtitle: OnceCell<gtk::Label>,
        pub badge: OnceCell<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Tile {
        const NAME: &'static str = "KyumusTile";
        type Type = super::Tile;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Tile {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_orientation(gtk::Orientation::Vertical);
            obj.set_halign(gtk::Align::Start);
            obj.set_spacing(2);
            obj.add_css_class("tile");

            let cover = CoverImage::new(180);
            cover.set_margin_bottom(6);
            // max_width_chars(1): captions never widen the tile past its cover.
            let title = gtk::Label::builder()
                .xalign(0.0)
                .max_width_chars(1)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["tile-title"])
                .build();
            let subtitle = gtk::Label::builder()
                .xalign(0.0)
                .max_width_chars(1)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["dim-label", "caption"])
                .build();
            let badge = gtk::Label::builder()
                .css_classes(["quality-badge", "hires"])
                .valign(gtk::Align::Center)
                .visible(false)
                .build();
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            line.append(&subtitle);
            line.append(&badge);

            obj.append(&cover);
            obj.append(&title);
            obj.append(&line);
            let _ = self.cover.set(cover);
            let _ = self.title.set(title);
            let _ = self.subtitle.set(subtitle);
            let _ = self.badge.set(badge);
        }
    }

    impl WidgetImpl for Tile {}
    impl BoxImpl for Tile {}
}

glib::wrapper! {
    pub struct Tile(ObjectSubclass<imp::Tile>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Tile {
    pub fn new(size: i32, round: bool) -> Self {
        let t: Self = glib::Object::new();
        t.cover().set_size(size);
        t.cover().set_round(round);
        t.set_width_request(size);
        if round {
            t.title().set_xalign(0.5);
            t.subtitle().set_xalign(0.5);
            t.add_css_class("round");
        }
        t
    }

    pub fn cover(&self) -> &CoverImage {
        self.imp().cover.get().expect("constructed")
    }

    fn title(&self) -> &gtk::Label {
        self.imp().title.get().expect("constructed")
    }

    fn subtitle(&self) -> &gtk::Label {
        self.imp().subtitle.get().expect("constructed")
    }

    fn badge(&self) -> &gtk::Label {
        self.imp().badge.get().expect("constructed")
    }

    pub fn set_size(&self, size: i32) {
        self.cover().set_size(size);
        self.set_width_request(size);
    }

    pub fn show(&self, title: &str, subtitle: &str, art: Option<&ArtRef>, badge: Option<&str>) {
        self.title().set_label(title);
        self.subtitle().set_label(subtitle);
        self.subtitle().set_visible(!subtitle.is_empty());
        self.badge().set_visible(badge.is_some());
        self.badge().set_label(badge.unwrap_or_default());
        self.badge().set_tooltip_text(None);
        self.cover().set_art(art);
        self.set_tooltip_text(Some(&if subtitle.is_empty() {
            title.to_owned()
        } else {
            format!("{title}\n{subtitle}")
        }));
    }

    pub fn show_album(&self, a: &AlbumSummary) {
        let badge = a
            .best
            .is_hi_res()
            .then(|| crate::format::short_quality(&a.best));
        self.show(&a.title, &a.artist, a.art.as_ref(), badge.as_deref());
        if badge.is_some() {
            // "24/96" alone means little to someone new to hi-res.
            self.badge().set_tooltip_text(Some(&format!(
                "{}: {}",
                crate::i18n::tr("Hi-Res"),
                a.best
            )));
        }
    }

    pub fn show_artist(&self, a: &ArtistSummary) {
        self.show(
            &a.name,
            &crate::format::count(a.albums, "album"),
            a.art.as_ref(),
            None,
        );
    }

    pub fn show_tag(&self, t: &TagSummary) {
        self.show(
            &t.name,
            &crate::format::count(t.albums, "album"),
            t.art.as_ref(),
            None,
        );
    }

    pub fn show_genre(&self, g: &GenreSummary) {
        self.show(
            &g.name,
            &crate::format::count(g.albums, "album"),
            g.art.as_ref(),
            None,
        );
    }
}
