//! The host's side of the 3D view, independent of how frames are produced.
//!
//! * [`View3dClient`] is what the app needs from the 3D worker: send a render job, send a pick,
//!   retry, poll for events. The real implementation is [`crate::worker_client::WorkerClient`];
//!   tests use [`testing::FakeClient`].
//! * [`ThreeD`] decides **when** to ask for a frame: only while a 3D view is visible, only when
//!   something that changes the picture changed (tick, camera, selection, size, scene), with
//!   window resizes debounced. An idle app sends nothing and costs nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::ColorImage;
use gor_core::canon::to_canonical_string;
use gor_core::geom::PointMm;
use gor_core::ids::{EntityId, VehicleId};
use gor_core::scene3d::{OrbitCamera, Scene3dFrame, SceneNeighbourhood};
use gor_core::snapshot::{Selection, WorldSnapshot};
use gor_core::world::World;
use gor_ui::{UiAction, View3dImage, View3dPanelState, View3dStatus, ViewState};
use gor_wire::{FaultReport, PickKind, PickReply};

use crate::scene_build;

/// How long a window size must stay the same before the 3D view is re-rendered at it.
pub const RESIZE_DEBOUNCE: Duration = Duration::from_millis(150);

/// Everything the worker needs for one picture.
#[derive(Clone, Debug)]
pub struct RenderJob {
    /// Increases with every job; echoed back with the frame.
    pub serial: u64,
    /// The scene around the camera. The client sends it to the worker only when its revision
    /// differs from the one the worker already has.
    pub scene: Arc<SceneNeighbourhood>,
    /// The map layers and the photograph window around the scene and the ground look (all empty
    /// for packs without them), sent with it: the worker paints the terrain texture and places
    /// trees from them once per scene revision.
    pub extras: Arc<scene_build::SceneExtras>,
    /// Canonical JSON of the one snapshot both views show.
    pub snapshot_json: String,
    pub camera: OrbitCamera,
    /// Pixels.
    pub size_px: [u32; 2],
    /// A `Selection::key()`.
    pub selection: Option<String>,
}

/// A decoded picture and what the worker says about it.
#[derive(Clone, Debug)]
pub struct FrameEvent {
    pub serial: u64,
    pub image: ColorImage,
    pub frame: Scene3dFrame,
    /// Request written to reply decoded, milliseconds.
    pub round_trip_ms: f64,
}

/// What a client reports back.
#[derive(Clone, Debug)]
pub enum View3dEvent {
    /// The worker started and answered `Hello`; `description` names the GL driver.
    Ready { description: String },
    Frame(Box<FrameEvent>),
    Picked(PickReply),
    /// The 3D view cannot run (the app stays up; Retry starts a new attempt).
    Unavailable(FaultReport),
}

/// The 3D worker, from the app's side. All calls return immediately.
pub trait View3dClient: Send {
    /// Queue a picture. Jobs not yet started are superseded by the newest.
    fn render(&mut self, job: RenderJob);
    /// Pick at normalised image coordinates, using the last rendered picture.
    fn pick(&mut self, norm_x: f64, norm_y: f64);
    /// Start a new worker after a fault.
    fn retry(&mut self);
    /// Everything that happened since the last call.
    fn poll(&mut self) -> Vec<View3dEvent>;
    /// Stop the worker and wait for it (briefly).
    fn shutdown(&mut self);
    /// Peak working set of the worker process, if known.
    fn worker_peak_working_set(&self) -> Option<u64> {
        None
    }
}

/// How the app obtains a client. Called at most once per app run, and never with `--no-3d`.
pub type ClientFactory = Box<dyn FnMut() -> Box<dyn View3dClient>>;

enum Policy {
    /// `--no-3d`: no worker, ever.
    Disabled,
    Lazy(ClientFactory),
}

/// What changes the picture. Equal keys mean the worker has nothing new to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RenderKey {
    tick: u64,
    size: [u32; 2],
    camera: [u64; 6],
    selection: Option<String>,
    scene_revision: u64,
    generation: u64,
}

