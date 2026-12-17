//! Analog character: tape, vinyl and tube colouration in real time.
//!
//! Not a "smoothing" filter: the DAC already reconstructs a smooth wave.
//! Each character instead models the measurable traits of its medium:
//!
//! - Tape: soft, mostly odd-order saturation that bites harder on treble
//!   (record pre-emphasis around the saturator), a low-frequency head bump,
//!   and a gentle high-frequency loss.
//! - Vinyl: bass folded to mono below about 150 Hz as a cutting lathe does,
//!   a little cartridge crosstalk, mild even-order tracing distortion, a
//!   softer top end and a subsonic filter.
//! - Tube: asymmetric saturation rich in the 2nd harmonic, a touch of low
//!   end, and transformer roll-off at both ends.
//!
//! Noise, clicks and wow/flutter are left out on purpose.
//!
//! The saturator runs oversampled (4× up to 48 kHz, 2× up to 96 kHz) so
//! the harmonics it creates don't fold back as aliasing. Its small-signal
//! gain is 1 whatever the drive, so more drive means more colour, not more
//! level.
//!
//! Processes 64-bit float frames; the desktop runs it from a GStreamer probe
//! and the Android app from its audio output.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

/// Which medium to imitate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Character {
    #[default]
    Tape,
    Vinyl,
    Tube,
}

impl Character {
    pub const ALL: &[Character] = &[Character::Tape, Character::Vinyl, Character::Tube];

    /// Display name for the UI.
    pub fn name(self) -> &'static str {
        match self {
            Self::Tape => "Tape",
            Self::Vinyl => "Vinyl",
            Self::Tube => "Tube",
        }
    }

    /// One line on what it does, for the UI.
    pub fn description(self) -> &'static str {
        match self {
            Self::Tape => "Soft saturation, a low-end bump and gentle treble loss",
            Self::Vinyl => "Mono bass, slight crosstalk and a softer top end",
            Self::Tube => "Warm, even-harmonic saturation",
        }
    }

    fn voicing(self) -> Voicing {
        match self {
            // Drive 0.5 is +3 dB into the saturator: a -6 dBFS peak is
            // squeezed by about 1 dB.
            Self::Tape => Voicing {
                drive_db: (-3.0, 9.0),
                // Tape is mostly 3rd harmonic, with a little 2nd.
                bias: 0.02,
            },
            // Tracing distortion is subtler than tape saturation.
            Self::Vinyl => Voicing {
                drive_db: (-16.0, -4.0),
                bias: 0.35,
            },
            // About 1.5% 2nd harmonic at -18 dBFS, rising with level.
            Self::Tube => Voicing {
                drive_db: (-8.0, 4.0),
                bias: 0.3,
            },
        }
    }
}

/// The saved analog settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Analog {
    pub enabled: bool,
    pub character: Character,
    /// 0–1: how hard the saturator is driven. 0.5 is the medium's nominal
    /// level.
    pub drive: f64,
}

impl Default for Analog {
    fn default() -> Self {
        Self {
            enabled: false,
            character: Character::Tape,
            drive: 0.5,
        }
    }
}

// ---- DSP ----

struct Voicing {
    /// Saturator input gain at drive 0 and drive 1.
    drive_db: (f64, f64),
    /// Offset into the curve: more bias, more even harmonics.
    bias: f64,
}

/// One character's processing at one sample rate.
pub struct Processor {
    character: Character,
    /// Vinyl's mono bass and crosstalk, on stereo only.
    stereo: Option<Stereo>,
    channels: Vec<Chain>,
    voicing: Voicing,
    drive: f64,
}

