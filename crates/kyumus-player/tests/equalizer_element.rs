use gstreamer as gst;
use gstreamer::prelude::*;
use kyumus_player::{ELEMENT_NAME, Equalizer, NUM_BANDS, Preset};

/// Initialise GStreamer and create one equalizer before any test does. The
/// plugin registers its band type on first use, and that isn't thread-safe:
/// tests creating the first equalizer at once can crash the test process.
fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        gst::init().unwrap();
        gst::ElementFactory::make("equalizer-nbands")
            .build()
            .unwrap();
    });
}

fn make() -> gst::Element {
    gst::ElementFactory::make("equalizer-nbands")
        .name(ELEMENT_NAME)
        .property("num-bands", NUM_BANDS as u32)
        .build()
        .unwrap()
}

fn band(element: &gst::Element, i: usize) -> glib::Object {
    element
        .dynamic_cast_ref::<gst::ChildProxy>()
        .unwrap()
        .child_by_name(&format!("band{i}"))
        .unwrap()
}

use gstreamer::glib;

#[test]
fn element_is_found_by_name_after_rebuilds() {
    init();
    // A rebuilt pipeline creates a new element each time; the fixed name
    // must still find it.
    for _ in 0..3 {
        let bin = gst::Bin::new();
        bin.add(&make()).unwrap();
        assert!(bin.by_name(ELEMENT_NAME).is_some());
    }
}

#[test]
fn configure_sets_gain_freq_and_bandwidth_in_hz() {
    init();
    let element = make();
    let mut eq = Equalizer::new();
    eq.apply_preset(Preset::BassBoost);
    eq.configure_element(&element).unwrap();

    let b0 = band(&element, 0);
    assert!((b0.property::<f64>("gain") - 6.0).abs() < 1e-6);
    assert!((b0.property::<f64>("freq") - 31.0).abs() < 1e-6);
    // One octave around 31 Hz is about 21.9 Hz wide, not 1 Hz.
    let bw = b0.property::<f64>("bandwidth");
    assert!((bw - 31.0 / 2f64.sqrt()).abs() < 1e-3, "bandwidth {bw}");
}

#[test]
fn frequency_update_also_updates_bandwidth() {
    init();
    let element = make();
    let mut eq = Equalizer::new();
    eq.configure_element(&element).unwrap();
    eq.set_band_frequency(5, 2000.0);
    eq.update_band_frequency(&element, 5);

    let b5 = band(&element, 5);
    assert!((b5.property::<f64>("freq") - 2000.0).abs() < 1e-6);
    assert!((b5.property::<f64>("bandwidth") - 2000.0 / 2f64.sqrt()).abs() < 1e-3);
}
