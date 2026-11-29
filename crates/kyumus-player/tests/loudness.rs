//! Loudness of signals whose answer is known.

use std::f64::consts::PI;
use std::fs;
use std::path::Path;

use kyumus_player::loudness::{analyse_album, format_gain, format_peak};

/// A stereo 16-bit WAV of a sine at `dbfs`, `secs` long.
fn sine(path: &Path, rate: u32, dbfs: f64, secs: u32) {
    let amp = 10f64.powf(dbfs / 20.0);
    let frames = rate * secs;
    let mut data = Vec::with_capacity(frames as usize * 4);
    for n in 0..frames {
        let v = (amp * (2.0 * PI * 1000.0 * f64::from(n) / f64::from(rate)).sin() * 32767.0).round()
            as i16;
        data.extend_from_slice(&v.to_le_bytes());
        data.extend_from_slice(&v.to_le_bytes());
    }
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    fs::write(path, b).unwrap();
}

#[test]
fn sines_measure_as_expected() {
    let tmp = tempfile::tempdir().unwrap();
    let quiet = tmp.path().join("quiet.wav");
    let loud = tmp.path().join("loud.wav");
    sine(&quiet, 48_000, -20.0, 5);
    sine(&loud, 96_000, -10.0, 5);
    let r = analyse_album(&[quiet.clone(), loud.clone()], &|_, _| {}).unwrap();
    let (q, l) = (&r.tracks[0], &r.tracks[1]);
    assert!((q.lufs + 20.0).abs() < 0.3, "quiet: {}", q.lufs);
    assert!((l.lufs + 10.0).abs() < 0.3, "loud: {}", l.lufs);
    assert!((q.gain() - 2.0).abs() < 0.3);
    assert!((q.peak - 0.1).abs() < 0.002, "peak {}", q.peak);
    // The album is as loud as its loud half, roughly: energy-weighted.
    assert!(r.lufs > -13.5 && r.lufs < -12.0, "album: {}", r.lufs);
    assert!((r.peak - l.peak).abs() < 1e-9);
    assert_eq!(format_gain(-6.519), "-6.52 dB");
    assert_eq!(format_gain(2.0), "+2.00 dB");
    assert_eq!(format_peak(0.98855312), "0.988553");
}
