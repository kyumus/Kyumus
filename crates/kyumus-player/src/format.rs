//! Sample formats as reported by GStreamer caps and by ALSA `hw_params`, and the
//! bit-perfect assessment that compares them.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleFormat {
    /// Integer PCM: `bits` significant bits stored in a `container`-bit word.
    Int {
        bits: u32,
        container: u32,
    },
    Float {
        bits: u32,
    },
    Dsd,
    Unknown(String),
}

impl SampleFormat {
    /// Parse a GStreamer audio format name, e.g. `S16LE`, `S24_32LE`, `F32LE`.
    pub fn from_gst(name: &str) -> Self {
        if name.starts_with("DSD") {
            return Self::Dsd;
        }
        let body = name
            .strip_suffix("LE")
            .or_else(|| name.strip_suffix("BE"))
            .unwrap_or(name);
        let (kind, rest) = body.split_at(body.len().min(1));
        let mut parts = rest.split('_');
        let bits: Option<u32> = parts.next().and_then(|b| b.parse().ok());
        let container: Option<u32> = parts.next().and_then(|c| c.parse().ok());
        match (kind, bits) {
            ("S" | "U", Some(bits)) => Self::Int {
                bits,
                container: container.unwrap_or(bits),
            },
            ("F", Some(bits)) => Self::Float { bits },
            _ => Self::Unknown(name.to_owned()),
        }
    }

    /// Parse an ALSA PCM format name, e.g. `S16_LE`, `S24_3LE`, `S32_LE`, `DSD_U32_BE`.
    pub fn from_alsa(name: &str) -> Self {
        if name.starts_with("DSD") {
            return Self::Dsd;
        }
        let packed = name.contains("_3");
        let body = name.split('_').next().unwrap_or(name);
        let (kind, rest) = body.split_at(body.len().min(1));
        let bits: Option<u32> = rest.parse().ok();
        match (kind, bits) {
            ("S" | "U", Some(24)) => Self::Int {
                bits: 24,
                container: if packed { 24 } else { 32 },
            },
            ("S" | "U", Some(bits)) => Self::Int {
                bits,
                container: bits,
            },
            ("F" | "FLOAT", Some(bits)) => Self::Float { bits },
            _ if name.starts_with("FLOAT64") => Self::Float { bits: 64 },
            _ if name.starts_with("FLOAT") => Self::Float { bits: 32 },
            _ => Self::Unknown(name.to_owned()),
        }
    }
}

impl fmt::Display for SampleFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int { bits, container } if bits == container => write!(f, "{bits}-bit int"),
            Self::Int { bits, container } => write!(f, "{bits}-bit int in {container}"),
            Self::Float { bits } => write!(f, "{bits}-bit float"),
            Self::Dsd => write!(f, "DSD"),
            Self::Unknown(s) => write!(f, "{s}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample: SampleFormat,
    pub rate: u32,
    pub channels: u32,
}

impl fmt::Display for AudioFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let khz = self.rate as f64 / 1000.0;
        write!(f, "{} / {khz} kHz / {} ch", self.sample, self.channels)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conversion {
    Resampled {
        from: u32,
        to: u32,
    },
    DepthReduced {
        from: u32,
        to: u32,
    },
    IntToFloat,
    FloatSource,
    ChannelsChanged {
        from: u32,
        to: u32,
    },
    /// DSD decoded to PCM at this rate.
    DsdToPcm {
        rate: u32,
    },
    /// Pre-emphasis undone: the samples are filtered.
    Deemphasised,
    /// Analog character applied (tape, vinyl or tube).
    Analog {
        character: &'static str,
    },
    /// Equalizer applied, with this preset (or "Custom").
    Equalized {
        preset: &'static str,
    },
}

