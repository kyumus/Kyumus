//! ALSA device discovery and hardware-state inspection via `/proc/asound`.
//!
//! Reading `hw_params` shows what the DAC is actually being driven at, which is
//! the ground truth for the bit-perfect check. No libasound dependency needed.

use std::fs;
use std::path::Path;

use crate::format::{AudioFormat, SampleFormat};

const PROC: &str = "/proc/asound";

#[derive(Debug, Clone)]
pub struct PcmDevice {
    pub card: u32,
    pub device: u32,
    /// Short card id, e.g. `AUDIO`.
    pub card_id: String,
    /// Human card name, e.g. `SMSL USB AUDIO`.
    pub card_name: String,
    pub name: String,
    /// Formats and rates the device advertises (USB audio only).
    pub capabilities: Vec<StreamCapability>,
}

impl PcmDevice {
    /// The ALSA device string for exclusive hardware access.
    pub fn hw_name(&self) -> String {
        format!("hw:{},{}", self.card, self.device)
    }
}

#[derive(Debug, Clone)]
pub struct StreamCapability {
    pub format: SampleFormat,
    pub rates: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct HwParams {
    pub format: AudioFormat,
    pub raw_format: String,
}

/// All playback PCM devices.
pub fn playback_devices() -> Vec<PcmDevice> {
    let cards = card_names();
    let Ok(pcm) = fs::read_to_string(Path::new(PROC).join("pcm")) else {
        return Vec::new();
    };
    pcm.lines()
        .filter(|l| l.contains("playback"))
        .filter_map(|line| {
            // "00-00: USB Audio : USB Audio : playback 1"
            let (ids, rest) = line.split_once(':')?;
            let (c, d) = ids.trim().split_once('-')?;
            let card: u32 = c.parse().ok()?;
            let device: u32 = d.parse().ok()?;
            let name = rest.split(" : ").next()?.trim().to_owned();
            let (card_id, card_name) = cards
                .iter()
                .find(|(n, ..)| *n == card)
                .map(|(_, id, nm)| (id.clone(), nm.clone()))
                .unwrap_or_default();
            Some(PcmDevice {
                card,
                device,
                card_id,
                card_name,
                name,
                capabilities: usb_capabilities(card),
            })
        })
        .collect()
}

/// `(card number, id, name)` from `/proc/asound/cards`.
fn card_names() -> Vec<(u32, String, String)> {
    let Ok(text) = fs::read_to_string(Path::new(PROC).join("cards")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            // " 0 [AUDIO          ]: USB-Audio - SMSL USB AUDIO"
            let line = line.trim_start();
            let (num, rest) = line.split_once(' ')?;
            let card: u32 = num.parse().ok()?;
            let id = rest.split_once('[')?.1.split_once(']')?.0.trim().to_owned();
            let name = rest.split_once(" - ").map(|(_, n)| n.trim().to_owned())?;
            Some((card, id, name))
        })
        .collect()
}

/// Parse `/proc/asound/cardN/stream0` (USB audio class devices).
fn usb_capabilities(card: u32) -> Vec<StreamCapability> {
    let path = Path::new(PROC).join(format!("card{card}/stream0"));
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let playback = text.split("Capture:").next().unwrap_or(&text);
    let mut caps = Vec::new();
    let mut format = None;
    for line in playback.lines().map(str::trim) {
        if let Some(f) = line.strip_prefix("Format:") {
            format = Some(SampleFormat::from_alsa(f.trim()));
        } else if let Some(r) = line.strip_prefix("Rates:") {
            let rates = r.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if let Some(format) = format.take() {
                caps.push(StreamCapability { format, rates });
            }
        } else if let Some(b) = line.strip_prefix("Bits:") {
            // Significant bits within the container, e.g. 24 in S32_LE.
            if let (Some(last), Ok(b)) = (caps.last_mut(), b.trim().parse::<u32>()) {
                if let SampleFormat::Int { bits, .. } = &mut last.format {
                    *bits = b;
                }
            }
        }
    }
    caps
}

/// Resolve `hw:0,0`, `hw:AUDIO,0`, `hw:CARD=AUDIO,DEV=0` (and `plughw:`) to card/device numbers.
pub fn resolve(device: &str) -> Option<(u32, u32)> {
    let spec = device.split_once(':')?.1;
    let mut parts = spec.split(',');
    let card_part = parts.next()?.trim_start_matches("CARD=");
    let dev: u32 = parts
        .next()
        .map(|d| d.trim_start_matches("DEV=").parse().ok())
        .unwrap_or(Some(0))?;
    let card = match card_part.parse() {
        Ok(n) => n,
        Err(_) => card_names()
            .into_iter()
            .find(|(_, id, _)| id == card_part)
            .map(|(n, ..)| n)?,
    };
    Some((card, dev))
}

/// The current hardware parameters of a playback device, or `None` if it is closed.
pub fn hw_params(card: u32, device: u32) -> Option<HwParams> {
    let path = Path::new(PROC).join(format!("card{card}/pcm{device}p/sub0/hw_params"));
    parse_hw_params(&fs::read_to_string(path).ok()?)
}

/// Every playback device that is currently open, with its hardware parameters.
pub fn open_playback_streams() -> Vec<(PcmDevice, HwParams)> {
    playback_devices()
        .into_iter()
        .filter_map(|d| hw_params(d.card, d.device).map(|p| (d, p)))
        .collect()
}

fn parse_hw_params(text: &str) -> Option<HwParams> {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key).map(|v| v.trim().to_owned()))
    };
    let raw_format = field("format:")?;
    let rate: u32 = field("rate:")?.split_whitespace().next()?.parse().ok()?;
    let channels: u32 = field("channels:")?.parse().ok()?;
    Some(HwParams {
        format: AudioFormat {
            sample: SampleFormat::from_alsa(&raw_format),
            rate,
            channels,
        },
        raw_format,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hw_params() {
        let text = "access: RW_INTERLEAVED\nformat: S32_LE\nsubformat: STD\nchannels: 2\nrate: 96000 (96000/1)\nperiod_size: 1024\n";
        let p = parse_hw_params(text).unwrap();
        assert_eq!(p.format.rate, 96000);
        assert_eq!(p.format.channels, 2);
        assert_eq!(p.raw_format, "S32_LE");
    }

    #[test]
    fn closed_device_has_no_params() {
        assert!(parse_hw_params("closed\n").is_none());
    }

    #[test]
    fn resolves_numeric_names() {
        assert_eq!(resolve("hw:1,3"), Some((1, 3)));
        assert_eq!(resolve("plughw:2"), Some((2, 0)));
    }
}
