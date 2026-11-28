//! The compiled, immutable run manifest.
//!
//! Compilation resolves everything a run depends on — the exercise revision
//! and world hash, every profile version by content hash (snapshotted into
//! the manifest), each vehicle's path, stops and closures, the ordered event
//! list, seed, weather, tick duration and model version — so an old run still
//! resolves its original inputs after profiles or the scenario are edited.

use crate::plan::{
    MAX_COORD_MM, MAX_DURATION_TICKS, MAX_LAPS, MAX_TICK_MS, PLAN_SCHEMA_VERSION, PlanError, RunPlan, Task, TimedEvent,
    VehicleAssignment,
};
use gor_core::MODEL_VERSION;
use gor_core::canon::digest_of;
use gor_core::ids::{AirPathId, EventId, MAX_ID_LEN, RouteId, SegmentId, StopId, VehicleId};
use gor_core::snapshot::MotionKind;
use gor_core::units::um_as_m;
use gor_core::world::{AirPath, AirPathData, Waypoint, World, WorldError};
use gor_profiles::{ProfileRegistry, VehicleProfile};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Manifest format versions this build reads and writes.
pub const MANIFEST_FORMAT_VERSION: u32 = 1;
/// Longest accepted path for one vehicle (one million km), so that progress
/// arithmetic can never overflow.
pub const MAX_PATH_UM: i64 = 1_000_000_000_000_000;
/// Most user-placed waypoints accepted for one vehicle.
pub const MAX_WAYPOINTS: usize = 10_000;

/// An assigned road stop, resolved from the world.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedStop {
    pub stop_id: StopId,
    pub chainage_um: i64,
    /// Clear-weather dwell.
    pub dwell_ticks: u32,
}

/// A vehicle's path, resolved from the world at compile time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResolvedPath {
    /// Waypoints at absolute heights. `path_id` names the authored path, if any.
    Air {
        #[serde(default)]
        path_id: Option<AirPathId>,
        waypoints: Vec<Waypoint>,
        closed: bool,
        laps: u32,
        /// Length of one traversal (one lap).
        length_um: i64,
    },
    /// An authored road between two chainages. `stops` are in travel order;
    /// `closed_segments` are this route's closures in the scenario revision.
    Road {
        route_id: RouteId,
        start_um: i64,
        end_um: i64,
        stops: Vec<ResolvedStop>,
        closed_segments: Vec<SegmentId>,
    },
    /// Never moves.
    Stationary,
}

impl ResolvedPath {
    /// Total distance from the start of the path to its end.
    pub fn total_um(&self) -> i64 {
        match self {
            ResolvedPath::Air { closed, laps, length_um, .. } => {
                if *closed {
                    length_um * i64::from(*laps)
                } else {
                    *length_um
                }
            }
            ResolvedPath::Road { start_um, end_um, .. } => (end_um - start_um).abs(),
            ResolvedPath::Stationary => 0,
        }
    }
}

/// One vehicle's resolved assignment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedAssignment {
    pub vehicle_id: VehicleId,
    /// Unique stop IDs the vehicle is assigned to inspect, ascending.
    pub assigned_stops: Vec<StopId>,
    pub path: ResolvedPath,
}

/// The immutable input of one run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunManifest {
    pub format_version: u32,
    /// [`gor_core::MODEL_VERSION`] of the engine that compiled it.
    pub model_version: String,
    /// The plan exactly as given (its `exercise.revision_id` is recorded as given).
    pub plan: RunPlan,
    /// [`World::state_hash`] of the world compiled against.
    pub world_hash: String,
    /// Snapshot of every profile version used, by content hash.
    pub profiles: BTreeMap<String, VehicleProfile>,
    /// The plan's events ordered by `(start_tick, id)`.
    pub events: Vec<TimedEvent>,
    /// Resolved assignments in vehicle-ID order.
    pub vehicles: Vec<ResolvedAssignment>,
}

