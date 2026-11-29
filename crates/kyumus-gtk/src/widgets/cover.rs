//! A square album cover. It always takes its full size, shows the album's
//! dominant colour until the art arrives, then fades the art in. Covers
//! already in memory appear at once with no fade.

use adw::glib;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, graphene, gsk};
use kyumus_library::ArtRef;

use crate::covers::{Covers, covers};

const FADE_MS: u32 = 220;

mod imp {
    use std::cell::{Cell, RefCell};

    use super::*;

    pub struct CoverImage {
        pub size: Cell<i32>,
        pub round: Cell<bool>,
        pub hash: RefCell<Option<String>>,
        pub texture: RefCell<Option<gdk::Texture>>,
        pub placeholder: Cell<gdk::RGBA>,
        pub alpha: Cell<f64>,
        pub pending: RefCell<Option<glib::JoinHandle<()>>>,
        pub fade: RefCell<Option<adw::TimedAnimation>>,
        /// Crossfade from the old art when the art changes.
        pub crossfade: Cell<bool>,
        /// The art being faded out.
        pub previous: RefCell<Option<gdk::Texture>>,
    }

    impl Default for CoverImage {
        fn default() -> Self {
            Self {
                size: Cell::new(180),
                round: Cell::new(false),
                hash: RefCell::default(),
                texture: RefCell::default(),
                placeholder: Cell::new(super::NO_ART),
                alpha: Cell::new(1.0),
                pending: RefCell::default(),
                fade: RefCell::default(),
                crossfade: Cell::new(false),
                previous: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CoverImage {
        const NAME: &'static str = "KyumusCoverImage";
        type Type = super::CoverImage;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("cover");
        }
    }

    impl ObjectImpl for CoverImage {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.connect_scale_factor_notify(|c| c.reload());
        }

        fn dispose(&self) {
            if let Some(h) = self.pending.take() {
                h.abort();
            }
        }
    }

    impl WidgetImpl for CoverImage {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let s = self.size.get();
            (s, s, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let side = w.min(h);
            let rect = graphene::Rect::new((w - side) / 2.0, (h - side) / 2.0, side, side);
            let radius = if self.round.get() {
                side / 2.0
            } else {
                super::RADIUS
            };
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, radius));
            snapshot.append_color(&self.placeholder.get(), &rect);
            if let Some(prev) = self.previous.borrow().as_ref() {
                snapshot.append_scaled_texture(prev, gsk::ScalingFilter::Linear, &rect);
            }
            if let Some(texture) = self.texture.borrow().as_ref() {
                let alpha = self.alpha.get();
                if alpha < 1.0 {
                    snapshot.push_opacity(alpha);
                }
                // Trilinear (mipmapped) when shrinking a lot keeps covers
                // crisp instead of aliased.
                let shrink = texture.width() as f32 > side * obj.scale_factor() as f32 * 1.5;
                let filter = if shrink {
                    gsk::ScalingFilter::Trilinear
                } else {
                    gsk::ScalingFilter::Linear
                };
                snapshot.append_scaled_texture(texture, filter, &rect);
                if alpha < 1.0 {
                    snapshot.pop();
                }
            }
            snapshot.pop();
        }
    }
}

/// Corner radius of square covers; matches `cover` in the stylesheet.
pub const RADIUS: f32 = 8.0;
/// Placeholder for albums without art.
const NO_ART: gdk::RGBA = gdk::RGBA::new(0.5, 0.5, 0.55, 0.18);

