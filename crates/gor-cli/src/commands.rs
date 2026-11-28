//! The headless commands. Each returns a process exit code and writes
//! results to the given writers, so tests can run them in-process.
//!
//! Exit codes: `0` success; `1` a check failed or an input was bad (the
//! message on `err` says which asset or field and what to do); `2` is reserved
//! for command-line usage errors raised by `clap`.

use crate::assets::AssetRoot;
use crate::demo;
use gor_atlas::AtlasPack;
use gor_core::canon::to_canonical_string;
use gor_core::ids::ExerciseId;
use gor_exercise::{ExercisePack, list_exercises};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

pub mod bundle;
pub mod compare;
pub mod golden;
pub mod plan;
pub mod profile;
pub mod replay;
pub mod revision;
pub mod run;

/// Output format of `state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateFormat {
    Text,
    Json,
}

pub(crate) fn fail(err: &mut dyn Write, message: impl std::fmt::Display) -> i32 {
    let _ = writeln!(err, "error: {message}");
    1
}

/// `gor-headless pack verify`: verify the atlas pack and every exercise pack.
/// Read-only: the installed packs are never modified.
pub fn pack_verify(assets: &AssetRoot, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let mut failures = 0;

    match AtlasPack::open(&assets.atlas_dir()) {
        Ok(atlas) => {
            let m = atlas.manifest();
            let _ = writeln!(out, "atlas     {} {}  OK  ({})", m.pack_id, m.pack_version, m.content_hash);
        }
        Err(e) => {
            failures += 1;
            let _ = writeln!(err, "atlas     FAILED  {e}");
        }
    }

    let listings = list_exercises(&assets.exercises_dir());
    if listings.is_empty() {
        failures += 1;
        let _ = writeln!(err, "exercises FAILED  no exercise packs found in {}", assets.exercises_dir().display());
    }
    for listing in listings {
        match listing {
            Ok(l) => match ExercisePack::open(&l.root).and_then(|p| p.verify().map(|()| p)) {
                Ok(_) => {
                    let _ = writeln!(out, "exercise  {} \"{}\"  OK  ({})", l.exercise_id, l.title, l.content_hash);
                }
                Err(e) => {
                    failures += 1;
                    let _ = writeln!(err, "exercise  {}  FAILED  {e}", l.exercise_id);
                }
            },
            Err(e) => {
                failures += 1;
                let _ = writeln!(err, "exercise  FAILED  {e}");
            }
        }
    }

    if failures == 0 {
        let _ = writeln!(out, "pack verify: OK");
        0
    } else {
        let _ = writeln!(err, "pack verify: {failures} problem(s)");
        1
    }
}

pub(crate) fn open_world(assets: &AssetRoot, exercise: &str) -> Result<Arc<gor_core::world::World>, String> {
    let id = ExerciseId::new(exercise).map_err(|e| e.to_string())?;
    let pack = ExercisePack::open(&assets.exercise_dir(id.as_str())).map_err(|e| e.to_string())?;
    let world = pack.load_world().map_err(|e| e.to_string())?;
    Ok(Arc::new(world))
}

/// `gor-headless state`: run the Stage 1 demonstration to `tick` and print the
/// exercise state at that tick. This is the headless side of the
/// "same position in 2D, 3D and the headless runner" milestone.
pub fn state(
    assets: &AssetRoot,
    exercise: &str,
    tick: u64,
    format: StateFormat,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let world = match open_world(assets, exercise) {
        Ok(w) => w,
        Err(e) => return fail(err, e),
    };
    let mut engine = match demo::stage1_engine(world) {
        Ok(e) => e,
        Err(e) => return fail(err, e),
    };
    if tick > engine.manifest().plan.duration_ticks {
        return fail(err, format!("tick {tick} is beyond the planned duration of {} ticks", engine.manifest().plan.duration_ticks));
    }
    while engine.tick() < tick {
        if let Err(e) = engine.advance() {
            return fail(err, e);
        }
    }
    let snap = engine.snapshot();
    match format {
        StateFormat::Json => match to_canonical_string(snap) {
            Ok(json) => {
                let _ = writeln!(out, "{json}");
            }
            Err(e) => return fail(err, e),
        },
        StateFormat::Text => {
            let _ = writeln!(out, "exercise {}  tick {}  snapshot_digest {}", snap.exercise.exercise_id, snap.tick, snap.digest());
            for v in &snap.vehicles {
                let _ = writeln!(
                    out,
                    "vehicle {}  mode {}  progress_um {}  x_mm {}  y_mm {}  z_mm {}  energy_uj {}",
                    v.id,
                    v.mode.key(),
                    v.progress_um,
                    v.pos.x_mm,
                    v.pos.y_mm,
                    v.pos.z_mm,
                    v.energy_uj
                );
            }
        }
    }
    0
}

