//! Decorative geometry that dresses an entity's one collision geom: lattice pylons, pitched
//! roofs, rubble. Every geom made here has `contype=0 conaffinity=0` (no collision, so contact
//! and `collider_entity_ids` see exactly what they saw before) and lives in the entity's own body,
//! so it moves with it and a terrain edit re-seats it together with the body.
//!
//! All lengths are integer micrometres and every ratio is a fixed integer fraction, so the text is
//! a pure function of the input, like the rest of the MJCF.

use crate::layout::{EntityPlacement, LocalGeom, Um3};
use crate::mjcf::{fmt_fixed, m};
use gor_core::entity::{EntityKind, EntityStatus};

const DECOR: &str = "contype=\"0\" conaffinity=\"0\" group=\"1\"";

fn mm(num: i64, den: i64, v: i64) -> i64 {
    // v * num / den, rounded to nearest (v >= 0 or not: round half away from zero is not needed).
    (v * num + den / 2).div_euclid(den)
}

fn p3(p: Um3) -> String {
    format!("{} {} {}", m(p[0]), m(p[1]), m(p[2]))
}

/// Whether the entity's own geom should be drawn at all. A tower's collision cylinder is a thin
/// stick in the middle of the lattice, so it is drawn fully transparent.
pub(crate) fn hides_collision_geom(e: &EntityPlacement) -> bool {
    matches!(e.kind, EntityKind::UtilityTower)
}

/// The extra geoms of one entity, one line each (without indentation).
pub(crate) fn decor(e: &EntityPlacement) -> Vec<String> {
    match (e.kind, &e.geom) {
        (EntityKind::UtilityTower, LocalGeom::Cylinder { from, to, radius }) => {
            let len = (to[0] - from[0]).abs().max((to[2] - from[2]).abs());
            pylon(len, *radius, e.status == EntityStatus::Fallen)
        }
        (EntityKind::Building, LocalGeom::Box { centre, half }) => {
            let damaged = e.status == EntityStatus::Damaged;
            let roof = if damaged {
                "0.36 0.27 0.24 1"
            } else {
                "0.62 0.27 0.20 1"
            };
            house(*centre, *half, roof, 25_000, 4663, 9063)
        }
        (EntityKind::Depot, LocalGeom::Box { centre, half }) => {
            let roof = if e.status == EntityStatus::Damaged {
                "0.30 0.33 0.36 1"
            } else {
                "0.42 0.46 0.50 1"
            };
            house(*centre, *half, roof, 10_000, 1763, 9848)
        }
        (EntityKind::Barrier, LocalGeom::Box { centre, half }) => barrier(*centre, *half),
        (EntityKind::Debris, LocalGeom::Ellipsoid { half }) => rubble(*half),
        _ => Vec::new(),
    }
}

fn boxg(pos: Um3, half: Um3, euler_mdeg: [i64; 3], rgba: &str) -> String {
    let euler = if euler_mdeg == [0, 0, 0] {
        String::new()
    } else {
        format!(
            " euler=\"{} {} {}\"",
            fmt_fixed(euler_mdeg[0], 3),
            fmt_fixed(euler_mdeg[1], 3),
            fmt_fixed(euler_mdeg[2], 3)
        )
    };
    format!(
        "<geom type=\"box\" pos=\"{}\" size=\"{}\"{euler} rgba=\"{rgba}\" {DECOR}/>",
        p3(pos),
        p3(half)
    )
}

fn capsule(a: Um3, b: Um3, radius: i64, rgba: &str) -> String {
    format!(
        "<geom type=\"capsule\" fromto=\"{} {}\" size=\"{}\" rgba=\"{rgba}\" {DECOR}/>",
        p3(a),
        p3(b),
        m(radius.max(20_000))
    )
}

