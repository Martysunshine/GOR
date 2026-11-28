//! gor-headless: the headless entry point (also the Docker entry point).
//!
//! ```text
//! gor-headless smoke
//! gor-headless pack verify
//! gor-headless state --exercise ridge-road --tick 100 [--format json]
//! gor-headless profile list | show | validate | duplicate | save | install-builtin
//! gor-headless revision list | show | diff | create-after-storm
//! gor-headless plan demo | validate
//! gor-headless run <plan.json>  |  run-manifest <manifest.json>
//! gor-headless replay <run> [--tick N] [--events] [--observations]
//! gor-headless compare <baseline-run> <variant-run> [--format text|json|csv] [--demo-answers]
//! gor-headless golden check | write
//! gor-headless bundle export | import | rerun
//! ```
//!
//! Every command accepts `--assets <dir>` and `--profile-dir <dir>`; without
//! them the bundled assets are found as described in `gor_cli::assets` and the
//! profile directory as described in `gor_cli::home`. No command uses the
//! network. Exit codes: 0 ok, 1 failure (an `error:` line says what and how to
//! fix it), 2 usage.

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let code = gor_cli::cli::run(std::env::args_os(), &mut out, &mut err);
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
