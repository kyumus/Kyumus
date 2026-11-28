//! PipeWire clock settings relevant to bit-perfect output.
//!
//! Spike implementation: shells out to `pw-metadata`. Replace with `pipewire-rs`
//! once the output strategy is settled.

use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct ClockSettings {
    pub rate: Option<u32>,
    pub allowed_rates: Vec<u32>,
    /// Non-zero means every stream is resampled to this rate.
    pub force_rate: Option<u32>,
    pub force_quantum: Option<u32>,
}

impl ClockSettings {
    /// Problems that would stop a stream at `rate` playing without resampling.
    pub fn blockers(&self, rate: u32) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(f) = self.force_rate {
            out.push(format!(
                "clock.force-rate is {f}: PipeWire resamples every stream to {f} Hz"
            ));
        } else if !self.allowed_rates.is_empty() && !self.allowed_rates.contains(&rate) {
            out.push(format!(
                "{rate} Hz is not in clock.allowed-rates {:?}",
                self.allowed_rates
            ));
        }
        out
    }
}

/// Read the `settings` metadata object, or `None` if PipeWire isn't reachable.
pub fn clock_settings() -> Option<ClockSettings> {
    let out = Command::new("pw-metadata")
        .args(["-n", "settings", "0"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse(&String::from_utf8_lossy(&out.stdout)))
}

fn parse(text: &str) -> ClockSettings {
    let value = |key: &str| {
        text.lines().find_map(|l| {
            let rest = l.split_once(&format!("key:'{key}'"))?.1;
            Some(rest.split_once("value:'")?.1.split_once('\'')?.0.to_owned())
        })
    };
    let num = |key: &str| value(key).and_then(|v| v.parse::<u32>().ok());
    let nonzero = |v: Option<u32>| v.filter(|n| *n != 0);
    ClockSettings {
        rate: num("clock.rate"),
        allowed_rates: value("clock.allowed-rates")
            .map(|v| {
                v.trim_matches(['[', ']', ' '])
                    .split([' ', ','])
                    .filter_map(|s| s.parse().ok())
                    .collect()
            })
            .unwrap_or_default(),
        force_rate: nonzero(num("clock.force-rate")),
        force_quantum: nonzero(num("clock.force-quantum")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Found \"settings\" metadata 31\n\
update: id:0 key:'clock.rate' value:'48000' type:''\n\
update: id:0 key:'clock.allowed-rates' value:'[ 44100 48000 96000 ]' type:''\n\
update: id:0 key:'clock.force-rate' value:'96000' type:''\n";

    #[test]
    fn parses_metadata() {
        let s = parse(SAMPLE);
        assert_eq!(s.rate, Some(48000));
        assert_eq!(s.allowed_rates, vec![44100, 48000, 96000]);
        assert_eq!(s.force_rate, Some(96000));
        assert_eq!(s.blockers(44100).len(), 1);
    }

    #[test]
    fn allowed_rates_block_others() {
        let s = ClockSettings {
            allowed_rates: vec![48000],
            ..Default::default()
        };
        assert!(s.blockers(48000).is_empty());
        assert_eq!(s.blockers(96000).len(), 1);
    }
}
