//! Opening the baseline world of an installed exercise, and the world of a
//! stored revision (the baseline with the revision's commands replayed).
//!
//! The installed pack is only ever read. A revision is never applied to a
//! copy that is then written back: the edited world exists only in memory.

use crate::assets::AssetRoot;
use gor_core::ids::{ExerciseId, RevisionId};
use gor_core::world::World;
use gor_exercise::{ExercisePack, list_exercises};
use gor_scenario::RevisionError;
use gor_store::{LoadedRevision, Store};
use std::io::Write;
use std::sync::Arc;

/// Installed exercise IDs, sorted (for error messages).
pub fn installed_exercises(assets: &AssetRoot) -> Vec<String> {
    let mut ids: Vec<String> = list_exercises(&assets.exercises_dir())
        .into_iter()
        .filter_map(Result::ok)
        .map(|l| l.exercise_id.to_string())
        .collect();
    ids.sort();
    ids
}

/// Open the baseline world (the installed pack, no revision).
pub fn load_baseline(assets: &AssetRoot, exercise: &str) -> Result<Arc<World>, String> {
    let id = ExerciseId::new(exercise).map_err(|e| format!("exercise id '{exercise}' is not valid: {e}"))?;
    let dir = assets.exercise_dir(id.as_str());
    if !dir.is_dir() {
        let installed = installed_exercises(assets);
        return Err(format!(
            "exercise '{id}' is not installed ({} does not exist; installed: {}). Remedy: pass --assets <dir> for a \
             folder that contains exercises/{id}, or choose an installed exercise",
            dir.display(),
            if installed.is_empty() { "none".to_string() } else { installed.join(", ") }
        ));
    }
    let pack = ExercisePack::open(&dir).map_err(|e| e.to_string())?;
    let world = pack.load_world().map_err(|e| e.to_string())?;
    Ok(Arc::new(world))
}

/// A world together with the baseline it was derived from.
pub struct Opened {
    pub baseline: Arc<World>,
    /// The world a run should use: the baseline, or the baseline with the
    /// revision replayed.
    pub world: Arc<World>,
    pub revision: Option<LoadedRevision>,
}

/// Explain why a revision cannot be replayed on the installed pack.
pub fn revision_error_message(exercise: &str, id: &str, e: &RevisionError) -> String {
    let remedy = match e {
        RevisionError::BaseMismatch { .. } => {
            "the revision was made from a different version of the exercise pack; install that pack (pass --assets), \
             or recreate the revision on the installed pack"
        }
        RevisionError::UnknownSchema { .. } => "open it with the build that wrote it",
        RevisionError::MissingBase => "re-save the revision from an installed exercise pack",
        RevisionError::DuplicateCommandId { .. } | RevisionError::Invalid { .. } | RevisionError::Malformed { .. } => {
            "restore the revision file from a backup; the file was not modified"
        }
    };
    format!("revision '{id}' of exercise '{exercise}' cannot be reopened on the installed pack: {e}. Remedy: {remedy}")
}

/// Open the baseline and, when `revision` is given, the stored revision
/// replayed on it. Opening a revision always reports its migration notices to
/// `out`, before the replay, so they are shown even when the replay fails.
pub fn open_with_revision(
    assets: &AssetRoot,
    store: &Store,
    exercise: &str,
    revision: Option<&str>,
    out: &mut dyn Write,
) -> Result<Opened, String> {
    let baseline = load_baseline(assets, exercise)?;
    let Some(rev_id) = revision else {
        return Ok(Opened { world: Arc::clone(&baseline), baseline, revision: None });
    };
    let loaded = open_stored_revision(store, exercise, rev_id)?;
    print_notices(&loaded, out);
    let edited = loaded
        .revision
        .replay(&baseline)
        .map_err(|e| revision_error_message(exercise, rev_id, &e))?;
    Ok(Opened { baseline, world: Arc::new(edited), revision: Some(loaded) })
}

/// Read a stored revision, with an error that says how to find or make it.
pub fn open_stored_revision(store: &Store, exercise: &str, id: &str) -> Result<LoadedRevision, String> {
    let rev_id: RevisionId = id.parse().map_err(|e| format!("revision id '{id}' is not valid: {e}"))?;
    store.open_revision(exercise, rev_id.as_str()).map_err(|e| match e {
        gor_store::StoreError::NotFound { .. } => {
            let known = store
                .list_revisions(exercise)
                .map(|l| l.revisions.iter().map(|r| r.revision_id.to_string()).collect::<Vec<_>>())
                .unwrap_or_default();
            format!(
                "revision '{id}' of exercise '{exercise}' is not in the profile directory {} (stored: {}). Remedy: \
                 create it with `gor-headless revision create-after-storm`, or point --profile-dir at the profile \
                 that holds it",
                store.root().display(),
                if known.is_empty() { "none".to_string() } else { known.join(", ") }
            )
        }
        other => crate::home::store_message(&other),
    })
}

/// Print the migration notices of an opened revision (nothing when it was current).
pub fn print_notices(loaded: &LoadedRevision, out: &mut dyn Write) {
    for n in &loaded.notices {
        let _ = writeln!(out, "notice: {} migrated from schema {} to {}: {}", n.record, n.from_schema, n.to_schema, n.message);
    }
}
