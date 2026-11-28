//! Running a manifest and reading and writing run records.
//!
//! This is the one path every front end uses: `run`, `run-manifest`, `golden`,
//! `smoke` and the bundle commands all go through [`execute`], so a run made
//! by the CLI is the run any other caller of the engine would make from the
//! same immutable inputs (the parity requirement of brief 03).

use crate::assets::AssetRoot;
use crate::fmt::short;
use crate::worlds::{Opened, open_with_revision};
use gor_core::ids::RunId;
use gor_core::world::{ExerciseRef, World};
use gor_profiles::{ProfileRegistry, builtin_profiles};
use gor_sim::{
    EVENTS_FILE, Engine, MANIFEST_FILE, OBSERVATIONS_FILE, PlanError, RunManifest, RunPlan, RunRecord, STATES_FILE,
    SUMMARY_FILE, SimError,
};
use gor_store::{Store, StoreError};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The five files of a run record, in the order the store writes them.
pub const RUN_FILES: [&str; 5] = [MANIFEST_FILE, EVENTS_FILE, OBSERVATIONS_FILE, STATES_FILE, SUMMARY_FILE];

// ---------------------------------------------------------------------------
// Profiles
// ---------------------------------------------------------------------------

/// A registry holding every profile version `plan` names: from the profile
/// directory first, then from the builtin profiles. A version found in
/// neither is left out, and compiling the plan then reports it by field path.
pub fn registry_for_plan(store: &Store, plan: &RunPlan) -> Result<ProfileRegistry, String> {
    let builtins = builtin_profiles();
    let mut registry = ProfileRegistry::new();
    let mut added = BTreeSet::new();
    for v in &plan.vehicles {
        if !added.insert(v.profile_hash.clone()) {
            continue;
        }
        match store.load_profile_by_hash(&v.profile_hash) {
            Ok(stored) => {
                registry.add(stored.profile);
                continue;
            }
            Err(StoreError::NotFound { .. } | StoreError::InvalidId { .. }) => {}
            Err(e) => return Err(crate::home::store_message(&e)),
        }
        if let Some(p) = builtins.iter().find(|p| p.content_hash() == v.profile_hash) {
            registry.add(p.clone());
        }
    }
    Ok(registry)
}

