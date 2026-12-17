//! Test signals and output fingerprints, for checking that processing
//! moved into this crate still gives exactly the output it gave before.

use std::f64::consts::PI;

/// Tones and noise at `rate`, the same every time.
pub fn signal(rate: u32, frames: usize) -> Vec<[f64; 2]> {
    let mut seed: u64 = 0x1234_5678_9abc_def0;
    (0..frames)
        .map(|i| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.1;
            let t = i as f64 / f64::from(rate);
            let l =
                0.6 * (2.0 * PI * 55.0 * t).sin() + 0.25 * (2.0 * PI * 3_100.0 * t).sin() + noise;
            let r =
                0.5 * (2.0 * PI * 440.0 * t).sin() + 0.3 * (2.0 * PI * 9_000.0 * t).sin() - noise;
            [l, r]
        })
        .collect()
}

/// FNV-1a: a fingerprint of the exact output bytes.
pub fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// A pseudo-randomly weighted sum of `samples`: changing any sample by
/// more than rounding moves it, but the last-bit differences between maths
/// libraries (`tanh`, `exp` and so on differ by an ulp between C libraries)
/// move it by far less than the tolerance it is compared with (relative
/// 1e-7; they come to about 3e-11).
pub fn weighted(samples: impl IntoIterator<Item = f64>) -> f64 {
    let mut seed: u64 = 0x0fed_cba9_8765_4321;
    samples
        .into_iter()
        .map(|v| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            v * ((seed >> 11) as f64 / (1u64 << 52) as f64 - 1.0)
        })
        .sum()
}
