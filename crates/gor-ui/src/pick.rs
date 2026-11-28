//! 2D picking: which object is under a screen position.
//!
//! ## Priority
//!
//! Classes are tried in this order; the first class with a hit wins:
//!
//! 1. **vehicles** (from the snapshot) — within `radius_pt` of the vehicle position;
//! 2. **landmarks** — within `radius_pt` of the landmark's sample;
//! 3. **stops** — within `radius_pt` of the stop's point on its route;
//! 4. **entities** — by their **exact footprint** (`Shape::local_footprint_mm`
//!    for the current status, rotated by yaw): inside it, or within
//!    `radius_pt` of its outline. A fallen tower is picked along its toppled
//!    strip, not around its base;
//! 5. **route segments** — within `radius_pt` of the segment's polyline.
//!
//! Inside a class the nearest hit wins; equal distances resolve to the
//! smaller ID (bytewise, the engine's tie-break order). Hidden layers are not
//! pickable. Distances are computed in exercise metres from the camera, so
//! the result depends only on the world, the snapshot and the view.

use crate::view::ViewState;
use egui::{Pos2, Rect};
use gor_core::entity::Entity;
use gor_core::snapshot::{Selection, WorldSnapshot};
use gor_core::world::World;

/// Default pick radius in screen points.
pub const DEFAULT_PICK_RADIUS_PT: f32 = 8.0;

fn mm(v: i64) -> f64 {
    v as f64 / 1_000.0
}

/// Corners of an entity's footprint in exercise metres, after yaw
/// (counter-clockwise from east), in counter-clockwise order.
pub fn entity_footprint_m(e: &Entity) -> [[f64; 2]; 4] {
    let (x0, y0, x1, y1) = e.shape.local_footprint_mm(e.status);
    let yaw = f64::from(e.yaw_mdeg) / 1_000.0 * std::f64::consts::PI / 180.0;
    let (s, c) = yaw.sin_cos();
    let (ox, oy) = (mm(e.pos.x_mm), mm(e.pos.y_mm));
    let corner = |lx: i64, ly: i64| {
        let (lx, ly) = (mm(lx), mm(ly));
        [ox + lx * c - ly * s, oy + lx * s + ly * c]
    };
    [corner(x0, y0), corner(x1, y0), corner(x1, y1), corner(x0, y1)]
}

/// Distance in metres from `p` to an entity's footprint (0 inside it).
pub fn distance_to_footprint_m(e: &Entity, p: [f64; 2]) -> f64 {
    let (x0, y0, x1, y1) = e.shape.local_footprint_mm(e.status);
    let yaw = f64::from(e.yaw_mdeg) / 1_000.0 * std::f64::consts::PI / 180.0;
    let (s, c) = yaw.sin_cos();
    let (dx, dy) = (p[0] - mm(e.pos.x_mm), p[1] - mm(e.pos.y_mm));
    // Into the entity's own frame (rotate by -yaw).
    let (lx, ly) = (dx * c + dy * s, -dx * s + dy * c);
    let ex = (mm(x0) - lx).max(0.0).max(lx - mm(x1));
    let ey = (mm(y0) - ly).max(0.0).max(ly - mm(y1));
    ex.hypot(ey)
}

