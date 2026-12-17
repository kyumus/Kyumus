use gstreamer as gst;
use gstreamer::prelude::*;

use std::sync::Arc;

use crate::Result;
use crate::analog;
use crate::deemphasis::Deemphasis;
use crate::equalizer::Equalizer;
use crate::spectrum::Tap;

/// Where audio goes, and how strictly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// System default sink with resampling and software volume (standard mode).
    System,
    /// PipeWire, bit-perfect only if the graph clock can follow the stream rate.
    PipeWire,
    /// Exclusive ALSA hardware device, e.g. `hw:0,0`. Fails rather than resample.
    Alsa { device: String },
    /// Discards audio in real time. For tests and headless runs.
    Null,
}

impl Output {
    pub fn is_bit_perfect(&self) -> bool {
        matches!(self, Self::PipeWire | Self::Alsa { .. })
    }

    /// Whether the equalizer can be applied: only in the standard (system)
    /// output, since it would change the signal in the bit-perfect modes.
    pub fn allows_equalizer(&self) -> bool {
        *self == Self::System
    }

    /// A stable string for settings files: `system`, `pipewire`, `alsa:hw:0,0`.
    pub fn id(&self) -> String {
        match self {
            Self::System => "system".into(),
            Self::PipeWire => "pipewire".into(),
            Self::Null => "null".into(),
            Self::Alsa { device } => format!("alsa:{device}"),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "system" => Some(Self::System),
            "pipewire" => Some(Self::PipeWire),
            "null" => Some(Self::Null),
            _ => id.strip_prefix("alsa:").map(|d| Self::Alsa {
                device: d.to_owned(),
            }),
        }
    }
}

/// Loudness normalisation from ReplayGain tags. Standard mode only: it
/// changes sample values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplayGain {
    #[default]
    Off,
    Track,
    Album,
}

pub(crate) struct SinkBin {
    pub bin: gst::Bin,
    /// The first element: its sink pad sees the decoder's own format.
    pub input: gst::Element,
    pub sink: gst::Element,
}

