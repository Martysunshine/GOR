//! The few raw OpenGL / Win32 calls the worker needs that the MuJoCo wrapper does not expose.
//! `opengl32.dll` is already loaded by MuJoCo; the GL 1.1 entry points below are exported by it
//! directly and act on whichever context is current on the calling thread.

#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::ffi::{CStr, c_void};

pub const GL_VENDOR: u32 = 0x1F00;
pub const GL_RENDERER: u32 = 0x1F01;
pub const GL_VERSION: u32 = 0x1F02;
pub const GL_SHADING_LANGUAGE_VERSION: u32 = 0x8B8C;
pub const GL_CONTEXT_PROFILE_MASK: u32 = 0x9126;
pub const GL_CONTEXT_FLAGS: u32 = 0x821E;
pub const GL_MAX_RENDERBUFFER_SIZE: u32 = 0x84E8;
pub const GL_MAX_SAMPLES: u32 = 0x8D57;
pub const GL_MAX_TEXTURE_SIZE: u32 = 0x0D33;

#[cfg(windows)]
#[link(name = "opengl32")]
unsafe extern "system" {
    fn glGetString(name: u32) -> *const u8;
    fn glGetIntegerv(pname: u32, data: *mut i32);
    fn glGetError() -> u32;
    pub fn glFinish();
}

#[cfg(not(windows))]
pub unsafe fn glFinish() {}

/// `glGetString` as an owned string. A GL context must be current on this thread.
pub fn gl_string(name: u32) -> String {
    #[cfg(windows)]
    {
        // SAFETY: the caller guarantees a current context; the returned pointer is a static,
        // NUL-terminated string owned by the driver (or null on error).
        let p = unsafe { glGetString(name) };
        if p.is_null() {
            return String::new();
        }
        // SAFETY: see above: a non-null, NUL-terminated static string.
        unsafe { CStr::from_ptr(p.cast()) }
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(not(windows))]
    {
        let _ = (name, CStr::from_bytes_with_nul(b"\0"));
        String::new()
    }
}

/// `glGetIntegerv` for a single integer, `None` when the driver rejects the enum.
pub fn gl_integer(pname: u32) -> Option<i32> {
    #[cfg(windows)]
    {
        let mut v = i32::MIN;
        // SAFETY: a context is current and `v` is a valid out-pointer for a single integer.
        unsafe {
            while glGetError() != 0 {}
            glGetIntegerv(pname, &mut v);
            if glGetError() != 0 || v == i32::MIN {
                return None;
            }
        }
        Some(v)
    }
    #[cfg(not(windows))]
    {
        let _ = pname;
        None
    }
}

/// Blocks until the GPU has executed everything issued so far (used only to separate render time
/// from read-back time in the measurements).
pub fn gl_finish() {
    // SAFETY: a context is current on this thread.
    unsafe { glFinish() }
}

pub fn gl_profile_string() -> String {
    match gl_integer(GL_CONTEXT_PROFILE_MASK) {
        Some(mask) => {
            let name = match mask {
                1 => "core",
                2 => "compatibility",
                0 => "none (pre-3.2 context)",
                _ => "unknown",
            };
            let flags = gl_integer(GL_CONTEXT_FLAGS).unwrap_or(0);
            format!("{name} (profile mask 0x{mask:x}, context flags 0x{flags:x})")
        }
        None => "unavailable (GL < 3.2)".into(),
    }
}

/// Describes the top-level windows this process owns: used to prove the hidden GL window is
/// neither visible nor the foreground window.
pub fn describe_own_windows() -> String {
    #[cfg(windows)]
    {
        win::describe_own_windows()
    }
    #[cfg(not(windows))]
    {
        String::from("n/a")
    }
}

#[cfg(windows)]
mod win {
    use super::c_void;

    type Hwnd = *mut c_void;
    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    const WS_VISIBLE: isize = 0x1000_0000;
    const WS_EX_TOOLWINDOW: isize = 0x80;
    const WS_EX_APPWINDOW: isize = 0x40000;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            callback: unsafe extern "system" fn(Hwnd, isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
        fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
        fn GetForegroundWindow() -> Hwnd;
        fn GetClassNameW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
        fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    }

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    struct Found {
        pid: u32,
        lines: Vec<String>,
        visible: usize,
        /// Visible, with an area and not a tool window: something a user could see. winit keeps a
        /// small fully transparent tool window ("Winit Thread Event Target") for its message loop;
        /// it is flagged visible but has no taskbar button and draws nothing.
        shown: usize,
    }

    unsafe extern "system" fn each(hwnd: Hwnd, lparam: isize) -> i32 {
        // SAFETY: lparam is the &mut Found passed to EnumWindows below, valid for the whole call.
        let found = unsafe { &mut *(lparam as *mut Found) };
        let mut pid = 0u32;
        // SAFETY: plain queries on a window handle EnumWindows just gave us; out-pointers are locals.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == found.pid {
            let visible = unsafe { IsWindowVisible(hwnd) } != 0;
            let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
            let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
            let mut class = [0u16; 128];
            let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0)
                as usize;
            let mut rect = Rect::default();
            // SAFETY: `rect` is a valid out-pointer for a RECT.
            unsafe { GetWindowRect(hwnd, &mut rect) };
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            found.visible += visible as usize;
            found.shown += (visible && w > 0 && h > 0 && ex & WS_EX_TOOLWINDOW == 0) as usize;
            found.lines.push(format!(
                "class={:?} size={w}x{h} visible={} ws_visible={} toolwindow={} appwindow={}",
                String::from_utf16_lossy(&class[..n]),
                visible,
                style & WS_VISIBLE != 0,
                ex & WS_EX_TOOLWINDOW != 0,
                ex & WS_EX_APPWINDOW != 0,
            ));
        }
        1
    }

    pub fn describe_own_windows() -> String {
        let mut found = Found {
            pid: std::process::id(),
            lines: Vec::new(),
            visible: 0,
            shown: 0,
        };
        // SAFETY: the callback only runs during this call and `found` outlives it.
        unsafe { EnumWindows(each, &mut found as *mut Found as isize) };
        let mut fg_pid = 0u32;
        // SAFETY: plain queries; a null foreground window leaves fg_pid at 0.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut fg_pid) };
        format!(
            "top_level_windows={} visible={} shown={} foreground_window_is_worker={} [{}]",
            found.lines.len(),
            found.visible,
            found.shown,
            fg_pid == found.pid,
            found.lines.join("; ")
        )
    }
}
