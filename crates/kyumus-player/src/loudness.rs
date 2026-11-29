//! Loudness analysis (EBU R128) for ReplayGain: each file is decoded by
//! GStreamer and measured; album loudness combines the tracks' measurements.
//! Gains follow ReplayGain 2.0, whose reference level is -18 LUFS.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{Error, Result};
use ebur128::{EbuR128, Mode};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use rayon::prelude::*;

/// ReplayGain 2.0's target.
pub const REFERENCE_LUFS: f64 = -18.0;

#[derive(Debug, Clone)]
pub struct TrackLoudness {
    pub path: PathBuf,
    /// Integrated loudness, LUFS.
    pub lufs: f64,
    /// Highest sample, linear (1.0 = full scale).
    pub peak: f64,
}

impl TrackLoudness {
    pub fn gain(&self) -> f64 {
        REFERENCE_LUFS - self.lufs
    }
}

#[derive(Debug, Clone)]
pub struct AlbumLoudness {
    pub tracks: Vec<TrackLoudness>,
    pub lufs: f64,
    pub peak: f64,
}

impl AlbumLoudness {
    pub fn gain(&self) -> f64 {
        REFERENCE_LUFS - self.lufs
    }
}

/// `-6.52 dB`, as written to REPLAYGAIN_*_GAIN.
pub fn format_gain(db: f64) -> String {
    format!("{db:+.2} dB")
}

/// `0.988553`, as written to REPLAYGAIN_*_PEAK.
pub fn format_peak(peak: f64) -> String {
    format!("{peak:.6}")
}

fn other(e: impl std::fmt::Display) -> Error {
    Error::Other(e.to_string())
}

/// Decode `path` and measure it.
fn measure(path: &Path) -> Result<EbuR128> {
    crate::init()?;
    let uri = gst::glib::filename_to_uri(path, None)?;
    let pipeline = gst::Pipeline::new();
    let src = gst::ElementFactory::make("uridecodebin")
        .property("uri", uri.as_str())
        .build()?;
    let convert = gst::ElementFactory::make("audioconvert").build()?;
    let caps = gst::Caps::builder("audio/x-raw")
        .field("format", "F32LE")
        .field("layout", "interleaved")
        .build();
    let sink = gst_app::AppSink::builder().caps(&caps).sync(false).build();
    pipeline.add_many([&src, &convert, sink.upcast_ref()])?;
    convert.link(&sink)?;
    let convert_weak = convert.downgrade();
    src.connect_pad_added(move |_, pad| {
        let Some(convert) = convert_weak.upgrade() else {
            return;
        };
        let is_audio = pad
            .current_caps()
            .and_then(|c| c.structure(0).map(|s| s.name().starts_with("audio/")))
            .unwrap_or(false);
        let sinkpad = convert.static_pad("sink").expect("audioconvert has a sink");
        if is_audio && !sinkpad.is_linked() {
            let _ = pad.link(&sinkpad);
        }
    });

    pipeline.set_state(gst::State::Playing)?;
    let result = (|| -> Result<EbuR128> {
        let mut meter: Option<EbuR128> = None;
        loop {
            let sample = match sink.pull_sample() {
                Ok(s) => s,
                Err(_) => break, // end of stream, or an error reported below
            };
            if meter.is_none() {
                let caps = sample.caps().ok_or_else(|| other("sample without caps"))?;
                let info = gstreamer_audio::AudioInfo::from_caps(caps)?;
                meter = Some(
                    EbuR128::new(
                        info.channels(),
                        info.rate(),
                        Mode::I | Mode::SAMPLE_PEAK | Mode::HISTOGRAM,
                    )
                    .map_err(other)?,
                );
            }
            let buffer = sample
                .buffer()
                .ok_or_else(|| other("sample without data"))?;
            let map = buffer.map_readable().map_err(other)?;
            let frames: Vec<f32> = map
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            meter
                .as_mut()
                .expect("set above")
                .add_frames_f32(&frames)
                .map_err(other)?;
        }
        // Did it end cleanly?
        let bus = pipeline.bus().ok_or_else(|| other("no bus"))?;
        while let Some(msg) = bus.pop() {
            if let gst::MessageView::Error(e) = msg.view() {
                return Err(other(e.error()));
            }
        }
        meter.ok_or_else(|| other("no audio decoded"))
    })();
    let _ = pipeline.set_state(gst::State::Null);
    result.map_err(|e| other(format!("{}: {e}", path.display())))
}

fn peak(m: &EbuR128) -> f64 {
    (0..m.channels())
        .filter_map(|c| m.sample_peak(c).ok())
        .fold(0.0, f64::max)
}

/// Measure the tracks of an album, several at once. `progress(done, total)`
/// is called as each finishes.
pub fn analyse_album(
    paths: &[PathBuf],
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<AlbumLoudness> {
    let done = AtomicUsize::new(0);
    let total = paths.len();
    let meters: Vec<EbuR128> = paths
        .par_iter()
        .map(|p| {
            let m = measure(p);
            progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
            m
        })
        .collect::<Result<_>>()?;
    let tracks = paths
        .iter()
        .zip(&meters)
        .map(|(p, m)| {
            Ok(TrackLoudness {
                path: p.clone(),
                lufs: m.loudness_global().map_err(other)?,
                peak: peak(m),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let lufs = EbuR128::loudness_global_multiple(meters.iter()).map_err(other)?;
    let peak = tracks.iter().map(|t| t.peak).fold(0.0, f64::max);
    Ok(AlbumLoudness { tracks, lufs, peak })
}
