//! A read-only tap on the audio going to the output, for the spectrum view.
//!
//! A buffer probe on the sink's input copies samples, mixed to mono, into a
//! short ring with the stream time of its end, so the view can take the
//! window that is being heard now rather than the one just decoded. It only
//! reads: the buffers pass on untouched, so the bit-perfect modes stay
//! bit-perfect. While nothing is watching it copies nothing.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;

/// About three seconds at 192 kHz.
const CAPACITY: usize = 1 << 19;

#[derive(Default)]
pub(crate) struct Tap {
    enabled: AtomicBool,
    ring: Mutex<Ring>,
}

#[derive(Default)]
struct Ring {
    /// Sample format and channel count from the caps; `None` if unsupported.
    format: Option<(Sample, usize)>,
    rate: u32,
    segment: Option<gst::FormattedSegment<gst::ClockTime>>,
    samples: VecDeque<f32>,
    /// Stream time just after the last sample in `samples`.
    end: Option<Duration>,
}

impl Ring {
    fn clear(&mut self) {
        self.samples.clear();
        self.end = None;
    }
}

impl Tap {
    pub fn set_enabled(&self, on: bool) {
        if !self.enabled.swap(on, Ordering::Relaxed) && on {
            // Stale audio from before would show as a jump.
            self.lock().clear();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn attach(self: &Arc<Self>, pad: &gst::Pad) {
        self.lock().clear();
        let tap = self.clone();
        pad.add_probe(
            gst::PadProbeType::BUFFER
                | gst::PadProbeType::EVENT_DOWNSTREAM
                | gst::PadProbeType::EVENT_FLUSH,
            move |_, info| {
                match &info.data {
                    Some(gst::PadProbeData::Event(ev)) => tap.on_event(ev),
                    Some(gst::PadProbeData::Buffer(buf)) => tap.on_buffer(buf),
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        );
    }

    fn on_event(&self, ev: &gst::Event) {
        use gst::EventView;
        let mut ring = self.lock();
        match ev.view() {
            EventView::Caps(c) => {
                ring.clear();
                match gst_audio::AudioInfo::from_caps(c.caps()) {
                    Ok(info) if info.layout() == gst_audio::AudioLayout::Interleaved => {
                        ring.rate = info.rate();
                        ring.format = Sample::from_format(info.format())
                            .map(|s| (s, info.channels() as usize));
                    }
                    _ => ring.format = None,
                }
            }
            EventView::Segment(s) => {
                ring.segment = s.segment().downcast_ref::<gst::ClockTime>().cloned();
                ring.clear();
            }
            EventView::FlushStop(_) | EventView::StreamStart(_) => ring.clear(),
            _ => {}
        }
    }

    fn on_buffer(&self, buf: &gst::Buffer) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let mut ring = self.lock();
        let Some((sample, channels)) = ring.format else {
            return;
        };
        let Ok(map) = buf.map_readable() else {
            return;
        };
        let width = sample.bytes();
        let frames = map.len() / (width * channels).max(1);
        if frames == 0 || ring.rate == 0 {
            return;
        }
        let start = buf.pts().and_then(|pts| {
            ring.segment
                .as_ref()
                .and_then(|s| s.to_stream_time(pts))
                .map(|t| Duration::from_nanos(t.nseconds()))
        });
        // A gap or a jump: start again rather than splice unrelated audio.
        if let (Some(start), Some(end)) = (start, ring.end)
            && start.abs_diff(end) > Duration::from_millis(20)
        {
            ring.samples.clear();
        }
        let scale = 1.0 / channels as f32;
        for frame in map.chunks_exact(width * channels) {
            let sum: f32 = frame.chunks_exact(width).map(|b| sample.read(b)).sum();
            ring.samples.push_back(sum * scale);
        }
        let excess = ring.samples.len().saturating_sub(CAPACITY);
        ring.samples.drain(..excess);
        let played = Duration::from_nanos(frames as u64 * 1_000_000_000 / u64::from(ring.rate));
        ring.end = start.or(ring.end).map(|s| s + played);
    }

    /// The `n` samples (mono, -1 to 1) that end at stream time `at`, and the
    /// sample rate. `None` until enough audio has arrived.
    pub fn window(&self, at: Duration, n: usize) -> Option<(Vec<f32>, u32)> {
        let ring = self.lock();
        let end = ring.end?;
        let behind = end.checked_sub(at).unwrap_or_default();
        let behind = (behind.as_secs_f64() * f64::from(ring.rate)) as usize;
        let last = ring.samples.len().checked_sub(behind)?;
        let first = last.checked_sub(n)?;
        Some((
            ring.samples.range(first..last).copied().collect(),
            ring.rate,
        ))
    }
}

#[derive(Clone, Copy)]
enum Sample {
    S16,
    S24,
    S24In32,
    S32,
    F32,
    F64,
}

impl Sample {
    fn from_format(f: gst_audio::AudioFormat) -> Option<Self> {
        use gst_audio::AudioFormat as F;
        Some(match f {
            F::S16le => Self::S16,
            F::S24le => Self::S24,
            F::S2432le => Self::S24In32,
            F::S32le => Self::S32,
            F::F32le => Self::F32,
            F::F64le => Self::F64,
            _ => return None,
        })
    }

    fn bytes(self) -> usize {
        match self {
            Self::S16 => 2,
            Self::S24 => 3,
            Self::S24In32 | Self::S32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// One sample, scaled to -1 to 1.
    fn read(self, b: &[u8]) -> f32 {
        match self {
            Self::S16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0,
            Self::S24 | Self::S24In32 => {
                (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0
            }
            Self::S32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
            Self::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Self::F64 => f64::from_le_bytes(b[..8].try_into().unwrap_or_default()) as f32,
        }
    }
}

/// Magnitudes in dBFS of a Hann-windowed FFT of `samples` (length a power of
/// two), from 0 Hz up to the Nyquist frequency: `samples.len() / 2 + 1` bins.
/// A full-scale sine reads about 0 dB.
pub fn spectrum(samples: &[f32]) -> Vec<f32> {
    let n = samples.len();
    assert!(
        n.is_power_of_two() && n >= 2,
        "FFT length must be a power of two"
    );
    let hann = |i: usize| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
    let mut re: Vec<f32> = samples
        .iter()
        .enumerate()
        .map(|(i, s)| s * hann(i))
        .collect();
    let mut im = vec![0.0f32; n];
    fft(&mut re, &mut im);
    // The Hann window's gain is 1/2; one-sided spectrum doubles.
    let norm = 4.0 / n as f32;
    (0..=n / 2)
        .map(|k| {
            let m = (re[k] * re[k] + im[k] * im[k]).sqrt() * norm;
            20.0 * m.max(1e-10).log10()
        })
        .collect()
}

/// In-place iterative radix-2 FFT.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = -std::f64::consts::TAU / len as f64;
        for k in 0..len / 2 {
            let (s, c) = (step * k as f64).sin_cos();
            let (wr, wi) = (c as f32, s as f32);
            for start in (0..n).step_by(len) {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * wr - im[b] * wi;
                let ti = re[b] * wi + im[b] * wr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_peaks_in_its_bin_at_full_scale() {
        let (n, rate) = (4096, 48_000.0);
        // Exactly on bin 256: 256 * 48000 / 4096 = 3000 Hz.
        let f = 3000.0;
        let s: Vec<f32> = (0..n)
            .map(|i| (std::f32::consts::TAU * f * i as f32 / rate).sin())
            .collect();
        let db = spectrum(&s);
        assert_eq!(db.len(), n / 2 + 1);
        let peak = db
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert_eq!(peak.0, 256);
        assert!(peak.1.abs() < 0.5, "peak {} dB", peak.1);
        // Far from the tone the Hann window keeps leakage very low.
        assert!(db[1000] < -90.0);
    }

    #[test]
    fn the_window_follows_stream_time() {
        let tap = Tap::default();
        tap.set_enabled(true);
        {
            let mut ring = tap.lock();
            ring.rate = 1000;
            ring.samples.extend((0..2000).map(|i| i as f32));
            ring.end = Some(Duration::from_secs(2));
        }
        // Half a second before the end of the ring: samples 1496..1500.
        let (w, rate) = tap.window(Duration::from_millis(1500), 4).unwrap();
        assert_eq!(rate, 1000);
        assert_eq!(w, vec![1496.0, 1497.0, 1498.0, 1499.0]);
        // Not enough audio yet.
        assert!(tap.window(Duration::from_millis(1), 4).is_none());
    }
}
