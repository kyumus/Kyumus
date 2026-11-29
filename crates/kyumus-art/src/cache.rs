//! On-disk cache of pre-scaled square covers.
//!
//! Each source image is decoded once and written as JPEG at every size in
//! [`SIZES`]. Files are named by a hash of the source's identity, modification
//! time and length, so a changed cover gets a new name and stale files are
//! never served.

use std::fs;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;

use crate::{CoverSource, Palette, decode, fnv1a};

/// Cached square sizes in pixels. 256 for dense grids, 512 for large tiles
/// and HiDPI. Full-size art for the album hero is decoded from the source.
pub const SIZES: [u32; 2] = [256, 512];
const JPEG_QUALITY: u8 = 88;
const PALETTE_PX: u32 = 64;

#[derive(Debug, Clone)]
pub struct ArtCache {
    dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedArt {
    /// Cache key; files are `<hash>-<size>.jpg`.
    pub hash: String,
    pub palette: Palette,
}

impl ArtCache {
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path of the cached square for `hash` at the smallest cached size ≥ `size`.
    pub fn path(&self, hash: &str, size: u32) -> PathBuf {
        let size = SIZES
            .iter()
            .copied()
            .find(|s| *s >= size)
            .unwrap_or(SIZES[SIZES.len() - 1]);
        self.dir.join(format!("{hash}-{size}.jpg"))
    }

    /// The cache key for `source` in its current state on disk.
    pub fn key(source: &CoverSource) -> io::Result<String> {
        let meta = fs::metadata(source.path())?;
        let mtime = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let id = format!("{}\u{1f}{mtime}\u{1f}{}", source.descriptor(), meta.len());
        Ok(format!("{:016x}", fnv1a(id.as_bytes())))
    }

    /// Decode `source` and write every cached size, unless already present.
    /// `palette` is reused when the files exist and the caller already knows it.
    pub fn store(
        &self,
        source: &CoverSource,
        known_palette: Option<&Palette>,
    ) -> Result<CachedArt> {
        let hash =
            Self::key(source).with_context(|| format!("reading {}", source.path().display()))?;
        let complete = SIZES.iter().all(|s| self.path(&hash, *s).exists());
        if complete && let Some(p) = known_palette {
            return Ok(CachedArt {
                hash,
                palette: p.clone(),
            });
        }

        let img = decode(source)?;
        // One expensive resample from the source to the largest size, then
        // each smaller size (and the palette thumbnail) from the one above.
        let side = img.width().min(img.height());
        let mut sizes = SIZES;
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        let mut current = img;
        for size in sizes {
            // Never upscale: a 300 px source is stored at 300 px in both slots.
            let target = size.min(side).max(1);
            current = current.resize_to_fill(target, target, FilterType::Lanczos3);
            let path = self.path(&hash, size);
            if path.exists() {
                continue;
            }
            let rgb = current.to_rgb8();
            write_atomic(&path, |w| {
                JpegEncoder::new_with_quality(w, JPEG_QUALITY)
                    .encode_image(&rgb)
                    .map_err(io::Error::other)
            })?;
        }
        let thumb = current
            .resize_to_fill(PALETTE_PX, PALETTE_PX, FilterType::Triangle)
            .into_rgb8();
        Ok(CachedArt {
            hash,
            palette: Palette::from_image(&thumb),
        })
    }

    /// Delete cached files whose hash is not in `keep`. Returns files removed.
    pub fn prune(&self, keep: &std::collections::HashSet<String>) -> io::Result<usize> {
        let mut removed = 0;
        for entry in fs::read_dir(&self.dir)?.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some((hash, _)) = name.split_once('-') else {
                continue;
            };
            if !keep.contains(hash) && fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<fs::File>) -> io::Result<()>,
) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut w = BufWriter::new(fs::File::create(&tmp)?);
        write(&mut w)?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    }
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, w: u32, h: u32) {
        image::RgbImage::from_pixel(w, h, image::Rgb([180, 40, 40]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn stores_each_size_once_and_reuses_it() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = ArtCache::new(tmp.path().join("cache")).unwrap();
        let src = tmp.path().join("cover.png");
        write_png(&src, 800, 600);
        let source = CoverSource::File(src);

        let art = cache.store(&source, None).unwrap();
        for size in SIZES {
            let img = image::open(cache.path(&art.hash, size)).unwrap();
            assert_eq!((img.width(), img.height()), (size, size));
        }
        assert_eq!(art.palette.accent().map(|c| c[0] > 150), Some(true));

        let again = cache.store(&source, Some(&art.palette)).unwrap();
        assert_eq!(again, art);
    }

    #[test]
    fn small_sources_are_not_upscaled() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = ArtCache::new(tmp.path().join("cache")).unwrap();
        let src = tmp.path().join("cover.png");
        write_png(&src, 300, 300);
        let art = cache.store(&CoverSource::File(src), None).unwrap();
        let img = image::open(cache.path(&art.hash, 512)).unwrap();
        assert_eq!(img.width(), 300);
    }

    #[test]
    fn prune_keeps_only_listed_hashes() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = ArtCache::new(tmp.path()).unwrap();
        fs::write(tmp.path().join("aaaa-256.jpg"), b"").unwrap();
        fs::write(tmp.path().join("bbbb-256.jpg"), b"").unwrap();
        let keep = ["aaaa".to_string()].into_iter().collect();
        assert_eq!(cache.prune(&keep).unwrap(), 1);
        assert!(tmp.path().join("aaaa-256.jpg").exists());
    }
}
