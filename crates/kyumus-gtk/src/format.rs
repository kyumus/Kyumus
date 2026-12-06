//! Text for numbers, durations and audio formats.

use kyumus_library::Quality;

/// `24/96`, `16/44.1`, or the codec for lossy files.
pub fn short_quality(q: &Quality) -> String {
    if let Some(n) = q.dsd_multiple() {
        return format!("DSD{n}");
    }
    match (q.lossless, q.bit_depth, q.sample_rate) {
        (true, Some(b), Some(r)) => format!("{b}/{}", khz(r)),
        _ => q.codec.clone(),
    }
}

pub fn khz(rate: u32) -> String {
    let k = rate as f64 / 1000.0;
    if k.fract() == 0.0 {
        format!("{k:.0}")
    } else {
        format!("{k}")
    }
}

/// `1 album`, `12 albums`, in the user's language.
pub fn count(n: u32, noun: &str) -> String {
    use crate::i18n::ntr;
    match noun {
        "album" => ntr("{n} album", "{n} albums", n),
        "artist" => ntr("{n} artist", "{n} artists", n),
        "copy" => ntr("{n} copy", "{n} copies", n),
        "day" => ntr("{n} day", "{n} days", n),
        "file" => ntr("{n} file", "{n} files", n),
        "genre" => ntr("{n} genre", "{n} genres", n),
        "tag" => ntr("{n} tag", "{n} tags", n),
        "movement" => ntr("{n} movement", "{n} movements", n),
        "recording" => ntr("{n} recording", "{n} recordings", n),
        "track" => ntr("{n} track", "{n} tracks", n),
        "Track" => ntr("{n} Track", "{n} Tracks", n),
        "work" => ntr("{n} work", "{n} works", n),
        _ if n == 1 => format!("1 {noun}"),
        _ => format!("{n} {noun}s"),
    }
}

/// `4:05`, `1:02:09`.
pub fn track_time(ms: u64) -> String {
    let s = (ms + 500) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// `44 min`, `1 h 12 min`.
pub fn total_time(ms: u64) -> String {
    let min = (ms + 30_000) / 60_000;
    if min >= 60 {
        crate::i18n::trf("{h} h {m} min", &[("h", &(min / 60)), ("m", &(min % 60))])
    } else {
        crate::i18n::trf("{m} min", &[("m", &min)])
    }
}

/// A path for display, with the home folder as `~`.
pub fn short_path(p: &std::path::Path) -> String {
    let home = adw::glib::home_dir();
    match p.strip_prefix(&home) {
        Ok(rest) if home.parent().is_some() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        let q = Quality {
            codec: "FLAC".into(),
            lossless: true,
            sample_rate: Some(88_200),
            bit_depth: Some(24),
        };
        assert_eq!(short_quality(&q), "24/88.2");
        assert_eq!(track_time(245_400), "4:05");
        assert_eq!(track_time(3_729_000), "1:02:09");
        assert_eq!(total_time(2_640_000), "44 min");
        assert_eq!(total_time(4_320_000), "1 h 12 min");
        assert_eq!(count(1, "album"), "1 album");
        assert_eq!(count(2, "copy"), "2 copies");
    }
}