/// Plan problems as printable lines, each `field: message` plus, where there
/// is something to do, a remedy.
pub fn plan_error_lines(errors: &[PlanError]) -> Vec<String> {
    errors
        .iter()
        .map(|e| {
            let remedy = if e.field.ends_with("profile_hash") && e.message.contains("no profile version") {
                " Remedy: run `gor-headless profile install-builtin`, or `profile save <file>` for the version the plan was made with."
            } else if e.field == "exercise.base_hash" || e.field == "exercise.exercise_id" {
                " Remedy: install the exercise pack the plan was made for (pass --assets), or regenerate the plan with `plan demo`."
            } else {
                ""
            };
            format!("  {}: {}.{remedy}", e.field, e.message.trim_end_matches('.'))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Worlds for plans and manifests
// ---------------------------------------------------------------------------

/// Open the world a plan or manifest says it runs on, refusing when the
/// installed pack is not the one it was made for. `what` names the file for
/// the error message.
pub fn open_world_for(
    assets: &AssetRoot,
    store: &Store,
    exercise: &ExerciseRef,
    what: &str,
    out: &mut dyn Write,
) -> Result<Opened, String> {
    let baseline = crate::worlds::load_baseline(assets, exercise.exercise_id.as_str())?;
    if baseline.exercise.base_hash != exercise.base_hash {
        return Err(format!(
            "{what}: exercise.base_hash: it was made for exercise '{}' base {} but the installed pack has base {} \
             ({}). Remedy: install the pack the file was made for (pass --assets), or regenerate it with `plan demo`",
            exercise.exercise_id,
            short(&exercise.base_hash),
            short(&baseline.exercise.base_hash),
            assets.exercise_dir(exercise.exercise_id.as_str()).display(),
        ));
    }
    let revision = exercise.revision_id.as_ref().map(ToString::to_string);
    open_with_revision(assets, store, exercise.exercise_id.as_str(), revision.as_deref(), out)
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

/// A sim error as one `error:` message.
pub fn engine_error(e: &SimError) -> String {
    match e {
        SimError::WorldMismatch { .. } => format!(
            "{e}. Remedy: open the same revision the run was made on (pass --revision, or --profile-dir for the \
             profile that holds it)"
        ),
        SimError::ModelVersion { .. } => format!("{e}. Remedy: run it with the build that compiled it"),
        _ => e.to_string(),
    }
}

/// Run `manifest` on `world` to its planned end and return the record.
pub fn execute(world: Arc<World>, manifest: RunManifest) -> Result<RunRecord, String> {
    let mut engine = Engine::new(world, manifest).map_err(|e| engine_error(&e))?;
    engine.run_to_end();
    Ok(RunRecord::from_engine(&engine))
}

/// `<plan id>-<first 12 hex of the manifest hash>`, at most 64 characters.
/// The same manifest always gets the same run ID.
pub fn run_id_for(manifest: &RunManifest) -> RunId {
    let hash = manifest.manifest_hash();
    let tail = format!("-{}", short(&hash));
    let plan = manifest.plan.plan_id.as_str();
    let room = gor_core::ids::MAX_ID_LEN - tail.len();
    let head = plan.get(..plan.len().min(room)).unwrap_or(plan).trim_end_matches('.');
    RunId::new(format!("{head}{tail}")).expect("a plan id plus a hex tail is a valid id")
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

/// Write the five record files into `dir`. Existing files with identical
/// bytes are left alone; a file that differs is never overwritten, because a
/// run is evidence.
pub fn write_run_dir(dir: &Path, record: &RunRecord) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create {}: {e}. Remedy: choose a writable --out directory", dir.display()))?;
    let files = record.to_files();
    for (name, bytes) in &files {
        let path = dir.join(name);
        match std::fs::read(&path) {
            Ok(existing) if existing == *bytes => continue,
            Ok(_) => {
                return Err(format!(
                    "{} already exists and differs from this run; a run record is never overwritten. Remedy: choose a \
                     new --out directory",
                    path.display()
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        }
        std::fs::write(&path, bytes)
            .map_err(|e| format!("cannot write {}: {e}. Remedy: check free space and permissions", path.display()))?;
    }
    Ok(())
}

/// Read and validate a run directory (`RunRecord::from_files`). Every
/// problem names the file at fault and says the files were not changed.
pub fn read_run_dir(dir: &Path) -> Result<RunRecord, String> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for name in RUN_FILES {
        let path = dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => {
                files.insert(name.to_string(), bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "run record {} is incomplete: {name} is missing ({}). Remedy: restore the file from a backup or \
                     re-run the plan; nothing was changed",
                    dir.display(),
                    path.display()
                ));
            }
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        }
    }
    let manifest_text = std::str::from_utf8(&files[MANIFEST_FILE])
        .map_err(|e| format!("{} is not UTF-8 text: {e}", dir.join(MANIFEST_FILE).display()))?;
    RunManifest::from_json(manifest_text).map_err(|detail| {
        format!(
            "{} is not a valid run manifest: {detail}. Remedy: restore the file from a backup; it was not modified",
            dir.join(MANIFEST_FILE).display()
        )
    })?;
    RunRecord::from_files(&files).map_err(|detail| {
        format!(
            "run record {} was changed or damaged: {detail}. The five files are checked against each other, so the \
             file named is where the disagreement was found. Remedy: restore the run directory from a backup or \
             re-run the plan; the files were not modified",
            dir.display()
        )
    })
}

/// Names of the run directories under `<home>/runs`, sorted.
pub fn stored_run_ids(home: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(home.join("runs"))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// Load a run named on the command line: a directory that exists, else a run
/// ID in the profile directory. Returns the record and where it was read.
pub fn load_run(home: &Path, arg: &str) -> Result<(RunRecord, PathBuf), String> {
    let as_path = Path::new(arg);
    if as_path.is_dir() {
        return Ok((read_run_dir(as_path)?, as_path.to_path_buf()));
    }
    let id = RunId::new(arg).map_err(|_| {
        format!(
            "'{arg}' is not a run directory (no such folder) and is not a valid run id. Remedy: pass the folder that \
             holds manifest.json, or a run id from {}",
            home.join("runs").display()
        )
    })?;
    let dir = home.join("runs").join(id.as_str());
    if dir.is_dir() {
        return Ok((read_run_dir(&dir)?, dir));
    }
    let known = stored_run_ids(home);
    Err(format!(
        "run '{arg}' was not found as a folder or in the profile directory {} (stored runs: {}). Remedy: pass the run \
         folder, or run `gor-headless run <plan.json>` first",
        home.display(),
        if known.is_empty() { "none".to_string() } else { known.join(", ") }
    ))
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

fn join<T: ToString>(items: &[T]) -> String {
    items.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
}

/// The summary printed after a run and by `replay`: plan, revision, ticks,
/// event count, digest and one block per vehicle.
pub fn print_run_report(record: &RunRecord, run_id: &str, location: &str, out: &mut dyn Write) {
    let m = &record.manifest;
    let s = &record.summary;
    let plan = &m.plan;
    let _ = writeln!(out, "plan         {}  \"{}\"", plan.plan_id, plan.title);
    let _ = writeln!(
        out,
        "exercise     {}  base {}  world state {}",
        plan.exercise.exercise_id,
        short(&plan.exercise.base_hash),
        short(&m.world_hash)
    );
    let _ = writeln!(
        out,
        "revision     {}",
        plan.exercise.revision_id.as_ref().map_or_else(|| "baseline (no revision)".to_string(), ToString::to_string)
    );
    let _ = writeln!(out, "run id       {run_id}  ({location})");
    let _ = writeln!(
        out,
        "ticks        {} of {} planned  (tick {} ms, seed {}, model {})",
        s.final_tick, s.duration_ticks, plan.tick_ms, plan.seed, m.model_version
    );
    let _ = writeln!(
        out,
        "state        {}",
        if s.truncated {
            "stopped early: NOT comparable"
        } else if s.finished {
            "finished: comparable"
        } else {
            "not finished"
        }
    );
    let _ = writeln!(out, "events       {}", s.event_count);
    let _ = writeln!(out, "event digest {}", s.event_digest);
    let _ = writeln!(out, "outage ticks {}", s.outage_ticks);
    for v in &s.vehicles {
        let profile = m.assignment(&v.vehicle_id).map_or_else(
            || "?".to_string(),
            |a| format!("{} {}", a.profile_id, short(&a.profile_hash)),
        );
        let _ = writeln!(out, "vehicle      {}  ({profile})", v.vehicle_id);
        let _ = writeln!(
            out,
            "  observations captured {}  delivered {}  delayed {}  overflow {}  undelivered {}",
            v.captured, v.delivered, v.delayed, v.overflow, v.undelivered
        );
        if v.no_assigned_inspections {
            let _ = writeln!(out, "  stops        no assigned inspections");
        } else {
            let unfinished: Vec<String> = v
                .assigned_stops
                .iter()
                .filter(|s| !v.completed_stops.contains(s))
                .map(ToString::to_string)
                .collect();
            let _ = writeln!(
                out,
                "  stops        completed {}/{} [{}]  unfinished [{}]",
                v.completed_stops.len(),
                v.assigned_stops.len(),
                join(&v.completed_stops),
                unfinished.join(", ")
            );
        }
        match &v.first_blocked {
            Some(b) => {
                let _ = writeln!(out, "  blocked      first blocked at tick {} on segment {}", b.tick, b.segment_id);
            }
            None => {
                let _ = writeln!(out, "  blocked      never blocked");
            }
        }
        if let Some(t) = v.first_exhausted_tick {
            let _ = writeln!(out, "  energy       exhausted at tick {t}");
        }
    }
    let _ = writeln!(out, "{}", gor_core::INDICATIVE_LABEL);
}
