use crate::decode::valid_temp;
pub const MAGIC: [u8; 8] = *b"EJSENS01";
pub const VERSION: u32 = 1;
pub const SIZE: usize = 128;
pub const FLAG_CPU_TEMP: u32 = 1;
pub const FLAG_CPU_POWER: u32 = 1 << 1;
pub const FLAG_CPU_FREQ: u32 = 1 << 2;
pub const FLAG_AMD_SMU: u32 = 1 << 8;
pub const FLAG_INTEL_MSR: u32 = 1 << 9;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct EyeJokerSensorV1 {
    pub magic: [u8; 8],
    pub version: u32,
    pub seq: u32,
    pub updated_unix_ms: u64,
    pub pid: u32,
    pub flags: u32,
    pub cpu_temp_c: f32,
    pub cpu_power_w: f32,
    pub cpu_freq_mhz: u32,
    pub reserved_u32: u32,
    pub reserved: [u8; 80],
}

const _: () = assert!(size_of::<EyeJokerSensorV1>() == SIZE);

impl EyeJokerSensorV1 {
    pub fn new(ms: u64, pid: u32, source: u32, temp: Option<f32>, power: Option<f32>) -> Self {
        let temp = temp.filter(|&v| valid_temp(v));
        let power = power.filter(|v| (0.0..=1000.0).contains(v));
        let mut flags = source & (FLAG_AMD_SMU | FLAG_INTEL_MSR);
        if temp.is_some() {
            flags |= FLAG_CPU_TEMP;
        }
        if power.is_some() {
            flags |= FLAG_CPU_POWER;
        }
        Self {
            magic: MAGIC,
            version: VERSION,
            seq: 0,
            updated_unix_ms: ms,
            pid,
            flags,
            cpu_temp_c: temp.unwrap_or(f32::NAN),
            cpu_power_w: power.unwrap_or(f32::NAN),
            cpu_freq_mhz: 0,
            reserved_u32: 0,
            reserved: [0; 80],
        }
    }

    // Single writer. The RMW orders payload stores after odd, and the final
    // release store publishes all of them before the next even sequence.
    #[cfg(any(windows, test))]
    fn publish_into(&self, words: &[std::sync::atomic::AtomicU32; SIZE / 4]) {
        use std::sync::atomic::Ordering;
        let bytes = self.encode();
        let seq = &words[3];
        let even = seq.fetch_add(1, Ordering::AcqRel).wrapping_add(2);
        for (i, chunk) in bytes.chunks_exact(4).enumerate() {
            if i != 3 {
                words[i].store(
                    u32::from_le_bytes(chunk.try_into().unwrap()),
                    Ordering::Relaxed,
                );
            }
        }
        seq.store(even, Ordering::Release);
    }

    pub fn encode(&self) -> [u8; SIZE] {
        let mut bytes = [0; SIZE];
        bytes[..8].copy_from_slice(&self.magic);
        bytes[8..12].copy_from_slice(&self.version.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.seq.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.updated_unix_ms.to_le_bytes());
        bytes[24..28].copy_from_slice(&self.pid.to_le_bytes());
        bytes[28..32].copy_from_slice(&self.flags.to_le_bytes());
        bytes[32..36].copy_from_slice(&self.cpu_temp_c.to_le_bytes());
        bytes[36..40].copy_from_slice(&self.cpu_power_w.to_le_bytes());
        bytes[40..44].copy_from_slice(&self.cpu_freq_mhz.to_le_bytes());
        bytes[44..48].copy_from_slice(&self.reserved_u32.to_le_bytes());
        bytes[48..].copy_from_slice(&self.reserved);
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.get(..SIZE)?;
        let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        if bytes[..8] != MAGIC || word(8) != VERSION {
            return None;
        }
        Some(Self {
            magic: MAGIC,
            version: VERSION,
            seq: word(12),
            updated_unix_ms: u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
            pid: word(24),
            flags: word(28),
            cpu_temp_c: f32::from_bits(word(32)),
            cpu_power_w: f32::from_bits(word(36)),
            cpu_freq_mhz: word(40),
            reserved_u32: word(44),
            reserved: bytes[48..].try_into().unwrap(),
        })
    }

