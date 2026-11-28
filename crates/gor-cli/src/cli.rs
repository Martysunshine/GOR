//! The `gor-headless` command line: argument definitions and dispatch.
//!
//! The binary is a one-line call to [`run`]. Tests call it too, with their own
//! writers, so the arguments are parsed by exactly the code a user's shell
//! reaches. Exit codes: `0` success, `1` a check failed or an input was bad
//! (the `error:` line names the file or field and a remedy), `2` a
//! command-line usage error.

use crate::assets::AssetRoot;
use crate::commands::{self, StateFormat};
use crate::commands::compare::CompareFormat;
use crate::commands::replay::ReplayOptions;
use crate::commands::run::RunOptions;
use crate::home;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "gor-headless",
    version,
    about = "GOR headless runner: profiles, revisions, plans, runs, replay, comparison and bundles (no window, no network)"
)]
struct Cli {
    /// Directory holding atlas/ and exercises/ (default: found automatically).
    #[arg(long, global = true, value_name = "DIR")]
    assets: Option<PathBuf>,
    /// The profile directory that holds profiles, revisions, plans and runs
    /// (default: $GOR_HOME, else %APPDATA%\gor, else $XDG_DATA_HOME/gor or ~/.local/share/gor).
    #[arg(long, global = true, value_name = "DIR")]
    profile_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Verify the packs, run Stage 1 twice, then create After storm and run the demonstration pair in a temporary
    /// profile and check parity.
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
    /// Vehicle profiles: immutable versions in the profile directory.
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// Scenario revisions of an exercise.
    Revision {
        #[command(subcommand)]
        action: RevisionAction,
    },
    /// Run plans.
    Plan {
        #[command(subcommand)]
        action: PlanAction,
    },
    /// Run a plan to its end and record it.
    Run(RunArgs),
    /// Re-run an already compiled manifest (the parity path: the exact file a front end ran).
    RunManifest(RunManifestArgs),
    /// Print what a recorded run recorded (nothing is simulated).
    Replay(ReplayArgs),
    /// Compare two recorded runs with the metrics the desktop app uses.
    Compare(CompareArgs),
    /// The golden event trace of the Stage 3 demonstration pair.
    Golden {
        #[command(subcommand)]
        action: GoldenAction,
    },
    /// Portable run bundles (.gorbundle).
    Bundle {
        #[command(subcommand)]
        action: BundleAction,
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

#[derive(Subcommand)]
enum ProfileAction {
    /// List every stored profile version.
    List,
    /// Print one stored version (the newest unless --version).
    Show {
        id: String,
        #[arg(long)]
        version: Option<u32>,
        /// Print only the profile file (no header line), ready to edit and `profile save`.
        #[arg(long)]
        json: bool,
    },
    /// Check a profile file; print every field error and exit 1 if there are any.
    Validate { file: PathBuf },
    /// Copy a profile under a new ID as a new stored version.
    Duplicate {
        id: String,
        new_id: String,
        /// Display name of the copy (default: "<name> (copy)").
        #[arg(long)]
        name: Option<String>,
        /// Outage behaviour of the copy: buffer_observations or pause_until_restored.
        #[arg(long)]
        outage: Option<String>,
    },
    /// Store a profile file as the next immutable version; prints `v<N> <hash12>`.
    Save { file: PathBuf },
    /// Store the shipped profiles (idempotent).
    InstallBuiltin,
}

#[derive(Subcommand)]
enum RevisionAction {
    /// List stored revisions.
    List {
        #[arg(long, default_value = "ridge-road")]
        exercise: String,
    },
    /// Show a revision: its record, migration notices, commands and canonical state hash.
    Show {
        id: String,
        #[arg(long, default_value = "ridge-road")]
        exercise: String,
    },
    /// Added, changed and removed entries (with IDs and route distance) against the parent or baseline.
    Diff {
        id: String,
        #[arg(long, default_value = "ridge-road")]
        exercise: String,
        /// Compare with this revision, or `baseline`, instead of the parent.
        #[arg(long)]
        against: Option<String>,
    },
    /// Build the reference "After storm" revision on the Ridge Road baseline and save it.
    CreateAfterStorm {
        #[arg(long, default_value = "after-storm")]
        id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum VariantArg {
    Baseline,
    AfterStorm,
}

#[derive(Subcommand)]
enum PlanAction {
    /// Write the Stage 3 demonstration plan (rover and drone, outage [200, 420)).
    Demo {
        #[arg(long, value_enum, default_value_t = VariantArg::Baseline)]
        variant: VariantArg,
        /// Write the plan here instead of printing it.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Check a plan against the installed exercise and profiles; print every field error.
    Validate { file: PathBuf },
}

#[derive(Args)]
struct RunArgs {
    /// The plan file (JSON).
    plan: PathBuf,
    /// Run on this stored revision instead of the plan's own.
    #[arg(long)]
    revision: Option<String>,
    /// Write the five record files here instead of the profile directory.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Write nothing; only print the summary.
    #[arg(long)]
    no_store: bool,
    /// Run ID in the profile directory (default: plan id plus manifest hash).
    #[arg(long)]
    run_id: Option<String>,
}

#[derive(Args)]
struct RunManifestArgs {
    /// manifest.json of a run.
    manifest: PathBuf,
    #[arg(long)]
    out: Option<PathBuf>,
    #[arg(long)]
    no_store: bool,
    #[arg(long)]
    run_id: Option<String>,
}

#[derive(Args)]
struct ReplayArgs {
    /// A run folder, or a run ID in the profile directory.
    run: String,
    /// Print the recorded state, and the events, at this tick.
    #[arg(long)]
    tick: Option<u64>,
    /// Print the event list (all of it, or only `--tick`'s).
    #[arg(long)]
    events: bool,
    /// Print the observation list (all of it, or only `--tick`'s).
    #[arg(long)]
    observations: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum CompareFormatArg {
    Text,
    Json,
    Csv,
}

#[derive(Args)]
struct CompareArgs {
    /// The baseline run (folder or run ID).
    baseline: String,
    /// The variant run (folder or run ID).
    variant: String,
    #[arg(long, value_enum, default_value_t = CompareFormatArg::Text)]
    format: CompareFormatArg,
    /// Also print the three demonstration answers.
    #[arg(long)]
    demo_answers: bool,
}

#[derive(Subcommand)]
enum GoldenAction {
    /// Re-run the Stage 3 pair and compare with the committed fixture, byte for byte.
    Check {
        /// The fixture folder (default: fixtures/golden/stage3 beside the assets).
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Regenerate the fixture files (explicit; review the change before committing it).
    Write {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum BundleAction {
    /// Pack one run, or a baseline run and a variant run with their comparison.
    Export {
        /// The baseline run (or the only run): folder or run ID.
        run_a: String,
        /// The variant run, to export a comparison.
        run_b: Option<String>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Validate a bundle and print its evidence (and the three demonstration answers).
    Import {
        file: PathBuf,
        /// Also copy its profiles, revisions and runs into the profile directory.
        #[arg(long)]
        save: bool,
    },
    /// Re-run a bundle; prints Reproduced, NotReproduced or NotAttempted with the reason.
    Rerun { file: PathBuf },
}

/// Parse `args` (including the program name) and run the command, writing to
/// `out` and `err`. Returns the process exit code.
pub fn run<I, T>(args: I, out: &mut dyn Write, err: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => {
            let text = e.render().to_string();
            let code = e.exit_code();
            if e.use_stderr() {
                let _ = write!(err, "{text}");
            } else {
                let _ = write!(out, "{text}");
            }
            return code;
        }
    };

    macro_rules! assets {
        () => {
            match AssetRoot::discover(cli.assets.as_deref()) {
                Ok(a) => a,
                Err(e) => return commands::fail(err, e),
            }
        };
    }
    macro_rules! home {
        () => {
            match home::resolve(cli.profile_dir.as_deref()) {
                Ok(h) => h,
                Err(e) => return commands::fail(err, e),
            }
        };
    }

    match cli.command {
        Command::Smoke => commands::smoke(&assets!(), out, err),
        Command::Pack { action: PackAction::Verify } => commands::pack_verify(&assets!(), out, err),
        Command::State { exercise, tick, format } => {
            let format = match format {
                Format::Text => StateFormat::Text,
                Format::Json => StateFormat::Json,
            };
            commands::state(&assets!(), &exercise, tick, format, out, err)
        }
        Command::Profile { action } => {
            let home = home!();
            match action {
                ProfileAction::List => commands::profile::list(&home, out, err),
                ProfileAction::Show { id, version, json } => {
                    commands::profile::show(&home, &id, version, json, out, err)
                }
                ProfileAction::Validate { file } => commands::profile::validate(&file, out, err),
                ProfileAction::Duplicate { id, new_id, name, outage } => {
                    commands::profile::duplicate(&home, &id, &new_id, name.as_deref(), outage.as_deref(), out, err)
                }
                ProfileAction::Save { file } => commands::profile::save(&home, &file, out, err),
                ProfileAction::InstallBuiltin => commands::profile::install_builtin(&home, out, err),
            }
        }
        Command::Revision { action } => {
            let home = home!();
            match action {
                RevisionAction::List { exercise } => commands::revision::list(&home, &exercise, out, err),
                RevisionAction::Show { id, exercise } => {
                    commands::revision::show(&assets!(), &home, &exercise, &id, out, err)
                }
                RevisionAction::Diff { id, exercise, against } => {
                    commands::revision::diff_cmd(&assets!(), &home, &exercise, &id, against.as_deref(), out, err)
                }
                RevisionAction::CreateAfterStorm { id } => {
                    commands::revision::create_after_storm(&assets!(), &home, Some(&id), out, err)
                }
            }
        }
        Command::Plan { action } => match action {
            PlanAction::Demo { variant, out: out_file } => {
                let key = match variant {
                    VariantArg::Baseline => "baseline",
                    VariantArg::AfterStorm => "after-storm",
                };
                commands::plan::demo(&assets!(), key, out_file.as_deref(), out, err)
            }
            PlanAction::Validate { file } => commands::plan::validate(&assets!(), &home!(), &file, out, err),
        },
        Command::Run(a) => {
            let opts = RunOptions {
                revision: a.revision.as_deref(),
                out_dir: a.out.as_deref(),
                no_store: a.no_store,
                run_id: a.run_id.as_deref(),
            };
            commands::run::run_plan(&assets!(), &home!(), &a.plan, &opts, out, err)
        }
        Command::RunManifest(a) => {
            let opts = RunOptions {
                revision: None,
                out_dir: a.out.as_deref(),
                no_store: a.no_store,
                run_id: a.run_id.as_deref(),
            };
            commands::run::run_manifest(&assets!(), &home!(), &a.manifest, &opts, out, err)
        }
        Command::Replay(a) => {
            let opts = ReplayOptions { tick: a.tick, events: a.events, observations: a.observations };
            commands::replay::replay(&home!(), &a.run, &opts, out, err)
        }
        Command::Compare(a) => {
            let format = match a.format {
                CompareFormatArg::Text => CompareFormat::Text,
                CompareFormatArg::Json => CompareFormat::Json,
                CompareFormatArg::Csv => CompareFormat::Csv,
            };
            commands::compare::compare(&home!(), &a.baseline, &a.variant, format, a.demo_answers, out, err)
        }
        Command::Golden { action } => match action {
            GoldenAction::Check { dir } => commands::golden::check(&assets!(), dir.as_deref(), out, err),
            GoldenAction::Write { dir } => commands::golden::write(&assets!(), dir.as_deref(), out, err),
        },
        Command::Bundle { action } => match action {
            BundleAction::Export { run_a, run_b, out: out_file } => {
                commands::bundle::export(&assets!(), &home!(), &run_a, run_b.as_deref(), &out_file, out, err)
            }
            BundleAction::Import { file, save } => commands::bundle::import(&home!(), &file, save, out, err),
            BundleAction::Rerun { file } => commands::bundle::rerun_cmd(&file, out, err),
        },
    }
}
