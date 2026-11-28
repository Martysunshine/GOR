//! Run setup and Run / Replay (Stage 3): the host side of `gor_ui::run_ui`.
//!
//! * `CompilePlan(plan)` -> `RunManifest::compile` (errors go back beside their fields) ->
//!   `Engine::new` -> `RunController`, which starts **paused**. The UI never advances time: the
//!   run moves only when the controller is told to (Resume, Step, a frame at the chosen speed).
//! * While the run is live the screens read the engine. When it finishes the host builds a
//!   [`RunData`] once (the record and its metrics); from then on the canvas, the inspector and the
//!   3D view show `recording[cursor]`, the recorded snapshot, exactly what the user saw.
//! * The compiled manifest is written next to the profile's other files
//!   (`manifests/<run id>.manifest.json`), and a saved run keeps its own `manifest.json`, so
//!   `gor-headless run-manifest` can re-run exactly what the UI ran.

use std::path::PathBuf;
use std::sync::Arc;

use gor_cli::runs::{open_world_for, run_id_for};
use gor_core::ids::RunId;
use gor_core::snapshot::WorldSnapshot;
use gor_core::world::World;
use gor_sim::{Engine, PlanError, RunController, RunManifest, RunPlan, RunRecord};
use gor_store::Store;
use gor_ui::PlaybackStatus;
use gor_ui::UiAction;
use gor_ui::run_ui::{ReplayCursor, RunAction, RunData, RunSetupState, RunUiState, RunView, SavedRunEntry};

use crate::app_core::{AppAssets, AppCore, ExerciseSession, Mode, Notice};

/// Everything Run setup keeps.
#[derive(Default)]
pub struct SetupSession {
    pub state: RunSetupState,
    /// What `RunManifest::compile` returned for the last Run click, shown beside the fields.
    pub plan_errors: Vec<PlanError>,
}

/// A run: live while its controller computes it, replayable once it has a record.
pub struct RunSession {
    pub world: Arc<World>,
    /// The scenario the run is on (`Baseline` or the revision label).
    pub revision_label: String,
    /// `None` for a run opened from the store: there is nothing to compute, only to replay.
    pub controller: Option<RunController>,
    /// The record and its metrics, once the run has finished.
    pub data: Option<RunData>,
    pub cursor: ReplayCursor,
    pub ui: RunUiState,
    /// The stored run this one was saved as (or opened from).
    pub saved_as: Option<RunId>,
    /// Where the compiled manifest was written, for `gor-headless run-manifest`.
    pub manifest_path: Option<PathBuf>,
    /// Every run gets a number, so the 3D view knows when it is another run.
    pub generation: u64,
}

/// `PlaybackStatus` of a run (live controller, or the replay of a record).
pub struct RunPlayback {
    tick: u64,
    duration: u64,
    tick_ms: u32,
    paused: bool,
    finished: bool,
    tpf: u32,
}

impl PlaybackStatus for RunPlayback {
    fn tick(&self) -> u64 {
        self.tick
    }
    fn duration_ticks(&self) -> u64 {
        self.duration
    }
    fn tick_ms(&self) -> u32 {
        self.tick_ms
    }
    fn is_paused(&self) -> bool {
        self.paused
    }
    fn is_finished(&self) -> bool {
        self.finished
    }
    fn ticks_per_frame(&self) -> u32 {
        self.tpf
    }
}

/// The [`RunView`] over a run's parts: the engine while live, the record afterwards.
pub fn view_of<'a>(
    data: &'a Option<RunData>,
    controller: &'a Option<RunController>,
    cursor: &ReplayCursor,
) -> Option<RunView<'a>> {
    match (data, controller) {
        (Some(d), _) => Some(d.view(cursor.tick, cursor.playing)),
        (None, Some(c)) => Some(RunView::live(c.engine(), cursor.tick, cursor.playing)),
        (None, None) => None,
    }
}

fn next_gen() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

