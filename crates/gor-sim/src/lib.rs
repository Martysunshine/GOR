//! The single owner of simulation time: engine, run controller, manifest,
//! events, recording.
//!
//! * [`RunPlan`] is what an author asks for. [`RunManifest::compile`] checks it
//!   against a [`gor_core::world::World`] and a [`gor_profiles::ProfileRegistry`]
//!   and resolves everything the run depends on into an immutable manifest.
//! * [`Engine`] implements `docs/TICK_SEMANTICS.md` exactly. It is the only code
//!   that advances simulated time; the UI and the headless runner only observe
//!   it (and decide *when* to call [`Engine::advance`]).
//! * [`RunController`] adds pause / resume / single-step / per-frame stepping on
//!   top of an engine. Pausing changes when ticks are computed, never what they
//!   contain, and is never recorded.
//! * [`RunSummary`] and [`RunRecord`] are the evidence a finished run leaves
//!   behind; a record written to files can be read back and re-validated.
//!
//! Everything here is integer-only (micrometres, microjoules, ticks,
//! millimetres), uses ordered collections, and does no I/O.

#![forbid(unsafe_code)]

mod controller;
mod engine;
mod error;
mod manifest;
mod observation;
mod plan;
mod record;
mod summary;

pub use controller::RunController;
pub use engine::Engine;
pub use error::SimError;
pub use manifest::{
    MANIFEST_FORMAT_VERSION, MAX_PATH_UM, MAX_WAYPOINTS, ResolvedAssignment, ResolvedPath, ResolvedStop, RunManifest,
};
pub use observation::{Observation, ObservationFate};
pub use plan::{
    MAX_COORD_MM, MAX_DURATION_TICKS, MAX_LAPS, MAX_TICK_MS, PLAN_SCHEMA_VERSION, PlanError, RunPlan, Task, TimedEvent,
    TimedEventKind, VehicleAssignment, Weather,
};
pub use record::{
    EVENTS_FILE, MANIFEST_FILE, OBSERVATIONS_FILE, RunRecord, STATES_FILE, SUMMARY_FILE,
};
pub use summary::{FirstBlocked, RunSummary, VehicleSummary};