    /// Call on a private copy bracketed by two ordered loads from the mapped view.
    pub fn snapshot(bytes: &[u8], before: u32, after: u32, now_ms: u64) -> Option<Self> {
        if before != after || before & 1 != 0 {
            return None;
        }
        let value = Self::decode(bytes)?;
        if value.seq != before
            || value.updated_unix_ms == 0
            || now_ms.checked_sub(value.updated_unix_ms)? > 5000
            || (value.flags & FLAG_CPU_TEMP != 0 && !valid_temp(value.cpu_temp_c))
            || (value.flags & FLAG_CPU_POWER != 0 && !(0.0..=1000.0).contains(&value.cpu_power_w))
            || (value.flags & FLAG_CPU_FREQ != 0 && value.cpu_freq_mhz == 0)
        {
            return None;
        }
        Some(value)
    }
}

#[cfg(windows)]
mod mapping;
#[cfg(windows)]
pub use mapping::Publisher;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;
    type Frame = EyeJokerSensorV1;
    fn frame() -> Frame {
        let mut f = Frame::new(10000, 42, FLAG_AMD_SMU, Some(50.5), Some(25.25));
        f.seq = 2;
        f
    }
    #[test]
    fn publish_advances_and_wraps_sequence() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let words = [const { AtomicU32::new(0) }; SIZE / 4];
        for (previous, expected) in [(0, 2), (2, 4), (u32::MAX - 1, 0)] {
            words[3].store(previous, Ordering::Relaxed);
            let mut f = frame();
            f.seq = 999;
            f.publish_into(&words);
            let bytes: Vec<_> = words
                .iter()
                .flat_map(|w| w.load(Ordering::Acquire).to_le_bytes())
                .collect();
            f.seq = expected;
            assert_eq!(bytes, f.encode());
            assert!(Frame::snapshot(&bytes, expected, expected, 10000).is_some());
        }
    }

    #[test]
    fn layout_and_wire_bytes() {
        assert_eq!(
            [
                offset_of!(Frame, magic),
                offset_of!(Frame, version),
                offset_of!(Frame, seq),
                offset_of!(Frame, updated_unix_ms),
                offset_of!(Frame, pid),
                offset_of!(Frame, flags),
                offset_of!(Frame, cpu_temp_c),
                offset_of!(Frame, cpu_power_w),
                offset_of!(Frame, cpu_freq_mhz),
                offset_of!(Frame, reserved_u32),
                offset_of!(Frame, reserved)
            ],
            [0, 8, 12, 16, 24, 28, 32, 36, 40, 44, 48]
        );
        let bytes = frame().encode();
        assert_eq!(&bytes[..8], b"EJSENS01");
        assert_eq!(&bytes[8..16], &[1, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(
            &bytes[16..32],
            &[16, 39, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0, 3, 1, 0, 0]
        );
        assert_eq!(&bytes[32..40], &[0, 0, 74, 66, 0, 0, 202, 65]);
        assert_eq!(&bytes[40..], &[0; 88]);
        assert_eq!(Frame::decode(&bytes).unwrap().encode(), bytes);
    }
    #[test]
    fn header_and_length() {
        let mut b = frame().encode();
        for n in 0..128 {
            assert!(Frame::decode(&b[..n]).is_none());
        }
        for index in [0, 7, 8, 11] {
            b[index] ^= 1;
            assert!(Frame::decode(&b).is_none());
            b[index] ^= 1;
        }
    }
    #[test]
    fn unavailable_fields_and_future_bytes() {
        let mut f = Frame::new(1, 2, FLAG_INTEL_MSR, Some(f32::INFINITY), Some(-1.));
        assert_eq!(f.flags, FLAG_INTEL_MSR);
        assert!(f.cpu_temp_c.is_nan() && f.cpu_power_w.is_nan());
        f.flags |= FLAG_CPU_FREQ;
        f.cpu_freq_mhz = 4500;
        f.reserved[79] = 42;
        f.updated_unix_ms = 1 << 50;
        let b = f.encode();
        assert_eq!(Frame::snapshot(&b, 0, 0, 1 << 50).unwrap().encode(), b);
        f.flags |= FLAG_CPU_POWER;
        assert!(Frame::snapshot(&f.encode(), 0, 0, 1 << 50).is_none());
    }
    #[test]
    fn reject_torn_and_stale_reads() {
        let b = frame().encode();
        for (a, z) in [(2, 4), (1, 1), (4, 4), (2, 3)] {
            assert!(Frame::snapshot(&b, a, z, 10000).is_none());
        }
        assert!(Frame::snapshot(&b, 2, 2, 9999).is_none());
        assert!(Frame::snapshot(&b, 2, 2, 15001).is_none());
        assert!(Frame::snapshot(&b, 2, 2, 15000).is_some());
        let mut f = frame();
        f.seq = 3;
        assert!(Frame::snapshot(&f.encode(), 3, 3, 10000).is_none());
    }
}