fn camera_bits(c: &OrbitCamera) -> [u64; 6] {
    [
        c.lookat_m[0].to_bits(),
        c.lookat_m[1].to_bits(),
        c.lookat_m[2].to_bits(),
        c.distance_m.to_bits(),
        c.azimuth_deg.to_bits(),
        c.elevation_deg.to_bits(),
    ]
}

/// Counters for the perf record and the tests.
#[derive(Clone, Debug, Default)]
pub struct ThreeDStats {
    pub render_jobs: u64,
    pub scenes_built: u64,
    pub frames: u64,
    pub clients_created: u64,
    pub first_frame_at: Option<Instant>,
    pub started_at: Option<Instant>,
}

/// What [`ThreeD::update`] needs from the current frame.
pub struct FrameInputs<'a> {
    pub world: &'a World,
    pub snapshot: &'a WorldSnapshot,
    pub view: &'a ViewState,
    pub pixels_per_point: f32,
    pub now: Instant,
    /// Changes whenever the world being shown is another one or was edited: the scene around
    /// the camera is then cut again and sent to the worker (`LoadScene` with a new revision).
    pub world_epoch: u64,
}

/// What [`ThreeD::update`] asks the host to do.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Actions produced by worker answers (a pick becomes a `Select`).
    pub actions: Vec<UiAction>,
    /// Draw another frame now (the layout is not known yet).
    pub repaint: bool,
    /// Draw another frame after this long (a resize is settling).
    pub repaint_after: Option<Duration>,
}

/// The 3D side of the app: panel state, scene, and the render-on-change policy.
pub struct ThreeD {
    policy: Policy,
    client: Option<Box<dyn View3dClient>>,
    /// What the 3D panel shows (status, uploaded image, latest frame).
    pub panel: View3dPanelState,
    /// The raw reason behind an `Unavailable` status, for the Details expander.
    pub details: Option<FaultReport>,
    /// A decoded picture the GUI has not uploaded yet.
    new_image: Option<ColorImage>,
    scene: Option<Arc<SceneNeighbourhood>>,
    /// The map layers and photograph cut for `scene`, with the ground look it was cut with.
    scene_extras: Arc<scene_build::SceneExtras>,
    scene_centre: Option<PointMm>,
    /// The `world_epoch` the scene was cut for.
    world_epoch: u64,
    next_revision: u64,
    last_key: Option<RenderKey>,
    generation: u64,
    sent_size: Option<[u32; 2]>,
    pending_size: Option<([u32; 2], Instant)>,
    unknown_size_frames: u32,
    serial: u64,
    /// Frames of jobs older than this are from before a Retry or a new exercise and are dropped.
    min_serial: u64,
    pub stats: ThreeDStats,
}

impl ThreeD {
    /// `factory` is `None` for `--no-3d`.
    pub fn new(factory: Option<ClientFactory>) -> Self {
        Self {
            policy: factory.map_or(Policy::Disabled, Policy::Lazy),
            client: None,
            panel: View3dPanelState::default(),
            details: None,
            new_image: None,
            scene: None,
            scene_extras: Arc::default(),
            scene_centre: None,
            world_epoch: 0,
            next_revision: 1,
            last_key: None,
            generation: 0,
            sent_size: None,
            pending_size: None,
            unknown_size_frames: 0,
            serial: 0,
            min_serial: 0,
            stats: ThreeDStats::default(),
        }
    }

    /// Whether `--no-3d` is in force.
    pub fn is_disabled(&self) -> bool {
        matches!(self.policy, Policy::Disabled)
    }

    /// Whether a client (and so a worker) has been created.
    pub fn has_client(&self) -> bool {
        self.client.is_some()
    }

    /// A newly decoded picture to upload as a texture (taken once).
    pub fn take_new_image(&mut self) -> Option<ColorImage> {
        self.new_image.take()
    }

    /// The GUI uploaded the picture: tell the panel which texture to draw.
    pub fn set_uploaded(&mut self, image: View3dImage) {
        self.panel.image = Some(image);
    }

