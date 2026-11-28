//! Human-readable failure reports, shared by the worker (which sends them in `Error` messages)
//! and the host (which builds them when the worker dies or stops answering).
//!
//! A report has three parts so the UI can show a short sentence and keep the raw detail one click
//! away: `summary` (one plain sentence, what the user sees after "3D unavailable:"), `detail`
//! (the raw text: MuJoCo's message, an exit code, the last stderr lines) and `remedy` (what to do).

use std::fmt;

/// Worker exit code: initialisation failed (no usable OpenGL, scene library missing...). The
/// worker answers the host's `Hello` with a fatal `Error` before it exits with this code.
pub const EXIT_INIT_FAILED: i32 = 3;
/// Worker exit code: a request could not be decoded (protocol desync or version skew).
pub const EXIT_PROTOCOL: i32 = 4;
/// Worker exit code: the worker could not write to its stdout (the host is gone).
pub const EXIT_STDOUT: i32 = 5;
/// Worker exit code: MuJoCo reported an error (its handler ends the process with code 1).
pub const EXIT_MUJOCO_ERROR: i32 = 1;
/// Worker exit code: a Rust panic (the worker's panic hook exits with the usual 101).
pub const EXIT_PANIC: i32 = 101;

/// Windows `STATUS_DLL_NOT_FOUND`: a library the executable imports is missing (`mujoco.dll`).
pub const STATUS_DLL_NOT_FOUND: u32 = 0xC000_0135;
/// Windows `STATUS_FAIL_FAST_EXCEPTION`: what `std::process::abort` and a C `abort()` produce.
pub const STATUS_FAIL_FAST: u32 = 0xC000_0409;
/// Windows `STATUS_ACCESS_VIOLATION`.
pub const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
/// Windows `STATUS_STACK_OVERFLOW`.
pub const STATUS_STACK_OVERFLOW: u32 = 0xC000_00FD;
/// Windows `STATUS_ENTRYPOINT_NOT_FOUND`: a library is present but is the wrong version.
pub const STATUS_ENTRYPOINT_NOT_FOUND: u32 = 0xC000_0139;

/// What went wrong, in three layers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FaultReport {
    /// One plain sentence without a trailing full stop requirement ("The 3D worker could not start").
    pub summary: String,
    /// Raw detail kept for the log and the "show details" view. May be empty.
    pub detail: String,
    /// What the user can do about it ("Reinstall, or keep using the 2D view"). May be empty.
    pub remedy: String,
}

impl FaultReport {
    pub fn new(
        summary: impl Into<String>,
        detail: impl Into<String>,
        remedy: impl Into<String>,
    ) -> Self {
        Self {
            summary: summary.into(),
            detail: detail.into(),
            remedy: remedy.into(),
        }
    }

    /// The one-line text for a status area: `3D unavailable: <summary>`.
    pub fn unavailable_line(&self) -> String {
        format!("3D unavailable: {}", self.summary)
    }

    /// The worker answered, but not in the protocol (stray output, wrong version, garbage).
    pub fn protocol(detail: impl Into<String>) -> Self {
        Self::new(
            "The 3D worker sent something the app could not understand",
            detail,
            "Retry; if it keeps happening, reinstall, or keep using the 2D view",
        )
    }

    /// The worker did not answer within the host's deadline.
    pub fn not_responding(what: &str, seconds: f64) -> Self {
        Self::new(
            "The 3D worker stopped responding",
            format!("no reply to {what} within {seconds:.1} s; the worker was stopped"),
            "Retry, or keep using the 2D view",
        )
    }

    /// The worker could not be started at all (the executable is missing or not runnable).
    pub fn cannot_spawn(detail: impl Into<String>) -> Self {
        Self::new(
            "The 3D worker could not start",
            detail,
            "Reinstall, or keep using the 2D view",
        )
    }