impl Processor {
    pub fn new(character: Character, rate: u32, channels: usize) -> Self {
        let fs = f64::from(rate);
        let factor = match rate {
            0..=48_000 => 4,
            48_001..=96_000 => 2,
            _ => 1,
        };
        let filters = |v: &[Option<Biquad>]| v.iter().flatten().cloned().collect::<Vec<_>>();
        let (pre, post) = match character {
            Character::Tape => (
                filters(&[
                    // Head bump, with the small dip above it.
                    Biquad::peaking(fs, 60.0, 3.0, 1.0),
                    Biquad::peaking(fs, 150.0, -0.75, 1.5),
                    // Record pre-emphasis: treble saturates first.
                    Biquad::high_shelf(fs, 3_000.0, 4.0, 0.707),
                ]),
                filters(&[
                    // Playback de-emphasis, the exact inverse.
                    Biquad::high_shelf(fs, 3_000.0, -4.0, 0.707),
                    // Gap and spacing loss.
                    Biquad::high_shelf(fs, 10_000.0, -2.5, 0.707),
                    Biquad::lowpass(fs, 17_000.0, 0.6),
                    // Below the bump the response falls away; also blocks
                    // the DC the bias creates.
                    Biquad::highpass(fs, 20.0, 0.707),
                ]),
            ),
            Character::Vinyl => (
                Vec::new(),
                filters(&[
                    Biquad::peaking(fs, 250.0, 1.0, 0.8),
                    Biquad::high_shelf(fs, 10_000.0, -3.0, 0.707),
                    // Rumble filter.
                    Biquad::highpass(fs, 18.0, 0.707),
                ]),
            ),
            Character::Tube => (
                filters(&[Biquad::low_shelf(fs, 100.0, 1.5, 0.707)]),
                filters(&[
                    Biquad::high_shelf(fs, 15_000.0, -1.5, 0.707),
                    // Output transformer; also blocks the DC.
                    Biquad::highpass(fs, 12.0, 0.707),
                ]),
            ),
        };
        let stereo = (character == Character::Vinyl && channels == 2)
            .then(|| Biquad::highpass(fs, 150.0, 0.707))
            .flatten()
            .map(|side_highpass| Stereo {
                side_highpass,
                // About -20 dB of crosstalk: (1 - k) / (1 + k), k = 10^(-20/20).
                width: 0.818,
            });
        let chain = Chain {
            pre,
            oversampler: Oversampler::new(factor),
            post,
        };
        let voicing = character.voicing();
        let mut p = Self {
            character,
            stereo,
            channels: vec![chain; channels],
            voicing,
            drive: 0.0,
        };
        p.set_drive(0.5);
        p
    }

    /// The character this processor was made for.
    pub fn character(&self) -> Character {
        self.character
    }

    pub fn set_drive(&mut self, drive: f64) {
        let (lo, hi) = self.voicing.drive_db;
        let db = lo + (hi - lo) * drive.clamp(0.0, 1.0);
        self.drive = 10f64.powf(db / 20.0);
    }

    /// One frame, one sample per channel, in place.
    pub fn process_frame(&mut self, frame: &mut [f64]) {
        if let (Some(st), [l, r]) = (&mut self.stereo, &mut *frame) {
            let mid = (*l + *r) * 0.5;
            let side = st.side_highpass.process((*l - *r) * 0.5) * st.width;
            *l = mid + side;
            *r = mid - side;
        }
        let shaper = Shaper::new(self.drive, self.voicing.bias);
        for (x, chain) in frame.iter_mut().zip(&mut self.channels) {
            *x = chain.process(*x, &shaper);
        }
    }
}

struct Stereo {
    side_highpass: Biquad,
    /// Side gain after the high-pass.
    width: f64,
}

/// One channel: linear filters around the oversampled saturator.
#[derive(Clone)]
struct Chain {
    pre: Vec<Biquad>,
    oversampler: Oversampler,
    post: Vec<Biquad>,
}

impl Chain {
    fn process(&mut self, x: f64, shaper: &Shaper) -> f64 {
        let x = self.pre.iter_mut().fold(x, |x, f| f.process(x));
        let x = self.oversampler.process(x, |v| shaper.apply(v));
        self.post.iter_mut().fold(x, |x, f| f.process(x))
    }
}

/// A biased tanh, scaled so its slope at 0 is 1.
struct Shaper {
    drive: f64,
    bias: f64,
    offset: f64,
    scale: f64,
}