    /// Forget everything about the previous exercise (the worker, if any, stays up).
    pub fn reset_for_new_exercise(&mut self) {
        self.scene = None;
        self.scene_centre = None;
        self.last_key = None;
        self.sent_size = None;
        self.pending_size = None;
        self.unknown_size_frames = 0;
        self.generation += 1;
        self.min_serial = self.serial + 1;
        self.panel.frame = None;
        self.new_image = None;
        self.panel.image = None;
        if self.client.is_some() && !matches!(self.panel.status, View3dStatus::Unavailable { .. }) {
            self.panel.status = View3dStatus::Starting;
        }
    }

    /// `Retry3d`: start a new worker.
    pub fn retry(&mut self) {
        if self.is_disabled() {
            return;
        }
        self.details = None;
        self.panel.status = View3dStatus::Starting;
        self.panel.frame = None;
        self.last_key = None;
        self.sent_size = None;
        self.generation += 1;
        self.min_serial = self.serial + 1;
        match &mut self.client {
            Some(client) => client.retry(),
            None => self.ensure_client(),
        }
    }

    /// `Pick3d`.
    pub fn pick(&mut self, norm_x: f32, norm_y: f32) {
        if let Some(client) = &mut self.client {
            client.pick(f64::from(norm_x), f64::from(norm_y));
        }
    }

    /// Stop the worker (app exit).
    pub fn shutdown(&mut self) {
        if let Some(mut client) = self.client.take() {
            client.shutdown();
        }
    }

    /// Peak working set of the worker process, if it is known.
    pub fn worker_peak_working_set(&self) -> Option<u64> {
        self.client.as_ref().and_then(|c| c.worker_peak_working_set())
    }

    fn ensure_client(&mut self) {
        if self.client.is_some() {
            return;
        }
        if let Policy::Lazy(factory) = &mut self.policy {
            self.client = Some(factory());
            self.stats.clients_created += 1;
            self.stats.started_at = Some(Instant::now());
            self.panel.status = View3dStatus::Starting;
        }
    }

    fn drain(&mut self, out: &mut Outcome) {
        let Some(client) = &mut self.client else { return };
        for event in client.poll() {
            match event {
                View3dEvent::Ready { .. } => {
                    if matches!(self.panel.status, View3dStatus::Starting) {
                        self.panel.status = View3dStatus::Ready;
                    }
                }
                View3dEvent::Frame(f) => {
                    let f = *f;
                    // A frame of an older generation (before a Retry or a new exercise) is stale.
                    if f.serial < self.min_serial || matches!(self.panel.status, View3dStatus::Unavailable { .. }) {
                        continue;
                    }
                    self.stats.frames += 1;
                    self.stats.first_frame_at.get_or_insert_with(Instant::now);
                    self.panel.status = View3dStatus::Ready;
                    self.panel.frame = Some(f.frame);
                    self.new_image = Some(f.image);
                }
                View3dEvent::Picked(reply) => out.actions.push(UiAction::Select(selection_of(&reply))),
                View3dEvent::Unavailable(report) => {
                    self.panel.status =
                        View3dStatus::Unavailable { reason: report.summary.clone(), remedy: report.remedy.clone() };
                    self.panel.frame = None;
                    self.panel.image = None;
                    self.new_image = None;
                    self.details = Some(report);
                    self.last_key = None;
                }
            }
        }
    }

    /// Called once per frame, before the screen is drawn.
    pub fn update(&mut self, inp: &FrameInputs<'_>) -> Outcome {
        let mut out = Outcome::default();
        self.drain(&mut out);
        if !inp.view.mode.shows_3d() {
            self.unknown_size_frames = 0;
            return out;
        }
        if self.is_disabled() {
            if !matches!(self.panel.status, View3dStatus::Unavailable { .. }) {
                let report = FaultReport::new(
                    "3D is switched off",
                    "gor was started with --no-3d, so no 3D worker is ever started",
                    "Start gor without --no-3d to use the 3D view",
                );
                self.panel.status =
                    View3dStatus::Unavailable { reason: report.summary.clone(), remedy: report.remedy.clone() };
                self.details = Some(report);
            }
            return out;
        }
        self.ensure_client();
        if matches!(self.panel.status, View3dStatus::Unavailable { .. }) {
            return out;
        }
        if inp.world_epoch != self.world_epoch {
            // Another world (an edit, a reopened revision, a run): cut the scene again.
            self.world_epoch = inp.world_epoch;
            self.scene = None;
            self.scene_centre = None;
        }

        // The layout of the 3D area is known only after the panel has been drawn once.
        let Some(measured) = inp.view.view3d_size_px(inp.pixels_per_point) else {
            self.unknown_size_frames += 1;
            out.repaint = self.unknown_size_frames <= 10;
            return out;
        };
        self.unknown_size_frames = 0;
        let size = match self.settle_size(measured, inp.now) {
            Ok(size) => size,
            Err(wait) => {
                out.repaint_after = Some(wait);
                self.send_if_changed(inp, self.sent_size.unwrap_or(measured));
                return out;
            }
        };
        self.send_if_changed(inp, size);
        out
    }

