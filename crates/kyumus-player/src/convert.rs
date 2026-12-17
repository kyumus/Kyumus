//! Smaller copies of a file, for a phone: 16-bit FLAC at a lower rate, or
//! Opus. GStreamer decodes and encodes (dithering to 16 bits); the tags and
//! pictures are then copied from the original with lofty, so the copy
//! reads as the same track.

use std::path::Path;
use std::sync::{Arc, Mutex};

use gst::prelude::*;
use gstreamer as gst;
use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt;
use lofty::tag::{TagExt, TagType};

use crate::{Error, Result};

fn other(e: impl std::fmt::Display) -> Error {
    Error::Other(e.to_string())
}

/// What a copy is made as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copy {
    /// 16-bit FLAC at this rate.
    Flac16 { rate: u32 },
    /// Ogg Opus at this bit rate, in kbit/s (always 48 kHz).
    Opus { kbps: u32 },
}

/// Makes `src` into `dst` as `copy`, tags and pictures included.
pub fn convert(src: &Path, copy: Copy, dst: &Path) -> Result<()> {
    crate::init()?;
    encode(src, copy, dst).map_err(|e| other(format!("{}: {e}", src.display())))?;
    copy_tags(src, dst).map_err(|e| other(format!("tags for {}: {e}", dst.display())))
}

fn encode(src: &Path, copy: Copy, dst: &Path) -> Result<()> {
    let pipeline = gst::Pipeline::new();
    let make = |name: &str| gst::ElementFactory::make(name).build();
    let filesrc = gst::ElementFactory::make("filesrc")
        .property("location", src.to_string_lossy().as_ref())
        .build()?;
    let decode = make("decodebin")?;
    let convert = gst::ElementFactory::make("audioconvert")
        .property_from_str("dithering", "tpdf")
        .build()?;
    let resample = gst::ElementFactory::make("audioresample")
        .property("quality", 10i32)
        .build()?;
    let (caps, encoders): (gst::Caps, Vec<gst::Element>) = match copy {
        Copy::Flac16 { rate } => (
            gst::Caps::builder("audio/x-raw")
                .field("format", "S16LE")
                .field("rate", rate as i32)
                .build(),
            vec![
                gst::ElementFactory::make("flacenc")
                    .property_from_str("quality", "5")
                    .build()?,
            ],
        ),
        Copy::Opus { kbps } => (
            gst::Caps::builder("audio/x-raw")
                .field("rate", 48_000i32)
                .build(),
            vec![
                gst::ElementFactory::make("opusenc")
                    .property("bitrate", (kbps * 1000) as i32)
                    .build()?,
                make("oggmux")?,
            ],
        ),
    };
    let filter = gst::ElementFactory::make("capsfilter")
        .property("caps", &caps)
        .build()?;
    let sink = gst::ElementFactory::make("filesink")
        .property("location", dst.to_string_lossy().as_ref())
        .build()?;
    pipeline.add_many([&filesrc, &decode, &convert, &resample, &filter])?;
    pipeline.add_many(&encoders)?;
    pipeline.add(&sink)?;
    filesrc.link(&decode)?;
    let mut chain = vec![&convert, &resample, &filter];
    chain.extend(encoders.iter());
    chain.push(&sink);
    gst::Element::link_many(chain)?;
    // The decoder's audio pad comes once it knows the stream; only the
    // first is used (a file with video, such as cover art, has more).
    let linked = Arc::new(Mutex::new(false));
    let target = convert
        .static_pad("sink")
        .ok_or_else(|| other("no sink pad"))?;
    decode.connect_pad_added(move |_, pad| {
        let audio = pad
            .current_caps()
            .and_then(|c| c.structure(0).map(|s| s.name().starts_with("audio/")))
            .unwrap_or(false);
        let mut done = linked.lock().unwrap_or_else(|e| e.into_inner());
        if audio && !*done && pad.link(&target).is_ok() {
            *done = true;
        }
    });
    pipeline.set_state(gst::State::Playing)?;
    let bus = pipeline.bus().ok_or_else(|| other("no bus"))?;
    let mut result = Ok(());
    for msg in bus.iter_timed(gst::ClockTime::NONE) {
        match msg.view() {
            gst::MessageView::Eos(_) => break,
            gst::MessageView::Error(e) => {
                result = Err(other(e.error()));
                break;
            }
            _ => {}
        }
    }
    let _ = pipeline.set_state(gst::State::Null);
    result
}

/// The original's tags and pictures, as Vorbis comments (what FLAC and
/// Opus both carry), in place of whatever the encoder wrote.
fn copy_tags(src: &Path, dst: &Path) -> std::result::Result<(), String> {
    let file = lofty::read_from_path(src).map_err(|e| e.to_string())?;
    let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) else {
        return Ok(());
    };
    let mut tag = tag.clone();
    tag.re_map(TagType::VorbisComments);
    tag.save_to_path(dst, WriteOptions::default())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::prelude::*;
    use lofty::tag::{ItemKey, Tag};

    /// A second of 24-bit/96 kHz sine as FLAC, with a title.
    fn hi_res(path: &Path) {
        crate::init().unwrap();
        let pipeline = gst::parse::launch(&format!(
            "audiotestsrc num-buffers=94 samplesperbuffer=1024 ! \
             audio/x-raw,format=S24LE,rate=96000,channels=2 ! flacenc ! \
             filesink location=\"{}\"",
            path.display()
        ))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let bus = pipeline.bus().unwrap();
        for msg in bus.iter_timed(gst::ClockTime::NONE) {
            match msg.view() {
                gst::MessageView::Eos(_) => break,
                gst::MessageView::Error(e) => panic!("{}", e.error()),
                _ => {}
            }
        }
        pipeline.set_state(gst::State::Null).unwrap();
        let mut tag = Tag::new(TagType::VorbisComments);
        tag.insert_text(ItemKey::TrackTitle, "Sine".into());
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    #[test]
    fn makes_cd_quality_and_opus_with_tags() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("hi.flac");
        hi_res(&src);

        let cd = dir.path().join("cd.flac");
        convert(&src, Copy::Flac16 { rate: 48_000 }, &cd).unwrap();
        let f = lofty::read_from_path(&cd).unwrap();
        let p = f.properties();
        assert_eq!(p.sample_rate(), Some(48_000));
        assert_eq!(p.bit_depth(), Some(16));
        assert_eq!(
            f.primary_tag().unwrap().get_string(ItemKey::TrackTitle),
            Some("Sine")
        );

        let small = dir.path().join("small.opus");
        convert(&src, Copy::Opus { kbps: 160 }, &small).unwrap();
        let f = lofty::read_from_path(&small).unwrap();
        assert_eq!(f.file_type(), lofty::file::FileType::Opus);
        assert_eq!(
            f.primary_tag().unwrap().get_string(ItemKey::TrackTitle),
            Some("Sine")
        );
        assert!(std::fs::metadata(&small).unwrap().len() < std::fs::metadata(&src).unwrap().len());
    }
}
