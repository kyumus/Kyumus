//! Undoing pre-emphasis on tracks tagged `PREEMPHASIS=1`.
//!
//! Some CDs, mostly from the 1980s, were mastered with a 50/15 µs treble
//! boost that the player is meant to take off again. When enabled, a probe
//! where audio enters the output bin filters those tracks' samples in place.
//! It decides per track from the stream's own tags, so it switches exactly at
//! a gapless boundary, and it never touches any other track: their samples
//! pass through unchanged, so bit-perfect playback is unaffected.
//!
//! The filter itself is `kyumus_dsp::deemphasis`.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;
use kyumus_dsp::deemphasis::{Filter, is_preemphasis};
use kyumus_dsp::sample::Sample;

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

#[derive(Default)]
struct State {
    /// The filter for the current caps; `None` if their layout is unsupported.
    filter: Option<Filter>,
    active: bool,
}

impl State {
    fn reset(&mut self) {
        if let Some(f) = &mut self.filter {
            f.reset();
        }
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
            Some(Filter::new(sample, info.channels() as usize, info.rate()))
        });
        self.active = false;
    }

    fn process(&mut self, data: &mut [u8]) {
        if let Some(f) = &mut self.filter {
            f.process(data);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        // Tagged and on: exactly the shared filter on its own.
        let mut bytes: Vec<u8> = input.iter().flat_map(|s| s.to_le_bytes()).collect();
        Filter::new(Sample::S16, 2, 44_100).process(&mut bytes);
        let expected: Vec<i16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        let out = run(&input, true, true);
        assert_eq!(out.len(), input.len());
        assert_eq!(out, expected);
        // White noise loses treble: less energy out than in.
        let energy = |v: &[i16]| v.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
        assert!(energy(&out) < 0.6 * energy(&input));
    }
}
