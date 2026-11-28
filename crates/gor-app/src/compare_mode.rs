//! Compare mode (Stage 4): the host side of `gor_ui::compare_ui`.
//!
//! The host fills the read-only views and runs the real code behind the buttons:
//!
//! * the pickers list `Store::list_runs()`; once both runs are picked, both records are opened
//!   (validated by the store) and `Comparison::new` and `demo_answers` are computed **once** and
//!   cached;
//! * a clicked metric goes through `gor_analysis::evidence`: the event filter it returns is kept
//!   and the replay cursor jumps to the tick it names;
//! * the canvas shows `variant.states[cursor]`, the **recorded** snapshot;
//! * **Export** builds the bundle with `gor_bundle::BundleBuilder` and writes it atomically;
//!   **Import** validates everything (all or nothing: a damaged copy names the failing asset and
//!   loads no run); **Rerun** re-executes the bundled runs in a scratch folder; **Open report**
//!   writes the bundle's self-contained `report.html` into the profile's `exports` folder and shows
//!   its path (no program is started: the safest option; double-click the file to read it).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gor_analysis::{Comparison, DemoAnswers, Evidence, demo_answers, evidence};
use gor_bundle::{BundleBuilder, ImportedBundle, Reproduction, import_bundle, rerun, write_bundle};
use gor_cli::AssetRoot;
use gor_cli::runs::open_world_for;
use gor_core::canon::sha256_hex;
use gor_core::ids::RunId;
use gor_core::snapshot::WorldSnapshot;
use gor_core::world::World;
use gor_scenario::Revision;
use gor_sim::RunRecord;
use gor_store::Store;
use gor_ui::compare_ui::{
    CompareAction, CompareUiState, ExportOutcome, ExportResult, ImportFailure, ImportOutcome, ImportSummary, RerunOutcome, RunChoice,
};

use crate::app_core::{AppCore, ExerciseSession, Mode, Notice};

/// Two runs, their comparison and the three answers, computed once.
pub struct Loaded {
    pub baseline: RunRecord,
    pub variant: RunRecord,
    pub comparison: Comparison,
    pub answers: DemoAnswers,
    /// The variant's world (what the canvas draws).
    pub world: Arc<World>,
    /// The baseline world of the exercise (the bundle's pack content).
    pub baseline_world: Arc<World>,
}

/// Everything Compare mode keeps.
#[derive(Default)]
pub struct CompareSession {
    pub choices: Vec<RunChoice>,
    pub baseline: Option<RunId>,
    pub variant: Option<RunId>,
    pub loaded: Option<Loaded>,
    pub state: CompareUiState,
    /// The replay cursor over the variant's recording.
    pub cursor_tick: u64,
    /// The evidence of the metric last clicked: the event filter and the cursor tick.
    pub evidence: Option<Evidence>,
    pub export: Option<ExportOutcome>,
    pub import: Option<ImportOutcome>,
    pub imported: Option<ImportedBundle>,
    pub rerun: Option<RerunOutcome>,
    /// Where `Open report` wrote `report.html`.
    pub report_path: Option<PathBuf>,
    /// The mode `Close` returns to.
    pub back_to: Option<Mode>,
}

impl CompareSession {
    /// The recorded snapshot of the variant at the cursor.
    pub fn recorded(&self) -> Option<&WorldSnapshot> {
        let l = self.loaded.as_ref()?;
        let last = l.variant.states.len().saturating_sub(1);
        l.variant.states.get((self.cursor_tick as usize).min(last))
    }

    /// Re-read the picker list from the store.
    pub fn refresh_choices(&mut self, store: &Store) {
        self.choices = match store.list_runs() {
            Ok(list) => list
                .runs
                .iter()
                .map(|l| RunChoice {
                    id: l.run_id.clone(),
                    title: l.plan_title.clone(),
                    exercise: l.exercise_id.to_string(),
                    revision: l.revision_id.as_ref().map(ToString::to_string),
                    final_tick: l.final_tick,
                    event_digest: l.event_digest.clone(),
                    comparable: l.comparable,
                })
                .collect(),
            Err(_) => Vec::new(),
        };
    }
}

fn store_text(e: &gor_store::StoreError) -> String {
    gor_cli::home::store_message(e)
}

/// Resolve a path the user typed: absolute paths as they are; a bare name goes into `exports`.
fn export_path(store: &Store, text: &str) -> PathBuf {
    let p = Path::new(text.trim());
    if p.is_absolute() { p.to_path_buf() } else { store.root().join("exports").join(p) }
}

