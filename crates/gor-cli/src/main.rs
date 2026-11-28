//! gor-headless: the headless entry point (also the Docker entry point).
//!
//! ```text
//! gor-headless smoke
//! gor-headless pack verify
//! gor-headless state --exercise ridge-road --tick 100 [--format json]
//! ```
//!
//! Every command accepts `--assets <dir>`; without it the bundled assets are
//! found as described in `gor_cli::assets`. No command uses the network.

use clap::{Parser, Subcommand, ValueEnum};
use gor_cli::{AssetRoot, commands};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "gor-headless", version, about = "GOR headless runner (no window, no network)")]
struct Cli {
    /// Directory holding atlas/ and exercises/ (default: found automatically).
    #[arg(long, global = true)]
    assets: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Verify the packs, open Ridge Road, run 100 ticks twice and compare.
    Smoke,
    /// Pack operations.
    Pack {
        #[command(subcommand)]
        action: PackAction,
    },
    /// Print the exercise state after N ticks of the Stage 1 demonstration.
    State {
        #[arg(long, default_value = "ridge-road")]
        exercise: String,
        #[arg(long)]
        tick: u64,
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
}

#[derive(Subcommand)]
enum PackAction {
    /// Check every asset of the atlas and exercise packs (read-only).
    Verify,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let assets = match AssetRoot::discover(cli.assets.as_deref()) {
        Ok(a) => a,
        Err(e) => {
            use std::io::Write;
            let _ = writeln!(err, "error: {e}");
            return ExitCode::from(1);
        }
    };
    let code = match cli.command {
        Command::Smoke => commands::smoke(&assets, &mut out, &mut err),
        Command::Pack { action: PackAction::Verify } => commands::pack_verify(&assets, &mut out, &mut err),
        Command::State { exercise, tick, format } => {
            let format = match format {
                Format::Text => commands::StateFormat::Text,
                Format::Json => commands::StateFormat::Json,
            };
            commands::state(&assets, &exercise, tick, format, &mut out, &mut err)
        }
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