/// `gor-headless smoke`: the quickest end-to-end proof that the install works.
/// Verifies the packs, opens Ridge Road, runs the demonstration for 100 ticks
/// and checks the run is repeatable (two runs, identical digests).
pub fn smoke(assets: &AssetRoot, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let code = pack_verify(assets, out, err);
    if code != 0 {
        return code;
    }
    let run = |ticks: u64| -> Result<(String, String), String> {
        let world = open_world(assets, "ridge-road")?;
        let mut engine = demo::stage1_engine(world).map_err(|e| e.to_string())?;
        while engine.tick() < ticks {
            engine.advance().map_err(|e| e.to_string())?;
        }
        Ok((engine.snapshot().digest(), engine.events().digest()))
    };
    let (a, b) = match (run(100), run(100)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return fail(err, e),
    };
    if a != b {
        return fail(err, "two identical runs gave different results (determinism broken)");
    }
    let _ = writeln!(out, "run       ridge-road 100 ticks  snapshot {}  events {}", a.0, a.1);
    let code = stage3_smoke(assets, out, err);
    if code != 0 {
        return code;
    }
    let _ = writeln!(out, "SMOKE OK");
    0
}

/// The Stage 3 half of `smoke`, in a temporary profile directory that is
/// deleted afterwards: create After storm, run the demonstration pair, and
/// check parity three ways (a plain run, a controller driven with random
/// pauses, and `run-manifest` on the manifest file).
fn stage3_smoke(assets: &AssetRoot, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    use crate::demo::{Stage3Variant, builtin_registry, stage3_manifest};
    use crate::parity::{SplitMix64, drive_with_pauses};
    use crate::runs::execute;
    use crate::scratch::ScratchDir;
    use crate::worlds::open_with_revision;
    use gor_sim::{Engine, RunController, RunRecord};

    let scratch = match ScratchDir::new("gor-smoke") {
        Ok(s) => s,
        Err(e) => return fail(err, format!("cannot make a temporary profile directory: {e}. Remedy: free space in the temp folder")),
    };
    let home = scratch.path();
    let mut sink = Vec::new();
    let code = revision::create_after_storm(assets, home, None, &mut sink, err);
    if code != 0 {
        return code;
    }
    let store = match crate::home::open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let registry = builtin_registry();
    let mut records: Vec<RunRecord> = Vec::new();
    for variant in Stage3Variant::ALL {
        let opened = match open_with_revision(assets, &store, "ridge-road", variant.revision_id(), &mut sink) {
            Ok(o) => o,
            Err(e) => return fail(err, e),
        };
        let manifest = match stage3_manifest(&opened.world, &registry, variant) {
            Ok(m) => m,
            Err(e) => return fail(err, e),
        };
        let record = match execute(opened.world.clone(), manifest.clone()) {
            Ok(r) => r,
            Err(e) => return fail(err, e),
        };

        // Driven like a session: random pauses, single steps and frames.
        let engine = match Engine::new(opened.world.clone(), manifest.clone()) {
            Ok(e) => e,
            Err(e) => return fail(err, e),
        };
        let mut controller = RunController::new(engine);
        let mut rng = SplitMix64::new(0x474F_525F_534D_4F4B);
        if let Err(e) = drive_with_pauses(&mut controller, &mut rng, 1) {
            return fail(err, e);
        }
        let driven = RunRecord::from_engine(controller.engine());
        if driven != record {
            return fail(err, format!("parity broken: the paused and stepped {} run differs from the plain run", variant.key()));
        }

        // The exact manifest file, through the command.
        let manifest_path = home.join(format!("{}.manifest.json", variant.key()));
        if let Err(e) = std::fs::write(&manifest_path, manifest.to_json_pretty()) {
            return fail(err, format!("cannot write {}: {e}", manifest_path.display()));
        }
        let mut printed = Vec::new();
        let opts = run::RunOptions { no_store: true, ..run::RunOptions::default() };
        let code = run::run_manifest(assets, home, &manifest_path, &opts, &mut printed, err);
        if code != 0 {
            return code;
        }
        if !String::from_utf8_lossy(&printed).contains(&record.summary.event_digest) {
            return fail(err, format!("parity broken: run-manifest of the {} manifest printed a different event digest", variant.key()));
        }
        let rover = record.summary.vehicles.iter().find(|v| v.vehicle_id.as_str() == crate::demo::STAGE3_ROVER_ID);
        let blocked = rover.and_then(|v| v.first_blocked.as_ref());
        let _ = writeln!(
            out,
            "stage3    {:<11} {} events  digest {}  rover {}  parity OK (plain, paused and stepped, run-manifest)",
            variant.key(),
            record.summary.event_count,
            crate::fmt::short(&record.summary.event_digest),
            blocked.map_or_else(|| "not blocked".to_string(), |b| format!("blocked at tick {} on {}", b.tick, b.segment_id))
        );
        records.push(record);
    }
    let [baseline, after] = records.as_slice() else {
        return fail(err, "internal: the demonstration pair is incomplete");
    };
    let comparison = gor_analysis::Comparison::new(baseline, after);
    if comparison.recorded_causes().next().is_none() {
        return fail(err, "After storm shows no recorded cause for the missed inspections (expected the seg-041 closure)");
    }
    let _ = writeln!(out, "stage3    compare: {} missed inspection(s), each traced to a recorded event", comparison.missed_stops.len());
    0
}

/// Whether `path` is a readable directory (used for friendly `--assets` errors).
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}
