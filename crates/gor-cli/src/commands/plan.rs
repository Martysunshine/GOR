//! `plan demo` and `plan validate`.

use super::fail;
use crate::assets::AssetRoot;
use crate::demo::{Stage3Variant, builtin_registry, stage3_plan};
use crate::home::open_store;
use crate::runs::{open_world_for, plan_error_lines, registry_for_plan};
use crate::worlds::load_baseline;
use gor_exercise::ridge_road;
use gor_sim::{RunManifest, RunPlan};
use std::io::Write;
use std::path::Path;

/// The pretty JSON of a plan, ending in a newline (the plan file format).
pub fn plan_json(plan: &RunPlan) -> String {
    let mut text = serde_json::to_string_pretty(plan).expect("a plan is plain data and always serialises");
    text.push('\n');
    text
}

/// Read a plan file. Errors name the file and the position in it.
pub fn read_plan(file: &Path) -> Result<RunPlan, String> {
    let text = std::fs::read_to_string(file).map_err(|e| {
        format!(
            "cannot read {}: {e}. Remedy: check the path; `gor-headless plan demo --out plan.json` writes a valid plan",
            file.display()
        )
    })?;
    serde_json::from_str::<RunPlan>(&text).map_err(|e| {
        format!(
            "{} is not a valid run plan: {e}. Remedy: compare it with the output of `gor-headless plan demo`; \
             unknown properties are refused rather than ignored",
            file.display()
        )
    })
}

/// `plan demo [--variant baseline|after-storm] [--out plan.json]`
pub fn demo(assets: &AssetRoot, variant: &str, out_file: Option<&Path>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let Some(variant) = Stage3Variant::from_key(variant) else {
        return fail(err, format!("--variant '{variant}' is not known. Remedy: use baseline or after-storm"));
    };
    let world = match load_baseline(assets, ridge_road::EXERCISE_ID) {
        Ok(w) => w,
        Err(e) => return fail(err, e),
    };
    let plan = match stage3_plan(&world, &builtin_registry(), variant) {
        Ok(p) => p,
        Err(e) => return fail(err, e),
    };
    let text = plan_json(&plan);
    match out_file {
        None => {
            let _ = write!(out, "{text}");
            0
        }
        Some(path) => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                return fail(err, format!("cannot create {}: {e}. Remedy: choose a writable --out path", parent.display()));
            }
            match std::fs::write(path, text) {
                Ok(()) => {
                    let _ = writeln!(out, "wrote {}  plan {}  ({})", path.display(), plan.plan_id, variant.key());
                    0
                }
                Err(e) => fail(err, format!("cannot write {}: {e}. Remedy: choose a writable --out path", path.display())),
            }
        }
    }
}

/// `plan validate <plan.json>`: every problem, by field path.
pub fn validate(assets: &AssetRoot, home: &Path, file: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let plan = match read_plan(file) {
        Ok(p) => p,
        Err(e) => return fail(err, e),
    };
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let what = file.display().to_string();
    let opened = match open_world_for(assets, &store, &plan.exercise, &what, out) {
        Ok(o) => o,
        Err(e) => return fail(err, e),
    };
    let registry = match registry_for_plan(&store, &plan) {
        Ok(r) => r,
        Err(e) => return fail(err, e),
    };
    match RunManifest::compile(&opened.world, &plan, &registry) {
        Ok(manifest) => {
            let _ = writeln!(
                out,
                "OK  plan {}  {} vehicle{}  {} ticks of {} ms  {} event{}  compiles against {} ({})",
                plan.plan_id,
                plan.vehicles.len(),
                if plan.vehicles.len() == 1 { "" } else { "s" },
                plan.duration_ticks,
                plan.tick_ms,
                plan.events.len(),
                if plan.events.len() == 1 { "" } else { "s" },
                plan.exercise.exercise_id,
                plan.exercise.revision_id.as_ref().map_or_else(|| "baseline".to_string(), ToString::to_string),
            );
            let _ = writeln!(out, "manifest hash {}", manifest.manifest_hash());
            0
        }
        Err(errors) => {
            let _ = writeln!(
                err,
                "error: {} is not a runnable plan ({} problem{}):",
                file.display(),
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            );
            for line in plan_error_lines(&errors) {
                let _ = writeln!(err, "{line}");
            }
            1
        }
    }
}
