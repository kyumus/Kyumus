//! Undoing pre-emphasis on tracks tagged `PREEMPHASIS=1`.
//!
//! Some CDs, mostly from the 1980s, were mastered with a 50/15 µs treble
//! boost that the player is meant to take off again. When enabled, a probe
//! where audio enters the output bin filters those tracks' samples in place.
//! It decides per track from the stream's own tags, so it switches exactly at
//! a gapless boundary, and it never touches any other track: their samples
//! pass through unchanged, so bit-perfect playback is unaffected.
//!
//! The filter is a high shelf fitted to the analogue curve
//! H(s) = (1 + s·15 µs) / (1 + s·50 µs): within 0.05 dB of it from
//! 20 Hz to 20 kHz at 44.1 kHz (0.03 dB at 48 kHz, 0.06 dB at 32 kHz).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;

/// Shared between the engine (main thread) and the probe (streaming thread).
#[derive(Default)]
pub(crate) struct Deemphasis {
    enabled: AtomicBool,
    /// The current stream is tagged as pre-emphasised.
    flagged: AtomicBool,
    /// The last buffer was filtered.
    applied: AtomicBool,
}

impl Deemphasis {
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// The current track is being de-emphasised.
    pub fn applied(&self) -> bool {
        self.applied.load(Ordering::Relaxed)
    }

