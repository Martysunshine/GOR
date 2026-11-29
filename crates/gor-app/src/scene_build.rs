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
//! * **Map layers** ([`layers_for`]): every area and line of a real-terrain pack whose bounding box
//!   comes within [`LAYER_CUT_MARGIN_MM`] of the patch, whole, and the mapped trees on the patch
//!   (the rule of `gor_physics::layers_for`). They travel inside the same `LoadScene` text as a
//!   `layers` member ([`scene_json`]); the worker paints the terrain texture and places trees from
//!   them once per scene. A pack without layers sends exactly the text it sent before.

use gor_core::geom::PointMm;
use gor_core::layers::MapLayers;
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

/// A map-layer item this far outside the patch can still not reach it (half the widest line).
pub const LAYER_CUT_MARGIN_MM: i64 = 100_000;

fn bbox(points: &[PointMm]) -> (i64, i64, i64, i64) {
    points.iter().fold((i64::MAX, i64::MAX, i64::MIN, i64::MIN), |(w, s, e, n), p| {
        (w.min(p.x_mm), s.min(p.y_mm), e.max(p.x_mm), n.max(p.y_mm))
    })
}

/// The rectangle `(west, south, east, north)` a neighbourhood's height field covers.
fn patch_rect(n: &SceneNeighbourhood) -> (i64, i64, i64, i64) {
    let cell = n.cell_mm;
    let (i0, j0) = (n.terrain.origin.i, n.terrain.origin.j);
    (
        i0 * cell,
        j0 * cell,
        (i0 + i64::from(n.terrain.cols.max(1)) - 1) * cell,
        (j0 + i64::from(n.terrain.rows.max(1)) - 1) * cell,
    )
}

/// The part of the world's map layers a neighbourhood shows: areas and lines whose bounding box
/// comes within [`LAYER_CUT_MARGIN_MM`] of the patch (whole: the worker clips while painting) and
/// the mapped trees on the patch, in the pack's order. Empty for a pack without layers.
pub fn layers_for(world: &World, n: &SceneNeighbourhood) -> MapLayers {
    let (w, s, e, no) = patch_rect(n);
    let m = LAYER_CUT_MARGIN_MM;
    let near = |b: (i64, i64, i64, i64)| b.0 <= e + m && b.2 >= w - m && b.1 <= no + m && b.3 >= s - m;
    let l = &world.layers;
    MapLayers {
        areas: l.areas.iter().filter(|a| near(bbox(&a.outer))).cloned().collect(),
        lines: l.lines.iter().filter(|x| near(bbox(&x.points))).cloned().collect(),
        trees: l.trees.iter().filter(|p| (w..=e).contains(&p.x_mm) && (s..=no).contains(&p.y_mm)).copied().collect(),
    }
}

/// A window of the pack's satellite photograph around a scene, as the worker reads it
/// (`gor_physics::SceneImagery`): north row first, RGB8, sent as one base64 string (a third of
/// the text of a byte array, which matters for a 4096-pixel window).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ImageryWindow {
    pub bounds: gor_core::geom::RectMm,
    pub width_px: u32,
    pub height_px: u32,
    #[serde(serialize_with = "base64_rgb")]
    pub rgb: Vec<u8>,
}

/// Most pixels a side of the photograph window sent with a scene: the worker's terrain texture is
/// at most this size, so a finer photograph is averaged down by a whole factor first.
pub const MAX_WINDOW_SIDE: i64 = 4096;

fn base64_rgb<S: serde::Serializer>(rgb: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&encode_base64(rgb))
}

/// Standard base64 (RFC 4648) with `=` padding.
pub fn encode_base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ABC[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// How the worker colours the ground (`gor_physics::GroundLook`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GroundLook {
    pub satellite: bool,
    pub roads_over_photo: bool,
}

/// What a real-terrain pack adds to a scene: map layers, a photograph window and the ground look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneExtras {
    pub layers: MapLayers,
    pub imagery: Option<ImageryWindow>,
    /// Sent only with a photograph.
    pub ground: Option<GroundLook>,
}

/// The pixels of the world's photograph that cover a neighbourhood's patch (one pixel to spare on
/// each side), with the bounds of exactly those pixels. `None` without imagery or overlap.
pub fn imagery_for(world: &World, n: &SceneNeighbourhood) -> Option<ImageryWindow> {
    imagery_window(world, n, MAX_WINDOW_SIDE)
}

