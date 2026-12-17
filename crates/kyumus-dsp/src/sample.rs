//! Interleaved little-endian PCM samples as bytes, read and written as
//! 64-bit floats: integers at their own scale, floats as they are.

/// The layouts Kyumus processes in place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sample {
    S16,
    /// Packed in three bytes.
    S24,
    /// In the low three bytes of four.
    S24In32,
    S32,
    F32,
    F64,
}

impl Sample {
    /// Bytes per sample.
    pub fn bytes(self) -> usize {
        match self {
            Self::S16 => 2,
            Self::S24 => 3,
            Self::S24In32 | Self::S32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// The integer range, or `None` for floats.
    pub fn range(self) -> Option<(f64, f64)> {
        let bits = match self {
            Self::S16 => 16,
            Self::S24 | Self::S24In32 => 24,
            Self::S32 => 32,
            Self::F32 | Self::F64 => return None,
        };
        let max = (1u64 << (bits - 1)) as f64;
        Some((-max, max - 1.0))
    }

    /// The sample at the start of `b`.
    pub fn read(self, b: &[u8]) -> f64 {
        match self {
            Self::S16 => f64::from(i16::from_le_bytes([b[0], b[1]])),
            Self::S24 => f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8),
            Self::S24In32 => f64::from(i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8),
            Self::S32 => f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            Self::F32 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            Self::F64 => f64::from_le_bytes(b[..8].try_into().unwrap_or_default()),
        }
    }

    /// Writes `v` at the start of `b`: integers rounded and clamped, not
    /// wrapped.
    pub fn write(self, b: &mut [u8], v: f64) {
        let v = match self.range() {
            Some((lo, hi)) => v.round().clamp(lo, hi),
            None => v,
        };
        match self {
            Self::S16 => b[..2].copy_from_slice(&(v as i16).to_le_bytes()),
            Self::S24 => b[..3].copy_from_slice(&(v as i32).to_le_bytes()[..3]),
            Self::S24In32 => b[..4].copy_from_slice(&(v as i32).to_le_bytes()),
            Self::S32 => b[..4].copy_from_slice(&(v as i32).to_le_bytes()),
            Self::F32 => b[..4].copy_from_slice(&(v as f32).to_le_bytes()),
            Self::F64 => b[..8].copy_from_slice(&v.to_le_bytes()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_round_trip() {
        for s in [Sample::S16, Sample::S24, Sample::S24In32, Sample::S32] {
            let (lo, hi) = s.range().unwrap();
            for v in [lo, -1.0, 0.0, 1.0, 12_345.0, hi] {
                let mut b = [0u8; 8];
                s.write(&mut b, v);
                assert_eq!(s.read(&b), v, "{s:?}");
            }
        }
        // Clamped, not wrapped.
        let mut b = [0u8; 2];
        Sample::S16.write(&mut b, 40_000.0);
        assert_eq!(Sample::S16.read(&b), 32_767.0);
    }
}
