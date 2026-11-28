//! The run plan as the author is typing it, and how it becomes a [`RunPlan`].
//!
//! Everything the form edits is text (numbers as typed), exactly like the profile editor. The
//! conversion is [`RunSetupState::build_plan`]: it parses every field and returns **all** problems
//! at once, each with a field path in the same scheme `RunManifest::compile` uses
//! (`vehicles[1].task.stops[2]`, `events[0].start_tick`), so problems found here and problems the
//! host returns after compiling are shown by the same code beside the same fields.

use crate::exercise_screen::parse_jump_km;
use gor_core::geom::PosMm;
use gor_core::ids::{AirPathId, EventId, PlanId, RouteId, StopId, VehicleId};
use gor_core::snapshot::MotionKind;
use gor_core::units::{format_decimal, parse_decimal};
use gor_core::world::{Waypoint, World};
use gor_profiles::ProfileRegistry;
use gor_sim::{PLAN_SCHEMA_VERSION, PlanError, RunPlan, Task, TimedEvent, TimedEventKind, VehicleAssignment, Weather};
use std::cell::RefCell;
use std::collections::BTreeSet;

/// One waypoint as typed. Coordinates are metres (up to three decimals), the height is absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaypointDraft {
    pub x_m: String,
    pub y_m: String,
    pub z_m: String,
    pub dwell: String,
    /// The stop inspected on arrival here, if any.
    pub stop: Option<StopId>,
}

impl WaypointDraft {
    /// A waypoint at exact millimetres, as a click on the map makes it.
    pub fn at_mm(x_mm: i64, y_mm: i64, z_m: &str) -> Self {
        Self {
            x_m: format_decimal(x_mm, 3, 0),
            y_m: format_decimal(y_mm, 3, 0),
            z_m: z_m.trim().to_string(),
            dwell: "0".to_string(),
            stop: None,
        }
    }

    /// The position in millimetres, or the problem.
    pub fn pos_mm(&self) -> Result<PosMm, String> {
        let axis = |name: &str, text: &str| {
            parse_decimal(text, 3).map_err(|e| format!("{name} '{}' is not a number of metres with up to 3 decimals: {e}", text.trim()))
        };
        Ok(PosMm::new(axis("x", &self.x_m)?, axis("y", &self.y_m)?, axis("height", &self.z_m)?))
    }
}

/// Where an aerial vehicle's path comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AirSource {
    /// An authored air path of the exercise.
    Authored,
    /// Waypoints the author places on the map.
    Custom,
}

/// The aerial task as typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AerialDraft {
    pub source: AirSource,
    pub path_id: Option<AirPathId>,
    pub waypoints: Vec<WaypointDraft>,
    pub closed: bool,
    pub laps: String,
}

impl Default for AerialDraft {
    fn default() -> Self {
        Self { source: AirSource::Custom, path_id: None, waypoints: Vec::new(), closed: false, laps: "1".to_string() }
    }
}

/// The ground task as typed.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct GroundDraft {
    pub route: Option<RouteId>,
    pub start_km: String,
    pub end_km: String,
    /// Assigned stops, in the order the checklist shows them.
    pub stops: Vec<StopId>,
}

/// One vehicle of the plan as typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VehicleDraft {
    pub id: String,
    pub name: String,
    pub motion: MotionKind,
    /// The content hash of the chosen profile version.
    pub profile_hash: Option<String>,
    pub depart: String,
    pub aerial: AerialDraft,
    pub ground: GroundDraft,
}

impl VehicleDraft {
    /// A new vehicle with a departure at tick 0.
    pub fn new(id: &str, name: &str, motion: MotionKind) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            motion,
            profile_hash: None,
            depart: "0".to_string(),
            aerial: AerialDraft::default(),
            ground: GroundDraft::default(),
        }
    }
}

/// A scheduled telemetry outage `[start, end)` as typed. Its event ID is `outage-<n>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutageDraft {
    pub start: String,
    pub end: String,
}

/// The whole run-setup form. View state: nothing here is canonical until it is compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSetupState {
    pub plan_id: String,
    pub title: String,
    pub weather: Weather,
    pub seed: String,
    pub duration: String,
    pub tick_ms: String,
    pub vehicles: Vec<VehicleDraft>,
    pub outages: Vec<OutageDraft>,
    /// The "Add vehicle" form.
    pub add_id: String,
    pub add_name: String,
    pub add_motion: MotionKind,
    /// The vehicle whose custom waypoints a click on the map places.
    pub placing: Option<usize>,
    /// The absolute height (metres) of a waypoint placed by a click.
    pub new_waypoint_height_m: String,
}

