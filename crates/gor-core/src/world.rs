//! The authored world of an exercise: terrain, routes, air paths, entities,
//! stops, landmarks and closures.
//!
//! This is the *static* half of what the views draw. It changes only when a
//! revision is opened or an edit command is applied. The *dynamic* half —
//! tick, vehicles, service state — is [`crate::snapshot::WorldSnapshot`].

use crate::canon::digest_of;
use crate::entity::{Entity, EntityError};
use crate::geom::{MAX_COORD_MM, PointMm, PosMm, coord_in_range, isqrt_round_u128, mul_div_round};
use crate::ids::{AirPathId, EntityId, ExerciseId, LandmarkId, RevisionId, RouteId, SegmentId, StopId};
use crate::imagery::Imagery;
use crate::layers::MapLayers;
use crate::route::{Route, RouteData, RouteError};
use crate::terrain::{ChunkIx, SampleIx, Terrain};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Which exercise, which immutable base, and which revision of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExerciseRef {
    pub exercise_id: ExerciseId,
    /// Content hash of the installed, immutable base pack.
    pub base_hash: String,
    /// `None` means the unedited baseline.
    pub revision_id: Option<RevisionId>,
}

/// Whether an exercise is authored fiction or cut from measured terrain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExerciseKind {
    /// Synthetic terrain in local metres with no geographic anchor.
    Authored,
    /// Terrain derived from a real elevation dataset for a geographic area.
    RealTerrain,
}

/// A named inspection stop on a route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub id: StopId,
    pub name: String,
    pub route_id: RouteId,
    /// Position along the route.
    pub chainage_um: i64,
    /// Ticks an inspection takes in clear weather.
    pub dwell_ticks: u32,
}

/// A named orientation landmark, always on a terrain sample node so its
/// elevation is a stored value, not an interpolation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landmark {
    pub id: LandmarkId,
    pub name: String,
    pub sample: SampleIx,
}

/// One point of an aerial path, at an absolute height.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waypoint {
    pub pos: PosMm,
    /// The stop inspected on arrival here, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_id: Option<StopId>,
    /// Ticks to hold at this waypoint in clear weather.
    #[serde(default)]
    pub dwell_ticks: u32,
}

/// Serialised form of an aerial path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AirPathData {
    pub id: AirPathId,
    pub name: String,
    pub waypoints: Vec<Waypoint>,
    /// If true the path returns from the last waypoint to the first.
    pub closed: bool,
}