/// [`imagery_for`] with at most `max_side` pixels a side.
fn imagery_window(world: &World, n: &SceneNeighbourhood, max_side: i64) -> Option<ImageryWindow> {
    let img = world.imagery.as_ref()?;
    let b = img.bounds;
    let (w, h) = (i64::from(img.width_px), i64::from(img.height_px));
    let (bw, bh) = (b.max.x_mm - b.min.x_mm, b.max.y_mm - b.min.y_mm);
    if w == 0 || h == 0 || bw <= 0 || bh <= 0 || img.rgb.len() as i64 != w * h * 3 {
        return None;
    }
    let (west, south, east, north) = patch_rect(n);
    // Columns from the west, rows from the north.
    let col = |x: i64| (i128::from(x - b.min.x_mm) * i128::from(w)).div_euclid(i128::from(bw)) as i64;
    let row = |y: i64| (i128::from(b.max.y_mm - y) * i128::from(h)).div_euclid(i128::from(bh)) as i64;
    let (c0, mut c1) = ((col(west) - 1).max(0), (col(east) + 1).min(w - 1));
    let (r0, mut r1) = ((row(north) - 1).max(0), (row(south) + 1).min(h - 1));
    if c0 > c1 || r0 > r1 {
        return None;
    }
    // A photograph finer than the worker's texture can show is averaged down by a whole factor
    // `k` (blocks of k x k pixels; a block cut by the image's edge averages the pixels it has).
    let ceil_div = |a: i64, b: i64| (a + b - 1) / b;
    let k = ceil_div((c1 - c0 + 1).max(r1 - r0 + 1), max_side.max(1)).max(1);
    let (ow, oh) = (ceil_div(c1 - c0 + 1, k), ceil_div(r1 - r0 + 1, k));
    let mut rgb = Vec::with_capacity((ow * oh * 3) as usize);
    if k == 1 {
        for r in r0..=r1 {
            let start = ((r * w + c0) * 3) as usize;
            rgb.extend_from_slice(&img.rgb[start..start + (ow * 3) as usize]);
        }
    } else {
        // Whole blocks where the image allows.
        c1 = (c0 + ow * k - 1).min(w - 1);
        r1 = (r0 + oh * k - 1).min(h - 1);
        let mut sums = vec![0u32; (ow * 4) as usize];
        for orow in 0..oh {
            sums.fill(0);
            for r in (r0 + orow * k)..(r0 + (orow + 1) * k).min(r1 + 1) {
                for c in c0..=c1 {
                    let i = ((r * w + c) * 3) as usize;
                    let o = ((c - c0) / k * 4) as usize;
                    for ch in 0..3 {
                        sums[o + ch] += u32::from(img.rgb[i + ch]);
                    }
                    sums[o + 3] += 1;
                }
            }
            for s in sums.as_chunks::<4>().0 {
                let n = s[3].max(1);
                rgb.extend(s[..3].iter().map(|v| ((v + n / 2) / n) as u8));
            }
        }
        // The bounds of whole blocks (past the image's edge for a cut block: the pixel size stays k).
        c1 = c0 + ow * k - 1;
        r1 = r0 + oh * k - 1;
    }
    let x_at = |c: i64| b.min.x_mm + (i128::from(c) * i128::from(bw) / i128::from(w)) as i64;
    let y_at = |r: i64| b.max.y_mm - (i128::from(r) * i128::from(bh) / i128::from(h)) as i64;
    Some(ImageryWindow {
        bounds: gor_core::geom::RectMm { min: PointMm::new(x_at(c0), y_at(r1 + 1)), max: PointMm::new(x_at(c1 + 1), y_at(r0)) },
        width_px: ow as u32,
        height_px: oh as u32,
        rgb,
    })
}