    /// Maps how a worker process ended to a report. `code` is `ExitStatus::code()` (`None` when the
    /// process was ended by a signal); `stderr_tail` is the last lines the worker wrote to stderr.
    ///
    /// Windows NTSTATUS codes arrive as negative `i32`; they are compared as `u32`.
    pub fn from_exit(code: Option<i32>, stderr_tail: &str) -> Self {
        let tail = stderr_tail.trim();
        let with_tail = |head: String| {
            if tail.is_empty() {
                head
            } else {
                format!("{head}\n{tail}")
            }
        };
        let Some(code) = code else {
            return Self::new(
                "The 3D worker was ended by the system",
                with_tail("the process was terminated by a signal".to_owned()),
                "Retry, or keep using the 2D view",
            );
        };
        let status = code as u32;
        match status {
            STATUS_DLL_NOT_FOUND => Self::new(
                "The 3D worker could not start",
                with_tail(format!(
                    "exit code 0x{status:08X}: a required library (mujoco.dll) was not found next to the worker"
                )),
                "Reinstall, or keep using the 2D view",
            ),
            STATUS_ENTRYPOINT_NOT_FOUND => Self::new(
                "The 3D worker could not start",
                with_tail(format!(
                    "exit code 0x{status:08X}: a required library is the wrong version"
                )),
                "Reinstall, or keep using the 2D view",
            ),
            STATUS_FAIL_FAST => Self::new(
                "The 3D worker stopped unexpectedly",
                with_tail(format!(
                    "exit code 0x{status:08X}: the worker aborted (graphics driver or library fault)"
                )),
                "Retry, update the graphics driver, or keep using the 2D view",
            ),
            STATUS_ACCESS_VIOLATION | STATUS_STACK_OVERFLOW => Self::new(
                "The 3D worker crashed",
                with_tail(format!("exit code 0x{status:08X}")),
                "Retry, update the graphics driver, or keep using the 2D view",
            ),
            _ if code == EXIT_INIT_FAILED => Self::new(
                "The 3D view could not start on this computer",
                with_tail(format!(
                    "exit code {code}: initialisation failed (see the worker's last message)"
                )),
                "Update the graphics driver, or keep using the 2D view",
            ),
            _ if code == EXIT_MUJOCO_ERROR => Self::new(
                "The 3D engine reported an error and stopped",
                with_tail(format!("exit code {code}: MuJoCo ended the process")),
                "Retry, or keep using the 2D view",
            ),
            _ if code == EXIT_PROTOCOL || code == EXIT_STDOUT => Self::new(
                "The 3D worker lost contact with the app",
                with_tail(format!("exit code {code}")),
                "Retry, or keep using the 2D view",
            ),
            _ if code == EXIT_PANIC => Self::new(
                "The 3D worker hit an internal error",
                with_tail(format!("exit code {code}: the worker panicked")),
                "Retry; if it keeps happening, report it and keep using the 2D view",
            ),
            0 => Self::new(
                "The 3D worker closed unexpectedly",
                with_tail("exit code 0".to_owned()),
                "Retry, or keep using the 2D view",
            ),
            _ => Self::new(
                "The 3D worker stopped unexpectedly",
                with_tail(format!("exit code {code} (0x{status:08X})")),
                "Retry, or keep using the 2D view",
            ),
        }
    }
}

impl fmt::Display for FaultReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.summary)?;
        if !self.detail.is_empty() {
            write!(f, " ({})", self.detail.lines().next().unwrap_or(""))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_status_codes_are_compared_as_unsigned() {
        let r = FaultReport::from_exit(Some(0xC000_0135u32 as i32), "");
        assert_eq!(r.summary, "The 3D worker could not start");
        assert!(r.detail.contains("mujoco.dll"));
        assert!(r.remedy.contains("Reinstall"));

        let r = FaultReport::from_exit(Some(0xC000_0409u32 as i32), "worker: abort requested");
        assert_eq!(r.summary, "The 3D worker stopped unexpectedly");
        assert!(r.detail.contains("0xC0000409") && r.detail.contains("abort requested"));
    }

    #[test]
    fn worker_exit_codes_have_their_own_sentences() {
        assert!(
            FaultReport::from_exit(Some(EXIT_INIT_FAILED), "")
                .summary
                .contains("could not start")
        );
        assert!(
            FaultReport::from_exit(Some(EXIT_MUJOCO_ERROR), "")
                .summary
                .contains("engine")
        );
        assert!(
            FaultReport::from_exit(Some(EXIT_PANIC), "")
                .summary
                .contains("internal error")
        );
        assert!(
            FaultReport::from_exit(Some(0), "")
                .summary
                .contains("closed unexpectedly")
        );
        assert!(
            FaultReport::from_exit(None, "")
                .summary
                .contains("ended by the system")
        );
        let other = FaultReport::from_exit(Some(77), "x");
        assert!(other.detail.starts_with("exit code 77") && other.detail.ends_with('x'));
    }

    #[test]
    fn unavailable_line_uses_the_summary_only() {
        let r = FaultReport::new("The 3D worker could not start", "raw detail", "Reinstall");
        assert_eq!(
            r.unavailable_line(),
            "3D unavailable: The 3D worker could not start"
        );
        assert_eq!(r.to_string(), "The 3D worker could not start (raw detail)");
        assert!(
            FaultReport::not_responding("Render", 3.0)
                .detail
                .contains("Render")
        );
        assert!(FaultReport::protocol("desync").remedy.contains("Retry"));
        assert!(
            FaultReport::cannot_spawn("not found")
                .summary
                .contains("could not start")
        );
    }
}
