//! Album covers: set one from an image file, or find one on the Cover Art
//! Archive by MusicBrainz release (tagged, or looked up by barcode, then by
//! artist and title). Nothing is saved until the caller has shown the image
//! and the user has agreed. The old cover goes to the trash, so it can be
//! undone.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::apply::{Done, Journal};
use crate::{Error, Result};

/// Sent with every request. Deliberately generic: no user details.
const USER_AGENT: &str = "Kyumus/0.1 (local music player)";
const MAX_IMAGE: u64 = 40 * 1024 * 1024;

/// The file extension for image bytes, if they're a JPEG, PNG or WebP.
pub fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Make `bytes` the cover of the album in `album_dir` (as `cover.<ext>`).
/// Any existing folder cover goes to the trash first.
pub fn set_cover(album_dir: &Path, bytes: &[u8], title: &str) -> Result<Journal> {
    let ext =
        image_ext(bytes).ok_or_else(|| Error::Image("not a JPEG, PNG or WebP image".into()))?;
    // Check it decodes before touching anything.
    image_check(bytes)?;
    let mut j = Journal::new(title, album_dir);
    let tmp = album_dir.join(".cover.kyumus-part");
    fs::write(&tmp, bytes)?;
    // Every image the library would take as the folder cover.
    while let Some(old) = kyumus_art::folder_image(album_dir) {
        match crate::trash::delete(&old) {
            Ok(d) => j.done.push(d),
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                let _ = crate::undo(&j);
                return Err(Error::Trash(old, e.to_string()));
            }
        }
    }
    let dst = album_dir.join(format!("cover.{ext}"));
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        let _ = crate::undo(&j);
        return Err(e.into());
    }
    j.done.push(Done::Copied { dst });
    Ok(j)
}

fn image_check(bytes: &[u8]) -> Result<()> {
    let dir = std::env::temp_dir().join(format!("kyumus-cover-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let p = dir.join(format!("check.{}", image_ext(bytes).unwrap_or("jpg")));
    fs::write(&p, bytes)?;
    let r = kyumus_art::decode(&kyumus_art::CoverSource::File(p.clone()));
    let _ = fs::remove_dir_all(&dir);
    match r {
        Ok(img) if img.width() >= 100 && img.height() >= 100 => Ok(()),
        Ok(_) => Err(Error::Image("the image is too small to be a cover".into())),
        Err(e) => Err(Error::Image(format!("the image could not be read: {e}"))),
    }
}

/// What to look for.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub musicbrainz_release: Option<String>,
    pub barcode: Option<String>,
    pub artist: String,
    pub album: String,
}

/// A cover found online, for the user to confirm.
#[derive(Debug, Clone)]
pub struct Found {
    pub release: String,
    /// What MusicBrainz calls the release, to show beside the image.
    pub title: String,
    pub artist: String,
    /// How the release was found: "tagged", "barcode" or "search".
    pub via: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    id: String,
    #[serde(default)]
    score: u32,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<Credit>,
}

#[derive(Deserialize)]
struct Credit {
    #[serde(default)]
    name: String,
}

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent()
}

fn net(e: ureq::Error) -> Error {
    Error::Net(e.to_string())
}

/// Lucene's special characters, escaped for a MusicBrainz query.
fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "+-&|!(){}[]^\"~*?:\\/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn search(agent: &ureq::Agent, query: &str) -> Result<Vec<Release>> {
    let get = || {
        agent
            .get("https://musicbrainz.org/ws/2/release/")
            .query("query", query)
            .query("fmt", "json")
            .query("limit", "5")
            .call()
    };
    // MusicBrainz answers 503 when busy or asking clients to slow down:
    // back off and try again a couple of times.
    let mut attempt = 0;
    let mut resp = loop {
        match get() {
            Err(ureq::Error::StatusCode(503)) if attempt < 3 => {
                attempt += 1;
                std::thread::sleep(Duration::from_secs(2 * attempt));
            }
            Err(ureq::Error::StatusCode(503)) => {
                return Err(Error::Net(
                    "MusicBrainz is busy; try again in a minute".into(),
                ));
            }
            r => break r.map_err(|e| Error::Net(format!("MusicBrainz: {e}")))?,
        }
    };
    let body = resp.body_mut().read_to_string().map_err(net)?;
    let s: Search = serde_json::from_str(&body).map_err(|e| Error::Net(e.to_string()))?;
    Ok(s.releases)
}