impl Shaper {
    fn new(drive: f64, bias: f64) -> Self {
        let offset = bias.tanh();
        Self {
            drive,
            bias,
            offset,
            scale: 1.0 / (drive * (1.0 - offset * offset)),
        }
    }

    fn apply(&self, x: f64) -> f64 {
        ((self.drive * x + self.bias).tanh() - self.offset) * self.scale
    }
}

/// Runs a function at `factor` times the sample rate: polyphase
/// interpolation, the function, then decimation, with one Kaiser-windowed
/// sinc low-pass at the original Nyquist for both.
#[derive(Clone)]
struct Oversampler {
    factor: usize,
    /// `phases[k][j]`: tap `j * factor + k`, times `factor`.
    phases: Vec<Vec<f64>>,
    taps: Vec<f64>,
    input: Ring,
    output: Ring,
}

/// Taps per phase.
const TAPS_PER_PHASE: usize = 48;

impl Oversampler {
    fn new(factor: usize) -> Self {
        if factor <= 1 {
            return Self {
                factor: 1,
                phases: Vec::new(),
                taps: Vec::new(),
                input: Ring::new(0),
                output: Ring::new(0),
            };
        }
        let n = factor * TAPS_PER_PHASE;
        let centre = (n - 1) as f64 / 2.0;
        let cutoff = 0.5 / factor as f64;
        let beta = 8.0;
        let mut taps: Vec<f64> = (0..n)
            .map(|i| {
                let t = i as f64 - centre;
                let sinc = if t == 0.0 {
                    1.0
                } else {
                    (2.0 * PI * cutoff * t).sin() / (2.0 * PI * cutoff * t)
                };
                let w = bessel_i0(beta * (1.0 - (t / centre).powi(2)).sqrt()) / bessel_i0(beta);
                2.0 * cutoff * sinc * w
            })
            .collect();
        let sum: f64 = taps.iter().sum();
        taps.iter_mut().for_each(|t| *t /= sum);
        let phases = (0..factor)
            .map(|k| {
                (0..TAPS_PER_PHASE)
                    .map(|j| taps[j * factor + k] * factor as f64)
                    .collect()
            })
            .collect();
        Self {
            factor,
            phases,
            taps,
            input: Ring::new(TAPS_PER_PHASE),
            output: Ring::new(n),
        }
    }

    fn process(&mut self, x: f64, f: impl Fn(f64) -> f64) -> f64 {
        if self.factor == 1 {
            return f(x);
        }
        self.input.push(x);
        let history = self.input.window();
        for phase in &self.phases {
            let up: f64 = phase.iter().zip(history).map(|(h, v)| h * v).sum();
            self.output.push(f(up));
        }
        self.taps
            .iter()
            .zip(self.output.window())
            .map(|(h, v)| h * v)
            .sum()
    }
}

/// Newest first, without shifting: every value is stored twice so the
/// window is always one contiguous slice.
#[derive(Clone)]
struct Ring {
    buf: Vec<f64>,
    pos: usize,
}

impl Ring {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; 2 * len],
            pos: 0,
        }
    }

    fn push(&mut self, v: f64) {
        let len = self.buf.len() / 2;
        self.pos = (self.pos + len - 1) % len;
        self.buf[self.pos] = v;
        self.buf[self.pos + len] = v;
    }

    fn window(&self) -> &[f64] {
        let len = self.buf.len() / 2;
        &self.buf[self.pos..self.pos + len]
    }
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..50 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-16 {
            break;
        }
    }
    sum
}

/// Audio EQ Cookbook biquads in transposed direct form II, with their state.
#[derive(Clone, Debug)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z: [f64; 2],
}

