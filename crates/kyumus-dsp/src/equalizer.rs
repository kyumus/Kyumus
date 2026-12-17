//! Parametric equalizer: 10 bands with adjustable frequency, gain and
//! bandwidth. Frequencies default to ISO-like centres but can be dragged.
//!
//! [`Filter`] is a port of GStreamer's `equalizer-nbands` (gstiirequalizer.c,
//! peak bands), which the desktop used before: the same coefficients, the
//! same arithmetic and precision per sample format, the same passthrough
//! when every band is flat. Its tests check it against GStreamer itself.

use serde::{Deserialize, Serialize};

use crate::sample::Sample;

/// Number of equalizer bands.
pub const NUM_BANDS: usize = 10;

/// Default ISO-like center frequencies (Hz).
pub const DEFAULT_FREQUENCIES: [f64; NUM_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Default bandwidth in octaves (1.0 = 1 octave, ~sqrt(2) Q factor).
const DEFAULT_BANDWIDTH: f64 = 1.0;

/// Gain range in dB (as GStreamer's equalizer-nbands allowed).
pub const GAIN_MIN: f64 = -24.0;
pub const GAIN_MAX: f64 = 12.0;

/// Frequency range in Hz.
pub const FREQ_MIN: f64 = 20.0;
pub const FREQ_MAX: f64 = 20000.0;

/// Bandwidth range in octaves.
pub const BANDWIDTH_MIN: f64 = 0.1;
pub const BANDWIDTH_MAX: f64 = 4.0;

/// A single equalizer band configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Band {
    /// Center frequency in Hz.
    pub frequency: f64,
    /// Gain in dB.
    pub gain: f64,
    /// Bandwidth in octaves.
    pub bandwidth: f64,
}

impl Band {
    /// Create a new band with default bandwidth.
    pub fn new(frequency: f64, gain: f64) -> Self {
        Self {
            frequency: frequency.clamp(FREQ_MIN, FREQ_MAX),
            gain: gain.clamp(GAIN_MIN, GAIN_MAX),
            bandwidth: DEFAULT_BANDWIDTH,
        }
    }

    /// Create a flat band (0 dB gain).
    pub fn flat(frequency: f64) -> Self {
        Self::new(frequency, 0.0)
    }

    /// Bandwidth in Hz ("difference between bandedges in Hz", as GStreamer
    /// defined it), from the bandwidth in octaves.
    pub fn bandwidth_hz(&self) -> f64 {
        let half = self.bandwidth / 2.0;
        self.frequency * (half.exp2() - (-half).exp2())
    }
}

impl Default for Band {
    fn default() -> Self {
        Self::flat(1000.0)
    }
}

/// Built-in equalizer presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(Default)]
pub enum Preset {
    #[default]
    Flat,
    BassBoost,
    TrebleBoost,
    Rock,
    Pop,
    Classical,
    Jazz,
    Electronic,
    Vocal,
    Custom,
}

impl Preset {
    /// All built-in presets (excluding Custom).
    pub const BUILTINS: &[Preset] = &[
        Preset::Flat,
        Preset::BassBoost,
        Preset::TrebleBoost,
        Preset::Rock,
        Preset::Pop,
        Preset::Classical,
        Preset::Jazz,
        Preset::Electronic,
        Preset::Vocal,
    ];

    /// Display name for UI.
    pub fn name(&self) -> &'static str {
        match self {
            Preset::Flat => "Flat",
            Preset::BassBoost => "Bass Boost",
            Preset::TrebleBoost => "Treble Boost",
            Preset::Rock => "Rock",
            Preset::Pop => "Pop",
            Preset::Classical => "Classical",
            Preset::Jazz => "Jazz",
            Preset::Electronic => "Electronic",
            Preset::Vocal => "Vocal",
            Preset::Custom => "Custom",
        }
    }

    /// Band gains for this preset (dB) at default frequencies.
    pub fn gains(&self) -> [f64; NUM_BANDS] {
        match self {
            Preset::Flat => [0.0; NUM_BANDS],
            Preset::BassBoost => [6.0, 4.0, 2.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            Preset::TrebleBoost => [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 6.0, 6.0],
            Preset::Rock => [4.0, 2.0, 0.0, -2.0, -2.0, 0.0, 2.0, 4.0, 4.0, 2.0],
            Preset::Pop => [2.0, 1.0, 0.0, -1.0, -2.0, -1.0, 1.0, 3.0, 3.0, 2.0],
            Preset::Classical => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0],
            Preset::Jazz => [2.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 1.0, 0.0],
            Preset::Electronic => [4.0, 3.0, 1.0, 0.0, -1.0, 0.0, 1.0, 3.0, 4.0, 3.0],
            Preset::Vocal => [0.0, -2.0, -2.0, 0.0, 2.0, 4.0, 3.0, 1.0, 0.0, 0.0],
            Preset::Custom => [0.0; NUM_BANDS], // Not used; Custom means user-defined
        }
    }

    /// Create band configuration for this preset.
    pub fn bands(&self) -> [Band; NUM_BANDS] {
        let gains = self.gains();
        std::array::from_fn(|i| Band::new(DEFAULT_FREQUENCIES[i], gains[i]))
    }

    /// Check if this is a built-in preset.
    pub fn is_builtin(&self) -> bool {
        *self != Preset::Custom
    }
}

