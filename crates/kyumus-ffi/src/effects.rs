//! The equalizer and analog character for the Android player, from
//! `kyumus_dsp`: the same processing as the desktop, in the same order
//! (analog, then the equalizer), on the audio on its way to Android.
//! Settings are kept in the desktop's own JSON, ready to sync.

use std::sync::Mutex;

use kyumus_dsp::analog::{self, Analog, Character};
use kyumus_dsp::equalizer::{self, Equalizer, Preset};
use kyumus_dsp::sample::Sample;

#[derive(uniffi::Record, Clone, Copy)]
pub struct EqBand {
    /// Centre, Hz.
    pub frequency: f64,
    /// dB.
    pub gain: f64,
    /// Octaves.
    pub bandwidth: f64,
}

#[derive(uniffi::Record, Clone)]
pub struct EqSettings {
    pub enabled: bool,
    /// The preset's id ("flat", "bass-boost", …, or "custom").
    pub preset: String,
    pub bands: Vec<EqBand>,
}

#[derive(uniffi::Record)]
pub struct EqPreset {
    pub id: String,
    pub name: String,
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Eq)]
pub enum AnalogCharacter {
    Tape,
    Vinyl,
    Tube,
}

#[derive(uniffi::Record, Clone, Copy)]
pub struct AnalogSettings {
    pub enabled: bool,
    pub character: AnalogCharacter,
    /// 0–1; 0.5 is the medium's nominal level.
    pub drive: f64,
}

#[derive(uniffi::Record)]
pub struct AnalogCharacterInfo {
    pub character: AnalogCharacter,
    pub name: String,
    pub description: String,
}

