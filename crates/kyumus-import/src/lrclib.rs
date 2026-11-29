//! Lyrics lookup on [LRCLIB](https://lrclib.net), a free, open lyrics
//! database. Sends only the track's artist, title, album and length.

use std::time::Duration;

use serde::Deserialize;

use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct Query {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration: Duration,
}

/// What LRCLIB knows about a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// LRC text with timestamps.
    Synced(String),
    Plain(String),
    Instrumental,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
    duration: Option<f64>,
}

impl Record {
    fn found(self) -> Option<Found> {
        let nonempty = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
        if let Some(s) = nonempty(self.synced_lyrics) {
            Some(Found::Synced(s))
        } else if let Some(s) = nonempty(self.plain_lyrics) {
            Some(Found::Plain(s))
        } else if self.instrumental {
            Some(Found::Instrumental)
        } else {
            None
        }
    }
}

fn net(e: ureq::Error) -> Error {
    Error::Net(format!("LRCLIB: {e}"))
}

fn json<T: serde::de::DeserializeOwned>(s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|e| Error::Net(format!("LRCLIB: {e}")))
}

/// Look `q` up: an exact match on artist, title, album and length first,
/// then a search accepting results within two seconds of the length.
pub fn find(q: &Query) -> Result<Option<Found>> {
    let agent = crate::artwork::agent();
    let secs = q.duration.as_secs_f64().round() as u64;
    let exact = agent
        .get("https://lrclib.net/api/get")
        .query("artist_name", &q.artist)
        .query("track_name", &q.title)
        .query("album_name", &q.album)
        .query("duration", secs.to_string())
        .call();
    match exact {
        Ok(mut r) => {
            let rec: Record = json(&r.body_mut().read_to_string().map_err(net)?)?;
            if let Some(f) = rec.found() {
                return Ok(Some(f));
            }
        }
        Err(ureq::Error::StatusCode(404)) => {}
        Err(e) => return Err(net(e)),
    }
    let mut r = agent
        .get("https://lrclib.net/api/search")
        .query("artist_name", &q.artist)
        .query("track_name", &q.title)
        .call()
        .map_err(net)?;
    let recs: Vec<Record> = json(&r.body_mut().read_to_string().map_err(net)?)?;
    let len = q.duration.as_secs_f64();
    let mut close: Vec<Record> = recs
        .into_iter()
        .filter(|r| r.duration.is_some_and(|d| (d - len).abs() <= 2.0))
        .collect();
    // Synced first.
    close.sort_by_key(|r| {
        r.synced_lyrics
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    });
    Ok(close.into_iter().find_map(Record::found))
}