impl RunManifest {
    /// Check `plan` against `world` and `profiles` and resolve it. Returns
    /// **every** problem found, each naming its field path.
    pub fn compile(world: &World, plan: &RunPlan, profiles: &ProfileRegistry) -> Result<RunManifest, Vec<PlanError>> {
        let mut errors = Vec::new();
        let mut err = |field: String, message: String| errors.push(PlanError { field, message });

        if plan.schema_version != PLAN_SCHEMA_VERSION {
            err(
                "schema_version".into(),
                format!("plan schema {} is not supported (this build reads {PLAN_SCHEMA_VERSION})", plan.schema_version),
            );
        }
        if plan.exercise.exercise_id != world.exercise.exercise_id {
            err(
                "exercise.exercise_id".into(),
                format!(
                    "plan is for exercise '{}' but the open world is '{}'",
                    plan.exercise.exercise_id, world.exercise.exercise_id
                ),
            );
        }
        if plan.exercise.base_hash != world.exercise.base_hash {
            err(
                "exercise.base_hash".into(),
                format!(
                    "plan expects exercise base {} but the open world has base {}",
                    plan.exercise.base_hash, world.exercise.base_hash
                ),
            );
        }
        if !(1..=MAX_TICK_MS).contains(&plan.tick_ms) {
            err("tick_ms".into(), format!("must be 1 to {MAX_TICK_MS} ms"));
        }
        let duration_ok = (1..=MAX_DURATION_TICKS).contains(&plan.duration_ticks);
        if !duration_ok {
            err("duration_ticks".into(), format!("must be 1 to {MAX_DURATION_TICKS} ticks"));
        }
        if plan.vehicles.is_empty() {
            err("vehicles".into(), "a run needs at least one vehicle".into());
        }

        let mut first_use: BTreeMap<&VehicleId, usize> = BTreeMap::new();
        let mut used_profiles: BTreeMap<String, VehicleProfile> = BTreeMap::new();
        let mut resolved: Vec<ResolvedAssignment> = Vec::new();
        for (i, v) in plan.vehicles.iter().enumerate() {
            let base = format!("vehicles[{i}]");
            if let Some(j) = first_use.get(&v.vehicle_id) {
                err(format!("{base}.vehicle_id"), format!("vehicle '{}' is already used by vehicles[{j}]", v.vehicle_id));
            } else {
                first_use.insert(&v.vehicle_id, i);
            }

            let profile = profiles.get_by_hash(&v.profile_hash).map(|pv| &pv.profile);
            match profile {
                None => err(
                    format!("{base}.profile_hash"),
                    format!("no profile version with hash '{}' is in the registry", v.profile_hash),
                ),
                Some(p) => {
                    if p.profile_id != v.profile_id {
                        err(
                            format!("{base}.profile_id"),
                            format!(
                                "the profile version with this hash is '{}', not '{}'",
                                p.profile_id, v.profile_id
                            ),
                        );
                    }
                    match p.validate() {
                        Ok(()) => {
                            used_profiles.insert(v.profile_hash.clone(), p.clone());
                            if duration_ok {
                                let max_index = plan.duration_ticks / u64::from(p.observation_period_ticks);
                                let digits = max_index.to_string().len().max(4);
                                let len = v.vehicle_id.as_str().len() + ".obs-".len() + digits;
                                if len > MAX_ID_LEN {
                                    err(
                                        format!("{base}.vehicle_id"),
                                        format!(
                                            "is too long for its observation IDs ('{}.obs-{}' would be {len} characters; \
                                             at most {MAX_ID_LEN})",
                                            v.vehicle_id,
                                            "0".repeat(digits)
                                        ),
                                    );
                                }
                            }
                        }
                        Err(field_errors) => err(
                            format!("{base}.profile_hash"),
                            format!(
                                "profile version '{}' is not valid: {}",
                                p.profile_id,
                                field_errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
                            ),
                        ),
                    }
                }
            }

            match (&v.task, v.depart_tick) {
                (Task::Stationary, Some(_)) => err(
                    format!("{base}.depart_tick"),
                    "stationary equipment never departs; leave the departure tick empty".into(),
                ),
                (_, Some(k)) if duration_ok && k > plan.duration_ticks => err(
                    format!("{base}.depart_tick"),
                    format!("departs at tick {k}, after the run ends at tick {}", plan.duration_ticks),
                ),
                _ => {}
            }

            if let Some(p) = profile {
                let needed = match &v.task {
                    Task::AirPath { .. } | Task::Waypoints { .. } => Some(MotionKind::AerialWaypoints),
                    Task::Road { .. } => Some(MotionKind::GroundRoad),
                    Task::Stationary => None,
                };
                if let Some(needed) = needed
                    && needed != p.motion
                {
                    err(
                        format!("{base}.task"),
                        format!(
                            "a '{}' task needs a {} profile, but '{}' moves as {}",
                            v.task.key(),
                            needed.key(),
                            p.profile_id,
                            p.motion.key()
                        ),
                    );
                }
            }

            let mut task_errors = Vec::new();
            let path = resolve_task(world, &v.task, &base, &mut task_errors);
            for e in task_errors {
                err(e.field, e.message);
            }
            if let Some(path) = path {
                let assigned_stops = assigned_stops(&path);
                resolved.push(ResolvedAssignment { vehicle_id: v.vehicle_id.clone(), assigned_stops, path });
            }
        }

        let mut event_ids: BTreeMap<&EventId, usize> = BTreeMap::new();
        for (i, e) in plan.events.iter().enumerate() {
            if let Some(j) = event_ids.get(&e.id) {
                err(format!("events[{i}].id"), format!("event '{}' is already used by events[{j}]", e.id));
            } else {
                event_ids.insert(&e.id, i);
            }
            if e.start_tick >= e.end_tick {
                err(
                    format!("events[{i}].end_tick"),
                    format!(
                        "an interval [start, end) needs end > start (start {}, end {})",
                        e.start_tick, e.end_tick
                    ),
                );
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }
        let mut events = plan.events.clone();
        events.sort_by(|a, b| a.start_tick.cmp(&b.start_tick).then_with(|| a.id.cmp(&b.id)));
        resolved.sort_by(|a, b| a.vehicle_id.cmp(&b.vehicle_id));
        Ok(RunManifest {
            format_version: MANIFEST_FORMAT_VERSION,
            model_version: MODEL_VERSION.to_string(),
            plan: plan.clone(),
            world_hash: world.state_hash(),
            profiles: used_profiles,
            events,
            vehicles: resolved,
        })
    }

    /// Canonical digest of the whole manifest.
    pub fn manifest_hash(&self) -> String {
        digest_of(self).expect("a manifest is integer-only")
    }

    /// Pretty JSON (the `manifest.json` file). Ends with a newline.
    pub fn to_json_pretty(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("a manifest always serialises");
        s.push('\n');
        s
    }

    /// Read `manifest.json` and check that it is internally consistent
    /// (format version, profile hashes, event order, vehicle list). Whether it
    /// matches a world is checked by [`crate::Engine::new`].
    pub fn from_json(text: &str) -> Result<RunManifest, String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let m: RunManifest = serde_json::from_str(text).map_err(|e| format!("manifest.json is not readable: {e}"))?;
        m.check_consistent()?;
        Ok(m)
    }