impl Default for RunSetupState {
    fn default() -> Self {
        Self {
            plan_id: "run-1".to_string(),
            title: "Outage run".to_string(),
            weather: Weather::Clear,
            seed: "1".to_string(),
            duration: "300".to_string(),
            tick_ms: "1000".to_string(),
            vehicles: Vec::new(),
            outages: Vec::new(),
            add_id: String::new(),
            add_name: String::new(),
            add_motion: MotionKind::AerialWaypoints,
            placing: None,
            new_waypoint_height_m: "100".to_string(),
        }
    }
}

/// What rain does, in the words the form shows (fictional, documented: `docs/TICK_SEMANTICS.md` §4).
pub const RAIN_EFFECT_TEXT: &str = "rain lengthens inspection dwell by 1.5x, logged as a delay assumption";

/// Half-open interval note shown beside the outage list.
pub const HALF_OPEN_NOTE: &str =
    "Intervals are [start, end): the service is unavailable at the start tick and available again at the end tick.";

/// `outage-1`, `outage-2`, ...: the event ID of the `i`-th outage (0-based).
pub fn outage_event_id(i: usize) -> String {
    format!("outage-{}", i + 1)
}

fn whole<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(format!("enter {what}"));
    }
    t.parse::<T>().map_err(|_| format!("'{t}' is not {what}; type a whole number, 0 or more"))
}

/// `= 15 min`: what a duration means in simulated time, or `None` while the text is not a number.
pub fn duration_hint(duration_ticks: &str, tick_ms: &str) -> Option<String> {
    let ticks: u128 = duration_ticks.trim().parse().ok()?;
    let ms: u128 = tick_ms.trim().parse().ok()?;
    let total_ms = ticks.checked_mul(ms)?;
    let total_s = total_ms / 1_000;
    let rem_ms = total_ms % 1_000;
    let (h, m, s) = (total_s / 3_600, (total_s / 60) % 60, total_s % 60);
    let mut parts: Vec<String> = Vec::new();
    if h > 0 {
        parts.push(format!("{h} h"));
    }
    if m > 0 {
        parts.push(format!("{m} min"));
    }
    if s > 0 || rem_ms > 0 || parts.is_empty() {
        if rem_ms > 0 {
            parts.push(format!("{s}.{rem_ms:03} s"));
        } else {
            parts.push(format!("{s} s"));
        }
    }
    Some(format!("= {}", parts.join(" ")))
}

impl RunSetupState {
    /// Add a vehicle from the "Add vehicle" form fields. The ground route defaults to the first
    /// route of `world`, covering all of it.
    pub fn add_vehicle(&mut self, world: &World) {
        let mut v = VehicleDraft::new(self.add_id.trim(), self.add_name.trim(), self.add_motion);
        if let Some(route) = world.routes.values().next() {
            v.ground.route = Some(route.id().clone());
            v.ground.start_km = "0".to_string();
            v.ground.end_km = format_decimal(route.length_um() / 1_000_000, 3, 0);
        }
        self.vehicles.push(v);
        self.add_id.clear();
        self.add_name.clear();
    }

    /// Schedule one more outage (blank interval to fill in).
    pub fn add_outage(&mut self) {
        self.outages.push(OutageDraft { start: String::new(), end: String::new() });
    }