/// What is wrong with a world definition.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum WorldError {
    #[error("air path '{path}' needs at least two waypoints")]
    AirPathTooShort { path: String },
    #[error("air path '{path}': waypoints {index} and {next} are the same point")]
    AirPathZeroLeg { path: String, index: usize, next: usize },
    #[error(transparent)]
    Route(#[from] RouteError),
    #[error("entity '{entity}': {source}")]
    Entity { entity: String, source: EntityError },
    #[error("{what} '{id}' is defined more than once")]
    Duplicate { what: &'static str, id: String },
    #[error("stop '{stop}' refers to route '{route}', which does not exist")]
    StopRouteMissing { stop: String, route: String },
    #[error("stop '{stop}' is at {chainage_um} um, outside route '{route}' (length {length_um} um)")]
    StopOffRoute { stop: String, route: String, chainage_um: i64, length_um: i64 },
    #[error("landmark '{landmark}' is on sample ({i}, {j}), which is not in the loaded terrain")]
    LandmarkOffTerrain { landmark: String, i: i64, j: i64 },
    #[error("closed segment '{segment}' does not exist on any route")]
    ClosedSegmentMissing { segment: String },
    #[error("segment id '{segment}' appears on more than one route")]
    SegmentOnTwoRoutes { segment: String },
    #[error("waypoint of air path '{path}' refers to stop '{stop}', which does not exist")]
    WaypointStopMissing { path: String, stop: String },
    #[error("{record}: {axis} = {value_mm} mm is outside +-{max_mm} mm")]
    CoordinateOutOfRange { record: String, axis: &'static str, value_mm: i64, max_mm: i64 },
    #[error("air path '{path}' is too long: the length up to waypoint {leg_end} does not fit 64-bit micrometres")]
    AirPathTooLong { path: String, leg_end: usize },
    #[error("terrain seam mismatch at sample ({i}, {j}): chunk {a:?} has {a_q}, chunk {b:?} has {b_q}")]
    SeamMismatch { i: i64, j: i64, a: ChunkIx, a_q: i16, b: ChunkIx, b_q: i16 },
    #[error("terrain is invalid: {0}")]
    Terrain(crate::terrain::TerrainError),
}

/// `Err(CoordinateOutOfRange)` naming `record` unless `v_mm` is within +-[`MAX_COORD_MM`].
fn check_coord(record: impl FnOnce() -> String, axis: &'static str, v_mm: i64) -> Result<(), WorldError> {
    if coord_in_range(v_mm) {
        Ok(())
    } else {
        Err(WorldError::CoordinateOutOfRange { record: record(), axis, value_mm: v_mm, max_mm: MAX_COORD_MM })
    }
}

/// 3D distance between two positions, micrometres, rounded to nearest;
/// `None` if the result does not fit an `i64`. Overflow-free for any `i64`
/// coordinates.
pub fn checked_distance3_um(a: PosMm, b: PosMm) -> Option<i64> {
    let d = |from: i64, to: i64| (i128::from(to) - i128::from(from)).checked_mul(1_000);
    let (dx, dy, dz) = (d(a.x_mm, b.x_mm)?, d(a.y_mm, b.y_mm)?, d(a.z_mm, b.z_mm)?);
    let sq = dx.checked_mul(dx)?.checked_add(dy.checked_mul(dy)?)?.checked_add(dz.checked_mul(dz)?)?;
    i64::try_from(isqrt_round_u128(sq as u128)).ok()
}

/// 3D distance between two positions, micrometres, rounded to nearest.
/// Never panics: saturates to `i64::MAX` for positions far outside
/// +-[`MAX_COORD_MM`]; see [`checked_distance3_um`].
pub fn distance3_um(a: PosMm, b: PosMm) -> i64 {
    checked_distance3_um(a, b).unwrap_or(i64::MAX)
}

/// A validated aerial path with derived cumulative 3D length.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "AirPathData", into = "AirPathData")]
pub struct AirPath {
    data: AirPathData,
    /// Cumulative 3D distance at each waypoint; if `closed`, one extra entry
    /// for the return to the first waypoint.
    chainage_um: Vec<i64>,
}

impl TryFrom<AirPathData> for AirPath {
    type Error = WorldError;
    fn try_from(data: AirPathData) -> Result<Self, Self::Error> {
        AirPath::new(data)
    }
}
impl From<AirPath> for AirPathData {
    fn from(p: AirPath) -> AirPathData {
        p.data
    }
}

impl AirPath {
    pub fn new(data: AirPathData) -> Result<Self, WorldError> {
        let path = data.id.as_str().to_string();
        let n = data.waypoints.len();
        if n < 2 {
            return Err(WorldError::AirPathTooShort { path });
        }
        for (index, w) in data.waypoints.iter().enumerate() {
            let record = || format!("air path '{path}' waypoint {index}");
            check_coord(record, "x_mm", w.pos.x_mm)?;
            check_coord(record, "y_mm", w.pos.y_mm)?;
            check_coord(record, "z_mm", w.pos.z_mm)?;
        }
        let legs = if data.closed { n } else { n - 1 };
        let mut chainage_um = Vec::with_capacity(legs + 1);
        chainage_um.push(0i64);
        for leg in 0..legs {
            let (a, b) = (data.waypoints[leg].pos, data.waypoints[(leg + 1) % n].pos);
            let leg_end = (leg + 1) % n;
            let Some(d) = checked_distance3_um(a, b) else {
                return Err(WorldError::AirPathTooLong { path, leg_end });
            };
            if d == 0 {
                return Err(WorldError::AirPathZeroLeg { path, index: leg, next: leg_end });
            }
            let Some(total) = chainage_um[leg].checked_add(d) else {
                return Err(WorldError::AirPathTooLong { path, leg_end });
            };
            chainage_um.push(total);
        }
        Ok(Self { data, chainage_um })
    }
    pub fn id(&self) -> &AirPathId {
        &self.data.id
    }
    pub fn name(&self) -> &str {
        &self.data.name
    }
    pub fn waypoints(&self) -> &[Waypoint] {
        &self.data.waypoints
    }
    pub fn is_closed(&self) -> bool {
        self.data.closed
    }
    pub fn data(&self) -> &AirPathData {
        &self.data
    }
    /// Number of legs (includes the closing leg of a closed path).
    pub fn leg_count(&self) -> usize {
        self.chainage_um.len() - 1
    }
    /// Length of one full traversal (one lap if closed).
    pub fn length_um(&self) -> i64 {
        *self.chainage_um.last().expect("non-empty")
    }
    /// Distance from the start at which leg `leg` begins (`leg == leg_count()` gives the length).
    pub fn leg_start_um(&self, leg: usize) -> i64 {
        self.chainage_um[leg]
    }
    /// Index of the waypoint a leg ends at.
    pub fn leg_end_waypoint(&self, leg: usize) -> usize {
        (leg + 1) % self.data.waypoints.len()
    }
    /// Leg containing `progress_um` (clamped to one traversal).
    pub fn leg_at(&self, progress_um: i64) -> usize {
        let p = progress_um.clamp(0, self.length_um());
        let upper = self.chainage_um.partition_point(|c| *c <= p);
        upper.saturating_sub(1).min(self.leg_count() - 1)
    }
    /// Position after travelling `progress_um` from the first waypoint
    /// (clamped to one traversal), rounded to 1 mm.
    pub fn point_at(&self, progress_um: i64) -> PosMm {
        let p = progress_um.clamp(0, self.length_um());
        let leg = self.leg_at(p);
        let n = self.data.waypoints.len();
        let (a, b) = (self.data.waypoints[leg].pos, self.data.waypoints[(leg + 1) % n].pos);
        let (c0, c1) = (self.chainage_um[leg], self.chainage_um[leg + 1]);
        let (along, len) = (p - c0, c1 - c0);
        PosMm::new(
            a.x_mm + mul_div_round(b.x_mm - a.x_mm, along, len),
            a.y_mm + mul_div_round(b.y_mm - a.y_mm, along, len),
            a.z_mm + mul_div_round(b.z_mm - a.z_mm, along, len),
        )
    }
    /// Horizontal direction of travel at `progress_um` as a vector in mm (for drawing).
    pub fn direction_at(&self, progress_um: i64) -> (i64, i64) {
        let leg = self.leg_at(progress_um);
        let n = self.data.waypoints.len();
        let (a, b) = (self.data.waypoints[leg].pos, self.data.waypoints[(leg + 1) % n].pos);
        (b.x_mm - a.x_mm, b.y_mm - a.y_mm)
    }
}

/// Everything in a world except terrain samples, as stored in a pack's `world.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WorldData {
    #[serde(default)]
    pub routes: Vec<RouteData>,
    #[serde(default)]
    pub air_paths: Vec<AirPathData>,
    #[serde(default)]
    pub entities: Vec<Entity>,
    #[serde(default)]
    pub stops: Vec<Stop>,
    #[serde(default)]
    pub landmarks: Vec<Landmark>,
    #[serde(default)]
    pub closed_segments: Vec<SegmentId>,
}

/// The authored world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct World {
    pub exercise: ExerciseRef,
    pub title: String,
    pub kind: ExerciseKind,
    pub terrain: Terrain,
    pub routes: BTreeMap<RouteId, Route>,
    pub air_paths: BTreeMap<AirPathId, AirPath>,
    pub entities: BTreeMap<EntityId, Entity>,
    pub stops: BTreeMap<StopId, Stop>,
    pub landmarks: BTreeMap<LandmarkId, Landmark>,
    pub closed_segments: BTreeSet<SegmentId>,
    /// Static map context (land cover, roads, rail, water, power lines,
    /// trees) of a real-terrain pack; empty for packs without `layers.json`.
    /// Display and 3D only: not in [`WorldData`], not in [`World::state_hash`],
    /// never changed by edit commands (an edited world is a clone of its base
    /// and shares this `Arc`).
    pub layers: Arc<MapLayers>,
    /// Satellite image (true colour) of a real-terrain pack; `None` for packs
    /// without `imagery.png` / `imagery.json`. Display and 3D only, exactly like
    /// [`World::layers`]: not in [`WorldData`], not in [`World::state_hash`],
    /// never changed by edit commands (an edited world shares this `Arc`).
    pub imagery: Option<Arc<Imagery>>,
}

