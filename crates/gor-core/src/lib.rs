//! # gor-core — the frozen contract
//!
//! Everything every other crate agrees on lives here: units, identifiers,
//! canonical serialisation, the terrain grid, routes, entities, the world, the
//! one world snapshot that both views project, domain events and pack
//! manifests.
//!
//! ## Rules this crate enforces for the whole workspace
//!
//! * **Frame of reference.** Exercise-local, metric, right-handed:
//!   `x` = east, `y` = north, `z` = up. Stored as integers.
//! * **Units are in the field name.** `_mm` millimetres, `_um` micrometres,
//!   `_uj` microjoules, `_ms` milliseconds, `_mdeg` millidegrees, `_q` terrain
//!   height quanta (see [`terrain::ChunkSpec::z_quantum_mm`]). There are no
//!   bare numbers with implied units.
//! * **Canonical state is integer-only.** No floating point, no wall clock, no
//!   trigonometry and no unordered iteration may influence anything that is
//!   hashed, compared between runs, or written to an event log. Floats are for
//!   drawing only. [`canon::to_canonical_bytes`] rejects floats outright.
//! * **Ordered collections.** Maps and sets that reach canonical output are
//!   `BTreeMap` / `BTreeSet`, never `HashMap` / `HashSet`.
//!
//! This crate has no I/O, no windowing, no MuJoCo and no `unsafe`.

#![forbid(unsafe_code)]

pub mod canon;
pub mod entity;
pub mod event;
pub mod geom;
pub mod ids;
pub mod imagery;
pub mod layers;
pub mod pack;
pub mod route;
pub mod scene3d;
pub mod snapshot;
pub mod terrain;
pub mod units;
pub mod world;

pub use imagery::{Imagery, ImageryError, ImageryInfo, ImageryMeta};
pub use layers::{AreaClass, LayerArea, LayerLine, LayersError, LineClass, MapLayers};

/// Version of the simulation model (tick semantics, behaviours, units).
/// Recorded in every run manifest and bundle. Bump on any change that can
/// alter a canonical event trace.
pub const MODEL_VERSION: &str = "gor-model-1";

/// Shown on every screen, report and bundle. Required by the project's own
/// design documents: results are indicative, not validated.
pub const INDICATIVE_LABEL: &str = "Indicative simulation \u{2014} fictional profiles and authored outages \u{2014} not validated for operational planning.";

/// Shown wherever an authored (non-geographic) exercise is open.
pub const FICTIONAL_LOCATION_LABEL: &str =
    "Fictional exercise in local metres \u{2014} not located on the atlas.";

/// Build identifier: crate version plus the git revision when the build
/// script of the binary supplies one. Excluded from canonical digests.
pub fn build_id(git_describe: Option<&str>) -> String {
    match git_describe {
        Some(rev) if !rev.is_empty() => format!("gor {} ({rev})", env!("CARGO_PKG_VERSION")),
        _ => format!("gor {}", env!("CARGO_PKG_VERSION")),
    }
}
