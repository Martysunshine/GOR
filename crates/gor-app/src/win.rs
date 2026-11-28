//! The few Win32 calls the host needs: silent child failures, the process's own age and
//! memory, and no console window for the worker. Raw `extern` declarations keep the host free
//! of any extra dependency; everything is a no-op (or `None`) on other platforms.
//!
//! The only `unsafe` in this crate lives here, each block with the reason it is sound.

#![allow(non_snake_case)]

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;

    type Handle = *mut c_void;

    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Filetime {
        low: u32,
        high: u32,
    }

    impl Filetime {
        fn ticks(self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
        fn GetCurrentProcess() -> Handle;
        fn GetProcessTimes(
            process: Handle,
            creation: *mut Filetime,
            exit: *mut Filetime,
            kernel: *mut Filetime,
            user: *mut Filetime,
        ) -> i32;
        fn GetSystemTimeAsFileTime(out: *mut Filetime);
        fn K32GetProcessMemoryInfo(process: Handle, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
    }

    /// Without this a child that cannot find a DLL makes Windows show a modal "The code
    /// execution cannot proceed because mujoco.dll was not found" box and the process lingers
    /// until someone clicks it. Child processes inherit the error mode, so setting it once in
    /// the host makes a broken worker fail fast and silently with an exit code instead.
    pub fn suppress_error_dialogs() {
        // SAFETY: a plain process-wide flag; no pointers.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX) };
    }

    fn memory(process: Handle) -> Option<ProcessMemoryCounters> {
        let mut counters = ProcessMemoryCounters { cb: size_of::<ProcessMemoryCounters>() as u32, ..Default::default() };
        // SAFETY: a valid out-pointer of the declared size; `process` is a live handle or the
        // current-process pseudo handle.
        (unsafe { K32GetProcessMemoryInfo(process, &mut counters, counters.cb) } != 0).then_some(counters)
    }

    /// Peak working set of this process, bytes.
    pub fn own_peak_working_set() -> Option<u64> {
        // SAFETY: the pseudo handle is always valid.
        memory(unsafe { GetCurrentProcess() }).map(|c| c.peak_working_set_size as u64)
    }

    /// Peak working set of a child process, bytes.
    pub fn child_peak_working_set(child: &std::process::Child) -> Option<u64> {
        use std::os::windows::io::AsRawHandle;
        memory(child.as_raw_handle().cast()).map(|c| c.peak_working_set_size as u64)
    }

    /// Milliseconds since the operating system created this process (loader included).
    pub fn own_process_age_ms() -> Option<f64> {
        let (mut created, mut exited, mut kernel, mut user) =
            (Filetime::default(), Filetime::default(), Filetime::default(), Filetime::default());
        let mut now = Filetime::default();
        // SAFETY: valid out-pointers; the pseudo handle is always valid.
        let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        // SAFETY: a valid out-pointer.
        unsafe { GetSystemTimeAsFileTime(&mut now) };
        // FILETIME ticks are 100 ns.
        Some(now.ticks().checked_sub(created.ticks())? as f64 / 10_000.0)
    }

    /// The worker is a console program; without this flag a GUI-subsystem host would flash a
    /// console window every time it spawns one.
    pub fn no_window(cmd: &mut std::process::Command) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn suppress_error_dialogs() {}
    pub fn own_peak_working_set() -> Option<u64> {
        None
    }
    pub fn child_peak_working_set(_: &std::process::Child) -> Option<u64> {
        None
    }
    pub fn own_process_age_ms() -> Option<f64> {
        None
    }
    pub fn no_window(_: &mut std::process::Command) {}
}

pub use imp::*;
