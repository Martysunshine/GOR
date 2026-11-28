//! MuJoCo's message hook.
//!
//! MuJoCo ends the process (`exit(1)`) on an error, and its default handler writes
//! `MUJOCO_LOG.TXT` into the current directory. Installing our own handler *first* means (a) the
//! real message reaches the host before the process goes, and (b) no file is ever written.

use gor_wire::FaultReport;
use mujoco_rs::prelude::*;

use crate::fault::request;

/// The text of a message: `func: subject | body`.
pub fn message_text(message: &MjLogMessage) -> String {
    format!(
        "{}{}{}",
        message.func().map(|f| format!("{f}: ")).unwrap_or_default(),
        message.subject(),
        message
            .body()
            .map(|b| format!(" | {b}"))
            .unwrap_or_default()
    )
}

fn handler(message: &MjLogMessage) {
    let level = message.level();
    let text = message_text(message);
    // Compile timings and the like are noise in the host's "last stderr lines": warnings and
    // errors only, unless GOR_3D_VERBOSE is set.
    if matches!(level, MjtLogLevel::mjLOG_WARNING | MjtLogLevel::mjLOG_ERROR)
        || std::env::var_os("GOR_3D_VERBOSE").is_some()
    {
        eprintln!("[mujoco {level:?}] {text}");
    }
    if level == MjtLogLevel::mjLOG_ERROR {
        // mujoco-rs ends the process with exit code 1 as soon as this handler returns.
        crate::io::send_fatal(&fatal_report(&text));
    }
}

/// The report the host receives when MuJoCo reports an error.
pub fn fatal_report(text: &str) -> FaultReport {
    request::mujoco_error(text)
}

/// Installs the handler. Call at the very start of `main`, before any other thread or MuJoCo use.
pub fn install() {
    // SAFETY: called first thing in `main`: no other thread exists yet and MuJoCo has not been used.
    unsafe { set_log_handler(handler) };
}
