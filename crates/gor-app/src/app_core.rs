//! The app's state machine, with no window in it.
//!
//! `AppCore` owns everything that matters: which screen is showing, the opened atlas, the
//! exercise session (the editable draft, the run, the comparison, the profile registry), the
//! profile folder's [`Store`], and the 3D side. The egui shell (`gui.rs`) draws the current screen
//! with `gor-ui`, hands every returned action to the matching `apply_*` method and calls
//! [`AppCore::advance_frame`] once per frame. Because the whole machine runs without a window,
//! the same code is tested here and driven by the self-test script in the real app.
//!
//! Inside an opened exercise there are five modes ([`Mode`]): **Edit** (the scenario editor over a
//! `Draft`), **Profiles**, **Run setup**, **Run** (live run, then replay of the recording) and
//! **Compare**. Each mode's logic lives in its own module ([`crate::edit`], [`crate::profile_mode`],
//! [`crate::run_mode`], [`crate::compare_mode`]); this file holds the navigation and the playback
//! wiring.
//!
//! **The UI never advances time itself.** Time moves only through `RunController`:
//! `frame(ticks_per_frame)` once per frame while running, `step()` for Step, `reset()` for Reset.
//! Playback speed only changes the number of ticks per frame. Replay of a finished run only moves
//! the replay cursor over the recording; it never computes anything.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gor_atlas::AtlasPack;
use gor_cli::{AssetRoot, demo};
use gor_core::ids::ExerciseId;
use gor_core::pack::PackError;
use gor_core::snapshot::{Selection, WorldSnapshot};
use gor_core::world::World;
use gor_exercise::{ExercisePack, list_exercises};
use gor_sim::RunController;
use gor_store::{FaultInjector, Store};
use gor_ui::run_ui::SavedRunEntry;
use gor_ui::{AtlasState, ExerciseListEntry, ExerciseStatus, PlaybackStatus, ReliefCache, UiAction, ViewMode, ViewState};

use crate::compare_mode::CompareSession;
use crate::edit::EditSession;
use crate::perf::{Measure, PerfRecorder};
use crate::profile_mode::ProfilesSession;
use crate::run_mode::{RunSession, SetupSession};
use crate::view3d::{ClientFactory, FrameInputs, Outcome, ThreeD};

/// Which screen is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Start,
    Atlas,
    Exercise,
    /// A pack could not be opened: names the asset and the remedy, with a Back button.
    Error,
}

/// What the opened exercise is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// The scenario editor (Stage 2). The exercise opens here.
    Edit,
    /// Vehicle profiles (Stage 3).
    Profiles,
    /// Plan a run: vehicles, profiles, waypoints, outages.
    RunSetup,
    /// The live run, then the replay of its recording.
    Run,
    /// Compare two saved runs, and export / import / rerun a bundle (Stage 4).
    Compare,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Edit, Mode::Profiles, Mode::RunSetup, Mode::Run, Mode::Compare];

    /// The button text of the mode bar.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Edit => "Edit",
            Mode::Profiles => "Profiles",
            Mode::RunSetup => "Run setup",
            Mode::Run => "Run",
            Mode::Compare => "Compare",
        }
    }

    /// The accessible name of the mode-bar button (and what scripts click).
    pub fn button_name(self) -> String {
        format!("Mode: {}", self.label())
    }

    /// A stable lowercase key (dump-state, scripts).
    pub fn key(self) -> &'static str {
        match self {
            Mode::Edit => "edit",
            Mode::Profiles => "profiles",
            Mode::RunSetup => "run_setup",
            Mode::Run => "run",
            Mode::Compare => "compare",
        }
    }
}

/// One line the mode bar shows until it is replaced (a save result, a refused action ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

impl Notice {
    pub fn info(text: impl Into<String>) -> Self {
        Self { text: text.into(), error: false }
    }
    pub fn error(text: impl Into<String>) -> Self {
        Self { text: text.into(), error: true }
    }
}

/// What the error screen says. Built only from failures: nothing here is ever a panic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorPanel {
    pub title: String,
    /// The asset inside the pack that is missing or damaged, when the failure is about one.
    pub asset: Option<String>,
    pub message: String,
    pub remedy: String,
}

impl ErrorPanel {
    /// From a pack failure. `what` is what the user was opening ("the exercise Ridge Road").
    pub fn from_pack_error(what: &str, e: &PackError) -> Self {
        let full = e.to_string();
        let message = full.split_once(" Remedy: ").map_or(full.as_str(), |(head, _)| head).trim().to_owned();
        let asset = e.asset().map(str::to_owned).or_else(|| {
            matches!(e, PackError::ManifestMissing { .. } | PackError::ManifestInvalid { .. }).then(|| "manifest.json".to_owned())
        });
        Self {
            title: format!("Cannot open {what}"),
            asset,
            message,
            remedy: e.remedy().to_owned(),
        }
    }

    pub fn other(title: impl Into<String>, message: impl Into<String>, remedy: impl Into<String>) -> Self {
        Self { title: title.into(), asset: None, message: message.into(), remedy: remedy.into() }
    }
}

