//! What the author asks for: a run plan. It is compiled against a world and
//! a profile registry into an immutable [`crate::RunManifest`].

use gor_core::ids::{AirPathId, EventId, PlanId, ProfileId, RouteId, StopId, VehicleId};
use gor_core::world::{ExerciseRef, Waypoint};
use serde::{Deserialize, Serialize};

/// Plan schema versions this build reads.
pub const PLAN_SCHEMA_VERSION: u32 = 1;
/// Longest accepted run.
pub const MAX_DURATION_TICKS: u64 = 1_000_000;
/// Longest accepted tick.
pub const MAX_TICK_MS: u32 = 60_000;
/// Most laps accepted on a closed aerial path.
pub const MAX_LAPS: u32 = 1_000;
/// Largest accepted waypoint coordinate magnitude (10 000 km).
pub const MAX_COORD_MM: i64 = 10_000_000_000;

/// The weather preset. Its effect is fictional and documented: rain makes
/// every inspection dwell `ceil(3 x base / 2)` ticks instead of `base`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weather {
    #[default]
    Clear,
    Rain,
}

impl Weather {
    pub const ALL: [Weather; 2] = [Weather::Clear, Weather::Rain];

    pub fn key(self) -> &'static str {
        match self {
            Weather::Clear => "clear",
            Weather::Rain => "rain",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Weather::Clear => "Clear",
            Weather::Rain => "Rain (fictional: inspections take 1.5x as long, rounded up)",
        }
    }
    /// Dwell ticks for an inspection whose clear-weather dwell is `base`.
    pub fn dwell_ticks(self, base: u32) -> u64 {
        let base = u64::from(base);
        match self {
            Weather::Clear => base,
            // ceil(3 * base / 2)
            Weather::Rain => (3 * base).div_ceil(2),
        }
    }
}

/// What a vehicle is asked to do.
///
/// Serialised as an object tagged by `"type"`. Unknown fields are refused for
/// every variant (serde cannot do that for a unit variant of an internally
/// tagged enum, so the wire form is a separate type with an empty
/// `Stationary` struct variant).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "TaskRepr", into = "TaskRepr")]
pub enum Task {
    /// Fly an authored aerial path of the exercise.
    AirPath { path_id: AirPathId, laps: u32 },
    /// Fly user-placed waypoints (absolute heights).
    Waypoints { waypoints: Vec<Waypoint>, closed: bool, laps: u32 },
    /// Drive an authored road from `start_um` to `end_um` (chainage),
    /// inspecting `stops` on the way.
    Road { route_id: RouteId, start_um: i64, end_um: i64, stops: Vec<StopId> },
    /// Never moves (test equipment). Placed at the exercise origin.
    Stationary,
}

/// The wire form of [`Task`].
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum TaskRepr {
    AirPath { path_id: AirPathId, laps: u32 },
    Waypoints { waypoints: Vec<Waypoint>, closed: bool, laps: u32 },
    Road { route_id: RouteId, start_um: i64, end_um: i64, stops: Vec<StopId> },
    Stationary {},
}

impl From<TaskRepr> for Task {
    fn from(repr: TaskRepr) -> Task {
        match repr {
            TaskRepr::AirPath { path_id, laps } => Task::AirPath { path_id, laps },
            TaskRepr::Waypoints { waypoints, closed, laps } => Task::Waypoints { waypoints, closed, laps },
            TaskRepr::Road { route_id, start_um, end_um, stops } => Task::Road { route_id, start_um, end_um, stops },
            TaskRepr::Stationary {} => Task::Stationary,
        }
    }
}

impl From<Task> for TaskRepr {
    fn from(task: Task) -> TaskRepr {
        match task {
            Task::AirPath { path_id, laps } => TaskRepr::AirPath { path_id, laps },
            Task::Waypoints { waypoints, closed, laps } => TaskRepr::Waypoints { waypoints, closed, laps },
            Task::Road { route_id, start_um, end_um, stops } => TaskRepr::Road { route_id, start_um, end_um, stops },
            Task::Stationary => TaskRepr::Stationary {},
        }
    }
}

