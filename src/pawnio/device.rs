use super::{
    IOCTL_PIO_EXECUTE_FN, IOCTL_PIO_LOAD_BINARY, IOCTL_PIO_VERSION, Module, ReadKind,
    version_string,
};
use crate::sample::Registers;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
            WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, SYNCHRONIZE,
        },
        System::{
            IO::DeviceIoControl,
            Threading::{MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, WaitForSingleObject},
        },
    },
    core::w,
};

pub struct Device(OwnedHandle);
impl Device {
    pub fn open() -> io::Result<Self> {
        unsafe {
            let raw = CreateFileW(
                w!(r"\\?\GLOBALROOT\Device\PawnIO"),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(OwnedHandle::from_raw_handle(raw)))
        }
    }

    fn ioctl<const N: usize>(&self, code: u32, input: &[u8]) -> io::Result<[u8; N]> {
        let mut out = [0; N];
        let mut written = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.0.as_raw_handle(),
                code,
                if input.is_empty() {
                    null()
                } else {
                    input.as_ptr().cast()
                },
                input.len() as u32,
                if N == 0 {
                    null_mut()
                } else {
                    out.as_mut_ptr().cast()
                },
                N as u32,
                &mut written,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if written != N as u32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected PawnIO response length",
            ));
        }
        Ok(out)
    }

    pub fn version(&self) -> io::Result<String> {
        Ok(version_string(u32::from_le_bytes(
            self.ioctl(IOCTL_PIO_VERSION, &[])?,
        )))
    }
    pub fn load(&self, module: Module, dir: &Path) -> io::Result<()> {
        self.ioctl::<0>(IOCTL_PIO_LOAD_BINARY, &module.verified_bytes(dir)?)?;
        Ok(())
    }
    fn read(&self, kind: ReadKind, address: u32) -> io::Result<u64> {
        self.ioctl(IOCTL_PIO_EXECUTE_FN, &kind.request(address))
            .map(u64::from_le_bytes)
    }
}

impl Registers for Device {
    fn msr(&self, address: u32) -> io::Result<u64> {
        self.read(ReadKind::Msr, address)
    }
    fn smn_temp(&self) -> io::Result<u32> {
        let raw = unsafe {
            OpenMutexW(
                SYNCHRONIZE | MUTEX_MODIFY_STATE,
                0,
                w!(r"Global\Access_PCI"),
            )
        };
        if raw.is_null() {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32) {
                return Err(e);
            }
            return self.read(ReadKind::Smn, 0x59800).map(|v| v as u32);
        }
        let mutex = unsafe { OwnedHandle::from_raw_handle(raw) };
        match unsafe { WaitForSingleObject(mutex.as_raw_handle(), 25) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                let value = self.read(ReadKind::Smn, 0x59800);
                if unsafe { ReleaseMutex(mutex.as_raw_handle()) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                value.map(|v| v as u32)
            }
            WAIT_TIMEOUT => Err(io::Error::new(io::ErrorKind::TimedOut, "Access_PCI busy")),
            _ => Err(io::Error::last_os_error()),
        }
    }
}