/// Start-up options that matter to the state machine.
#[derive(Clone, Debug, Default)]
pub struct AppConfig {
    /// `--assets <dir>`.
    pub assets: Option<PathBuf>,
    /// `--profile-dir <dir>`: where per-user files go.
    pub profile_dir: Option<PathBuf>,
    /// `--no-3d`: 2D only; the worker is never started.
    pub no_3d: bool,
    /// Stop saves on purpose (tests; `None` reads `GOR_FAULT` like every other front end).
    pub faults: Option<FaultInjector>,
    /// `--area-tool <file>`: the `gor-area` program (default: found like the 3D worker).
    pub area_tool: Option<PathBuf>,
}

/// The default per-user data folder (`GOR_HOME`, else `%APPDATA%\gor`, ...): the same rule as
/// `gor-headless`, so both programs see the same revisions, profiles and runs.
pub fn default_profile_dir() -> PathBuf {
    gor_cli::home::default_profile_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The opened atlas and its view state. The pack is opened once and only read.
pub struct AtlasView {
    pub pack: AtlasPack,
    pub state: AtlasState,
}

/// One opened exercise.
pub struct ExerciseSession {
    pub id: ExerciseId,
    /// The installed baseline: only ever read.
    pub baseline: Arc<World>,
    /// The world of the Edit-mode preview run (the Stage 1 demonstration on the baseline).
    pub world: Arc<World>,
    /// The Edit-mode preview run. Real runs are made in [`Mode::Run`].
    pub controller: RunController,
    pub ticks_per_frame: u32,
    pub view: ViewState,
    pub relief: ReliefCache,
    pub mode: Mode,
    pub edit: EditSession,
    pub profiles: ProfilesSession,
    pub setup: SetupSession,
    pub run: Option<RunSession>,
    pub compare: CompareSession,
    /// The "Open saved run" list of the Run screen.
    pub saved_runs: Vec<SavedRunEntry>,
    pub notice: Option<Notice>,
    scene_key: (Mode, u64, u64),
    scene_epoch: u64,
}

/// `PlaybackStatus` over the run controller.
pub struct Playback<'a> {
    pub controller: &'a RunController,
    pub ticks_per_frame: u32,
}

impl PlaybackStatus for Playback<'_> {
    fn tick(&self) -> u64 {
        self.controller.engine().tick()
    }
    fn duration_ticks(&self) -> u64 {
        self.controller.engine().duration_ticks()
    }
    fn tick_ms(&self) -> u32 {
        self.controller.engine().snapshot().tick_ms
    }
    fn is_paused(&self) -> bool {
        self.controller.is_paused()
    }
    fn is_finished(&self) -> bool {
        self.controller.engine().is_finished()
    }
    fn ticks_per_frame(&self) -> u32 {
        self.ticks_per_frame
    }
}

impl ExerciseSession {
    pub fn new(id: ExerciseId, baseline: Arc<World>, controller: RunController, view: ViewState) -> Self {
        let mut session = Self {
            id,
            world: baseline.clone(),
            edit: EditSession::new(&baseline),
            baseline,
            controller,
            ticks_per_frame: 1,
            view,
            relief: ReliefCache::default(),
            mode: Mode::Edit,
            profiles: ProfilesSession::default(),
            setup: SetupSession::default(),
            run: None,
            compare: CompareSession::default(),
            saved_runs: Vec::new(),
            notice: None,
            scene_key: (Mode::Edit, 0, 0),
            scene_epoch: 0,
        };
        // Start the 3D camera over the first vehicle (view state only).
        if let Some(v) = session.snapshot().vehicles.first() {
            session.view.orbit.lookat_m = [v.pos.x_mm as f64 / 1000.0, v.pos.y_mm as f64 / 1000.0, v.pos.z_mm as f64 / 1000.0];
            session.view.orbit.distance_m = 220.0;
        }
        session
    }

    /// The Edit-mode preview run's snapshot.
    pub fn snapshot(&self) -> &WorldSnapshot {
        self.controller.engine().snapshot()
    }

    /// The Edit-mode preview run's tick.
    pub fn tick(&self) -> u64 {
        self.controller.engine().tick()
    }

