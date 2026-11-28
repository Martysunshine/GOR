//! The Stage 1 demonstration run: one aerial inspection drone flying the
//! authored Valley Yard loop on Ridge Road.
//!
//! The desktop app and `gor-headless` both build their engine from
//! [`stage1_manifest`], so "same position in the 2D view, the 3D view and the
//! headless runner" is a statement about one set of inputs, not two.

use gor_core::world::World;
use gor_exercise::ridge_road;
use gor_profiles::{ProfileRegistry, builtin_profiles};
use gor_core::ids::AirPathId;
use gor_sim::{RunManifest, RunPlan, Task, VehicleAssignment, Weather};
use std::sync::Arc;

/// Vehicle ID of the demonstration drone.
pub const DEMO_DRONE_ID: &str = "drone-1";
/// Planned duration in ticks (15 simulated minutes at 1 s per tick).
pub const DEMO_DURATION_TICKS: u64 = 900;

/// Why the demonstration run could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum DemoError {
    #[error("builtin profile '{0}' is missing")]
    MissingProfile(&'static str),
    #[error("invalid demo identifier: {0}")]
    Id(#[from] gor_core::ids::IdError),
    #[error("run plan rejected:\n{}", .0.iter().map(|e| format!("  {}: {}", e.field, e.message)).collect::<Vec<_>>().join("\n"))]
    Plan(Vec<gor_sim::PlanError>),
}

/// A registry holding the builtin profiles.
pub fn builtin_registry() -> ProfileRegistry {
    let mut registry = ProfileRegistry::default();
    for profile in builtin_profiles() {
        registry.add(profile);
    }
    registry
}

/// The air path the preview drone flies in `world`: Ridge Road's Valley Yard
/// loop when the exercise has it (so Ridge Road is unchanged), otherwise the
/// first air path by ID, so every exercise (including real-terrain packs)
/// opens. `None` when the exercise has no air path at all.
pub fn preview_air_path(world: &World) -> Option<AirPathId> {
    let valley = AirPathId::new(ridge_road::VALLEY_YARD_AIR_PATH).ok()?;
    if world.air_paths.contains_key(&valley) {
        return Some(valley);
    }
    world.air_paths.keys().next().cloned()
}

/// Display name of the preview vehicle. Ridge Road keeps its authored "Ridge camera inspector";
/// any other exercise gets the generic [`GENERIC_PREVIEW_VEHICLE_NAME`], so a Ukraine pack never
/// shows a Ridge Road name. (Names are not part of any event, so digests are unaffected.)
pub fn preview_vehicle_name(world: &World) -> String {
    let ridge = AirPathId::new(ridge_road::VALLEY_YARD_AIR_PATH).ok().is_some_and(|id| world.air_paths.contains_key(&id));
    if ridge { RIDGE_PREVIEW_VEHICLE_NAME } else { GENERIC_PREVIEW_VEHICLE_NAME }.to_string()
}

/// The preview vehicle's name on Ridge Road.
pub const RIDGE_PREVIEW_VEHICLE_NAME: &str = "Ridge camera inspector";
/// The preview vehicle's name on every other exercise.
pub const GENERIC_PREVIEW_VEHICLE_NAME: &str = "Inspection drone";

/// The Stage 1 plan for `world`: one aerial inspector flying the exercise's
/// own air path (Ridge Road: the Valley Yard loop). An exercise with no air
/// path gets the same vehicle parked (a stationary preview), so opening an
/// exercise never fails because of the preview.
pub fn stage1_plan(world: &World, registry: &ProfileRegistry) -> Result<RunPlan, DemoError> {
    use gor_core::ids::{PlanId, ProfileId, VehicleId};
    let (task, title) = match preview_air_path(world) {
        Some(path_id) => {
            let name = world.air_paths.get(&path_id).map(|p| p.name().to_string()).unwrap_or_default();
            (Task::AirPath { path_id, laps: 1 }, format!("Stage 1 demonstration: {name}"))
        }
        None => (Task::Stationary, "Stage 1 demonstration: stationary preview".to_string()),
    };
    let profile_id = ProfileId::new("ridge-camera-v1")?;
    let version = registry.latest(&profile_id).ok_or(DemoError::MissingProfile("ridge-camera-v1"))?;
    let vehicle_name = preview_vehicle_name(world);
    Ok(RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("stage1-demo")?,
        title,
        exercise: world.exercise.clone(),
        tick_ms: gor_core::units::DEFAULT_TICK_MS,
        duration_ticks: DEMO_DURATION_TICKS,
        seed: 1,
        weather: Weather::Clear,
        vehicles: vec![VehicleAssignment {
            vehicle_id: VehicleId::new(DEMO_DRONE_ID)?,
            name: vehicle_name,
            profile_id,
            profile_hash: version.hash.clone(),
            depart_tick: Some(0),
            task,
        }],
        events: Vec::new(),
    })
}