/// Full equalizer configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equalizer {
    /// Whether the equalizer is enabled.
    pub enabled: bool,
    /// Current preset (Custom if user modified bands).
    pub preset: Preset,
    /// Band configurations.
    pub bands: [Band; NUM_BANDS],
}

impl Default for Equalizer {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: Preset::Flat,
            bands: Preset::Flat.bands(),
        }
    }
}

impl Equalizer {
    /// Create a new equalizer with default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Get the band at index, or a default flat band.
    pub fn band(&self, index: usize) -> Band {
        self.bands.get(index).copied().unwrap_or_default()
    }

    /// Set a band's gain, updating preset to Custom if changed from preset value.
    pub fn set_band_gain(&mut self, index: usize, gain: f64) {
        if index < NUM_BANDS {
            self.bands[index].gain = gain.clamp(GAIN_MIN, GAIN_MAX);
            if self.preset.is_builtin() {
                // Check if any band differs from the preset
                let preset_bands = self.preset.bands();
                let differs = self.bands.iter().zip(preset_bands.iter()).any(|(a, b)| {
                    (a.gain - b.gain).abs() > 0.1 || (a.frequency - b.frequency).abs() > 0.5
                });
                if differs {
                    self.preset = Preset::Custom;
                }
            }
        }
    }

    /// Set a band's frequency, updating preset to Custom.
    pub fn set_band_frequency(&mut self, index: usize, frequency: f64) {
        if index < NUM_BANDS {
            self.bands[index].frequency = frequency.clamp(FREQ_MIN, FREQ_MAX);
            if self.preset.is_builtin() {
                self.preset = Preset::Custom;
            }
        }
    }

    /// Set a band's bandwidth, updating preset to Custom.
    pub fn set_band_bandwidth(&mut self, index: usize, bandwidth: f64) {
        if index < NUM_BANDS {
            self.bands[index].bandwidth = bandwidth.clamp(BANDWIDTH_MIN, BANDWIDTH_MAX);
            if self.preset.is_builtin() {
                self.preset = Preset::Custom;
            }
        }
    }

    /// Apply a built-in preset.
    pub fn apply_preset(&mut self, preset: Preset) {
        if preset.is_builtin() {
            self.preset = preset;
            self.bands = preset.bands();
        }
    }

    /// Reset to flat.
    pub fn reset(&mut self) {
        self.enabled = false;
        self.preset = Preset::Flat;
        self.bands = Preset::Flat.bands();
    }

    /// Check if all bands are flat (0 dB).
    pub fn is_flat(&self) -> bool {
        self.bands.iter().all(|b| b.gain.abs() < 0.1)
    }
}

/// One band's coefficients, named as GStreamer names them: `a` multiply the
/// input history, `b` the output history, with the feedback sign folded in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Coeffs {
    a0: f64,
    a1: f64,
    a2: f64,
    b1: f64,
    b2: f64,
}

impl Coeffs {
    /// setup_peak_filter, with calculate_omega and calculate_bw.
    fn peak(band: &Band, rate: u32) -> Self {
        let rate = f64::from(rate);
        let (freq, width) = (band.frequency, band.bandwidth_hz());
        let gain = 10f64.powf(band.gain / 40.0);
        let omega = if freq / rate >= 0.5 {
            std::f64::consts::PI
        } else if freq <= 0.0 {
            0.0
        } else {
            2.0 * std::f64::consts::PI * (freq / rate)
        };
        let bw = if width / rate >= 0.5 {
            // tan(PI/2) is undefined: a slightly smaller value.
            std::f64::consts::PI - 0.000_000_01
        } else if width <= 0.0 {
            return Self {
                a0: 1.0,
                ..Self::default()
            };
        } else {
            2.0 * std::f64::consts::PI * (width / rate)
        };
        let alpha = (bw / 2.0).tan();
        let alpha1 = alpha * gain;
        let alpha2 = alpha / gain;
        let b0 = 1.0 + alpha2;
        Self {
            a0: (1.0 + alpha1) / b0,
            a1: (-2.0 * omega.cos()) / b0,
            a2: (1.0 - alpha1) / b0,
            b1: (2.0 * omega.cos()) / b0,
            b2: -(1.0 - alpha2) / b0,
        }
    }
}

