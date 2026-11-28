use gstreamer as gst;
use gstreamer::prelude::*;

use crate::Result;

/// Where audio goes, and how strictly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// System default sink with resampling and software volume (standard mode).
    System,
    /// PipeWire, bit-perfect only if the graph clock can follow the stream rate.
    PipeWire,
    /// Exclusive ALSA hardware device, e.g. `hw:0,0`. Fails rather than resample.
    Alsa { device: String },
}

impl Output {
    pub fn is_bit_perfect(&self) -> bool {
        !matches!(self, Self::System)
    }
}

pub(crate) struct SinkBin {
    pub bin: gst::Bin,
    pub convert: gst::Element,
    pub sink: gst::Element,
}

pub(crate) fn build(output: &Output) -> Result<SinkBin> {
    let bin = gst::Bin::with_name("qobux-audio-sink");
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
    };

    if *output == Output::System {
        let resample = gst::ElementFactory::make("audioresample").build()?;
        bin.add_many([&convert, &resample, &sink])?;
        gst::Element::link_many([&convert, &resample, &sink])?;
    } else {
        bin.add_many([&convert, &sink])?;
        convert.link(&sink)?;
    }

    let pad = convert
        .static_pad("sink")
        .ok_or_else(|| crate::Error::Other("audioconvert has no sink pad".into()))?;
    bin.add_pad(&gst::GhostPad::with_target(&pad)?)?;
    Ok(SinkBin { bin, convert, sink })
}