/// A box building: a stone skirt below the walls (so the corners never float on a slope) and two
/// roof slabs meeting at a ridge over the longer axis. `tan`/`cos` are the slope's ratios in
/// ten-thousandths (tan 25 degrees = 0.4663).
fn house(centre: Um3, half: Um3, roof_rgba: &str, pitch_mdeg: i64, tan: i64, cos: i64) -> Vec<String> {
    let [cx, cy, _] = centre;
    let (hx, hy, hz) = (half[0], half[1], half[2]);
    let top = 2 * hz;
    let mut out = vec![boxg(
        [cx, cy, -1_000_000],
        [hx, hy, 1_000_000],
        [0, 0, 0],
        "0.42 0.40 0.37 1",
    )];
    let overhang = 400_000;
    let thick = 120_000;
    // Ridge along the longer side; `along` is the half-length of the ridge, `across` the half-span.
    let x_ridge = hx >= hy;
    let (along, across) = if x_ridge { (hx, hy) } else { (hy, hx) };
    let reach = across + overhang; // horizontal distance from the ridge to the eave
    let slab_half_across = mm(10_000, cos, reach) / 2;
    let mid = reach / 2;
    // Height of the slab's centre line at the middle of its run, lifted by half its thickness.
    let z_mid = top + mm(tan, 10_000, across - mid) + thick;
    for side in [-1i64, 1] {
        // Rotation about the ridge axis: the outer edge drops.
        let angle = -side * pitch_mdeg;
        let (pos, size, euler) = if x_ridge {
            (
                [cx, cy + side * mid, z_mid],
                [along + overhang, slab_half_across, thick],
                [angle, 0, 0],
            )
        } else {
            // Ridge along y: slabs on either side in x, rotated about y (positive angle lifts +x).
            (
                [cx + side * mid, cy, z_mid],
                [slab_half_across, along + overhang, thick],
                [0, side * pitch_mdeg, 0],
            )
        };
        out.push(boxg(pos, size, euler, roof_rgba));
    }
    out
}

/// A gate or barricade: two posts at the ends.
fn barrier(centre: Um3, half: Um3) -> Vec<String> {
    let [cx, cy, _] = centre;
    let (hx, hy, hz) = (half[0], half[1], half[2]);
    let (px, py) = if hx >= hy {
        (hx - 150_000, 0)
    } else {
        (0, hy - 150_000)
    };
    [-1i64, 1]
        .iter()
        .map(|s| {
            boxg(
                [cx + s * px, cy + s * py, hz + 300_000],
                [130_000, 130_000, hz + 300_000],
                [0, 0, 0],
                "0.25 0.25 0.27 1",
            )
        })
        .collect()
}

/// A heap: a few rough blocks half-buried in the dome. The dome's footprint radius is `half[0]`.
fn rubble(half: Um3) -> Vec<String> {
    // (x, y) as fractions of the radius in per-mille, size per-mille of the radius, yaw, tilt, colour.
    const PIECES: [(i64, i64, i64, i64, i64, &str); 7] = [
        (350, 120, 220, 25_000, 12_000, "0.35 0.33 0.31 1"),
        (-300, 260, 200, 62_000, -10_000, "0.55 0.30 0.18 1"),
        (-120, -380, 240, 110_000, 15_000, "0.40 0.38 0.34 1"),
        (420, -300, 170, 150_000, -14_000, "0.62 0.55 0.40 1"),
        (-480, -80, 190, 30_000, 8_000, "0.30 0.30 0.32 1"),
        (60, 40, 260, 80_000, 6_000, "0.50 0.44 0.36 1"),
        (130, 440, 160, 20_000, -9_000, "0.45 0.25 0.16 1"),
    ];
    let r = half[0];
    PIECES
        .iter()
        .map(|&(x, y, s, yaw, tilt, rgba)| {
            let size = mm(s, 1000, r);
            // Sit on the dome: its surface at (x, y) is h * sqrt(1 - (d/r)^2); stay well inside.
            let inside = (1_000_000i64 - (x * x + y * y)).max(0); // 1 - (d/r)^2 in ppm
            let z = mm(half[2], 1_000_000, isqrt(inside * 1_000_000));
            boxg(
                [mm(x, 1000, r), mm(y, 1000, r), z],
                [size, size * 7 / 10, size / 2],
                [tilt, tilt / 2, yaw],
                rgba,
            )
        })
        .collect()
}