/// The `LoadScene` text of a scene: the neighbourhood object, with `layers`, `imagery` and `ground`
/// members appended when there are any (without them, byte for byte what was sent before).
pub fn scene_json(n: &SceneNeighbourhood, extras: &SceneExtras) -> serde_json::Result<String> {
    let mut text = serde_json::to_string(n)?;
    let mut members = Vec::new();
    if !extras.layers.is_empty() {
        members.push(format!("\"layers\":{}", serde_json::to_string(&extras.layers)?));
    }
    if let Some(i) = &extras.imagery {
        members.push(format!("\"imagery\":{}", serde_json::to_string(i)?));
    }
    if let Some(g) = &extras.ground {
        members.push(format!("\"ground\":{}", serde_json::to_string(g)?));
    }
    if !members.is_empty() && text.ends_with('}') {
        text.pop();
        for m in members {
            text.push(',');
            text.push_str(&m);
        }
        text.push('}');
    }
    Ok(text)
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
    fn ridge_road_sends_the_same_scene_text_and_no_layers() {
        let world = ridge_road();
        let n = neighbourhood_for(&world, snap_centre(29_647_192, 17_976_818), SCENE_HALF_SIZE_MM, 3, &[]);
        let layers = layers_for(&world, &n);
        assert!(layers.is_empty());
        assert!(imagery_for(&world, &n).is_none());
        let extras = SceneExtras { layers, ..SceneExtras::default() };
        assert_eq!(scene_json(&n, &extras).unwrap(), serde_json::to_string(&n).unwrap());
    }

    #[test]
    fn layers_near_the_scene_travel_whole_inside_the_scene_text() {
        use gor_core::layers::{AreaClass, LayerArea, LayerLine, LineClass};
        use std::sync::Arc;
        let mut world = ridge_road();
        let centre = snap_centre(29_647_192, 17_976_818);
        let at = |dx: i64, dy: i64| PointMm::new(centre.x_mm + dx, centre.y_mm + dy);
        let square = |x: i64, y: i64, side: i64| vec![at(x, y), at(x + side, y), at(x + side, y + side), at(x, y + side)];
        world.layers = Arc::new(MapLayers {
            areas: vec![
                LayerArea { id: "w1".into(), class: AreaClass::Forest, name: String::new(), outer: square(0, 0, 200_000), holes: vec![] },
                LayerArea { id: "w2".into(), class: AreaClass::Water, name: String::new(), outer: square(9_000_000, 0, 100_000), holes: vec![] },
            ],
            lines: vec![LayerLine {
                id: "w3".into(),
                class: LineClass::Primary,
                name: String::new(),
                points: vec![at(-5_000_000, 0), at(5_000_000, 0)],
                width_mm: 12_000,
            }],
            trees: vec![at(10, 10), at(8_000_000, 0)],
        });
        let n = neighbourhood_for(&world, centre, SCENE_HALF_SIZE_MM, 4, &[]);
        let layers = layers_for(&world, &n);
        assert_eq!(layers.areas.len(), 1, "the lake 9 km away is left out");
        assert_eq!(layers.areas[0], world.layers.areas[0]);
        assert_eq!(layers.lines.len(), 1, "a road crossing the patch is kept whole");
        assert_eq!(layers.lines[0].points.len(), 2);
        assert_eq!(layers.trees, vec![at(10, 10)]);
        // One JSON object: the neighbourhood as before plus a `layers` member.
        let text = scene_json(&n, &SceneExtras { layers: layers.clone(), ..SceneExtras::default() }).unwrap();
        let back: SceneNeighbourhood = serde_json::from_str(&text).unwrap();
        assert_eq!(back, n);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let back: MapLayers = serde_json::from_value(v["layers"].clone()).unwrap();
        assert_eq!(back, layers);
    }

    #[test]
    fn the_photograph_window_covers_the_scene_and_travels_with_it() {
        use gor_core::imagery::{Imagery, ImageryMeta};
        use std::sync::Arc;
        let mut world = ridge_road();
        let centre = snap_centre(29_647_192, 17_976_818);
        let n = neighbourhood_for(&world, centre, SCENE_HALF_SIZE_MM, 5, &[]);
        let (west, south, east, north) = patch_rect(&n);
        // A 10 m photograph of 8 x 8 km around the scene; pixel colours encode (col, row).
        let b = gor_core::geom::RectMm {
            min: PointMm::new(centre.x_mm - 4_000_000, centre.y_mm - 4_000_000),
            max: PointMm::new(centre.x_mm + 4_000_000, centre.y_mm + 4_000_000),
        };
        let (w, h) = (800u32, 800u32);
        let mut rgb = Vec::new();
        for r in 0..h {
            for c in 0..w {
                rgb.extend_from_slice(&[(c % 256) as u8, (r % 256) as u8, 7]);
            }
        }
        world.imagery = Some(Arc::new(Imagery {
            bounds: b,
            width_px: w,
            height_px: h,
            rgb,
            meta: ImageryMeta {
                source: "test".into(),
                scene_id: "x".into(),
                acquired: "2025-08-17".into(),
                cloud_cover_pct: 1,
                gsd_mm: 10_000,
            },
        }));
        let win = imagery_for(&world, &n).unwrap();
        assert!(win.bounds.min.x_mm <= west && win.bounds.max.x_mm >= east);
        assert!(win.bounds.min.y_mm <= south && win.bounds.max.y_mm >= north);
        assert_eq!(win.rgb.len(), (win.width_px * win.height_px * 3) as usize);
        assert!(win.width_px < 330 && win.height_px < 330, "about 3 km at 10 m: {} x {}", win.width_px, win.height_px);
        // The first pixel of the window is the one at its north-west corner in the full image.
        let c0 = ((win.bounds.min.x_mm - b.min.x_mm) / 10_000) as u8;
        let r0 = ((b.max.y_mm - win.bounds.max.y_mm) / 10_000) as u8;
        assert_eq!(&win.rgb[..3], &[c0, r0, 7]);
        let extras = SceneExtras {
            layers: MapLayers::default(),
            imagery: Some(win.clone()),
            ground: Some(GroundLook { satellite: true, roads_over_photo: false }),
        };
        let text = scene_json(&n, &extras).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["imagery"]["width_px"], win.width_px);
        assert_eq!(v["ground"]["roads_over_photo"], false);
        assert!(v.get("layers").is_none());
    }

    #[test]
    fn a_photograph_finer_than_the_texture_is_averaged_down_and_sent_as_base64() {
        use gor_core::imagery::{Imagery, ImageryMeta};
        use std::sync::Arc;
        let mut world = ridge_road();
        let centre = snap_centre(29_647_192, 17_976_818);
        let n = neighbourhood_for(&world, centre, SCENE_HALF_SIZE_MM, 5, &[]);
        let (west, south, east, north) = patch_rect(&n);
        // A 10 m photograph of 8 x 8 km; columns alternate 0 and 200 so a 2 x 2 average is 100.
        let b = gor_core::geom::RectMm {
            min: PointMm::new(centre.x_mm - 4_000_000, centre.y_mm - 4_000_000),
            max: PointMm::new(centre.x_mm + 4_000_000, centre.y_mm + 4_000_000),
        };
        let (w, h) = (800u32, 800u32);
        let rgb: Vec<u8> = (0..w * h).flat_map(|i| if i % 2 == 0 { [0, 0, 50] } else { [200, 200, 50] }).collect();
        world.imagery = Some(Arc::new(Imagery {
            bounds: b,
            width_px: w,
            height_px: h,
            rgb,
            meta: ImageryMeta { source: "test".into(), scene_id: "x".into(), acquired: "2025-08-17".into(), cloud_cover_pct: 1, gsd_mm: 10_000 },
        }));
        let full = imagery_window(&world, &n, MAX_WINDOW_SIDE).unwrap();
        let half = imagery_window(&world, &n, full.width_px.max(full.height_px) as i64 / 2 + 1).unwrap();
        assert_eq!(half.width_px, full.width_px.div_ceil(2));
        assert_eq!(half.rgb.len(), (half.width_px * half.height_px * 3) as usize);
        assert_eq!(&half.rgb[..3], &[100, 100, 50], "a 2 x 2 average");
        // The same ground, twice the pixel size.
        assert!(half.bounds.min.x_mm <= west && half.bounds.max.x_mm >= east);
        assert!(half.bounds.min.y_mm <= south && half.bounds.max.y_mm >= north);
        assert_eq!(half.bounds.min, full.bounds.min);
        let px = |i: &ImageryWindow| (i.bounds.max.x_mm - i.bounds.min.x_mm) / i64::from(i.width_px);
        assert_eq!(px(&half), 2 * px(&full));
        // On the wire: one base64 string.
        let text = scene_json(&n, &SceneExtras { imagery: Some(half.clone()), ..SceneExtras::default() }).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["imagery"]["rgb"].as_str().unwrap(), encode_base64(&half.rgb));
        assert_eq!(encode_base64(b"Man"), "TWFu");
        assert_eq!(encode_base64(b"Ma"), "TWE=");
        assert_eq!(encode_base64(&[0, 1, 2, 253, 254, 255]), "AAEC/f7/");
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
