//! Conductors between consecutive towers.
//!
//! Towers of the same class (pylon or wooden pole) are taken in ID order, which for imported
//! lines is the order along the line; two neighbours closer than a span limit are joined by
//! sagging conductors (a parabola of short capsules). A fallen tower, or a tower with a fallen
//! neighbour, has no wire to that neighbour; a removed tower is simply not in the list. The wires
//! hang from the insulators of each tower, whose cross-arms are turned across the line by
//! [`EntityPlacement::arm_rot`] so that both ends of a span meet on the same side.
//!
//! Everything here is derived from the entity placements (ground height included), so a terrain
//! edit recomputes the end points and the scene re-seats the pieces in place; the number of pieces
//! depends only on the entities.

use crate::layout::{EntityPlacement, LocalGeom, RoutePiece, Um3};
use crate::models::{self, PYLON_MIN_UM};
use gor_core::entity::{EntityKind, EntityStatus};

/// Longest span between two pylons, micrometres.
const MAX_SPAN_PYLON_UM: i64 = 600_000_000;
/// Longest span between two distribution poles.
const MAX_SPAN_POLE_UM: i64 = 300_000_000;
/// Shorter pairs are not a span (two towers of one structure).
const MIN_SPAN_UM: i64 = 20_000_000;
const PYLON_WIRE_RADIUS_UM: i64 = 55_000;
const POLE_WIRE_RADIUS_UM: i64 = 40_000;

fn height_of(e: &EntityPlacement) -> Option<i64> {
    match (&e.kind, &e.geom) {
        (EntityKind::UtilityTower, LocalGeom::Cylinder { from, to, .. }) => {
            Some((to[0] - from[0]).abs().max((to[2] - from[2]).abs()))
        }
        _ => None,
    }
}

fn unit(dx: f64, dy: f64) -> (f64, f64) {
    let n = dx.hypot(dy);
    if n < 1e-9 { (0.0, 0.0) } else { (dx / n, dy / n) }
}

/// Segments of one conductor: fewer when it is far from the middle of the scene.
fn segments(span_um: i64, mid: Um3) -> i64 {
    let (x, y) = (i128::from(mid[0]), i128::from(mid[1]));
    let far = x * x + y * y > i128::from(models::DETAIL_RADIUS_UM).pow(2);
    if far {
        4
    } else if span_um <= 200_000_000 {
        6
    } else {
        8
    }
}