/// One band's history for one channel, at the precision GStreamer keeps it.
#[derive(Clone, Copy, Debug, Default)]
struct History<T> {
    x1: T,
    x2: T,
    y1: T,
    y2: T,
}

/// The bands' state for every channel, in the type GStreamer uses for the
/// format: 32-bit float for 16-bit and 32-bit float audio, 64-bit for 64.
enum Histories {
    Single(Vec<History<f32>>),
    Double(Vec<History<f64>>),
}

/// The equalizer for one stream: 16-bit, 32-bit float or 64-bit float
/// interleaved audio, as `equalizer-nbands` accepted.
pub struct Filter {
    sample: Sample,
    channels: usize,
    rate: u32,
    coeffs: [Coeffs; NUM_BANDS],
    history: Histories,
    /// Every band at 0 dB: the audio passes untouched, and the history is
    /// left as it was.
    passthrough: bool,
}

impl Filter {
    /// `None` for formats `equalizer-nbands` didn't take.
    pub fn new(
        sample: Sample,
        channels: usize,
        rate: u32,
        bands: &[Band; NUM_BANDS],
    ) -> Option<Self> {
        let n = channels * NUM_BANDS;
        let history = match sample {
            Sample::S16 | Sample::F32 => Histories::Single(vec![History::default(); n]),
            Sample::F64 => Histories::Double(vec![History::default(); n]),
            _ => return None,
        };
        let mut f = Self {
            sample,
            channels,
            rate,
            coeffs: [Coeffs::default(); NUM_BANDS],
            history,
            passthrough: true,
        };
        f.set_bands(bands);
        Some(f)
    }

    /// New gains, frequencies or bandwidths: they apply from the next
    /// [`process`](Self::process), and the history carries on, as when the
    /// desktop changed the element's properties while playing.
    pub fn set_bands(&mut self, bands: &[Band; NUM_BANDS]) {
        for (c, b) in self.coeffs.iter_mut().zip(bands) {
            *c = Coeffs::peak(b, self.rate);
        }
        self.passthrough = bands.iter().all(|b| b.gain == 0.0);
    }

    /// Filters whole frames of `data` in place.
    pub fn process(&mut self, data: &mut [u8]) {
        if self.passthrough || self.channels == 0 {
            return;
        }
        let width = self.sample.bytes();
        let coeffs = &self.coeffs;
        for frame in data.chunks_exact_mut(width * self.channels) {
            for (c, b) in frame.chunks_exact_mut(width).enumerate() {
                let at = c * NUM_BANDS;
                match (&mut self.history, self.sample) {
                    (Histories::Single(h), Sample::S16) => {
                        let mut cur = f32::from(i16::from_le_bytes([b[0], b[1]]));
                        for (f, h) in coeffs.iter().zip(&mut h[at..at + NUM_BANDS]) {
                            cur = step_single(f, h, cur);
                        }
                        let v = cur.clamp(-32_768.0, 32_767.0).floor() as i16;
                        b[..2].copy_from_slice(&v.to_le_bytes());
                    }
                    (Histories::Single(h), _) => {
                        let mut cur = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                        for (f, h) in coeffs.iter().zip(&mut h[at..at + NUM_BANDS]) {
                            cur = step_single(f, h, cur);
                        }
                        b[..4].copy_from_slice(&cur.to_le_bytes());
                    }
                    (Histories::Double(h), _) => {
                        let mut cur = f64::from_le_bytes(b[..8].try_into().unwrap_or_default());
                        for (f, h) in coeffs.iter().zip(&mut h[at..at + NUM_BANDS]) {
                            cur = step_double(f, h, cur);
                        }
                        b[..8].copy_from_slice(&cur.to_le_bytes());
                    }
                }
            }
        }
    }
}

/// one_step for 32-bit history: the sum in 64-bit, stored as 32.
fn step_single(f: &Coeffs, h: &mut History<f32>, input: f32) -> f32 {
    let output = (f.a0 * f64::from(input)
        + f.a1 * f64::from(h.x1)
        + f.a2 * f64::from(h.x2)
        + f.b1 * f64::from(h.y1)
        + f.b2 * f64::from(h.y2)) as f32;
    h.y2 = h.y1;
    h.y1 = output;
    h.x2 = h.x1;
    h.x1 = input;
    output
}