fn isqrt(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    let mut x = (v as f64).sqrt() as i64;
    while x * x > v {
        x -= 1;
    }
    while (x + 1) * (x + 1) <= v {
        x += 1;
    }
    x
}

/// A steel lattice pylon of height `h` (micrometres): four tapered legs, a belt, one diagonal on
/// two faces, two cross-arms along local y with an insulator string at each end, and a peak wire.
/// Fallen, it is the same frame laid on its side along local +x.
fn pylon(h: i64, radius: i64, fallen: bool) -> Vec<String> {
    let steel = if fallen {
        "0.55 0.40 0.30 1"
    } else {
        "0.44 0.46 0.50 1"
    };
    let glass = "0.55 0.72 0.60 1";
    let leg_r = (h / 100).max(80_000).max(radius / 2);
    let brace_r = (leg_r * 6 / 10).max(40_000);
    let base = mm(14, 100, h); // half-width of the footprint at the ground
    let top_w = mm(30, 1000, h); // half-width at the neck
    let z_neck = mm(78, 100, h);
    let z_top = mm(96, 100, h);
    let arm_low = (mm(72, 100, h), mm(24, 100, h));
    let arm_high = (mm(86, 100, h), mm(17, 100, h));
    let ins = mm(7, 100, h);
    // Standing frame -> body frame.
    let at = |x: i64, y: i64, z: i64| -> Um3 {
        if fallen {
            [z, y, x + base]
        } else {
            [x, y, z]
        }
    };
    let mut out = Vec::new();
    let w_at = |z: i64| base + (top_w - base) * z / z_neck;
    // Legs.
    for (sx, sy) in [(-1i64, -1i64), (1, -1), (1, 1), (-1, 1)] {
        out.push(capsule(
            at(sx * base, sy * base, 0),
            at(sx * top_w, sy * top_w, z_neck),
            leg_r,
            steel,
        ));
    }
    // Neck above the legs.
    out.push(capsule(at(0, 0, z_neck), at(0, 0, z_top), leg_r, steel));
    // Belt at 40 % of the neck height and a diagonal brace, on two opposite faces.
    let zb = z_neck * 4 / 10;
    let wb = w_at(zb);
    // Two opposite faces only: every geom costs a draw call, and a pylon is seen from afar.
    for ((x0, y0), (x1, y1)) in [((-wb, -wb), (wb, -wb)), ((wb, wb), (-wb, wb))] {
        out.push(capsule(at(x0, y0, zb), at(x1, y1, zb), brace_r, steel));
    }
    for ((x0, y0), (x1, y1)) in [((-base, -base), (wb, -wb)), ((base, base), (-wb, wb))] {
        out.push(capsule(at(x0, y0, 0), at(x1, y1, zb), brace_r, steel));
    }
    // Cross-arms and insulators.
    for (z, half_len) in [arm_low, arm_high] {
        out.push(capsule(at(0, -half_len, z), at(0, half_len, z), brace_r * 18 / 10, steel));
        for y in [-half_len, half_len] {
            out.push(capsule(at(0, y, z), at(0, y, z - ins), brace_r, glass));
        }
    }
    // Peak (earth) wire holder.
    out.push(capsule(
        at(0, 0, z_top),
        at(0, 0, h),
        brace_r,
        steel,
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pylon_is_decor_only_and_deterministic() {
        let a = pylon(30_000_000, 400_000, false);
        assert_eq!(a, pylon(30_000_000, 400_000, false));
        assert!(a.len() >= 14 && a.iter().all(|l| l.contains("contype=\"0\"")));
        let fallen = pylon(30_000_000, 400_000, true);
        assert_eq!(fallen.len(), a.len());
        assert_ne!(fallen, a);
    }

    #[test]
    fn isqrt_is_exact() {
        for v in [0, 1, 2, 3, 4, 99, 100, 1_000_000_000_000] {
            let r = isqrt(v);
            assert!(r * r <= v && (r + 1) * (r + 1) > v);
        }
    }
}
