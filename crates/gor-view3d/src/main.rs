//! `gor-view3d`: the 3D worker process.
//!
//! ```text
//! gor-view3d              speak gor-wire on stdin/stdout (what the desktop app starts)
//! gor-view3d --self-test  render one frame of a built-in scene and exit (0 = SELF-TEST OK)
//! ```
//!
//! Environment (all optional, for tests and diagnostics):
//! * `GOR_3D_FAULT`  `abort` | `timeout` | `bad-gl` | `abort-late` | `timeout-late`: fault
//!   injection so the app's "3D unavailable" and Retry paths can be exercised. Test hook only.
//! * `GOR_3D_GL_VERSION`  `major.minor`: OpenGL compatibility context version to request.
//!
//! stdout carries protocol messages and nothing else; diagnostics go to stderr. The process
//! creates a hidden window but never shows one (the app starts it with `CREATE_NO_WINDOW`).

use std::process::ExitCode;

use gor_view3d::fault::FaultInjection;
use gor_view3d::{logging, selftest, server};
use gor_wire::fault::EXIT_INIT_FAILED;

fn main() -> ExitCode {
    // First, before any other MuJoCo use or thread: the real message of a MuJoCo error must reach
    // the host before the process ends, and MuJoCo must never write MUJOCO_LOG.TXT.
    logging::install();
    // Defence in depth for the same file: whatever the current directory was, it is not ours to write in.
    let _ = std::env::set_current_dir(std::env::temp_dir());

    let fault = match FaultInjection::from_env() {
        Ok(f) => f,
        Err(message) => {
            eprintln!("gor-view3d: {message}");
            return ExitCode::from(2);
        }
    };

    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => server::serve(fault),
        Some("--self-test") => self_test(fault),
        Some("--help" | "-h") => {
            println!(
                "gor-view3d: the 3D worker. Run with no arguments to speak gor-wire on stdin/stdout, or --self-test."
            );
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("gor-view3d: unknown argument '{other}' (use --self-test)");
            ExitCode::from(2)
        }
    }
}

fn self_test(fault: FaultInjection) -> ExitCode {
    match selftest::run(fault) {
        Ok(lines) => {
            println!("SELF-TEST OK");
            for line in lines {
                println!("  {line}");
            }
            ExitCode::SUCCESS
        }
        Err(report) => {
            println!("SELF-TEST FAILED: {}", report.summary);
            if !report.detail.is_empty() {
                println!("  detail: {}", report.detail);
            }
            if !report.remedy.is_empty() {
                println!("  remedy: {}", report.remedy);
            }
            eprintln!("gor-view3d: {}", report.unavailable_line());
            ExitCode::from(EXIT_INIT_FAILED as u8)
        }
    }
}
