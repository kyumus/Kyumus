//! Lyrics from the music itself: an `.lrc` file beside the track, or lyrics
//! embedded in its tags. LRC timestamps make them "synced".

use std::path::{Path, PathBuf};
use std::time::Duration;

use lofty::file::TaggedFileExt;
use lofty::tag::ItemKey;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// When the line starts; `None` throughout for unsynced lyrics.
    pub at: Option<Duration>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LyricsSource {
    /// An `.lrc` file beside the track.
    File(PathBuf),
    Embedded,
    /// Looked up online (LRCLIB) and cached.
    Online,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    pub source: LyricsSource,
}

impl Lyrics {
    pub fn synced(&self) -> bool {
        self.lines.first().is_some_and(|l| l.at.is_some())
    }

    /// The line playing at `pos`: the last one starting at or before it.
    pub fn line_at(&self, pos: Duration) -> Option<usize> {
        if !self.synced() {
            return None;
        }
        let i = self
            .lines
            .partition_point(|l| l.at.is_some_and(|t| t <= pos));
        i.checked_sub(1)
    }
}

/// Parse a `[mm:ss.xx]` stamp's inside.
fn stamp(s: &str) -> Option<Duration> {
    let (m, rest) = s.split_once(':')?;
    let m: u64 = m.trim().parse().ok()?;
    // "ss.xx", "ss:xx" or "ss".
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let sec: u64 = sec.trim().parse().ok()?;
    if sec >= 60 {
        return None;
    }
    let ms = match frac {
        Some(f) if !f.is_empty() && f.len() <= 3 && f.bytes().all(|b| b.is_ascii_digit()) => {
            let v: u64 = f.parse().ok()?;
            v * 10u64.pow(3 - f.len() as u32)
        }
        Some(_) => return None,
        None => 0,
    };
    Some(Duration::from_millis(m * 60_000 + sec * 1000 + ms))
}

