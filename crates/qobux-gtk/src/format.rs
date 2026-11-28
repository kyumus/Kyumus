//! Text for numbers, durations and audio formats.

use qobux_library::Quality;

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

/// `1 album`, `12 albums`.
pub fn count(n: u32, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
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
        format!("{} h {} min", min / 60, min % 60)
    } else {
        format!("{min} min")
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
    }
}
