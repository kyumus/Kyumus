//! Undoing pre-emphasis on tracks tagged `PREEMPHASIS=1`.
//!
//! Some CDs, mostly from the 1980s, were mastered with a 50/15 µs treble
//! boost that the player is meant to take off again. When enabled, a probe
//! where audio enters the output bin filters those tracks' samples in place.
//! It decides per track from the stream's own tags, so it switches exactly at
//! a gapless boundary, and it never touches any other track: their samples
//! pass through unchanged, so bit-perfect playback is unaffected.
//!
//! The filter is a high shelf fitted to the analogue curve
//! H(s) = (1 + s·15 µs) / (1 + s·50 µs): within 0.05 dB of it from
//! 20 Hz to 20 kHz at 44.1 kHz (0.03 dB at 48 kHz, 0.06 dB at 32 kHz).
//!
//! Processes interleaved PCM in place; the desktop runs it from a GStreamer
//! probe, which decides per track from the stream's tags.

use crate::sample::Sample;

/// `PREEMPHASIS=1` (any case) in a tag such as a Vorbis comment.
pub fn is_preemphasis(comment: &str) -> bool {
    comment.split_once('=').is_some_and(|(k, v)| {
        k.trim().eq_ignore_ascii_case("PREEMPHASIS")
            && matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
    })
}

/// The de-emphasis filter for one stream.
pub struct Filter {
    sample: Sample,
    channels: usize,
    coeffs: Biquad,
    /// Per channel: the two delay elements of a transposed direct form II.
    z: Vec<[f64; 2]>,
}

impl Filter {
    pub fn new(sample: Sample, channels: usize, rate: u32) -> Self {
        Self {
            sample,
            channels,
            coeffs: Biquad::deemphasis(rate),
            z: vec![[0.0; 2]; channels],
        }
    }

    /// Back to rest: for a new track, a seek, or switching on.
    pub fn reset(&mut self) {
        self.z.iter_mut().for_each(|z| *z = [0.0; 2]);
    }

    /// Filters whole frames of `data` in place.
    pub fn process(&mut self, data: &mut [u8]) {
        let (sample, channels, f) = (self.sample, self.channels, self.coeffs);
        if channels == 0 {
            return;
        }
        let width = sample.bytes();
        for frame in data.chunks_exact_mut(width * channels) {
            for (c, b) in frame.chunks_exact_mut(width).enumerate() {
                let z = &mut self.z[c];
                let x = sample.read(b);
                let y = f.b0 * x + z[0];
                z[0] = f.b1 * x - f.a1 * y + z[1];
                z[1] = f.b2 * x - f.a2 * y;
                sample.write(b, y);
            }
        }
    }
}

