//! The one world snapshot.
//!
//! The engine emits a [`WorldSnapshot`] at every tick. The 2D canvas, the 3D
//! worker and the headless CLI all read **this** value and nothing else for
//! tick, vehicle identity, position, energy and service state. Its
//! [`digest`](WorldSnapshot::digest) is echoed back by the 3D worker with every
//! frame, which is how the app proves both views are showing the same state.
//!
//! Camera, selection and playback speed are *view* state and are deliberately
//! not part of it.

use crate::canon::digest_of;
use crate::geom::PosMm;
use crate::ids::{EntityId, LandmarkId, ProfileId, SegmentId, StopId, VehicleId};
use crate::world::ExerciseRef;
use serde::{Deserialize, Serialize};

/// How a vehicle moves. Each is an explicit engine implementation; a new one
/// requires an engine change, a schema change if needed, and a behaviour test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionKind {
    /// Flies fixed waypoints at absolute heights.
    AerialWaypoints,
    /// Follows an authored road; stops at the entry of a closed segment.
    GroundRoad,
}

impl MotionKind {
    pub const ALL: [MotionKind; 2] = [MotionKind::AerialWaypoints, MotionKind::GroundRoad];
    pub fn key(self) -> &'static str {
        match self {
            MotionKind::AerialWaypoints => "aerial_waypoints",
            MotionKind::GroundRoad => "ground_road",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            MotionKind::AerialWaypoints => "Aerial, fixed waypoints",
            MotionKind::GroundRoad => "Ground, follows road",
        }
    }
}

/// What a vehicle is doing at a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VehicleMode {
    /// Not yet departed.
    Waiting,
    /// Travelling.
    Moving,
    /// Holding at a stop or waypoint to inspect it.
    Inspecting,
    /// Stopped at the entry of a closed road segment.
    Blocked,
    /// Holding position because the telemetry service is unavailable
    /// (profile behaviour `pause_until_restored`). Distinct from the user
    /// pausing playback, which is not a domain state at all.
    PausedOutage,
    /// Battery empty; no further motion or observations.
    Exhausted,
    /// Reached the end of its path.
    Finished,
}

impl VehicleMode {
    pub fn key(self) -> &'static str {
        match self {
            VehicleMode::Waiting => "waiting",
            VehicleMode::Moving => "moving",
            VehicleMode::Inspecting => "inspecting",
            VehicleMode::Blocked => "blocked",
            VehicleMode::PausedOutage => "paused_outage",
            VehicleMode::Exhausted => "exhausted",
            VehicleMode::Finished => "finished",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            VehicleMode::Waiting => "Waiting",
            VehicleMode::Moving => "Moving",
            VehicleMode::Inspecting => "Inspecting",
            VehicleMode::Blocked => "Blocked at closed segment",
            VehicleMode::PausedOutage => "Paused: telemetry unavailable",
            VehicleMode::Exhausted => "Battery exhausted",
            VehicleMode::Finished => "Finished",
        }
    }
}

/// Canonical state of one vehicle at one tick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleState {
    pub id: VehicleId,
    pub name: String,
    pub motion: MotionKind,
    pub profile_id: ProfileId,
    /// Content hash of the exact profile version used.
    pub profile_hash: String,
    /// Distance travelled along the vehicle's path.
    pub progress_um: i64,
    /// Exercise-wide position.
    pub pos: PosMm,
    pub mode: VehicleMode,
    /// Remaining energy.
    pub energy_uj: i64,
    /// Usable battery capacity.
    pub capacity_uj: i64,
    /// Observations currently held on board, waiting for the service.
    pub buffered: u32,
    /// Observations lost so far because the buffer was full.
    pub overflowed: u32,
    /// The closed segment this vehicle is stopped at, when `mode == Blocked`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_segment: Option<SegmentId>,
    /// The stop being inspected, when `mode == Inspecting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_stop: Option<StopId>,
}

/// Canonical state of the exercise at one tick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub exercise: ExerciseRef,
    /// [`crate::world::World::state_hash`] of the authored world this run uses.
    pub world_hash: String,
    pub tick: u64,
    /// Duration of one tick.
    pub tick_ms: u32,
    /// Whether the telemetry service is available at this tick.
    pub service_available: bool,
    /// Vehicles in ascending ID order.
    pub vehicles: Vec<VehicleState>,
}

impl WorldSnapshot {
    /// SHA-256 of the canonical JSON of this snapshot.
    pub fn digest(&self) -> String {
        digest_of(self).expect("a snapshot is integer-only")
    }

    /// Look up a vehicle.
    pub fn vehicle(&self, id: &VehicleId) -> Option<&VehicleState> {
        self.vehicles.iter().find(|v| &v.id == id)
    }