glib::wrapper! {
    pub struct CoverImage(ObjectSubclass<imp::CoverImage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

pub fn rgba([r, g, b]: [u8; 3]) -> gdk::RGBA {
    gdk::RGBA::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}

impl CoverImage {
    pub fn new(size: i32) -> Self {
        let c: Self = glib::Object::new();
        c.set_size(size);
        c
    }

    pub fn set_size(&self, size: i32) {
        if self.imp().size.replace(size) != size {
            self.queue_resize();
            self.reload();
        }
    }

    pub fn set_round(&self, round: bool) {
        self.imp().round.set(round);
        if round {
            self.add_css_class("round");
        } else {
            self.remove_css_class("round");
        }
        self.queue_draw();
    }

    /// The art shown now, if loaded.
    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    /// Crossfade from the old cover when the art changes (for covers that
    /// follow what's playing, not list cells that get reused).
    pub fn set_crossfade(&self, on: bool) {
        self.imp().crossfade.set(on);
    }

    /// Show `art`, or the no-art placeholder.
    pub fn set_art(&self, art: Option<&ArtRef>) {
        let imp = self.imp();
        let hash = art.map(|a| a.hash.clone());
        if imp.crossfade.get() && *imp.hash.borrow() != hash {
            // Finish any fade first: its end clears `previous`.
            if let Some(a) = imp.fade.take() {
                a.skip();
            }
            let old = if hash.is_some() && self.is_mapped() {
                imp.texture.borrow().clone()
            } else {
                None
            };
            imp.previous.replace(old);
        }
        imp.placeholder.set(
            art.and_then(|a| a.palette.colors.first().copied())
                .map_or(NO_ART, rgba),
        );
        if *imp.hash.borrow() == hash && imp.texture.borrow().is_some() {
            self.queue_draw();
            return;
        }
        imp.hash.replace(hash);
        self.reload();
    }

    fn reload(&self) {
        let imp = self.imp();
        if let Some(h) = imp.pending.take() {
            h.abort();
        }
        if let Some(a) = imp.fade.take() {
            a.skip();
        }
        let Some(hash) = imp.hash.borrow().clone() else {
            imp.texture.replace(None);
            self.queue_draw();
            return;
        };
        let size = Covers::size_for(imp.size.get() * self.scale_factor());
        let loader = covers();
        if let Some(t) = loader.cached(&hash, size) {
            imp.texture.replace(Some(t));
            if imp.previous.borrow().is_some() {
                self.fade_in();
            } else {
                imp.alpha.set(1.0);
                self.queue_draw();
            }
            return;
        }
        // Keep showing a lower-resolution copy if we have one.
        let fallback = kyumus_art::SIZES
            .iter()
            .find_map(|s| loader.cached(&hash, *s));
        let had_fallback = fallback.is_some();
        imp.texture.replace(fallback);
        if had_fallback && imp.previous.borrow().is_some() {
            self.fade_in();
        } else {
            imp.alpha.set(1.0);
            self.queue_draw();
        }

        let weak = self.downgrade();
        let handle = glib::spawn_future_local(async move {
            let texture = loader.load(hash.clone(), size).await;
            if let Some(cover) = weak.upgrade() {
                cover.loaded(&hash, texture, !had_fallback);
            }
        });
        imp.pending.replace(Some(handle));
    }

    fn loaded(&self, hash: &str, texture: Option<gdk::Texture>, fade: bool) {
        let imp = self.imp();
        imp.pending.take();
        if imp.hash.borrow().as_deref() != Some(hash) || texture.is_none() {
            return;
        }
        imp.texture.replace(texture);
        if !fade || !self.is_mapped() {
            imp.previous.replace(None);
            imp.alpha.set(1.0);
            self.queue_draw();
            return;
        }
        self.fade_in();
    }

    /// Fade the current texture in over the placeholder (or old art).
    /// Animations are skipped when the system asks for reduced motion.
    fn fade_in(&self) {
        let imp = self.imp();
        if let Some(a) = imp.fade.take() {
            a.skip();
        }
        imp.alpha.set(0.0);
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |v| {
            if let Some(c) = weak.upgrade() {
                c.imp().alpha.set(v);
                c.queue_draw();
            }
        });
        let anim = adw::TimedAnimation::new(self, 0.0, 1.0, FADE_MS, target);
        anim.set_easing(adw::Easing::EaseOutCubic);
        let weak = self.downgrade();
        anim.connect_done(move |_| {
            if let Some(c) = weak.upgrade() {
                c.imp().previous.replace(None);
                c.queue_draw();
            }
        });
        anim.play();
        imp.fade.replace(Some(anim));
    }
}
