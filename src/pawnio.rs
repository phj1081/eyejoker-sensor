use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

pub const IOCTL_PIO_LOAD_BINARY: u32 = (41394 << 16) | (0x821 << 2);
pub const IOCTL_PIO_EXECUTE_FN: u32 = (41394 << 16) | (0x841 << 2);
pub const IOCTL_PIO_VERSION: u32 = (41394 << 16) | (0x861 << 2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    Amd,
    Intel,
}

impl Module {
    pub fn select(vendor: &str, family: u32) -> Option<Self> {
        match (vendor, family) {
            ("AuthenticAMD", 0x17..=0x1a) => Some(Self::Amd),
            ("GenuineIntel", _) => Some(Self::Intel),
            _ => None,
        }
    }
    pub fn file(self) -> &'static str {
        match self {
            Self::Amd => "AMDFamily17.bin",
            Self::Intel => "IntelMSR.bin",
        }
    }
    // Signed release 0.2.12. Hash and submit the same bytes, even in a writable directory.
    fn pin(self) -> (usize, &'static str) {
        match self {
            Self::Amd => (
                10652,
                "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91",
            ),
            Self::Intel => (
                5452,
                "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12",
            ),
        }
    }
    pub fn verified_bytes(self, dir: &Path) -> io::Result<Vec<u8>> {
        self.verify(fs::File::open(dir.join(self.file()))?)
    }
    fn verify(self, input: impl Read) -> io::Result<Vec<u8>> {
        let (size, digest) = self.pin();
        let mut bytes = Vec::with_capacity(size + 1);
        input.take(size as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() != size || format!("{:x}", Sha256::digest(&bytes)) != digest {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "PawnIO.Modules 0.2.12 SHA-256 mismatch",
            ));
        }
        Ok(bytes)
    }
}

pub fn version_string(value: u32) -> String {
    format!("{}.{}.{}", value >> 16, (value >> 8) & 255, value & 255)
}

// PawnIOLib.cpp pawnio_execute_nt: a 32-byte NUL-padded name, then u64 cells.
// Both signed read functions take exactly one cell and return one cell.
#[derive(Clone, Copy)]
pub enum ReadKind {
    Msr,
    Smn,
}
impl ReadKind {
    pub fn request(self, address: u32) -> [u8; 40] {
        let name = match self {
            Self::Msr => b"ioctl_read_msr",
            Self::Smn => b"ioctl_read_smn",
        };
        let mut bytes = [0; 40];
        bytes[..name.len()].copy_from_slice(name);
        bytes[32..].copy_from_slice(&u64::from(address).to_le_bytes());
        bytes
    }
}

#[cfg(windows)]
mod device;
#[cfg(windows)]
pub use device::Device;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_unpinned_modules() {
        for module in [Module::Intel, Module::Amd] {
            let (size, _) = module.pin();
            for len in [0, size - 1, size, size + 1] {
                let bytes = vec![0u8; len];
                assert_eq!(
                    module.verify(&bytes[..]).unwrap_err().kind(),
                    io::ErrorKind::InvalidData
                );
            }
        }
    }
    #[test]
    fn protocol_values() {
        assert_eq!(IOCTL_PIO_LOAD_BINARY, 0xa1b22084);
        assert_eq!(IOCTL_PIO_EXECUTE_FN, 0xa1b22104);
        assert_eq!(IOCTL_PIO_VERSION, 0xa1b22184);
        assert_eq!(version_string(0x0002030c), "2.3.12");
    }
    #[test]
    fn exact_request() {
        let bytes = ReadKind::Msr.request(0xc001029b);
        assert_eq!(&bytes[..14], b"ioctl_read_msr");
        assert_eq!(&bytes[14..32], &[0; 18]);
        assert_eq!(&bytes[32..], &[0x9b, 2, 1, 0xc0, 0, 0, 0, 0]);
        let bytes = ReadKind::Smn.request(0x59800);
        assert_eq!(&bytes[..14], b"ioctl_read_smn");
        assert_eq!(&bytes[32..], &[0, 0x98, 5, 0, 0, 0, 0, 0]);
    }
    #[test]
    fn cpu_selection() {
        for family in 0x17..=0x1a {
            assert_eq!(Module::select("AuthenticAMD", family), Some(Module::Amd));
        }
        assert_eq!(Module::select("AuthenticAMD", 0x16), None);
        assert_eq!(Module::select("GenuineIntel", 6), Some(Module::Intel));
        assert_eq!(Module::select("unknown", 6), None);
    }
}