#[derive(Serialize)]
struct StateHashInput<'a> {
    exercise_id: &'a ExerciseId,
    base_hash: &'a str,
    terrain_hash: String,
    world: WorldData,
}

impl World {
    /// Assemble and validate a world from pack parts.
    pub fn from_parts(
        exercise: ExerciseRef,
        title: String,
        kind: ExerciseKind,
        terrain: Terrain,
        data: WorldData,
    ) -> Result<Self, WorldError> {
        let mut world = World {
            exercise,
            title,
            kind,
            terrain,
            routes: BTreeMap::new(),
            air_paths: BTreeMap::new(),
            entities: BTreeMap::new(),
            stops: BTreeMap::new(),
            landmarks: BTreeMap::new(),
            closed_segments: BTreeSet::new(),
            layers: Arc::default(),
            imagery: None,
        };
        for r in data.routes {
            let route = Route::new(r)?;
            let id = route.id().clone();
            if world.routes.insert(id.clone(), route).is_some() {
                return Err(WorldError::Duplicate { what: "route", id: id.to_string() });
            }
        }
        for p in data.air_paths {
            let path = AirPath::new(p)?;
            let id = path.id().clone();
            if world.air_paths.insert(id.clone(), path).is_some() {
                return Err(WorldError::Duplicate { what: "air path", id: id.to_string() });
            }
        }
        for e in data.entities {
            let id = e.id.clone();
            if world.entities.insert(id.clone(), e).is_some() {
                return Err(WorldError::Duplicate { what: "entity", id: id.to_string() });
            }
        }
        for s in data.stops {
            let id = s.id.clone();
            if world.stops.insert(id.clone(), s).is_some() {
                return Err(WorldError::Duplicate { what: "stop", id: id.to_string() });
            }
        }
        for l in data.landmarks {
            let id = l.id.clone();
            if world.landmarks.insert(id.clone(), l).is_some() {
                return Err(WorldError::Duplicate { what: "landmark", id: id.to_string() });
            }
        }
        for s in data.closed_segments {
            world.closed_segments.insert(s);
        }
        world.validate()?;
        Ok(world)
    }

