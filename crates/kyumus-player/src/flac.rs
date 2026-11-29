//! FLAC encoding for CD rips, through libFLAC (GStreamer's `flacenc`), and
//! a check that the file decodes back to exactly the samples ripped.

use std::path::Path;

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;

use crate::{Error, Result};

fn other(e: impl std::fmt::Display) -> Error {
    Error::Other(e.to_string())
}

/// One second of CD audio, in frames.
const CHUNK: usize = 44_100;

fn cd_caps() -> gst::Caps {
    gst::Caps::builder("audio/x-raw")
        .field("format", "S16LE")
        .field("layout", "interleaved")
        .field("rate", 44_100i32)
        .field("channels", 2i32)
        .field("channel-mask", gst::Bitmask::new(0x3))
        .build()
}

/// Wait for end of stream or an error.
fn finish(pipeline: &gst::Pipeline) -> Result<()> {
    let bus = pipeline.bus().ok_or_else(|| other("no bus"))?;
    for msg in bus.iter_timed(gst::ClockTime::NONE) {
        match msg.view() {
            gst::MessageView::Eos(_) => return Ok(()),
            gst::MessageView::Error(e) => return Err(other(e.error())),
            _ => {}
        }
    }
    Ok(())
}

/// Encode 16-bit/44.1 kHz stereo frames (each the little-endian bytes of a
/// left/right pair, as `u32`) to a FLAC file at the highest compression.
pub fn encode(frames: &[u32], path: &Path) -> Result<()> {
    crate::init()?;
    let pipeline = gst::Pipeline::new();
    let src = gst_app::AppSrc::builder()
        .caps(&cd_caps())
        .format(gst::Format::Time)
        .build();
    let enc = gst::ElementFactory::make("flacenc")
        .property_from_str("quality", "8")
        .build()?;
    let sink = gst::ElementFactory::make("filesink")
        .property("location", path.to_string_lossy().as_ref())
        .build()?;
    pipeline.add_many([src.upcast_ref(), &enc, &sink])?;
    gst::Element::link_many([src.upcast_ref(), &enc, &sink])?;
    pipeline.set_state(gst::State::Playing)?;
    let result = (|| -> Result<()> {
        for (i, chunk) in frames.chunks(CHUNK).enumerate() {
            let mut bytes = Vec::with_capacity(chunk.len() * 4);
            for f in chunk {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            let mut buffer = gst::Buffer::from_mut_slice(bytes);
            {
                let b = buffer.get_mut().expect("new buffer is writable");
                let at = (i * CHUNK) as u64;
                b.set_pts(gst::ClockTime::from_nseconds(at * 1_000_000_000 / 44_100));
                b.set_duration(gst::ClockTime::from_nseconds(
                    chunk.len() as u64 * 1_000_000_000 / 44_100,
                ));
            }
            src.push_buffer(buffer).map_err(other)?;
        }
        src.end_of_stream().map_err(other)?;
        finish(&pipeline)
    })();
    let _ = pipeline.set_state(gst::State::Null);
    result.map_err(|e| other(format!("{}: {e}", path.display())))
}

/// Decode a FLAC file and check it holds exactly `frames`.
pub fn verify(path: &Path, frames: &[u32]) -> Result<bool> {
    crate::init()?;
    let pipeline = gst::Pipeline::new();
    let src = gst::ElementFactory::make("filesrc")
        .property("location", path.to_string_lossy().as_ref())
        .build()?;
    let parse = gst::ElementFactory::make("flacparse").build()?;
    let dec = gst::ElementFactory::make("flacdec").build()?;
    let sink = gst_app::AppSink::builder()
        .caps(&cd_caps())
        .sync(false)
        .build();
    pipeline.add_many([&src, &parse, &dec, sink.upcast_ref()])?;
    gst::Element::link_many([&src, &parse, &dec, sink.upcast_ref()])?;
    pipeline.set_state(gst::State::Playing)?;
    let result = (|| -> Result<bool> {
        let mut at = 0usize;
        while let Ok(sample) = sink.pull_sample() {
            let buffer = sample
                .buffer()
                .ok_or_else(|| other("sample without data"))?;
            let map = buffer.map_readable().map_err(other)?;
            for b in map.as_chunks::<4>().0 {
                if frames.get(at) != Some(&u32::from_le_bytes(*b)) {
                    return Ok(false);
                }
                at += 1;
            }
        }
        let bus = pipeline.bus().ok_or_else(|| other("no bus"))?;
        while let Some(msg) = bus.pop() {
            if let gst::MessageView::Error(e) = msg.view() {
                return Err(other(e.error()));
            }
        }
        Ok(at == frames.len())
    })();
    let _ = pipeline.set_state(gst::State::Null);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_bit_exact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.flac");
        let mut x = 1u32;
        let frames: Vec<u32> = (0..100_000)
            .map(|i| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                if i < 1000 { 0 } else { x }
            })
            .collect();
        encode(&frames, &path).unwrap();
        assert!(verify(&path, &frames).unwrap());
        let mut wrong = frames.clone();
        wrong[50_000] ^= 1;
        assert!(!verify(&path, &wrong).unwrap());
        assert!(!verify(&path, &frames[..frames.len() - 1]).unwrap());
    }
}