    /// Internal consistency checks that need no world.
    pub fn check_consistent(&self) -> Result<(), String> {
        if self.format_version != MANIFEST_FORMAT_VERSION {
            return Err(format!(
                "manifest format {} is not supported (this build reads {MANIFEST_FORMAT_VERSION})",
                self.format_version
            ));
        }
        for (hash, p) in &self.profiles {
            let actual = p.content_hash();
            if &actual != hash {
                return Err(format!(
                    "profile '{}' is stored under hash {hash} but its content hashes to {actual}",
                    p.profile_id
                ));
            }
            p.validate().map_err(|e| {
                format!(
                    "profile '{}' is invalid: {}",
                    p.profile_id,
                    e.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
                )
            })?;
        }
        let mut sorted = self.plan.events.clone();
        sorted.sort_by(|a, b| a.start_tick.cmp(&b.start_tick).then_with(|| a.id.cmp(&b.id)));
        if sorted != self.events {
            return Err("the manifest's event list is not the plan's events ordered by (start_tick, id)".into());
        }
        let mut plan_ids: Vec<&VehicleId> = self.plan.vehicles.iter().map(|v| &v.vehicle_id).collect();
        plan_ids.sort();
        let resolved_ids: Vec<&VehicleId> = self.vehicles.iter().map(|v| &v.vehicle_id).collect();
        if plan_ids != resolved_ids {
            return Err("the manifest's resolved vehicles do not match the plan's vehicles".into());
        }
        for v in &self.plan.vehicles {
            if !self.profiles.contains_key(&v.profile_hash) {
                return Err(format!("vehicle '{}' uses profile hash {} which is not in the manifest", v.vehicle_id, v.profile_hash));
            }
        }
        Ok(())
    }

    /// The plan's assignment of `id`.
    pub fn assignment(&self, id: &VehicleId) -> Option<&VehicleAssignment> {
        self.plan.vehicles.iter().find(|v| &v.vehicle_id == id)
    }

    /// A registry holding exactly the manifest's profile snapshot.
    pub fn profile_registry(&self) -> ProfileRegistry {
        let mut r = ProfileRegistry::new();
        for p in self.profiles.values() {
            r.add(p.clone());
        }
        r
    }
}

