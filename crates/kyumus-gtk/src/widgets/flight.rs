//! The cover "flight": opening an album from a grid, its cover grows from
//! the tile into the album page's hero while the page fades in.
//!
//! A transparent layer over the whole window draws the moving cover. Grids
//! note which cover was pressed ([`set_origin`]); opening an album soon
//! after takes it ([`take_origin`]). With animations turned off (reduced
//! motion), albums open with the normal page transition.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use adw::glib;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, graphene, gsk};

use super::cover::{CoverImage, RADIUS};

const DURATION_MS: u32 = 380;
/// Widget name of the album page's hero cover.
pub const HERO_NAME: &str = "album-hero";

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FlightLayer {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub rect: Cell<(f32, f32, f32, f32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FlightLayer {
        const NAME: &'static str = "KyumusFlightLayer";
        type Type = super::FlightLayer;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for FlightLayer {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_can_target(false);
            self.obj().set_can_focus(false);
        }
    }

    impl WidgetImpl for FlightLayer {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(t) = self.texture.borrow().clone() else {
                return;
            };
            let (x, y, w, h) = self.rect.get();
            let rect = graphene::Rect::new(x, y, w, h);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, RADIUS));
            snapshot.append_scaled_texture(&t, gsk::ScalingFilter::Linear, &rect);
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct FlightLayer(ObjectSubclass<imp::FlightLayer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for FlightLayer {
    fn default() -> Self {
        glib::Object::new()
    }
}

thread_local! {
    static LAYER: RefCell<Option<glib::WeakRef<FlightLayer>>> = const { RefCell::new(None) };
    static ORIGIN: RefCell<Option<(glib::WeakRef<CoverImage>, Instant)>> =
        const { RefCell::new(None) };
}

pub fn init(layer: &FlightLayer) {
    LAYER.with(|l| l.replace(Some(layer.downgrade())));
}

/// The cover the user just pressed or focused.
pub fn set_origin(cover: &CoverImage) {
    ORIGIN.with(|o| o.replace(Some((cover.downgrade(), Instant::now()))));
}

/// The origin cover, if it was set in the last second and can fly.
pub fn take_origin() -> Option<CoverImage> {
    let (weak, at) = ORIGIN.with(|o| o.take())?;
    if at.elapsed() > Duration::from_secs(1) {
        return None;
    }
    let cover = weak.upgrade()?;
    if std::env::var_os("KYUMUS_DEBUG").is_some() {
        eprintln!(
            "flight origin: mapped {} art {} animations {}",
            cover.is_mapped(),
            cover.texture().is_some(),
            animations_on()
        );
    }
    (cover.is_mapped() && cover.texture().is_some() && animations_on()).then_some(cover)
}

pub fn animations_on() -> bool {
    gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

fn find_named(w: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if w.widget_name() == name {
        return Some(w.clone());
    }
    let mut c = w.first_child();
    while let Some(child) = c {
        if let Some(found) = find_named(&child, name) {
            return Some(found);
        }
        c = child.next_sibling();
    }
    None
}

fn bounds(w: &impl IsA<gtk::Widget>, layer: &FlightLayer) -> Option<(f32, f32, f32, f32)> {
    let b = w.compute_bounds(layer)?;
    (b.width() > 0.0).then(|| (b.x(), b.y(), b.width(), b.height()))
}

/// Fly `from`'s art to the hero cover of `page`, which has just been shown
/// without a transition.
pub fn fly(from: &CoverImage, page: &adw::NavigationPage) {
    let Some(layer) = LAYER.with(|l| l.borrow().as_ref().and_then(|w| w.upgrade())) else {
        return;
    };
    let (Some(texture), Some(start)) = (from.texture(), bounds(from, &layer)) else {
        return;
    };
    // The cover is square: fly its square, not the tile around it.
    let side = start.2.min(start.3);
    let start = (
        start.0 + (start.2 - side) / 2.0,
        start.1 + (start.3 - side) / 2.0,
        side,
        side,
    );
    page.set_opacity(0.0);
    let hero = find_named(page.upcast_ref(), HERO_NAME);
    if let Some(h) = &hero {
        h.set_opacity(0.0);
    }
    let imp = layer.imp();
    imp.texture.replace(Some(texture));
    imp.rect.set(start);
    layer.queue_draw();

    // Wait for the page's first layout to know where the hero is.
    let page = page.clone();
    let frames = Cell::new(0u32);
    page.add_tick_callback(move |page, _| {
        let found = hero.as_ref().and_then(|h| bounds(h, &layer));
        frames.set(frames.get() + 1);
        if found.is_none() && frames.get() < 10 {
            return glib::ControlFlow::Continue;
        }
        let end = found.unwrap_or(start);
        if std::env::var_os("KYUMUS_DEBUG").is_some() {
            eprintln!("flight: {start:?} -> {end:?}");
        }
        let (layer2, page2) = (layer.clone(), page.clone());
        let target = adw::CallbackAnimationTarget::new(move |t| {
            let t = t as f32;
            let lerp = |a: f32, b: f32| a + (b - a) * t;
            layer2.imp().rect.set((
                lerp(start.0, end.0),
                lerp(start.1, end.1),
                lerp(start.2, end.2),
                lerp(start.3, end.3),
            ));
            layer2.queue_draw();
            page2.set_opacity(f64::from((t * 1.6).min(1.0)));
        });
        let anim = adw::TimedAnimation::new(&layer, 0.0, 1.0, DURATION_MS, target);
        anim.set_easing(adw::Easing::EaseOutCubic);
        let (layer3, page3, hero3) = (layer.clone(), page.clone(), hero.clone());
        anim.connect_done(move |_| {
            layer3.imp().texture.replace(None);
            layer3.queue_draw();
            page3.set_opacity(1.0);
            if let Some(h) = &hero3 {
                h.set_opacity(1.0);
            }
        });
        anim.play();
        glib::ControlFlow::Break
    });
}