/// Compile the Stage 1 manifest for `world`.
pub fn stage1_manifest(world: &World) -> Result<RunManifest, DemoError> {
    let registry = builtin_registry();
    let plan = stage1_plan(world, &registry)?;
    RunManifest::compile(world, &plan, &registry).map_err(DemoError::Plan)
}

/// Compile the manifest and start an engine at tick 0.
pub fn stage1_engine(world: Arc<World>) -> Result<gor_sim::Engine, Box<dyn std::error::Error>> {
    let manifest = stage1_manifest(&world)?;
    Ok(gor_sim::Engine::new(world, manifest)?)
}

// ---------------------------------------------------------------------------
// Stage 3: the demonstration pair
// ---------------------------------------------------------------------------

/// Vehicle ID of the Stage 3 ground rover.
pub const STAGE3_ROVER_ID: &str = "rover-1";
/// Vehicle ID of the Stage 3 aerial inspector.
pub const STAGE3_DRONE_ID: &str = "drone-1";
/// The rover's builtin profile.
pub const STAGE3_ROVER_PROFILE: &str = "valley-rover-v1";
/// The drone's builtin profile (buffer 20, observation period 5).
pub const STAGE3_DRONE_PROFILE: &str = "ridge-camera-v1";
/// The stops the rover is asked to inspect, in travel order.
pub const STAGE3_ROVER_STOPS: [&str; 3] = ["mast-hill", "valley-yard", "ridge-pumping"];
/// The rover drives from this chainage (36.0 km) ...
pub const STAGE3_ROVER_START_UM: i64 = 36_000_000_000;
/// ... to this one (47.0 km).
pub const STAGE3_ROVER_END_UM: i64 = 47_000_000_000;
/// Telemetry outage `[start, end)` in ticks.
pub const STAGE3_OUTAGE: (u64, u64) = (200, 420);
/// Event ID of the outage.
pub const STAGE3_OUTAGE_ID: &str = "outage-1";
/// Seed (nothing in the current model is random; it is recorded).
pub const STAGE3_SEED: u64 = 1;
/// Planned duration in ticks (40 simulated minutes at 1 s per tick).
///
/// The rover covers 11 km at 6 m/s: 11,000 / 6 = 1,833.3 ticks. Each leg is
/// rounded up to whole 6 m steps (0 m to the first stop, 5,500 m to
/// `valley-yard`, 5,300 m to `ridge-pumping`, 200 m to the end: 0 + 917 + 884 +
/// 34 = 1,835 moving ticks), plus 3 + 6 + 8 ticks of dwell and the one tick the
/// first arrival takes: it finishes at tick 1 + 3 + 917 + 6 + 884 + 8 + 34 =
/// 1,853 on the baseline. 2,400 leaves 547 ticks of margin, so the run ends with
/// every vehicle idle and the outage long over.
pub const STAGE3_DURATION_TICKS: u64 = 2_400;

/// Which of the two paired scenarios a Stage 3 plan runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage3Variant {
    /// The installed Ridge Road baseline (no revision).
    Baseline,
    /// The reference "After storm" revision (seg-041 closed, ...).
    AfterStorm,
}

impl Stage3Variant {
    pub const ALL: [Stage3Variant; 2] = [Stage3Variant::Baseline, Stage3Variant::AfterStorm];