    /// Debounce: the first size is used at once; a changed size only after it held for
    /// [`RESIZE_DEBOUNCE`]. `Err(wait)` says how long until it settles.
    fn settle_size(&mut self, measured: [u32; 2], now: Instant) -> Result<[u32; 2], Duration> {
        match self.sent_size {
            None => {
                self.sent_size = Some(measured);
                Ok(measured)
            }
            Some(sent) if sent == measured => {
                self.pending_size = None;
                Ok(sent)
            }
            Some(_) => {
                let since = match self.pending_size {
                    Some((size, since)) if size == measured => since,
                    _ => {
                        self.pending_size = Some((measured, now));
                        now
                    }
                };
                let held = now.saturating_duration_since(since);
                if held >= RESIZE_DEBOUNCE {
                    self.sent_size = Some(measured);
                    self.pending_size = None;
                    Ok(measured)
                } else {
                    Err(RESIZE_DEBOUNCE - held)
                }
            }
        }
    }

    fn send_if_changed(&mut self, inp: &FrameInputs<'_>, size: [u32; 2]) {
        let lookat = inp.view.orbit.lookat_m;
        let centre = scene_build::snap_centre((lookat[0] * 1000.0).round() as i64, (lookat[1] * 1000.0).round() as i64);
        let has_imagery = inp.world.imagery.is_some();
        self.panel.ground = gor_ui::view3d_panel::GroundChoice { has_map: !inp.world.layers.is_empty(), has_imagery };
        let g = inp.view.ground3d;
        let ground = has_imagery.then_some(scene_build::GroundLook { satellite: g.satellite, roads_over_photo: g.roads_over_photo });
        if self.scene.is_none() || self.scene_centre != Some(centre) || self.scene_extras.ground != ground {
            let revision = self.next_revision;
            self.next_revision += 1;
            let vehicles = scene_build::vehicles_of(inp.snapshot);
            let scene = scene_build::neighbourhood_for(
                inp.world,
                centre,
                scene_build::SCENE_HALF_SIZE_MM,
                revision,
                &vehicles,
            );
            self.scene_extras = Arc::new(scene_build::SceneExtras {
                layers: scene_build::layers_for(inp.world, &scene),
                imagery: scene_build::imagery_for(inp.world, &scene),
                ground,
            });
            self.scene = Some(Arc::new(scene));
            self.scene_centre = Some(centre);
            self.stats.scenes_built += 1;
        }
        let Some(scene) = self.scene.clone() else { return };
        let selection = inp.view.selection.as_ref().map(Selection::key);
        let key = RenderKey {
            tick: inp.snapshot.tick,
            size,
            camera: camera_bits(&inp.view.orbit),
            selection: selection.clone(),
            scene_revision: scene.revision,
            generation: self.generation,
        };
        if self.last_key.as_ref() == Some(&key) {
            return;
        }
        let Ok(snapshot_json) = to_canonical_string(inp.snapshot) else { return };
        self.serial += 1;
        self.stats.render_jobs += 1;
        let job = RenderJob {
            serial: self.serial,
            scene,
            extras: self.scene_extras.clone(),
            snapshot_json,
            camera: inp.view.orbit,
            size_px: size,
            selection,
        };
        if let Some(client) = &mut self.client {
            client.render(job);
        }
        self.last_key = Some(key);
    }
}

