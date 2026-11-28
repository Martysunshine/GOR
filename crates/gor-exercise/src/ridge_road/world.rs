//! The authored content of Ridge Road: route record, stops, objects,
//! landmarks and the Valley Yard air path.

use gor_core::entity::{Entity, EntityKind, Shape};
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::{AirPathId, EntityId, LandmarkId, RouteId, SegmentId, StopId};
use gor_core::route::{Route, RouteData, RouteSegment};
use gor_core::terrain::Terrain;
use gor_core::world::{AirPathData, Landmark, Stop, Waypoint};
use std::f64::consts::PI;

use super::field::YardLandmarks;
use super::rng::{SplitMix64, hypot};
use super::route::{Built, ROUTE_KM};
use super::{
    LOW_FORD, MAST_HILL_SUMMIT, ROUTE_ID, VALLEY_YARD_AIR_PATH, VALLEY_YARD_STOP, VY_BARRIER, VY_DEPOT, VY_TOWER,
    VY_VACANT_HOUSE, YARD_GATE,
};

/// `(id, name, chainage in km as micrometres, dwell ticks)`; ascending chainage.
const STOPS: [(&str, &str, i64, u32); 8] = [
    ("west-depot", "West Depot", 3_200_000_000, 4),
    ("pine-cut", "Pine Cut", 12_000_000_000, 3),
    ("river-bridge", "River Bridge", 24_600_000_000, 5),
    ("mast-hill", "Mast Hill Turn", 36_000_000_000, 3),
    (VALLEY_YARD_STOP, "Valley Yard", 41_500_000_000, 6),
    ("ridge-pumping", "Ridge Pumping Station", 46_800_000_000, 8),
    ("millbrook", "Millbrook", 61_000_000_000, 5),
    ("east-terminal", "East Terminal", 78_500_000_000, 6),
];

/// Chainage of the Valley Yard stop, micrometres.
pub(crate) const YARD_UM: i64 = 41_500_000_000;

pub(crate) fn route_data(built: Built) -> RouteData {
    let segments = (0..ROUTE_KM)
        .map(|k| RouteSegment {
            id: SegmentId::new(format!("seg-{k:03}")).expect("valid segment id"),
            first_vertex: built.km_vertices[k] as u32,
            last_vertex: built.km_vertices[k + 1] as u32,
        })
        .collect();
    RouteData {
        id: RouteId::new(ROUTE_ID).expect("valid route id"),
        name: "Ridge Road".into(),
        vertices: built.vertices,
        segments,
    }
}

pub(crate) fn stops() -> Vec<Stop> {
    STOPS
        .iter()
        .map(|&(id, name, chainage_um, dwell_ticks)| Stop {
            id: StopId::new(id).expect("valid stop id"),
            name: name.into(),
            route_id: RouteId::new(ROUTE_ID).expect("valid route id"),
            chainage_um,
            dwell_ticks,
        })
        .collect()
}

/// A point `along_m` ahead of, and `side_m` to the left of, the road at `chain_um`.
fn offset(route: &Route, chain_um: i64, along_m: f64, side_m: f64) -> PointMm {
    let p = route.point_at(chain_um);
    let (dx, dy) = route.direction_at(chain_um);
    let len = hypot(dx as f64, dy as f64);
    let (ux, uy) = (dx as f64 / len, dy as f64 / len);
    let mm = |v: f64| libm::round(v * 1_000.0) as i64;
    PointMm::new(p.x_mm + mm(along_m * ux - side_m * uy), p.y_mm + mm(along_m * uy + side_m * ux))
}

/// Heading of the road at `chain_um` in millidegrees `0..360_000`, plus `extra_mdeg`.
fn yaw(route: &Route, chain_um: i64, extra_mdeg: i64) -> i32 {
    let (dx, dy) = route.direction_at(chain_um);
    let deg = libm::atan2(dy as f64, dx as f64) * 180.0 / PI;
    (libm::round(deg * 1_000.0) as i64 + extra_mdeg).rem_euclid(360_000) as i32
}

fn entity(id: &str, kind: EntityKind, name: &str, pos: PointMm, yaw_mdeg: i32, shape: Shape) -> Entity {
    Entity {
        id: EntityId::new(id).expect("valid entity id"),
        kind,
        name: name.into(),
        pos,
        yaw_mdeg,
        shape,
        status: kind.default_status(),
    }
}

fn depot_shape() -> Shape {
    Shape::Box { length_mm: 28_000, width_mm: 16_000, height_mm: 7_000 }
}

