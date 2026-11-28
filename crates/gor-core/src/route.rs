//! Ground routes: an ordered polyline with stable segment IDs.
//!
//! * **Chainage is planimetric** — distance along the polyline in the `x/y`
//!   plane, in micrometres. Raising or lowering terrain never changes it.
//! * A **segment** is a stable-ID section covering a consecutive run of
//!   vertices. Road closures are stored against segment IDs, never inferred
//!   from geometry.
//! * A segment owns the half-open chainage range `[start, end)`; the last
//!   segment also owns the route's end point.
//!
//! All arithmetic is integer (see [`crate::geom::distance_um`]), so chainage is
//! identical on every platform.

use crate::geom::{MAX_COORD_MM, PointMm, checked_distance_um, coord_in_range, mul_div_round};
use crate::ids::{RouteId, SegmentId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What is wrong with a route definition.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum RouteError {
    #[error("route '{route}' needs at least two vertices")]
    TooFewVertices { route: String },
    #[error("route '{route}': vertices {index} and {next} are the same point")]
    ZeroLengthEdge { route: String, index: usize, next: usize },
    #[error("route '{route}' has no segments")]
    NoSegments { route: String },
    #[error("route '{route}': segment '{segment}' must cover at least one edge (first_vertex < last_vertex)")]
    EmptySegment { route: String, segment: String },
    #[error("route '{route}': segment '{segment}' starts at vertex {found} but must start at vertex {expected}")]
    SegmentGap { route: String, segment: String, expected: u32, found: u32 },
    #[error("route '{route}': segments end at vertex {found} but the route ends at vertex {expected}")]
    SegmentsDoNotReachEnd { route: String, expected: u32, found: u32 },
    #[error("route '{route}': segment id '{segment}' is used more than once")]
    DuplicateSegment { route: String, segment: String },
    #[error("route '{route}': vertex {index} has {axis} = {value_mm} mm, outside +-{max_mm} mm")]
    CoordinateOutOfRange { route: String, index: usize, axis: &'static str, value_mm: i64, max_mm: i64 },
    #[error("route '{route}' is too long: the length up to vertex {index} does not fit 64-bit micrometres")]
    TooLong { route: String, index: usize },
}

/// A stable-ID section of a route covering vertices `first_vertex..=last_vertex`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteSegment {
    pub id: SegmentId,
    pub first_vertex: u32,
    pub last_vertex: u32,
}

/// Serialised form of a route (what is stored in packs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteData {
    pub id: RouteId,
    pub name: String,
    pub vertices: Vec<PointMm>,
    pub segments: Vec<RouteSegment>,
}

/// A validated route with derived cumulative chainage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RouteData", into = "RouteData")]
pub struct Route {
    data: RouteData,
    /// Cumulative planimetric distance at each vertex, micrometres.
    chainage_um: Vec<i64>,
}

impl TryFrom<RouteData> for Route {
    type Error = RouteError;
    fn try_from(data: RouteData) -> Result<Self, Self::Error> {
        Route::new(data)
    }
}

impl From<Route> for RouteData {
    fn from(route: Route) -> RouteData {
        route.data
    }
}

/// Where a vehicle travelling along a route meets a closure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosureAhead {
    /// The closed segment.
    pub segment_id: SegmentId,
    /// Chainage of its entry in the direction of travel.
    pub entry_um: i64,
}

