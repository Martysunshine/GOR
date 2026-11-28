//! The worker's side of the pipe: raw stdin / stdout handles and the shared writer.
//!
//! Rust's `Stdout` is line-buffered and scans every write for `\n`, which is wrong for megabytes of
//! pixels, so the process's real stdout handle is wrapped as an unbuffered `File`. Everything the
//! worker says on stdout is a protocol message; diagnostics go to stderr.

use std::fs::File;
use std::io::{self, Write};
use std::mem::ManuallyDrop;
use std::sync::{Mutex, OnceLock};

use gor_wire::{FaultReport, Response};

static OUT: OnceLock<Mutex<ManuallyDrop<File>>> = OnceLock::new();

/// The process's standard input and output as files. Call once, from `main`.
///
/// The output file is registered for [`send`] / [`send_fatal`] / [`with_stdout`]; the input file
/// is returned for the reader thread.
pub fn take_stdio() -> File {
    #[cfg(windows)]
    let (stdin, stdout) = {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        // SAFETY: the handles are the process's standard handles and stay open for its lifetime;
        // the Files are never dropped (ManuallyDrop / leaked into the reader thread).
        unsafe {
            (
                File::from_raw_handle(io::stdin().as_raw_handle()),
                File::from_raw_handle(io::stdout().as_raw_handle()),
            )
        }
    };
    #[cfg(unix)]
    let (stdin, stdout) = {
        use std::os::fd::FromRawFd;
        // SAFETY: fds 0 and 1 are open for the life of the process and never closed here.
        unsafe { (File::from_raw_fd(0), File::from_raw_fd(1)) }
    };
    let _ = OUT.set(Mutex::new(ManuallyDrop::new(stdout)));
    stdin
}

/// Runs `f` with exclusive access to the protocol output.
pub fn with_stdout<T>(f: impl FnOnce(&mut File) -> io::Result<T>) -> io::Result<T> {
    let out = OUT
        .get()
        .ok_or_else(|| io::Error::other("stdout is not initialised"))?;
    let mut guard = out.lock().unwrap_or_else(|p| p.into_inner());
    f(&mut guard)
}

/// Writes one reply.
pub fn send(response: &Response) -> io::Result<()> {
    with_stdout(|out| response.write(out))
}

/// Best-effort last words: used from the MuJoCo error handler, the panic hook and the reader
/// thread, which may run while the main thread holds the writer (then nothing is written).
/// Always mirrors to stderr, so a log has it even when the host cannot be told.
pub fn send_fatal(report: &FaultReport) {
    eprintln!(
        "worker: fatal: {} | {} | {}",
        report.summary, report.detail, report.remedy
    );
    if let Some(out) = OUT.get()
        && let Ok(mut out) = out.try_lock()
    {
        let _ = Response::error(report.clone(), true).write(&mut **out);
        let _ = out.flush();
    }
}