fn mast_shape() -> Shape {
    Shape::Mast { height_mm: 30_000, radius_mm: 400 }
}

/// Every baseline object. All are at least 20 m from the road centreline.
pub(crate) fn entities(route: &Route) -> Vec<Entity> {
    let mut out = Vec::new();

    // Valley Yard. The road runs north here: "left" is west. The chunk
    // boundary lies 48 m east of the gate, so the tower (east, 26 m) is in one
    // chunk and the house (east, 72 m) in the next.
    let y = YARD_UM;
    out.push(entity(
        VY_TOWER,
        EntityKind::UtilityTower,
        "Valley Yard tower",
        offset(route, y, 10.0, -26.0),
        yaw(route, y, 0),
        mast_shape(),
    ));
    out.push(entity(
        VY_VACANT_HOUSE,
        EntityKind::Building,
        "Vacant house",
        offset(route, y, -20.0, -72.0),
        yaw(route, y, 0),
        Shape::Box { length_mm: 10_000, width_mm: 8_000, height_mm: 6_000 },
    ));
    out.push(entity(
        VY_DEPOT,
        EntityKind::Depot,
        "Valley Yard depot",
        offset(route, y, 30.0, 62.0),
        yaw(route, y, 0),
        Shape::Box { length_mm: 26_000, width_mm: 15_000, height_mm: 7_000 },
    ));
    out.push(entity(
        VY_BARRIER,
        EntityKind::Barrier,
        "Yard gate barrier",
        offset(route, y, -35.0, 18.0),
        yaw(route, y, 90_000),
        Shape::Box { length_mm: 6_000, width_mm: 300, height_mm: 1_200 },
    ));

    // Power line along 30-50 km: a tower every 400 m, 45 m left of the road.
    for k in 0..=50i64 {
        let chain = 30_000_000_000 + k * 400_000_000;
        out.push(entity(
            &format!("pl-tower-{:03}", k + 1),
            EntityKind::UtilityTower,
            &format!("Power line tower {:03}", k + 1),
            offset(route, chain, 0.0, 45.0),
            yaw(route, chain, 0),
            mast_shape(),
        ));
    }

    // Millbrook: 25 buildings in a loose built-up strip along 59.2-63.8 km.
    let mut rng = SplitMix64::new(0x4D49_4C4C_4252_4F4B);
    for n in 0..25i64 {
        let chain = 59_200_000_000 + n * 190_000_000;
        let side = rng.range_f64(28.0, 62.0) * if n % 2 == 0 { 1.0 } else { -1.0 };
        let along = rng.range_f64(-25.0, 25.0);
        let dims = |rng: &mut SplitMix64, lo: f64, hi: f64| libm::round(rng.range_f64(lo, hi) * 10.0) as i64 * 100;
        let shape = Shape::Box {
            length_mm: dims(&mut rng, 9.0, 16.0),
            width_mm: dims(&mut rng, 7.0, 11.0),
            height_mm: dims(&mut rng, 5.0, 8.0),
        };
        out.push(entity(
            &format!("mb-bldg-{:02}", n + 1),
            EntityKind::Building,
            &format!("Millbrook building {:02}", n + 1),
            offset(route, chain, along, side),
            yaw(route, chain, 0),
            shape,
        ));
    }

    // West Depot and East Terminal.
    let site = |out: &mut Vec<Entity>, prefix: &str, name: &str, chain: i64, depot_side: f64| {
        out.push(entity(
            &format!("{prefix}-depot"),
            EntityKind::Depot,
            &format!("{name} depot"),
            offset(route, chain, 0.0, depot_side),
            yaw(route, chain, 0),
            depot_shape(),
        ));
        for (n, (along, side)) in [(-180.0, 40.0), (250.0, -44.0)].into_iter().enumerate() {
            out.push(entity(
                &format!("{prefix}-bldg-{:02}", n + 1),
                EntityKind::Building,
                &format!("{name} building {}", n + 1),
                offset(route, chain, along, side),
                yaw(route, chain, 0),
                Shape::Box { length_mm: 12_000, width_mm: 9_000, height_mm: 6_000 },
            ));
        }
    };
    site(&mut out, "wd", "West Depot", 3_200_000_000, 48.0);
    site(&mut out, "et", "East Terminal", 78_500_000_000, -50.0);
    debug_assert!(out.iter().all(|e| e.validate().is_ok()));
    out
}

