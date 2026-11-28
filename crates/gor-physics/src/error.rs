//! Everything that can go wrong while building or updating a physics scene.
//!
//! Every variant names the offending input, so a message can be shown to the user as it is.
//! Inputs are validated *before* MuJoCo is called: MuJoCo reports some errors by ending the
//! process, which no `Result` can catch (see the crate docs for the list that remains).

use gor_core::entity::EntityError;

/// What is wrong with a scene, a terrain update or a query.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum PhysicsError {
    /// The terrain patch has samples that are not loaded (`MISSING_Q`).
    #[error(
        "terrain patch has {missing} of {total} samples missing (their chunks are not loaded); \
         load the chunks around the neighbourhood before building the scene"
    )]
    MissingSamples { missing: usize, total: usize },

    /// A height field needs at least 2 x 2 samples.
    #[error("terrain patch is {cols} x {rows} samples; a height field needs at least 2 x 2")]
    PatchTooSmall { cols: u32, rows: u32 },

    /// One scene never holds more than a bounded neighbourhood of terrain.
    #[error(
        "terrain patch is {cols} x {rows} samples; one scene holds at most {max_side} per side and \
         {max_samples} in total (a neighbourhood is bounded, the corridor is never loaded whole)"
    )]
    PatchTooLarge {
        cols: u32,
        rows: u32,
        max_side: u32,
        max_samples: usize,
    },

    /// `cols * rows` does not match the number of samples supplied.
    #[error("terrain patch declares {cols} x {rows} = {expected} samples but holds {found}")]
    PatchSizeMismatch {
        cols: u32,
        rows: u32,
        expected: usize,
        found: usize,
    },

    /// Samples outside the fixed normalisation range.
    #[error(
        "{count} terrain samples lie outside the fixed height range {z_min_mm}..={z_max_mm} mm \
         (first at column {first_col}, row {first_row}: {first_height_mm} mm)"
    )]
    HeightOutOfRange {
        count: usize,
        z_min_mm: i64,
        z_max_mm: i64,
        first_col: u32,
        first_row: u32,
        first_height_mm: i64,
    },

    /// A terrain update that does not lie inside the scene's height field.
    #[error(
        "terrain update covers samples ({i0}, {j0}) to ({i1}, {j1}), which is not inside the scene's \
         height field ({gi0}, {gj0}) to ({gi1}, {gj1})"
    )]
    UpdateOutsideGrid {
        i0: i64,
        j0: i64,
        i1: i64,
        j1: i64,
        gi0: i64,
        gj0: i64,
        gi1: i64,
        gj1: i64,
    },

    /// A number, size or count that cannot be used.
    #[error("{field}: {message}")]
    Invalid { field: String, message: String },

    /// An entity that fails its own validation.
    #[error("entity '{id}': {source}")]
    InvalidEntity { id: String, source: EntityError },

    /// An entity that cannot be seen from this terrain at all.
    #[error(
        "entity '{id}' at ({x_mm}, {y_mm}) mm is entirely outside the terrain patch; \
         pass only the objects in the neighbourhood"
    )]
    EntityOutsideTerrain { id: String, x_mm: i64, y_mm: i64 },

    /// The same ID twice among entities, vehicles or routes.
    #[error("{what} '{id}' appears more than once")]
    Duplicate { what: &'static str, id: String },

    /// A vehicle ID that is empty or not a valid identifier.
    #[error("vehicle id '{id}' is not valid: {message}")]
    InvalidVehicleId { id: String, message: String },

    /// A route ID or point list that cannot be drawn.
    #[error("route '{id}': {message}")]
    InvalidRoute { id: String, message: String },

    /// The scene has no vehicle with this ID.
    #[error("no vehicle '{0}' in this scene")]
    UnknownVehicle(String),

    /// MuJoCo's own compile error, verbatim.
    #[error("MuJoCo could not compile the scene: {0}")]
    Compile(String),

    /// MuJoCo could not allocate its simulation data.
    #[error("MuJoCo could not create the simulation data: {0}")]
    Data(String),

    /// The compiled model is not what the scene expected (a bug, reported rather than ignored).
    #[error("internal inconsistency: {0}")]
    Internal(String),
}

impl PhysicsError {
    pub(crate) fn invalid(field: impl Into<String>, message: impl Into<String>) -> Self {
        PhysicsError::Invalid {
            field: field.into(),
            message: message.into(),
        }
    }
}