fn assigned_stops(path: &ResolvedPath) -> Vec<StopId> {
    let set: BTreeSet<StopId> = match path {
        ResolvedPath::Air { waypoints, .. } => waypoints.iter().filter_map(|w| w.stop_id.clone()).collect(),
        ResolvedPath::Road { stops, .. } => stops.iter().map(|s| s.stop_id.clone()).collect(),
        ResolvedPath::Stationary => BTreeSet::new(),
    };
    set.into_iter().collect()
}

fn check_laps(laps: u32, closed: bool, field: String, errors: &mut Vec<PlanError>) -> bool {
    if !(1..=MAX_LAPS).contains(&laps) {
        errors.push(PlanError::new(field, format!("must be 1 to {MAX_LAPS}")));
        false
    } else if !closed && laps != 1 {
        errors.push(PlanError::new(field, "an open path is flown once; laps must be 1 (close the path to repeat it)"));
        false
    } else {
        true
    }
}

fn air_total_ok(path: &AirPath, laps: u32, base: &str, errors: &mut Vec<PlanError>) -> Option<i64> {
    let total = if path.is_closed() { path.length_um().checked_mul(i64::from(laps)) } else { Some(path.length_um()) };
    match total {
        Some(t) if t <= MAX_PATH_UM => Some(path.length_um()),
        _ => {
            errors.push(PlanError::new(format!("{base}.task"), "the path is too long to simulate (over 1 000 000 km)"));
            None
        }
    }
}

