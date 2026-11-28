use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;

use crate::format::{self, AudioFormat, SampleFormat, Verdict};
use crate::output::{self, Output};
use crate::{Error, Result, alsa};

/// A gapless player: queued URIs are handed to `playbin3` from its
/// `about-to-finish` signal, so the next track starts without a gap even when
/// the sample rate changes.
pub struct Player {
    playbin: gst::Element,
    convert: gst::Element,
    sink: gst::Element,
    output: Output,
    queue: Arc<Mutex<VecDeque<String>>>,
}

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

impl Player {
    pub fn new(output: Output) -> Result<Self> {
        crate::init()?;
        let playbin = gst::ElementFactory::make("playbin3").build()?;
        let sink_bin = output::build(&output)?;
        playbin.set_property("audio-sink", &sink_bin.bin);
        // Bit-perfect: no soft volume, and stop playsink adding its own
        // convert/resample elements.
        let flags = if output.is_bit_perfect() {
            "audio+native-audio"
        } else {
            "audio+soft-volume"
        };
        playbin.set_property_from_str("flags", flags);

        let queue = Arc::new(Mutex::new(VecDeque::<String>::new()));
        let q = queue.clone();
        playbin.connect("about-to-finish", false, move |args| {
            let pb = args[0].get::<gst::Element>().expect("playbin3 instance");
            if let Some(next) = q.lock().expect("queue lock").pop_front() {
                pb.set_property("uri", &next);
            }
            None
        });

        Ok(Self {
            playbin,
            convert: sink_bin.convert,
            sink: sink_bin.sink,
            output,
            queue,
        })
    }

    pub fn output(&self) -> &Output {
        &self.output
    }

    /// Replace the play queue with `paths` and start from the first one.
    pub fn load<P: AsRef<Path>>(&self, paths: &[P]) -> Result<()> {
        let mut uris = paths
            .iter()
            .map(|p| {
                let abs = std::fs::canonicalize(p.as_ref())
                    .map_err(|e| Error::Other(format!("{}: {e}", p.as_ref().display())))?;
                Ok(gst::glib::filename_to_uri(abs, None)?.to_string())
            })
            .collect::<Result<VecDeque<_>>>()?;
        let first = uris
            .pop_front()
            .ok_or_else(|| Error::Other("nothing to play".into()))?;
        self.playbin.set_state(gst::State::Null)?;
        self.playbin.set_property("uri", &first);
        *self.queue.lock().expect("queue lock") = uris;
        Ok(())
    }

    pub fn play(&self) -> Result<()> {
        self.playbin.set_state(gst::State::Playing)?;
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        self.playbin.set_state(gst::State::Null)?;
        Ok(())
    }

    pub fn bus(&self) -> gst::Bus {
        self.playbin.bus().expect("playbin has a bus")
    }

    pub fn current_uri(&self) -> Option<String> {
        self.playbin.property::<Option<String>>("current-uri")
    }

    pub fn position(&self) -> Option<gst::ClockTime> {
        self.playbin.query_position()
    }

    pub fn duration(&self) -> Option<gst::ClockTime> {
        self.playbin.query_duration()
    }

    pub fn seek(&self, to: gst::ClockTime) -> Result<()> {
        self.playbin
            .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, to)
            .map_err(Error::from)
    }

    pub fn signal_path(&self) -> SignalPath {
        let source = pad_format(&self.convert, "sink");
        let sink = pad_format(&self.sink, "sink");
        let hardware = match &self.output {
            Output::Alsa { device } => alsa::resolve(device)
                .and_then(|(c, d)| alsa::hw_params(c, d))
                .map(|p| (device.clone(), p.format)),
            // PipeWire owns the device: report whichever playback stream is open.
            _ => alsa::open_playback_streams()
                .into_iter()
                .next()
                .map(|(dev, p)| (format!("{} ({})", dev.hw_name(), dev.card_name), p.format)),
        };
        let verdict = match (&source, &hardware) {
            (Some(s), Some((_, h))) => Some(format::assess(s, h)),
            _ => None,
        };
        SignalPath {
            source,
            sink,
            hardware,
            verdict,
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

fn pad_format(element: &gst::Element, pad: &str) -> Option<AudioFormat> {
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
