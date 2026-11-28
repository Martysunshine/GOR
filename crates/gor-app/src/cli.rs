//! Command-line flags of `gor`.

use std::path::PathBuf;

use clap::Parser;

/// GOR: the desktop application. Runs offline; nothing here uses the network.
#[derive(Parser, Debug, Clone, Default)]
#[command(name = "gor", version, about, long_about = None)]
pub struct Cli {
    /// Directory holding `atlas/` and `exercises/` (default: found automatically).
    #[arg(long, value_name = "DIR")]
    pub assets: Option<PathBuf>,

    /// Where per-user files go (default: the per-user data folder).
    #[arg(long, value_name = "DIR")]
    pub profile_dir: Option<PathBuf>,

    /// 2D only: never start the 3D worker.
    #[arg(long)]
    pub no_3d: bool,

    /// Run a self-test script (see crates/gor-app/SELFTEST.md). Exit code 0 only if every
    /// `expect-*` passed.
    #[arg(long, value_name = "FILE")]
    pub ui_script: Option<PathBuf>,

    /// Where `capture` and `dump-state` write their files (default: `captures` in the profile folder).
    #[arg(long, value_name = "DIR")]
    pub capture_dir: Option<PathBuf>,

    /// Close the window after this many seconds (a script that has not finished counts as failed).
    #[arg(long, value_name = "SECONDS")]
    pub auto_exit_secs: Option<f64>,

    /// Run the 3D worker's self-test, print OK or the fault, and exit.
    #[arg(long)]
    pub probe_3d: bool,

    /// Run the built-in performance script and write `perf.json`.
    #[arg(long)]
    pub perf_script: bool,

    /// Write the performance record here when the window closes.
    #[arg(long, value_name = "FILE")]
    pub perf_out: Option<PathBuf>,

    /// The 3D worker program (default: beside this program, or in a sibling build folder).
    #[arg(long, value_name = "FILE")]
    pub worker: Option<PathBuf>,

    /// The `gor-area` map tool (default: beside this program, `GOR_AREA_EXE`, or a sibling build folder).
    #[arg(long, value_name = "FILE")]
    pub area_tool: Option<PathBuf>,
}