/// Distance in metres from `p` to the segment `a..b`.
pub fn distance_to_segment_m(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
    let (apx, apy) = (p[0] - a[0], p[1] - a[1]);
    let len2 = abx * abx + aby * aby;
    let t = if len2 > 0.0 { ((apx * abx + apy * aby) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let (cx, cy) = (a[0] + abx * t, a[1] + aby * t);
    (p[0] - cx).hypot(p[1] - cy)
}

/// The nearest candidate within `limit`, ties by key.
fn nearest<K: Ord>(cands: impl Iterator<Item = (f64, K)>, limit: f64) -> Option<K> {
    cands
        .filter(|(d, _)| d.is_finite() && *d <= limit)
        .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map(|(_, k)| k)
}

/// What is under `screen_pos` on a canvas drawn in `screen_rect` with `view`'s camera.
/// See the module documentation for the priority order.
pub fn pick_2d(
    world: &World,
    snapshot: &WorldSnapshot,
    view: &ViewState,
    screen_rect: Rect,
    screen_pos: Pos2,
    radius_pt: f32,
) -> Option<Selection> {
    let p = view.camera.to_world(screen_rect, screen_pos);
    let limit = f64::from(radius_pt.max(0.0)) * view.camera.m_per_pt;
    let dist = |x: f64, y: f64| (x - p[0]).hypot(y - p[1]);
    let layers = &view.layers;

    if layers.vehicles {
        let hit = nearest(snapshot.vehicles.iter().map(|v| (dist(mm(v.pos.x_mm), mm(v.pos.y_mm)), &v.id)), limit);
        if let Some(id) = hit {
            return Some(Selection::Vehicle(id.clone()));
        }
    }
    if layers.landmarks {
        let cands = world.landmarks.values().map(|l| {
            let pos = world.terrain.spec().sample_pos(l.sample);
            (dist(mm(pos.x_mm), mm(pos.y_mm)), &l.id)
        });
        if let Some(id) = nearest(cands, limit) {
            return Some(Selection::Landmark(id.clone()));
        }
    }
    if layers.stops {
        let cands = world.stops.values().filter_map(|s| {
            let pt = world.routes.get(&s.route_id)?.point_at(s.chainage_um);
            Some((dist(mm(pt.x_mm), mm(pt.y_mm)), &s.id))
        });
        if let Some(id) = nearest(cands, limit) {
            return Some(Selection::Stop(id.clone()));
        }
    }
    if layers.entities {
        let cands = world.entities.values().filter_map(|e| {
            // Cheap reject with the bounding circle first.
            let r = mm(e.bounding_radius_mm());
            if dist(mm(e.pos.x_mm), mm(e.pos.y_mm)) > r + limit {
                return None;
            }
            Some((distance_to_footprint_m(e, p), &e.id))
        });
        if let Some(id) = nearest(cands, limit) {
            return Some(Selection::Entity(id.clone()));
        }
    }
    if layers.route {
        let cands = world.routes.values().flat_map(|route| {
            let v = route.vertices();
            route.segments().iter().map(move |seg| {
                let d = (seg.first_vertex as usize..seg.last_vertex as usize)
                    .map(|e| {
                        let a = [mm(v[e].x_mm), mm(v[e].y_mm)];
                        let b = [mm(v[e + 1].x_mm), mm(v[e + 1].y_mm)];
                        distance_to_segment_m(p, a, b)
                    })
                    .fold(f64::INFINITY, f64::min);
                (d, &seg.id)
            })
        });
        if let Some(id) = nearest(cands, limit) {
            return Some(Selection::Segment(id.clone()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture_snapshot, fixture_world};
    use crate::view::{Camera2d, viewport_of_size};
    use gor_core::entity::{EntityKind, EntityStatus, Shape};
    use gor_core::geom::PointMm;
    use gor_core::ids::{EntityId, LandmarkId, SegmentId, StopId, VehicleId};

    /// Camera centred on the 800 m fixture at 1 m per point.
    fn view() -> (ViewState, Rect) {
        let v = ViewState { camera: Camera2d::new([400.0, 400.0], 1.0), ..ViewState::default() };
        (v, viewport_of_size(800.0, 800.0))
    }

    fn at(v: &ViewState, r: Rect, x_m: f64, y_m: f64) -> Pos2 {
        v.camera.to_screen(r, x_m, y_m)
    }

    #[test]
    fn picks_the_drone_a_landmark_a_segment_and_nothing() {
        let w = fixture_world();
        let s = fixture_snapshot(&w);
        let (v, r) = view();
        let drone = s.vehicle(&VehicleId::new("drone-1").unwrap()).unwrap().pos;
        let pos = v.camera.mm_to_screen(r, drone.xy());
        assert_eq!(pick_2d(&w, &s, &v, r, pos, 8.0), Some(Selection::Vehicle(VehicleId::new("drone-1").unwrap())));
        // 3 points off the marker still picks it.
        assert_eq!(
            pick_2d(&w, &s, &v, r, pos + egui::vec2(3.0, -2.0), 8.0),
            Some(Selection::Vehicle(VehicleId::new("drone-1").unwrap()))
        );
        assert_eq!(
            pick_2d(&w, &s, &v, r, at(&v, r, 600.0, 600.0), 8.0),
            Some(Selection::Landmark(LandmarkId::new("mast-hill").unwrap()))
        );
        // On the road between the stop (350 m) and the next vertex (450 m).
        assert_eq!(
            pick_2d(&w, &s, &v, r, at(&v, r, 400.0, 153.0), 8.0),
            Some(Selection::Segment(SegmentId::new("seg-1").unwrap()))
        );
        assert_eq!(pick_2d(&w, &s, &v, r, at(&v, r, 650.0, 450.0), 8.0), None);
    }

    #[test]
    fn vehicles_beat_stops_which_beat_segments() {
        let w = fixture_world();
        let mut s = fixture_snapshot(&w);
        let (v, r) = view();
        let stop = w.stop_pos(&StopId::new("valley-yard").unwrap()).unwrap();
        let here = v.camera.mm_to_screen(r, stop.xy());
        assert_eq!(pick_2d(&w, &s, &v, r, here, 8.0), Some(Selection::Stop(StopId::new("valley-yard").unwrap())));
        s.vehicles[1].pos = stop; // the rover parks on the stop
        assert_eq!(pick_2d(&w, &s, &v, r, here, 8.0), Some(Selection::Vehicle(VehicleId::new("rover-1").unwrap())));
        // Hidden vehicles are not pickable: the stop is found again.
        let mut hidden = v.clone();
        hidden.layers.vehicles = false;
        assert_eq!(pick_2d(&w, &s, &hidden, r, here, 8.0), Some(Selection::Stop(StopId::new("valley-yard").unwrap())));
    }

    #[test]
    fn landmarks_beat_entities_and_equal_distances_go_to_the_smaller_id() {
        let mut w = fixture_world();
        let mut s = fixture_snapshot(&w);
        let (v, r) = view();
        w.entities.insert(
            EntityId::new("hut").unwrap(),
            Entity {
                id: EntityId::new("hut").unwrap(),
                kind: EntityKind::Building,
                name: String::new(),
                pos: PointMm::from_m(600, 600),
                yaw_mdeg: 0,
                shape: Shape::Box { length_mm: 10_000, width_mm: 10_000, height_mm: 3_000 },
                status: EntityStatus::Intact,
            },
        );
        let hill = at(&v, r, 600.0, 600.0);
        assert_eq!(pick_2d(&w, &s, &v, r, hill, 8.0), Some(Selection::Landmark(LandmarkId::new("mast-hill").unwrap())));
        // Two vehicles on the same spot: bytewise-smaller ID wins.
        let mut twin = s.vehicles[0].clone();
        twin.id = VehicleId::new("drone-0").unwrap();
        s.vehicles.insert(0, twin);
        let drone = v.camera.mm_to_screen(r, s.vehicles[1].pos.xy());
        assert_eq!(pick_2d(&w, &s, &v, r, drone, 8.0), Some(Selection::Vehicle(VehicleId::new("drone-0").unwrap())));
    }

    #[test]
    fn entities_are_picked_by_their_exact_footprint() {
        let w = fixture_world();
        let s = fixture_snapshot(&w);
        let (v, r) = view();
        // The fallen tower lies 30 m north of its base (yaw 90°).
        let fallen = Some(Selection::Entity(EntityId::new("tower-2").unwrap()));
        assert_eq!(pick_2d(&w, &s, &v, r, at(&v, r, 500.0, 475.0), 2.0), fallen);
        // 20 m east of the base is inside the bounding circle but not on the strip.
        assert_eq!(pick_2d(&w, &s, &v, r, at(&v, r, 520.0, 450.0), 2.0), None);
        // The rotated building: its centre and a point just inside a corner.
        let house = Some(Selection::Entity(EntityId::new("building-1").unwrap()));
        assert_eq!(pick_2d(&w, &s, &v, r, at(&v, r, 200.0, 300.0), 1.0), house);
        let e = &w.entities[&EntityId::new("building-1").unwrap()];
        let c = entity_footprint_m(e)[2];
        let inside = [200.0 + (c[0] - 200.0) * 0.95, 300.0 + (c[1] - 300.0) * 0.95];
        assert_eq!(distance_to_footprint_m(e, inside), 0.0);
        assert!(distance_to_footprint_m(e, [200.0 + (c[0] - 200.0) * 1.2, 300.0 + (c[1] - 300.0) * 1.2]) > 0.5);
    }
}
