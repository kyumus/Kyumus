//! Lyrics lookup on [LRCLIB](https://lrclib.net), a free, open lyrics
//! database. Sends only the track's artist, title, album and length.
//!
//! Answers are cached in a folder, one file per track, so each track is
//! asked about once: `KEY.lrc`, `KEY.txt`, `KEY.instrumental`, or
//! `KEY.none` (asked again after two weeks).

use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crate::lyrics::{self, Lyrics, LyricsSource};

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

fn net(e: ureq::Error) -> String {
    format!("LRCLIB: {e}")
}

fn json<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, String> {
    serde_json::from_str(s).map_err(|e| format!("LRCLIB: {e}"))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent("Kyumus/0.1 (local music player)")
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent()
}

/// Look `q` up: an exact match on artist, title, album and length first,
/// then a search accepting results within two seconds of the length.
pub fn find(q: &Query) -> Result<Option<Found>, String> {
    let agent = agent();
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

/// What a lookup came to.
#[derive(Debug, Clone)]
pub enum Answer {
    Found(Lyrics),
    Instrumental,
    None,
    Failed(String),
}

/// "Not found" answers are asked again after this long.
const RETRY_MISSING: Duration = Duration::from_secs(14 * 86_400);

fn cache_key(q: &Query) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        q.artist.to_lowercase(),
        q.title.to_lowercase(),
        q.album.to_lowercase(),
        q.duration.as_secs(),
    )
        .hash(&mut h);
    format!("{:016x}", h.finish())
}

fn online(text: &str) -> Answer {
    Answer::Found(Lyrics {
        lines: lyrics::parse(text),
        source: LyricsSource::Online,
    })
}

/// The cached answer for `q` in `dir`; `None` means "not asked yet" (or
/// asked long enough ago to ask again).
pub fn cached(q: &Query, dir: &Path) -> Option<Answer> {
    let key = cache_key(q);
    for (ext, instrumental) in [("lrc", false), ("txt", false), ("instrumental", true)] {
        if let Ok(text) = std::fs::read_to_string(dir.join(format!("{key}.{ext}"))) {
            return Some(if instrumental {
                Answer::Instrumental
            } else {
                online(&text)
            });
        }
    }
    let fresh = std::fs::metadata(dir.join(format!("{key}.none")))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < RETRY_MISSING);
    fresh.then_some(Answer::None)
}

/// Looks `q` up, from the cache in `dir` unless `force`, else on LRCLIB,
/// keeping the answer. Blocks: call it off the UI thread.
pub fn lookup(q: &Query, dir: Option<&Path>, force: bool) -> Answer {
    if !force && let Some(a) = dir.and_then(|d| cached(q, d)) {
        return a;
    }
    let remember = |ext: &str, text: &str| {
        if let Some(d) = dir {
            let _ = std::fs::create_dir_all(d);
            let _ = std::fs::write(d.join(format!("{}.{ext}", cache_key(q))), text);
        }
    };
    match find(q) {
        Ok(Some(Found::Synced(s))) => {
            remember("lrc", &s);
            online(&s)
        }
        Ok(Some(Found::Plain(s))) => {
            remember("txt", &s);
            online(&s)
        }
        Ok(Some(Found::Instrumental)) => {
            remember("instrumental", "");
            Answer::Instrumental
        }
        Ok(None) => {
            remember("none", "");
            Answer::None
        }
        Err(e) => Answer::Failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_answers_come_back() {
        let dir = std::env::temp_dir().join(format!("kyumus-lrclib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let q = Query {
            artist: "A".into(),
            title: "T".into(),
            album: "B".into(),
            duration: Duration::from_secs(200),
        };
        assert!(cached(&q, &dir).is_none());
        std::fs::write(
            dir.join(format!("{}.lrc", cache_key(&q))),
            "[00:01.00]Hello",
        )
        .unwrap();
        match cached(&q, &dir) {
            Some(Answer::Found(l)) => assert_eq!(l.lines[0].text, "Hello"),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