fn preset_id(p: Preset) -> String {
    serde_json::to_value(p)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn preset_from_id(id: &str) -> Preset {
    serde_json::from_value(serde_json::Value::String(id.to_owned())).unwrap_or(Preset::Custom)
}

fn to_eq(s: &EqSettings) -> Equalizer {
    let mut eq = Equalizer::new();
    eq.enabled = s.enabled;
    eq.preset = preset_from_id(&s.preset);
    for (i, b) in s.bands.iter().take(equalizer::NUM_BANDS).enumerate() {
        eq.bands[i] = equalizer::Band {
            frequency: b.frequency.clamp(equalizer::FREQ_MIN, equalizer::FREQ_MAX),
            gain: b.gain.clamp(equalizer::GAIN_MIN, equalizer::GAIN_MAX),
            bandwidth: b
                .bandwidth
                .clamp(equalizer::BANDWIDTH_MIN, equalizer::BANDWIDTH_MAX),
        };
    }
    eq
}

fn from_eq(eq: &Equalizer) -> EqSettings {
    EqSettings {
        enabled: eq.enabled,
        preset: preset_id(eq.preset),
        bands: eq
            .bands
            .iter()
            .map(|b| EqBand {
                frequency: b.frequency,
                gain: b.gain,
                bandwidth: b.bandwidth,
            })
            .collect(),
    }
}

fn character(c: AnalogCharacter) -> Character {
    match c {
        AnalogCharacter::Tape => Character::Tape,
        AnalogCharacter::Vinyl => Character::Vinyl,
        AnalogCharacter::Tube => Character::Tube,
    }
}

fn analog_character(c: Character) -> AnalogCharacter {
    match c {
        Character::Tape => AnalogCharacter::Tape,
        Character::Vinyl => AnalogCharacter::Vinyl,
        Character::Tube => AnalogCharacter::Tube,
    }
}

fn to_analog(s: &AnalogSettings) -> Analog {
    Analog {
        enabled: s.enabled,
        character: character(s.character),
        drive: s.drive.clamp(0.0, 1.0),
    }
}

fn from_analog(a: &Analog) -> AnalogSettings {
    AnalogSettings {
        enabled: a.enabled,
        character: analog_character(a.character),
        drive: a.drive,
    }
}

/// The equalizer's built-in presets, in the desktop's order.
#[uniffi::export]
pub fn eq_presets() -> Vec<EqPreset> {
    Preset::BUILTINS
        .iter()
        .map(|p| EqPreset {
            id: preset_id(*p),
            name: p.name().to_owned(),
        })
        .collect()
}

/// The name of a preset id, "Custom" included.
#[uniffi::export]
pub fn eq_preset_name(id: String) -> String {
    preset_from_id(&id).name().to_owned()
}

/// `s` with preset `id`'s bands.
#[uniffi::export]
pub fn eq_apply_preset(s: EqSettings, id: String) -> EqSettings {
    let mut eq = to_eq(&s);
    eq.apply_preset(preset_from_id(&id));
    from_eq(&eq)
}

/// `s` with band `index` at `gain` dB; the preset becomes Custom if that
/// changes it, as on the desktop.
#[uniffi::export]
pub fn eq_set_gain(s: EqSettings, index: u32, gain: f64) -> EqSettings {
    let mut eq = to_eq(&s);
    eq.set_band_gain(index as usize, gain);
    from_eq(&eq)
}

/// The equalizer from the desktop's JSON; the default (off, flat) if it
/// doesn't read.
#[uniffi::export]
pub fn eq_from_json(json: String) -> EqSettings {
    from_eq(&serde_json::from_str(&json).unwrap_or_default())
}

#[uniffi::export]
pub fn eq_to_json(s: EqSettings) -> String {
    serde_json::to_string(&to_eq(&s)).unwrap_or_default()
}

#[uniffi::export]
pub fn analog_characters() -> Vec<AnalogCharacterInfo> {
    Character::ALL
        .iter()
        .map(|c| AnalogCharacterInfo {
            character: analog_character(*c),
            name: c.name().to_owned(),
            description: c.description().to_owned(),
        })
        .collect()
}

#[uniffi::export]
pub fn analog_from_json(json: String) -> AnalogSettings {
    from_analog(&serde_json::from_str(&json).unwrap_or_default())
}

#[uniffi::export]
pub fn analog_to_json(s: AnalogSettings) -> String {
    serde_json::to_string(&to_analog(&s)).unwrap_or_default()
}

/// Analog character and the equalizer for one output stream.
#[derive(uniffi::Object)]
pub struct AudioEffects {
    inner: Mutex<State>,
}

#[derive(Default)]
struct State {
    eq: Equalizer,
    analog: Analog,
    /// Format of the stream being processed: float (else 16-bit),
    /// channels, rate.
    format: Option<(bool, usize, u32)>,
    analog_proc: Option<analog::Processor>,
    eq_filter: Option<equalizer::Filter>,
    /// Working buffers, kept between calls.
    frames: Vec<f64>,
    bytes: Vec<u8>,
}

/// More channels than this pass through untouched, as on the desktop.
const MAX_CHANNELS: usize = 8;

#[uniffi::export]
impl AudioEffects {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(State::default()),
        }
    }

    /// New equalizer settings: band changes apply from the next buffer and
    /// the filter carries on; switching it on starts it from rest.
    pub fn set_equalizer(&self, s: EqSettings) {
        let mut st = self.lock();
        let eq = to_eq(&s);
        if !eq.enabled {
            st.eq_filter = None;
        } else if let Some(f) = &mut st.eq_filter {
            f.set_bands(&eq.bands);
        }
        st.eq = eq;
    }

    /// New analog settings: the drive applies live; a new character, or
    /// switching on, starts from rest.
    pub fn set_analog(&self, s: AnalogSettings) {
        let mut st = self.lock();
        st.analog = to_analog(&s);
        let keep = st.analog.enabled
            && st.analog_proc.as_ref().map(analog::Processor::character)
                == Some(st.analog.character);
        if !keep {
            st.analog_proc = None;
        }
    }

    /// Whether either is on: with neither, there is no need to call
    /// [`process`](Self::process).
    pub fn active(&self) -> bool {
        let st = self.lock();
        st.eq.enabled || st.analog.enabled
    }

    /// After a seek: analog starts again from rest, as on the desktop (the
    /// equalizer, as GStreamer's did, carries on).
    pub fn flush(&self) {
        self.lock().analog_proc = None;
    }

    /// Processes interleaved little-endian samples, 32-bit float if `float`
    /// else 16-bit, and returns them in the same format.
    pub fn process(&self, data: Vec<u8>, float: bool, channels: u32, rate: u32) -> Vec<u8> {
        let mut st = self.lock();
        st.process(data, float, channels as usize, rate)
    }
}

