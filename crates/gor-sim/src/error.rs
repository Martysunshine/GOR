//! Why an engine could not be built or advanced.

use crate::plan::PlanError;

/// What went wrong building or advancing an [`crate::Engine`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SimError {
    /// [`crate::Engine::advance`] was called after the run finished (or was stopped early).
    #[error("the run is finished; no further ticks can be advanced")]
    Finished,
    /// The manifest was compiled for a different model.
    #[error("the manifest was compiled for model '{manifest}' but this engine implements '{engine}'")]
    ModelVersion { manifest: String, engine: String },
    /// The manifest is not internally consistent, or is not what its own plan compiles to.
    #[error("the manifest is not valid: {0}")]
    Manifest(String),
    /// The world given is not the world the manifest was compiled against.
    #[error(
        "the open world (state hash {found}) is not the world this run was compiled against (state hash {expected})"
    )]
    WorldMismatch { expected: String, found: String },
    /// The manifest's plan no longer compiles against the world and its profile snapshot.
    #[error("the manifest's plan does not compile against this world: {}", join_plan_errors(.0))]
    Plan(Vec<PlanError>),
}

fn join_plan_errors(errors: &[PlanError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
}