pub(crate) fn landmarks(yard: &YardLandmarks) -> Vec<Landmark> {
    vec![
        Landmark {
            id: LandmarkId::new(MAST_HILL_SUMMIT).expect("valid landmark id"),
            name: "Mast Hill summit".into(),
            sample: yard.summit,
        },
        Landmark {
            id: LandmarkId::new(LOW_FORD).expect("valid landmark id"),
            name: "Low Ford".into(),
            sample: yard.ford,
        },
        Landmark {
            id: LandmarkId::new(YARD_GATE).expect("valid landmark id"),
            name: "Valley Yard gate".into(),
            sample: yard.gate,
        },
    ]
}

/// Required clearance used while planning the loop. The contract is 40 m; the
/// extra margin covers the gap between the planner's sampling and a test's.
const CLEARANCE_MM: i64 = 52_000;
const PLAN_STEP_M: f64 = 6.0;

fn ceil_to_metre(mm: i64) -> i64 {
    (mm + 999).div_euclid(1_000) * 1_000
}

/// The Valley Yard inspection loop: a regular hexagon through the stop and
/// Mast Hill summit (so about 3.4 km round), flown at absolute heights that
/// clear the terrain along every leg.
pub(crate) fn air_path(route: &Route, terrain: &Terrain, summit: PointMm) -> AirPathData {
    let stop = route.point_at(YARD_UM);
    let centre = ((stop.x_mm + summit.x_mm) as f64 / 2.0, (stop.y_mm + summit.y_mm) as f64 / 2.0);
    let radial = (stop.x_mm as f64 - centre.0, stop.y_mm as f64 - centre.1);
    let xy: Vec<PointMm> = (0..6)
        .map(|k| {
            let a = k as f64 * PI / 3.0;
            let (c, s) = (libm::cos(a), libm::sin(a));
            PointMm::new(
                libm::round(centre.0 + radial.0 * c - radial.1 * s) as i64,
                libm::round(centre.1 + radial.0 * s + radial.1 * c) as i64,
            )
        })
        .collect();
    let ground = |x: f64, y: f64| {
        terrain
            .height_mm_at(PointMm::new(libm::round(x) as i64, libm::round(y) as i64))
            .expect("the loop lies on generated terrain")
    };
    let mut z: Vec<i64> = xy.iter().map(|p| ceil_to_metre(ground(p.x_mm as f64, p.y_mm as f64) + 60_000)).collect();
    for _ in 0..500 {
        let mut changed = false;
        for a in 0..xy.len() {
            let b = (a + 1) % xy.len();
            let (pa, pb) = (xy[a], xy[b]);
            let len_m = hypot((pb.x_mm - pa.x_mm) as f64, (pb.y_mm - pa.y_mm) as f64) / 1_000.0;
            let steps = libm::ceil(len_m / PLAN_STEP_M) as i64;
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let x = pa.x_mm as f64 + (pb.x_mm - pa.x_mm) as f64 * t;
                let y = pa.y_mm as f64 + (pb.y_mm - pa.y_mm) as f64 * t;
                let leg_z = z[a] as f64 + (z[b] - z[a]) as f64 * t;
                let need = (ground(x, y) + CLEARANCE_MM) as f64;
                if leg_z < need {
                    let lift = ceil_to_metre(libm::ceil(need - leg_z) as i64);
                    z[a] += lift;
                    z[b] += lift;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let waypoints = xy
        .iter()
        .zip(&z)
        .enumerate()
        .map(|(k, (p, &z_mm))| Waypoint {
            pos: PosMm::new(p.x_mm, p.y_mm, z_mm),
            stop_id: (k == 0).then(|| StopId::new(VALLEY_YARD_STOP).expect("valid stop id")),
            dwell_ticks: if k == 0 { 3 } else { 0 },
        })
        .collect();
    AirPathData {
        id: AirPathId::new(VALLEY_YARD_AIR_PATH).expect("valid air path id"),
        name: "Valley Yard inspection loop".into(),
        waypoints,
        closed: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KM_UM: i64 = 1_000_000_000;

    #[test]
    fn stops_are_ascending_and_inside_the_route() {
        let mut last = 0;
        for (_, _, c, dwell) in STOPS {
            assert!(c > last && c < ROUTE_KM as i64 * KM_UM);
            assert!((3..=8).contains(&dwell));
            last = c;
        }
    }

    #[test]
    fn rounding_up_to_a_whole_metre() {
        assert_eq!(ceil_to_metre(1), 1_000);
        assert_eq!(ceil_to_metre(1_000), 1_000);
        assert_eq!(ceil_to_metre(-1_500), -1_000);
    }
}