impl RunSession {
    /// A live run, paused at tick 0.
    pub fn live(world: Arc<World>, revision_label: String, controller: RunController) -> Self {
        Self {
            world,
            revision_label,
            controller: Some(controller),
            data: None,
            cursor: ReplayCursor::default(),
            ui: RunUiState::default(),
            saved_as: None,
            manifest_path: None,
            generation: next_gen(),
        }
    }

    /// A stored run, ready to replay.
    pub fn opened(world: Arc<World>, revision_label: String, record: RunRecord, id: RunId) -> Self {
        Self {
            world,
            revision_label,
            controller: None,
            data: Some(RunData::new(record)),
            cursor: ReplayCursor::default(),
            ui: RunUiState::default(),
            saved_as: Some(id),
            manifest_path: None,
            generation: next_gen(),
        }
    }

    /// The run is still being computed (it has no record yet).
    pub fn is_live(&self) -> bool {
        self.data.is_none() && self.controller.is_some()
    }

    /// The tick of the live run, or the last recorded tick of a finished one.
    pub fn tick(&self) -> u64 {
        match (&self.controller, &self.data) {
            (Some(c), _) => c.engine().tick(),
            (None, Some(d)) => d.record.states.len().saturating_sub(1) as u64,
            (None, None) => 0,
        }
    }

    pub fn final_tick(&self) -> u64 {
        match (&self.data, &self.controller) {
            (Some(d), _) => d.record.states.len().saturating_sub(1) as u64,
            (None, Some(c)) => c.engine().tick(),
            (None, None) => 0,
        }
    }

    /// The finished run, if any.
    pub fn finished(&self) -> bool {
        self.data.is_some()
    }

    /// What the screens read this frame: the engine while live, the record afterwards.
    pub fn view(&self) -> Option<RunView<'_>> {
        view_of(&self.data, &self.controller, &self.cursor)
    }

    /// The recorded snapshot at the cursor: what the canvas, the inspector and the 3D view show.
    pub fn snapshot(&self) -> Option<&WorldSnapshot> {
        self.view().and_then(|v| v.snapshot())
    }

    pub fn playback(&self, tpf: u32) -> RunPlayback {
        match (&self.controller, &self.data) {
            (Some(c), data) => RunPlayback {
                tick: c.engine().tick(),
                duration: c.engine().duration_ticks(),
                tick_ms: c.engine().manifest().plan.tick_ms,
                paused: c.is_paused(),
                finished: data.is_some() || c.engine().is_finished(),
                tpf,
            },
            (None, Some(d)) => RunPlayback {
                tick: self.cursor.tick,
                duration: d.record.states.len().saturating_sub(1) as u64,
                tick_ms: d.record.manifest.plan.tick_ms,
                paused: !self.cursor.playing,
                finished: true,
                tpf,
            },
            (None, None) => RunPlayback { tick: 0, duration: 0, tick_ms: 1_000, paused: true, finished: true, tpf },
        }
    }

    /// Whether something moves by itself (the app must keep drawing).
    pub fn is_animating(&self) -> bool {
        match (&self.controller, &self.data) {
            (Some(c), None) => !c.is_paused() && !c.engine().is_finished(),
            _ => self.cursor.playing,
        }
    }

    /// Follow the live run: the cursor sits on the engine's tick, and the record is built once the
    /// run has finished.
    pub fn sync_live(&mut self) {
        if self.data.is_some() {
            return;
        }
        let Some(c) = &self.controller else { return };
        self.cursor.tick = c.engine().tick();
        if c.engine().is_finished() {
            self.data = Some(RunData::new(RunRecord::from_engine(c.engine())));
            self.cursor.playing = false;
        }
    }

    /// One frame: advance the live run through its controller, or move the replay cursor.
    /// Returns whether the app must keep drawing frames.
    pub fn advance(&mut self, tpf: u32) -> bool {
        if self.is_live() {
            if let Some(c) = &mut self.controller {
                c.frame(tpf);
            }
            self.sync_live();
            return self.is_animating();
        }
        let last = self.final_tick();
        self.cursor.advance(tpf, last);
        self.cursor.playing
    }

    /// The playback buttons of the run screen.
    pub fn playback_action(&mut self, action: &UiAction) -> Result<(), String> {
        let last = self.final_tick();
        if self.is_live() {
            let Some(c) = &mut self.controller else { return Ok(()) };
            match action {
                UiAction::Pause => c.pause(),
                UiAction::Resume => c.resume(),
                UiAction::Step => {
                    c.step();
                }
                UiAction::Reset => {
                    c.reset().map_err(|e| e.to_string())?;
                    self.cursor = ReplayCursor::default();
                }
                _ => {}
            }
            self.sync_live();
            return Ok(());
        }
        match action {
            UiAction::Pause => self.cursor.playing = false,
            UiAction::Resume => {
                if self.cursor.tick >= last {
                    self.cursor.tick = 0;
                }
                self.cursor.playing = true;
            }
            UiAction::Step => self.cursor.tick = (self.cursor.tick + 1).min(last),
            UiAction::Reset => {
                // A finished live run is computed again from tick 0; a stored one just rewinds.
                if let Some(c) = &mut self.controller {
                    c.reset().map_err(|e| e.to_string())?;
                    self.data = None;
                    self.saved_as = None;
                }
                self.cursor = ReplayCursor::default();
            }
            _ => {}
        }
        Ok(())
    }

    /// The cursor and filter actions of the replay panel; `true` when the action was one of them.
    pub fn cursor_action(&mut self, action: &RunAction) -> bool {
        let last = self.final_tick();
        if self.cursor.apply(action, last) {
            return true;
        }
        self.ui.apply(action)
    }
}

