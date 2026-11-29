//! The signal path: what the decoder produced, what reached the sink, and
//! what the hardware is running at.

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;

use crate::format::{AudioFormat, SampleFormat, Verdict};

/// The audio path from decoder to hardware for the current track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalPath {
    /// Decoded format entering the converter.
    pub source: Option<AudioFormat>,
    /// Format handed to the sink element.
    pub sink: Option<AudioFormat>,
    /// What the ALSA device is actually running at, read from `hw_params`.
    pub hardware: Option<(String, AudioFormat)>,
    pub verdict: Option<Verdict>,
}

pub(crate) fn pad_format(element: &gst::Element, pad: &str) -> Option<AudioFormat> {
    let caps = element.static_pad(pad)?.current_caps()?;
    let s = caps.structure(0)?;
    let rate = s.get::<i32>("rate").ok()? as u32;
    let channels = s.get::<i32>("channels").ok()? as u32;
    let sample = if s.name().as_str() == "audio/x-dsd" {
        SampleFormat::Dsd
    } else {
        let info = gst_audio::AudioInfo::from_caps(&caps).ok()?;
        SampleFormat::from_gst(info.format().to_str())
    };
    Some(AudioFormat {
        sample,
        rate,
        channels,
    })
}
