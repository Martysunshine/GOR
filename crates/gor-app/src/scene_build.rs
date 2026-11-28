//! Cutting a bounded neighbourhood out of a [`World`] for the 3D worker.
//!
//! The desktop host cannot depend on `gor-physics` (that crate links MuJoCo), so this module
//! re-implements the selection rules of `gor_physics::neighbourhood_for`, using only `gor-core`.
//! The worker validates what it receives against the same limits, so what is cut here is always
//! accepted there:
//!
//! * **Terrain**: the lattice samples covering the square (`Terrain::extract_patch`), at most
//!   [`MAX_SAMPLES_PER_SIDE`] per side; near the edge of the loaded terrain the window slides
//!   (and if need be shrinks) to stay on loaded samples.
//! * **Origin**: the position of the patch's middle sample, so scene coordinates stay small.
//! * **Entities**: those whose bounding circle touches the patch, in their current status.
//! * **Routes**: every route clipped to the patch (a route that leaves and re-enters becomes
//!   several polylines `id`, `id#2`, ...); closed segments become `closed_spans`.
//! * **Vehicles**: one body each.

use gor_core::geom::PointMm;
use gor_core::scene3d::{RoutePolyline, SceneNeighbourhood, VehicleBody};
use gor_core::snapshot::{MotionKind, WorldSnapshot};
use gor_core::terrain::SampleIx;
use gor_core::world::World;

/// The most samples a scene's height field may have along one side (the worker's limit).
pub const MAX_SAMPLES_PER_SIDE: u32 = 1025;
/// Coordinates beyond this are nonsense for a scene (the worker's limit).
const MAX_COORD_MM: i64 = 1_000_000_000;

/// Half the side of the square the host cuts around the camera, millimetres.
pub const SCENE_HALF_SIZE_MM: i64 = 1_536_000;
/// The camera's look-at point is snapped to this grid before it picks the square, so a small
/// camera move does not rebuild the scene.
pub const SCENE_SNAP_MM: i64 = 512_000;

/// Move/shrink the sample window `start..start + len` so it lies inside `lo..=hi`.
fn fit(start: i64, len: i64, lo: i64, hi: i64) -> (i64, i64) {
    let avail = hi - lo + 1;
    if len >= avail { (lo, avail) } else { (start.clamp(lo, hi - len + 1), len) }
}

/// Squared distance from `(x, y)` to the closed rectangle `(west, south, east, north)`.
fn rect_distance_sq_mm2(rect: (i64, i64, i64, i64), x_mm: i64, y_mm: i64) -> i128 {
    let (west, south, east, north) = rect;
    let (x, y) = (i128::from(x_mm), i128::from(y_mm));
    let dx = (i128::from(west) - x).max(x - i128::from(east)).max(0);
    let dy = (i128::from(south) - y).max(y - i128::from(north)).max(0);
    dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
}

/// `n / d` rounded to nearest, ties away from zero; `d` positive.
fn div_round(n: i128, d: i128) -> i128 {
    if n >= 0 { (n + d / 2) / d } else { -((-n + d / 2) / d) }
}

/// Segment/rectangle clip (Liang-Barsky) in exact rational arithmetic. `None` when no part of
/// the segment, or only a single point of it, lies on the closed rectangle.
pub fn clip_segment(a: PointMm, b: PointMm, rect: (i64, i64, i64, i64)) -> Option<(PointMm, PointMm)> {
    let (west, south, east, north) = rect;
    // Nonsense coordinates (beyond 10^18 mm) are simply outside; this keeps the products in range.
    if [a.x_mm, a.y_mm, b.x_mm, b.y_mm].iter().any(|v| v.unsigned_abs() > 1 << 60) {
        return None;
    }
    let (ax, ay, bx, by) = (i128::from(a.x_mm), i128::from(a.y_mm), i128::from(b.x_mm), i128::from(b.y_mm));
    let dx = bx - ax;
    let dy = by - ay;
    // A parameter t = num / den with den > 0.
    type Frac = (i128, i128);
    let gt = |p: Frac, q: Frac| p.0 * q.1 > q.0 * p.1;
    let (mut t0, mut t1): (Frac, Frac) = ((0, 1), (1, 1));
    // Inside means p * t <= q for each of the four boundaries.
    let bounds = [
        (-dx, ax - i128::from(west)),
        (dx, i128::from(east) - ax),
        (-dy, ay - i128::from(south)),
        (dy, i128::from(north) - ay),
    ];
    for (p, q) in bounds {
        if p == 0 {
            if q < 0 {
                return None;
            }
        } else if p < 0 {
            // Entering: t >= q / p.
            let t = (-q, -p);
            if gt(t, t0) {
                t0 = t;
            }
        } else {
            // Leaving: t <= q / p.
            let t = (q, p);
            if gt(t1, t) {
                t1 = t;
            }
        }
    }
    if gt(t0, t1) {
        return None;
    }
    let at = |t: Frac| {
        PointMm::new(a.x_mm + div_round(dx * t.0, t.1) as i64, a.y_mm + div_round(dy * t.0, t.1) as i64)
    };
    let (p, q) = (at(t0), at(t1));
    (p != q).then_some((p, q))
}