/// A path to import: as typed if it exists (absolute or relative to the working folder), else in `exports`.
fn import_path(store: &Store, text: &str) -> PathBuf {
    let p = Path::new(text.trim());
    if p.is_absolute() || p.exists() { p.to_path_buf() } else { store.root().join("exports").join(p) }
}

/// Open both picked runs and compute the comparison.
fn load(s: &mut ExerciseSession, store: &Store, assets: Option<&AssetRoot>) {
    let (Some(b), Some(v)) = (s.compare.baseline.clone(), s.compare.variant.clone()) else {
        s.compare.loaded = None;
        return;
    };
    let result = (|| -> Result<Loaded, String> {
        let assets = assets.ok_or("the bundled assets were not found")?;
        let baseline = store.open_run(b.as_str()).map_err(|e| store_text(&e))?;
        let variant = store.open_run(v.as_str()).map_err(|e| store_text(&e))?;
        let comparison = Comparison::new(&baseline, &variant);
        let answers = demo_answers(&comparison);
        let world = open_world_for(assets, store, &variant.manifest.plan.exercise, &format!("run {v}"), &mut std::io::sink())?;
        Ok(Loaded { baseline, variant, comparison, answers, world: world.world, baseline_world: world.baseline })
    })();
    match result {
        Ok(loaded) => {
            s.compare.loaded = Some(loaded);
            s.compare.cursor_tick = 0;
            s.compare.evidence = None;
        }
        Err(e) => {
            s.compare.loaded = None;
            s.notice = Some(Notice::error(format!("The two runs cannot be compared: {e}")));
        }
    }
    s.relief.clear();
}

fn revision_of(store: &Store, exercise: &str, record: &RunRecord) -> Result<Option<Revision>, String> {
    record
        .manifest
        .plan
        .exercise
        .revision_id
        .as_ref()
        .map(|id| gor_cli::worlds::open_stored_revision(store, exercise, id.as_str()).map(|l| l.revision))
        .transpose()
}

fn export(s: &mut ExerciseSession, store: &Store, assets: Option<&AssetRoot>, path_text: &str) {
    let outcome = (|| -> Result<ExportResult, String> {
        let assets = assets.ok_or("the bundled assets were not found")?;
        let l = s.compare.loaded.as_ref().ok_or("pick a baseline run and a variant run first")?;
        let exercise = l.baseline.manifest.plan.exercise.exercise_id.to_string();
        let rev_a = revision_of(store, &exercise, &l.baseline)?;
        let rev_b = revision_of(store, &exercise, &l.variant)?;
        let mut pack_root = assets.exercise_dir(&exercise);
        let field = store.root().join("areas").join(&exercise);
        if !pack_root.is_dir() && field.is_dir() {
            pack_root = field; // a converted field lives in <profile>/areas
        }
        let bytes = BundleBuilder::new(&pack_root, &l.baseline_world)
            .baseline(&l.baseline, rev_a.as_ref())
            .variant(&l.variant, rev_b.as_ref())
            .build_comparison()
            .map_err(|e| e.to_string())?;
        let path = export_path(store, path_text);
        crate::app_core::ensure_parent(&path).map_err(|e| format!("cannot create the folder of {}: {e}", path.display()))?;
        write_bundle(&path, &bytes).map_err(|e| e.to_string())?;
        Ok(ExportResult { path: path.display().to_string(), bytes: bytes.len() as u64, sha256: sha256_hex(&bytes) })
    })();
    s.compare.export = Some(match outcome {
        Ok(done) => ExportOutcome::Done(done),
        Err(message) => ExportOutcome::Failed(message),
    });
}

fn summary_of(imported: &ImportedBundle) -> ImportSummary {
    ImportSummary {
        format_version: imported.manifest.format_version,
        model_version: imported.manifest.model_version.clone(),
        engine_build_id: imported.manifest.engine_build_id.clone(),
        runs: imported.runs.iter().map(|(role, r)| format!("{role}: {}", r.manifest.plan.title)).collect(),
        revisions: imported.revisions.iter().map(|r| format!("{} ({})", r.label, r.revision_id)).collect(),
        profiles: imported.profiles.iter().map(|p| p.profile_id.to_string()).collect(),
        asset_count: imported.asset_count,
    }
}