    /// The serialisable non-terrain content, in ID order.
    pub fn to_data(&self) -> WorldData {
        WorldData {
            routes: self.routes.values().map(|r| r.data().clone()).collect(),
            air_paths: self.air_paths.values().map(|p| p.data().clone()).collect(),
            entities: self.entities.values().cloned().collect(),
            stops: self.stops.values().cloned().collect(),
            landmarks: self.landmarks.values().cloned().collect(),
            closed_segments: self.closed_segments.iter().cloned().collect(),
        }
    }

    /// Check every cross-reference. The error names the offending record.
    ///
    /// Also checks that every shared terrain sample agrees in all loaded
    /// chunks, and that entity, landmark, route and air-path coordinates stay
    /// within +-[`MAX_COORD_MM`] (10,000 km).
    pub fn validate(&self) -> Result<(), WorldError> {
        self.terrain.verify_seams().map_err(|e| match e {
            crate::terrain::TerrainError::SeamMismatch { i, j, a, a_q, b, b_q } => {
                WorldError::SeamMismatch { i, j, a, a_q, b, b_q }
            }
            other => WorldError::Terrain(other),
        })?;
        for route in self.routes.values() {
            for (index, v) in route.vertices().iter().enumerate() {
                let record = || format!("route '{}' vertex {index}", route.id());
                check_coord(record, "x_mm", v.x_mm)?;
                check_coord(record, "y_mm", v.y_mm)?;
            }
        }
        let mut segment_owner: BTreeMap<&SegmentId, &RouteId> = BTreeMap::new();
        for (rid, route) in &self.routes {
            for seg in route.segments() {
                if segment_owner.insert(&seg.id, rid).is_some() {
                    return Err(WorldError::SegmentOnTwoRoutes { segment: seg.id.to_string() });
                }
            }
        }
        for e in self.entities.values() {
            let record = || format!("entity '{}'", e.id);
            check_coord(record, "pos.x_mm", e.pos.x_mm)?;
            check_coord(record, "pos.y_mm", e.pos.y_mm)?;
            e.validate().map_err(|source| WorldError::Entity { entity: e.id.to_string(), source })?;
        }
        for s in self.stops.values() {
            let route = self.routes.get(&s.route_id).ok_or_else(|| WorldError::StopRouteMissing {
                stop: s.id.to_string(),
                route: s.route_id.to_string(),
            })?;
            if s.chainage_um < 0 || s.chainage_um > route.length_um() {
                return Err(WorldError::StopOffRoute {
                    stop: s.id.to_string(),
                    route: s.route_id.to_string(),
                    chainage_um: s.chainage_um,
                    length_um: route.length_um(),
                });
            }
        }
        for l in self.landmarks.values() {
            let off_terrain =
                || WorldError::LandmarkOffTerrain { landmark: l.id.to_string(), i: l.sample.i, j: l.sample.j };
            if self.terrain.height_q(l.sample).is_none() {
                return Err(off_terrain());
            }
            let Some(p) = self.terrain.spec().checked_sample_pos(l.sample) else {
                return Err(off_terrain());
            };
            let record = || format!("landmark '{}'", l.id);
            check_coord(record, "x_mm", p.x_mm)?;
            check_coord(record, "y_mm", p.y_mm)?;
        }
        for seg in &self.closed_segments {
            if !segment_owner.contains_key(seg) {
                return Err(WorldError::ClosedSegmentMissing { segment: seg.to_string() });
            }
        }
        for p in self.air_paths.values() {
            for w in p.waypoints() {
                if let Some(stop) = &w.stop_id
                    && !self.stops.contains_key(stop)
                {
                    return Err(WorldError::WaypointStopMissing { path: p.id().to_string(), stop: stop.to_string() });
                }
            }
        }
        Ok(())
    }

    /// Canonical hash of the authored state: base identity, terrain samples and
    /// every route, path, entity, stop, landmark and closure. The revision ID
    /// and title are deliberately excluded, so two revisions with the same
    /// content have the same hash.
    pub fn state_hash(&self) -> String {
        digest_of(&StateHashInput {
            exercise_id: &self.exercise.exercise_id,
            base_hash: &self.exercise.base_hash,
            terrain_hash: self.terrain.terrain_hash(),
            world: self.to_data(),
        })
        .expect("world state is integer-only")
    }

    /// Terrain height under a horizontal point, if loaded.
    pub fn ground_z_mm(&self, p: PointMm) -> Option<i64> {
        self.terrain.height_mm_at(p)
    }

    /// Position of a landmark, including its stored elevation.
    pub fn landmark_pos(&self, id: &LandmarkId) -> Option<PosMm> {
        let l = self.landmarks.get(id)?;
        let p = self.terrain.spec().sample_pos(l.sample);
        Some(p.with_z(self.terrain.height_mm(l.sample)?))
    }