/// Remove enhanced-LRC word stamps (`<00:12.34>`).
fn strip_word_stamps(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        match rest[i..].find('>') {
            Some(j) if stamp(&rest[i + 1..i + j]).is_some() => rest = &rest[i + j + 1..],
            _ => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parse lyrics text: LRC if it has line stamps, otherwise plain lines.
pub fn parse(text: &str) -> Vec<Line> {
    let mut offset_ms: i64 = 0;
    let mut timed: Vec<Line> = Vec::new();
    let mut plain: Vec<Line> = Vec::new();
    for raw in text.lines() {
        let raw = raw.trim_start_matches('\u{feff}').trim_end();
        let mut rest = raw.trim_start();
        let mut stamps = Vec::new();
        let mut tag_only = false;
        while let Some(inner) = rest.strip_prefix('[') {
            let Some(end) = inner.find(']') else { break };
            let body = &inner[..end];
            if let Some(t) = stamp(body) {
                stamps.push(t);
            } else if let Some((k, v)) = body.split_once(':')
                && k.chars().all(|c| c.is_ascii_alphabetic())
            {
                // ID tags: [ar:…], [ti:…], [offset:+250].
                if k.eq_ignore_ascii_case("offset") {
                    offset_ms = v.trim().trim_start_matches('+').parse().unwrap_or(0);
                }
                tag_only = true;
            } else {
                break;
            }
            rest = &inner[end + 1..];
        }
        if stamps.is_empty() {
            if !tag_only {
                plain.push(Line {
                    at: None,
                    text: raw.trim().to_owned(),
                });
            }
            continue;
        }
        let text = strip_word_stamps(rest);
        for t in stamps {
            timed.push(Line {
                at: Some(t),
                text: text.clone(),
            });
        }
    }
    if timed.is_empty() {
        // Trim blank lines at either end; keep blank lines between verses.
        while plain.first().is_some_and(|l| l.text.is_empty()) {
            plain.remove(0);
        }
        while plain.last().is_some_and(|l| l.text.is_empty()) {
            plain.pop();
        }
        return plain;
    }
    // A positive offset shows lines earlier.
    for l in &mut timed {
        if let Some(t) = l.at {
            let ms = t.as_millis() as i64 - offset_ms;
            l.at = Some(Duration::from_millis(ms.max(0) as u64));
        }
    }
    timed.sort_by_key(|l| l.at);
    timed
}

/// The `.lrc` file beside `audio`, if there is one.
pub fn sidecar(audio: &Path) -> Option<PathBuf> {
    let stem = audio.file_stem()?.to_string_lossy().into_owned();
    let dir = audio.parent()?;
    for ext in ["lrc", "LRC", "Lrc"] {
        let p = dir.join(format!("{stem}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Lyrics embedded in the file's tags.
fn embedded(audio: &Path) -> Option<String> {
    let f = lofty::read_from_path(audio).ok()?;
    for tag in f.tags() {
        if let Some(s) = tag
            .get_string(ItemKey::Lyrics)
            .filter(|s| !s.trim().is_empty())
        {
            return Some(s.to_owned());
        }
    }
    None
}

/// Lyrics found with the track: synced beats unsynced, and a sidecar file
/// beats embedded text of the same kind.
pub fn read_local(audio: &Path) -> Option<Lyrics> {
    let file = sidecar(audio).and_then(|p| {
        let bytes = std::fs::read(&p).ok()?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Some(Lyrics {
            lines: parse(&text),
            source: LyricsSource::File(p),
        })
    });
    if file.as_ref().is_some_and(Lyrics::synced) {
        return file;
    }
    let emb = embedded(audio).map(|t| Lyrics {
        lines: parse(&t),
        source: LyricsSource::Embedded,
    });
    match (file, emb) {
        (_, Some(e)) if e.synced() => Some(e),
        (Some(f), _) if !f.lines.is_empty() => Some(f),
        (_, Some(e)) if !e.lines.is_empty() => Some(e),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Option<Duration> {
        Some(Duration::from_millis(n))
    }

    #[test]
    fn parses_lrc() {
        let l = parse(
            "[ar:Someone]\n[ti:Song]\n[offset:+100]\n\
             [00:12.30]First <00:12.50>line\n\
             [00:05.1][01:00.00]Chorus\n\
             [00:20]\n\
             [00:25:50]Colon hundredths\n\
             not a stamp line\n",
        );
        let got: Vec<(Option<Duration>, &str)> =
            l.iter().map(|l| (l.at, l.text.as_str())).collect();
        assert_eq!(
            got,
            [
                (ms(5000), "Chorus"),
                (ms(12_200), "First line"),
                (ms(19_900), ""),
                (ms(25_400), "Colon hundredths"),
                (ms(59_900), "Chorus"),
            ]
        );
        let ly = Lyrics {
            lines: l,
            source: LyricsSource::Embedded,
        };
        assert!(ly.synced());
        assert_eq!(ly.line_at(Duration::from_secs(1)), None);
        assert_eq!(ly.line_at(Duration::from_millis(12_200)), Some(1));
        assert_eq!(ly.line_at(Duration::from_secs(30)), Some(3));
        assert_eq!(ly.line_at(Duration::from_secs(600)), Some(4));
    }

    #[test]
    fn parses_plain() {
        let l = parse("\n\nVerse one\nline two\n\nVerse [two]\n\n");
        let texts: Vec<&str> = l.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Verse one", "line two", "", "Verse [two]"]);
        assert!(l.iter().all(|l| l.at.is_none()));
    }

    #[test]
    fn sidecar_preferred_when_synced() {
        let dir = std::env::temp_dir().join(format!("kyumus-lrc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("01 Song.flac");
        std::fs::write(&audio, b"not really audio").unwrap();
        assert!(read_local(&audio).is_none());
        std::fs::write(dir.join("01 Song.lrc"), "[00:01.00]Hello\n").unwrap();
        let l = read_local(&audio).unwrap();
        assert!(l.synced());
        assert_eq!(l.source, LyricsSource::File(dir.join("01 Song.lrc")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
