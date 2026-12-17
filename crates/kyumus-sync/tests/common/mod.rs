//! Helpers shared by the tests that use the library.

#![allow(dead_code)]

use std::fs;
use std::path::Path;

use lofty::config::WriteOptions;
use lofty::tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};

/// A short tagged WAV file.
pub fn track(path: &Path, album: &str, artist: &str, title: &str, n: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (rate, channels, bits) = (44_100u32, 2u16, 16u16);
    let block = channels * bits / 8;
    // A little sound that differs per track, so their hashes do.
    let data: Vec<u8> = (0..rate / 20 * u32::from(block))
        .map(|i| (i as u8).wrapping_mul(n.as_bytes()[0]))
        .collect();
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
    b.extend_from_slice(&block.to_le_bytes());
    b.extend_from_slice(&bits.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    fs::write(path, b).unwrap();
    let mut t = Tag::new(TagType::Id3v2);
    for (k, v) in [
        (ItemKey::AlbumTitle, album),
        (ItemKey::TrackArtist, artist),
        (ItemKey::TrackTitle, title),
        (ItemKey::TrackNumber, n),
    ] {
        t.push(TagItem::new(k, ItemValue::Text(v.to_owned())));
    }
    t.save_to_path(path, WriteOptions::default()).unwrap();
}