impl Biquad {
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z[0];
        self.z[0] = self.b1 * x - self.a1 * y + self.z[1];
        self.z[1] = self.b2 * x - self.a2 * y;
        y
    }

    /// From unnormalised coefficients. None when `f0` is too close to
    /// Nyquist for the filter to mean anything at this rate.
    fn new(fs: f64, f0: f64, coeffs: impl Fn(f64, f64) -> [f64; 6]) -> Option<Self> {
        if f0 >= 0.45 * fs {
            return None;
        }
        let w0 = 2.0 * PI * f0 / fs;
        let [b0, b1, b2, a0, a1, a2] = coeffs(w0.cos(), w0.sin());
        Some(Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            z: [0.0; 2],
        })
    }

    fn peaking(fs: f64, f0: f64, gain_db: f64, q: f64) -> Option<Self> {
        let a = 10f64.powf(gain_db / 40.0);
        Self::new(fs, f0, |cos, sin| {
            let alpha = sin / (2.0 * q);
            [
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ]
        })
    }

    fn low_shelf(fs: f64, f0: f64, gain_db: f64, q: f64) -> Option<Self> {
        let a = 10f64.powf(gain_db / 40.0);
        Self::new(fs, f0, |cos, sin| {
            let r = 2.0 * a.sqrt() * sin / (2.0 * q);
            [
                a * ((a + 1.0) - (a - 1.0) * cos + r),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - r),
                (a + 1.0) + (a - 1.0) * cos + r,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - r,
            ]
        })
    }

    fn high_shelf(fs: f64, f0: f64, gain_db: f64, q: f64) -> Option<Self> {
        let a = 10f64.powf(gain_db / 40.0);
        Self::new(fs, f0, |cos, sin| {
            let r = 2.0 * a.sqrt() * sin / (2.0 * q);
            [
                a * ((a + 1.0) + (a - 1.0) * cos + r),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - r),
                (a + 1.0) - (a - 1.0) * cos + r,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - r,
            ]
        })
    }

    fn lowpass(fs: f64, f0: f64, q: f64) -> Option<Self> {
        Self::new(fs, f0, |cos, sin| {
            let alpha = sin / (2.0 * q);
            [
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ]
        })
    }

    fn highpass(fs: f64, f0: f64, q: f64) -> Option<Self> {
        Self::new(fs, f0, |cos, sin| {
            let alpha = sin / (2.0 * q);
            [
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: u32 = 44_100;

    /// Amplitude of `freq` in `x`, by a single-bin DFT.
    fn amplitude(x: &[f64], freq: f64) -> f64 {
        let w = 2.0 * PI * freq / f64::from(FS);
        let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, v)| {
            (re + v * (w * n as f64).cos(), im - v * (w * n as f64).sin())
        });
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    /// Run a mono sine through `p` for one second and return the last half
    /// (whole cycles of 1 kHz), once the filters have settled.
    fn sine_through(p: &mut Processor, freq: f64, amp: f64) -> Vec<f64> {
        let n = FS as usize;
        let out: Vec<f64> = (0..n)
            .map(|i| {
                let mut f = [amp * (2.0 * PI * freq * i as f64 / f64::from(FS)).sin()];
                p.process_frame(&mut f);
                f[0]
            })
            .collect();
        out[n / 2..].to_vec()
    }

    fn db(x: f64) -> f64 {
        20.0 * x.log10()
    }

    #[test]
    fn quiet_signals_keep_their_level() {
        for &c in Character::ALL {
            for drive in [0.0, 0.5, 1.0] {
                let mut p = Processor::new(c, FS, 1);
                p.set_drive(drive);
                let out = sine_through(&mut p, 1_000.0, 0.001);
                let gain = db(amplitude(&out, 1_000.0) / 0.001);
                assert!(gain.abs() < 1.0, "{c:?} at drive {drive}: {gain:.2} dB");
            }
        }
    }

    #[test]
    fn loud_signals_gain_harmonics_with_drive() {
        let thd = |c: Character, drive: f64| {
            let mut p = Processor::new(c, FS, 1);
            p.set_drive(drive);
            let out = sine_through(&mut p, 1_000.0, 0.5);
            let fundamental = amplitude(&out, 1_000.0);
            let h2 = amplitude(&out, 2_000.0) / fundamental;
            let h3 = amplitude(&out, 3_000.0) / fundamental;
            (h2, h3)
        };
        for &c in Character::ALL {
            let (low2, low3) = thd(c, 0.0);
            let (high2, high3) = thd(c, 1.0);
            assert!(high2 + high3 > 2.0 * (low2 + low3), "{c:?}");
            // Coloured, not wrecked.
            assert!(high2 + high3 < 0.2, "{c:?}: {high2:.3} {high3:.3}");
        }
        // Tape leans odd, tube leans even.
        let (tape2, tape3) = thd(Character::Tape, 0.5);
        assert!(tape3 > tape2, "tape {tape2:.4} {tape3:.4}");
        let (tube2, tube3) = thd(Character::Tube, 0.5);
        assert!(tube2 > tube3, "tube {tube2:.4} {tube3:.4}");
        assert!(tube2 > 0.005, "tube {tube2:.4}");
    }

    #[test]
    fn tape_has_a_head_bump_and_soft_top() {
        let level = |freq: f64| {
            let mut p = Processor::new(Character::Tape, FS, 1);
            db(amplitude(&sine_through(&mut p, freq, 0.001), freq) / 0.001)
        };
        assert!(level(60.0) > 1.0);
        assert!(level(15_000.0) < -1.0);
        assert!(level(10.0) < -3.0);
    }

    #[test]
    fn vinyl_folds_bass_to_mono() {
        let mut p = Processor::new(Character::Vinyl, FS, 2);
        let side = |p: &mut Processor, freq: f64| {
            let n = FS as usize;
            let out: Vec<f64> = (0..n)
                .map(|i| {
                    let s = 0.01 * (2.0 * PI * freq * i as f64 / f64::from(FS)).sin();
                    let mut f = [s, -s];
                    p.process_frame(&mut f);
                    (f[0] - f[1]) / 2.0
                })
                .collect();
            db(amplitude(&out[n / 2..], freq) / 0.01)
        };
        assert!(side(&mut p, 50.0) < -12.0);
        let mut p = Processor::new(Character::Vinyl, FS, 2);
        // Above it, only the crosstalk narrows the image (about -1.7 dB).
        assert!(side(&mut p, 2_000.0) > -2.5);
    }

    #[test]
    fn oversampling_is_transparent_in_band() {
        for freq in [100.0, 1_000.0, 10_000.0, 19_000.0] {
            let mut o = Oversampler::new(4);
            let n = FS as usize;
            let out: Vec<f64> = (0..n)
                .map(|i| o.process((2.0 * PI * freq * i as f64 / f64::from(FS)).sin(), |v| v))
                .collect();
            let gain = db(amplitude(&out[n / 2..], freq));
            assert!(gain.abs() < 0.1, "{freq} Hz: {gain:.3} dB");
        }
    }

    #[test]
    fn oversampling_suppresses_aliasing() {
        // A hard-clipped 15 kHz sine: its 3rd harmonic (45 kHz) folds to
        // 900 Hz without oversampling.
        let alias = |factor: usize| {
            let mut o = Oversampler::new(factor);
            let n = FS as usize;
            let out: Vec<f64> = (0..n)
                .map(|i| {
                    let x = (2.0 * PI * 15_000.0 * i as f64 / f64::from(FS)).sin();
                    o.process(x, |v| (3.0 * v).tanh())
                })
                .collect();
            amplitude(&out[n / 2..], 900.0)
        };
        assert!(alias(4) < alias(1) / 30.0);
    }

    #[test]
    fn shelves_invert() {
        let fs = f64::from(FS);
        let mut up = Biquad::high_shelf(fs, 3_000.0, 4.0, 0.707).unwrap();
        let mut down = Biquad::high_shelf(fs, 3_000.0, -4.0, 0.707).unwrap();
        let mut seed = 1u32;
        for _ in 0..10_000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let x = f64::from(seed >> 8) / f64::from(1u32 << 24) - 0.5;
            assert!((down.process(up.process(x)) - x).abs() < 1e-9);
        }
    }

    #[test]
    fn output_stays_finite_and_bounded() {
        for &c in Character::ALL {
            for rate in [32_000, 44_100, 96_000, 192_000] {
                let mut p = Processor::new(c, rate, 2);
                p.set_drive(1.0);
                for i in 0..rate as usize / 4 {
                    // A full-scale square wave, louder on the left. (Out of
                    // phase it would be all side signal, which vinyl's side
                    // high-pass turns into edge spikes of up to 2×; no
                    // record could carry it.)
                    let x = if (i / 50) % 2 == 0 { 1.0 } else { -1.0 };
                    let mut f = [x, 0.5 * x];
                    p.process_frame(&mut f);
                    assert!(
                        f.iter().all(|v| v.is_finite() && v.abs() < 2.0),
                        "{c:?} at {rate} Hz: {f:?}"
                    );
                }
            }
        }
    }

    /// Fixed test signals through every character, rate and drive, against
    /// weighted sums of the output recorded after the move (which matched
    /// the desktop's processor to the bit on the machine it was made on).
    /// Compared within a relative tolerance, as the maths library differs
    /// between machines in the last bit. Set `KYUMUS_PRINT_GOLDEN` to print them.
    #[test]
    fn output_matches_the_recorded_sums() {
        let print = std::env::var_os("KYUMUS_PRINT_GOLDEN").is_some();
        let expected: &[(Character, u32, f64, f64)] = &[
            (Character::Tape, 44_100, 0.0, 5.391365007765383e1),
            (Character::Tape, 44_100, 0.5, 4.229407279069113e1),
            (Character::Tape, 44_100, 1.0, 2.6211001848952904e1),
            (Character::Tape, 96_000, 0.0, -1.4820515342594705e1),
            (Character::Tape, 96_000, 0.5, -1.3302979743642481e1),
            (Character::Tape, 96_000, 1.0, -1.0286847826283413e1),
            (Character::Tape, 192_000, 0.0, 5.308225410483148e1),
            (Character::Tape, 192_000, 0.5, 5.489993855946015e1),
            (Character::Tape, 192_000, 1.0, 4.579438160082846e1),
            (Character::Vinyl, 44_100, 0.0, -4.479579530577538e1),
            (Character::Vinyl, 44_100, 0.5, -4.349153351881877e1),
            (Character::Vinyl, 44_100, 1.0, -4.013336735053831e1),
            (Character::Vinyl, 96_000, 0.0, 2.306566774153116e1),
            (Character::Vinyl, 96_000, 0.5, 2.2015349570941602e1),
            (Character::Vinyl, 96_000, 1.0, 1.9148012674859828e1),
            (Character::Vinyl, 192_000, 0.0, 6.663572756354931e1),
            (Character::Vinyl, 192_000, 0.5, 6.3283642188054e1),
            (Character::Vinyl, 192_000, 1.0, 5.6987369447339496e1),
            (Character::Tube, 44_100, 0.0, 5.2470418157450496e1),
            (Character::Tube, 44_100, 0.5, 4.824038432745702e1),
            (Character::Tube, 44_100, 1.0, 3.7184036841000164e1),
            (Character::Tube, 96_000, 0.0, 2.500577675018725e1),
            (Character::Tube, 96_000, 0.5, 2.3943784879714265e1),
            (Character::Tube, 96_000, 1.0, 2.1614511995051657e1),
            (Character::Tube, 192_000, 0.0, 3.8975643687276886e1),
            (Character::Tube, 192_000, 0.5, 3.8139911304892024e1),
            (Character::Tube, 192_000, 1.0, 4.318848474516102e1),
        ];
        for &(c, rate, drive, sum) in expected {
            let mut p = Processor::new(c, rate, 2);
            p.set_drive(drive);
            let out = crate::golden::signal(rate, rate as usize / 2)
                .into_iter()
                .flat_map(|mut f| {
                    p.process_frame(&mut f);
                    f
                });
            let got = crate::golden::weighted(out);
            if print {
                println!("            (Character::{c:?}, {rate}, {drive:.1}, {got:e}),");
                continue;
            }
            // Relative: the last-bit differences add up through the
            // filters to about 3e-11 of the sum on other machines; a real
            // change moves it by 1e-4 or more.
            assert!(
                (got - sum).abs() <= 1e-7 * sum.abs().max(1.0),
                "{c:?} at {rate} Hz, drive {drive}: {got:e}, recorded {sum:e}"
            );
        }
    }
}
