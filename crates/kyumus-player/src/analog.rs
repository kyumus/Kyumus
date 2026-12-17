//! Analog character in the desktop's pipeline. The processing itself is
//! `kyumus_dsp::analog`; this runs it from a probe.
//!
//! Standard output only, like the equalizer. When enabled, the output bin
//! converts to 64-bit float in front of a probe that processes the samples
//! in place.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;
pub use kyumus_dsp::analog::{Analog, Character, Processor};

/// Name of the capsfilter the probe sits on.
pub(crate) const ELEMENT_NAME: &str = "kyumus-analog";

/// Shared between the engine (main thread) and the probe (streaming thread).
#[derive(Default)]
pub(crate) struct Shared {
    settings: Mutex<Analog>,
    /// The last buffer was processed.
    applied: AtomicBool,
}

impl Shared {
    pub fn get(&self) -> Analog {
        *self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set(&self, a: Analog) {
        let mut a = a;
        a.drive = a.drive.clamp(0.0, 1.0);
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = a;
    }

    /// The current track is being coloured.
    pub fn applied(&self) -> bool {
        self.applied.load(Ordering::Relaxed)
    }

    /// The output bin was built without the stage: nothing is coloured,
    /// whatever the last buffer through an earlier pipeline was.
    pub fn detach(&self) {
        self.applied.store(false, Ordering::Relaxed);
    }

    /// Process the 64-bit float audio leaving `pad`.
    pub fn attach(self: &Arc<Self>, pad: &gst::Pad) {
        self.applied.store(false, Ordering::Relaxed);
        let shared = self.clone();
        let state = Mutex::new(ProbeState::default());
        pad.add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM,
            move |_, info| {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                match &mut info.data {
                    Some(gst::PadProbeData::Event(ev)) => st.on_event(ev),
                    Some(gst::PadProbeData::Buffer(buf)) => shared.on_buffer(&mut st, buf),
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        );
    }

    fn on_buffer(&self, st: &mut ProbeState, buf: &mut gst::Buffer) {
        let a = self.get();
        let Some((rate, channels)) = st.format.filter(|_| a.enabled) else {
            st.processor = None;
            self.applied.store(false, Ordering::Relaxed);
            return;
        };
        if st.processor.as_ref().map(Processor::character) != Some(a.character) {
            st.processor = Some(Processor::new(a.character, rate, channels));
        }
        let Some(p) = st.processor.as_mut() else {
            return;
        };
        p.set_drive(a.drive);
        let buf = buf.make_mut();
        if let Ok(mut map) = buf.map_writable() {
            for frame in map.as_mut_slice().chunks_exact_mut(8 * channels) {
                let mut samples = [0.0f64; MAX_CHANNELS];
                let (bytes, _) = frame.as_chunks_mut::<8>();
                for (s, b) in samples.iter_mut().zip(bytes.iter()) {
                    *s = f64::from_le_bytes(*b);
                }
                p.process_frame(&mut samples[..channels]);
                for (s, b) in samples.iter().zip(bytes.iter_mut()) {
                    *b = s.to_le_bytes();
                }
            }
        }
        self.applied.store(true, Ordering::Relaxed);
    }
}

/// More channels than this pass through untouched.
const MAX_CHANNELS: usize = 8;

#[derive(Default)]
struct ProbeState {
    /// Rate and channels, when the stream is interleaved F64.
    format: Option<(u32, usize)>,
    processor: Option<Processor>,
}

impl ProbeState {
    fn on_event(&mut self, ev: &gst::Event) {
        use gst::EventView;
        match ev.view() {
            EventView::Caps(c) => {
                self.processor = None;
                self.format = gst_audio::AudioInfo::from_caps(c.caps())
                    .ok()
                    .filter(|i| {
                        i.layout() == gst_audio::AudioLayout::Interleaved
                            && i.format() == gst_audio::AudioFormat::F64le
                            && (1..=MAX_CHANNELS as u32).contains(&i.channels())
                    })
                    .map(|i| (i.rate(), i.channels() as usize));
            }
            // After a seek, start from rest rather than from stale history.
            EventView::FlushStop(_) => self.processor = None,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: u32 = 44_100;

    #[test]
    fn detaching_clears_applied() {
        let s = Shared::default();
        s.applied.store(true, Ordering::Relaxed);
        s.detach();
        assert!(!s.applied());
    }

    fn run(input: &[f64], analog: Analog) -> (Vec<f64>, bool) {
        use gstreamer_app as gst_app;
        crate::init().unwrap();
        let caps = gst::Caps::builder("audio/x-raw")
            .field("format", "F64LE")
            .field("layout", "interleaved")
            .field("rate", FS as i32)
            .field("channels", 2i32)
            .build();
        let src = gst_app::AppSrc::builder()
            .caps(&caps)
            .format(gst::Format::Time)
            .build();
        let sink = gst_app::AppSink::builder().sync(false).build();
        let pipeline = gst::Pipeline::new();
        pipeline
            .add_many([src.upcast_ref::<gst::Element>(), sink.upcast_ref()])
            .unwrap();
        src.link(&sink).unwrap();
        let shared = Arc::new(Shared::default());
        shared.set(analog);
        shared.attach(&sink.static_pad("sink").unwrap());
        pipeline.set_state(gst::State::Playing).unwrap();
        for chunk in input.chunks(2 * 1024) {
            let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
            src.push_buffer(gst::Buffer::from_mut_slice(bytes)).unwrap();
        }
        src.end_of_stream().unwrap();
        let mut out = Vec::new();
        while let Ok(sample) = sink.pull_sample() {
            let map = sample.buffer().unwrap().map_readable().unwrap();
            out.extend(
                map.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|b| f64::from_le_bytes(*b)),
            );
        }
        pipeline.set_state(gst::State::Null).unwrap();
        (out, shared.applied())
    }

    #[test]
    fn probe_bypasses_exactly_and_processes_when_on() {
        let input: Vec<f64> = (0..2 * 22_050)
            .map(|i| 0.5 * (i as f64 * 0.05).sin())
            .collect();
        let (out, applied) = run(&input, Analog::default());
        assert!(!applied);
        assert_eq!(out, input);

        let on = Analog {
            enabled: true,
            ..Analog::default()
        };
        let (out, applied) = run(&input, on);
        assert!(applied);
        assert_eq!(out.len(), input.len());
        assert_ne!(out, input);
        // The same as the processor on its own.
        let mut p = Processor::new(Character::Tape, FS, 2);
        p.set_drive(on.drive);
        let expected: Vec<f64> = input
            .chunks(2)
            .flat_map(|f| {
                let mut f = [f[0], f[1]];
                p.process_frame(&mut f);
                f
            })
            .collect();
        assert_eq!(out, expected);
    }
}
