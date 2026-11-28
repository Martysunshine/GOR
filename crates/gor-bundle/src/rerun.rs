//! Rebuilding the exercise from a bundle and re-running its runs.
//!
//! "Reproduced" is reserved for one outcome: the bundled exercise pack was
//! rebuilt from the content-addressed objects, passed `ExercisePack::verify`,
//! the world of each run was rebuilt (the run's scenario revision replayed on
//! the baseline), the run was executed again by this build's engine under the
//! same model version, and every event, observation, state and summary
//! equals what was recorded.

use crate::error::BundleError;
use crate::format::OBJECTS_INDEX_FILE;
use crate::import::ImportedBundle;
use gor_core::MODEL_VERSION;
use gor_core::canon::sha256_hex;
use gor_core::pack::is_safe_relative_path;
use gor_core::world::World;
use gor_exercise::ExercisePack;
use gor_sim::{Engine, RunRecord};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The outcome of re-running a bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reproduction {
    /// Every re-run matched the recording. `event_digest` is the canonical
    /// digest of the re-run event log (for several runs: the SHA-256 of the
    /// lines `"<role>  <digest>\n"` in role order).
    Reproduced { event_digest: String },
    /// A re-run was made and differs, or the world could not be rebuilt as recorded.
    NotReproduced { what_differs: Vec<String> },
    /// No re-run was made, for the stated reason (incompatible conditions).
    NotAttempted { reason: String },
}

/// Rebuild the exercise pack from the bundle's objects into `dir/<exercise id>`,
/// replacing a previous rebuild there, and verify it. Returns the pack directory.
///
/// An existing `dir/<exercise id>` is removed only if it is an exercise pack
/// (it has a `manifest.json`); anything else is left alone and reported.
pub fn materialise_pack(imported: &ImportedBundle, dir: &Path) -> Result<PathBuf, BundleError> {
    let target = dir.join(&imported.manifest.exercise.id);
    let shown = target.display().to_string();
    std::fs::create_dir_all(dir).map_err(|e| BundleError::io(dir.display().to_string(), e))?;
    if target.exists() {
        if !target.join(gor_exercise::MANIFEST_FILE).is_file() {
            return Err(BundleError::invalid(
                "scratch directory",
                format!("'{shown}' exists and is not an exercise pack; choose an empty directory"),
            ));
        }
        std::fs::remove_dir_all(&target).map_err(|e| BundleError::io(shown.clone(), e))?;
    }
    for f in &imported.pack_files {
        if !is_safe_relative_path(&f.path) {
            return Err(BundleError::malformed(OBJECTS_INDEX_FILE, format!("path '{}' is not safe", f.path)));
        }
        let bytes = imported
            .objects
            .get(&f.sha256)
            .ok_or_else(|| BundleError::MissingFile { path: f.object_path() })?;
        if sha256_hex(bytes) != f.sha256 {
            return Err(BundleError::malformed(f.object_path(), "its content does not match its content address"));
        }
        let to = target.join(&f.path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| BundleError::io(parent.display().to_string(), e))?;
        }
        std::fs::write(&to, bytes).map_err(|e| BundleError::io(to.display().to_string(), e))?;
    }
    ExercisePack::open(&target)
        .and_then(|p| p.verify())
        .map_err(|e| BundleError::malformed(OBJECTS_INDEX_FILE, format!("the rebuilt pack does not verify: {e}")))?;
    Ok(target)
}

/// Re-run every run of the bundle; one outcome per role.
pub fn rerun_each(imported: &ImportedBundle, scratch_dir: &Path) -> Result<BTreeMap<String, Reproduction>, BundleError> {
    if let Err(e) = imported.check_compatible() {
        let reason = format!("incompatible conditions: {e}");
        return Ok(imported.runs.keys().map(|r| (r.clone(), Reproduction::NotAttempted { reason: reason.clone() })).collect());
    }
    let root = materialise_pack(imported, scratch_dir)?;
    let baseline = ExercisePack::open(&root)
        .and_then(|p| p.load_world())
        .map_err(|e| BundleError::malformed(OBJECTS_INDEX_FILE, format!("the rebuilt pack does not load: {e}")))?;
    let mut out = BTreeMap::new();
    for (role, record) in &imported.runs {
        out.insert(role.clone(), rerun_one(imported, role, record, &baseline));
    }
    Ok(out)
}

fn rerun_one(imported: &ImportedBundle, role: &str, record: &RunRecord, baseline: &World) -> Reproduction {
    let world = match &record.manifest.plan.exercise.revision_id {
        None => baseline.clone(),
        Some(id) => match imported.revisions.iter().find(|r| &r.revision_id == id) {
            None => {
                return Reproduction::NotReproduced {
                    what_differs: vec![format!("{role}: scenario revision '{id}' is not in the bundle")],
                };
            }
            Some(rev) => match rev.replay(baseline) {
                Ok(w) => w,
                Err(e) => {
                    return Reproduction::NotReproduced {
                        what_differs: vec![format!("{role}: revision '{id}' no longer replays on the bundled baseline: {e}")],
                    };
                }
            },
        },
    };
    let world = Arc::new(world);
    match record.reproduce(Arc::clone(&world)) {
        Ok(()) => Reproduction::Reproduced { event_digest: record.summary.event_digest.clone() },
        Err(message) => {
            let mut what = vec![format!("{role}: {message}")];
            if let Ok(mut engine) = Engine::new(world, record.manifest.clone()) {
                engine.run_to_end();
                let digest = engine.events().digest();
                if digest != record.summary.event_digest {
                    what.push(format!(
                        "{role}: recorded event digest {} but the re-run gives {digest}",
                        record.summary.event_digest
                    ));
                }
            }
            Reproduction::NotReproduced { what_differs: what }
        }
    }
}

/// Re-run the bundle and say whether it was reproduced.
///
/// `NotAttempted` when this build's model version differs from the bundle's;
/// `NotReproduced` when any run differs; `Reproduced` only when all runs match.
pub fn rerun(imported: &ImportedBundle, scratch_dir: &Path) -> Result<Reproduction, BundleError> {
    let each = rerun_each(imported, scratch_dir)?;
    let mut differs = Vec::new();
    for outcome in each.values() {
        match outcome {
            Reproduction::NotAttempted { reason } => return Ok(Reproduction::NotAttempted { reason: reason.clone() }),
            Reproduction::NotReproduced { what_differs } => differs.extend(what_differs.iter().cloned()),
            Reproduction::Reproduced { .. } => {}
        }
    }
    if !differs.is_empty() {
        return Ok(Reproduction::NotReproduced { what_differs: differs });
    }
    let digests: Vec<(&String, &String)> = imported.runs.iter().map(|(r, rec)| (r, &rec.summary.event_digest)).collect();
    let event_digest = match digests.as_slice() {
        [(_, d)] => (*d).clone(),
        many => {
            let mut text = String::new();
            for (role, d) in many {
                text.push_str(&format!("{role}  {d}\n"));
            }
            sha256_hex(text.as_bytes())
        }
    };
    let _ = MODEL_VERSION;
    Ok(Reproduction::Reproduced { event_digest })
}