    /// Parse the form into a plan, or return **every** problem with its field path.
    pub fn build_plan(&self, world: &World, registry: &ProfileRegistry) -> Result<RunPlan, Vec<PlanError>> {
        let mut errors: Vec<PlanError> = Vec::new();
        let mut err = |field: String, message: String| errors.push(PlanError::new(field, message));

        let plan_id = PlanId::new(self.plan_id.trim()).map_err(|e| err("plan_id".into(), e.to_string())).ok();
        if self.title.trim().is_empty() {
            err("title".into(), "give the run a title".into());
        }
        let tick_ms = whole::<u32>(&self.tick_ms, "a tick length in milliseconds").map_err(|m| err("tick_ms".into(), m)).ok();
        let duration = whole::<u64>(&self.duration, "a duration in ticks").map_err(|m| err("duration_ticks".into(), m)).ok();
        let seed = whole::<u64>(&self.seed, "a seed").map_err(|m| err("seed".into(), m)).ok();
        if self.vehicles.is_empty() {
            err("vehicles".into(), "add at least one vehicle".into());
        }

        let mut vehicles = Vec::new();
        for (i, v) in self.vehicles.iter().enumerate() {
            let base = format!("vehicles[{i}]");
            let vehicle_id = VehicleId::new(v.id.trim()).map_err(|e| err(format!("{base}.vehicle_id"), e.to_string())).ok();
            if v.name.trim().is_empty() {
                err(format!("{base}.name"), "give the vehicle a name".into());
            }
            let profile = match &v.profile_hash {
                None => {
                    err(format!("{base}.profile_hash"), "assign a profile version".into());
                    None
                }
                Some(h) => match registry.get_by_hash(h) {
                    Some(pv) => Some((pv.profile.profile_id.clone(), h.clone())),
                    None => {
                        err(format!("{base}.profile_hash"), format!("profile version {} is not in the registry", h.get(..8).unwrap_or(h)));
                        None
                    }
                },
            };
            let depart_tick = whole::<u64>(&v.depart, "a departure tick").map_err(|m| err(format!("{base}.depart_tick"), m)).ok();
            let task = build_task(v, &base, world, &mut err);
            if let (Some(vehicle_id), Some((profile_id, profile_hash)), Some(depart_tick), Some(task)) =
                (vehicle_id, profile, depart_tick, task)
                && !v.name.trim().is_empty()
            {
                vehicles.push(VehicleAssignment {
                    vehicle_id,
                    name: v.name.trim().to_string(),
                    profile_id,
                    profile_hash,
                    depart_tick: Some(depart_tick),
                    task,
                });
            }
        }

        let mut events = Vec::new();
        for (i, o) in self.outages.iter().enumerate() {
            let base = format!("events[{i}]");
            let start = whole::<u64>(&o.start, "a start tick").map_err(|m| err(format!("{base}.start_tick"), m)).ok();
            let end = whole::<u64>(&o.end, "an end tick").map_err(|m| err(format!("{base}.end_tick"), m)).ok();
            if let (Some(start), Some(end)) = (start, end) {
                if start >= end {
                    err(
                        format!("{base}.end_tick"),
                        format!("the end tick must be after the start tick (start {start}, end {end}); the interval is [start, end)"),
                    );
                } else if let Ok(id) = EventId::new(outage_event_id(i)) {
                    events.push(TimedEvent { id, kind: TimedEventKind::TelemetryOutage, start_tick: start, end_tick: end });
                }
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }
        match (plan_id, tick_ms, duration, seed) {
            (Some(plan_id), Some(tick_ms), Some(duration_ticks), Some(seed)) => Ok(RunPlan {
                schema_version: PLAN_SCHEMA_VERSION,
                plan_id,
                title: self.title.trim().to_string(),
                exercise: world.exercise.clone(),
                tick_ms,
                duration_ticks,
                seed,
                weather: self.weather,
                vehicles,
                events,
            }),
            _ => Err(errors),
        }
    }
}

fn build_task(v: &VehicleDraft, base: &str, world: &World, err: &mut dyn FnMut(String, String)) -> Option<Task> {
    match v.motion {
        MotionKind::AerialWaypoints => build_aerial(v, base, world, err),
        MotionKind::GroundRoad => {
            let g = &v.ground;
            let route_id = match &g.route {
                Some(r) => Some(r.clone()),
                None => {
                    err(format!("{base}.task.route_id"), "choose a route".into());
                    None
                }
            };
            let start = parse_jump_km(&g.start_km).map_err(|m| err(format!("{base}.task.start_um"), format!("start chainage: {m}"))).ok();
            let end = parse_jump_km(&g.end_km).map_err(|m| err(format!("{base}.task.end_um"), format!("end chainage: {m}"))).ok();
            Some(Task::Road { route_id: route_id?, start_um: start?, end_um: end?, stops: g.stops.clone() })
        }
    }
}

fn build_aerial(v: &VehicleDraft, base: &str, world: &World, err: &mut dyn FnMut(String, String)) -> Option<Task> {
    let a = &v.aerial;
    match a.source {
        AirSource::Authored => {
            let Some(path_id) = a.path_id.clone() else {
                err(format!("{base}.task.path_id"), "choose an authored air path".into());
                return None;
            };
            let closed = world.air_paths.get(&path_id).is_some_and(|p| p.is_closed());
            let laps = laps_of(a, closed, base, err)?;
            Some(Task::AirPath { path_id, laps })
        }
        AirSource::Custom => {
            let mut ok = true;
            let mut waypoints = Vec::new();
            for (j, w) in a.waypoints.iter().enumerate() {
                let wp = format!("{base}.task.waypoints[{j}]");
                let pos = w.pos_mm().map_err(|m| err(format!("{wp}.pos"), m)).ok();
                let dwell = whole::<u32>(&w.dwell, "a dwell in ticks").map_err(|m| err(format!("{wp}.dwell_ticks"), m)).ok();
                match (pos, dwell) {
                    (Some(pos), Some(dwell_ticks)) => waypoints.push(Waypoint { pos, stop_id: w.stop.clone(), dwell_ticks }),
                    _ => ok = false,
                }
            }
            let laps = laps_of(a, a.closed, base, err);
            if !ok {
                return None;
            }
            Some(Task::Waypoints { waypoints, closed: a.closed, laps: laps? })
        }
    }
}

fn laps_of(a: &AerialDraft, closed: bool, base: &str, err: &mut dyn FnMut(String, String)) -> Option<u32> {
    if !closed {
        return Some(1);
    }
    whole::<u32>(&a.laps, "a number of laps").map_err(|m| err(format!("{base}.task.laps"), m)).ok()
}

/// Problems keyed by field path, with a record of which ones some field has displayed so the
/// rest can be listed at the bottom of the form instead of being lost.
#[derive(Debug, Default)]
pub struct ErrorSet {
    errors: Vec<PlanError>,
    claimed: RefCell<BTreeSet<usize>>,
}

impl ErrorSet {
    /// The union of `local` and `host` problems without duplicates.
    pub fn new(local: &[PlanError], host: &[PlanError]) -> Self {
        let mut errors: Vec<PlanError> = Vec::new();
        for e in local.iter().chain(host) {
            if !errors.contains(e) {
                errors.push(e.clone());
            }
        }
        Self { errors, claimed: RefCell::new(BTreeSet::new()) }
    }

