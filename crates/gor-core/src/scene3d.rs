//! Messages between the desktop app and the 3D worker process.
//!
//! The app sends the canonical snapshot (and, when it changes, the bounded
//! terrain neighbourhood and entities) and a camera; the worker answers with a
//! frame, the snapshot digest it rendered, and positions it read back from
//! MuJoCo. Comparing those read-backs with the snapshot is how the "same
//! position in the 2D view, the 3D view and the headless runner" check is made
//! observable.
//!
//! Camera values are floats: they are view state, never canonical.
//! The wire encoding (framing, pixel transport) lives in the worker and client
//! crates; this module only fixes the content.

use crate::entity::Entity;
use crate::geom::{PointMm, PosMm};
use crate::snapshot::{MotionKind, Selection};
use crate::terrain::HeightPatch;
use serde::{Deserialize, Serialize};

/// Protocol version; the worker refuses a mismatching app.
pub const PROTOCOL_VERSION: u32 = 1;

/// An orbit camera around a look-at point, in exercise metres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrbitCamera {
    pub lookat_m: [f64; 3],
    pub distance_m: f64,
    /// Degrees, counter-clockwise from east, MuJoCo convention.
    pub azimuth_deg: f64,
    /// Degrees, negative looks down.
    pub elevation_deg: f64,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self { lookat_m: [0.0, 0.0, 0.0], distance_m: 400.0, azimuth_deg: 90.0, elevation_deg: -35.0 }
    }
}

/// The terrain and objects around the camera. Coordinates inside the scene are
/// rebased to `origin` (MuJoCo renders in single precision).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneNeighbourhood {
    /// Changes whenever any content below changes; the worker rebuilds only then.
    pub revision: u64,
    /// Exercise-wide position that becomes the scene's local origin.
    pub origin: PointMm,
    pub cell_mm: i64,
    pub z_quantum_mm: i64,
    /// Pack-wide height range: fixes the height-field normalisation so edits
    /// never rescale the scene.
    pub z_min_mm: i64,
    pub z_max_mm: i64,
    pub terrain: HeightPatch,
    /// Objects inside the neighbourhood, with their status (a fallen tower is
    /// drawn and collided as fallen; removed objects are simply absent).
    pub entities: Vec<Entity>,
    /// Route polylines to draw, exercise-wide coordinates.
    pub routes: Vec<RoutePolyline>,
    /// Vehicles that need a body in the scene.
    pub vehicles: Vec<VehicleBody>,
}

/// A route drawn in 3D.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutePolyline {
    pub id: String,
    pub points: Vec<PointMm>,
    /// Indices into `points` of closed sections, as `(first, last)` vertex pairs.
    pub closed_spans: Vec<(u32, u32)>,
}

/// A vehicle body to create in the scene.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleBody {
    pub id: String,
    pub motion: MotionKind,
}

/// One render request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene3dRequest {
    /// Canonical snapshot bytes (see [`crate::snapshot::WorldSnapshot`]).
    pub snapshot_json: String,
    pub camera: OrbitCamera,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
}

/// Where the worker found a vehicle after posing it in MuJoCo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleReadback {
    pub id: String,
    /// Body position read back from MuJoCo, converted to exercise-wide mm
    /// (rounded to nearest).
    pub pos: PosMm,
}

/// The worker's answer to a render request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene3dFrame {
    /// Tick of the snapshot that was rendered.
    pub tick: u64,
    /// Digest of the snapshot that was rendered.
    pub snapshot_digest: String,
    pub vehicles: Vec<VehicleReadback>,
    pub width: u32,
    pub height: u32,
    pub render_ms: f64,
}

/// Result of picking a pixel in the 3D view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickResult {
    pub selection: Option<Selection>,
    /// The world point hit, exercise-wide millimetres.
    pub point: Option<PosMm>,
}