    /// The command-line name: `baseline` or `after-storm`.
    pub fn key(self) -> &'static str {
        match self {
            Stage3Variant::Baseline => "baseline",
            Stage3Variant::AfterStorm => "after-storm",
        }
    }

    pub fn from_key(key: &str) -> Option<Stage3Variant> {
        Stage3Variant::ALL.into_iter().find(|v| v.key() == key)
    }

    /// The revision the variant runs on (`None`: the baseline).
    pub fn revision_id(self) -> Option<&'static str> {
        match self {
            Stage3Variant::Baseline => None,
            Stage3Variant::AfterStorm => Some(crate::storm::AFTER_STORM_REVISION_ID),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Stage3Variant::Baseline => "Stage 3 demonstration: rover and drone on Ridge Road (Baseline)",
            Stage3Variant::AfterStorm => "Stage 3 demonstration: rover and drone on Ridge Road (After storm)",
        }
    }
}

/// The Stage 3 demonstration plan for `variant`.
///
/// Both variants carry the **same** vehicles, profile versions, seed, tick
/// length, duration and outage; only `exercise.revision_id` differs, so a
/// comparison of the pair has exactly one intended difference. `world` may be
/// either the baseline or the After storm world: only its exercise reference
/// (`exercise_id`, `base_hash`) is used.
///
/// * `rover-1`: `valley-rover-v1` drives `ridge-road` from 36.0 km to 47.0 km,
///   inspecting `mast-hill`, `valley-yard` and `ridge-pumping`.
/// * `drone-1`: `ridge-camera-v1` (buffer 20, period 5) flies `valley-yard-loop` once.
/// * A telemetry outage over ticks `[200, 420)`.
pub fn stage3_plan(world: &World, registry: &ProfileRegistry, variant: Stage3Variant) -> Result<RunPlan, DemoError> {
    use gor_core::ids::{EventId, PlanId, ProfileId, RevisionId, RouteId, StopId, VehicleId};
    use gor_sim::{TimedEvent, TimedEventKind};

    let version_of = |id: &'static str| -> Result<(ProfileId, String), DemoError> {
        let profile_id = ProfileId::new(id)?;
        let version = registry.latest(&profile_id).ok_or(DemoError::MissingProfile(id))?;
        Ok((profile_id, version.hash.clone()))
    };
    let (rover_profile, rover_hash) = version_of(STAGE3_ROVER_PROFILE)?;
    let (drone_profile, drone_hash) = version_of(STAGE3_DRONE_PROFILE)?;

    let mut exercise = world.exercise.clone();
    exercise.revision_id = variant.revision_id().map(RevisionId::new).transpose()?;
    let stops = STAGE3_ROVER_STOPS.iter().map(|s| StopId::new(*s)).collect::<Result<Vec<_>, _>>()?;
    Ok(RunPlan {
        schema_version: gor_sim::PLAN_SCHEMA_VERSION,
        plan_id: PlanId::new(format!("stage3-{}", variant.key()))?,
        title: variant.title().into(),
        exercise,
        tick_ms: gor_core::units::DEFAULT_TICK_MS,
        duration_ticks: STAGE3_DURATION_TICKS,
        seed: STAGE3_SEED,
        weather: Weather::Clear,
        vehicles: vec![
            VehicleAssignment {
                vehicle_id: VehicleId::new(STAGE3_DRONE_ID)?,
                name: "Ridge camera inspector".into(),
                profile_id: drone_profile,
                profile_hash: drone_hash,
                depart_tick: Some(0),
                task: Task::AirPath { path_id: AirPathId::new(ridge_road::VALLEY_YARD_AIR_PATH)?, laps: 1 },
            },
            VehicleAssignment {
                vehicle_id: VehicleId::new(STAGE3_ROVER_ID)?,
                name: "Valley maintenance rover".into(),
                profile_id: rover_profile,
                profile_hash: rover_hash,
                depart_tick: Some(0),
                task: Task::Road {
                    route_id: RouteId::new(ridge_road::ROUTE_ID)?,
                    start_um: STAGE3_ROVER_START_UM,
                    end_um: STAGE3_ROVER_END_UM,
                    stops,
                },
            },
        ],
        events: vec![TimedEvent {
            id: EventId::new(STAGE3_OUTAGE_ID)?,
            kind: TimedEventKind::TelemetryOutage,
            start_tick: STAGE3_OUTAGE.0,
            end_tick: STAGE3_OUTAGE.1,
        }],
    })
}

