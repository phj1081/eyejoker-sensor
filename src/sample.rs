use crate::{decode, pawnio::Module};
use std::{io, time::Instant};

pub trait Registers {
    fn msr(&self, address: u32) -> io::Result<u64>;
    fn smn_temp(&self) -> io::Result<u32>;
}

pub struct Cpu {
    pub vendor: &'static str,
    pub family: u32,
    pub brand: String,
}

#[cfg(target_arch = "x86_64")]
impl Cpu {
    pub fn detect() -> Self {
        use std::arch::x86_64::__cpuid;
        let id = __cpuid(0);
        let vendor = match [id.ebx, id.edx, id.ecx]
            .map(u32::to_le_bytes)
            .concat()
            .as_slice()
        {
            b"AuthenticAMD" => "AuthenticAMD",
            b"GenuineIntel" => "GenuineIntel",
            _ => "unknown",
        };
        let signature = __cpuid(1).eax;
        let base = (signature >> 8) & 15;
        let family = if base == 15 {
            base + ((signature >> 20) & 255)
        } else {
            base
        };
        let mut brand = Vec::new();
        if __cpuid(0x80000000).eax >= 0x80000004 {
            for leaf in 0x80000002..=0x80000004 {
                let r = __cpuid(leaf);
                for word in [r.eax, r.ebx, r.ecx, r.edx] {
                    brand.extend(word.to_le_bytes());
                }
            }
        }
        Self {
            vendor,
            family,
            brand: String::from_utf8_lossy(&brand)
                .trim_end_matches('\0')
                .to_owned(),
        }
    }
}

enum Thermal {
    Zen { offset: f32 },
    Intel { target: f32 },
}

pub struct Sampler<R> {
    registers: R,
    thermal: Thermal,
    energy_address: u32,
    unit: Option<f64>,
    previous: Option<(u32, Instant)>,
}

#[derive(Debug)]
pub struct Sample {
    pub temp: Option<f32>,
    pub power: Option<f32>,
    pub source: &'static str,
}

impl<R: Registers> Sampler<R> {
    pub fn new(registers: R, module: Module, cpu: &Cpu) -> Self {
        let (thermal, unit_address, energy_address) = match module {
            Module::Amd => (
                Thermal::Zen {
                    offset: decode::zen_offset(cpu.family, &cpu.brand),
                },
                0xc0010299,
                0xc001029b,
            ),
            Module::Intel => (
                Thermal::Intel {
                    target: decode::tj_max(registers.msr(0x1a2).unwrap_or_default()),
                },
                0x606,
                0x611,
            ),
        };
        let unit = registers
            .msr(unit_address)
            .ok()
            .and_then(decode::energy_unit);
        Self {
            registers,
            thermal,
            energy_address,
            unit,
            previous: None,
        }
    }

    pub fn sample(&mut self) -> Sample {
        self.sample_at(Instant::now)
    }

    fn sample_at(&mut self, clock: impl FnOnce() -> Instant) -> Sample {
        let energy = self
            .registers
            .msr(self.energy_address)
            .ok()
            .map(|v| (v as u32, clock()));
        let previous = std::mem::replace(&mut self.previous, energy);
        let power = match (previous, energy, self.unit) {
            (Some((prev, start)), Some((now, end)), Some(unit)) => {
                decode::watts(prev, now, unit, end.duration_since(start))
            }
            _ => None,
        };
        let (temp, source) = match self.thermal {
            Thermal::Zen { offset } => (
                self.registers
                    .smn_temp()
                    .ok()
                    .and_then(|v| decode::amd_temp(v, offset)),
                "amd_smu",
            ),
            Thermal::Intel { target } => {
                let read = |address| {
                    self.registers
                        .msr(address)
                        .ok()
                        .and_then(|v| decode::intel_temp(v, target))
                };
                match read(0x1b1) {
                    Some(t) => (Some(t), "intel_msr"),
                    None => (read(0x19c), "intel_msr_core_fallback"),
                }
            }
        };
        Sample {
            temp,
            power,
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque, time::Duration};
    struct Mock(RefCell<VecDeque<(u32, Option<u64>)>>);
    impl Registers for Mock {
        fn msr(&self, address: u32) -> io::Result<u64> {
            let (expected, val) = self.0.borrow_mut().pop_front().unwrap();
            assert_eq!(address, expected);
            val.ok_or_else(|| io::Error::other("unavailable"))
        }
        fn smn_temp(&self) -> io::Result<u32> {
            Ok(400 << 21)
        }
    }
    #[test]
    fn zen_sampling_and_failure_recovery() {
        let device = Mock(RefCell::new(VecDeque::from([
            (0xc0010299, Some(10 << 8)),
            (0xc001029b, Some(100)),
            (0xc001029b, Some(25700)),
            (0xc001029b, None),
            (0xc001029b, Some(50000)),
            (0xc001029b, Some(75600)),
        ])));
        let cpu = Cpu {
            vendor: "AuthenticAMD",
            family: 0x1a,
            brand: "AMD Ryzen 7 9800X3D".into(),
        };
        let mut s = Sampler::new(device, Module::Amd, &cpu);
        let start = Instant::now();
        for (i, w) in [None, Some(100.), None, None, Some(100.)]
            .into_iter()
            .enumerate()
        {
            let sample = s.sample_at(|| start + Duration::from_millis(i as u64 * 250));
            assert_eq!(sample.temp, Some(50.));
            assert_eq!(sample.power, w);
        }
    }
    #[test]
    fn intel_package_then_core_fallback() {
        let device = Mock(RefCell::new(VecDeque::from([
            (0x1a2, Some(105 << 16)),
            (0x606, Some(14 << 8)),
            (0x611, Some(1)),
            (0x1b1, Some(0x801e0000)),
            (0x611, Some(163841)),
            (0x1b1, Some(0)),
            (0x19c, Some(0x80280000)),
        ])));
        let cpu = Cpu {
            vendor: "GenuineIntel",
            family: 6,
            brand: String::new(),
        };
        let mut s = Sampler::new(device, Module::Intel, &cpu);
        let start = Instant::now();
        assert_eq!(s.sample_at(|| start).temp, Some(75.));
        let sample = s.sample_at(|| start + Duration::from_millis(500));
        assert_eq!(sample.temp, Some(65.));
        assert_eq!(sample.source, "intel_msr_core_fallback");
        assert_eq!(sample.power, Some(20.));
    }
}