    /// Filter flagged tracks reaching `pad` (the output bin's input).
    pub fn attach(self: &Arc<Self>, pad: &gst::Pad) {
        self.flagged.store(false, Ordering::Relaxed);
        self.applied.store(false, Ordering::Relaxed);
        let shared = self.clone();
        let state = Mutex::new(State::default());
        pad.add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM,
            move |_, info| {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                match &mut info.data {
                    Some(gst::PadProbeData::Event(ev)) => shared.on_event(&mut st, ev),
                    Some(gst::PadProbeData::Buffer(buf)) => shared.on_buffer(&mut st, buf),
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        );
    }

    fn on_event(&self, st: &mut State, ev: &gst::Event) {
        use gst::EventView;
        match ev.view() {
            EventView::StreamStart(_) => {
                self.flagged.store(false, Ordering::Relaxed);
                st.reset();
            }
            EventView::Caps(c) => {
                st.set_caps(c.caps());
            }
            EventView::Tag(t) => {
                let tags = t.tag();
                if tags
                    .iter_tag::<gst::tags::ExtendedComment>()
                    .any(|c| is_preemphasis(c.get()))
                {
                    self.flagged.store(true, Ordering::Relaxed);
                }
            }
            EventView::FlushStop(_) => st.reset(),
            _ => {}
        }
    }

    fn on_buffer(&self, st: &mut State, buf: &mut gst::Buffer) {
        let on = self.enabled() && self.flagged.load(Ordering::Relaxed) && st.filter.is_some();
        if !on {
            st.active = false;
            self.applied.store(false, Ordering::Relaxed);
            return;
        }
        if !st.active {
            // Just switched on (new track, or the user's toggle): start the
            // filter from rest rather than from stale history.
            st.reset();
            st.active = true;
        }
        let buf = buf.make_mut();
        if let Ok(mut map) = buf.map_writable() {
            st.process(map.as_mut_slice());
        }
        self.applied.store(true, Ordering::Relaxed);
    }
}

/// `PREEMPHASIS=1` (any case) in a GStreamer extended comment.
fn is_preemphasis(comment: &str) -> bool {
    comment.split_once('=').is_some_and(|(k, v)| {
        k.trim().eq_ignore_ascii_case("PREEMPHASIS")
            && matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sample {
    S16,
    /// Packed in three bytes.
    S24,
    /// In the low three bytes of four.
    S24In32,
    S32,
    F32,
    F64,
}

impl Sample {
    fn bytes(self) -> usize {
        match self {
            Self::S16 => 2,
            Self::S24 => 3,
            Self::S24In32 | Self::S32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    fn range(self) -> Option<(f64, f64)> {
        let bits = match self {
            Self::S16 => 16,
            Self::S24 | Self::S24In32 => 24,
            Self::S32 => 32,
            Self::F32 | Self::F64 => return None,
        };
        let max = (1u64 << (bits - 1)) as f64;
        Some((-max, max - 1.0))
    }

    fn read(self, b: &[u8]) -> f64 {
        match self {
            Self::S16 => f64::from(i16::from_le_bytes([b[0], b[1]])),
            Self::S24 => f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8),
            Self::S24In32 => f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8),
            Self::S32 => f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            Self::F32 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            Self::F64 => f64::from_le_bytes(b[..8].try_into().unwrap_or_default()),
        }
    }

    fn write(self, b: &mut [u8], v: f64) {
        let v = match self.range() {
            Some((lo, hi)) => v.round().clamp(lo, hi),
            None => v,
        };
        match self {
            Self::S16 => b[..2].copy_from_slice(&(v as i16).to_le_bytes()),
            Self::S24 => b[..3].copy_from_slice(&(v as i32).to_le_bytes()[..3]),
            Self::S24In32 => b[..4].copy_from_slice(&(v as i32).to_le_bytes()),
            Self::S32 => b[..4].copy_from_slice(&(v as i32).to_le_bytes()),
            Self::F32 => b[..4].copy_from_slice(&(v as f32).to_le_bytes()),
            Self::F64 => b[..8].copy_from_slice(&v.to_le_bytes()),
        }
    }
}

#[derive(Default)]
struct State {
    /// Sample layout and filter for the current caps; `None` if unsupported.
    filter: Option<(Sample, usize, Biquad)>,
    /// Per channel: the two delay elements of a transposed direct form II.
    z: Vec<[f64; 2]>,
    active: bool,
}

impl State {
    fn reset(&mut self) {
        self.z.iter_mut().for_each(|z| *z = [0.0; 2]);
        self.active = false;
    }

    fn set_caps(&mut self, caps: &gst::CapsRef) {
        self.filter = gst_audio::AudioInfo::from_caps(caps).ok().and_then(|info| {
            if info.layout() != gst_audio::AudioLayout::Interleaved {
                return None;
            }
            use gst_audio::AudioFormat as F;
            let sample = match info.format() {
                F::S16le => Sample::S16,
                F::S24le => Sample::S24,
                F::S2432le => Sample::S24In32,
                F::S32le => Sample::S32,
                F::F32le => Sample::F32,
                F::F64le => Sample::F64,
                _ => return None,
            };
            let channels = info.channels() as usize;
            Some((sample, channels, Biquad::deemphasis(info.rate())))
        });
        let channels = self.filter.as_ref().map_or(0, |f| f.1);
        self.z = vec![[0.0; 2]; channels];
        self.active = false;
    }

    fn process(&mut self, data: &mut [u8]) {
        let Some((sample, channels, f)) = self.filter else {
            return;
        };
        let width = sample.bytes();
        for frame in data.chunks_exact_mut(width * channels) {
            for (c, b) in frame.chunks_exact_mut(width).enumerate() {
                let z = &mut self.z[c];
                let x = sample.read(b);
                let y = f.b0 * x + z[0];
                z[0] = f.b1 * x - f.a1 * y + z[1];
                z[1] = f.b2 * x - f.a2 * y;
                sample.write(b, y);
            }
        }
    }
}

/// Normalised so a0 = 1.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    /// The de-emphasis shelf for `rate`. Corner, gain and Q were fitted per
    /// rate (minimax error against the analogue curve, 20 Hz–20 kHz); rates
    /// without their own fit use the 44.1 kHz one, within 0.75 dB up to
    /// 192 kHz.
    fn deemphasis(rate: u32) -> Self {
        let (f0, gain_db, q) = match rate {
            32_000 => (4907.256, -8.813_592, 0.465_694_8),
            48_000 => (5306.932, -9.573_126, 0.473_011_9),
            _ => (5263.911, -9.479_550, 0.468_752_7),
        };
        Self::high_shelf(f64::from(rate), f0, gain_db, q)
    }

    /// The Audio EQ Cookbook high shelf.
    fn high_shelf(fs: f64, f0: f64, gain_db: f64, q: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * f0 / fs;
        let (sin, cos) = w0.sin_cos();
        let r = 2.0 * a.sqrt() * sin / (2.0 * q);
        let a0 = (a + 1.0) - (a - 1.0) * cos + r;
        Self {
            b0: a * ((a + 1.0) + (a - 1.0) * cos + r) / a0,
            b1: -2.0 * a * ((a - 1.0) + (a + 1.0) * cos) / a0,
            b2: a * ((a + 1.0) + (a - 1.0) * cos - r) / a0,
            a1: 2.0 * ((a - 1.0) - (a + 1.0) * cos) / a0,
            a2: ((a + 1.0) - (a - 1.0) * cos - r) / a0,
        }
    }

    /// Gain in dB at `freq`.
    #[cfg(test)]
    fn gain_db(&self, fs: f64, freq: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * freq / fs;
        // |H(e^jw)| with z^-1 = e^-jw.
        let (c1, s1) = (w.cos(), -w.sin());
        let (c2, s2) = ((2.0 * w).cos(), -(2.0 * w).sin());
        let num = (
            self.b0 + self.b1 * c1 + self.b2 * c2,
            self.b1 * s1 + self.b2 * s2,
        );
        let den = (
            1.0 + self.a1 * c1 + self.a2 * c2,
            self.a1 * s1 + self.a2 * s2,
        );
        10.0 * ((num.0.powi(2) + num.1.powi(2)) / (den.0.powi(2) + den.1.powi(2))).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The analogue 50/15 µs de-emphasis curve, in dB.
    fn reference_db(freq: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * freq;
        let (t1, t2) = (50e-6, 15e-6);
        10.0 * ((1.0 + (w * t2).powi(2)) / (1.0 + (w * t1).powi(2))).log10()
    }

    #[test]
    fn matches_the_analogue_curve() {
        for (rate, tolerance) in [
            (44_100, 0.06),
            (48_000, 0.04),
            (32_000, 0.07),
            (96_000, 0.75),
        ] {
            let f = Biquad::deemphasis(rate);
            let fs = f64::from(rate);
            let top = 20_000f64.min(fs * 0.4535);
            let mut freq = 20.0;
            while freq <= top {
                let err = (f.gain_db(fs, freq) - reference_db(freq)).abs();
                assert!(err < tolerance, "{rate} Hz: {err:.3} dB off at {freq} Hz");
                freq *= 1.02;
            }
        }
        // The landmarks: flat at the bottom, about -9 dB at 16 kHz.
        let f = Biquad::deemphasis(44_100);
        assert!(f.gain_db(44_100.0, 20.0).abs() < 0.01);
        assert!((f.gain_db(44_100.0, 16_000.0) - -9.04).abs() < 0.06);
    }

    /// Push 16-bit stereo noise through a pipeline with the probe on its
    /// sink, the stream tagged or not, and return what reached the sink.
    fn run(input: &[i16], tagged: bool, enabled: bool) -> Vec<i16> {
        use gstreamer_app as gst_app;
        crate::init().unwrap();
        let caps = gst::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("layout", "interleaved")
            .field("rate", 44_100i32)
            .field("channels", 2i32)
            .build();
        let src = gst_app::AppSrc::builder()
            .caps(&caps)
            .format(gst::Format::Time)
            .build();
        let sink = gst_app::AppSink::builder().sync(false).build();
        let pipeline = gst::Pipeline::new();
        let mut chain: Vec<gst::Element> = vec![src.clone().upcast()];
        if tagged {
            chain.push(
                gst::ElementFactory::make("taginject")
                    .property("tags", "extended-comment=\"PREEMPHASIS=1\"")
                    .build()
                    .unwrap(),
            );
        }
        chain.push(sink.clone().upcast());
        pipeline.add_many(&chain).unwrap();
        gst::Element::link_many(&chain).unwrap();

        let d = Arc::new(Deemphasis::default());
        d.set_enabled(enabled);
        d.attach(&sink.static_pad("sink").unwrap());

        pipeline.set_state(gst::State::Playing).unwrap();
        for (i, chunk) in input.chunks(2 * 1024).enumerate() {
            let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
            let mut buffer = gst::Buffer::from_mut_slice(bytes);
            let frames = (chunk.len() / 2) as u64;
            let b = buffer.get_mut().unwrap();
            b.set_pts(gst::ClockTime::from_nseconds(
                i as u64 * 1024 * 1_000_000_000 / 44_100,
            ));
            b.set_duration(gst::ClockTime::from_nseconds(
                frames * 1_000_000_000 / 44_100,
            ));
            src.push_buffer(buffer).unwrap();
        }
        src.end_of_stream().unwrap();
        let mut out = Vec::new();
        while let Ok(sample) = sink.pull_sample() {
            let map = sample.buffer().unwrap().map_readable().unwrap();
            out.extend(
                map.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b)),
            );
        }
        pipeline.set_state(gst::State::Null).unwrap();
        assert_eq!(d.applied(), tagged && enabled);
        out
    }

    #[test]
    fn filters_only_tagged_streams_when_enabled() {
        // White noise at about -12 dBFS, from a fixed LCG.
        let mut seed = 1u32;
        let input: Vec<i16> = (0..2 * 44_100)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 16) as i16) / 4
            })
            .collect();

        // Untouched, bit for bit: not tagged, or switched off.
        assert_eq!(run(&input, false, true), input);
        assert_eq!(run(&input, true, false), input);

        // Tagged and on: exactly the filter, applied per channel.
        let f = Biquad::deemphasis(44_100);
        let mut z = [[0.0f64; 2]; 2];
        let expected: Vec<i16> = input
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                let z = &mut z[i % 2];
                let x = f64::from(s);
                let y = f.b0 * x + z[0];
                z[0] = f.b1 * x - f.a1 * y + z[1];
                z[1] = f.b2 * x - f.a2 * y;
                y.round().clamp(-32_768.0, 32_767.0) as i16
            })
            .collect();
        let out = run(&input, true, true);
        assert_eq!(out.len(), input.len());
        assert_eq!(out, expected);
        // White noise loses treble: less energy out than in.
        let energy = |v: &[i16]| v.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
        assert!(energy(&out) < 0.6 * energy(&input));
    }

    #[test]
    fn recognises_the_tag() {
        assert!(is_preemphasis("PREEMPHASIS=1"));
        assert!(is_preemphasis("preemphasis=true"));
        assert!(!is_preemphasis("PREEMPHASIS=0"));
        assert!(!is_preemphasis("COMMENT=PREEMPHASIS=1"));
    }

    #[test]
    fn samples_round_trip() {
        for s in [Sample::S16, Sample::S24, Sample::S24In32, Sample::S32] {
            let (lo, hi) = s.range().unwrap();
            for v in [lo, -1.0, 0.0, 1.0, 12_345.0, hi] {
                let mut b = [0u8; 8];
                s.write(&mut b, v);
                assert_eq!(s.read(&b), v, "{s:?}");
            }
        }
        // Clamped, not wrapped.
        let mut b = [0u8; 2];
        Sample::S16.write(&mut b, 40_000.0);
        assert_eq!(Sample::S16.read(&b), 32_767.0);
    }
}