pub(crate) fn build(
    output: &Output,
    replaygain: ReplayGain,
    deemphasis: &Arc<Deemphasis>,
    equalizer: Option<&Equalizer>,
    eq_stage: &Arc<crate::equalizer::Shared>,
    analog: &Arc<analog::Shared>,
    tap: &Arc<Tap>,
) -> Result<SinkBin> {
    let bin = gst::Bin::with_name("kyumus-audio-sink");
    // Format conversion only. With dithering and noise shaping off, widening
    // integer conversions are pure zero-padding.
    let convert = gst::ElementFactory::make("audioconvert")
        .property_from_str("dithering", "none")
        .property_from_str("noise-shaping", "none")
        .build()?;
    let sink = match output {
        Output::System => gst::ElementFactory::make("autoaudiosink").build()?,
        Output::PipeWire => gst::ElementFactory::make("pipewiresink").build()?,
        Output::Alsa { device } => gst::ElementFactory::make("alsasink")
            .property("device", device)
            .build()?,
        Output::Null => gst::ElementFactory::make("fakesink")
            .property("sync", true)
            .build()?,
    };

    let mut chain: Vec<gst::Element> = Vec::new();
    if *output == Output::System && replaygain != ReplayGain::Off {
        // rgvolume works in float; audioconvert in front feeds it.
        let pre = gst::ElementFactory::make("audioconvert").build()?;
        let rg = gst::ElementFactory::make("rgvolume")
            .property("album-mode", replaygain == ReplayGain::Album)
            .build()?;
        let limiter = gst::ElementFactory::make("rglimiter").build()?;
        chain.extend([pre, rg, limiter]);
    }

    // Analog character, standard mode only: 64-bit float into a probe that
    // colours it in place. After ReplayGain, so the drive sees a steady
    // level; before the equalizer, which stays the listener's tone control.
    let analog_out = if output.allows_equalizer() && analog.get().enabled {
        let to_float = gst::ElementFactory::make("audioconvert")
            .property_from_str("dithering", "none")
            .property_from_str("noise-shaping", "none")
            .build()?;
        let caps = gst::ElementFactory::make("capsfilter")
            .name(analog::ELEMENT_NAME)
            .property(
                "caps",
                gst::Caps::builder("audio/x-raw")
                    .field("format", "F64LE")
                    .field("layout", "interleaved")
                    .build(),
            )
            .build()?;
        chain.extend([to_float, caps.clone()]);
        Some(caps)
    } else {
        None
    };

    // Add equalizer in standard mode when enabled (not in bit-perfect modes).
    let equalizer_elem = if output.allows_equalizer() {
        if let Some(eq) = equalizer.filter(|e| e.enabled) {
            eq_stage.set(&eq.bands);
            let eq_elem = gst::ElementFactory::make("capsfilter")
                .name(crate::equalizer::ELEMENT_NAME)
                .property("caps", crate::equalizer::caps())
                .build()?;
            Some(eq_elem)
        } else {
            None
        }
    } else {
        None
    };
    if let Some(ref eq_elem) = equalizer_elem {
        chain.push(eq_elem.clone());
    }

    chain.push(convert.clone());
    if *output == Output::System {
        chain.push(gst::ElementFactory::make("audioresample").build()?);
    }
    // Interleaved samples to the sink. Some decoders (FFmpeg's AAC) give
    // each channel its own block, and pipewiresink accepts any caps, so
    // audioconvert passed that through and PipeWire played the blocks as
    // interleaved frames: each channel twice as fast, an octave up.
    // Interleaving only reorders the samples, so bit-perfect stays so.
    chain.push(
        gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("audio/x-raw")
                    .field("layout", "interleaved")
                    .build(),
            )
            .build()?,
    );
    chain.push(sink.clone());
    bin.add_many(&chain)?;
    gst::Element::link_many(&chain)?;

    let pad = chain[0]
        .static_pad("sink")
        .ok_or_else(|| crate::Error::Other("first sink-bin element has no sink pad".into()))?;
    // First, so it sees the decoder's own samples (and passes the rest
    // through untouched).
    deemphasis.attach(&pad);
    match analog_out.and_then(|c| c.static_pad("src")) {
        Some(pad) => analog.attach(&pad),
        None => analog.detach(),
    }
    if let Some(pad) = equalizer_elem.as_ref().and_then(|e| e.static_pad("src")) {
        eq_stage.attach(&pad);
    }
    // Last, so the spectrum shows what is heard. It only reads.
    if let Some(sink_pad) = sink.static_pad("sink") {
        tap.attach(&sink_pad);
    }
    bin.add_pad(&gst::GhostPad::with_target(&pad)?)?;
    Ok(SinkBin {
        bin,
        input: chain[0].clone(),
        sink,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sink_bins_build_for_every_mode() {
        crate::init().unwrap();
        let d = Arc::default();
        let e = Arc::default();
        let a = Arc::<analog::Shared>::default();
        let t = Arc::<Tap>::default();
        for rg in [ReplayGain::Off, ReplayGain::Track, ReplayGain::Album] {
            build(&Output::System, rg, &d, None, &e, &a, &t).unwrap();
        }
        // With the analog character on, and its float conversion in place.
        a.set(analog::Analog {
            enabled: true,
            ..Default::default()
        });
        let bin = build(&Output::System, ReplayGain::Track, &d, None, &e, &a, &t).unwrap();
        assert!(bin.bin.by_name(analog::ELEMENT_NAME).is_some());
        // Never in the bit-perfect modes.
        let pw = build(&Output::Null, ReplayGain::Off, &d, None, &e, &a, &t).unwrap();
        assert!(pw.bin.by_name(analog::ELEMENT_NAME).is_none());
        // ReplayGain is ignored outside standard mode.
        let null = build(&Output::Null, ReplayGain::Album, &d, None, &e, &a, &t).unwrap();
        assert!(null.bin.by_name("rgvolume0").is_none());
        assert_eq!(
            Output::from_id(
                &Output::Alsa {
                    device: "hw:1,0".into()
                }
                .id()
            ),
            Some(Output::Alsa {
                device: "hw:1,0".into()
            })
        );
    }

    /// Planar input (as FFmpeg's AAC decoder gives) reaches the sink
    /// interleaved, with the same rate: played as is, it was chipmunks.
    #[test]
    fn planar_audio_reaches_the_sink_interleaved() {
        crate::init().unwrap();
        let out = build(
            &Output::Null,
            ReplayGain::Off,
            &Arc::default(),
            None,
            &Arc::default(),
            &Arc::default(),
            &Arc::default(),
        )
        .unwrap();
        out.sink.set_property("sync", false);
        let pipeline = gst::Pipeline::new();
        let src = gst::ElementFactory::make("audiotestsrc")
            .property("num-buffers", 4)
            .build()
            .unwrap();
        let planar = gst::ElementFactory::make("audioconvert").build().unwrap();
        let caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("audio/x-raw")
                    .field("format", "F32LE")
                    .field("layout", "non-interleaved")
                    .field("rate", 44_100)
                    .field("channels", 2)
                    .build(),
            )
            .build()
            .unwrap();
        pipeline
            .add_many([&src, &planar, &caps, out.bin.upcast_ref()])
            .unwrap();
        gst::Element::link_many([&src, &planar, &caps, out.bin.upcast_ref()]).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let bus = pipeline.bus().unwrap();
        let msg = bus
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(10),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("finishes");
        assert!(matches!(msg.view(), gst::MessageView::Eos(_)), "{msg:?}");
        let got = out.sink.static_pad("sink").unwrap().current_caps().unwrap();
        pipeline.set_state(gst::State::Null).unwrap();
        let s = got.structure(0).unwrap();
        assert_eq!(s.get::<&str>("layout").unwrap(), "interleaved");
        assert_eq!(s.get::<i32>("rate").unwrap(), 44_100);
        assert_eq!(s.get::<i32>("channels").unwrap(), 2);
    }

    /// With the equaliser on, the stage keeps the format (16-bit stays
    /// 16-bit, as with GStreamer's equalizer) and filters the samples as
    /// the shared filter does.
    #[test]
    fn equalizer_stage_filters_in_the_pipeline() {
        use std::sync::Mutex;
        crate::init().unwrap();
        let mut eq = Equalizer::new();
        eq.enabled = true;
        eq.apply_preset(crate::Preset::Rock);
        // The equaliser is for the standard output only; its sink, the
        // sound card, is swapped for a silent one before anything plays.
        let out = build(
            &Output::System,
            ReplayGain::Off,
            &Arc::default(),
            Some(&eq),
            &Arc::default(),
            &Arc::default(),
            &Arc::default(),
        )
        .unwrap();
        let into_sink = out.sink.static_pad("sink").unwrap().peer().unwrap();
        into_sink
            .unlink(&out.sink.static_pad("sink").unwrap())
            .unwrap();
        out.bin.remove(&out.sink).unwrap();
        let fake = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .build()
            .unwrap();
        out.bin.add(&fake).unwrap();
        into_sink.link(&fake.static_pad("sink").unwrap()).unwrap();
        let stage = out
            .bin
            .by_name(crate::equalizer::ELEMENT_NAME)
            .expect("stage");
        let seen: Arc<Mutex<[Vec<u8>; 2]>> = Arc::default();
        for (i, name) in ["sink", "src"].into_iter().enumerate() {
            let seen = seen.clone();
            // On the source pad this runs after the stage's own probe.
            stage
                .static_pad(name)
                .unwrap()
                .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
                    if let Some(gst::PadProbeData::Buffer(b)) = &info.data {
                        seen.lock().unwrap()[i].extend_from_slice(&b.map_readable().unwrap());
                    }
                    gst::PadProbeReturn::Ok
                });
        }
        let pipeline = gst::Pipeline::new();
        let src = gst::ElementFactory::make("audiotestsrc")
            .property_from_str("wave", "pink-noise")
            .property("num-buffers", 8)
            .build()
            .unwrap();
        let caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("audio/x-raw")
                    .field("format", "S16LE")
                    .field("rate", 44_100)
                    .field("channels", 2)
                    .build(),
            )
            .build()
            .unwrap();
        pipeline
            .add_many([&src, &caps, out.bin.upcast_ref()])
            .unwrap();
        gst::Element::link_many([&src, &caps, out.bin.upcast_ref()]).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let msg = pipeline
            .bus()
            .unwrap()
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(10),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("finishes");
        assert!(matches!(msg.view(), gst::MessageView::Eos(_)), "{msg:?}");
        let got = stage.static_pad("src").unwrap().current_caps().unwrap();
        pipeline.set_state(gst::State::Null).unwrap();
        assert_eq!(
            got.structure(0).unwrap().get::<&str>("format").unwrap(),
            "S16LE"
        );

        let [mut input, output] = std::mem::take(&mut *seen.lock().unwrap());
        assert!(!input.is_empty());
        assert_ne!(input, output);
        kyumus_dsp::equalizer::Filter::new(kyumus_dsp::sample::Sample::S16, 2, 44_100, &eq.bands)
            .unwrap()
            .process(&mut input);
        assert_eq!(input, output);
    }
}
