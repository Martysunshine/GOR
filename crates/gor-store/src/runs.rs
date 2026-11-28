//! Run plans and run records.
//!
//! ```text
//! plans/<plan_id>.json                                                 a RunPlan (pretty JSON)
//! runs/<run_id>/{manifest.json,events.jsonl,observations.jsonl,states.jsonl,summary.json}
//! ```
//!
//! A run directory is **complete or absent**: `save_run` writes the five files
//! into `runs/.<run_id>.tmp-<pid>-<n>/`, syncs them, reads them back through
//! `RunRecord::from_files` and compares with what was meant to be written,
//! and only then renames the directory into place. A run is immutable evidence:
//! saving different content under an existing run ID is refused, and a run is
//! deleted only by an explicit `delete_run`.

use crate::error::{StoreError, parse_id};
use crate::fs::{
    ActiveTemp, Fault, atomic_write, read_bytes, rename_with_retry, sync_dir, temp_name,
    write_new_synced,
};
use crate::store::{Store, dir_names};
use gor_core::ids::{ExerciseId, PlanId, RevisionId, RunId};
use gor_sim::{
    EVENTS_FILE, MANIFEST_FILE, OBSERVATIONS_FILE, PLAN_SCHEMA_VERSION, RunManifest, RunPlan,
    RunRecord, RunSummary, STATES_FILE, SUMMARY_FILE,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const RUN_FILES: [&str; 5] = [
    MANIFEST_FILE,
    EVENTS_FILE,
    OBSERVATIONS_FILE,
    STATES_FILE,
    SUMMARY_FILE,
];

/// Serialises the exists-check and rename of `save_run` inside one process.
static RUN_LOCK: Mutex<()> = Mutex::new(());

/// The outcome of [`Store::save_run`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRun {
    pub run_id: RunId,
    pub path: PathBuf,
    /// The identical run was already stored; nothing was written.
    pub already_stored: bool,
}

/// One line of [`Store::list_runs`], read from `manifest.json` and `summary.json`.
/// Listing does not re-verify the event digest; [`Store::open_run`] does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunListing {
    pub run_id: RunId,
    pub plan_id: PlanId,
    pub plan_title: String,
    pub exercise_id: ExerciseId,
    pub revision_id: Option<RevisionId>,
    pub final_tick: u64,
    pub event_digest: String,
    pub manifest_hash: String,
    pub finished: bool,
    /// Finished and not truncated: only such runs may be compared.
    pub comparable: bool,
}

/// Every stored run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunList {
    /// Sorted by run ID.
    pub runs: Vec<RunListing>,
    /// Run directories whose summary or manifest could not be read.
    pub unreadable: Vec<crate::revisions::UnreadableRecord>,
}