/// The selection a pick answers with: a vehicle or an object; anything else clears it.
pub fn selection_of(reply: &PickReply) -> Option<Selection> {
    match reply.kind {
        PickKind::Vehicle => VehicleId::new(&reply.id).ok().map(Selection::Vehicle),
        PickKind::Entity => EntityId::new(&reply.id).ok().map(Selection::Entity),
        PickKind::Landmark | PickKind::Terrain | PickKind::Other | PickKind::None => None,
    }
}

/// A scripted stand-in for the worker, for tests that must not start a process.
pub mod testing {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// What a [`FakeClient`] saw, shared with the test.
    #[derive(Default)]
    pub struct FakeLog {
        pub jobs: Vec<RenderJob>,
        pub picks: Vec<(f64, f64)>,
        pub retries: u32,
        pub shutdowns: u32,
        pub script: VecDeque<View3dEvent>,
    }

    /// A client that records calls and answers every job with a frame that echoes the snapshot.
    pub struct FakeClient {
        pub log: Arc<Mutex<FakeLog>>,
        pub answer_frames: bool,
        queued: VecDeque<View3dEvent>,
    }

    impl FakeClient {
        pub fn new(log: Arc<Mutex<FakeLog>>) -> Self {
            Self { log, answer_frames: true, queued: VecDeque::new() }
        }
    }

