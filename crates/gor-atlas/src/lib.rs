//! # gor-atlas — the offline regional reference atlas
//!
//! Loads the atlas pack (`assets/atlas/ukraine-region/`): country outlines
//! under three boundary conventions, lakes, rivers, populated places and a
//! low-resolution relief overview, each with its source attribution. A
//! Ukraine-first pack also carries a finer 30 arc-second relief over Ukraine
//! ([`AtlasPack::relief_detail`]), the oblasts ([`AtlasPack::oblasts`]) and
//! coarse highways ([`AtlasPack::roads`]); all three are optional.
//!
//! * [`AtlasPack::open`] verifies every listed asset (presence, size,
//!   SHA-256, content hash) through [`gor_core::pack::verify_assets`] before
//!   parsing anything, and reports every problem as a
//!   [`gor_core::pack::PackError`] that names the asset and the remedy.
//! * Opening is read-only and offline: nothing is written into the pack and
//!   nothing touches the network.
//! * Projection and triangulation happen once at load. Every `_km` value is in
//!   the pack's [`Projection`] (equirectangular, x east, y north, kilometres).
//!
//! The atlas is display/reference data, not canonical simulation state, so
//! this crate uses `f64` for projection and shading. Nothing here may feed a
//! canonical digest.

#![forbid(unsafe_code)]

mod layers;
mod manifest;
mod pack;
mod projection;
mod relief;

#[cfg(any(test, feature = "fixture"))]
pub mod fixture;

#[cfg(test)]
mod tests;

pub use layers::{
    DEFAULT_RANK, FEATURECLA_NATIONAL_CAPITAL, FEATURECLA_REGIONAL_CAPITALS, LAYER_SCHEMA_VERSION, LineFeature,
    LineLayer, Mesh2, PointFeature, PointLayer, PolygonFeature, PolygonLayer,
};
pub use manifest::{
    AtlasManifest, BoundaryConvention, Bounds, Geometry, InputSpec, LayerSpec, ProjectionSpec, ReliefDetailSpec,
    ReliefSpec, SourceSpec,
};
pub use pack::{AtlasPack, DirSource};
pub use projection::{EARTH_RADIUS_KM, LonLat, Projection};
pub use relief::{
    MASK_LAND, MASK_SOURCE_PRESENT, Relief, ReliefGeoref, ReliefSample, SEA_RGBA, ShadeStyle, hypsometric_tint,
};

/// Atlas manifest schema versions this build reads.
pub const ATLAS_SCHEMA_VERSION: u32 = 1;

/// `pack_type` of an atlas pack.
pub const ATLAS_PACK_TYPE: &str = "atlas";

/// Where the bundled atlas lives, relative to the repository / install root.
/// Named in the remedy of every pack error.
pub const DEFAULT_PACK_DIR: &str = "assets/atlas/ukraine-region";

/// The manifest file name inside a pack.
pub const MANIFEST_FILE: &str = "manifest.json";

/// Layer ids the loader requires besides the country layers.
pub const LAKES_LAYER: &str = "lakes";
pub const RIVERS_LAYER: &str = "rivers";
pub const PLACES_LAYER: &str = "places";
/// Optional layers of a Ukraine-first pack (absent in older packs).
pub const OBLASTS_LAYER: &str = "oblasts_ukr";
pub const ROADS_LAYER: &str = "roads_ukr";
/// Feature id of Ukraine in the country layers (`ADM0_A3`).
pub const UKRAINE_ID: &str = "UKR";

/// Triangulates one polygon with holes (earcut, the same triangulation the atlas layers use).
/// `flat_xy` holds the outer ring and then each hole as `x, y` pairs, rings open (the first point
/// not repeated); `hole_starts` is the vertex index at which each hole begins. Returns vertex
/// indices, three per triangle. Shared with the 2D exercise map's land-cover fills.
pub fn triangulate_polygon(flat_xy: &[f64], hole_starts: &[usize]) -> Result<Vec<usize>, String> {
    earcutr::earcut(flat_xy, hole_starts, 2).map_err(|e| format!("cannot triangulate: {e:?}"))
}