/// Normalised so a0 = 1.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    /// The de-emphasis shelf for `rate`. Corner, gain and Q were fitted per
    /// rate (minimax error against the analogue curve, 20 Hz–20 kHz); rates
    /// without their own fit use the 44.1 kHz one, within 0.75 dB up to
    /// 192 kHz.
    fn deemphasis(rate: u32) -> Self {
        let (f0, gain_db, q) = match rate {
            32_000 => (4907.256, -8.813_592, 0.465_694_8),
            48_000 => (5306.932, -9.573_126, 0.473_011_9),
            _ => (5263.911, -9.479_550, 0.468_752_7),
        };
        Self::high_shelf(f64::from(rate), f0, gain_db, q)
    }

    /// The Audio EQ Cookbook high shelf.
    fn high_shelf(fs: f64, f0: f64, gain_db: f64, q: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * f0 / fs;
        let (sin, cos) = w0.sin_cos();
        let r = 2.0 * a.sqrt() * sin / (2.0 * q);
        let a0 = (a + 1.0) - (a - 1.0) * cos + r;
        Self {
            b0: a * ((a + 1.0) + (a - 1.0) * cos + r) / a0,
            b1: -2.0 * a * ((a - 1.0) + (a + 1.0) * cos) / a0,
            b2: a * ((a + 1.0) + (a - 1.0) * cos - r) / a0,
            a1: 2.0 * ((a - 1.0) - (a + 1.0) * cos) / a0,
            a2: ((a + 1.0) - (a - 1.0) * cos - r) / a0,
        }
    }

    /// Gain in dB at `freq`.
    #[cfg(test)]
    fn gain_db(&self, fs: f64, freq: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * freq / fs;
        // |H(e^jw)| with z^-1 = e^-jw.
        let (c1, s1) = (w.cos(), -w.sin());
        let (c2, s2) = ((2.0 * w).cos(), -(2.0 * w).sin());
        let num = (
            self.b0 + self.b1 * c1 + self.b2 * c2,
            self.b1 * s1 + self.b2 * s2,
        );
        let den = (
            1.0 + self.a1 * c1 + self.a2 * c2,
            self.a1 * s1 + self.a2 * s2,
        );
        10.0 * ((num.0.powi(2) + num.1.powi(2)) / (den.0.powi(2) + den.1.powi(2))).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The analogue 50/15 µs de-emphasis curve, in dB.
    fn reference_db(freq: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * freq;
        let (t1, t2) = (50e-6, 15e-6);
        10.0 * ((1.0 + (w * t2).powi(2)) / (1.0 + (w * t1).powi(2))).log10()
    }

    #[test]
    fn matches_the_analogue_curve() {
        for (rate, tolerance) in [
            (44_100, 0.06),
            (48_000, 0.04),
            (32_000, 0.07),
            (96_000, 0.75),
        ] {
            let f = Biquad::deemphasis(rate);
            let fs = f64::from(rate);
            let top = 20_000f64.min(fs * 0.4535);
            let mut freq = 20.0;
            while freq <= top {
                let err = (f.gain_db(fs, freq) - reference_db(freq)).abs();
                assert!(err < tolerance, "{rate} Hz: {err:.3} dB off at {freq} Hz");
                freq *= 1.02;
            }
        }
        // The landmarks: flat at the bottom, about -9 dB at 16 kHz.
        let f = Biquad::deemphasis(44_100);
        assert!(f.gain_db(44_100.0, 20.0).abs() < 0.01);
        assert!((f.gain_db(44_100.0, 16_000.0) - -9.04).abs() < 0.06);
    }

    #[test]
    fn recognises_the_tag() {
        assert!(is_preemphasis("PREEMPHASIS=1"));
        assert!(is_preemphasis("preemphasis=true"));
        assert!(!is_preemphasis("PREEMPHASIS=0"));
        assert!(!is_preemphasis("COMMENT=PREEMPHASIS=1"));
    }

    /// Fixed test signals in every sample format, in uneven buffers, against
    /// fingerprints of the output recorded from the desktop's filter before
    /// it moved here: the move changed nothing, to the bit.
    #[test]
    fn output_matches_the_desktop_before_the_move() {
        let expected: &[(u32, Sample, u64)] = &[
            (32_000, Sample::S16, 0x1e667abd7f66ea15),
            (32_000, Sample::S24, 0x75320ac78b756e67),
            (32_000, Sample::S24In32, 0x4778091100f350f5),
            (32_000, Sample::S32, 0x2d5e6f4ec83b09e0),
            (32_000, Sample::F32, 0x89d7e020518ad0ae),
            (32_000, Sample::F64, 0xb3f4f4ea4f9542da),
            (44_100, Sample::S16, 0x93e38ef983990b8b),
            (44_100, Sample::S24, 0xd2832ba7d9defb6f),
            (44_100, Sample::S24In32, 0x5854e91c33e0dc28),
            (44_100, Sample::S32, 0x9bbfdd3a79f49334),
            (44_100, Sample::F32, 0x42866a456e9a4f81),
            (44_100, Sample::F64, 0x010e0755f94bbb38),
            (48_000, Sample::S16, 0x82cd4fe10cdc6049),
            (48_000, Sample::S24, 0xc86a22565e5fa8c1),
            (48_000, Sample::S24In32, 0xbd39f060ce31691e),
            (48_000, Sample::S32, 0x730d9f547b657678),
            (48_000, Sample::F32, 0xb0a889298e62298b),
            (48_000, Sample::F64, 0x2f5dcd6e3efacad3),
            (96_000, Sample::S16, 0x85245f44f8a87cb7),
            (96_000, Sample::S24, 0xca99f32f693e7afe),
            (96_000, Sample::S24In32, 0x883ebd93363b4f44),
            (96_000, Sample::S32, 0x7518ed1a5befe34c),
            (96_000, Sample::F32, 0xf8261dde496d2340),
            (96_000, Sample::F64, 0x874048eeb407adf2),
        ];
        for &(rate, sample, hash) in expected {
            let sig = crate::golden::signal(rate, rate as usize / 2);
            let mut data = Vec::new();
            for f in &sig {
                for v in f {
                    let mut b = [0u8; 8];
                    let scaled = match sample.range() {
                        Some((_, hi)) => v * hi,
                        None => *v,
                    };
                    sample.write(&mut b, scaled);
                    data.extend_from_slice(&b[..sample.bytes()]);
                }
            }
            let mut f = Filter::new(sample, 2, rate);
            let frame = sample.bytes() * 2;
            let (mut at, mut n) = (0, 1);
            while at < data.len() {
                let end = (at + n * frame).min(data.len());
                f.process(&mut data[at..end]);
                at = end;
                n = n * 7 % 1013 + 1;
            }
            assert_eq!(crate::golden::fnv(data), hash, "{rate} Hz {sample:?}");
        }
    }
}
