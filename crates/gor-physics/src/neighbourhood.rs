//! Cutting a bounded neighbourhood out of a [`World`].
//!
//! This is the only place that decides what "near the camera" means; the scene builder then
//! checks the result against the same rules, so what is cut here is always accepted there.

use crate::grid::rect_distance_sq_mm2;
use crate::layout::{clip_segment, limits::MAX_SAMPLES_PER_SIDE};
use gor_core::geom::PointMm;
use gor_core::scene3d::{RoutePolyline, SceneNeighbourhood, VehicleBody};
use gor_core::snapshot::MotionKind;
use gor_core::terrain::SampleIx;
use gor_core::world::World;

/// Move/shrink the sample window `start..start + len` so it lies inside `lo..=hi`.
fn fit(start: i64, len: i64, lo: i64, hi: i64) -> (i64, i64) {
    let avail = hi - lo + 1;
    if len >= avail {
        (lo, avail)
    } else {
        (start.clamp(lo, hi - len + 1), len)
    }
}

/// Extract the scene input for a square of side `2 * half_size_mm` around `centre`.
///
/// * **Terrain**: the lattice samples covering the square (`Terrain::extract_patch`), at most
///   [`MAX_SAMPLES_PER_SIDE`] per side, so a request for the whole corridor yields a bounded
///   patch rather than an enormous one. Near the edge of the loaded terrain the window slides (and
///   if need be shrinks) to stay on loaded samples, so a contiguous world never produces a patch
///   with missing samples.
/// * **Origin**: the position of the patch's middle sample, so scene coordinates stay small.
/// * **Entities**: those whose bounding circle touches the patch (a fallen tower counts by its
///   length), in their current status. A removed entity is simply not in the world.
/// * **Routes**: every route clipped to the patch; a route that leaves and re-enters becomes
///   several polylines (`id`, `id#2`, ...). Closed segments become `closed_spans`.
/// * **Vehicles**: one body each, from `vehicles`.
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
    let limit = crate::layout::limits::MAX_COORD_MM;
    let c = spec.sample_nearest(PointMm::new(
        centre.x_mm.clamp(-limit, limit),
        centre.y_mm.clamp(-limit, limit),
    ));
    let (mut i0, mut j0) = (c.i - want / 2, c.j - want / 2);
    let (mut cols, mut rows) = (want + 1, want + 1);
    if let Some(b) = world.terrain.bounds() {
        // Chunk rectangles are whole multiples of the cell, and share their edge samples.
        (i0, cols) = fit(i0, cols, b.min.x_mm / cell, b.max.x_mm / cell);
        (j0, rows) = fit(j0, rows, b.min.y_mm / cell, b.max.y_mm / cell);
    }
    let terrain = world
        .terrain
        .extract_patch(SampleIx::new(i0, j0), cols as u32, rows as u32);
    let rect = (
        i0 * cell,
        j0 * cell,
        (i0 + cols - 1) * cell,
        (j0 + rows - 1) * cell,
    );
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
        let mut runs: Vec<(Vec<PointMm>, Vec<usize>)> = Vec::new();
        let mut current: Option<(Vec<PointMm>, Vec<usize>)> = None;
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
            let id = if k == 0 {
                route.id().to_string()
            } else {
                format!("{}#{}", route.id(), k + 1)
            };
            routes.push(RoutePolyline {
                id,
                points,
                closed_spans,
            });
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
        vehicles: vehicles
            .iter()
            .map(|(id, motion)| VehicleBody {
                id: id.clone(),
                motion: *motion,
            })
            .collect(),
    }
}