/// Turns the cross-arms across their lines and returns the conductor pieces.
pub(crate) fn power_lines(entities: &mut [EntityPlacement]) -> Vec<RoutePiece> {
    let mut wires = Vec::new();
    for pylons in [true, false] {
        let idx: Vec<usize> = entities
            .iter()
            .enumerate()
            .filter(|(_, e)| height_of(e).is_some_and(|h| (h >= PYLON_MIN_UM) == pylons))
            .map(|(i, _)| i)
            .collect();
        let limit = if pylons { MAX_SPAN_PYLON_UM } else { MAX_SPAN_POLE_UM };
        let pos: Vec<Um3> = entities.iter().map(|e| e.body_pos_um).collect();
        let dist = |a: usize, b: usize| -> f64 {
            ((pos[b][0] - pos[a][0]) as f64).hypot((pos[b][1] - pos[a][1]) as f64)
        };
        let links: Vec<(usize, usize)> = idx
            .windows(2)
            .filter(|w| {
                let d = dist(w[0], w[1]);
                d >= MIN_SPAN_UM as f64 && d <= limit as f64
            })
            .map(|w| (w[0], w[1]))
            .collect();

        // The direction of the line at each tower: the sum of the unit vectors of its links.
        let mut dir = vec![(0.0f64, 0.0f64); entities.len()];
        for &(a, b) in &links {
            let (pa, pb) = (entities[a].body_pos_um, entities[b].body_pos_um);
            let (ux, uy) = unit((pb[0] - pa[0]) as f64, (pb[1] - pa[1]) as f64);
            for t in [a, b] {
                dir[t].0 += ux;
                dir[t].1 += uy;
            }
        }
        // Unit vector along the cross-arms in the scene frame (the line turned a quarter left).
        let mut axis = vec![(0.0f64, 0.0f64); entities.len()];
        for &i in &idx {
            let (dx, dy) = unit(dir[i].0, dir[i].1);
            if (dx, dy) == (0.0, 0.0) {
                continue;
            }
            axis[i] = (-dy, dx);
            if entities[i].status == EntityStatus::Standing {
                // Into the body frame: rotate by minus the yaw; then the pylon's local y must
                // point along it, i.e. turn the frame by (cos, sin) = (axis_y, -axis_x).
                let yaw = (f64::from(entities[i].yaw_mdeg) / 1000.0).to_radians();
                let (s, c) = yaw.sin_cos();
                let (bx, by) = (axis[i].0 * c + axis[i].1 * s, -axis[i].0 * s + axis[i].1 * c);
                entities[i].arm_rot = [(by * 1e6).round() as i64, (-bx * 1e6).round() as i64];
            }
        }

        for &(a, b) in &links {
            let (ea, eb) = (&entities[a], &entities[b]);
            if ea.status != EntityStatus::Standing || eb.status != EntityStatus::Standing {
                continue;
            }
            let (ha, hb) = (height_of(ea).unwrap_or(0), height_of(eb).unwrap_or(0));
            let (ca, cb) = (models::conductor_points(ha), models::conductor_points(hb));
            let span = dist(a, b) as i64;
            let radius = if pylons { PYLON_WIRE_RADIUS_UM } else { POLE_WIRE_RADIUS_UM };
            let mid = [
                (ea.body_pos_um[0] + eb.body_pos_um[0]) / 2,
                (ea.body_pos_um[1] + eb.body_pos_um[1]) / 2,
                0,
            ];
            let n = segments(span, mid);
            let sag = (span * if pylons { 18 } else { 10 } / 1000).min(14_000_000);
            for (c, (&(ya, za), &(yb, zb))) in ca.iter().zip(&cb).enumerate() {
                let end = |e: &EntityPlacement, ax: (f64, f64), y: i64, z: i64| -> Um3 {
                    [
                        e.body_pos_um[0] + (ax.0 * y as f64).round() as i64,
                        e.body_pos_um[1] + (ax.1 * y as f64).round() as i64,
                        e.body_pos_um[2] + z,
                    ]
                };
                let (pa, pb) = (end(ea, axis[a], ya, za), end(eb, axis[b], yb, zb));
                let node = |k: i64| -> Um3 {
                    let lerp = |u: i64, v: i64| u + (v - u) * k / n;
                    let drop = sag * 4 * k * (n - k) / (n * n);
                    [lerp(pa[0], pb[0]), lerp(pa[1], pb[1]), lerp(pa[2], pb[2]) - drop]
                };
                for k in 0..n {
                    wires.push(RoutePiece {
                        name: format!("wire:{}:{}:{c}:{k}", ea.id, eb.id),
                        from: node(k),
                        to: node(k + 1),
                        radius_um: radius,
                        closed: false,
                    });
                }
            }
        }
    }
    wires
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::NO_ROT;

    fn tower(id: &str, x_m: i64, status: EntityStatus, h_m: i64) -> EntityPlacement {
        let from = if status == EntityStatus::Fallen { [0, 0, 400_000] } else { [0, 0, 0] };
        let to = if status == EntityStatus::Fallen {
            [h_m * 1_000_000, 0, 400_000]
        } else {
            [0, 0, h_m * 1_000_000]
        };
        EntityPlacement {
            id: id.into(),
            body_pos_um: [x_m * 1_000_000, 0, 100_000_000],
            yaw_mdeg: 0,
            solid: true,
            geom: LocalGeom::Cylinder { from, to, radius: 400_000 },
            rgba: "0.78 0.20 0.18 1",
            kind: EntityKind::UtilityTower,
            status,
            arm_rot: NO_ROT,
            photo_rgb: None,
        }
    }

    #[test]
    fn spans_join_consecutive_standing_towers_only() {
        let mut es = vec![
            tower("a", 0, EntityStatus::Standing, 30),
            tower("b", 150, EntityStatus::Standing, 30),
            tower("c", 300, EntityStatus::Standing, 30),
            tower("d", 1_200, EntityStatus::Standing, 30),
        ];
        let w = power_lines(&mut es);
        // Two spans of three conductors; the 900 m gap to "d" is too long.
        assert!(w.iter().all(|p| p.name.starts_with("wire:")));
        let spans = |w: &[RoutePiece]| {
            let mut s: Vec<String> =
                w.iter().map(|p| p.name.split(':').take(3).collect::<Vec<_>>().join(":")).collect();
            s.dedup();
            s
        };
        assert_eq!(spans(&w), ["wire:a:b", "wire:b:c"]);
        assert_eq!(w.len(), 2 * 3 * 6);
        // The conductors sag below the straight line and end on the insulators.
        let lowest = w.iter().map(|p| p.from[2].min(p.to[2])).min().unwrap();
        let highest = w.iter().map(|p| p.from[2].max(p.to[2])).max().unwrap();
        assert!(lowest < highest - 2_000_000, "{lowest} {highest}");
        // The arms were turned across the line (along y for a line along x).
        assert_eq!(es[1].arm_rot, [1_000_000, 0]);

        // A fallen middle tower breaks both spans; a removed one bridges them.
        let mut fallen = es.clone();
        fallen[1] = tower("b", 150, EntityStatus::Fallen, 30);
        assert!(power_lines(&mut fallen).is_empty());
        let mut gone = vec![es[0].clone(), es[2].clone()];
        assert_eq!(power_lines(&mut gone).len(), 3 * 8);
        // Poles carry one conductor, and are not joined to pylons.
        let mut mixed = vec![
            tower("a", 0, EntityStatus::Standing, 30),
            tower("b", 100, EntityStatus::Standing, 9),
            tower("c", 200, EntityStatus::Standing, 9),
        ];
        let w = power_lines(&mut mixed);
        assert_eq!(w.len(), 6);
        assert!(w.iter().all(|p| p.name.starts_with("wire:b:c:0:")));
    }
}