    /// Position of a stop on the ground.
    pub fn stop_pos(&self, id: &StopId) -> Option<PosMm> {
        let s = self.stops.get(id)?;
        let p = self.routes.get(&s.route_id)?.point_at(s.chainage_um);
        Some(p.with_z(self.ground_z_mm(p)?))
    }

    /// Base position of an entity on the ground.
    pub fn entity_pos(&self, id: &EntityId) -> Option<PosMm> {
        let e = self.entities.get(id)?;
        Some(e.pos.with_z(self.ground_z_mm(e.pos)?))
    }

    /// The route that owns a segment, with the segment's index on it.
    pub fn route_of_segment(&self, segment: &SegmentId) -> Option<(&Route, usize)> {
        self.routes.values().find_map(|r| r.segment_index(segment).map(|i| (r, i)))
    }

    pub fn is_segment_closed(&self, segment: &SegmentId) -> bool {
        self.closed_segments.contains(segment)
    }

    /// Entities whose bounding circle contains `p`, nearest first, ties by ID.
    /// This is the coarse 2D pick; views refine with the exact footprint.
    pub fn entities_near(&self, p: PointMm) -> Vec<&Entity> {
        let mut hits: Vec<(i128, &Entity)> = self
            .entities
            .values()
            .filter_map(|e| {
                let (dx, dy) =
                    (i128::from(p.x_mm) - i128::from(e.pos.x_mm), i128::from(p.y_mm) - i128::from(e.pos.y_mm));
                // Saturating: a pick point near the i64 limits squares past i128.
                let d2 = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
                let r = i128::from(e.bounding_radius_mm());
                (d2 <= r * r).then_some((d2, e))
            })
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
        hits.into_iter().map(|(_, e)| e).collect()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::entity::{EntityKind, EntityStatus, Shape};
    use crate::route::RouteSegment;
    use crate::terrain::{Chunk, ChunkIx, ChunkSpec};

    /// A small world: one 4x4-cell chunk at 100 m spacing, a 300 m road with
    /// three segments, a tower, a stop, a landmark and a square air path.
    pub fn small_world() -> World {
        let spec = ChunkSpec { cells_per_side: 4, cell_mm: 100_000, z_quantum_mm: 100, z_min_mm: -100_000, z_max_mm: 1_000_000 };
        let mut terrain = Terrain::new(spec).unwrap();
        // h_q = 10 * i  (rises 1 m per sample to the east)
        let heights: Vec<i16> = (0..5).flat_map(|_j| (0..5).map(|i| 10 * i as i16)).collect();
        terrain.insert_chunk(ChunkIx::new(0, 0), Chunk { heights_q: heights }).unwrap();
        let seg = |id: &str, a, b| RouteSegment { id: SegmentId::new(id).unwrap(), first_vertex: a, last_vertex: b };
        let data = WorldData {
            routes: vec![RouteData {
                id: RouteId::new("road").unwrap(),
                name: "Road".into(),
                vertices: vec![
                    PointMm::from_m(50, 200),
                    PointMm::from_m(150, 200),
                    PointMm::from_m(250, 200),
                    PointMm::from_m(350, 200),
                ],
                segments: vec![seg("seg-0", 0, 1), seg("seg-1", 1, 2), seg("seg-2", 2, 3)],
            }],
            air_paths: vec![AirPathData {
                id: AirPathId::new("loop").unwrap(),
                name: "Loop".into(),
                waypoints: vec![
                    Waypoint { pos: PosMm::from_m(100, 100, 50), stop_id: None, dwell_ticks: 0 },
                    Waypoint { pos: PosMm::from_m(300, 100, 50), stop_id: Some(StopId::new("yard").unwrap()), dwell_ticks: 2 },
                    Waypoint { pos: PosMm::from_m(300, 300, 50), stop_id: None, dwell_ticks: 0 },
                    Waypoint { pos: PosMm::from_m(100, 300, 50), stop_id: None, dwell_ticks: 0 },
                ],
                closed: true,
            }],
            entities: vec![Entity {
                id: EntityId::new("tower").unwrap(),
                kind: EntityKind::UtilityTower,
                name: "Tower".into(),
                pos: PointMm::from_m(200, 250),
                yaw_mdeg: 0,
                shape: Shape::Mast { height_mm: 30_000, radius_mm: 400 },
                status: EntityStatus::Standing,
            }],
            stops: vec![Stop {
                id: StopId::new("yard").unwrap(),
                name: "Yard".into(),
                route_id: RouteId::new("road").unwrap(),
                chainage_um: 150_000_000,
                dwell_ticks: 3,
            }],
            landmarks: vec![Landmark { id: LandmarkId::new("mast-hill").unwrap(), name: "Mast Hill".into(), sample: SampleIx::new(3, 1) }],
            closed_segments: vec![],
        };
        World::from_parts(
            ExerciseRef { exercise_id: ExerciseId::new("test").unwrap(), base_hash: "0".repeat(64), revision_id: None },
            "Test".into(),
            ExerciseKind::Authored,
            terrain,
            data,
        )
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::small_world;
    use super::*;
    use crate::entity::EntityStatus;

    #[test]
    fn positions_come_from_the_shared_height_samples() {
        let w = small_world();
        // Landmark on sample (3,1): x = 300 m, y = 100 m, stored height 30 quanta = 3 m.
        assert_eq!(w.landmark_pos(&LandmarkId::new("mast-hill").unwrap()), Some(PosMm::from_m(300, 100, 3)));
        // Stop at 150 m along a road that starts at x = 50 m: x = 200 m -> ground 2 m.
        assert_eq!(w.stop_pos(&StopId::new("yard").unwrap()), Some(PosMm::from_m(200, 200, 2)));
        // Tower base follows the terrain.
        assert_eq!(w.entity_pos(&EntityId::new("tower").unwrap()), Some(PosMm::from_m(200, 250, 2)));
    }

    #[test]
    fn air_path_length_and_interpolation() {
        let w = small_world();
        let p = &w.air_paths[&AirPathId::new("loop").unwrap()];
        assert_eq!(p.leg_count(), 4); // closed square
        assert_eq!(p.length_um(), 800_000_000); // 4 x 200 m
        assert_eq!(p.point_at(0), PosMm::from_m(100, 100, 50));
        assert_eq!(p.point_at(100_000_000), PosMm::from_m(200, 100, 50));
        assert_eq!(p.point_at(500_000_000), PosMm::from_m(200, 300, 50));
        assert_eq!(p.point_at(800_000_000), PosMm::from_m(100, 100, 50)); // back at the start
        assert_eq!(p.leg_at(200_000_000), 1);
        assert_eq!(p.leg_end_waypoint(3), 0);
        assert_eq!(p.direction_at(250_000_000), (0, 200_000));
    }

    #[test]
    fn climbing_legs_use_three_dimensional_distance() {
        let path = AirPath::new(AirPathData {
            id: AirPathId::new("climb").unwrap(),
            name: String::new(),
            waypoints: vec![
                Waypoint { pos: PosMm::from_m(0, 0, 0), stop_id: None, dwell_ticks: 0 },
                Waypoint { pos: PosMm::from_m(30, 0, 40), stop_id: None, dwell_ticks: 0 },
            ],
            closed: false,
        })
        .unwrap();
        assert_eq!(path.length_um(), 50_000_000); // 3-4-5
        assert_eq!(path.point_at(25_000_000), PosMm::from_m(15, 0, 20));
    }

    #[test]
    fn state_hash_tracks_content_not_revision_name() {
        let mut w = small_world();
        let h0 = w.state_hash();
        w.exercise.revision_id = Some(RevisionId::new("after-storm").unwrap());
        w.title = "Renamed".into();
        assert_eq!(w.state_hash(), h0, "revision id and title are not content");

        w.closed_segments.insert(SegmentId::new("seg-1").unwrap());
        let h1 = w.state_hash();
        assert_ne!(h1, h0);
        w.closed_segments.clear();
        assert_eq!(w.state_hash(), h0);

        w.entities.get_mut(&EntityId::new("tower").unwrap()).unwrap().status = EntityStatus::Fallen;
        assert_ne!(w.state_hash(), h0);
    }

    #[test]
    fn map_layers_are_outside_the_state_hash_and_world_data() {
        use crate::layers::{LayerLine, LineClass};
        let mut w = small_world();
        assert!(w.layers.is_empty(), "from_parts starts with no layers");
        let (h0, d0) = (w.state_hash(), w.to_data());
        w.layers = Arc::new(MapLayers {
            lines: vec![LayerLine {
                id: "w1".into(),
                class: LineClass::River,
                name: "Lopan".into(),
                points: vec![PointMm::from_m(0, 10), PointMm::from_m(400, 10)],
                width_mm: 20_000,
            }],
            ..MapLayers::default()
        });
        w.layers.validate(w.terrain.bounds().unwrap()).unwrap();
        assert_eq!(w.state_hash(), h0, "layers are display context, not state");
        assert_eq!(w.to_data(), d0);
        w.validate().unwrap();
        // A clone (what an edit starts from) shares the same layers.
        let edited = w.clone();
        assert!(Arc::ptr_eq(&edited.layers, &w.layers));
    }

    #[test]
    fn imagery_is_outside_the_state_hash_and_world_data() {
        use crate::imagery::ImageryMeta;
        let mut w = small_world();
        assert!(w.imagery.is_none(), "from_parts starts with no imagery");
        let (h0, d0) = (w.state_hash(), w.to_data());
        let bounds = w.terrain.bounds().unwrap();
        let (wp, hp) = (4u32, 2u32);
        w.imagery = Some(Arc::new(Imagery {
            bounds,
            width_px: wp,
            height_px: hp,
            rgb: vec![90; (wp * hp * 3) as usize],
            meta: ImageryMeta {
                source: "test".into(),
                scene_id: "S2A_TEST".into(),
                acquired: "2025-07-01".into(),
                cloud_cover_pct: 0,
                gsd_mm: 10_000,
            },
        }));
        w.imagery.as_ref().unwrap().validate(bounds).unwrap();
        assert_eq!(w.state_hash(), h0, "imagery is display context, not state");
        assert_eq!(w.to_data(), d0);
        w.validate().unwrap();
        let edited = w.clone();
        assert!(Arc::ptr_eq(edited.imagery.as_ref().unwrap(), w.imagery.as_ref().unwrap()));
    }

    #[test]
    fn to_data_round_trips_through_from_parts() {
        let w = small_world();
        let again = World::from_parts(w.exercise.clone(), w.title.clone(), w.kind, w.terrain.clone(), w.to_data()).unwrap();
        assert_eq!(again, w);
        assert_eq!(again.state_hash(), w.state_hash());
    }

    #[test]
    fn broken_references_name_the_record() {
        let w = small_world();
        let rebuild = |data: WorldData| World::from_parts(w.exercise.clone(), w.title.clone(), w.kind, w.terrain.clone(), data);

        let mut d = w.to_data();
        d.stops[0].route_id = RouteId::new("nowhere").unwrap();
        assert!(matches!(rebuild(d), Err(WorldError::StopRouteMissing { stop, .. }) if stop == "yard"));

        let mut d = w.to_data();
        d.stops[0].chainage_um = 999_000_000_000;
        assert!(matches!(rebuild(d), Err(WorldError::StopOffRoute { .. })));

        let mut d = w.to_data();
        d.landmarks[0].sample = SampleIx::new(99, 99);
        assert!(matches!(rebuild(d), Err(WorldError::LandmarkOffTerrain { i: 99, j: 99, .. })));

        let mut d = w.to_data();
        d.closed_segments.push(SegmentId::new("seg-404").unwrap());
        assert!(matches!(rebuild(d), Err(WorldError::ClosedSegmentMissing { segment }) if segment == "seg-404"));

        let mut d = w.to_data();
        d.entities.push(d.entities[0].clone());
        assert!(matches!(rebuild(d), Err(WorldError::Duplicate { what: "entity", .. })));

        let mut d = w.to_data();
        d.entities[0].status = EntityStatus::Damaged;
        assert!(matches!(rebuild(d), Err(WorldError::Entity { entity, .. }) if entity == "tower"));

        let mut d = w.to_data();
        d.air_paths[0].waypoints[1].stop_id = Some(StopId::new("ghost").unwrap());
        assert!(matches!(rebuild(d), Err(WorldError::WaypointStopMissing { .. })));
    }

    #[test]
    fn coordinates_beyond_ten_thousand_kilometres_name_the_record() {
        let w = small_world();
        let rebuild = |data: WorldData| World::from_parts(w.exercise.clone(), w.title.clone(), w.kind, w.terrain.clone(), data);
        let limit = crate::geom::MAX_COORD_MM;

        // Exactly at the bound is accepted.
        let mut d = w.to_data();
        d.entities[0].pos = PointMm::new(limit, -limit);
        rebuild(d).unwrap();

        let mut d = w.to_data();
        d.entities[0].pos = PointMm::new(limit + 1, 0);
        let err = rebuild(d).unwrap_err();
        assert!(
            matches!(&err, WorldError::CoordinateOutOfRange { record, axis, .. } if record == "entity 'tower'" && *axis == "pos.x_mm"),
            "{err:?}"
        );

        // The reviewer's input: chunk index 2^32 wraps to chunk 0 under `as i32`.
        let sp = *w.terrain.spec();
        let mut d = w.to_data();
        d.entities[0].pos = PointMm::new((1i64 << 32) * sp.chunk_size_mm() + 1_000, 0);
        assert!(matches!(rebuild(d), Err(WorldError::CoordinateOutOfRange { .. })));

        let mut d = w.to_data();
        d.air_paths[0].waypoints[2].pos = PosMm::new(0, 0, limit + 1);
        let err = rebuild(d).unwrap_err();
        assert!(
            matches!(&err, WorldError::CoordinateOutOfRange { record, axis, .. } if record == "air path 'loop' waypoint 2" && *axis == "z_mm"),
            "{err:?}"
        );

        let mut d = w.to_data();
        d.routes[0].vertices[3] = PointMm::new(0, -limit - 1);
        assert!(matches!(rebuild(d), Err(WorldError::Route(RouteError::CoordinateOutOfRange { index: 3, axis: "y_mm", .. }))));
    }

    #[test]
    fn untrusted_air_paths_return_errors_instead_of_panicking() {
        let two = |a: PosMm, b: PosMm, closed: bool| AirPathData {
            id: AirPathId::new("p").unwrap(),
            name: String::new(),
            waypoints: vec![
                Waypoint { pos: a, stop_id: None, dwell_ticks: 0 },
                Waypoint { pos: b, stop_id: None, dwell_ticks: 0 },
            ],
            closed,
        };
        let limit = crate::geom::MAX_COORD_MM;
        let o = PosMm::new(0, 0, 0);
        AirPath::new(two(PosMm::new(-limit, -limit, -limit), PosMm::new(limit, limit, limit), true)).unwrap();
        for far in [PosMm::new(1_000_000_000_000_000, 0, 0), PosMm::new(i64::MIN, i64::MAX, 0), PosMm::new(0, 0, i64::MAX)] {
            assert!(matches!(AirPath::new(two(o, far, false)), Err(WorldError::CoordinateOutOfRange { .. })));
        }
        let json = r#"{"id":"p","name":"p","closed":false,"waypoints":[{"pos":{"x_mm":0,"y_mm":0,"z_mm":0}},
            {"pos":{"x_mm":100000000000000000,"y_mm":100000000000000000,"z_mm":100000000000000000}}]}"#;
        assert!(serde_json::from_str::<AirPath>(json).is_err());
        // Total length past i64 micrometres: ~326_000 maximal legs.
        let n = 330_000;
        let waypoints: Vec<Waypoint> = (0..n)
            .map(|i| {
                let p = if i % 2 == 0 { PosMm::new(-limit, -limit, 0) } else { PosMm::new(limit, limit, 0) };
                Waypoint { pos: p, stop_id: None, dwell_ticks: 0 }
            })
            .collect();
        let err = AirPath::new(AirPathData { id: AirPathId::new("long").unwrap(), name: String::new(), waypoints, closed: false })
            .expect_err("too long");
        assert!(matches!(&err, WorldError::AirPathTooLong { path, leg_end } if path == "long" && *leg_end > 300_000), "{err:?}");
        // Distances never panic.
        assert_eq!(checked_distance3_um(o, PosMm::new(i64::MAX, i64::MAX, i64::MAX)), None);
        assert_eq!(distance3_um(o, PosMm::new(i64::MAX, i64::MAX, i64::MAX)), i64::MAX);
        assert_eq!(distance3_um(PosMm::from_m(0, 0, 0), PosMm::from_m(30, 0, 40)), 50_000_000);
    }