    pub fn playback(&self) -> Playback<'_> {
        Playback { controller: &self.controller, ticks_per_frame: self.ticks_per_frame }
    }

    /// Whether the Edit-mode preview run is advancing by itself.
    pub fn is_running(&self) -> bool {
        !self.controller.is_paused() && !self.controller.engine().is_finished()
    }

    /// The tick the active run is at: the live run's, or the preview's.
    pub fn active_tick(&self) -> Option<u64> {
        match self.mode {
            Mode::Run => self.run.as_ref().map(RunSession::tick),
            Mode::Edit => Some(self.tick()),
            _ => None,
        }
    }

    /// The world the current mode draws: the draft, the run's, the compared variant's.
    pub fn displayed_world(&self) -> &World {
        match self.mode {
            Mode::Edit => self.edit.draft.current(),
            Mode::Run => self.run.as_ref().map_or(&self.edit.open_world, |r| &r.world),
            Mode::Compare => self.compare.loaded.as_ref().map_or(&self.edit.open_world, |l| &l.world),
            Mode::Profiles | Mode::RunSetup => &self.edit.open_world,
        }
    }

    /// The snapshot both views of the current mode show: the preview's in Edit mode, **the
    /// recorded snapshot at the replay cursor** in Run mode, the variant's recorded snapshot in
    /// Compare mode.
    pub fn displayed_snapshot(&self) -> &WorldSnapshot {
        match self.mode {
            Mode::Run => self.run.as_ref().and_then(RunSession::snapshot).unwrap_or_else(|| self.snapshot()),
            Mode::Compare => self.compare.recorded().unwrap_or_else(|| self.snapshot()),
            _ => self.snapshot(),
        }
    }

    /// Point the 3D camera at a vehicle (view state only; time is untouched).
    pub fn focus_3d_on(&mut self, selection: &Selection) {
        if let Selection::Vehicle(id) = selection
            && let Some(v) = self.displayed_snapshot().vehicle(id)
        {
            let at = [v.pos.x_mm as f64 / 1000.0, v.pos.y_mm as f64 / 1000.0, v.pos.z_mm as f64 / 1000.0];
            self.view.orbit.lookat_m = at;
        }
    }

    /// A number that changes whenever the world the 3D view must show is another one or was
    /// edited (so the worker gets a new scene).
    pub fn scene_epoch(&mut self) -> u64 {
        let key = (self.mode, self.edit.generation, self.run.as_ref().map_or(0, |r| r.generation));
        if key != self.scene_key {
            self.scene_key = key;
            self.scene_epoch += 1;
        }
        self.scene_epoch
    }

    /// Whether the app must keep drawing frames because something advances by itself.
    pub fn is_animating(&self) -> bool {
        match self.mode {
            Mode::Edit => self.is_running(),
            Mode::Run => self.run.as_ref().is_some_and(RunSession::is_animating),
            _ => false,
        }
    }

    /// Switch mode. Relief textures belong to the world that was drawn, so they are rebuilt.
    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            self.relief.clear();
            self.view.hover = None;
        }
    }

    /// Playback buttons act on the run the current mode shows.
    pub(crate) fn playback_action(&mut self, action: &UiAction) -> Result<(), String> {
        match self.mode {
            Mode::Run => {
                if let Some(run) = &mut self.run {
                    return run.playback_action(action);
                }
                Ok(())
            }
            Mode::Edit => {
                match action {
                    UiAction::Pause => self.controller.pause(),
                    UiAction::Resume => self.controller.resume(),
                    UiAction::Step => {
                        self.controller.step();
                    }
                    UiAction::Reset => self.controller.reset().map_err(|e| e.to_string())?,
                    _ => {}
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// The asset root, if one was found.
pub type AppAssets<'a> = Option<&'a AssetRoot>;

/// The app.
pub struct AppCore {
    pub config: AppConfig,
    pub(crate) assets: Result<AssetRoot, String>,
    /// The profile folder (revisions, drafts, profiles, plans, runs). `Err` carries why it could
    /// not be opened; the app stays up and says so wherever something needs it.
    pub store: Result<Store, String>,
    pub exercises: Vec<ExerciseListEntry>,
    pub screen: Screen,
    pub error: Option<ErrorPanel>,
    pub atlas: Option<AtlasView>,
    pub session: Option<ExerciseSession>,
    pub three_d: ThreeD,
    pub perf: PerfRecorder,
    /// `Exit` was requested (the window should close).
    pub exit_requested: bool,
    /// The `gor-area` client state (see `area_mode`).
    pub area: crate::area_mode::AreaMode,
}

/// Build the start-screen list: every listed pack is also verified, so a damaged pack is shown
/// as broken (with the asset and the remedy) before anyone tries to open it.
pub fn exercise_entries(assets: &AssetRoot) -> Vec<ExerciseListEntry> {
    entries_of(&assets.exercises_dir(), false)
}

/// The bundled exercises followed by the user's converted fields in `areas_dir` (`<profile>/areas`).
pub fn exercise_entries_with_fields(assets: &AssetRoot, areas_dir: &Path) -> Vec<ExerciseListEntry> {
    let mut v = exercise_entries(assets);
    v.extend(entries_of(areas_dir, true));
    v
}

fn entries_of(dir: &Path, user_field: bool) -> Vec<ExerciseListEntry> {
    list_exercises(dir)
        .into_iter()
        .map(|listing| match listing {
            Ok(l) => {
                let checked = ExercisePack::open(&l.root).and_then(|pack| pack.verify().map(|()| pack));
                match checked {
                    Ok(pack) => ExerciseListEntry {
                        id: l.exercise_id,
                        title: l.title,
                        kind: l.kind,
                        description: pack.manifest().description.clone(),
                        content_hash_short: gor_ui::format::short_hash(&l.content_hash).to_owned(),
                        status: ExerciseStatus::Ok,
                        user_field,
                    },
                    Err(e) => broken_entry(Some((l.exercise_id, l.title, l.kind)), &e, user_field),
                }
            }
            Err(e) => broken_entry(None, &e, user_field),
        })
        .collect()
}

fn pack_id_of(e: &PackError) -> &str {
    match e {
        PackError::ManifestMissing { pack, .. }
        | PackError::ManifestInvalid { pack, .. }
        | PackError::UnsupportedSchema { pack, .. }
        | PackError::WrongPackType { pack, .. }
        | PackError::MissingAsset { pack, .. }
        | PackError::CorruptAsset { pack, .. }
        | PackError::UnsafePath { pack, .. }
        | PackError::ContentHashMismatch { pack, .. }
        | PackError::Invalid { pack, .. } => &pack.pack_id,
    }
}

fn broken_entry(known: Option<(ExerciseId, String, gor_core::world::ExerciseKind)>, e: &PackError, user_field: bool) -> ExerciseListEntry {
    let panel = ErrorPanel::from_pack_error("this exercise", e);
    let (id, title, kind) = known.unwrap_or_else(|| {
        let id = ExerciseId::new(pack_id_of(e)).unwrap_or_else(|_| ExerciseId::new("unreadable-pack").expect("valid id"));
        (id.clone(), id.to_string(), gor_core::world::ExerciseKind::Authored)
    });
    let reason = match &panel.asset {
        Some(asset) if !panel.message.contains(asset.as_str()) => format!("{} (asset: {asset})", panel.message),
        _ => panel.message.clone(),
    };
    ExerciseListEntry {
        id,
        title,
        kind,
        description: String::new(),
        content_hash_short: String::new(),
        status: ExerciseStatus::Broken { reason, remedy: panel.remedy },
        user_field,
    }
}

/// Open the profile folder the way `gor-headless` does (and install the builtin profiles once).
fn open_store(config: &AppConfig) -> Result<Store, String> {
    let dir = gor_cli::home::resolve(config.profile_dir.as_deref())?;
    let opened = match config.faults {
        Some(faults) => Store::open_with(&dir, faults),
        None => Store::open(&dir),
    };
    let store = opened.map_err(|e| format!("cannot open the profile directory {}: {}", dir.display(), gor_cli::home::store_message(&e)))?;
    store
        .install_builtin_profiles()
        .map_err(|e| format!("cannot install the builtin profiles in {}: {}", dir.display(), gor_cli::home::store_message(&e)))?;
    Ok(store)
}

impl AppCore {
    /// `factory` builds the 3D client the first time a 3D view is visible; it is ignored (and
    /// never called) with `--no-3d`.
    pub fn new(config: AppConfig, factory: ClientFactory) -> Self {
        let assets = AssetRoot::discover(config.assets.as_deref()).map_err(|e| e.to_string());
        let assets = match gor_cli::home::resolve(config.profile_dir.as_deref()) {
            Ok(home) => assets.map(|a| a.with_fields_dir(home.join("areas"))),
            Err(_) => assets,
        };
        let areas = gor_cli::home::resolve(config.profile_dir.as_deref()).ok().map(|d| d.join("areas"));
        let exercises = assets.as_ref().map(|a| match &areas {
            Some(dir) => exercise_entries_with_fields(a, dir),
            None => exercise_entries(a),
        });
        let exercises = exercises.unwrap_or_default();
        let store = open_store(&config);
        let mut core = Self {
            three_d: ThreeD::new((!config.no_3d).then_some(factory)),
            config,
            assets: assets.clone(),
            store,
            exercises,
            screen: Screen::Start,
            error: None,
            atlas: None,
            session: None,
            perf: PerfRecorder::default(),
            exit_requested: false,
            area: crate::area_mode::AreaMode::new(),
        };
        if let Err(message) = &assets {
            core.fail(ErrorPanel::other(
                "The bundled assets were not found",
                message.split(" Remedy: ").next().unwrap_or(message).to_owned(),
                message.split_once(" Remedy: ").map_or("Pass --assets <dir> or set GOR_ASSETS.", |(_, r)| r).to_owned(),
            ));
        } else if let Err(message) = &core.store {
            // The app stays up: browsing and the preview still work, saving says why it cannot.
            let panel = ErrorPanel::other(
                "The profile folder could not be opened",
                message.split(". Remedy:").next().unwrap_or(message).to_owned(),
                message.split_once("Remedy: ").map_or("Pass --profile-dir <dir> with a writable folder.", |(_, r)| r).to_owned(),
            );
            core.fail(panel);
        }
        core
    }

    /// The asset root, if one was found.
    pub fn asset_root(&self) -> Option<&AssetRoot> {
        self.assets.as_ref().ok()
    }

    pub(crate) fn fail(&mut self, panel: ErrorPanel) {
        self.error = Some(panel);
        self.screen = Screen::Error;
    }

    /// Apply one action from a screen, the 3D worker or a script.
    pub fn apply(&mut self, action: UiAction, now: Instant) {
        match action {
            UiAction::Pause | UiAction::Resume | UiAction::Step | UiAction::Reset => {
                let failure = self.session.as_mut().and_then(|s| s.playback_action(&action).err());
                if let Some(e) = failure {
                    self.fail(ErrorPanel::other("The run could not be reset", e, "Go back and open the exercise again."));
                }
            }
            UiAction::SetTicksPerFrame(n) => {
                if let Some(s) = &mut self.session {
                    s.ticks_per_frame = n.max(1);
                }
            }
            UiAction::Select(selection) => {
                if let Some(s) = &mut self.session {
                    if let Some(sel) = &selection {
                        s.focus_3d_on(sel);
                    }
                    s.view.apply(&UiAction::Select(selection));
                }
            }
            UiAction::SetView(mode) => {
                if let Some(s) = &mut self.session {
                    let was = s.view.mode;
                    s.view.apply(&UiAction::SetView(mode));
                    match (was.shows_3d(), mode.shows_3d()) {
                        (false, true) => self.perf.begin(Measure::SwitchTo3d, now),
                        (true, false) => self.perf.begin(Measure::SwitchTo2d, now),
                        _ => {}
                    }
                }
            }
            UiAction::Pick3d { norm_x, norm_y } => self.three_d.pick(norm_x, norm_y),
            UiAction::Retry3d => self.three_d.retry(),
            UiAction::OpenAtlas => {
                self.perf.begin(Measure::StartToAtlas, now);
                self.open_atlas();
            }
            UiAction::BackToStart => {
                self.session = None;
                self.error = None;
                self.screen = Screen::Start;
            }
            UiAction::OpenExercise(id) => {
                self.perf.begin(Measure::OpenExercise, now);
                self.open_exercise(&id);
            }
            UiAction::Exit => self.exit_requested = true,
            UiAction::AtlasSelect(_) => {} // the atlas screen already applied it to its own state
        }
    }

    /// Open the regional atlas (once; later visits reuse the opened pack).
    pub fn open_atlas(&mut self) {
        self.session = None;
        if self.atlas.is_none() {
            let dir = match &self.assets {
                Ok(a) => a.atlas_dir(),
                Err(_) => return self.fail(ErrorPanel::other("The regional atlas cannot be opened", "the bundled assets were not found", "Pass --assets <dir>.")),
            };
            match AtlasPack::open(&dir) {
                Ok(pack) => {
                    let state = AtlasState::new(&pack);
                    self.atlas = Some(AtlasView { pack, state });
                }
                Err(e) => return self.fail(ErrorPanel::from_pack_error("the regional atlas", &e)),
            }
        }
        self.error = None;
        self.screen = Screen::Atlas;
    }

    /// Open an exercise: verify and load its world, build the preview run (paused at tick 0), the
    /// editor on a clean draft of the baseline, and a fresh view with nothing selected.
    pub fn open_exercise(&mut self, id: &ExerciseId) {
        let areas = self.profile_dir().join("areas");
        let dir = match &self.assets {
            Ok(a) => {
                let bundled = a.exercise_dir(id.as_str());
                if bundled.is_dir() || !areas.join(id.as_str()).is_dir() { bundled } else { areas.join(id.as_str()) }
            }
            Err(_) => return self.fail(ErrorPanel::other("The exercise cannot be opened", "the bundled assets were not found", "Pass --assets <dir>.")),
        };
        let what = format!("the exercise {id}");
        let world = match ExercisePack::open(&dir).and_then(|pack| pack.load_world()) {
            Ok(w) => Arc::new(w),
            Err(e) => return self.fail(ErrorPanel::from_pack_error(&what, &e)),
        };
        let engine = match demo::stage1_engine(world.clone()) {
            Ok(e) => e,
            Err(e) => {
                return self.fail(ErrorPanel::other(
                    format!("Cannot start the run of {what}"),
                    e.to_string(),
                    "Restore the pack from the release archive or a clean checkout.",
                ));
            }
        };
        let controller = RunController::new(engine);
        let mut view = ViewState::default();
        if self.config.no_3d {
            view.mode = ViewMode::TwoD;
        }
        let mut session = ExerciseSession::new(id.clone(), world, controller, view);
        session.relief.clear();
        match &self.store {
            Ok(store) => crate::edit::on_open(&mut session, store),
            Err(why) => session.notice = Some(Notice::error(format!("Saving is not available: {why}"))),
        }
        self.three_d.reset_for_new_exercise();
        self.session = Some(session);
        self.error = None;
        self.screen = Screen::Exercise;
    }

    /// One frame of simulation: while running, advance `ticks_per_frame` ticks through the
    /// controller (Edit: the preview; Run: the live run) or move the replay cursor. Returns
    /// whether the app must keep drawing frames.
    pub fn advance_frame(&mut self) -> bool {
        if self.screen != Screen::Exercise {
            return false;
        }
        let Some(s) = &mut self.session else { return false };
        let tpf = s.ticks_per_frame;
        match s.mode {
            Mode::Edit => {
                s.controller.frame(tpf);
                s.is_running()
            }
            Mode::Run => s.run.as_mut().is_some_and(|r| r.advance(tpf)),
            _ => false,
        }
    }

    /// The tick of the active run (Edit: the preview; Run: the live run), if any.
    pub fn tick(&self) -> Option<u64> {
        self.session.as_ref().and_then(ExerciseSession::active_tick)
    }

    /// The mode of the opened exercise, if one is open.
    pub fn mode(&self) -> Option<Mode> {
        self.session.as_ref().map(|s| s.mode)
    }

    /// Per frame, in Edit and Run mode: show the 3D worker the world and the snapshot of the mode
    /// (the edited draft; the **recorded snapshot at the replay cursor**).
    pub fn update_3d(&mut self, pixels_per_point: f32, now: Instant) -> Option<Outcome> {
        if self.screen != Screen::Exercise {
            return None;
        }
        let s = self.session.as_mut()?;
        if !matches!(s.mode, Mode::Edit | Mode::Run) {
            return None;
        }
        let epoch = s.scene_epoch();
        let s = &*s;
        Some(self.three_d.update(&FrameInputs {
            world: s.displayed_world(),
            snapshot: s.displayed_snapshot(),
            view: &s.view,
            pixels_per_point,
            now,
            world_epoch: epoch,
        }))
    }

    /// Where the profile folder is (created when the store is opened).
    pub fn profile_dir(&self) -> PathBuf {
        match &self.store {
            Ok(store) => store.root().to_path_buf(),
            Err(_) => self.config.profile_dir.clone().unwrap_or_else(default_profile_dir),
        }
    }

    /// Where a file named `name` goes when the user gave no explicit path.
    pub fn profile_file(&self, name: &str) -> PathBuf {
        self.profile_dir().join(name)
    }

    /// Stop the 3D worker (app exit).
    pub fn shutdown(&mut self) {
        self.three_d.shutdown();
    }
}

/// Create the folder for `path` if needed.
pub fn ensure_parent(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view3d::testing::{FakeClient, FakeLog};
    use crate::view3d::{FrameInputs, View3dClient};
    use gor_cli::commands::{StateFormat, state};
    use gor_core::canon::to_canonical_string;
    use std::sync::Mutex;

    fn factory(log: &Arc<Mutex<FakeLog>>) -> ClientFactory {
        let log = log.clone();
        Box::new(move || Box::new(FakeClient::new(log.clone())) as Box<dyn View3dClient>)
    }

    /// An app over its own temporary profile folder (a test never touches the user's).
    struct Env {
        core: AppCore,
        _tmp: Option<tempfile::TempDir>,
    }

    impl std::ops::Deref for Env {
        type Target = AppCore;
        fn deref(&self) -> &AppCore {
            &self.core
        }
    }

    impl std::ops::DerefMut for Env {
        fn deref_mut(&mut self) -> &mut AppCore {
            &mut self.core
        }
    }

    fn core_with(mut config: AppConfig) -> (Env, Arc<Mutex<FakeLog>>) {
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let tmp = config.profile_dir.is_none().then(|| tempfile::tempdir().unwrap());
        if let Some(t) = &tmp {
            config.profile_dir = Some(t.path().to_path_buf());
        }
        (Env { core: AppCore::new(config, factory(&log)), _tmp: tmp }, log)
    }

    fn core() -> (Env, Arc<Mutex<FakeLog>>) {
        core_with(AppConfig::default())
    }

    fn ridge_road() -> ExerciseId {
        ExerciseId::new("ridge-road").unwrap()
    }

    fn open_ridge_road(core: &mut AppCore) {
        core.apply(UiAction::OpenExercise(ridge_road()), Instant::now());
        assert_eq!(core.screen, Screen::Exercise, "{:?}", core.error);
    }

    fn drone() -> Selection {
        Selection::parse("vehicle:drone-1").unwrap()
    }

    fn headless_json(ticks: u64) -> String {
        let assets = AssetRoot::discover(None).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(state(&assets, "ridge-road", ticks, StateFormat::Json, &mut out, &mut err), 0, "{}", String::from_utf8_lossy(&err));
        String::from_utf8(out).unwrap().trim().to_owned()
    }

    #[test]
    fn the_start_screen_lists_ridge_road_as_openable() {
        let (core, _) = core();
        assert_eq!(core.screen, Screen::Start);
        let entry = core.exercises.iter().find(|e| e.id == ridge_road()).expect("Ridge Road is listed");
        assert_eq!(entry.status, ExerciseStatus::Ok);
        assert_eq!(entry.title, "Ridge Road");
    }

    #[test]
    fn start_atlas_back_start_exercise() {
        let (mut core, log) = core();
        let now = Instant::now();
        core.apply(UiAction::OpenAtlas, now);
        assert_eq!(core.screen, Screen::Atlas, "{:?}", core.error);
        assert!(core.atlas.is_some() && core.session.is_none());
        core.apply(UiAction::BackToStart, now);
        assert_eq!(core.screen, Screen::Start);
        open_ridge_road(&mut core);
        let s = core.session.as_ref().unwrap();
        assert_eq!(s.tick(), 0, "a new run starts at tick 0");
        assert!(s.controller.is_paused(), "and paused");
        assert!(s.view.selection.is_none(), "with nothing selected");
        assert!(s.view.fit_pending, "and the first frame fits the road");
        assert!(!core.three_d.has_client() && log.lock().unwrap().jobs.is_empty(), "no 3D work before a 3D view is shown");
        core.apply(UiAction::BackToStart, now);
        assert_eq!(core.screen, Screen::Start);
        assert!(core.session.is_none());
    }

    #[test]
    fn the_atlas_is_opened_once() {
        let (mut core, _) = core();
        core.apply(UiAction::OpenAtlas, Instant::now());
        let first = core.atlas.as_ref().unwrap().pack.manifest().content_hash.clone();
        core.apply(UiAction::BackToStart, Instant::now());
        core.apply(UiAction::OpenAtlas, Instant::now());
        assert_eq!(core.atlas.as_ref().unwrap().pack.manifest().content_hash, first);
    }

    #[test]
    fn step_moves_exactly_one_tick_and_only_when_asked() {
        let (mut core, _) = core();
        open_ridge_road(&mut core);
        let now = Instant::now();
        // Paused: frames do not move time.
        for _ in 0..10 {
            assert!(!core.advance_frame());
        }
        assert_eq!(core.tick(), Some(0));
        core.apply(UiAction::Select(Some(drone())), now);
        core.apply(UiAction::Step, now);
        assert_eq!(core.tick(), Some(1));
        core.apply(UiAction::Step, now);
        assert_eq!(core.tick(), Some(2));
        assert_eq!(core.session.as_ref().unwrap().view.selection, Some(drone()));
        // The position after one step is the headless runner's, to the millimetre.
        let mut fresh = core_with(AppConfig::default()).0;
        open_ridge_road(&mut fresh);
        fresh.apply(UiAction::Step, now);
        let ours = to_canonical_string(fresh.session.as_ref().unwrap().snapshot()).unwrap();
        assert_eq!(ours, headless_json(1));
    }

    #[test]
    fn pause_and_resume_gate_the_frames_and_reset_returns_to_tick_zero() {
        let (mut core, _) = core();
        open_ridge_road(&mut core);
        let now = Instant::now();
        core.apply(UiAction::Resume, now);
        assert!(core.advance_frame(), "running keeps the app drawing");
        assert!(core.advance_frame());
        assert_eq!(core.tick(), Some(2));
        core.apply(UiAction::Pause, now);
        assert!(!core.advance_frame());
        assert_eq!(core.tick(), Some(2), "paused: nothing moves");
        core.apply(UiAction::Resume, now);
        core.advance_frame();
        assert_eq!(core.tick(), Some(3));
        core.apply(UiAction::Reset, now);
        let s = core.session.as_ref().unwrap();
        assert_eq!(s.tick(), 0);
        assert!(s.controller.is_paused(), "a reset run waits");
        assert_eq!(s.snapshot().digest(), headless_digest(0));
    }

    fn headless_digest(ticks: u64) -> String {
        let snap: gor_core::snapshot::WorldSnapshot = serde_json::from_str(&headless_json(ticks)).unwrap();
        snap.digest()
    }

    #[test]
    fn speed_changes_the_ticks_per_frame_not_what_a_tick_contains() {
        let now = Instant::now();
        let run = |tpf: u32, frames: u32| {
            let (mut core, _) = core();
            open_ridge_road(&mut core);
            core.apply(UiAction::SetTicksPerFrame(tpf), now);
            core.apply(UiAction::Resume, now);
            for _ in 0..frames {
                core.advance_frame();
            }
            let s = core.session.as_ref().unwrap();
            (s.tick(), s.snapshot().digest())
        };
        let slow = run(1, 50);
        let fast = run(5, 10);
        let faster = run(10, 5);
        assert_eq!(slow.0, 50);
        assert_eq!(fast, slow, "5 x 10 frames is the same 50 ticks, with identical content");
        assert_eq!(faster, slow);
        assert_eq!(slow.1, headless_digest(50));
    }

    #[test]
    fn the_app_and_the_headless_runner_agree_after_100_ticks() {
        let (mut core, _) = core();
        open_ridge_road(&mut core);
        let now = Instant::now();
        core.apply(UiAction::SetTicksPerFrame(10), now);
        core.apply(UiAction::Resume, now);
        for _ in 0..10 {
            core.advance_frame();
        }
        let s = core.session.as_ref().unwrap();
        assert_eq!(s.tick(), 100);
        assert_eq!(to_canonical_string(s.snapshot()).unwrap(), headless_json(100));
        // Same inputs, same events: the run record digests match too.
        let assets = AssetRoot::discover(None).unwrap();
        let world = Arc::new(ExercisePack::open(&assets.exercise_dir("ridge-road")).unwrap().load_world().unwrap());
        let mut engine = demo::stage1_engine(world).unwrap();
        while engine.tick() < 100 {
            engine.advance().unwrap();
        }
        assert_eq!(s.controller.engine().events().digest(), engine.events().digest());
    }

    #[test]
    fn selecting_the_drone_points_the_3d_camera_at_it() {
        let (mut core, _) = core();
        open_ridge_road(&mut core);
        core.apply(UiAction::Select(Some(drone())), Instant::now());
        let s = core.session.as_ref().unwrap();
        assert_eq!(s.view.selection, Some(drone()));
        let v = &s.snapshot().vehicles[0];
        assert_eq!(s.view.orbit.lookat_m[0], v.pos.x_mm as f64 / 1000.0);
        assert_eq!(s.view.orbit.lookat_m[1], v.pos.y_mm as f64 / 1000.0);
    }

    /// A copy of the installed assets with one terrain chunk deleted.
    fn broken_copy(file_to_delete: &str) -> (tempfile::TempDir, PathBuf) {
        let src = AssetRoot::discover(None).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        copy_dir(src.root(), tmp.path());
        let victim = tmp.path().join(file_to_delete);
        assert!(victim.is_file(), "{} should exist in the copy", victim.display());
        std::fs::remove_file(&victim).unwrap();
        let path = tmp.path().to_path_buf();
        (tmp, path)
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    fn some_chunk_of(exercise_dir: &Path) -> String {
        let terrain = exercise_dir.join("terrain");
        let name = std::fs::read_dir(&terrain).unwrap().filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).min().unwrap();
        format!("terrain/{name}")
    }

    #[test]
    fn a_broken_exercise_pack_gives_an_error_panel_that_names_the_asset_and_the_remedy() {
        let installed = AssetRoot::discover(None).unwrap();
        let chunk = some_chunk_of(&installed.exercise_dir("ridge-road"));
        let (_tmp, root) = broken_copy(&format!("exercises/ridge-road/{chunk}"));
        let before = std::fs::read(root.join("exercises/ridge-road/manifest.json")).unwrap();
        let (mut core, _) = core_with(AppConfig { assets: Some(root.clone()), ..Default::default() });

        // The start screen already shows the pack as broken, with a reason and a remedy.
        let entry = core.exercises.iter().find(|e| e.id == ridge_road()).unwrap();
        match &entry.status {
            ExerciseStatus::Broken { reason, remedy } => {
                assert!(reason.contains("terrain/"), "names the asset: {reason}");
                assert!(remedy.contains("restore the pack"), "{remedy}");
            }
            other => panic!("expected a broken entry, got {other:?}"),
        }
        // Opening it anyway ends in the error screen, never in a panic.
        core.apply(UiAction::OpenExercise(ridge_road()), Instant::now());
        assert_eq!(core.screen, Screen::Error);
        let panel = core.error.clone().unwrap();
        assert!(panel.asset.as_deref().is_some_and(|a| a.starts_with("terrain/")), "{panel:?}");
        assert!(panel.message.contains("missing"), "{panel:?}");
        assert!(panel.remedy.contains("restore the pack") && panel.remedy.contains("not modified"), "{panel:?}");
        assert!(core.session.is_none());
        // Back returns to the start screen; the installed pack was only read.
        core.apply(UiAction::BackToStart, Instant::now());
        assert_eq!(core.screen, Screen::Start);
        assert_eq!(std::fs::read(root.join("exercises/ridge-road/manifest.json")).unwrap(), before, "packs are only read");
    }

    #[test]
    fn a_broken_atlas_pack_gives_an_error_panel_too() {
        let installed = AssetRoot::discover(None).unwrap();
        let dir = installed.atlas_dir();
        let victim = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n != "manifest.json" && dir.join(n).is_file()).unwrap();
        let (_tmp, root) = broken_copy(&format!("atlas/ukraine-region/{victim}"));
        let (mut core, _) = core_with(AppConfig { assets: Some(root), ..Default::default() });
        core.apply(UiAction::OpenAtlas, Instant::now());
        assert_eq!(core.screen, Screen::Error);
        let panel = core.error.clone().unwrap();
        assert_eq!(panel.asset.as_deref(), Some(victim.as_str()));
        assert!(panel.remedy.contains("restore the pack"), "{panel:?}");
        core.apply(UiAction::BackToStart, Instant::now());
        assert_eq!(core.screen, Screen::Start);
    }

    #[test]
    fn missing_assets_are_an_error_panel_not_a_crash() {
        let tmp = tempfile::tempdir().unwrap();
        let (core, _) = core_with(AppConfig { assets: Some(tmp.path().to_path_buf()), ..Default::default() });
        assert_eq!(core.screen, Screen::Error);
        let panel = core.error.as_ref().unwrap();
        assert!(panel.message.contains("not found") && panel.remedy.contains("--assets"), "{panel:?}");
        assert!(core.exercises.is_empty());
    }

    #[test]
    fn no_3d_never_constructs_the_client_even_when_the_3d_view_is_shown() {
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let built = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counter = built.clone();
        let factory: ClientFactory = Box::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::new(FakeClient::new(log.clone()))
        });
        let tmp = tempfile::tempdir().unwrap();
        let mut core = AppCore::new(AppConfig { no_3d: true, profile_dir: Some(tmp.path().to_path_buf()), ..Default::default() }, factory);
        open_ridge_road(&mut core);
        let s = core.session.as_mut().unwrap();
        assert_eq!(s.view.mode, ViewMode::TwoD, "2D only by default");
        core.apply(UiAction::SetView(ViewMode::Split), Instant::now());
        let s = core.session.as_mut().unwrap();
        s.view.view3d_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0)));
        let s = core.session.as_ref().unwrap();
        for _ in 0..3 {
            core.three_d.update(&FrameInputs {
                world: &s.world,
                snapshot: s.snapshot(),
                view: &s.view,
                pixels_per_point: 1.0,
                now: Instant::now(),
                world_epoch: 0,
            });
        }
        core.apply(UiAction::Retry3d, Instant::now());
        assert_eq!(built.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(!core.three_d.has_client());
        assert!(matches!(core.three_d.panel.status, gor_ui::View3dStatus::Unavailable { .. }), "the 3D panel explains why");
    }

    #[test]
    fn exit_is_a_request_not_a_process_exit() {
        let (mut core, _) = core();
        core.apply(UiAction::Exit, Instant::now());
        assert!(core.exit_requested);
    }
}