fn import(s: &mut ExerciseSession, store: &Store, path_text: &str) {
    let path = import_path(store, path_text);
    s.compare.rerun = None;
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            s.compare.imported = None;
            s.compare.import = Some(ImportOutcome::Failed(ImportFailure {
                message: format!("cannot read {}: {e}. Remedy: check the path to the .gorbundle file", path.display()),
                asset: None,
            }));
            return;
        }
    };
    match import_bundle(&bytes) {
        Ok(imported) => {
            s.compare.import = Some(ImportOutcome::Imported(summary_of(&imported)));
            s.compare.imported = Some(imported);
        }
        Err(e) => {
            // All or nothing: no run, no partial evidence is kept.
            s.compare.imported = None;
            s.compare.import = Some(ImportOutcome::Failed(ImportFailure { message: e.to_string(), asset: e.asset().map(str::to_owned) }));
        }
    }
}

fn run_rerun(s: &mut ExerciseSession) {
    let Some(imported) = &s.compare.imported else { return };
    let scratch = match gor_cli::scratch::ScratchDir::new("gor-rerun") {
        Ok(d) => d,
        Err(e) => {
            s.compare.rerun = Some(RerunOutcome::NotAttempted { reason: format!("cannot make a scratch folder: {e}") });
            return;
        }
    };
    s.compare.rerun = Some(match rerun(imported, scratch.path()) {
        Ok(Reproduction::Reproduced { event_digest }) => RerunOutcome::Reproduced { event_digest },
        Ok(Reproduction::NotReproduced { what_differs }) => RerunOutcome::NotReproduced { what_differs },
        Ok(Reproduction::NotAttempted { reason }) => RerunOutcome::NotAttempted { reason },
        Err(e) => RerunOutcome::NotAttempted { reason: e.to_string() },
    });
}

fn open_report(s: &mut ExerciseSession, store: &Store) {
    let Some(imported) = &s.compare.imported else { return };
    let path = store.root().join("exports").join("report.html");
    match crate::script::write_text(&path, &imported.report_html) {
        Ok(()) => {
            s.notice = Some(Notice::info(format!("The report was written to {} (open it in a browser; no program was started)", path.display())));
            s.compare.report_path = Some(path);
        }
        Err(e) => s.notice = Some(Notice::error(format!("The report could not be written to {}: {e}", path.display()))),
    }
}

/// Entering Compare mode: refresh the pickers.
pub fn enter(s: &mut ExerciseSession, store: Result<&Store, &str>) {
    if let Ok(store) = store {
        s.compare.refresh_choices(store);
    }
}

/// Apply an action of the compare screen.
pub fn handle(s: &mut ExerciseSession, store: Result<&Store, &str>, assets: Option<&AssetRoot>, action: CompareAction) {
    let Ok(store) = store else {
        s.notice = Some(Notice::error("The profile folder is not open, so saved runs are not available"));
        return;
    };
    match action {
        CompareAction::PickBaseline(id) => {
            s.compare.baseline = Some(id);
            load(s, store, assets);
        }
        CompareAction::PickVariant(id) => {
            s.compare.variant = Some(id);
            load(s, store, assets);
        }
        CompareAction::Swap => {
            std::mem::swap(&mut s.compare.baseline, &mut s.compare.variant);
            load(s, store, assets);
        }
        CompareAction::LockInputs(on) => s.compare.state.locked = on,
        CompareAction::SelectMetric { vehicle, metric } => {
            if let Some(l) = &s.compare.loaded {
                let ev = evidence(&l.variant, vehicle.as_ref(), metric);
                s.compare.cursor_tick = ev.cursor_tick;
                s.notice = Some(Notice::info(ev.description.clone()));
                s.compare.evidence = Some(ev);
                s.compare.state.selected_metric = Some((vehicle, metric));
            }
        }
        CompareAction::SeekTick(t) => {
            let last = s.compare.loaded.as_ref().map_or(0, |l| l.variant.states.len().saturating_sub(1) as u64);
            s.compare.cursor_tick = t.min(last);
        }
        CompareAction::ExportBundle { path } => export(s, store, assets, &path),
        CompareAction::ImportBundle { path } => import(s, store, &path),
        CompareAction::RerunBundle => run_rerun(s),
        CompareAction::OpenReport => open_report(s, store),
        CompareAction::Close => {
            let back = s.compare.back_to.take().filter(|m| *m != Mode::Compare).unwrap_or(Mode::Edit);
            s.set_mode(back);
        }
    }
}

impl AppCore {
    /// Apply an action of the compare screen.
    pub fn apply_compare(&mut self, action: CompareAction) {
        let store = self.store.as_ref().map_err(String::as_str);
        let assets = self.assets.as_ref().ok();
        if let Some(s) = self.session.as_mut() {
            handle(s, store, assets, action);
        }
    }
}