    #[test]
    fn a_world_whose_chunks_disagree_on_a_shared_sample_is_rejected() {
        use crate::terrain::{Chunk, ChunkIx};
        let w = small_world();
        let sp = *w.terrain.spec();
        let mut terrain = Terrain::new(sp).unwrap();
        terrain.insert_chunk(ChunkIx::new(0, 0), Chunk::flat(&sp, 10)).unwrap();
        terrain.insert_chunk(ChunkIx::new(1, 0), Chunk::flat(&sp, 20)).unwrap();
        let err = World::from_parts(w.exercise.clone(), "t".into(), w.kind, terrain, WorldData::default()).unwrap_err();
        // The first disagreeing shared sample in index order: the east edge of chunk (0,0).
        assert!(
            matches!(&err, WorldError::SeamMismatch { i: 4, j: 0, a, a_q: 10, b, b_q: 20 }
                if *a == ChunkIx::new(0, 0) && *b == ChunkIx::new(1, 0)),
            "{err:?}"
        );
        let text = err.to_string();
        assert!(text.contains("(4, 0)") && text.contains("10") && text.contains("20") && text.contains("cx: 1"), "{text}");
        // And validate() on an already-built world catches a seam broken afterwards.
        let mut broken = small_world();
        let mut t = broken.terrain.clone();
        t.insert_chunk(ChunkIx::new(1, 0), Chunk::flat(&sp, 0)).unwrap();
        t.insert_chunk(ChunkIx::new(0, 0), Chunk::flat(&sp, 1)).unwrap();
        broken.terrain = t;
        assert!(matches!(broken.validate(), Err(WorldError::SeamMismatch { .. })));
    }

    #[test]
    fn far_away_queries_return_none_instead_of_panicking() {
        let w = small_world();
        let far = PointMm::new((1i64 << 32) * w.terrain.spec().chunk_size_mm() + 1_000, 0);
        assert_eq!(w.ground_z_mm(far), None);
        assert_eq!(w.ground_z_mm(PointMm::new(i64::MAX, i64::MIN)), None);
        // A picked point near the i64 limits does not overflow the coarse pick either.
        assert!(w.entities_near(PointMm::new(i64::MAX, i64::MIN)).is_empty());
        // entity_pos on an entity that was moved far away after validation: None, not a panic.
        let mut w = small_world();
        w.entities.get_mut(&EntityId::new("tower").unwrap()).unwrap().pos = far;
        assert_eq!(w.entity_pos(&EntityId::new("tower").unwrap()), None);
        assert!(w.validate().is_err());
    }

    #[test]
    fn coarse_pick_finds_the_tower_and_nothing_elsewhere() {
        let w = small_world();
        assert_eq!(w.entities_near(PointMm::new(200_100, 250_100)).len(), 1);
        assert!(w.entities_near(PointMm::from_m(100, 100)).is_empty());
    }
}
