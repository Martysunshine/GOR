//! The authored world of an exercise: terrain, routes, air paths, entities,
//! stops, landmarks and closures.
//!
//! This is the *static* half of what the views draw. It changes only when a
//! revision is opened or an edit command is applied. The *dynamic* half —
//! tick, vehicles, service state — is [`crate::snapshot::WorldSnapshot`].

use crate::canon::digest_of;
use crate::entity::{Entity, EntityError};
use crate::geom::{PointMm, PosMm, isqrt_round_u128, mul_div_round};
use crate::ids::{AirPathId, EntityId, ExerciseId, LandmarkId, RevisionId, RouteId, SegmentId, StopId};
use crate::route::{Route, RouteData, RouteError};
use crate::terrain::{SampleIx, Terrain};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
}

/// 3D distance between two positions, micrometres, rounded to nearest.
pub fn distance3_um(a: PosMm, b: PosMm) -> i64 {
    let dx = i128::from(b.x_mm - a.x_mm) * 1_000;
    let dy = i128::from(b.y_mm - a.y_mm) * 1_000;
    let dz = i128::from(b.z_mm - a.z_mm) * 1_000;
    i64::try_from(isqrt_round_u128((dx * dx + dy * dy + dz * dz) as u128)).expect("distance fits i64")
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
        let legs = if data.closed { n } else { n - 1 };
        let mut chainage_um = Vec::with_capacity(legs + 1);
        chainage_um.push(0i64);
        for leg in 0..legs {
            let (a, b) = (data.waypoints[leg].pos, data.waypoints[(leg + 1) % n].pos);
            let d = distance3_um(a, b);
            if d == 0 {
                return Err(WorldError::AirPathZeroLeg { path, index: leg, next: (leg + 1) % n });
            }
            chainage_um.push(chainage_um[leg] + d);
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
    pub fn validate(&self) -> Result<(), WorldError> {
        let mut segment_owner: BTreeMap<&SegmentId, &RouteId> = BTreeMap::new();
        for (rid, route) in &self.routes {
            for seg in route.segments() {
                if segment_owner.insert(&seg.id, rid).is_some() {
                    return Err(WorldError::SegmentOnTwoRoutes { segment: seg.id.to_string() });
                }
            }
        }
        for e in self.entities.values() {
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
            if self.terrain.height_q(l.sample).is_none() {
                return Err(WorldError::LandmarkOffTerrain { landmark: l.id.to_string(), i: l.sample.i, j: l.sample.j });
            }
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
                let (dx, dy) = (i128::from(p.x_mm - e.pos.x_mm), i128::from(p.y_mm - e.pos.y_mm));
                let d2 = dx * dx + dy * dy;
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
    fn coarse_pick_finds_the_tower_and_nothing_elsewhere() {
        let w = small_world();
        assert_eq!(w.entities_near(PointMm::new(200_100, 250_100)).len(), 1);
        assert!(w.entities_near(PointMm::from_m(100, 100)).is_empty());
    }
}
