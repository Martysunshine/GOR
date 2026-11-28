//! The engine: the one owner of simulation time.
//!
//! This file implements `docs/TICK_SEMANTICS.md`. Section numbers in the
//! comments refer to that page. Everything is integer arithmetic; ordering is
//! always vehicle-ID order, then capture order, then event-ID order.

use crate::error::SimError;
use crate::manifest::{ResolvedAssignment, ResolvedPath, ResolvedStop, RunManifest};
use crate::observation::{Observation, ObservationFate};
use crate::plan::{TimedEventKind, VehicleAssignment, Weather};
use crate::summary::RunSummary;
use gor_core::MODEL_VERSION;
use gor_core::event::{ENTITY_RUN, ENTITY_TELEMETRY, Event, EventKind, EventLog, Reason};
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::{AirPathId, EventId, ObservationId, ProfileId, SegmentId, StopId, VehicleId};
use gor_core::route::Route;
use gor_core::snapshot::{MotionKind, VehicleMode, VehicleState, WorldSnapshot};
use gor_core::world::{AirPath, AirPathData, World};
use gor_profiles::{OutageBehaviour, VehicleProfile};
use std::collections::BTreeSet;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// A point where a vehicle must dwell.
struct Dwell<'a> {
    /// Distance from the start of the path, micrometres.
    at_um: i64,
    /// Clear-weather dwell, ticks.
    base_ticks: u32,
    stop: Option<&'a StopId>,
}

/// Why motion halts early (§3), in the order they win ties.
#[derive(Clone, Copy)]
enum Halt {
    Dwell,
    Block,
    End,
}

/// Where a progress value is.
enum Located {
    /// A full position (aerial: absolute heights).
    Fixed(PosMm),
    /// A horizontal position; `z` is the terrain height under it.
    Ground(PointMm),
}

/// How one vehicle moves. Built once from the manifest's resolved path.
enum Mover {
    /// Never moves; placed at the exercise origin.
    Stationary,
    /// Waypoints at absolute heights, `laps` times if the path is closed.
    Air {
        path: AirPath,
        laps: u32,
        total_um: i64,
        /// Indices of the waypoints at which the vehicle must dwell, ascending.
        dwell_wps: Vec<usize>,
    },
    /// An authored road between two chainages.
    Road {
        route: Route,
        start_um: i64,
        forward: bool,
        total_um: i64,
        /// `(progress, stop)` in travel order.
        stops: Vec<(i64, ResolvedStop)>,
        /// Progress at which the first closed segment ahead is entered, if it
        /// is entered before the end of the path.
        block: Option<(i64, SegmentId)>,
    },
}

impl Mover {
    fn new(world: &World, path: &ResolvedPath) -> Result<Mover, SimError> {
        match path {
            ResolvedPath::Stationary => Ok(Mover::Stationary),
            ResolvedPath::Air { path_id, waypoints, closed, laps, .. } => {
                let id = match path_id {
                    Some(id) => id.clone(),
                    None => AirPathId::new("assigned-waypoints").expect("a valid identifier"),
                };
                let data = AirPathData { id, name: String::new(), waypoints: waypoints.clone(), closed: *closed };
                let air = AirPath::new(data).map_err(|e| SimError::Manifest(e.to_string()))?;
                let total_um = if *closed {
                    air.length_um()
                        .checked_mul(i64::from(*laps))
                        .ok_or_else(|| SimError::Manifest("an aerial path is too long".into()))?
                } else {
                    air.length_um()
                };
                let dwell_wps = waypoints
                    .iter()
                    .enumerate()
                    .filter(|(_, w)| w.dwell_ticks > 0 || w.stop_id.is_some())
                    .map(|(i, _)| i)
                    .collect();
                Ok(Mover::Air { path: air, laps: *laps, total_um, dwell_wps })
            }
            ResolvedPath::Road { route_id, start_um, end_um, stops, closed_segments } => {
                let route = world
                    .routes
                    .get(route_id)
                    .ok_or_else(|| SimError::Manifest(format!("route '{route_id}' is not in the world")))?
                    .clone();
                let forward = end_um > start_um;
                let total_um = (end_um - start_um).abs();
                let stops = stops.iter().map(|s| ((s.chainage_um - start_um).abs(), s.clone())).collect();
                let closed: BTreeSet<SegmentId> = closed_segments.iter().cloned().collect();
                // The set of closed segments is fixed for the whole run, so the
                // first closure ahead of the start is the one the vehicle will
                // meet. A closure whose entry is the end of the path (or lies
                // beyond it) never stops the vehicle.
                let block = route.closure_ahead(*start_um, forward, &closed).and_then(|hit| {
                    let progress = (hit.entry_um - start_um).abs();
                    (progress < total_um).then_some((progress, hit.segment_id))
                });
                Ok(Mover::Road { route, start_um: *start_um, forward, total_um, stops, block })
            }
        }
    }

