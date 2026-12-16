//! Package measurements. No device access or wall clock arithmetic here.
use std::time::Duration;

pub fn zen_offset(family: u32, brand: &str) -> f32 {
    if family != 0x17 {
        return 0.0;
    }
    let brand = brand.trim_start();
    for (model, offset) in [
        ("AMD Ryzen 5 1600X", 20.0),
        ("AMD Ryzen 7 1700X", 20.0),
        ("AMD Ryzen 7 1800X", 20.0),
        ("AMD Ryzen 7 2700X", 10.0),
        ("AMD Ryzen Threadripper 19", 27.0),
        ("AMD Ryzen Threadripper 29", 27.0),
    ] {
        if brand.starts_with(model) {
            return offset;
        }
    }
    0.0
}

pub fn amd_temp(val: u32, offset: f32) -> Option<f32> {
    let raw = val >> 21;
    if raw == 0 {
        return None;
    }
    // k10temp also applies the extended range when both Tj selector bits are set.
    let extended = val & (1 << 19) != 0 || (val >> 16) & 3 == 3;
    let temp = raw as f32 * 0.125 - if extended { 49.0 } else { 0.0 } - offset;
    valid_temp(temp).then_some(temp)
}

pub fn tj_max(target: u64) -> f32 {
    match (target >> 16) & 0xff {
        0 => 100.0,
        value => value as f32,
    }
}

pub fn intel_temp(status: u64, target: f32) -> Option<f32> {
    if status & (1 << 31) == 0 || status as u32 == u32::MAX {
        return None;
    }
    let temp = target - ((status >> 16) & 0x7f) as f32;
    valid_temp(temp).then_some(temp)
}

pub fn energy_unit(msr: u64) -> Option<f64> {
    if msr == 0 || msr as u32 == u32::MAX {
        return None;
    }
    Some(0.5_f64.powi(((msr >> 8) & 31) as i32))
}

pub fn watts(prev: u32, now: u32, joules: f64, dt: Duration) -> Option<f32> {
    if dt.is_zero() || !joules.is_finite() || joules <= 0.0 || (prev == 0 && now == 0) {
        return None;
    }
    let power = f64::from(now.wrapping_sub(prev)) * joules / dt.as_secs_f64();
    (0.0..=1000.0).contains(&power).then_some(power as f32)
}

pub(crate) fn valid_temp(value: f32) -> bool {
    (-20.0..=150.0).contains(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    const TICK: Duration = Duration::from_millis(250);

    #[test]
    fn zen_ranges_and_selector() {
        let raw = 801 << 21;
        assert_eq!(amd_temp(raw, 0.), Some(100.125));
        for bits in [1 << 19, 3 << 16, (1 << 19) | (3 << 16)] {
            assert_eq!(amd_temp(raw | bits, 20.), Some(31.125));
        }
        assert_eq!(amd_temp((232 << 21) | (1 << 19), 0.), Some(-20.));
        assert_eq!(amd_temp(1200 << 21, 0.), Some(150.));
    }

    #[test]
    fn zen_invalid() {
        for val in [0, 1, 1201 << 21, (231 << 21) | (1 << 19), u32::MAX] {
            assert_eq!(amd_temp(val, 0.), None);
        }
    }

    #[test]
    fn zen_legacy_offsets_only() {
        for name in ["5 1600X", "7 1700X", "7 1800X"] {
            assert_eq!(zen_offset(0x17, &format!(" AMD Ryzen {name} CPU")), 20.);
        }
        assert_eq!(zen_offset(0x17, "AMD Ryzen 7 2700X"), 10.);
        for name in ["1950X", "2990WX"] {
            assert_eq!(
                zen_offset(0x17, &format!("AMD Ryzen Threadripper {name}")),
                27.
            );
        }
        assert_eq!(zen_offset(0x17, "AMD Ryzen 7 3700X"), 0.);
        assert_eq!(zen_offset(0x1a, "AMD Ryzen 7 9800X3D"), 0.);
    }

    #[test]
    fn intel_target_and_readout() {
        assert_eq!(tj_max(0), 100.);
        let target = tj_max(0xab69_ffff);
        assert_eq!(target, 105.);
        assert_eq!(intel_temp(0x809e_ffff, target), Some(75.));
        assert_eq!(intel_temp(1 << 31, target), Some(105.));
        for status in [0, 25 << 16, u64::MAX, 0x807f_0000] {
            assert_eq!(intel_temp(status, target), None);
        }
        assert_eq!(intel_temp(1 << 31, tj_max(u64::MAX)), None);
    }

    #[test]
    fn energy_exponent_and_counter_wrap() {
        assert_eq!(energy_unit(0), None);
        assert_eq!(energy_unit(u64::MAX), None);
        assert_eq!(energy_unit(1), Some(1.));
        assert_eq!(energy_unit(0x3f00), Some(2.0_f64.powi(-31)));
        let unit = energy_unit(0x0a0e03).unwrap();
        assert_eq!(watts(0, 409600, unit, TICK), Some(100.));
        assert_eq!(watts(u32::MAX - 2047, 2048, unit, TICK), Some(1.));
        assert_eq!(watts(u32::MAX, 0, 0.25, TICK), Some(1.));
    }

    #[test]
    fn power_limits_and_bad_samples() {
        assert_eq!(watts(1, 1, 1., TICK), Some(0.));
        assert_eq!(watts(0, 0, 1., TICK), None);
        assert_eq!(watts(1, 251, 1., TICK), Some(1000.));
        assert_eq!(watts(1, 252, 1., TICK), None);
        assert_eq!(watts(1, 2, 1., Duration::ZERO), None);
        for unit in [0., -1., f64::NAN, f64::INFINITY] {
            assert_eq!(watts(1, 2, unit, TICK), None);
        }
    }
}
