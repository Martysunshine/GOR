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

/// Output format of `state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateFormat {
    Text,
    Json,
}

fn fail(err: &mut dyn Write, message: impl std::fmt::Display) -> i32 {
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

fn open_world(assets: &AssetRoot, exercise: &str) -> Result<Arc<gor_core::world::World>, String> {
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
    let _ = writeln!(out, "SMOKE OK");
    0
}

/// Whether `path` is a readable directory (used for friendly `--assets` errors).
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}
