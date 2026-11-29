//! Quiet sine-tone FLAC files at chosen rates and depths, for checking that the
//! output path follows the source format.

use std::path::Path;

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::{Error, Result};

/// Write a stereo 440 Hz sine at about -50 dBFS (near-silent, so tests don't disturb anyone). `depth` must be 16 or 24.
pub fn write_flac(path: &Path, rate: u32, depth: u32, seconds: u32) -> Result<()> {
    crate::init()?;
    let format = match depth {
        16 => "S16LE",
        24 => "S24_32LE",
        _ => return Err(Error::Other(format!("unsupported depth {depth}"))),
    };
    let samples_per_buffer = 1024u32;
    let buffers = (rate * seconds).div_ceil(samples_per_buffer);
    let location = path.to_string_lossy().replace('"', "\\\"");
    let desc = format!(
        "audiotestsrc wave=sine freq=440 volume=0.003 samplesperbuffer={samples_per_buffer} num-buffers={buffers} \
         ! audio/x-raw,format={format},rate={rate},channels=2 \
         ! flacenc ! filesink location=\"{location}\""
    );
    let pipeline = gst::parse::launch(&desc)?;
    pipeline.set_state(gst::State::Playing)?;
    let bus = pipeline.bus().expect("pipeline has a bus");
    let result = loop {
        let Some(msg) = bus.timed_pop(gst::ClockTime::NONE) else {
            continue;
        };
        match msg.view() {
            gst::MessageView::Eos(_) => break Ok(()),
            gst::MessageView::Error(e) => break Err(Error::Other(e.error().to_string())),
            _ => {}
        }
    };
    pipeline.set_state(gst::State::Null)?;
    result
}