impl fmt::Display for Conversion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resampled { from, to } => write!(f, "resampled {from} → {to} Hz"),
            Self::DepthReduced { from, to } => write!(f, "bit depth reduced {from} → {to}"),
            Self::IntToFloat => write!(f, "converted to floating point"),
            Self::FloatSource => write!(f, "decoder outputs floating point (lossy source)"),
            Self::ChannelsChanged { from, to } => write!(f, "channels {from} → {to}"),
            Self::DsdToPcm { rate } => {
                write!(f, "DSD converted to PCM at {} kHz", *rate as f64 / 1000.0)
            }
            Self::Deemphasised => write!(f, "pre-emphasis undone"),
            Self::Equalized { preset } => write!(f, "equaliser ({preset})"),
            Self::Analog { character } => write!(f, "{} character added", character.to_lowercase()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Every source sample reaches the hardware unchanged (zero-padding into a
    /// wider container is allowed: it is lossless and reversible).
    BitPerfect,
    Converted(Vec<Conversion>),
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BitPerfect => write!(f, "bit-perfect"),
            Self::Converted(c) => {
                let parts: Vec<String> = c.iter().map(ToString::to_string).collect();
                write!(f, "NOT bit-perfect: {}", parts.join(", "))
            }
        }
    }
}

/// Compare the decoded source format with what the hardware is running at.
pub fn assess(source: &AudioFormat, hardware: &AudioFormat) -> Verdict {
    let mut conv = Vec::new();
    if source.rate != hardware.rate {
        conv.push(Conversion::Resampled {
            from: source.rate,
            to: hardware.rate,
        });
    }
    if source.channels != hardware.channels {
        conv.push(Conversion::ChannelsChanged {
            from: source.channels,
            to: hardware.channels,
        });
    }
    match (&source.sample, &hardware.sample) {
        (SampleFormat::Int { bits: s, .. }, SampleFormat::Int { container: h, .. }) if s > h => {
            conv.push(Conversion::DepthReduced { from: *s, to: *h });
        }
        (SampleFormat::Int { .. }, SampleFormat::Float { .. }) => conv.push(Conversion::IntToFloat),
        (SampleFormat::Float { .. }, _) => conv.push(Conversion::FloatSource),
        _ => {}
    }
    if conv.is_empty() {
        Verdict::BitPerfect
    } else {
        Verdict::Converted(conv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(bits: u32, container: u32) -> SampleFormat {
        SampleFormat::Int { bits, container }
    }

    #[test]
    fn parses_gst_formats() {
        assert_eq!(SampleFormat::from_gst("S16LE"), int(16, 16));
        assert_eq!(SampleFormat::from_gst("S24_32LE"), int(24, 32));
        assert_eq!(SampleFormat::from_gst("S24BE"), int(24, 24));
        assert_eq!(SampleFormat::from_gst("S32LE"), int(32, 32));
        assert_eq!(
            SampleFormat::from_gst("F32LE"),
            SampleFormat::Float { bits: 32 }
        );
        assert_eq!(SampleFormat::from_gst("DSDU32BE"), SampleFormat::Dsd);
    }

    #[test]
    fn parses_alsa_formats() {
        assert_eq!(SampleFormat::from_alsa("S16_LE"), int(16, 16));
        assert_eq!(SampleFormat::from_alsa("S24_LE"), int(24, 32));
        assert_eq!(SampleFormat::from_alsa("S24_3LE"), int(24, 24));
        assert_eq!(SampleFormat::from_alsa("S32_LE"), int(32, 32));
        assert_eq!(
            SampleFormat::from_alsa("FLOAT_LE"),
            SampleFormat::Float { bits: 32 }
        );
        assert_eq!(SampleFormat::from_alsa("DSD_U32_BE"), SampleFormat::Dsd);
    }

    fn fmt(sample: SampleFormat, rate: u32) -> AudioFormat {
        AudioFormat {
            sample,
            rate,
            channels: 2,
        }
    }

    #[test]
    fn padding_is_bit_perfect() {
        let v = assess(&fmt(int(16, 16), 44100), &fmt(int(32, 32), 44100));
        assert_eq!(v, Verdict::BitPerfect);
        let v = assess(&fmt(int(24, 32), 96000), &fmt(int(32, 32), 96000));
        assert_eq!(v, Verdict::BitPerfect);
    }

    #[test]
    fn detects_resampling_and_truncation() {
        let v = assess(&fmt(int(24, 32), 96000), &fmt(int(16, 16), 48000));
        assert_eq!(
            v,
            Verdict::Converted(vec![
                Conversion::Resampled {
                    from: 96000,
                    to: 48000
                },
                Conversion::DepthReduced { from: 24, to: 16 },
            ])
        );
    }
}