    impl View3dClient for FakeClient {
        fn render(&mut self, job: RenderJob) {
            let mut log = self.log.lock().unwrap();
            if self.answer_frames
                && let Ok(snapshot) = serde_json::from_str::<WorldSnapshot>(&job.snapshot_json)
            {
                let frame = Scene3dFrame {
                    tick: snapshot.tick,
                    snapshot_digest: snapshot.digest(),
                    vehicles: snapshot
                        .vehicles
                        .iter()
                        .map(|v| gor_core::scene3d::VehicleReadback { id: v.id.to_string(), pos: v.pos })
                        .collect(),
                    width: job.size_px[0],
                    height: job.size_px[1],
                    render_ms: 1.0,
                };
                self.queued.push_back(View3dEvent::Frame(Box::new(FrameEvent {
                    serial: job.serial,
                    image: ColorImage::filled([2, 2], egui::Color32::GRAY),
                    frame,
                    round_trip_ms: 1.0,
                })));
            }
            log.jobs.push(job);
        }
        fn pick(&mut self, norm_x: f64, norm_y: f64) {
            self.log.lock().unwrap().picks.push((norm_x, norm_y));
        }
        fn retry(&mut self) {
            self.log.lock().unwrap().retries += 1;
        }
        fn poll(&mut self) -> Vec<View3dEvent> {
            let mut log = self.log.lock().unwrap();
            let mut events: Vec<View3dEvent> = log.script.drain(..).collect();
            events.extend(self.queued.drain(..));
            events
        }
        fn shutdown(&mut self) {
            self.log.lock().unwrap().shutdowns += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{FakeClient, FakeLog};
    use super::*;
    use gor_cli::{AssetRoot, demo};
    use gor_exercise::ExercisePack;
    use gor_ui::ViewMode;
    use std::sync::Mutex;

    struct Fixture {
        world: Arc<World>,
        engine: gor_sim::Engine,
    }

    fn fixture() -> Fixture {
        let assets = AssetRoot::discover(None).unwrap();
        let world = Arc::new(ExercisePack::open(&assets.exercise_dir("ridge-road")).unwrap().load_world().unwrap());
        let engine = demo::stage1_engine(world.clone()).unwrap();
        Fixture { world, engine }
    }

    fn view(mode: ViewMode, size_pt: f32) -> ViewState {
        let mut v = ViewState { mode, ..Default::default() };
        v.view3d_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size_pt, size_pt * 0.75)));
        v
    }

    fn driver(log: &Arc<Mutex<FakeLog>>) -> ThreeD {
        let log = log.clone();
        ThreeD::new(Some(Box::new(move || Box::new(FakeClient::new(log.clone())))))
    }

    fn step(t: &mut ThreeD, f: &Fixture, v: &ViewState, now: Instant) -> Outcome {
        t.update(&FrameInputs { world: &f.world, snapshot: f.engine.snapshot(), view: v, pixels_per_point: 1.0, now, world_epoch: 0 })
    }

    #[test]
    fn nothing_is_started_or_sent_while_no_3d_view_is_visible() {
        let f = fixture();
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let mut t = driver(&log);
        let v = view(ViewMode::TwoD, 400.0);
        for _ in 0..5 {
            step(&mut t, &f, &v, Instant::now());
        }
        assert!(!t.has_client(), "the worker starts lazily, when a 3D view first becomes visible");
        assert!(log.lock().unwrap().jobs.is_empty());
    }

    #[test]
    fn a_visible_view_sends_once_and_then_only_on_change() {
        let mut f = fixture();
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let mut t = driver(&log);
        let mut v = view(ViewMode::ThreeD, 400.0);
        let now = Instant::now();
        step(&mut t, &f, &v, now);
        assert!(t.has_client());
        assert_eq!(log.lock().unwrap().jobs.len(), 1);
        // Idle frames: nothing new.
        for _ in 0..10 {
            step(&mut t, &f, &v, now);
        }
        assert_eq!(log.lock().unwrap().jobs.len(), 1, "an idle app sends nothing");
        // The tick changes: one more.
        f.engine.advance().unwrap();
        step(&mut t, &f, &v, now);
        assert_eq!(log.lock().unwrap().jobs.len(), 2);
        // The camera changes: one more. The selection changes: one more.
        v.orbit.azimuth_deg += 10.0;
        step(&mut t, &f, &v, now);
        assert_eq!(log.lock().unwrap().jobs.len(), 3);
        v.selection = Some(Selection::parse("vehicle:drone-1").unwrap());
        step(&mut t, &f, &v, now);
        assert_eq!(log.lock().unwrap().jobs.len(), 4);
        assert_eq!(t.stats.scenes_built, 1, "none of that rebuilt the scene");
        // The answers arrive: the panel shows the frame of the latest tick.
        step(&mut t, &f, &v, now);
        let frame = t.panel.frame.as_ref().expect("a frame arrived");
        assert_eq!(frame.tick, 1);
        assert_eq!(frame.snapshot_digest, f.engine.snapshot().digest());
        assert!(matches!(t.panel.status, View3dStatus::Ready));
        assert!(t.take_new_image().is_some());
    }

    #[test]
    fn the_ground_switch_recuts_the_scene_only_for_a_pack_with_imagery() {
        use gor_core::imagery::{Imagery, ImageryMeta};
        let f = fixture();
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let mut t = driver(&log);
        let mut v = view(ViewMode::ThreeD, 400.0);
        let now = Instant::now();
        // Ridge Road: no layers, no photograph; the switch changes nothing and the panel offers none.
        step(&mut t, &f, &v, now);
        assert_eq!(t.panel.ground, gor_ui::view3d_panel::GroundChoice::default());
        v.ground3d.satellite = false;
        step(&mut t, &f, &v, now);
        assert_eq!(t.stats.scenes_built, 1);
        assert!(log.lock().unwrap().jobs.iter().all(|j| j.extras.imagery.is_none() && j.extras.ground.is_none()));

        // The same world with a photograph: the switch is offered and each change is a new scene.
        let mut world = (*f.world).clone();
        let b = world.terrain.bounds().unwrap();
        world.imagery = Some(Arc::new(Imagery {
            bounds: b,
            width_px: 4,
            height_px: 4,
            rgb: vec![90; 48],
            meta: ImageryMeta { source: "test".into(), scene_id: "s".into(), acquired: "2025-08-17".into(), cloud_cover_pct: 0, gsd_mm: 10_000 },
        }));
        let g = Fixture { world: Arc::new(world), engine: demo::stage1_engine(f.world.clone()).unwrap() };
        let built = t.stats.scenes_built;
        let step_g = |t: &mut ThreeD, v: &ViewState| {
            t.update(&FrameInputs { world: &g.world, snapshot: g.engine.snapshot(), view: v, pixels_per_point: 1.0, now, world_epoch: 1 })
        };
        step_g(&mut t, &v);
        assert!(t.panel.ground.has_imagery);
        assert_eq!(t.stats.scenes_built, built + 1, "another world");
        let last = |log: &Arc<Mutex<FakeLog>>| log.lock().unwrap().jobs.last().unwrap().extras.clone();
        assert_eq!(last(&log).ground.map(|g| g.satellite), Some(false));
        assert!(last(&log).imagery.is_some());
        v.ground3d.satellite = true;
        step_g(&mut t, &v);
        assert_eq!(t.stats.scenes_built, built + 2, "Satellite is a new scene");
        assert_eq!(last(&log).ground.map(|g| g.satellite), Some(true));
        step_g(&mut t, &v);
        assert_eq!(t.stats.scenes_built, built + 2, "and only once");
        assert_eq!(last(&log).ground.map(|g| g.roads_over_photo), Some(false), "roads over the photo are off by default");
        v.ground3d.roads_over_photo = true;
        step_g(&mut t, &v);
        assert_eq!(t.stats.scenes_built, built + 3);
    }

    #[test]
    fn a_resize_is_debounced_to_150_ms() {
        let f = fixture();
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let mut t = driver(&log);
        let t0 = Instant::now();
        step(&mut t, &f, &view(ViewMode::Split, 400.0), t0);
        assert_eq!(log.lock().unwrap().jobs.len(), 1);
        // The window is dragged: many sizes in quick succession, none held for 150 ms.
        for (i, w) in [410.0, 420.0, 430.0, 440.0].iter().enumerate() {
            let out = step(&mut t, &f, &view(ViewMode::Split, *w), t0 + Duration::from_millis(20 * (i as u64 + 1)));
            assert!(out.repaint_after.is_some(), "a settling resize asks for a later frame");
        }
        assert_eq!(log.lock().unwrap().jobs.len(), 1, "no re-render while the size is still changing");
        // It stays at 440 for 150 ms: now one render at the new size.
        step(&mut t, &f, &view(ViewMode::Split, 440.0), t0 + Duration::from_millis(80 + 160));
        let log = log.lock().unwrap();
        assert_eq!(log.jobs.len(), 2);
        assert_eq!(log.jobs[1].size_px, [440, 330]);
    }

    #[test]
    fn a_fault_makes_the_view_unavailable_and_retry_starts_over() {
        let f = fixture();
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let mut t = driver(&log);
        let v = view(ViewMode::ThreeD, 400.0);
        step(&mut t, &f, &v, Instant::now());
        log.lock().unwrap().script.push_back(View3dEvent::Unavailable(FaultReport::new("it broke", "raw detail", "do this")));
        step(&mut t, &f, &v, Instant::now());
        assert_eq!(
            t.panel.status,
            View3dStatus::Unavailable { reason: "it broke".into(), remedy: "do this".into() }
        );
        assert_eq!(t.details.as_ref().unwrap().detail, "raw detail");
        let sent = log.lock().unwrap().jobs.len();
        step(&mut t, &f, &v, Instant::now());
        assert_eq!(log.lock().unwrap().jobs.len(), sent, "nothing is sent while unavailable");
        t.retry();
        assert_eq!(log.lock().unwrap().retries, 1);
        assert_eq!(t.panel.status, View3dStatus::Starting);
        step(&mut t, &f, &v, Instant::now());
        assert_eq!(log.lock().unwrap().jobs.len(), sent + 1, "the first frame after a retry is requested at once");
    }

    #[test]
    fn disabled_never_builds_a_client() {
        let f = fixture();
        let mut t = ThreeD::new(None);
        let out = step(&mut t, &f, &view(ViewMode::ThreeD, 400.0), Instant::now());
        assert!(out.actions.is_empty());
        assert!(!t.has_client());
        assert!(matches!(t.panel.status, View3dStatus::Unavailable { .. }));
        t.retry();
        assert!(!t.has_client(), "Retry cannot start a worker that was switched off");
    }

    #[test]
    fn a_pick_answer_becomes_a_selection() {
        let hit = PickReply { kind: PickKind::Vehicle, id: "drone-1".into(), point_mm: None };
        assert_eq!(selection_of(&hit), Selection::parse("vehicle:drone-1").map(Some).unwrap());
        let miss = PickReply::none();
        assert_eq!(selection_of(&miss), None);
    }
}
