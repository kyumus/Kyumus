//! Cover art: finding it, decoding it, caching pre-scaled copies on disk and
//! extracting a colour palette for each album.

mod cache;
mod palette;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use image::DynamicImage;
use image::imageops::FilterType;
use lofty::file::TaggedFileExt;
use lofty::picture::PictureType;

pub use cache::{ArtCache, CachedArt, SIZES};
pub use palette::{Palette, Rgb, luminance};

/// Folder image names checked in order, case-insensitively, before embedded art.
const FOLDER_NAMES: &[&str] = &["cover", "folder", "front", "album", "albumart"];
pub const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CoverSource {
    File(PathBuf),
    Embedded(PathBuf),
}

impl CoverSource {
    /// The file this art comes from (the image, or the audio file holding it).
    pub fn path(&self) -> &Path {
        match self {
            Self::File(p) | Self::Embedded(p) => p,
        }
    }

    /// Stable text form, used as the cache identity in the library database.
    pub fn descriptor(&self) -> String {
        match self {
            Self::File(p) => format!("file:{}", p.display()),
            Self::Embedded(p) => format!("embedded:{}", p.display()),
        }
    }
}

/// Straight-alpha RGBA8 pixels, ready for `gdk::MemoryTexture`.
#[derive(Debug, Clone)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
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
    if let Some(path) = folder_image(album_dir)
        && let Ok(rgba) = load_square(&CoverSource::File(path), size)
    {
        return Ok(rgba);
    }
    load_square(&CoverSource::Embedded(track.to_path_buf()), size)
}

/// The best-named non-empty image in `dir` (`cover.*`, then `folder.*`, …).
pub fn folder_image(dir: &Path) -> Option<PathBuf> {
    let images: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_image(p) && fs::metadata(p).is_ok_and(|m| m.len() > 0))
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

/// Decode a cover at full size.
pub fn decode(source: &CoverSource) -> Result<DynamicImage> {
    match source {
        CoverSource::File(path) => image::ImageReader::open(path)?
            .with_guessed_format()?
            .decode()
            .with_context(|| format!("decoding {}", path.display())),
        CoverSource::Embedded(track) => {
            let data = embedded_picture(track)?;
            image::load_from_memory(&data)
                .with_context(|| format!("decoding art embedded in {}", track.display()))
        }
    }
}

/// Decode a cover and crop-scale it to a `size`×`size` square.
pub fn load_square(source: &CoverSource, size: u32) -> Result<Rgba> {
    let rgba = decode(source)?
        .resize_to_fill(size, size, FilterType::Triangle)
        .into_rgba8();
    Ok(Rgba {
        width: rgba.width(),
        height: rgba.height(),
        pixels: rgba.into_raw(),
    })
}

/// True if `track` has at least one embedded picture.
pub fn has_embedded(track: &Path) -> bool {
    embedded_picture(track).is_ok()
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

/// 64-bit FNV-1a. Stable across Rust versions, unlike `DefaultHasher`, which
/// matters because hashes name files in the on-disk cache.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_stable() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn prefers_cover_over_other_names() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["back.jpg", "folder.jpg", "cover.png"] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        fs::write(dir.path().join("cover.jpg"), b"").unwrap(); // empty: ignored
        assert_eq!(folder_image(dir.path()), Some(dir.path().join("cover.png")));
    }
}
