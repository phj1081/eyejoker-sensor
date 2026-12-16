use super::{EyeJokerSensorV1, SIZE};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::atomic::AtomicU32,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_PRIVILEGE_NOT_HELD, GetLastError,
            INVALID_HANDLE_VALUE, LocalFree, SetLastError,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
        System::Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READWRITE, UnmapViewOfFile,
        },
    },
    core::w,
};

pub struct Publisher {
    _mapping: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Publisher {
    pub fn create() -> io::Result<Self> {
        // SECTION_MAP_READ (0x4) only for authenticated users.
        let mut descriptor = null_mut();
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0004;;;AU)"),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let global = Self::open(&attributes, w!(r"Global\EyeJokerSensorV1"));
        unsafe {
            LocalFree(descriptor);
        }
        match global {
            Err(e)
                if matches!(
                    e.raw_os_error().map(|n| n as u32),
                    Some(ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD)
                ) =>
            {
                Self::open(std::ptr::null(), w!(r"Local\EyeJokerSensorV1"))
            }
            result => result,
        }
    }

    fn open(attributes: *const SECURITY_ATTRIBUTES, name: *const u16) -> io::Result<Self> {
        unsafe {
            SetLastError(0);
            let raw = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                attributes,
                PAGE_READWRITE,
                0,
                SIZE as u32,
                name,
            );
            let status = GetLastError();
            if raw.is_null() {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            let mapping = OwnedHandle::from_raw_handle(raw);
            // Never become a second publisher or inherit an unknown object's DACL.
            if status == ERROR_ALREADY_EXISTS {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "sensor mapping still open; close existing publisher/readers",
                ));
            }
            let view = MapViewOfFile(mapping.as_raw_handle(), FILE_MAP_WRITE, 0, 0, SIZE);
            if view.Value.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                _mapping: mapping,
                view,
            })
        }
    }

    pub fn publish(&mut self, frame: &EyeJokerSensorV1) {
        // The new view is zero initialized and page aligned for AtomicU32.
        let words = unsafe { &*self.view.Value.cast::<[AtomicU32; SIZE / 4]>() };
        frame.publish_into(words);
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}