    fn collect(&self, matches: impl Fn(&str) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        for (i, e) in self.errors.iter().enumerate() {
            if matches(&e.field) {
                self.claimed.borrow_mut().insert(i);
                out.push(e.message.clone());
            }
        }
        out
    }

    /// Messages for `path` and everything below it (`path.x`, `path[3]`). Marks them shown.
    pub fn at(&self, path: &str) -> Vec<String> {
        self.collect(|f| f == path || f.strip_prefix(path).is_some_and(|rest| rest.starts_with('.') || rest.starts_with('[')))
    }

    /// Messages for exactly `path`. Marks them shown.
    pub fn exact(&self, path: &str) -> Vec<String> {
        self.collect(|f| f == path)
    }

    /// Problems no field has shown so far.
    pub fn unclaimed(&self) -> Vec<&PlanError> {
        let claimed = self.claimed.borrow();
        self.errors.iter().enumerate().filter(|(i, _)| !claimed.contains(i)).map(|(_, e)| e).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_hint_reads_as_simulated_time() {
        assert_eq!(duration_hint("900", "1000").as_deref(), Some("= 15 min"));
        assert_eq!(duration_hint("45", "1000").as_deref(), Some("= 45 s"));
        assert_eq!(duration_hint("3900", "1000").as_deref(), Some("= 1 h 5 min"));
        assert_eq!(duration_hint("90", "1000").as_deref(), Some("= 1 min 30 s"));
        assert_eq!(duration_hint("3", "500").as_deref(), Some("= 1.500 s"));
        assert_eq!(duration_hint("x", "1000"), None);
        assert_eq!(duration_hint("0", "1000").as_deref(), Some("= 0 s"));
    }

    #[test]
    fn error_paths_match_fields_and_their_children_only() {
        let set = ErrorSet::new(
            &[PlanError::new("vehicles[1].task.stops[2]", "bad stop"), PlanError::new("vehicles[1].task", "bad task")],
            &[PlanError::new("events[0].start_tick", "bad start"), PlanError::new("vehicles[1].task", "bad task")],
        );
        assert_eq!(set.at("vehicles[1].task.stops[2]"), vec!["bad stop"]);
        assert_eq!(set.at("vehicles[10]"), Vec::<String>::new(), "a longer index is not a child");
        assert_eq!(set.exact("vehicles[1].task"), vec!["bad task"], "duplicates are merged");
        assert_eq!(set.unclaimed().len(), 1);
        assert_eq!(set.at("events[0]"), vec!["bad start"]);
        assert!(set.unclaimed().is_empty());
    }

    #[test]
    fn waypoint_drafts_are_exact_millimetres() {
        let w = WaypointDraft::at_mm(100_500, -2_000, "75");
        assert_eq!((w.x_m.as_str(), w.y_m.as_str(), w.z_m.as_str()), ("100.5", "-2", "75"));
        assert_eq!(w.pos_mm().unwrap(), PosMm::new(100_500, -2_000, 75_000));
        let bad = WaypointDraft { x_m: "1.2345".into(), ..w };
        assert!(bad.pos_mm().unwrap_err().contains("x '1.2345'"));
    }
}
