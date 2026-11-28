//! `run <plan.json>` and `run-manifest <manifest.json>`.
//!
//! `run-manifest` is the parity path: a front end exports the manifest it ran
//! and the CLI re-runs that exact file. Both refuse an input whose exercise or
//! base hash does not match the installed pack, naming the mismatch.

use super::fail;
use super::plan::read_plan;
use crate::assets::AssetRoot;
use crate::fmt::short;
use crate::home::{open_store, store_message};
use crate::runs::{
    execute, open_world_for, plan_error_lines, print_run_report, registry_for_plan, run_id_for, write_run_dir,
};
use gor_core::ids::{RevisionId, RunId};
use gor_sim::{RunManifest, RunRecord};
use gor_store::Store;
use std::io::Write;
use std::path::Path;

/// What to do with the finished run.
#[derive(Clone, Copy, Debug, Default)]
pub struct RunOptions<'a> {
    /// Run on this stored revision instead of the plan's own.
    pub revision: Option<&'a str>,
    /// Write the five files here instead of the profile directory.
    pub out_dir: Option<&'a Path>,
    /// Write nothing; only print.
    pub no_store: bool,
    /// Run ID in the profile directory (default: derived from the manifest).
    pub run_id: Option<&'a str>,
}

fn usage(err: &mut dyn Write, message: &str) -> i32 {
    let _ = writeln!(err, "error: {message}");
    2
}

/// Save (or write, or skip) the record and print the report.
fn finish(store: &Store, record: &RunRecord, opts: &RunOptions<'_>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let run_id: RunId = match opts.run_id {
        Some(text) => match text.parse() {
            Ok(id) => id,
            Err(e) => {
                return fail(
                    err,
                    format!("--run-id '{text}' is not valid: {e}. Remedy: use lowercase letters, digits, '-', '_' or '.'"),
                );
            }
        },
        None => run_id_for(&record.manifest),
    };
    let location = if let Some(dir) = opts.out_dir {
        if let Err(e) = write_run_dir(dir, record) {
            return fail(err, e);
        }
        format!("written to {}", dir.display())
    } else if opts.no_store {
        "not saved (--no-store)".to_string()
    } else {
        match store.save_run(run_id.as_str(), record) {
            Ok(saved) => format!(
                "{} {}",
                if saved.already_stored { "already stored, identical:" } else { "stored in" },
                saved.path.display()
            ),
            Err(e) => return fail(err, store_message(&e)),
        }
    };
    print_run_report(record, run_id.as_str(), &location, out);
    0
}

fn check_options(opts: &RunOptions<'_>, err: &mut dyn Write) -> Option<i32> {
    if opts.no_store && opts.out_dir.is_some() {
        return Some(usage(err, "--no-store and --out cannot be used together. Remedy: use --out to write a folder, or --no-store to write nothing"));
    }
    None
}

/// `run <plan.json> [--revision ID] [--out DIR] [--no-store] [--run-id ID]`
pub fn run_plan(
    assets: &AssetRoot,
    home: &Path,
    plan_file: &Path,
    opts: &RunOptions<'_>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    if let Some(code) = check_options(opts, err) {
        return code;
    }
    let mut plan = match read_plan(plan_file) {
        Ok(p) => p,
        Err(e) => return fail(err, e),
    };
    if let Some(rev) = opts.revision {
        match rev.parse::<RevisionId>() {
            Ok(id) => plan.exercise.revision_id = Some(id),
            Err(e) => return fail(err, format!("--revision '{rev}' is not valid: {e}")),
        }
    }
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let what = plan_file.display().to_string();
    let opened = match open_world_for(assets, &store, &plan.exercise, &what, out) {
        Ok(o) => o,
        Err(e) => return fail(err, e),
    };
    let registry = match registry_for_plan(&store, &plan) {
        Ok(r) => r,
        Err(e) => return fail(err, e),
    };
    let manifest = match RunManifest::compile(&opened.world, &plan, &registry) {
        Ok(m) => m,
        Err(errors) => {
            let _ = writeln!(
                err,
                "error: {what} cannot be run ({} problem{}):",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            );
            for line in plan_error_lines(&errors) {
                let _ = writeln!(err, "{line}");
            }
            return 1;
        }
    };
    let record = match execute(opened.world, manifest) {
        Ok(r) => r,
        Err(e) => return fail(err, e),
    };
    finish(&store, &record, opts, out, err)
}

/// `run-manifest <manifest.json> [--out DIR] [--no-store] [--run-id ID]`
pub fn run_manifest(
    assets: &AssetRoot,
    home: &Path,
    manifest_file: &Path,
    opts: &RunOptions<'_>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    if let Some(code) = check_options(opts, err) {
        return code;
    }
    if opts.revision.is_some() {
        return usage(
            err,
            "--revision cannot be used with run-manifest: a manifest is already tied to its revision. Remedy: edit the plan and use `run`",
        );
    }
    let text = match std::fs::read_to_string(manifest_file) {
        Ok(t) => t,
        Err(e) => {
            return fail(
                err,
                format!(
                    "cannot read {}: {e}. Remedy: pass the manifest.json of a run folder",
                    manifest_file.display()
                ),
            );
        }
    };
    let manifest = match RunManifest::from_json(&text) {
        Ok(m) => m,
        Err(detail) => {
            return fail(
                err,
                format!(
                    "{} is not a valid run manifest: {detail}. Remedy: pass the manifest.json a run wrote; it must not be edited by hand",
                    manifest_file.display()
                ),
            );
        }
    };
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let what = manifest_file.display().to_string();
    let opened = match open_world_for(assets, &store, &manifest.plan.exercise, &what, out) {
        Ok(o) => o,
        Err(e) => return fail(err, e),
    };
    let expected = manifest.world_hash.clone();
    if opened.world.state_hash() != expected {
        return fail(
            err,
            format!(
                "{what}: the installed world (state hash {}) is not the world the manifest was compiled against \
                 (state hash {}). Remedy: open the same revision the run was made on (--profile-dir for the profile \
                 that holds it) and the same exercise pack (--assets)",
                short(&opened.world.state_hash()),
                short(&expected)
            ),
        );
    }
    let record = match execute(opened.world, manifest) {
        Ok(r) => r,
        Err(e) => return fail(err, format!("{what}: {e}")),
    };
    finish(&store, &record, opts, out, err)
}