    /// Simulated time since tick 0, milliseconds.
    pub fn elapsed_ms(&self) -> u64 {
        self.tick * u64::from(self.tick_ms)
    }
}

/// What the user has selected. Shared by both views; not canonical.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "snake_case")]
pub enum Selection {
    Vehicle(VehicleId),
    Entity(EntityId),
    Landmark(LandmarkId),
    Stop(StopId),
    Segment(SegmentId),
}

impl Selection {
    /// `"vehicle:drone-1"`, `"landmark:mast-hill"`, ...
    pub fn key(&self) -> String {
        match self {
            Selection::Vehicle(id) => format!("vehicle:{id}"),
            Selection::Entity(id) => format!("entity:{id}"),
            Selection::Landmark(id) => format!("landmark:{id}"),
            Selection::Stop(id) => format!("stop:{id}"),
            Selection::Segment(id) => format!("segment:{id}"),
        }
    }

    /// Parse the form produced by [`Selection::key`].
    pub fn parse(key: &str) -> Option<Selection> {
        let (kind, id) = key.split_once(':')?;
        Some(match kind {
            "vehicle" => Selection::Vehicle(VehicleId::new(id).ok()?),
            "entity" => Selection::Entity(EntityId::new(id).ok()?),
            "landmark" => Selection::Landmark(LandmarkId::new(id).ok()?),
            "stop" => Selection::Stop(StopId::new(id).ok()?),
            "segment" => Selection::Segment(SegmentId::new(id).ok()?),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ExerciseId;

    fn snapshot() -> WorldSnapshot {
        WorldSnapshot {
            exercise: ExerciseRef {
                exercise_id: ExerciseId::new("ridge-road").unwrap(),
                base_hash: "ab".repeat(32),
                revision_id: None,
            },
            world_hash: "cd".repeat(32),
            tick: 100,
            tick_ms: 1_000,
            service_available: true,
            vehicles: vec![VehicleState {
                id: VehicleId::new("drone-1").unwrap(),
                name: "Ridge camera".into(),
                motion: MotionKind::AerialWaypoints,
                profile_id: ProfileId::new("ridge-camera-v1").unwrap(),
                profile_hash: "ef".repeat(32),
                progress_um: 800_000_000,
                pos: PosMm::from_m(41_500, 300, 120),
                mode: VehicleMode::Moving,
                energy_uj: 100,
                capacity_uj: 200,
                buffered: 0,
                overflowed: 0,
                blocked_segment: None,
                at_stop: None,
            }],
        }
    }

    #[test]
    fn digest_is_stable_and_sensitive() {
        let a = snapshot();
        let mut b = snapshot();
        assert_eq!(a.digest(), b.digest());
        assert_eq!(a.digest().len(), 64);
        b.vehicles[0].pos.x_mm += 1; // one millimetre
        assert_ne!(a.digest(), b.digest());
        let mut c = snapshot();
        c.tick += 1;
        assert_ne!(a.digest(), c.digest());
    }

    #[test]
    fn serialised_names_are_stable() {
        let json = crate::canon::to_canonical_string(&snapshot()).unwrap();
        assert!(json.contains("\"motion\":\"aerial_waypoints\""), "{json}");
        assert!(json.contains("\"mode\":\"moving\""), "{json}");
        assert!(!json.contains("blocked_segment"), "absent options are omitted: {json}");
        assert_eq!(MotionKind::GroundRoad.key(), "ground_road");
        assert_eq!(VehicleMode::PausedOutage.key(), "paused_outage");
    }

    #[test]
    fn snapshot_round_trips() {
        let s = snapshot();
        let back: WorldSnapshot = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(s.elapsed_ms(), 100_000);
        assert!(s.vehicle(&VehicleId::new("drone-1").unwrap()).is_some());
        assert!(s.vehicle(&VehicleId::new("rover-1").unwrap()).is_none());
    }

    #[test]
    fn selection_keys_round_trip() {
        for sel in [
            Selection::Vehicle(VehicleId::new("drone-1").unwrap()),
            Selection::Entity(EntityId::new("tower").unwrap()),
            Selection::Landmark(LandmarkId::new("mast-hill").unwrap()),
            Selection::Stop(StopId::new("valley-yard").unwrap()),
            Selection::Segment(SegmentId::new("seg-041").unwrap()),
        ] {
            assert_eq!(Selection::parse(&sel.key()), Some(sel));
        }
        assert_eq!(Selection::parse("nonsense"), None);
        assert_eq!(Selection::parse("vehicle:Bad Id"), None);
    }
}