impl Route {
    /// Validate and derive chainage.
    pub fn new(data: RouteData) -> Result<Self, RouteError> {
        let route = data.id.as_str().to_string();
        if data.vertices.len() < 2 {
            return Err(RouteError::TooFewVertices { route });
        }
        for (index, v) in data.vertices.iter().enumerate() {
            for (axis, value_mm) in [("x_mm", v.x_mm), ("y_mm", v.y_mm)] {
                if !coord_in_range(value_mm) {
                    return Err(RouteError::CoordinateOutOfRange { route, index, axis, value_mm, max_mm: MAX_COORD_MM });
                }
            }
        }
        let mut chainage_um = Vec::with_capacity(data.vertices.len());
        chainage_um.push(0i64);
        for i in 1..data.vertices.len() {
            let Some(d) = checked_distance_um(data.vertices[i - 1], data.vertices[i]) else {
                return Err(RouteError::TooLong { route, index: i });
            };
            if d == 0 {
                return Err(RouteError::ZeroLengthEdge { route, index: i - 1, next: i });
            }
            let Some(total) = chainage_um[i - 1].checked_add(d) else {
                return Err(RouteError::TooLong { route, index: i });
            };
            chainage_um.push(total);
        }
        if data.segments.is_empty() {
            return Err(RouteError::NoSegments { route });
        }
        let mut seen = BTreeSet::new();
        let mut expected_first = 0u32;
        for seg in &data.segments {
            let segment = seg.id.as_str().to_string();
            if !seen.insert(seg.id.clone()) {
                return Err(RouteError::DuplicateSegment { route, segment });
            }
            if seg.first_vertex != expected_first {
                return Err(RouteError::SegmentGap { route, segment, expected: expected_first, found: seg.first_vertex });
            }
            if seg.last_vertex <= seg.first_vertex {
                return Err(RouteError::EmptySegment { route, segment });
            }
            expected_first = seg.last_vertex;
        }
        let last = (data.vertices.len() - 1) as u32;
        if expected_first != last {
            return Err(RouteError::SegmentsDoNotReachEnd { route, expected: last, found: expected_first });
        }
        Ok(Self { data, chainage_um })
    }

    pub fn id(&self) -> &RouteId {
        &self.data.id
    }
    pub fn name(&self) -> &str {
        &self.data.name
    }
    pub fn vertices(&self) -> &[PointMm] {
        &self.data.vertices
    }
    pub fn segments(&self) -> &[RouteSegment] {
        &self.data.segments
    }
    /// The serialisable definition.
    pub fn data(&self) -> &RouteData {
        &self.data
    }

    /// Total planimetric length.
    pub fn length_um(&self) -> i64 {
        *self.chainage_um.last().expect("a route has vertices")
    }

    /// Chainage of vertex `index`.
    pub fn vertex_chainage_um(&self, index: usize) -> i64 {
        self.chainage_um[index]
    }

    /// Index of the edge (`vertex[e] -> vertex[e+1]`) containing `progress_um`.
    /// Progress is clamped to the route; a value exactly on a vertex belongs to
    /// the edge that starts there (the last edge at the very end).
    pub fn edge_at(&self, progress_um: i64) -> usize {
        let p = progress_um.clamp(0, self.length_um());
        // partition_point: first vertex whose chainage is > p
        let upper = self.chainage_um.partition_point(|c| *c <= p);
        upper.saturating_sub(1).min(self.data.vertices.len() - 2)
    }

    /// Position at `progress_um` along the route (clamped), rounded to 1 mm.
    pub fn point_at(&self, progress_um: i64) -> PointMm {
        let p = progress_um.clamp(0, self.length_um());
        let e = self.edge_at(p);
        let (a, b) = (self.data.vertices[e], self.data.vertices[e + 1]);
        let (c0, c1) = (self.chainage_um[e], self.chainage_um[e + 1]);
        let along = p - c0;
        let len = c1 - c0;
        PointMm::new(
            a.x_mm + mul_div_round(b.x_mm - a.x_mm, along, len),
            a.y_mm + mul_div_round(b.y_mm - a.y_mm, along, len),
        )
    }

    /// Direction of travel at `progress_um` as the edge vector in millimetres
    /// (not normalised). For drawing headings only.
    pub fn direction_at(&self, progress_um: i64) -> (i64, i64) {
        let e = self.edge_at(progress_um);
        let (a, b) = (self.data.vertices[e], self.data.vertices[e + 1]);
        (b.x_mm - a.x_mm, b.y_mm - a.y_mm)
    }

    /// Chainage range `[start, end)` of segment `index`.
    pub fn segment_range_um(&self, index: usize) -> (i64, i64) {
        let s = &self.data.segments[index];
        (self.chainage_um[s.first_vertex as usize], self.chainage_um[s.last_vertex as usize])
    }