/// The vehicles a snapshot needs bodies for.
pub fn vehicles_of(snapshot: &WorldSnapshot) -> Vec<(String, MotionKind)> {
    snapshot.vehicles.iter().map(|v| (v.id.to_string(), v.motion)).collect()
}

/// Snap a look-at point (exercise millimetres) to the scene grid.
pub fn snap_centre(x_mm: i64, y_mm: i64) -> PointMm {
    let snap = |v: i64| (v + SCENE_SNAP_MM / 2).div_euclid(SCENE_SNAP_MM) * SCENE_SNAP_MM;
    PointMm::new(snap(x_mm), snap(y_mm))
}

/// Extract the scene input for a square of side `2 * half_size_mm` around `centre`.
pub fn neighbourhood_for(
    world: &World,
    centre: PointMm,
    half_size_mm: i64,
    revision: u64,
    vehicles: &[(String, MotionKind)],
) -> SceneNeighbourhood {
    let spec = *world.terrain.spec();
    let cell = spec.cell_mm;

    // Window of samples: `want` cells across, centred on the sample nearest the centre.
    let half = half_size_mm.clamp(0, 1_000_000_000);
    let want = ((2 * half + cell - 1) / cell).clamp(1, i64::from(MAX_SAMPLES_PER_SIDE) - 1);
    let c = spec.sample_nearest(PointMm::new(
        centre.x_mm.clamp(-MAX_COORD_MM, MAX_COORD_MM),
        centre.y_mm.clamp(-MAX_COORD_MM, MAX_COORD_MM),
    ));
    let (mut i0, mut j0) = (c.i - want / 2, c.j - want / 2);
    let (mut cols, mut rows) = (want + 1, want + 1);
    if let Some(b) = world.terrain.bounds() {
        // Chunk rectangles are whole multiples of the cell, and share their edge samples.
        (i0, cols) = fit(i0, cols, b.min.x_mm / cell, b.max.x_mm / cell);
        (j0, rows) = fit(j0, rows, b.min.y_mm / cell, b.max.y_mm / cell);
    }
    let terrain = world.terrain.extract_patch(SampleIx::new(i0, j0), cols as u32, rows as u32);
    let rect = (i0 * cell, j0 * cell, (i0 + cols - 1) * cell, (j0 + rows - 1) * cell);
    let origin = spec.sample_pos(SampleIx::new(i0 + cols / 2, j0 + rows / 2));

    let entities = world
        .entities
        .values()
        .filter(|e| {
            let r = i128::from(e.bounding_radius_mm());
            rect_distance_sq_mm2(rect, e.pos.x_mm, e.pos.y_mm) <= r * r
        })
        .cloned()
        .collect();

    let mut routes = Vec::new();
    for route in world.routes.values() {
        let v = route.vertices();
        // Which edges (vertex e to e + 1) lie in a closed segment.
        let mut closed = vec![false; v.len().saturating_sub(1)];
        for seg in route.segments() {
            if world.closed_segments.contains(&seg.id) {
                for e in seg.first_vertex..seg.last_vertex {
                    closed[e as usize] = true;
                }
            }
        }

        // Runs of consecutive edges that stay connected after clipping.
        type Run = (Vec<PointMm>, Vec<usize>);
        let mut runs: Vec<Run> = Vec::new();
        let mut current: Option<Run> = None;
        for e in 0..closed.len() {
            match clip_segment(v[e], v[e + 1], rect) {
                None => runs.extend(current.take()),
                Some((p, q)) => {
                    if let Some((points, edges)) = current.as_mut()
                        && points.last() == Some(&p)
                    {
                        points.push(q);
                        edges.push(e);
                    } else {
                        runs.extend(current.take());
                        current = Some((vec![p, q], vec![e]));
                    }
                }
            }
        }
        runs.extend(current.take());

        for (k, (points, edges)) in runs.into_iter().enumerate() {
            let mut closed_spans = Vec::new();
            let mut start: Option<usize> = None;
            for (i, &e) in edges.iter().enumerate() {
                match (closed[e], start) {
                    (true, None) => start = Some(i),
                    (false, Some(s)) => {
                        closed_spans.push((s as u32, i as u32));
                        start = None;
                    }
                    _ => {}
                }
            }
            if let Some(s) = start {
                closed_spans.push((s as u32, edges.len() as u32));
            }
            let id = if k == 0 { route.id().to_string() } else { format!("{}#{}", route.id(), k + 1) };
            routes.push(RoutePolyline { id, points, closed_spans });
        }
    }

    SceneNeighbourhood {
        revision,
        origin,
        cell_mm: spec.cell_mm,
        z_quantum_mm: spec.z_quantum_mm,
        z_min_mm: spec.z_min_mm,
        z_max_mm: spec.z_max_mm,
        terrain,
        entities,
        routes,
        vehicles: vehicles.iter().map(|(id, motion)| VehicleBody { id: id.clone(), motion: *motion }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_cli::AssetRoot;
    use gor_exercise::ExercisePack;

    fn ridge_road() -> World {
        let assets = AssetRoot::discover(None).expect("repository assets");
        ExercisePack::open(&assets.exercise_dir("ridge-road")).unwrap().load_world().unwrap()
    }

    #[test]
    fn clipping_keeps_the_inside_part_and_drops_outside_segments() {
        let rect = (0, 0, 1000, 1000);
        // Fully inside: unchanged.
        assert_eq!(
            clip_segment(PointMm::new(100, 100), PointMm::new(900, 500), rect),
            Some((PointMm::new(100, 100), PointMm::new(900, 500)))
        );
        // Crossing the east edge: cut exactly on it.
        assert_eq!(
            clip_segment(PointMm::new(500, 500), PointMm::new(1500, 500), rect),
            Some((PointMm::new(500, 500), PointMm::new(1000, 500)))
        );
        // Entirely outside, and touching a single corner point: nothing to draw.
        assert_eq!(clip_segment(PointMm::new(2000, 0), PointMm::new(2000, 900), rect), None);
        assert_eq!(clip_segment(PointMm::new(1000, 1000), PointMm::new(2000, 2000), rect), None);
    }

    #[test]
    fn snapping_is_stable_inside_a_cell_and_moves_across_it() {
        assert_eq!(snap_centre(0, 0), PointMm::new(0, 0));
        assert_eq!(snap_centre(255_000, -255_000), PointMm::new(0, 0));
        assert_eq!(snap_centre(257_000, 0), PointMm::new(SCENE_SNAP_MM, 0));
    }

    #[test]
    fn the_scene_around_the_drone_is_bounded_and_contains_it() {
        let world = ridge_road();
        let drone = PointMm::new(29_647_192, 17_976_818);
        let centre = snap_centre(drone.x_mm, drone.y_mm);
        let n = neighbourhood_for(&world, centre, SCENE_HALF_SIZE_MM, 7, &[("drone-1".into(), MotionKind::AerialWaypoints)]);
        assert_eq!(n.revision, 7);
        assert!(n.terrain.cols <= MAX_SAMPLES_PER_SIDE && n.terrain.rows <= MAX_SAMPLES_PER_SIDE);
        assert_eq!(n.terrain.heights_q.len(), n.terrain.cols as usize * n.terrain.rows as usize);
        assert_eq!(n.terrain.present_count(), n.terrain.heights_q.len(), "no missing samples inside the loaded pack");
        // The patch covers the drone.
        let cell = n.cell_mm;
        let (x0, y0) = (n.terrain.origin.i * cell, n.terrain.origin.j * cell);
        let (x1, y1) = (x0 + i64::from(n.terrain.cols - 1) * cell, y0 + i64::from(n.terrain.rows - 1) * cell);
        assert!((x0..=x1).contains(&drone.x_mm) && (y0..=y1).contains(&drone.y_mm), "{x0}..{x1} / {y0}..{y1}");
        assert_eq!(n.vehicles.len(), 1);
    }

    #[test]
    fn entities_inside_are_kept_and_routes_are_clipped_to_the_square() {
        let world = ridge_road();
        let centre = snap_centre(29_647_192, 17_976_818);
        let n = neighbourhood_for(&world, centre, SCENE_HALF_SIZE_MM, 1, &[]);
        let cell = n.cell_mm;
        let rect = (
            n.terrain.origin.i * cell,
            n.terrain.origin.j * cell,
            (n.terrain.origin.i + i64::from(n.terrain.cols) - 1) * cell,
            (n.terrain.origin.j + i64::from(n.terrain.rows) - 1) * cell,
        );
        assert!(!n.entities.is_empty(), "Valley Yard has objects");
        for e in &n.entities {
            let r = i128::from(e.bounding_radius_mm());
            assert!(rect_distance_sq_mm2(rect, e.pos.x_mm, e.pos.y_mm) <= r * r, "{} is outside the scene", e.id);
        }
        assert!(n.entities.len() < world.entities.len(), "an 80 km corridor has more objects than one square");
        assert!(!n.routes.is_empty(), "the road passes through the square");
        for poly in &n.routes {
            for p in &poly.points {
                assert!((rect.0..=rect.2).contains(&p.x_mm) && (rect.1..=rect.3).contains(&p.y_mm), "{p:?} is outside the square");
            }
        }
    }

    #[test]
    fn a_huge_request_is_bounded_and_a_request_off_the_map_slides_back_onto_it() {
        let world = ridge_road();
        let n = neighbourhood_for(&world, PointMm::new(30_000_000, 18_000_000), 900_000_000, 1, &[]);
        assert!(n.terrain.cols <= MAX_SAMPLES_PER_SIDE && n.terrain.rows <= MAX_SAMPLES_PER_SIDE);
        let far = neighbourhood_for(&world, PointMm::new(-500_000_000, -500_000_000), SCENE_HALF_SIZE_MM, 1, &[]);
        assert_eq!(far.terrain.present_count(), far.terrain.heights_q.len(), "the window slides onto loaded samples");
    }
}
