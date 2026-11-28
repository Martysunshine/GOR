//! Named, pagefile-backed shared memory for frame transport (Windows `CreateFileMappingW`).
//!
//! The host creates the block and sends its name to the worker (`AttachShm`). Because the
//! protocol is strict request/reply, no locking is needed: the worker only writes between
//! receiving `Render` and sending `Frame`, the host only reads between receiving `Frame` and
//! sending the next request.
//!
//! A pagefile-backed section (no file on disk) is used rather than a memory-mapped temp file so
//! that 100+ MiB/s of frame data never reaches the disk's dirty-page writer.

#[cfg(not(windows))]
use std::io;

pub struct Shm {
    #[cfg_attr(not(windows), allow(dead_code))]
    handle: *mut core::ffi::c_void,
    ptr: *mut u8,
    len: usize,
    name: String,
}

// SAFETY: the mapping is plain memory owned by this value; the protocol serialises access.
unsafe impl Send for Shm {}

impl Shm {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: ptr/len describe the live mapping for the lifetime of self.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: as above, and &mut self gives this process exclusive access.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

#[cfg(windows)]
mod imp {
    use super::Shm;
    use core::ffi::c_void;
    use std::io;

    const PAGE_READWRITE: u32 = 0x04;
    const FILE_MAP_ALL_ACCESS: u32 = 0x000F_001F;
    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileMappingW(
            file: *mut c_void,
            attributes: *const c_void,
            protect: u32,
            max_size_high: u32,
            max_size_low: u32,
            name: *const u16,
        ) -> *mut c_void;
        fn OpenFileMappingW(
            desired_access: u32,
            inherit_handle: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn MapViewOfFile(
            mapping: *mut c_void,
            desired_access: u32,
            offset_high: u32,
            offset_low: u32,
            bytes: usize,
        ) -> *mut c_void;
        fn UnmapViewOfFile(base: *const c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn map(handle: *mut c_void, len: usize, name: &str) -> io::Result<Shm> {
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: handle is a valid section handle; a zero offset and `len` bytes are in range.
        let ptr = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len) };
        if ptr.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: handle is valid and not used again.
            unsafe { CloseHandle(handle) };
            return Err(err);
        }
        Ok(Shm {
            handle,
            ptr: ptr.cast(),
            len,
            name: name.to_owned(),
        })
    }

    impl Shm {
        /// Creates a new named block of `len` bytes (zero-filled by the OS).
        pub fn create(name: &str, len: usize) -> io::Result<Self> {
            let wname = wide(name);
            // SAFETY: wname is NUL-terminated and outlives the call.
            let handle = unsafe {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    (len as u64 >> 32) as u32,
                    len as u32,
                    wname.as_ptr(),
                )
            };
            map(handle, len, name)
        }

        /// Opens a block another process created.
        pub fn open(name: &str, len: usize) -> io::Result<Self> {
            let wname = wide(name);
            // SAFETY: wname is NUL-terminated and outlives the call.
            let handle = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, wname.as_ptr()) };
            map(handle, len, name)
        }
    }

    impl Drop for Shm {
        fn drop(&mut self) {
            // SAFETY: ptr and handle came from MapViewOfFile / CreateFileMappingW and are
            // released exactly once.
            unsafe {
                UnmapViewOfFile(self.ptr.cast());
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
impl Shm {
    pub fn create(_name: &str, _len: usize) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "gor-wire implements shared memory on Windows only",
        ))
    }

    pub fn open(_name: &str, _len: usize) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "gor-wire implements shared memory on Windows only",
        ))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn create_open_share_bytes() {
        let name = format!("Local\\gor-view3d-test-{}", std::process::id());
        let mut a = Shm::create(&name, 4096).unwrap();
        let b = Shm::open(&name, 4096).unwrap();
        a.as_mut_slice()[100] = 0xAB;
        assert_eq!(b.as_slice()[100], 0xAB);
        assert_eq!(b.len(), 4096);
    }

    #[test]
    fn open_missing_fails() {
        assert!(Shm::open("Local\\gor-view3d-does-not-exist", 16).is_err());
    }
}
