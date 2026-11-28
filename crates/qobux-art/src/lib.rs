//! Cover art: finding it, decoding it and scaling it to tile sizes.
//!
//! Phase 0 decodes on demand. The disk cache and palette extraction arrive in
//! Phase 1.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use image::imageops::FilterType;
use lofty::file::TaggedFileExt;
use lofty::picture::PictureType;

/// Folder image names checked in order, case-insensitively, before embedded art.
const FOLDER_NAMES: &[&str] = &["cover", "folder", "front", "album", "albumart"];
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];

#[derive(Debug, Clone)]
pub enum CoverSource {
    File(PathBuf),
    Embedded(PathBuf),
}

/// Straight-alpha RGBA8 pixels, ready for `gdk::MemoryTexture`.
#[derive(Debug, Clone)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A folder image if there is one, otherwise embedded art in `track`.
pub fn find_cover(album_dir: &Path, track: &Path) -> CoverSource {
    folder_image(album_dir).map_or_else(
        || CoverSource::Embedded(track.to_path_buf()),
        CoverSource::File,
    )
}

/// Load an album's cover as a square: the folder image if it decodes, else the
/// art embedded in `track`. Real libraries contain empty or truncated
/// `cover.jpg` files, so a broken folder image is not the end of the search.
pub fn load_album_square(album_dir: &Path, track: &Path, size: u32) -> Result<Rgba> {
    if let Some(path) = folder_image(album_dir) {
        if let Ok(rgba) = load_square(&CoverSource::File(path), size) {
            return Ok(rgba);
        }
    }
    load_square(&CoverSource::Embedded(track.to_path_buf()), size)
}

fn folder_image(dir: &Path) -> Option<PathBuf> {
    let images: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IMAGE_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
                && fs::metadata(p).is_ok_and(|m| m.len() > 0)
        })
        .collect();
    FOLDER_NAMES.iter().find_map(|name| {
        images
            .iter()
            .find(|p| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            })
            .cloned()
    })
}

/// Decode a cover and crop-scale it to a `size`×`size` square.
pub fn load_square(source: &CoverSource, size: u32) -> Result<Rgba> {
    let img = match source {
        CoverSource::File(path) => image::ImageReader::open(path)?
            .with_guessed_format()?
            .decode()
            .with_context(|| format!("decoding {}", path.display()))?,
        CoverSource::Embedded(track) => {
            let data = embedded_picture(track)?;
            image::load_from_memory(&data)
                .with_context(|| format!("decoding art embedded in {}", track.display()))?
        }
    };
    let rgba = img
        .resize_to_fill(size, size, FilterType::Triangle)
        .into_rgba8();
    Ok(Rgba {
        width: rgba.width(),
        height: rgba.height(),
        pixels: rgba.into_raw(),
    })
}

fn embedded_picture(track: &Path) -> Result<Vec<u8>> {
    let tagged =
        lofty::read_from_path(track).with_context(|| format!("reading {}", track.display()))?;
    let pictures = tagged.tags().iter().flat_map(|t| t.pictures());
    let mut best = None;
    for pic in pictures {
        if pic.pic_type() == PictureType::CoverFront {
            return Ok(pic.data().to_vec());
        }
        best.get_or_insert_with(|| pic.data().to_vec());
    }
    best.ok_or_else(|| anyhow!("no embedded art in {}", track.display()))
}
