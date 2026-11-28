//! The Stage 1 demonstration run: one aerial inspection drone flying the
//! authored Valley Yard loop on Ridge Road.
//!
//! The desktop app and `gor-headless` both build their engine from
//! [`stage1_manifest`], so "same position in the 2D view, the 3D view and the
//! headless runner" is a statement about one set of inputs, not two.

use gor_core::world::World;
use gor_exercise::ridge_road;
use gor_profiles::{ProfileRegistry, builtin_profiles};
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

/// The Stage 1 plan for `world` (the Ridge Road baseline).
pub fn stage1_plan(world: &World, registry: &ProfileRegistry) -> Result<RunPlan, DemoError> {
    use gor_core::ids::{AirPathId, PlanId, ProfileId, VehicleId};
    let profile_id = ProfileId::new("ridge-camera-v1")?;
    let version = registry.latest(&profile_id).ok_or(DemoError::MissingProfile("ridge-camera-v1"))?;
    Ok(RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("stage1-demo")?,
        title: "Stage 1 demonstration: Valley Yard inspection loop".into(),
        exercise: world.exercise.clone(),
        tick_ms: gor_core::units::DEFAULT_TICK_MS,
        duration_ticks: DEMO_DURATION_TICKS,
        seed: 1,
        weather: Weather::Clear,
        vehicles: vec![VehicleAssignment {
            vehicle_id: VehicleId::new(DEMO_DRONE_ID)?,
            name: "Ridge camera inspector".into(),
            profile_id,
            profile_hash: version.hash.clone(),
            depart_tick: Some(0),
            task: Task::AirPath { path_id: AirPathId::new(ridge_road::VALLEY_YARD_AIR_PATH)?, laps: 1 },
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