fn store_text(e: &gor_store::StoreError) -> String {
    gor_cli::home::store_message(e)
}

/// `"Stage 3 ... | After storm | final tick 2400"`: what the "Open saved run" list shows.
pub fn saved_run_entries(store: &Store) -> Vec<SavedRunEntry> {
    let Ok(list) = store.list_runs() else { return Vec::new() };
    list.runs
        .iter()
        .map(|r| SavedRunEntry {
            id: r.run_id.clone(),
            label: format!(
                "{} | {} | final tick {} | {}",
                r.plan_title,
                gor_analysis::revision_label(r.revision_id.as_ref().map(ToString::to_string).as_deref()),
                r.final_tick,
                r.run_id
            ),
        })
        .collect()
}

fn revision_label_of(world: &World, open_label: Option<&str>) -> String {
    match (&world.exercise.revision_id, open_label) {
        (None, _) => "Baseline".to_string(),
        (Some(_), Some(label)) => label.to_string(),
        (Some(id), None) => id.to_string(),
    }
}

/// Compile the plan and start a paused run on the open revision.
fn compile_plan(s: &mut ExerciseSession, store: Result<&Store, &str>, plan: &RunPlan) {
    let world = s.edit.open_world.clone();
    let manifest = match RunManifest::compile(&world, plan, &s.profiles.registry) {
        Ok(m) => m,
        Err(errors) => {
            s.setup.plan_errors = errors;
            return;
        }
    };
    let engine = match Engine::new(world.clone(), manifest) {
        Ok(e) => e,
        Err(e) => {
            s.setup.plan_errors = vec![PlanError::new("plan", gor_cli::runs::engine_error(&e))];
            return;
        }
    };
    s.setup.plan_errors.clear();
    let mut run = RunSession::live(world.clone(), revision_label_of(&world, s.edit.open_label.as_deref()), RunController::new(engine));
    // Write the compiled manifest where `gor-headless run-manifest` can read it.
    if let (Ok(store), Some(c)) = (store, &run.controller) {
        let manifest = c.engine().manifest();
        let path = store.root().join("manifests").join(format!("{}.manifest.json", run_id_for(manifest)));
        match crate::script::write_text(&path, &manifest.to_json_pretty()) {
            Ok(()) => run.manifest_path = Some(path),
            Err(e) => s.notice = Some(Notice::error(format!("The manifest could not be written to {}: {e}", path.display()))),
        }
    }
    s.run = Some(run);
    s.set_mode(Mode::Run);
    s.view.selection = None;
    s.view.trails.clear();
    s.view.start_following();
}