fn step_double(f: &Coeffs, h: &mut History<f64>, input: f64) -> f64 {
    let output = f.a0 * input + f.a1 * h.x1 + f.a2 * h.x2 + f.b1 * h.y1 + f.b2 * h.y2;
    h.y2 = h.y1;
    h.y1 = output;
    h.x2 = h.x1;
    h.x1 = input;
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_equalizer_is_flat_and_disabled() {
        let eq = Equalizer::new();
        assert!(!eq.enabled);
        assert_eq!(eq.preset, Preset::Flat);
        assert!(eq.is_flat());
    }

    #[test]
    fn preset_bands_match_gains() {
        for preset in Preset::BUILTINS {
            let bands = preset.bands();
            let gains = preset.gains();
            for (band, &gain) in bands.iter().zip(gains.iter()) {
                assert!((band.gain - gain).abs() < 0.01);
            }
        }
    }

    #[test]
    fn setting_gain_marks_custom() {
        let mut eq = Equalizer::new();
        eq.apply_preset(Preset::Rock);
        assert_eq!(eq.preset, Preset::Rock);
        eq.set_band_gain(0, 5.0); // Different from Rock's 4.0
        assert_eq!(eq.preset, Preset::Custom);
    }

    #[test]
    fn setting_frequency_marks_custom() {
        let mut eq = Equalizer::new();
        eq.apply_preset(Preset::Rock);
        eq.set_band_frequency(0, 40.0);
        assert_eq!(eq.preset, Preset::Custom);
    }

    #[test]
    fn gain_clamping() {
        let mut eq = Equalizer::new();
        eq.set_band_gain(0, 50.0);
        assert_eq!(eq.band(0).gain, GAIN_MAX);
        eq.set_band_gain(0, -50.0);
        assert_eq!(eq.band(0).gain, GAIN_MIN);
    }

    #[test]
    fn frequency_clamping() {
        let mut eq = Equalizer::new();
        eq.set_band_frequency(0, 10.0);
        assert_eq!(eq.band(0).frequency, FREQ_MIN);
        eq.set_band_frequency(0, 30000.0);
        assert_eq!(eq.band(0).frequency, FREQ_MAX);
    }

    #[test]
    fn one_octave_bandwidth_in_hz() {
        let band = Band::flat(1000.0);
        // 2^0.5 - 2^-0.5 = 1/sqrt(2)
        assert!((band.bandwidth_hz() - 1000.0 / 2f64.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn bandwidth_clamping() {
        let mut eq = Equalizer::new();
        eq.set_band_bandwidth(0, 10.0);
        assert_eq!(eq.band(0).bandwidth, BANDWIDTH_MAX);
        eq.set_band_bandwidth(0, 0.01);
        assert_eq!(eq.band(0).bandwidth, BANDWIDTH_MIN);
    }

    /// The level of a steady sine at `freq` after the filter, in dB.
    fn response_db(f: &mut Filter, freq: f64) -> f64 {
        let rate = 48_000.0;
        let n = 48_000;
        let mut data: Vec<u8> = (0..n)
            .flat_map(|i| {
                (0.25 * (2.0 * std::f64::consts::PI * freq * f64::from(i) / rate).sin())
                    .to_le_bytes()
            })
            .collect();
        f.process(&mut data);
        // The second half, once the filter has settled.
        let out: Vec<f64> = data
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| f64::from_le_bytes(*b))
            .collect();
        let peak = out[n as usize / 2..]
            .iter()
            .fold(0.0f64, |m, v| m.max(v.abs()));
        20.0 * (peak / 0.25).log10()
    }

    /// A band boosts its own frequency by its gain and leaves frequencies
    /// two octaves away nearly alone: the bandwidth reaches the filter in
    /// Hz, as one octave (an early bug gave it as 1 Hz, a needle-thin band).
    #[test]
    fn a_band_shapes_an_octave_around_its_frequency() {
        let mut bands = Preset::Flat.bands();
        bands[5] = Band::new(1000.0, 6.0);
        let mut f = Filter::new(Sample::F64, 1, 48_000, &bands).unwrap();
        assert!((response_db(&mut f, 1000.0) - 6.0).abs() < 0.1);
        let mut f = Filter::new(Sample::F64, 1, 48_000, &bands).unwrap();
        let near = response_db(&mut f, 1300.0);
        assert!(near > 3.0, "{near} dB a third of an octave up");
        let mut f = Filter::new(Sample::F64, 1, 48_000, &bands).unwrap();
        let far = response_db(&mut f, 4000.0);
        assert!(far.abs() < 1.0, "{far} dB two octaves up");
    }

    #[test]
    fn flat_passes_untouched_and_other_formats_are_refused() {
        let mut f = Filter::new(Sample::S16, 2, 44_100, &Preset::Flat.bands()).unwrap();
        let mut data: Vec<u8> = (0..400u16)
            .flat_map(|v| (v as i16 * 37).to_le_bytes())
            .collect();
        let before = data.clone();
        f.process(&mut data);
        assert_eq!(data, before);
        assert!(Filter::new(Sample::S32, 2, 44_100, &Preset::Rock.bands()).is_none());
    }
}