    fn total_um(&self) -> i64 {
        match self {
            Mover::Stationary => 0,
            Mover::Air { total_um, .. } | Mover::Road { total_um, .. } => *total_um,
        }
    }

    /// The `cursor`-th dwell point of the path, in travel order.
    fn dwell_at(&self, cursor: u64) -> Option<Dwell<'_>> {
        match self {
            Mover::Stationary => None,
            Mover::Air { path, laps, dwell_wps, .. } => {
                let n = dwell_wps.len() as u64;
                if n == 0 {
                    return None;
                }
                let (lap, wp) = if path.is_closed() {
                    let regular = u64::from(*laps) * n;
                    if cursor < regular {
                        (cursor / n, dwell_wps[(cursor % n) as usize])
                    } else if cursor == regular && dwell_wps[0] == 0 {
                        // The final return to the first waypoint ends the last lap.
                        (u64::from(*laps), 0)
                    } else {
                        return None;
                    }
                } else if cursor < n {
                    (0, dwell_wps[cursor as usize])
                } else {
                    return None;
                };
                let lap_um = i64::try_from(lap).ok()?.checked_mul(path.length_um())?;
                let waypoint = &path.waypoints()[wp];
                Some(Dwell {
                    at_um: lap_um + path.leg_start_um(wp),
                    base_ticks: waypoint.dwell_ticks,
                    stop: waypoint.stop_id.as_ref(),
                })
            }
            Mover::Road { stops, .. } => {
                let (at_um, stop) = stops.get(usize::try_from(cursor).ok()?)?;
                Some(Dwell { at_um: *at_um, base_ticks: stop.dwell_ticks, stop: Some(&stop.stop_id) })
            }
        }
    }

    /// The first place motion halts: the next dwell point, the entry of a
    /// closed segment, or the end of the path. Ties go to the dwell point,
    /// then the closure, then the end (the order of §3). A closure whose entry
    /// is the end of the path does not stop a vehicle that has arrived.
    fn next_halt(&self, cursor: u64) -> (i64, Halt) {
        let mut best = (self.total_um(), Halt::End);
        if let Mover::Road { block: Some((at, _)), .. } = self
            && *at < best.0
        {
            best = (*at, Halt::Block);
        }
        if let Some(d) = self.dwell_at(cursor)
            && d.at_um <= best.0
        {
            best = (d.at_um, Halt::Dwell);
        }
        best
    }

    fn blocking_segment(&self) -> Option<&SegmentId> {
        match self {
            Mover::Road { block, .. } => block.as_ref().map(|(_, id)| id),
            Mover::Stationary | Mover::Air { .. } => None,
        }
    }

    fn locate(&self, progress_um: i64) -> Located {
        match self {
            Mover::Stationary => Located::Ground(PointMm::new(0, 0)),
            Mover::Air { path, total_um, .. } => {
                let one = path.length_um();
                let p = if progress_um >= *total_um { one } else { progress_um % one };
                Located::Fixed(path.point_at(p))
            }
            Mover::Road { route, start_um, forward, .. } => {
                let chainage = if *forward { start_um + progress_um } else { start_um - progress_um };
                Located::Ground(route.point_at(chainage))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// One vehicle
// ---------------------------------------------------------------------------

/// What a vehicle needs to know about the tick being computed.
struct TickContext<'a> {
    tick: u64,
    service_available: bool,
    weather: Weather,
    world: &'a World,
}

struct Vehicle {
    id: VehicleId,
    name: String,
    motion: MotionKind,
    profile_id: ProfileId,
    profile_hash: String,
    behaviour: OutageBehaviour,
    period_ticks: u64,
    buffer_limit: usize,
    /// Distance per tick, micrometres.
    step_um: i64,
    /// Energy per tick while moving or inspecting.
    active_uj: i64,
    /// Energy per tick while waiting, blocked, paused or finished.
    idle_uj: i64,
    capacity_uj: i64,
    depart_tick: Option<u64>,
    mover: Mover,

    mode: VehicleMode,
    /// What a paused vehicle returns to.
    mode_before_pause: VehicleMode,
    energy_uj: i64,
    /// Distance travelled from the start of the path.
    progress_um: i64,
    pos: PosMm,
    /// Next dwell point of the path.
    dwell_cursor: u64,
    dwell_left: u64,
    /// The stop of the inspection in progress.
    inspecting: Option<StopId>,
    blocked: Option<SegmentId>,
    /// Indices into the engine's observation list, in capture order.
    buffer: Vec<usize>,
    overflowed: u32,
    next_observation: u64,
}

impl Vehicle {
    fn new(
        world: &World,
        tick_ms: u32,
        assignment: &VehicleAssignment,
        profile: &VehicleProfile,
        resolved: &ResolvedAssignment,
    ) -> Result<Vehicle, SimError> {
        let mut v = Vehicle {
            id: assignment.vehicle_id.clone(),
            name: assignment.name.clone(),
            motion: profile.motion,
            profile_id: profile.profile_id.clone(),
            profile_hash: assignment.profile_hash.clone(),
            behaviour: profile.on_service_outage,
            period_ticks: u64::from(profile.observation_period_ticks),
            buffer_limit: profile.buffer_limit as usize,
            step_um: profile.step_um(tick_ms),
            active_uj: profile.draw_uj(VehicleMode::Moving, tick_ms),
            idle_uj: profile.draw_uj(VehicleMode::Waiting, tick_ms),
            capacity_uj: profile.capacity_uj(),
            depart_tick: assignment.depart_tick,
            mover: Mover::new(world, &resolved.path)?,
            mode: VehicleMode::Waiting,
            mode_before_pause: VehicleMode::Moving,
            energy_uj: profile.capacity_uj(),
            progress_um: 0,
            pos: PosMm::default(),
            dwell_cursor: 0,
            dwell_left: 0,
            inspecting: None,
            blocked: None,
            buffer: Vec::new(),
            overflowed: 0,
            next_observation: 0,
        };
        v.relocate(world);
        Ok(v)
    }

    fn event(&self, tick: u64, kind: EventKind, reason: Reason) -> Event {
        Event::new(tick, kind, self.id.as_str(), reason)
    }

    /// An event at the vehicle's current progress, with its stop if any.
    fn event_here(&self, tick: u64, kind: EventKind, reason: Reason, stop: Option<&StopId>) -> Event {
        let e = self.event(tick, kind, reason).with_progress(self.progress_um);
        match stop {
            Some(s) => e.with_stop(s.clone()),
            None => e,
        }
    }

    /// Recompute `pos` from `progress_um`. If no terrain is loaded under a
    /// ground position the previous height is kept (compilation checks the
    /// route's vertices, stops, start and end).
    fn relocate(&mut self, world: &World) {
        self.pos = match self.mover.locate(self.progress_um) {
            Located::Fixed(p) => p,
            Located::Ground(p) => p.with_z(world.terrain.height_mm_at(p).unwrap_or(self.pos.z_mm)),
        };
    }

    /// The vehicle departs: it is `moving` from now on.
    fn depart(&mut self, tick: u64, log: &mut EventLog) {
        self.mode = VehicleMode::Moving;
        log.push(self.event_here(tick, EventKind::VehicleDeparted, Reason::Scheduled, None));
    }

    /// Battery empty: no more motion, draw or observations.
    fn exhaust(&mut self, tick: u64, log: &mut EventLog) {
        self.energy_uj = 0;
        self.mode = VehicleMode::Exhausted;
        log.push(self.event_here(tick, EventKind::EnergyExhausted, Reason::BatteryExhausted, None).with_energy(0));
    }

    /// Phase 2 for one vehicle: the interval `[T-1, T)` (§2, §3, §4, §5).
    fn step(&mut self, c: &TickContext<'_>, log: &mut EventLog) {
        if self.mode == VehicleMode::Exhausted {
            return;
        }
        // Pausing and resuming follow the service state of this tick; the
        // vehicle spends the whole interval in the resulting mode (§5: with an
        // outage [10, 25) the intervals ending at ticks 10..=24 are paused and
        // the interval ending at tick 25 is spent moving).
        if self.behaviour == OutageBehaviour::PauseUntilRestored {
            if !c.service_available {
                if matches!(self.mode, VehicleMode::Moving | VehicleMode::Inspecting) {
                    self.mode_before_pause = self.mode;
                    self.mode = VehicleMode::PausedOutage;
                    log.push(self.event_here(c.tick, EventKind::VehiclePaused, Reason::ServiceOutage, None));
                }
            } else if self.mode == VehicleMode::PausedOutage {
                self.mode = self.mode_before_pause;
                log.push(self.event_here(c.tick, EventKind::VehicleResumed, Reason::ServiceRestored, None));
            }
        }

        // Energy for the interval, by the mode it is spent in. A departing
        // vehicle spends the interval before its departure tick still waiting.
        let draw = match self.mode {
            VehicleMode::Moving | VehicleMode::Inspecting => self.active_uj,
            VehicleMode::Exhausted => 0,
            VehicleMode::Waiting | VehicleMode::Blocked | VehicleMode::PausedOutage | VehicleMode::Finished => {
                self.idle_uj
            }
        };
        if self.energy_uj < draw {
            // Not enough: the interval does not happen.
            self.exhaust(c.tick, log);
            return;
        }
        self.energy_uj -= draw;

        match self.mode {
            VehicleMode::Waiting => {
                if self.depart_tick == Some(c.tick) {
                    self.depart(c.tick, log);
                }
            }
            VehicleMode::Moving => self.drive(c, log),
            VehicleMode::Inspecting => {
                self.dwell_left = self.dwell_left.saturating_sub(1);
                if self.dwell_left == 0 {
                    self.complete_inspection(c.tick, log);
                    self.mode = VehicleMode::Moving;
                }
            }
            VehicleMode::Blocked | VehicleMode::PausedOutage | VehicleMode::Finished | VehicleMode::Exhausted => {}
        }

        if self.energy_uj == 0 {
            // Exactly enough: the interval happened, and the vehicle stops now.
            self.exhaust(c.tick, log);
        }
    }

    /// Move for one interval, halting early (and discarding the rest of the
    /// step) at the first dwell point, closure entry or end of path (§3).
    fn drive(&mut self, c: &TickContext<'_>, log: &mut EventLog) {
        let (at_um, halt) = self.mover.next_halt(self.dwell_cursor);
        if at_um - self.progress_um > self.step_um {
            self.progress_um += self.step_um;
            self.relocate(c.world);
            return;
        }
        self.progress_um = self.progress_um.max(at_um);
        self.relocate(c.world);
        match halt {
            Halt::Dwell => self.arrive(c, log),
            Halt::Block => {
                self.mode = VehicleMode::Blocked;
                self.blocked = self.mover.blocking_segment().cloned();
                let mut e = self.event_here(c.tick, EventKind::VehicleBlocked, Reason::SegmentClosed, None);
                e.segment_id = self.blocked.clone();
                log.push(e);
            }
            Halt::End => {
                self.mode = VehicleMode::Finished;
                log.push(self.event_here(c.tick, EventKind::VehicleFinished, Reason::PathEnd, None));
            }
        }
    }

    /// Arrive at a dwell point and begin inspecting (§4).
    fn arrive(&mut self, c: &TickContext<'_>, log: &mut EventLog) {
        let (base, stop) = match self.mover.dwell_at(self.dwell_cursor) {
            Some(d) => (d.base_ticks, d.stop.cloned()),
            None => (0, None),
        };
        self.dwell_cursor += 1;
        log.push(self.event_here(c.tick, EventKind::VehicleArrived, Reason::WaypointReached, stop.as_ref()));
        log.push(self.event_here(c.tick, EventKind::InspectionStarted, Reason::None, stop.as_ref()));
        let dwell = c.weather.dwell_ticks(base);
        if dwell > u64::from(base) {
            log.push(
                self.event_here(c.tick, EventKind::DelayAssumption, Reason::WeatherRain, stop.as_ref())
                    .with_delay(dwell - u64::from(base)),
            );
        }
        self.inspecting = stop;
        if dwell == 0 {
            self.complete_inspection(c.tick, log);
        } else {
            self.mode = VehicleMode::Inspecting;
            self.dwell_left = dwell;
        }
    }

    fn complete_inspection(&mut self, tick: u64, log: &mut EventLog) {
        let stop = self.inspecting.take();
        log.push(self.event_here(tick, EventKind::InspectionCompleted, Reason::None, stop.as_ref()));
    }

    fn state(&self) -> VehicleState {
        VehicleState {
            id: self.id.clone(),
            name: self.name.clone(),
            motion: self.motion,
            profile_id: self.profile_id.clone(),
            profile_hash: self.profile_hash.clone(),
            progress_um: self.progress_um,
            pos: self.pos,
            mode: self.mode,
            energy_uj: self.energy_uj,
            capacity_uj: self.capacity_uj,
            buffered: u32::try_from(self.buffer.len()).unwrap_or(u32::MAX),
            overflowed: self.overflowed,
            blocked_segment: if self.mode == VehicleMode::Blocked { self.blocked.clone() } else { None },
            at_stop: if self.mode == VehicleMode::Inspecting { self.inspecting.clone() } else { None },
        }
    }
}

// ---------------------------------------------------------------------------
// The engine
// ---------------------------------------------------------------------------

/// A telemetry outage taken from the manifest.
struct Outage {
    id: EventId,
    start_tick: u64,
    end_tick: u64,
}

/// The one owner of simulation time. Build it from a world and a compiled
/// manifest; it starts at tick 0 and is advanced one tick at a time.
pub struct Engine {
    world: Arc<World>,
    manifest: RunManifest,
    outages: Vec<Outage>,
    vehicles: Vec<Vehicle>,
    tick: u64,
    duration_ticks: u64,
    service_available: bool,
    events: EventLog,
    observations: Vec<Observation>,
    recording: Vec<WorldSnapshot>,
    finished: bool,
    truncated: bool,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("plan", &self.manifest.plan.plan_id.as_str())
            .field("tick", &self.tick)
            .field("duration_ticks", &self.duration_ticks)
            .field("finished", &self.finished)
            .field("truncated", &self.truncated)
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Verify `manifest` against `world` and perform `reset`: the engine is
    /// at tick 0 with the tick-0 snapshot recorded.
    ///
    /// The manifest must be the one its own plan compiles to against `world`
    /// (same world hash, same profile snapshot), so a hand-edited or stale
    /// manifest is refused rather than run.
    pub fn new(world: Arc<World>, manifest: RunManifest) -> Result<Engine, SimError> {
        if manifest.model_version != MODEL_VERSION {
            return Err(SimError::ModelVersion { manifest: manifest.model_version.clone(), engine: MODEL_VERSION.into() });
        }
        manifest.check_consistent().map_err(SimError::Manifest)?;
        let found = world.state_hash();
        if found != manifest.world_hash {
            return Err(SimError::WorldMismatch { expected: manifest.world_hash.clone(), found });
        }
        let recompiled =
            RunManifest::compile(&world, &manifest.plan, &manifest.profile_registry()).map_err(SimError::Plan)?;
        if recompiled != manifest {
            return Err(SimError::Manifest(
                "its resolved paths, profile snapshot or event order differ from what its plan compiles to".into(),
            ));
        }
        Self::build(world, manifest)
    }

    /// A fresh engine for the same world and manifest, at tick 0. The inputs
    /// were verified when `self` was built, so this cannot fail on them.
    pub(crate) fn restarted(&self) -> Result<Engine, SimError> {
        Self::build(Arc::clone(&self.world), self.manifest.clone())
    }

    /// `reset` (§2): `run.started`, phase 1, vehicle initialisation, phase 3,
    /// phase 4, all for tick 0.
    fn build(world: Arc<World>, manifest: RunManifest) -> Result<Engine, SimError> {
        let plan = &manifest.plan;
        let mut vehicles = Vec::with_capacity(manifest.vehicles.len());
        for resolved in &manifest.vehicles {
            let assignment = manifest.assignment(&resolved.vehicle_id).ok_or_else(|| {
                SimError::Manifest(format!("vehicle '{}' is not in the plan", resolved.vehicle_id))
            })?;
            let profile = manifest.profiles.get(&assignment.profile_hash).ok_or_else(|| {
                SimError::Manifest(format!("profile {} is not in the manifest", assignment.profile_hash))
            })?;
            vehicles.push(Vehicle::new(&world, plan.tick_ms, assignment, profile, resolved)?);
        }
        let outages = manifest
            .events
            .iter()
            .map(|e| match e.kind {
                TimedEventKind::TelemetryOutage => Outage { id: e.id.clone(), start_tick: e.start_tick, end_tick: e.end_tick },
            })
            .collect();
        let duration_ticks = plan.duration_ticks;
        if duration_ticks == 0 {
            return Err(SimError::Manifest("the run must last at least one tick".into()));
        }
        let mut engine = Engine {
            world,
            manifest,
            outages,
            vehicles,
            tick: 0,
            duration_ticks,
            // The service is treated as available before the run.
            service_available: true,
            events: EventLog::new(),
            observations: Vec::new(),
            recording: Vec::new(),
            finished: false,
            truncated: false,
        };
        engine.events.push(Event::new(0, EventKind::RunStarted, ENTITY_RUN, Reason::None));
        engine.phase1_external(0);
        for v in &mut engine.vehicles {
            if v.depart_tick == Some(0) {
                v.depart(0, &mut engine.events);
            }
        }
        engine.phase3_observations(0);
        engine.phase4_record(0);
        Ok(engine)
    }

    // -- inspection ---------------------------------------------------------

    pub fn manifest(&self) -> &RunManifest {
        &self.manifest
    }

    pub fn world(&self) -> &Arc<World> {
        &self.world
    }

    /// The tick of the latest snapshot.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Planned duration, ticks.
    pub fn duration_ticks(&self) -> u64 {
        self.duration_ticks
    }

    /// The latest snapshot.
    pub fn snapshot(&self) -> &WorldSnapshot {
        self.recording.last().expect("tick 0 is recorded when the engine is built")
    }

    /// The run is over: it reached its duration or was stopped early.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// The run was stopped before its planned duration; it is not comparable.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub fn events(&self) -> &EventLog {
        &self.events
    }

    /// Every observation captured so far, in capture order (tick, then vehicle ID).
    pub fn observations(&self) -> &[Observation] {
        &self.observations
    }

    /// One snapshot per tick; `recording()[t]` is the snapshot of tick `t`.
    pub fn recording(&self) -> &[WorldSnapshot] {
        &self.recording
    }

    /// The canonical summary of the run so far.
    pub fn summary(&self) -> RunSummary {
        RunSummary::compute(&self.manifest, self.events.events(), &self.observations, &self.recording)
    }

    // -- time ---------------------------------------------------------------

    /// Compute the next tick (§2). `Err(SimError::Finished)` once the run is over.
    pub fn advance(&mut self) -> Result<&WorldSnapshot, SimError> {
        if self.finished {
            return Err(SimError::Finished);
        }
        self.tick += 1;
        let t = self.tick;
        if self.phase1_external(t) {
            self.phase1b_flush(t);
        }
        self.phase2_motion_and_energy(t);
        self.phase3_observations(t);
        self.phase4_record(t);
        if t == self.duration_ticks {
            self.events.push(Event::new(t, EventKind::RunFinished, ENTITY_RUN, Reason::DurationReached));
            self.finished = true;
        }
        Ok(self.snapshot())
    }

    /// Advance until the run is finished.
    pub fn run_to_end(&mut self) -> &WorldSnapshot {
        while !self.finished {
            if self.advance().is_err() {
                break;
            }
        }
        self.snapshot()
    }

    /// End the run now. `run.finished` is logged with reason `truncated` and
    /// the run is marked not comparable. Does nothing if the run is over.
    pub fn stop_early(&mut self) {
        if self.finished {
            return;
        }
        self.events.push(Event::new(self.tick, EventKind::RunFinished, ENTITY_RUN, Reason::Truncated));
        self.finished = true;
        self.truncated = true;
    }

    // -- phases -------------------------------------------------------------

    fn service_available_at(&self, tick: u64) -> bool {
        !self.outages.iter().any(|o| o.start_tick <= tick && tick < o.end_tick)
    }

    /// Phase 1: recompute service availability and log a net change. Returns
    /// true when the service was restored at this tick.
    fn phase1_external(&mut self, tick: u64) -> bool {
        let available = self.service_available_at(tick);
        let was = self.service_available;
        self.service_available = available;
        if was == available {
            return false;
        }
        // Every interval that starts (or ends) at this tick is a cause; the
        // smallest event ID is reported.
        let source = if available {
            self.outages.iter().filter(|o| o.end_tick == tick).map(|o| &o.id).min()
        } else {
            self.outages.iter().filter(|o| o.start_tick == tick).map(|o| &o.id).min()
        };
        let kind = if available { EventKind::ServiceRestored } else { EventKind::ServiceUnavailable };
        let mut e = Event::new(tick, kind, ENTITY_TELEMETRY, Reason::Scheduled);
        e.source_event_id = source.cloned();
        self.events.push(e);
        available
    }

    /// Phase 1b: on restoration every vehicle delivers its whole buffer once,
    /// in capture order, with `delivery_tick = tick`.
    fn phase1b_flush(&mut self, tick: u64) {
        for v in &mut self.vehicles {
            for &index in &v.buffer {
                let o = &mut self.observations[index];
                o.fate = ObservationFate::Delivered { delivery_tick: tick };
                self.events.push(
                    Event::new(tick, EventKind::ObservationDelivered, v.id.as_str(), Reason::Flushed)
                        .with_observation(o.id.clone(), o.capture_tick)
                        .with_delivery(tick),
                );
            }
            v.buffer.clear();
        }
    }

    /// Phase 2: every vehicle integrates `[T-1, T)`, in vehicle-ID order.
    fn phase2_motion_and_energy(&mut self, tick: u64) {
        let ctx = TickContext {
            tick,
            service_available: self.service_available,
            weather: self.manifest.plan.weather,
            world: &self.world,
        };
        for v in &mut self.vehicles {
            v.step(&ctx, &mut self.events);
        }
    }

    /// Phase 3: due vehicles capture, then deliver, queue or lose (§6).
    fn phase3_observations(&mut self, tick: u64) {
        for v in &mut self.vehicles {
            if !tick.is_multiple_of(v.period_ticks) || matches!(v.mode, VehicleMode::PausedOutage | VehicleMode::Exhausted) {
                continue;
            }
            let number = v.next_observation;
            v.next_observation += 1;
            let id = ObservationId::new(format!("{}.obs-{number:04}", v.id)).expect("compilation checked the length");
            let mut observation = Observation {
                id: id.clone(),
                vehicle: v.id.clone(),
                capture_tick: tick,
                pos: v.pos,
                stop_id: if v.mode == VehicleMode::Inspecting { v.inspecting.clone() } else { None },
                energy_uj: v.energy_uj,
                fate: ObservationFate::OnBoard,
            };
            let entity = v.id.as_str();
            self.events.push(
                Event::new(tick, EventKind::ObservationCaptured, entity, Reason::Periodic)
                    .with_observation(id.clone(), tick),
            );
            if self.service_available {
                observation.fate = ObservationFate::Delivered { delivery_tick: tick };
                self.events.push(
                    Event::new(tick, EventKind::ObservationDelivered, entity, Reason::Immediate)
                        .with_observation(id, tick)
                        .with_delivery(tick),
                );
            } else if v.buffer.len() < v.buffer_limit {
                v.buffer.push(self.observations.len());
                self.events.push(
                    Event::new(tick, EventKind::ObservationQueued, entity, Reason::ServiceOutage)
                        .with_observation(id, tick),
                );
            } else {
                // The newest observation is the one lost; queued ones are kept.
                observation.fate = ObservationFate::Lost;
                v.overflowed += 1;
                self.events.push(
                    Event::new(tick, EventKind::ObservationOverflow, entity, Reason::BufferFull)
                        .with_observation(id, tick),
                );
            }
            self.observations.push(observation);
        }
    }

    /// Phase 4: record the snapshot of `tick`.
    fn phase4_record(&mut self, tick: u64) {
        let plan = &self.manifest.plan;
        self.recording.push(WorldSnapshot {
            exercise: plan.exercise.clone(),
            world_hash: self.manifest.world_hash.clone(),
            tick,
            tick_ms: plan.tick_ms,
            service_available: self.service_available,
            vehicles: self.vehicles.iter().map(Vehicle::state).collect(),
        });
    }
}
