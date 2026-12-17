//! The equalizer in the desktop's pipeline. The filter itself is
//! `kyumus_dsp::equalizer`, a port of GStreamer's `equalizer-nbands`, which
//! this used to be; its test here checks the two against each other.
//!
//! Standard output only: bypassed entirely in bit-perfect modes. When
//! enabled, the output bin has a capsfilter that takes what
//! `equalizer-nbands` took (16-bit, 32-bit float or 64-bit float, in that
//! order of preference), so the format agreed is as before, and a probe on
//! it filters the samples in place.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;
use kyumus_dsp::equalizer::Filter;
pub use kyumus_dsp::equalizer::{
    Band, DEFAULT_FREQUENCIES, Equalizer, FREQ_MAX, FREQ_MIN, GAIN_MAX, GAIN_MIN, NUM_BANDS, Preset,
};
use kyumus_dsp::sample::Sample;

/// Name of the capsfilter the probe sits on, so the engine can tell the
/// stage is there.
pub const ELEMENT_NAME: &str = "kyumus-eq";

/// The formats `equalizer-nbands` accepted, in its order.
pub(crate) fn caps() -> gst::Caps {
    gst::Caps::builder("audio/x-raw")
        .field("format", gst::List::new(["S16LE", "F32LE", "F64LE"]))
        .field("layout", "interleaved")
        .build()
}

/// The bands, shared between the engine (main thread) and the probe
/// (streaming thread).
#[derive(Default)]
pub(crate) struct Shared {
    bands: Mutex<[Band; NUM_BANDS]>,
    /// Bumped on every change, so the probe picks it up once.
    version: AtomicU64,
}

impl Shared {
    pub fn set(&self, bands: &[Band; NUM_BANDS]) {
        *self.bands.lock().unwrap_or_else(|e| e.into_inner()) = *bands;
        self.version.fetch_add(1, Ordering::Release);
    }