/// Compile the Stage 3 manifest for `variant` against `world`, which must be
/// the world of that variant (the baseline for [`Stage3Variant::Baseline`],
/// the replayed After storm revision for [`Stage3Variant::AfterStorm`]).
pub fn stage3_manifest(
    world: &World,
    registry: &ProfileRegistry,
    variant: Stage3Variant,
) -> Result<RunManifest, DemoError> {
    let plan = stage3_plan(world, registry, variant)?;
    RunManifest::compile(world, &plan, registry).map_err(DemoError::Plan)
}

/// An engine at tick 0 for the Stage 3 demonstration of `variant`.
pub fn stage3_engine(
    world: Arc<World>,
    registry: &ProfileRegistry,
    variant: Stage3Variant,
) -> Result<gor_sim::Engine, Box<dyn std::error::Error>> {
    let manifest = stage3_manifest(&world, registry, variant)?;
    Ok(gor_sim::Engine::new(world, manifest)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_vehicle_is_named_for_the_exercise_not_for_ridge_road() {
        let assets = crate::AssetRoot::discover(None).expect("repository assets");
        let registry = builtin_registry();
        let ridge = crate::worlds::load_baseline(&assets, "ridge-road").expect("ridge road");
        let plan = stage1_plan(&ridge, &registry).unwrap();
        assert_eq!(plan.vehicles[0].name, RIDGE_PREVIEW_VEHICLE_NAME);
        let fastiv = crate::worlds::load_baseline(&assets, "ukraine-fastiv-power").expect("fastiv pack");
        let plan = stage1_plan(&fastiv, &registry).unwrap();
        assert_eq!(plan.vehicles[0].name, GENERIC_PREVIEW_VEHICLE_NAME);
        assert!(!plan.vehicles[0].name.contains("Ridge"));
    }

    #[test]
    fn variants_have_stable_keys_and_revisions() {
        assert_eq!(Stage3Variant::Baseline.key(), "baseline");
        assert_eq!(Stage3Variant::AfterStorm.key(), "after-storm");
        for v in Stage3Variant::ALL {
            assert_eq!(Stage3Variant::from_key(v.key()), Some(v));
        }
        assert_eq!(Stage3Variant::from_key("sideways"), None);
        assert_eq!(Stage3Variant::Baseline.revision_id(), None);
        assert_eq!(Stage3Variant::AfterStorm.revision_id(), Some("after-storm"));
        assert_ne!(Stage3Variant::Baseline.title(), Stage3Variant::AfterStorm.title());
    }

    #[test]
    fn the_stage3_constants_are_the_documented_ones() {
        assert_eq!(STAGE3_OUTAGE, (200, 420));
        assert_eq!(STAGE3_DURATION_TICKS, 2_400);
        assert_eq!(STAGE3_ROVER_START_UM, 36_000_000_000);
        assert_eq!(STAGE3_ROVER_END_UM, 47_000_000_000);
        assert_eq!(STAGE3_ROVER_STOPS, ["mast-hill", "valley-yard", "ridge-pumping"]);
    }

    #[test]
    fn a_registry_without_the_profiles_is_an_actionable_error() {
        let world = crate::worlds::load_baseline(
            &crate::AssetRoot::discover(None).expect("repository assets"),
            "ridge-road",
        )
        .expect("ridge road");
        let err = stage3_plan(&world, &ProfileRegistry::new(), Stage3Variant::Baseline).unwrap_err();
        assert!(matches!(err, DemoError::MissingProfile("valley-rover-v1")), "{err}");
        assert!(err.to_string().contains("valley-rover-v1"));
    }
}
