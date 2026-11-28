//! The handful of Win32 calls the host needs for the measurements and for robust spawning.
//! Raw `extern` declarations keep the host free of any extra dependency.

#![allow(non_snake_case)]

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;

    type Handle = *mut c_void;
    type Hwnd = *mut c_void;

    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;
    const WM_NULL: u32 = 0;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Filetime {
        low: u32,
        high: u32,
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
        fn K32GetProcessMemoryInfo(process: Handle, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(callback: unsafe extern "system" fn(Hwnd, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
        fn IsHungAppWindow(hwnd: Hwnd) -> i32;
        fn GetForegroundWindow() -> Hwnd;
        fn GetClassNameW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
        fn GetWindowTextW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
        fn SendMessageTimeoutW(
            hwnd: Hwnd,
            msg: u32,
            wparam: usize,
            lparam: isize,
            flags: u32,
            timeout_ms: u32,
            result: *mut usize,
        ) -> isize;
    }

    /// Without this a child that cannot find a DLL makes Windows show a modal "The code execution
    /// cannot proceed because mujoco.dll was not found" box and the process lingers until someone
    /// clicks it. Child processes inherit the error mode, so setting it once in the host makes a
    /// broken worker fail fast and silently with an exit code instead.
    pub fn suppress_error_dialogs() {
        // SAFETY: plain process-wide flag.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX) };
    }

    fn cpu_seconds(process: Handle) -> Option<f64> {
        let (mut c, mut e, mut k, mut u) = (Filetime::default(), Filetime::default(), Filetime::default(), Filetime::default());
        // SAFETY: valid out-pointers; the handle is a live process handle or the pseudo handle.
        if unsafe { GetProcessTimes(process, &mut c, &mut e, &mut k, &mut u) } == 0 {
            return None;
        }
        let ticks = |f: Filetime| ((f.high as u64) << 32 | f.low as u64) as f64;
        Some((ticks(k) + ticks(u)) * 1e-7)
    }

    /// Kernel + user CPU seconds consumed so far by this process.
    pub fn own_cpu_seconds() -> Option<f64> {
        // SAFETY: the pseudo handle is always valid.
        cpu_seconds(unsafe { GetCurrentProcess() })
    }

    /// Kernel + user CPU seconds consumed so far by a child process.
    pub fn child_cpu_seconds(child: &std::process::Child) -> Option<f64> {
        use std::os::windows::io::AsRawHandle;
        cpu_seconds(child.as_raw_handle().cast())
    }

    /// (working set, peak working set, private commit) in bytes.
    pub fn child_memory(child: &std::process::Child) -> Option<(u64, u64, u64)> {
        use std::os::windows::io::AsRawHandle;
        let mut counters = ProcessMemoryCounters { cb: size_of::<ProcessMemoryCounters>() as u32, ..Default::default() };
        // SAFETY: valid out-pointer of the declared size.
        if unsafe { K32GetProcessMemoryInfo(child.as_raw_handle().cast(), &mut counters, counters.cb) } == 0 {
            return None;
        }
        Some((counters.working_set_size as u64, counters.peak_working_set_size as u64, counters.pagefile_usage as u64))
    }

    struct Probe {
        pid: u32,
        lines: Vec<String>,
        total: usize,
        visible: usize,
        answering: usize,
        hung: usize,
    }

    unsafe extern "system" fn each(hwnd: Hwnd, lparam: isize) -> i32 {
        // SAFETY: lparam is the &mut Probe passed to EnumWindows below.
        let probe = unsafe { &mut *(lparam as *mut Probe) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid != probe.pid {
            return 1;
        }
        let visible = unsafe { IsWindowVisible(hwnd) } != 0;
        let hung = unsafe { IsHungAppWindow(hwnd) } != 0;
        let mut result = 0usize;
        // WM_NULL does nothing; it only shows whether the window's thread services its queue.
        let answered = unsafe { SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 400, &mut result) } != 0;
        let mut class = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        probe.total += 1;
        probe.visible += visible as usize;
        probe.answering += answered as usize;
        probe.hung += hung as usize;
        probe.lines.push(format!(
            "{:?}: visible={visible} answers_WM_NULL_within_400ms={answered} IsHungAppWindow={hung}",
            String::from_utf16_lossy(&class[..n])
        ));
        1
    }

    /// Who owns the foreground window right now: `(pid, "class 'x' title 'y'")`.
    pub fn foreground() -> (u32, String) {
        // SAFETY: plain queries with valid, correctly sized buffers.
        unsafe {
            let hwnd = GetForegroundWindow();
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let (mut class, mut title) = ([0u16; 128], [0u16; 128]);
            let nc = GetClassNameW(hwnd, class.as_mut_ptr(), 128).max(0) as usize;
            let nt = GetWindowTextW(hwnd, title.as_mut_ptr(), 128).max(0) as usize;
            (pid, format!("class '{}' title '{}'", String::from_utf16_lossy(&class[..nc]), String::from_utf16_lossy(&title[..nt])))
        }
    }

    /// Inspects the top-level windows of another process from the outside.
    pub fn probe_windows(pid: u32) -> serde_json::Value {
        let mut probe = Probe { pid, lines: Vec::new(), total: 0, visible: 0, answering: 0, hung: 0 };
        // SAFETY: the callback only runs during this call and `probe` outlives it.
        unsafe { EnumWindows(each, &mut probe as *mut Probe as isize) };
        let mut foreground_pid = 0u32;
        // SAFETY: plain queries.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut foreground_pid) };
        serde_json::json!({
            "top_level_windows": probe.total,
            "visible": probe.visible,
            "answering_messages": probe.answering,
            "reported_hung": probe.hung,
            "worker_owns_foreground_window": foreground_pid == pid,
            "foreground_pid": foreground_pid,
            "windows": probe.lines,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn suppress_error_dialogs() {}
    pub fn own_cpu_seconds() -> Option<f64> {
        None
    }
    pub fn child_cpu_seconds(_: &std::process::Child) -> Option<f64> {
        None
    }
    pub fn child_memory(_: &std::process::Child) -> Option<(u64, u64, u64)> {
        None
    }
    pub fn foreground() -> (u32, String) {
        (0, String::new())
    }
    pub fn probe_windows(_: u32) -> serde_json::Value {
        serde_json::Value::Null
    }
}

pub use imp::*;