impl Task {
    pub fn key(&self) -> &'static str {
        match self {
            Task::AirPath { .. } => "air_path",
            Task::Waypoints { .. } => "waypoints",
            Task::Road { .. } => "road",
            Task::Stationary => "stationary",
        }
    }
}

/// One vehicle of a run: which profile version, when it departs, what it does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VehicleAssignment {
    pub vehicle_id: VehicleId,
    pub name: String,
    pub profile_id: ProfileId,
    /// Content hash of the exact profile version.
    pub profile_hash: String,
    /// `None`: never departs (stays `waiting`).
    #[serde(default)]
    pub depart_tick: Option<u64>,
    pub task: Task,
}

/// Kinds of scheduled external event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimedEventKind {
    /// The telemetry service is unavailable.
    TelemetryOutage,
}

/// A scheduled external event, in effect over `[start_tick, end_tick)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimedEvent {
    pub id: EventId,
    pub kind: TimedEventKind,
    pub start_tick: u64,
    pub end_tick: u64,
}

impl TimedEvent {
    /// Whether the event is in effect at `tick`.
    pub fn active_at(&self, tick: u64) -> bool {
        self.start_tick <= tick && tick < self.end_tick
    }
}

/// The author's request for one run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPlan {
    pub schema_version: u32,
    pub plan_id: PlanId,
    pub title: String,
    /// Which exercise base and revision the plan runs on.
    pub exercise: ExerciseRef,
    pub tick_ms: u32,
    pub duration_ticks: u64,
    /// Recorded in the manifest. Nothing in the current model is random.
    pub seed: u64,
    pub weather: Weather,
    pub vehicles: Vec<VehicleAssignment>,
    #[serde(default)]
    pub events: Vec<TimedEvent>,
}

/// One problem with a plan. `field` is a path such as
/// `vehicles[1].task.stops[2]`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, thiserror::Error)]
#[error("{field}: {message}")]
pub struct PlanError {
    pub field: String,
    pub message: String,
}

impl PlanError {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self { field: field.into(), message: message.into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rain_dwell_is_ceil_of_one_and_a_half() {
        let rain: Vec<u64> = (0..=5).map(|b| Weather::Rain.dwell_ticks(b)).collect();
        assert_eq!(rain, [0, 2, 3, 5, 6, 8]);
        let clear: Vec<u64> = (0..=5).map(|b| Weather::Clear.dwell_ticks(b)).collect();
        assert_eq!(clear, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn serialised_names_are_stable() {
        assert_eq!(serde_json::to_string(&Weather::Rain).unwrap(), "\"rain\"");
        assert_eq!(serde_json::to_string(&TimedEventKind::TelemetryOutage).unwrap(), "\"telemetry_outage\"");
        assert_eq!(serde_json::to_string(&Task::Stationary).unwrap(), r#"{"type":"stationary"}"#);
        let t = Task::AirPath { path_id: AirPathId::new("ridge").unwrap(), laps: 2 };
        assert_eq!(serde_json::to_string(&t).unwrap(), r#"{"type":"air_path","path_id":"ridge","laps":2}"#);
        assert_eq!(t.key(), "air_path");
        // Unknown task fields are refused rather than silently dropped.
        assert!(serde_json::from_str::<Task>(r#"{"type":"stationary","x":1}"#).is_err());
        assert!(serde_json::from_str::<Task>(r#"{"type":"teleport"}"#).is_err());
    }

    #[test]
    fn intervals_are_start_inclusive_end_exclusive() {
        let e = TimedEvent {
            id: EventId::new("outage-1").unwrap(),
            kind: TimedEventKind::TelemetryOutage,
            start_tick: 10,
            end_tick: 25,
        };
        assert!(!e.active_at(9));
        assert!(e.active_at(10));
        assert!(e.active_at(24));
        assert!(!e.active_at(25));
    }
}