    /// Index of a segment by ID.
    pub fn segment_index(&self, id: &SegmentId) -> Option<usize> {
        self.data.segments.iter().position(|s| &s.id == id)
    }

    /// The segment owning `progress_um` (clamped): `[start, end)`, with the
    /// route's end point belonging to the last segment.
    pub fn segment_index_at(&self, progress_um: i64) -> usize {
        let p = progress_um.clamp(0, self.length_um());
        let n = self.data.segments.len();
        (0..n).find(|&i| p < self.segment_range_um(i).1).unwrap_or(n - 1)
    }

    /// The segment owning `progress_um`.
    pub fn segment_at(&self, progress_um: i64) -> &RouteSegment {
        &self.data.segments[self.segment_index_at(progress_um)]
    }

    /// Chainage of the point on the route nearest to `p` (integer projection).
    /// Used for "jump to" and picking; ties resolve to the smaller chainage.
    pub fn nearest_chainage_um(&self, p: PointMm) -> i64 {
        // Round-to-nearest division for a non-negative numerator.
        let div_round = |num: i128, den: i128| (num + den / 2) / den;
        let mut best: Option<(i128, i64)> = None;
        for e in 0..self.data.vertices.len() - 1 {
            let (a, b) = (self.data.vertices[e], self.data.vertices[e + 1]);
            let (abx, aby) = (i128::from(b.x_mm) - i128::from(a.x_mm), i128::from(b.y_mm) - i128::from(a.y_mm));
            let (apx, apy) = (i128::from(p.x_mm) - i128::from(a.x_mm), i128::from(p.y_mm) - i128::from(a.y_mm));
            let len2 = abx * abx + aby * aby; // > 0: zero-length edges are rejected
            // Projection parameter t = dot / len2, clamped to the edge.
            let dot = (apx * abx + apy * aby).clamp(0, len2);
            // Closest point on the edge relative to `a`, rounded to 1 mm.
            let cx = if abx >= 0 { div_round(abx * dot, len2) } else { -div_round(-abx * dot, len2) };
            let cy = if aby >= 0 { div_round(aby * dot, len2) } else { -div_round(-aby * dot, len2) };
            let (dx, dy) = (apx - cx, apy - cy);
            // mm^2; saturating, because a query point near the i64 limits squares past i128.
            let d2 = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
            let edge_len = i128::from(self.chainage_um[e + 1] - self.chainage_um[e]);
            let chainage = self.chainage_um[e] + div_round(edge_len * dot, len2) as i64;
            if best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, chainage));
            }
        }
        best.expect("a route has at least one edge").1
    }

    /// The first closed segment a vehicle at `from_um` meets when travelling
    /// `forward` (increasing chainage) or backward, and the chainage of that
    /// segment's entry in the direction of travel.
    ///
    /// If the vehicle is already inside a closed segment, the entry is its
    /// current position: it may not move at all.
    pub fn closure_ahead(
        &self,
        from_um: i64,
        forward: bool,
        closed: &BTreeSet<SegmentId>,
    ) -> Option<ClosureAhead> {
        if closed.is_empty() {
            return None;
        }
        let from = from_um.clamp(0, self.length_um());
        let n = self.data.segments.len();
        let here = self.segment_index_at(from);
        if forward {
            for i in here..n {
                let seg = &self.data.segments[i];
                if closed.contains(&seg.id) {
                    let (start, _) = self.segment_range_um(i);
                    return Some(ClosureAhead { segment_id: seg.id.clone(), entry_um: start.max(from) });
                }
            }
        } else {
            // Travelling backward, a position exactly on a boundary belongs to
            // the segment behind it in the direction of travel.
            let (here_start, _) = self.segment_range_um(here);
            let first = if from == here_start && here > 0 { here - 1 } else { here };
            for i in (0..=first).rev() {
                let seg = &self.data.segments[i];
                if closed.contains(&seg.id) {
                    let (_, end) = self.segment_range_um(i);
                    return Some(ClosureAhead { segment_id: seg.id.clone(), entry_um: end.min(from) });
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(id: &str, first: u32, last: u32) -> RouteSegment {
        RouteSegment { id: SegmentId::new(id).unwrap(), first_vertex: first, last_vertex: last }
    }

    /// An L-shaped route: 3 km east, then 4 km north. Three segments.
    fn l_route() -> Route {
        Route::new(RouteData {
            id: RouteId::new("test-road").unwrap(),
            name: "Test road".into(),
            vertices: vec![
                PointMm::from_m(0, 0),
                PointMm::from_m(1_000, 0),
                PointMm::from_m(3_000, 0),
                PointMm::from_m(3_000, 4_000),
            ],
            segments: vec![seg("seg-000", 0, 1), seg("seg-001", 1, 2), seg("seg-002", 2, 3)],
        })
        .unwrap()
    }

    const M: i64 = 1_000_000; // micrometres per metre

    #[test]
    fn chainage_follows_the_polyline_not_the_chord() {
        let r = l_route();
        assert_eq!(r.length_um(), 7_000 * M); // not the 5 km straight-line distance
        assert_eq!(r.vertex_chainage_um(2), 3_000 * M);
        assert_eq!(r.point_at(0), PointMm::from_m(0, 0));
        assert_eq!(r.point_at(500 * M), PointMm::from_m(500, 0));
        assert_eq!(r.point_at(3_000 * M), PointMm::from_m(3_000, 0));
        assert_eq!(r.point_at(5_000 * M), PointMm::from_m(3_000, 2_000));
        assert_eq!(r.point_at(7_000 * M), PointMm::from_m(3_000, 4_000));
        // Clamped at both ends.
        assert_eq!(r.point_at(-5), PointMm::from_m(0, 0));
        assert_eq!(r.point_at(9_999 * M), PointMm::from_m(3_000, 4_000));
    }

    #[test]
    fn chainage_of_an_inscribed_square_is_exact_to_the_micrometre() {
        // A regular polygon whose perimeter is known in closed form: an
        // inscribed N-gon has perimeter 2 N R sin(pi/N). For a square (N = 4),
        // R = 1000 m: side = R*sqrt(2). The vertices are exact integers, so the
        // assertion is exact. (The arc-versus-polyline tolerance check is
        // `chainage_of_a_discretised_arc_is_within_a_documented_tolerance`.)
        let r = Route::new(RouteData {
            id: RouteId::new("square").unwrap(),
            name: "Square".into(),
            vertices: vec![
                PointMm::from_m(1_000, 0),
                PointMm::from_m(0, 1_000),
                PointMm::from_m(-1_000, 0),
                PointMm::from_m(0, -1_000),
                PointMm::from_m(1_000, 0),
            ],
            segments: vec![seg("s", 0, 4)],
        })
        .unwrap();
        // 4 * 1000 * sqrt(2) m = 5656.854249... m; each side rounds to the
        // nearest micrometre: 1_414_213_562 um.
        assert_eq!(r.length_um(), 4 * 1_414_213_562);
        // Halfway along the first side.
        assert_eq!(r.point_at(1_414_213_562 / 2), PointMm::from_m(500, 500));
    }

    #[test]
    fn chainage_of_a_discretised_arc_is_within_a_documented_tolerance() {
        // Half circle of radius 1000 m (centre at the origin) from east to
        // west, in 360 chords of 0.5 degree, vertices rounded to 1 mm. The
        // analytic arc is pi * R = 3_141_592.6536 mm. The polyline is shorter
        // by about R * theta * (dtheta/2)^2 / 6 = 10 mm (inscribed chords), and
        // each rounded vertex moves the length by at most ~1 mm, so the
        // tolerance is 30 mm = 30_000 um.
        const R_MM: f64 = 1_000_000.0;
        let vertices: Vec<PointMm> = (0..=360)
            .map(|k| {
                let a = f64::from(k) * 0.5_f64.to_radians();
                PointMm::new((R_MM * a.cos()).round() as i64, (R_MM * a.sin()).round() as i64)
            })
            .collect();
        let r = Route::new(RouteData {
            id: RouteId::new("arc").unwrap(),
            name: "Arc".into(),
            vertices,
            segments: vec![seg("s", 0, 360)],
        })
        .unwrap();
        let analytic_um = (std::f64::consts::PI * R_MM * 1_000.0).round() as i64;
        let diff = (r.length_um() - analytic_um).abs();
        assert!(diff < 30_000, "polyline {} um vs arc {analytic_um} um (diff {diff} um)", r.length_um());
        // And it is a polyline, never longer than the arc it approximates.
        assert!(r.length_um() < analytic_um + 1_000);
    }

    #[test]
    fn coordinates_beyond_the_bound_and_overlong_routes_are_errors_not_panics() {
        let one = |a: PointMm, b: PointMm| RouteData {
            id: RouteId::new("far").unwrap(),
            name: String::new(),
            vertices: vec![a, b],
            segments: vec![seg("s", 0, 1)],
        };
        let limit = crate::geom::MAX_COORD_MM;
        // At the bound is fine.
        Route::new(one(PointMm::new(-limit, -limit), PointMm::new(limit, limit))).unwrap();
        // Beyond it, naming the vertex and the axis.
        for (a, b, index, axis) in [
            (PointMm::new(0, 0), PointMm::new(limit + 1, 0), 1, "x_mm"),
            (PointMm::new(0, -limit - 1), PointMm::new(1, 1), 0, "y_mm"),
            (PointMm::new(i64::MIN, 0), PointMm::new(i64::MAX, 0), 0, "x_mm"),
        ] {
            let err = Route::new(one(a, b)).unwrap_err();
            assert!(
                matches!(&err, RouteError::CoordinateOutOfRange { index: i, axis: x, .. } if *i == index && *x == axis),
                "{err:?}"
            );
            assert!(err.to_string().contains("route 'far'"), "{err}");
        }
        // Untrusted JSON takes the same path (no panic).
        let json = r#"{"id":"r","name":"r","vertices":[{"x_mm":0,"y_mm":0},{"x_mm":10000000000000000,"y_mm":0}],
            "segments":[{"id":"s","first_vertex":0,"last_vertex":1}]}"#;
        assert!(serde_json::from_str::<Route>(json).is_err());
        // Individually legal edges whose cumulative length overflows 64-bit micrometres.
        let n = 330_000; // each edge ~2.83e13 um: ~326_000 of them pass i64::MAX
        let vertices: Vec<PointMm> =
            (0..=n).map(|i| if i % 2 == 0 { PointMm::new(-limit, -limit) } else { PointMm::new(limit, limit) }).collect();
        let err = Route::new(RouteData {
            id: RouteId::new("long").unwrap(),
            name: String::new(),
            vertices,
            segments: vec![seg("s", 0, n as u32)],
        })
        .err()
        .expect("a route longer than i64 micrometres is rejected");
        assert!(matches!(&err, RouteError::TooLong { route, index } if route == "long" && *index > 300_000), "{err:?}");
    }

    #[test]
    fn nearest_chainage_survives_an_extreme_query_point() {
        let r = l_route();
        for p in [PointMm::new(i64::MAX, i64::MIN), PointMm::new(i64::MIN, i64::MAX), PointMm::new(i64::MAX, i64::MAX)] {
            let c = r.nearest_chainage_um(p);
            assert!((0..=r.length_um()).contains(&c));
        }
        assert_eq!(r.nearest_chainage_um(PointMm::new(i64::MAX, 0)), r.length_um() - 4_000 * M);
    }

    #[test]
    fn segments_own_half_open_ranges() {
        let r = l_route();
        assert_eq!(r.segment_range_um(0), (0, 1_000 * M));
        assert_eq!(r.segment_at(0).id.as_str(), "seg-000");
        assert_eq!(r.segment_at(1_000 * M - 1).id.as_str(), "seg-000");
        assert_eq!(r.segment_at(1_000 * M).id.as_str(), "seg-001");
        assert_eq!(r.segment_at(3_000 * M).id.as_str(), "seg-002");
        assert_eq!(r.segment_at(7_000 * M).id.as_str(), "seg-002"); // the end belongs to the last
        assert_eq!(r.segment_index(&SegmentId::new("seg-001").unwrap()), Some(1));
        assert_eq!(r.segment_index(&SegmentId::new("nope").unwrap()), None);
    }

    #[test]
    fn closure_ahead_reports_the_entry_in_the_direction_of_travel() {
        let r = l_route();
        let closed: BTreeSet<SegmentId> = [SegmentId::new("seg-001").unwrap()].into();
        // Forward from the start: stop at the entry of seg-001 (chainage 1 km).
        let hit = r.closure_ahead(0, true, &closed).unwrap();
        assert_eq!((hit.segment_id.as_str(), hit.entry_um), ("seg-001", 1_000 * M));
        // Already inside the closed segment: cannot move.
        let hit = r.closure_ahead(2_000 * M, true, &closed).unwrap();
        assert_eq!(hit.entry_um, 2_000 * M);
        // Beyond it, travelling forward: nothing ahead.
        assert_eq!(r.closure_ahead(3_000 * M, true, &closed), None);
        // Travelling backward from the far end: entry is the segment's far side (3 km).
        let hit = r.closure_ahead(7_000 * M, false, &closed).unwrap();
        assert_eq!((hit.segment_id.as_str(), hit.entry_um), ("seg-001", 3_000 * M));
        // Backward from exactly the boundary at 3 km: blocked right there.
        let hit = r.closure_ahead(3_000 * M, false, &closed).unwrap();
        assert_eq!(hit.entry_um, 3_000 * M);
        // No closures: nothing.
        assert_eq!(r.closure_ahead(0, true, &BTreeSet::new()), None);
    }

    #[test]
    fn nearest_chainage_projects_onto_the_polyline() {
        let r = l_route();
        assert_eq!(r.nearest_chainage_um(PointMm::from_m(500, 80)), 500 * M);
        assert_eq!(r.nearest_chainage_um(PointMm::from_m(3_100, 2_000)), 5_000 * M);
        assert_eq!(r.nearest_chainage_um(PointMm::from_m(-900, -900)), 0);
        assert_eq!(r.nearest_chainage_um(PointMm::from_m(9_000, 9_000)), 7_000 * M);
    }

    #[test]
    fn invalid_routes_are_rejected_with_the_offending_part() {
        let base = l_route().data().clone();

        let mut d = base.clone();
        d.vertices.truncate(1);
        assert!(matches!(Route::new(d), Err(RouteError::TooFewVertices { .. })));

        let mut d = base.clone();
        d.vertices[1] = d.vertices[0];
        assert!(matches!(Route::new(d), Err(RouteError::ZeroLengthEdge { index: 0, next: 1, .. })));

        let mut d = base.clone();
        d.segments[1].first_vertex = 2;
        assert!(matches!(Route::new(d), Err(RouteError::SegmentGap { expected: 1, found: 2, .. })));

        let mut d = base.clone();
        d.segments.pop();
        assert!(matches!(Route::new(d), Err(RouteError::SegmentsDoNotReachEnd { expected: 3, found: 2, .. })));

        let mut d = base.clone();
        d.segments[2].id = d.segments[0].id.clone();
        assert!(matches!(Route::new(d), Err(RouteError::DuplicateSegment { .. })));

        let mut d = base;
        d.segments[0].last_vertex = 0;
        assert!(matches!(Route::new(d), Err(RouteError::EmptySegment { .. })));
    }

    #[test]
    fn serde_round_trip_revalidates() {
        let r = l_route();
        let json = serde_json::to_string(&r).unwrap();
        let back: Route = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.length_um(), 7_000 * M);
        // A stored route that is invalid does not deserialise.
        let bad = json.replace("\"first_vertex\":1", "\"first_vertex\":2");
        assert!(serde_json::from_str::<Route>(&bad).is_err());
    }
}