impl Default for AudioEffects {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEffects {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl State {
    fn process(&mut self, mut data: Vec<u8>, float: bool, channels: usize, rate: u32) -> Vec<u8> {
        if !(self.eq.enabled || self.analog.enabled) || channels == 0 || channels > MAX_CHANNELS {
            return data;
        }
        // A new format starts both from rest, as a new pipeline would.
        if self.format != Some((float, channels, rate)) {
            self.format = Some((float, channels, rate));
            self.analog_proc = None;
            self.eq_filter = None;
        }
        let input = if float { Sample::F32 } else { Sample::S16 };
        let width = input.bytes();
        let n = data.len() / width;
        self.frames.clear();
        self.frames.extend(data.chunks_exact(width).map(|b| {
            let v = input.read(b);
            if float { v } else { v / 32_768.0 }
        }));
        if self.analog.enabled {
            let a = self.analog;
            let p = self
                .analog_proc
                .get_or_insert_with(|| analog::Processor::new(a.character, rate, channels));
            p.set_drive(a.drive);
            for frame in self.frames.chunks_exact_mut(channels) {
                p.process_frame(frame);
            }
        }
        if self.eq.enabled {
            let bands = self.eq.bands;
            if self.eq_filter.is_none() {
                self.eq_filter = equalizer::Filter::new(Sample::F64, channels, rate, &bands);
            }
            if let Some(f) = &mut self.eq_filter {
                self.bytes.clear();
                self.bytes
                    .extend(self.frames.iter().flat_map(|v| v.to_le_bytes()));
                f.process(&mut self.bytes);
                for (v, b) in self.frames.iter_mut().zip(self.bytes.as_chunks::<8>().0) {
                    *v = f64::from_le_bytes(*b);
                }
            }
        }
        for (b, v) in data.chunks_exact_mut(width).zip(&self.frames).take(n) {
            input.write(b, if float { *v } else { *v * 32_768.0 });
        }
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize) -> Vec<u8> {
        (0..frames * 2)
            .flat_map(|i| (0.3 * (i as f32 * 0.01).sin()).to_le_bytes())
            .collect()
    }

    #[test]
    fn off_passes_untouched_and_on_changes_the_sound() {
        let fx = AudioEffects::new();
        let input = tone(4096);
        assert!(!fx.active());
        assert_eq!(fx.process(input.clone(), true, 2, 44_100), input);

        let mut eq = eq_apply_preset(eq_from_json(String::new()), "bass-boost".into());
        eq.enabled = true;
        fx.set_equalizer(eq);
        assert!(fx.active());
        let out = fx.process(input.clone(), true, 2, 44_100);
        assert_eq!(out.len(), input.len());
        assert_ne!(out, input);
    }

    /// The equalizer here gives what the desktop's gives on 64-bit float
    /// audio: the same filter, run on the same samples.
    #[test]
    fn equalizer_matches_the_shared_filter() {
        let fx = AudioEffects::new();
        let mut eq = eq_apply_preset(eq_from_json(String::new()), "rock".into());
        eq.enabled = true;
        fx.set_equalizer(eq.clone());
        let input = tone(2048);
        let out = fx.process(input.clone(), true, 2, 48_000);

        let mut bytes: Vec<u8> = input
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|b| f64::from(f32::from_le_bytes(*b)).to_le_bytes())
            .collect();
        let mut f = equalizer::Filter::new(Sample::F64, 2, 48_000, &to_eq(&eq).bands).unwrap();
        f.process(&mut bytes);
        let expected: Vec<u8> = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .flat_map(|b| (f64::from_le_bytes(*b) as f32).to_le_bytes())
            .collect();
        assert_eq!(out, expected);
    }

    #[test]
    fn settings_round_trip_through_the_desktops_json() {
        let mut eq = eq_set_gain(
            eq_apply_preset(eq_from_json(String::new()), "rock".into()),
            0,
            5.0,
        );
        eq.enabled = true;
        assert_eq!(eq.preset, "custom");
        let back = eq_from_json(eq_to_json(eq.clone()));
        assert!(back.enabled);
        assert_eq!(back.preset, "custom");
        assert_eq!(back.bands[0].gain, 5.0);
        // The desktop's own format.
        let desktop: Equalizer = serde_json::from_str(&eq_to_json(eq)).unwrap();
        assert_eq!(desktop.preset, Preset::Custom);

        let a = AnalogSettings {
            enabled: true,
            character: AnalogCharacter::Vinyl,
            drive: 0.7,
        };
        let back = analog_from_json(analog_to_json(a));
        assert!(back.enabled && back.character == AnalogCharacter::Vinyl && back.drive == 0.7);
        assert_eq!(eq_presets()[0].id, "flat");
    }
}