fn save_run(s: &mut ExerciseSession, store: Result<&Store, &str>) {
    let Some(run) = s.run.as_mut() else { return };
    let Some(data) = &run.data else {
        s.notice = Some(Notice::error("The run can be saved when it has finished"));
        return;
    };
    let store = match store {
        Ok(st) => st,
        Err(why) => {
            s.notice = Some(Notice::error(format!("The run cannot be saved: {why}")));
            return;
        }
    };
    let id = run_id_for(&data.record.manifest);
    match store.save_run(id.as_str(), &data.record) {
        Ok(saved) => {
            run.saved_as = Some(saved.run_id.clone());
            s.notice = Some(Notice::info(format!(
                "Run saved as {} ({}), event digest {}",
                saved.run_id,
                if saved.already_stored { "already stored, identical" } else { "new" },
                data.record.summary.event_digest
            )));
        }
        Err(e) => s.notice = Some(Notice::error(format!("The run was not saved: {}", store_text(&e)))),
    }
}

fn open_run(s: &mut ExerciseSession, store: Result<&Store, &str>, assets: AppAssets<'_>, id: &RunId) {
    let store = match store {
        Ok(st) => st,
        Err(why) => {
            s.notice = Some(Notice::error(format!("Runs cannot be opened: {why}")));
            return;
        }
    };
    let record = match store.open_run(id.as_str()) {
        Ok(r) => r,
        Err(e) => {
            s.notice = Some(Notice::error(store_text(&e)));
            return;
        }
    };
    let Some(assets) = assets else {
        s.notice = Some(Notice::error("The bundled assets were not found, so the run's world cannot be opened"));
        return;
    };
    let opened = match open_world_for(assets, store, &record.manifest.plan.exercise, &format!("run {id}"), &mut std::io::sink()) {
        Ok(o) => o,
        Err(e) => {
            s.notice = Some(Notice::error(e));
            return;
        }
    };
    let label = opened.revision.as_ref().map_or_else(|| "Baseline".to_string(), |l| l.revision.label.clone());
    s.run = Some(RunSession::opened(opened.world, label, record, id.clone()));
    s.set_mode(Mode::Run);
    s.view.trails.clear();
    s.view.start_following();
    s.notice = Some(Notice::info(format!("Opened run {id} for replay")));
}

/// Handle an action of the run-setup or run screens.
pub fn handle(s: &mut ExerciseSession, store: Result<&Store, &str>, assets: AppAssets<'_>, action: RunAction) {
    match &action {
        RunAction::PlanEdited => s.setup.plan_errors.clear(),
        RunAction::CompilePlan(plan) => compile_plan(s, store, plan),
        RunAction::SaveRun => {
            save_run(s, store);
            if let Ok(st) = store {
                s.compare.refresh_choices(st);
                s.saved_runs = saved_run_entries(st);
            }
        }
        RunAction::OpenRun(id) => open_run(s, store, assets, id),
        RunAction::SeekTick(_) | RunAction::SetReplay(_) | RunAction::Filter(_) | RunAction::ClearFilter => {
            if let Some(run) = s.run.as_mut() {
                run.cursor_action(&action);
            }
        }
        // Profile actions belong to the profiles screen.
        _ => crate::profile_mode::handle(s, store, &action),
    }
}

impl AppCore {
    /// Apply an action of the run-setup, run or profiles screens.
    pub fn apply_run_action(&mut self, action: RunAction) {
        let store = self.store.as_ref().map_err(String::as_str);
        let assets = self.assets.as_ref().ok();
        if let Some(s) = self.session.as_mut() {
            handle(s, store, assets, action);
        }
    }

    /// The "Open saved run" list of the open exercise.
    pub fn saved_runs(&self) -> Vec<SavedRunEntry> {
        self.store.as_ref().map_or_else(|_| Vec::new(), saved_run_entries)
    }
}
