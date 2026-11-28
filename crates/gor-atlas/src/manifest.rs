//! `manifest.json` of an atlas pack, mirrored field by field.
//!
//! Unknown extra keys are accepted and ignored, except on [`SourceSpec`],
//! which keeps them in [`SourceSpec::extra`] so nothing a source asks to be
//! shown is lost.

use gor_core::pack::AssetEntry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The whole manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AtlasManifest {
    /// [`crate::ATLAS_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Always `"atlas"`.
    pub pack_type: String,
    pub pack_id: String,
    /// Date-style version, e.g. `"2026.11.28"`.
    pub pack_version: String,
    pub title: String,
    /// ISO date the sources were retrieved.
    pub retrieved: String,
    pub projection: ProjectionSpec,
    pub bounds: Bounds,
    pub boundary_convention: BoundaryConvention,
    pub relief: ReliefSpec,
    /// The finer Ukraine-only relief, when the pack has one (absent in older packs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relief_detail: Option<ReliefDetailSpec>,
    pub layers: Vec<LayerSpec>,
    pub sources: Vec<SourceSpec>,
    /// Every downloaded input, for provenance. Not read at run time.
    pub inputs: Vec<InputSpec>,
    /// Every file of the pack except `manifest.json`.
    pub assets: Vec<AssetEntry>,
    /// [`gor_core::pack::content_hash`] over `assets`.
    pub content_hash: String,
}

impl AtlasManifest {
    /// The asset entry for `path`, if listed.
    pub fn asset(&self, path: &str) -> Option<&AssetEntry> {
        self.assets.iter().find(|a| a.path == path)
    }

    /// The layer with this id, if listed.
    pub fn layer(&self, id: &str) -> Option<&LayerSpec> {
        self.layers.iter().find(|l| l.id == id)
    }

    /// The source with this id, if listed.
    pub fn source(&self, id: &str) -> Option<&SourceSpec> {
        self.sources.iter().find(|s| s.id == id)
    }
}

/// How the atlas is drawn. Only `"equirectangular"` is supported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectionSpec {
    pub kind: String,
    /// Latitude whose scale is true; x is scaled by its cosine.
    pub standard_parallel_deg: f64,
    pub central_meridian_deg: f64,
    pub datum: String,
}

/// Geographic extent of the pack and of the relief grid, degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub west_deg: f64,
    pub east_deg: f64,
    pub south_deg: f64,
    pub north_deg: f64,
}

/// Which boundary conventions the pack carries and which is shown first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoundaryConvention {
    pub default_variant: String,
    /// Variant id (e.g. `"ukr"`) to the statement shown in the layer panel.
    pub variants: BTreeMap<String, String>,
    pub source_policy: String,
}

/// The relief overview grid and its provenance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReliefSpec {
    /// `cols × rows` int16 LE metres, row 0 = north.
    pub asset: String,
    /// `cols × rows` bytes; see [`crate::MASK_SOURCE_PRESENT`], [`crate::MASK_LAND`].
    pub mask_asset: String,
    pub cols: u32,
    pub rows: u32,
    /// Cell size in arc-seconds (both axes).
    pub cell_arcsec: u32,
    /// Always `"north_to_south"`.
    pub row_order: String,
    /// Always `"int16_le"`.
    pub sample_type: String,
    pub unit: String,
    pub nodata: i32,
    /// Bit value (as a string, `"1"`, `"2"`) to its meaning.
    pub mask_bits: BTreeMap<String, String>,
    pub product: String,
    pub kind: String,
    pub native_sampling: String,
    pub release: String,
    pub acquisition: String,
    /// The acquisition/version label shown with the relief.
    pub label: String,
    pub tiles_expected: u32,
    pub tiles_present: u32,
    pub tiles_missing: Vec<String>,
}

/// The Ukraine detail relief: a finer grid over a sub-box of the pack, with its own
/// bounds, mask and label. Same sample and mask conventions as [`ReliefSpec`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReliefDetailSpec {
    /// `cols × rows` int16 LE metres, row 0 = north.
    pub asset: String,
    /// `cols × rows` bytes; same bits as [`ReliefSpec::mask_asset`].
    pub mask_asset: String,
    pub cols: u32,
    pub rows: u32,
    /// Cell size in arc-seconds (both axes).
    pub cell_arcsec: u32,
    /// Extent of this grid; it lies inside the pack's [`AtlasManifest::bounds`].
    pub bounds: Bounds,
    /// Always `"north_to_south"`.
    pub row_order: String,
    /// Always `"int16_le"`.
    pub sample_type: String,
    pub unit: String,
    pub nodata: i32,
    pub mask_bits: BTreeMap<String, String>,
    pub product: String,
    pub kind: String,
    pub native_sampling: String,
    pub release: String,
    pub acquisition: String,
    /// How the cells were made from the source, if stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resampling: Option<String>,
    /// The acquisition/version label shown with this relief.
    pub label: String,
}

/// Geometry of a vector layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Geometry {
    Polygon,
    Line,
    Point,
}

impl Geometry {
    pub fn as_str(self) -> &'static str {
        match self {
            Geometry::Polygon => "polygon",
            Geometry::Line => "line",
            Geometry::Point => "point",
        }
    }
}

/// One vector layer file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerSpec {
    pub id: String,
    pub asset: String,
    pub geometry: Geometry,
    /// Boundary-convention variant for country layers; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    pub feature_count: u32,
}

/// One data source and what it requires to be shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceSpec {
    pub id: String,
    pub title: String,
    pub version: String,
    pub date: String,
    pub url: String,
    pub licence: String,
    /// Credit line required by the licence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    /// Notice required by the licence (e.g. a liability disclaimer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence_url: Option<String>,
    /// Any other keys, kept verbatim.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// One downloaded input file: identified by SHA-256 or, for large tiles, by
/// the server's ETag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputSpec {
    pub url: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}
