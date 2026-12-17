//! Kyumus playback engine.
//!
//! Built on GStreamer `playbin3` with an explicitly chosen audio sink. In the
//! bit-perfect output modes the only element between the decoder and the sink
//! is an `audioconvert` with dithering and noise shaping disabled. It can
//! zero-pad samples into a wider container (e.g. S16 → S32 for a DAC that only
//! takes 32-bit), which is lossless, but nothing resamples, mixes or changes
//! volume.

pub mod alsa;
mod analog;
pub mod convert;
mod deemphasis;
mod engine;
mod equalizer;
pub mod flac;
pub mod format;
pub mod loudness;
mod output;
pub mod pipewire;
pub mod queue;
mod signal;
pub mod spectrum;
pub mod testsignal;

pub use analog::{Analog, Character};
pub use engine::{Engine, Event, PlayState, Track};
pub use equalizer::{
    Band, DEFAULT_FREQUENCIES, ELEMENT_NAME, Equalizer, FREQ_MAX, FREQ_MIN, GAIN_MAX, GAIN_MIN,
    NUM_BANDS, Preset,
};
pub use format::{AudioFormat, Conversion, SampleFormat, Verdict};
pub use output::{Output, ReplayGain};
pub use queue::{Entry, Queue, Repeat};
pub use signal::SignalPath;

pub use gstreamer as gst;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("GStreamer initialisation failed: {0}")]
    Init(#[from] gst::glib::Error),
    #[error("missing or unusable GStreamer element: {0}")]
    Element(#[from] gst::glib::BoolError),
    #[error("pipeline state change failed")]
    StateChange(#[from] gst::StateChangeError),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Initialise GStreamer. Safe to call more than once.
pub fn init() -> Result<()> {
    gst::init()?;
    Ok(())
}

/// The GStreamer version, e.g. "GStreamer 1.28.0", for diagnostics.
pub fn gstreamer_version() -> String {
    gst::version_string().to_string()
}