/// Resolve one task; push its problems to `errors`.
fn resolve_task(world: &World, task: &Task, base: &str, errors: &mut Vec<PlanError>) -> Option<ResolvedPath> {
    match task {
        Task::Stationary => Some(ResolvedPath::Stationary),
        Task::AirPath { path_id, laps } => {
            let Some(path) = world.air_paths.get(path_id) else {
                errors.push(PlanError::new(
                    format!("{base}.task.path_id"),
                    format!("air path '{path_id}' does not exist in this exercise"),
                ));
                return None;
            };
            if !check_laps(*laps, path.is_closed(), format!("{base}.task.laps"), errors) {
                return None;
            }
            let length_um = air_total_ok(path, *laps, base, errors)?;
            Some(ResolvedPath::Air {
                path_id: Some(path_id.clone()),
                waypoints: path.waypoints().to_vec(),
                closed: path.is_closed(),
                laps: *laps,
                length_um,
            })
        }
        Task::Waypoints { waypoints, closed, laps } => {
            let before = errors.len();
            if waypoints.len() > MAX_WAYPOINTS {
                errors.push(PlanError::new(format!("{base}.task.waypoints"), format!("at most {MAX_WAYPOINTS} waypoints")));
                return None;
            }
            for (j, w) in waypoints.iter().enumerate() {
                if [w.pos.x_mm, w.pos.y_mm, w.pos.z_mm].iter().any(|c| c.abs() > MAX_COORD_MM) {
                    errors.push(PlanError::new(
                        format!("{base}.task.waypoints[{j}].pos"),
                        "is too far from the exercise origin (over 10 000 km)",
                    ));
                }
                if let Some(stop) = &w.stop_id
                    && !world.stops.contains_key(stop)
                {
                    errors.push(PlanError::new(
                        format!("{base}.task.waypoints[{j}].stop_id"),
                        format!("stop '{stop}' does not exist in this exercise"),
                    ));
                }
            }
            check_laps(*laps, *closed, format!("{base}.task.laps"), errors);
            if errors.len() > before {
                return None;
            }
            let data = AirPathData {
                id: AirPathId::new("assigned-waypoints").expect("valid id"),
                name: String::new(),
                waypoints: waypoints.clone(),
                closed: *closed,
            };
            let path = match AirPath::new(data) {
                Ok(p) => p,
                Err(WorldError::AirPathTooShort { .. }) => {
                    errors.push(PlanError::new(format!("{base}.task.waypoints"), "a path needs at least two waypoints"));
                    return None;
                }
                Err(WorldError::AirPathZeroLeg { index, next, .. }) => {
                    errors.push(PlanError::new(
                        format!("{base}.task.waypoints[{next}]"),
                        format!("is the same point as waypoints[{index}]; every leg must have a length"),
                    ));
                    return None;
                }
                Err(other) => {
                    errors.push(PlanError::new(format!("{base}.task.waypoints"), other.to_string()));
                    return None;
                }
            };
            let length_um = air_total_ok(&path, *laps, base, errors)?;
            Some(ResolvedPath::Air { path_id: None, waypoints: waypoints.clone(), closed: *closed, laps: *laps, length_um })
        }
        Task::Road { route_id, start_um, end_um, stops } => {
            let Some(route) = world.routes.get(route_id) else {
                errors.push(PlanError::new(
                    format!("{base}.task.route_id"),
                    format!("route '{route_id}' does not exist in this exercise"),
                ));
                return None;
            };
            let before = errors.len();
            let len = route.length_um();
            let in_route = |c: i64| (0..=len).contains(&c);
            if !in_route(*start_um) {
                errors.push(PlanError::new(
                    format!("{base}.task.start_um"),
                    format!("chainage {} m is outside route '{route_id}' (0 to {} m)", um_as_m(*start_um), um_as_m(len)),
                ));
            }
            if !in_route(*end_um) {
                errors.push(PlanError::new(
                    format!("{base}.task.end_um"),
                    format!("chainage {} m is outside route '{route_id}' (0 to {} m)", um_as_m(*end_um), um_as_m(len)),
                ));
            } else if start_um == end_um {
                errors.push(PlanError::new(
                    format!("{base}.task.end_um"),
                    "must differ from start_um; a road task must cover some distance",
                ));
            }
            let (lo, hi) = (*start_um.min(end_um), *start_um.max(end_um));
            let mut seen = BTreeSet::new();
            let mut resolved_stops = Vec::new();
            for (j, stop_id) in stops.iter().enumerate() {
                let field = format!("{base}.task.stops[{j}]");
                if !seen.insert(stop_id) {
                    errors.push(PlanError::new(field, format!("stop '{stop_id}' is listed more than once")));
                    continue;
                }
                let Some(stop) = world.stops.get(stop_id) else {
                    errors.push(PlanError::new(field, format!("stop '{stop_id}' does not exist in this exercise")));
                    continue;
                };
                if &stop.route_id != route_id {
                    errors.push(PlanError::new(
                        field,
                        format!("stop '{stop_id}' is on route '{}', not on '{route_id}'", stop.route_id),
                    ));
                    continue;
                }
                if !(lo..=hi).contains(&stop.chainage_um) {
                    errors.push(PlanError::new(
                        field,
                        format!(
                            "stop '{stop_id}' at {} m is not between the task's start ({} m) and end ({} m)",
                            um_as_m(stop.chainage_um),
                            um_as_m(*start_um),
                            um_as_m(*end_um)
                        ),
                    ));
                    continue;
                }
                resolved_stops.push(ResolvedStop {
                    stop_id: stop_id.clone(),
                    chainage_um: stop.chainage_um,
                    dwell_ticks: stop.dwell_ticks,
                });
            }
            if errors.len() > before {
                return None;
            }
            // Terrain must exist under every route vertex in the task range,
            // and under the start, the end and every stop.
            let mut chainages: Vec<i64> = (0..route.vertices().len())
                .map(|k| route.vertex_chainage_um(k))
                .filter(|c| (lo..=hi).contains(c))
                .collect();
            chainages.extend([*start_um, *end_um]);
            chainages.extend(resolved_stops.iter().map(|s| s.chainage_um));
            if let Some(c) = chainages.into_iter().find(|c| world.ground_z_mm(route.point_at(*c)).is_none()) {
                let p = route.point_at(c);
                errors.push(PlanError::new(
                    format!("{base}.task.route_id"),
                    format!(
                        "no terrain is loaded under route '{route_id}' at chainage {} m (x {} m, y {} m)",
                        um_as_m(c),
                        gor_core::units::mm_as_m(p.x_mm),
                        gor_core::units::mm_as_m(p.y_mm)
                    ),
                ));
                return None;
            }
            // Travel order: distance from the start, ties by stop ID.
            resolved_stops.sort_by(|a, b| {
                let da = (a.chainage_um - start_um).abs();
                let db = (b.chainage_um - start_um).abs();
                da.cmp(&db).then_with(|| a.stop_id.cmp(&b.stop_id))
            });
            let closed_segments: Vec<SegmentId> = route
                .segments()
                .iter()
                .filter(|s| world.closed_segments.contains(&s.id))
                .map(|s| s.id.clone())
                .collect();
            Some(ResolvedPath::Road {
                route_id: route_id.clone(),
                start_um: *start_um,
                end_um: *end_um,
                stops: resolved_stops,
                closed_segments,
            })
        }
    }
}