fn read_run_files(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, StoreError> {
    let mut files = BTreeMap::new();
    for name in RUN_FILES {
        let path = dir.join(name);
        match fs::read(&path) {
            Ok(bytes) => {
                files.insert(name.to_string(), bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(StoreError::corrupt(
                    &path,
                    format!("{name} is missing from the run directory"),
                ));
            }
            Err(e) => return Err(StoreError::io("read", &path, e)),
        }
    }
    Ok(files)
}

impl Store {
    // -----------------------------------------------------------------
    // Plans
    // -----------------------------------------------------------------

    /// Save a run plan, replacing a plan with the same ID (plans are the
    /// author's working documents; a run keeps its own copy in its manifest).
    pub fn save_plan(&self, plan: &RunPlan) -> Result<PathBuf, StoreError> {
        if plan.schema_version != PLAN_SCHEMA_VERSION {
            return Err(StoreError::invalid(
                format!("plan '{}'", plan.plan_id),
                format!(
                    "schema version {} is not the one this build writes ({PLAN_SCHEMA_VERSION})",
                    plan.schema_version
                ),
            ));
        }
        let path = self.plan_path(&plan.plan_id);
        let mut text =
            serde_json::to_string_pretty(plan).expect("a plan is plain data and always serialises");
        text.push('\n');
        let expected = plan.clone();
        atomic_write(
            &path,
            text.as_bytes(),
            move |on_disk| match serde_json::from_slice::<RunPlan>(on_disk) {
                Ok(back) if back == expected => Ok(()),
                Ok(_) => {
                    Err("the plan read back from the temp file differs from the one saved".into())
                }
                Err(e) => Err(e.to_string()),
            },
            &self.faults,
        )?;
        Ok(path)
    }

    pub fn load_plan(&self, plan_id: impl AsRef<str>) -> Result<RunPlan, StoreError> {
        let id: PlanId = parse_id("plan id", plan_id.as_ref())?;
        let path = self.plan_path(&id);
        let bytes = read_bytes(&path, &format!("plan '{id}'"))?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|e| StoreError::corrupt(&path, format!("not readable JSON: {e}")))?;
        if let Some(found) = value.get("schema_version").and_then(Value::as_u64)
            && found != u64::from(PLAN_SCHEMA_VERSION)
        {
            return Err(StoreError::UnsupportedSchema {
                path,
                found,
                supported: PLAN_SCHEMA_VERSION,
            });
        }
        let plan: RunPlan = serde_json::from_value(value)
            .map_err(|e| StoreError::corrupt(&path, format!("not a run plan: {e}")))?;
        if plan.plan_id != id {
            return Err(StoreError::corrupt(
                &path,
                format!(
                    "the file is named for plan '{id}' but holds plan '{}'",
                    plan.plan_id
                ),
            ));
        }
        Ok(plan)
    }

    /// Plan IDs, in order.
    pub fn list_plans(&self) -> Result<Vec<PlanId>, StoreError> {
        let mut ids: Vec<PlanId> = dir_names(&self.plans_dir(), false)?
            .iter()
            .filter_map(|n| n.strip_suffix(".json").and_then(|s| s.parse().ok()))
            .collect();
        ids.sort();
        Ok(ids)
    }

    // -----------------------------------------------------------------
    // Runs
    // -----------------------------------------------------------------

    /// Save a finished or truncated run as `runs/<run_id>/`. The record is
    /// validated first; the directory appears whole or not at all.
    pub fn save_run(
        &self,
        run_id: impl AsRef<str>,
        record: &RunRecord,
    ) -> Result<SavedRun, StoreError> {
        let run: RunId = parse_id("run id", run_id.as_ref())?;
        record
            .validate()
            .map_err(|detail| StoreError::invalid(format!("run '{run}'"), detail))?;
        let files = record.to_files();
        let final_dir = self.run_dir(&run);

        let _lock = RUN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if final_dir.exists() {
            return match read_run_files(&final_dir) {
                Ok(existing) if existing == files => Ok(SavedRun {
                    run_id: run,
                    path: final_dir,
                    already_stored: true,
                }),
                Ok(_) | Err(StoreError::Corrupt { .. }) => Err(StoreError::IdConflict {
                    kind: "run",
                    id: run.to_string(),
                    path: final_dir,
                }),
                Err(e) => Err(e),
            };
        }

        let runs = self.runs_dir();
        fs::create_dir_all(&runs).map_err(|e| StoreError::io("create directory", &runs, e))?;
        let name = temp_name(run.as_str());
        let temp = runs.join(&name);
        let _active = ActiveTemp::new(&name);
        fs::create_dir(&temp).map_err(|e| StoreError::io("create temp run directory", &temp, e))?;
        let abandon = |temp: &Path| {
            let _ = fs::remove_dir_all(temp);
        };

        for (file, bytes) in &files {
            if let Err(e) = write_new_synced(&temp.join(file), bytes) {
                abandon(&temp);
                return Err(e);
            }
        }
        sync_dir(&temp);
        if self.faults.hits(Fault::SaveAfterTemp) {
            return Err(StoreError::Interrupted {
                stage: Fault::SaveAfterTemp.key(),
                path: final_dir,
            });
        }

        let verdict = read_run_files(&temp).and_then(|back| {
            let reread = RunRecord::from_files(&back)
                .map_err(|detail| StoreError::invalid(format!("run '{run}' as written"), detail))?;
            if reread == *record {
                Ok(())
            } else {
                Err(StoreError::invalid(
                    format!("run '{run}' as written"),
                    "the files read back from the temp directory differ from the record saved",
                ))
            }
        });
        if let Err(e) = verdict {
            abandon(&temp);
            return Err(e);
        }
        if self.faults.hits(Fault::SaveAfterValidate) {
            return Err(StoreError::Interrupted {
                stage: Fault::SaveAfterValidate.key(),
                path: final_dir,
            });
        }

        if let Err(e) = rename_with_retry(&temp, &final_dir) {
            abandon(&temp);
            return Err(StoreError::io(
                "move the finished run into place at",
                &final_dir,
                e,
            ));
        }
        sync_dir(&runs);
        Ok(SavedRun {
            run_id: run,
            path: final_dir,
            already_stored: false,
        })
    }

    /// Read a run and re-check every consistency rule (`RunRecord::from_files`),
    /// so a file changed after the run is detected and named.
    pub fn open_run(&self, run_id: impl AsRef<str>) -> Result<RunRecord, StoreError> {
        let run: RunId = parse_id("run id", run_id.as_ref())?;
        let dir = self.run_dir(&run);
        if !dir.is_dir() {
            return Err(StoreError::not_found(format!("run '{run}'"), &dir));
        }
        let files = read_run_files(&dir)?;
        // The manifest is read first by `from_files` and its errors do not name it; do it here.
        let manifest_path = dir.join(MANIFEST_FILE);
        let manifest_text = std::str::from_utf8(&files[MANIFEST_FILE])
            .map_err(|e| StoreError::corrupt(&manifest_path, format!("not UTF-8 text: {e}")))?;
        RunManifest::from_json(manifest_text).map_err(|detail| {
            StoreError::corrupt(&manifest_path, format!("{MANIFEST_FILE}: {detail}"))
        })?;
        RunRecord::from_files(&files).map_err(|detail| StoreError::corrupt(&dir, detail))
    }

    /// Every run with its headline figures, sorted by run ID.
    pub fn list_runs(&self) -> Result<RunList, StoreError> {
        let mut list = RunList::default();
        for name in dir_names(&self.runs_dir(), true)? {
            let dir = self.runs_dir().join(&name);
            let Ok(run) = name.parse::<RunId>() else {
                list.unreadable.push(crate::revisions::UnreadableRecord {
                    path: dir,
                    error: format!("'{name}' is not a valid run id"),
                });
                continue;
            };
            match Self::read_listing(&run, &dir) {
                Ok(listing) => list.runs.push(listing),
                Err(e) => list.unreadable.push(crate::revisions::UnreadableRecord {
                    path: dir,
                    error: e.to_string(),
                }),
            }
        }
        list.runs.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        Ok(list)
    }

    fn read_listing(run: &RunId, dir: &Path) -> Result<RunListing, StoreError> {
        let manifest_path = dir.join(MANIFEST_FILE);
        let manifest_text = read_bytes(&manifest_path, "manifest.json")?;
        let manifest = RunManifest::from_json(
            std::str::from_utf8(&manifest_text)
                .map_err(|e| StoreError::corrupt(&manifest_path, e.to_string()))?,
        )
        .map_err(|detail| StoreError::corrupt(&manifest_path, detail))?;
        let summary_path = dir.join(SUMMARY_FILE);
        let summary: RunSummary =
            serde_json::from_slice(&read_bytes(&summary_path, "summary.json")?).map_err(|e| {
                StoreError::corrupt(&summary_path, format!("not a run summary: {e}"))
            })?;
        Ok(RunListing {
            run_id: run.clone(),
            plan_id: manifest.plan.plan_id.clone(),
            plan_title: manifest.plan.title.clone(),
            exercise_id: manifest.plan.exercise.exercise_id.clone(),
            revision_id: manifest.plan.exercise.revision_id.clone(),
            final_tick: summary.final_tick,
            event_digest: summary.event_digest,
            manifest_hash: summary.manifest_hash,
            finished: summary.finished,
            comparable: summary.comparable,
        })
    }

    /// Delete a run. Only ever called on an explicit request. The directory is
    /// first renamed to a temp name so no half-deleted run is visible under its ID.
    pub fn delete_run(&self, run_id: impl AsRef<str>) -> Result<(), StoreError> {
        let run: RunId = parse_id("run id", run_id.as_ref())?;
        let dir = self.run_dir(&run);
        if !dir.is_dir() {
            return Err(StoreError::not_found(format!("run '{run}'"), &dir));
        }
        let name = temp_name(run.as_str());
        let doomed = self.runs_dir().join(&name);
        let _active = ActiveTemp::new(&name);
        rename_with_retry(&dir, &doomed).map_err(|e| StoreError::io("delete run", &dir, e))?;
        fs::remove_dir_all(&doomed).map_err(|e| StoreError::io("delete run", &doomed, e))
    }
}