/// The release's front cover, or `None` if the archive has none.
fn front(agent: &ureq::Agent, mbid: &str) -> Result<Option<Vec<u8>>> {
    let url = format!("https://coverartarchive.org/release/{mbid}/front-1200");
    match agent.get(&url).call() {
        Ok(mut r) => {
            let bytes = r
                .body_mut()
                .with_config()
                .limit(MAX_IMAGE)
                .read_to_vec()
                .map_err(net)?;
            Ok(image_ext(&bytes).is_some().then_some(bytes))
        }
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(net(e)),
    }
}

#[derive(Deserialize)]
struct CaaListing {
    images: Vec<CaaImage>,
}

#[derive(Deserialize)]
struct CaaImage {
    #[serde(default)]
    types: Vec<String>,
    #[serde(default)]
    front: bool,
    image: String,
}

/// The front cover at full size, if the Cover Art Archive has one.
pub fn release_front(mbid: &str) -> Result<Option<Vec<u8>>> {
    front(&agent(), mbid)
}

/// Every scan the Cover Art Archive holds for a release apart from the
/// front (back, booklet pages, the disc itself, obi, …), at original
/// size, named by type: "scan back.jpg", "scan booklet 02.jpg".
pub fn release_scans(mbid: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let agent = agent();
    let url = format!("https://coverartarchive.org/release/{mbid}");
    let listing: CaaListing = match agent.get(&url).call() {
        Ok(mut r) => {
            let body = r.body_mut().read_to_string().map_err(net)?;
            serde_json::from_str(&body).map_err(|e| Error::Net(e.to_string()))?
        }
        Err(ureq::Error::StatusCode(404)) => return Ok(Vec::new()),
        Err(e) => return Err(net(e)),
    };
    let mut counts: std::collections::HashMap<String, usize> = Default::default();
    let mut out = Vec::new();
    for img in listing.images.iter().filter(|i| !i.front) {
        let kind = img
            .types
            .first()
            .map_or_else(|| "other".to_owned(), |t| t.to_lowercase());
        let n = counts.entry(kind.clone()).or_default();
        *n += 1;
        let bytes = match agent.get(img.image.replace("http://", "https://")).call() {
            Ok(mut r) => r
                .body_mut()
                .with_config()
                .limit(MAX_IMAGE)
                .read_to_vec()
                .map_err(net)?,
            Err(ureq::Error::StatusCode(404)) => continue,
            Err(e) => return Err(net(e)),
        };
        let Some(ext) = image_ext(&bytes) else {
            continue;
        };
        out.push((format!("scan {kind} {:02}.{ext}", *n), bytes));
    }
    Ok(out)
}

/// Look for a cover: the tagged release first, then a barcode lookup, then
/// an artist and title search (accepting only close matches).
pub fn find_online(q: &Query) -> Result<Option<Found>> {
    let agent = agent();
    if let Some(id) = &q.musicbrainz_release
        && let Some(bytes) = front(&agent, id)?
    {
        return Ok(Some(Found {
            release: id.clone(),
            title: q.album.clone(),
            artist: q.artist.clone(),
            via: "tagged",
            bytes,
        }));
    }
    let mut queries: Vec<(String, &'static str)> = Vec::new();
    if let Some(b) = q
        .barcode
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        queries.push((format!("barcode:{}", escape(b)), "barcode"));
    }
    if !q.album.is_empty() {
        let mut s = format!("release:\"{}\"", escape(&q.album));
        if !q.artist.is_empty() {
            s.push_str(&format!(" AND artist:\"{}\"", escape(&q.artist)));
        }
        queries.push((s, "search"));
    }
    for (i, (query, via)) in queries.iter().enumerate() {
        if i > 0 {
            // MusicBrainz allows one request a second.
            std::thread::sleep(Duration::from_millis(1100));
        }
        for r in search(&agent, query)?.into_iter().filter(|r| r.score >= 90) {
            if let Some(bytes) = front(&agent, &r.id)? {
                return Ok(Some(Found {
                    artist: r
                        .artist_credit
                        .iter()
                        .map(|c| c.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    release: r.id,
                    title: r.title,
                    via,
                    bytes,
                }));
            }
        }
    }
    Ok(None)
}

/// Images in `dir`, for the cover chooser to start in.
pub fn images_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| kyumus_art::is_image(p))
        .collect();
    v.sort();
    v
}

pub fn read_image(path: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_IMAGE {
        return Err(io::Error::other("the image is too large"));
    }
    fs::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_images_and_escapes_queries() {
        assert_eq!(image_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(image_ext(b"\x89PNG\r\n\x1a\n...."), Some("png"));
        assert_eq!(image_ext(b"%PDF"), None);
        assert_eq!(escape("AC/DC: Live!"), "AC\\/DC\\: Live\\!");
    }
}
