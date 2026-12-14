//! Parametric equalizer using GStreamer's `equalizer-nbands` element.
//!
//! Provides 10 bands with adjustable frequency, gain, and bandwidth (Q).
//! Frequencies default to ISO-like centers but can be dragged by the user.
//! Bypassed entirely in bit-perfect output modes.

use gstreamer as gst;
use gstreamer::prelude::*;
use serde::{Deserialize, Serialize};

/// Number of equalizer bands.
pub const NUM_BANDS: usize = 10;

/// Name given to the `equalizer-nbands` element in the sink bin, so live
/// updates can find it again after the pipeline is rebuilt.
pub const ELEMENT_NAME: &str = "kyumus-eq";

/// Default ISO-like center frequencies (Hz).
pub const DEFAULT_FREQUENCIES: [f64; NUM_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Default bandwidth in octaves (1.0 = 1 octave, ~sqrt(2) Q factor).
const DEFAULT_BANDWIDTH: f64 = 1.0;

/// Gain range in dB (matching GStreamer's equalizer-nbands).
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

    /// Bandwidth in Hz, as GStreamer's `bandwidth` property expects
    /// ("difference between bandedges in Hz"), from the bandwidth in octaves.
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
pub enum Preset {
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
        let mut bands = [Band::default(); NUM_BANDS];
        for i in 0..NUM_BANDS {
            bands[i] = Band::new(DEFAULT_FREQUENCIES[i], gains[i]);
        }
        bands
    }

    /// Check if this is a built-in preset.
    pub fn is_builtin(&self) -> bool {
        *self != Preset::Custom
    }
}

impl Default for Preset {
    fn default() -> Self {
        Preset::Flat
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
                let differs = self
                    .bands
                    .iter()
                    .zip(preset_bands.iter())
                    .any(|(a, b)| (a.gain - b.gain).abs() > 0.1 || (a.frequency - b.frequency).abs() > 0.5);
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

    /// Configure the GStreamer equalizer-nbands element.
    pub fn configure_element(&self, element: &gst::Element) -> Result<(), crate::Error> {
        // Access child bands via ChildProxy
        let child_proxy = element
            .dynamic_cast_ref::<gst::ChildProxy>()
            .ok_or_else(|| crate::Error::Other("Element does not implement ChildProxy".into()))?;

        for i in 0..NUM_BANDS {
            let child_name = format!("band{i}");
            let Some(band) = child_proxy.child_by_name(&child_name) else {
                continue;
            };

            let band_cfg = &self.bands[i];
            band.set_property("freq", band_cfg.frequency);
            band.set_property("gain", band_cfg.gain);
            band.set_property("bandwidth", band_cfg.bandwidth_hz());
            // Use peak filter for all bands (default for inner bands)
            band.set_property_from_str("type", "peak");
        }

        Ok(())
    }

    /// Update a single band's gain on the GStreamer element (for live updates).
    pub fn update_band_gain(&self, element: &gst::Element, index: usize, gain: f64) {
        if index >= NUM_BANDS {
            return;
        }
        if let Some(child_proxy) = element.dynamic_cast_ref::<gst::ChildProxy>() {
            let child_name = format!("band{index}");
            if let Some(band) = child_proxy.child_by_name(&child_name) {
                band.set_property("gain", gain.clamp(GAIN_MIN, GAIN_MAX));
            }
        }
    }

    /// Update a single band's frequency on the GStreamer element. The
    /// bandwidth in Hz depends on the frequency, so it is set again too.
    pub fn update_band_frequency(&self, element: &gst::Element, index: usize) {
        if index >= NUM_BANDS {
            return;
        }
        if let Some(child_proxy) = element.dynamic_cast_ref::<gst::ChildProxy>() {
            let child_name = format!("band{index}");
            if let Some(band) = child_proxy.child_by_name(&child_name) {
                let cfg = &self.bands[index];
                band.set_property("freq", cfg.frequency);
                band.set_property("bandwidth", cfg.bandwidth_hz());
            }
        }
    }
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
}