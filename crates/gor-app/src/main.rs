//! gor: the desktop application. See `gor --help`.

use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;

fn main() -> ExitCode {
    let started = Instant::now();
    let cli = gor_app::cli::Cli::parse();
    gor_app::launch::run(cli, started)
}
