//! The spectrum both apps draw: an FFT of the audio being heard, in dBFS,
//! gathered into columns spaced evenly on a log frequency scale.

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

/// The level of each of `count` columns, spaced evenly on a log scale from
/// `f_min` to `f_max`, from the output of [`spectrum`] for an FFT of length
/// `n` at `rate`. Below a bin's width (the bass) levels are interpolated;
/// above it (the treble) each column takes its loudest bin.
pub fn columns(db: &[f32], rate: u32, n: usize, count: usize, f_min: f32, f_max: f32) -> Vec<f32> {
    let bin = |f: f32| f * n as f32 / rate as f32;
    let at = |c: f32| f_min * (f_max / f_min).powf(c / count as f32);
    let last = db.len() - 1;
    (0..count)
        .map(|c| {
            let (lo, hi) = (bin(at(c as f32)), bin(at(c as f32 + 1.0)));
            if hi - lo < 1.0 {
                let x = (lo + hi) / 2.0;
                let i = (x.floor() as usize).min(last);
                let j = (i + 1).min(last);
                let t = x - x.floor();
                db[i] * (1.0 - t) + db[j] * t
            } else {
                let (i, j) = (
                    (lo.ceil() as usize).min(last),
                    (hi.floor() as usize).min(last),
                );
                db[i..=j.max(i)].iter().copied().fold(f32::MIN, f32::max)
            }
        })
        .collect()
}

/// The FFT length for about 90 ms of audio at `rate`: enough for the bass.
pub fn fft_len(rate: u32) -> usize {
    (rate as usize * 9 / 100)
        .next_power_of_two()
        .clamp(1024, 32_768)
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
    fn a_tone_lands_in_its_column() {
        let (n, rate, count) = (4096usize, 48_000u32, 480usize);
        let mut db = vec![-120.0f32; n / 2 + 1];
        // 1 kHz is bin 85.33; put the tone in the bins around it.
        db[85] = -6.0;
        db[86] = -6.0;
        let cols = columns(&db, rate, n, count, 20.0, 20_000.0);
        let loudest = cols
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        // 1 kHz on a 20 Hz to 20 kHz log axis: log(50)/log(1000) of the way.
        let expect = (count as f32 * 50f32.ln() / 1000f32.ln()) as usize;
        assert!(loudest.abs_diff(expect) <= 2, "{loudest} vs {expect}");
    }

    #[test]
    fn fft_length_covers_90_ms() {
        assert_eq!(fft_len(44_100), 4096);
        assert_eq!(fft_len(192_000), 32_768);
    }
}
