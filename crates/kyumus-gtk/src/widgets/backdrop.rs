//! The album page backdrop: the cover, blurred heavily and faded out
//! downwards, behind the hero area.

use adw::glib;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, graphene, gsk};

const HEIGHT: f32 = 620.0;
const BLUR: f64 = 64.0;

mod imp {
    use std::cell::{Cell, RefCell};

    use super::*;

    #[derive(Default)]
    pub struct Backdrop {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub strength: Cell<f32>,
        /// The old art while crossfading, and how far the new one is in.
        pub previous: RefCell<Option<gdk::Texture>>,
        pub mix: Cell<f64>,
        pub fade: RefCell<Option<adw::TimedAnimation>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Backdrop {
        const NAME: &'static str = "KyumusBackdrop";
        type Type = super::Backdrop;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("backdrop");
        }
    }

    impl ObjectImpl for Backdrop {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_can_target(false);
            self.strength.set(0.55);
            self.mix.set(1.0);
        }
    }

    impl WidgetImpl for Backdrop {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let texture = self.texture.borrow().clone();
            let previous = self.previous.borrow().clone();
            if texture.is_none() && previous.is_none() {
                return;
            }
            let obj = self.obj();
            let w = obj.width() as f32;
            let h = (obj.height() as f32).min(HEIGHT);
            let area = graphene::Rect::new(0.0, 0.0, w, h);

            // Mask: opaque at the top, gone by the bottom.
            snapshot.push_mask(gsk::MaskMode::Alpha);
            let s = self.strength.get();
            snapshot.append_linear_gradient(
                &area,
                &graphene::Point::new(0.0, 0.0),
                &graphene::Point::new(0.0, h),
                &[
                    gsk::ColorStop::new(0.0, gdk::RGBA::new(0.0, 0.0, 0.0, s)),
                    gsk::ColorStop::new(0.55, gdk::RGBA::new(0.0, 0.0, 0.0, s * 0.45)),
                    gsk::ColorStop::new(1.0, gdk::RGBA::new(0.0, 0.0, 0.0, 0.0)),
                ],
            );
            snapshot.pop();

            // Source: the cover, scaled to cover the area, blurred.
            snapshot.push_clip(&area);
            snapshot.push_blur(BLUR);
            let side = w.max(h) * 1.2;
            let cover = graphene::Rect::new((w - side) / 2.0, (h - side) / 2.0, side, side);
            let mix = self.mix.get();
            match (&previous, &texture) {
                (Some(old), Some(new)) if mix < 1.0 => {
                    snapshot.push_cross_fade(mix);
                    snapshot.append_scaled_texture(old, gsk::ScalingFilter::Linear, &cover);
                    snapshot.pop();
                    snapshot.append_scaled_texture(new, gsk::ScalingFilter::Linear, &cover);
                    snapshot.pop();
                }
                (Some(old), None) => {
                    snapshot.push_opacity(1.0 - mix);
                    snapshot.append_scaled_texture(old, gsk::ScalingFilter::Linear, &cover);
                    snapshot.pop();
                }
                (_, Some(new)) => {
                    snapshot.append_scaled_texture(new, gsk::ScalingFilter::Linear, &cover)
                }
                (None, None) => {}
            }
            snapshot.pop();
            snapshot.pop();
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Backdrop(ObjectSubclass<imp::Backdrop>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Backdrop {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Backdrop {
    /// Show `texture`, crossfading from the old one while visible.
    pub fn set_texture(&self, texture: Option<gdk::Texture>) {
        let imp = self.imp();
        if let Some(a) = imp.fade.take() {
            a.skip();
        }
        let old = imp.texture.replace(texture);
        if old.is_none() || !self.is_mapped() || old == *imp.texture.borrow() {
            imp.previous.replace(None);
            imp.mix.set(1.0);
            self.queue_draw();
            return;
        }
        imp.previous.replace(old);
        imp.mix.set(0.0);
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |v| {
            if let Some(b) = weak.upgrade() {
                b.imp().mix.set(v);
                b.queue_draw();
            }
        });
        let anim = adw::TimedAnimation::new(self, 0.0, 1.0, 600, target);
        anim.set_easing(adw::Easing::EaseInOutCubic);
        let weak = self.downgrade();
        anim.connect_done(move |_| {
            if let Some(b) = weak.upgrade() {
                b.imp().previous.replace(None);
                b.queue_draw();
            }
        });
        anim.play();
        imp.fade.replace(Some(anim));
    }

    /// Opacity at the top edge, 0–1. Lower in light mode, where a strong
    /// backdrop washes out text.
    pub fn set_strength(&self, s: f32) {
        self.imp().strength.set(s);
        self.queue_draw();
    }
}