    fn bands(&self) -> [Band; NUM_BANDS] {
        *self.bands.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Filter the audio leaving `pad` (the capsfilter's source).
    pub fn attach(self: &Arc<Self>, pad: &gst::Pad) {
        let shared = self.clone();
        let state = Mutex::new(ProbeState::default());
        pad.add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM,
            move |_, info| {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                match &mut info.data {
                    Some(gst::PadProbeData::Event(ev)) => st.on_event(&shared, ev),
                    Some(gst::PadProbeData::Buffer(buf)) => st.on_buffer(&shared, buf),
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        );
    }
}

#[derive(Default)]
struct ProbeState {
    /// Format, channels and rate of the current caps.
    format: Option<(Sample, usize, u32)>,
    filter: Option<Filter>,
    version: u64,
}

impl ProbeState {
    fn on_event(&mut self, shared: &Shared, ev: &gst::Event) {
        let gst::EventView::Caps(c) = ev.view() else {
            return;
        };
        let format = gst_audio::AudioInfo::from_caps(c.caps())
            .ok()
            .and_then(|i| {
                let sample = match i.format() {
                    gst_audio::AudioFormat::S16le => Sample::S16,
                    gst_audio::AudioFormat::F32le => Sample::F32,
                    gst_audio::AudioFormat::F64le => Sample::F64,
                    _ => return None,
                };
                Some((sample, i.channels() as usize, i.rate()))
            });
        // As equalizer-nbands: the history starts again only when the
        // format changes (not on the same caps again, nor on a seek).
        if format != self.format {
            self.format = format;
            self.version = shared.version.load(Ordering::Acquire);
            self.filter = format.and_then(|(s, c, r)| Filter::new(s, c, r, &shared.bands()));
        }
    }

    fn on_buffer(&mut self, shared: &Shared, buf: &mut gst::Buffer) {
        let Some(filter) = &mut self.filter else {
            return;
        };
        let version = shared.version.load(Ordering::Acquire);
        if version != self.version {
            self.version = version;
            filter.set_bands(&shared.bands());
        }
        let buf = buf.make_mut();
        if let Ok(mut map) = buf.map_writable() {
            filter.process(map.as_mut_slice());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sets up GStreamer's own equalizer-nbands as the desktop did.
    fn configure_element(eq: &Equalizer, element: &gst::Element) {
        let bands = element.dynamic_cast_ref::<gst::ChildProxy>().unwrap();
        for (i, b) in eq.bands.iter().enumerate() {
            let band = bands.child_by_name(&format!("band{i}")).unwrap();
            band.set_property("freq", b.frequency);
            band.set_property("gain", b.gain);
            band.set_property("bandwidth", b.bandwidth_hz());
            band.set_property_from_str("type", "peak");
        }
    }

    /// GStreamer's equalizer-nbands and kyumus_dsp's port, on the same
    /// audio in each format it takes, with the bands changed mid-stream
    /// (to flat and back, too): the same output.
    #[test]
    fn shared_filter_matches_gstreamer() {
        use gstreamer_app as gst_app;
        use kyumus_dsp::equalizer::Filter;
        use kyumus_dsp::sample::Sample;
        crate::init().unwrap();
        let rate = 44_100u32;
        let mut rock = Equalizer::new();
        rock.apply_preset(Preset::Rock);
        rock.set_band_frequency(3, 333.0);
        rock.set_band_bandwidth(5, 2.5);
        let mut flat = Equalizer::new();
        flat.apply_preset(Preset::Flat);
        let mut vocal = Equalizer::new();
        vocal.apply_preset(Preset::Vocal);
        // Settings from each chunk on.
        let changes = [
            (0usize, rock.bands),
            (40, vocal.bands),
            (70, flat.bands),
            (90, rock.bands),
        ];
        let chunk_frames = 1024;
        let chunks = 120;
        for (format, sample) in [
            ("S16LE", Sample::S16),
            ("F32LE", Sample::F32),
            ("F64LE", Sample::F64),
        ] {
            // Noise and tones, near full scale, the same every run.
            let mut seed = 7u64;
            let mut input = Vec::new();
            for i in 0..chunk_frames * chunks {
                for ch in 0..2 {
                    seed = seed
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    let noise = ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.4;
                    let t = i as f64 / f64::from(rate);
                    let v = 0.4
                        * (2.0 * std::f64::consts::PI * (60.0 + 500.0 * ch as f64) * t).sin()
                        + noise;
                    let mut b = [0u8; 8];
                    let scaled = sample.range().map_or(v, |(_, hi)| v * hi);
                    sample.write(&mut b, scaled);
                    input.extend_from_slice(&b[..sample.bytes()]);
                }
            }
            let frame = sample.bytes() * 2;

            // Through GStreamer.
            let caps = gst::Caps::builder("audio/x-raw")
                .field("format", format)
                .field("layout", "interleaved")
                .field("rate", rate as i32)
                .field("channels", 2i32)
                .build();
            let src = gst_app::AppSrc::builder()
                .caps(&caps)
                .format(gst::Format::Time)
                .build();
            let eq = gst::ElementFactory::make("equalizer-nbands")
                .property("num-bands", NUM_BANDS as u32)
                .build()
                .unwrap();
            let sink = gst_app::AppSink::builder().sync(false).build();
            let pipeline = gst::Pipeline::new();
            pipeline
                .add_many([src.upcast_ref::<gst::Element>(), &eq, sink.upcast_ref()])
                .unwrap();
            gst::Element::link_many([src.upcast_ref::<gst::Element>(), &eq, sink.upcast_ref()])
                .unwrap();
            // Change the bands just before chunk n reaches the element, in
            // its streaming thread, as a live change from the UI would land.
            let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let element = eq.clone();
            eq.static_pad("sink")
                .unwrap()
                .add_probe(gst::PadProbeType::BUFFER, move |_, _| {
                    let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if let Some((_, bands)) = changes.iter().find(|(at, _)| *at == n) {
                        let e = Equalizer {
                            enabled: true,
                            preset: Preset::Custom,
                            bands: *bands,
                        };
                        configure_element(&e, &element);
                    }
                    gst::PadProbeReturn::Ok
                });
            pipeline.set_state(gst::State::Playing).unwrap();
            for (i, chunk) in input.chunks(chunk_frames * frame).enumerate() {
                let mut buffer = gst::Buffer::from_mut_slice(chunk.to_vec());
                let b = buffer.get_mut().unwrap();
                b.set_pts(gst::ClockTime::from_nseconds(
                    i as u64 * chunk_frames as u64 * 1_000_000_000 / u64::from(rate),
                ));
                src.push_buffer(buffer).unwrap();
            }
            src.end_of_stream().unwrap();
            let mut gst_out = Vec::new();
            while let Ok(s) = sink.pull_sample() {
                gst_out.extend_from_slice(&s.buffer().unwrap().map_readable().unwrap());
            }
            pipeline.set_state(gst::State::Null).unwrap();

            // Through the port.
            let mut ours = input.clone();
            let mut f = Filter::new(sample, 2, rate, &changes[0].1).unwrap();
            for (i, chunk) in ours.chunks_mut(chunk_frames * frame).enumerate() {
                if let Some((_, bands)) = changes.iter().find(|(at, _)| *at == i) {
                    f.set_bands(bands);
                }
                f.process(chunk);
            }

            assert_eq!(gst_out.len(), ours.len(), "{format}");
            let mut worst = 0.0f64;
            let mut differ = 0usize;
            for (a, b) in gst_out
                .chunks(sample.bytes())
                .zip(ours.chunks(sample.bytes()))
            {
                if a != b {
                    differ += 1;
                    worst = worst.max((sample.read(a) - sample.read(b)).abs());
                }
            }
            println!(
                "{format}: {differ} of {} samples differ, by at most {worst:e}",
                ours.len() / sample.bytes()
            );
            assert_eq!(
                differ, 0,
                "{format}: {differ} samples differ, by at most {worst:e}"
            );
        }
    }
}
