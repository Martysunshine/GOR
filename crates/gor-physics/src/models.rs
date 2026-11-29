//! Decorative geometry that dresses an entity's one collision geom: lattice pylons, wooden poles,
//! houses with pitched roofs, rubble. Every geom made here has `contype=0 conaffinity=0` (no
//! collision, so contact and `collider_entity_ids` see exactly what they saw before) and lives in
//! the entity's own body, so it moves with it and a terrain edit re-seats it together with the body.
//!
//! All lengths are integer micrometres and every ratio is a fixed integer fraction, so the text is
//! a pure function of the input, like the rest of the MJCF. The look of a building (wall and roof
//! colour, roof type, a storey's worth of extra height, a chimney) is a pure function of the
//! entity's ID, its footprint and its status: a stable hash, never randomness.

use crate::layout::{EntityPlacement, LocalGeom, Um3};
use crate::mjcf::{fmt_fixed, m};
use gor_core::entity::{EntityKind, EntityStatus};

const DECOR: &str = "contype=\"0\" conaffinity=\"0\" group=\"1\"";

/// Beyond this horizontal distance from the scene origin (the middle of the neighbourhood) the
/// small details (chimneys, skirts, extra insulators) are left out: a budget for the geom count.
pub(crate) const DETAIL_RADIUS_UM: i64 = 500_000_000;

/// Pylons are at least this tall; shorter masts are wooden distribution poles.
pub(crate) const PYLON_MIN_UM: i64 = 15_000_000;

fn mm(num: i64, den: i64, v: i64) -> i64 {
    // v * num / den, rounded to nearest (v >= 0 or not: round half away from zero is not needed).
    (v * num + den / 2).div_euclid(den)
}

fn p3(p: Um3) -> String {
    format!("{} {} {}", m(p[0]), m(p[1]), m(p[2]))
}

/// Whether a placement lies outside the detail radius.
pub(crate) fn is_far(e: &EntityPlacement) -> bool {
    let (x, y) = (i128::from(e.body_pos_um[0]), i128::from(e.body_pos_um[1]));
    x * x + y * y > i128::from(DETAIL_RADIUS_UM) * i128::from(DETAIL_RADIUS_UM)
}

/// A stable 64-bit hash of an ID (FNV-1a followed by a splitmix finaliser).
pub(crate) fn hash_id(id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

fn pick<T: Copy>(h: u64, shift: u32, items: &[T]) -> T {
    items[((h >> shift) % items.len() as u64) as usize]
}

// ---------------------------------------------------------------------------------------------
// Buildings
// ---------------------------------------------------------------------------------------------

/// Whitewash, beige, pale yellow, grey concrete, brick, light blue-grey stucco.
const WALLS: [&str; 6] = [
    "0.90 0.88 0.82 1",
    "0.82 0.72 0.55 1",
    "0.88 0.80 0.52 1",
    "0.62 0.62 0.60 1",
    "0.62 0.34 0.27 1",
    "0.62 0.74 0.78 1",
];
const WALLS_DAMAGED: [&str; 6] = [
    "0.66 0.64 0.58 1",
    "0.60 0.52 0.40 1",
    "0.64 0.58 0.38 1",
    "0.46 0.46 0.45 1",
    "0.46 0.27 0.22 1",
    "0.46 0.54 0.57 1",
];
/// Large blocks: mostly concrete and plaster.
const WALLS_LARGE: [&str; 5] = [
    "0.62 0.62 0.60 1",
    "0.70 0.70 0.68 1",
    "0.82 0.72 0.55 1",
    "0.62 0.34 0.27 1",
    "0.90 0.88 0.82 1",
];
const WALLS_LARGE_DAMAGED: [&str; 5] = [
    "0.46 0.46 0.45 1",
    "0.52 0.52 0.50 1",
    "0.60 0.52 0.40 1",
    "0.46 0.27 0.22 1",
    "0.66 0.64 0.58 1",
];
/// Sheds: grey-blue and sand sheet metal.
const WALLS_DEPOT: [&str; 3] = ["0.58 0.62 0.66 1", "0.68 0.66 0.58 1", "0.52 0.57 0.53 1"];
const WALLS_DEPOT_DAMAGED: [&str; 3] = ["0.42 0.48 0.55 1", "0.52 0.50 0.43 1", "0.40 0.44 0.40 1"];

/// Terracotta, grey slate, green metal, brown metal, rust red.
const ROOFS: [&str; 5] = [
    "0.62 0.27 0.20 1",
    "0.30 0.32 0.35 1",
    "0.25 0.42 0.30 1",
    "0.42 0.30 0.22 1",
    "0.52 0.20 0.16 1",
];
const ROOFS_DAMAGED: [&str; 5] = [
    "0.36 0.27 0.24 1",
    "0.20 0.21 0.23 1",
    "0.18 0.28 0.21 1",
    "0.28 0.21 0.16 1",
    "0.32 0.15 0.12 1",
];
const ROOFS_FLAT: [&str; 2] = ["0.34 0.35 0.36 1", "0.44 0.45 0.46 1"];
const ROOFS_FLAT_DAMAGED: [&str; 2] = ["0.22 0.23 0.24 1", "0.30 0.31 0.32 1"];
const ROOFS_DEPOT: [&str; 2] = ["0.72 0.74 0.76 1", "0.64 0.68 0.70 1"];
const ROOFS_DEPOT_DAMAGED: [&str; 2] = ["0.46 0.50 0.54 1", "0.40 0.44 0.47 1"];
const CHIMNEYS: [&str; 3] = ["0.55 0.50 0.46 1", "0.50 0.28 0.22 1", "0.40 0.40 0.40 1"];

/// Visual heights (millimetres) a default 6 m building is drawn at: one to two and a half storeys.
const STOREYS_MM: [i64; 7] = [4_500, 5_000, 5_500, 6_000, 7_000, 7_500, 9_000];
/// tan of the roof pitch in ten-thousandths: 22, 28 and 35 degrees.
const PITCHES: [i64; 3] = [4_040, 5_317, 7_002];

/// How a building or depot looks. A pure function of its ID, kind, status and footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Look {
    pub wall: &'static str,
    pub roof: &'static str,
    /// Height of the drawn walls above the ground, micrometres (the collision box keeps its own).
    pub wall_top_um: i64,
    /// Flat roof (large blocks) instead of a pitched one.
    pub flat: bool,
    /// tan of the pitch in ten-thousandths.
    pub tan: i64,
    pub chimney: Option<&'static str>,
    /// Which side of the ridge the chimney is on (-1 or 1).
    pub chimney_side: i64,
}

/// The look of an entity, or `None` for kinds that are not dressed as buildings.
pub(crate) fn look(
    kind: EntityKind,
    status: EntityStatus,
    id: &str,
    half: Um3,
    stored_top_um: i64,
) -> Option<Look> {
    let damaged = status == EntityStatus::Damaged;
    let h = hash_id(id);
    let (hx, hy) = (half[0], half[1]);
    let (long, short) = (hx.max(hy) * 2, hx.min(hy) * 2);
    match kind {
        EntityKind::Depot => Some(Look {
            wall: pick(h, 3, if damaged { &WALLS_DEPOT_DAMAGED } else { &WALLS_DEPOT }),
            roof: pick(h, 9, if damaged { &ROOFS_DEPOT_DAMAGED } else { &ROOFS_DEPOT }),
            wall_top_um: stored_top_um,
            flat: false,
            tan: 1_763,
            chimney: None,
            chimney_side: 1,
        }),
        EntityKind::Building => {
            // The importer's default 6 m is a placeholder, not a measurement: vary it by hash.
            let wall_top_um = if stored_top_um == 6_000_000 {
                pick(h, 20, &STOREYS_MM) * 1000
            } else {
                stored_top_um
            };
            let flat = short > 15_000_000 || long > 40_000_000 || wall_top_um >= 12_000_000;
            let (wall, roof) = if flat {
                (
                    pick(h, 3, if damaged { &WALLS_LARGE_DAMAGED } else { &WALLS_LARGE }),
                    pick(h, 9, if damaged { &ROOFS_FLAT_DAMAGED } else { &ROOFS_FLAT }),
                )
            } else {
                (
                    pick(h, 3, if damaged { &WALLS_DAMAGED } else { &WALLS }),
                    pick(h, 9, if damaged { &ROOFS_DAMAGED } else { &ROOFS }),
                )
            };
            let chimney = (!flat && short >= 5_000_000 && (h >> 13) % 5 < 3)
                .then(|| pick(h, 16, &CHIMNEYS));
            Some(Look {
                wall,
                roof,
                wall_top_um,
                flat,
                tan: pick(h, 24, &PITCHES),
                chimney,
                chimney_side: if (h >> 28) & 1 == 0 { -1 } else { 1 },
            })
        }
        _ => None,
    }
}

/// The wall colour of a dressed entity (what its collision box is drawn in).
pub(crate) fn wall_rgba(
    kind: EntityKind,
    status: EntityStatus,
    id: &str,
    half: Um3,
    stored_top_um: i64,
) -> Option<&'static str> {
    look(kind, status, id, half, stored_top_um).map(|l| l.wall)
}

/// Walls are drawn this much of the roof colour taken from the photograph (a quarter darker).
const PHOTO_WALL_PER_MILLE: u32 = 750;
/// A damaged building on a photograph is drawn this much darker still.
const PHOTO_DAMAGED_PER_MILLE: u32 = 700;

/// The `(wall, roof)` colours of a building or depot whose roof colour comes from the satellite
/// photograph; `None` for every other entity (they keep the palette look).
pub(crate) fn photo_colours(e: &EntityPlacement) -> Option<(String, String)> {
    if !matches!(e.kind, EntityKind::Building | EntityKind::Depot) {
        return None;
    }
    let rgb = e.photo_rgb?;
    let damage = if e.status == EntityStatus::Damaged { PHOTO_DAMAGED_PER_MILLE } else { 1000 };
    // Integer per-mille arithmetic and a fixed three-decimal text: deterministic.
    let text = |k: u32| {
        let c = rgb.map(|v| (u32::from(v) * k * damage / 1000 + 127) / 255);
        format!("{} {} {} 1", fmt_fixed(i64::from(c[0]), 3), fmt_fixed(i64::from(c[1]), 3), fmt_fixed(i64::from(c[2]), 3))
    };
    Some((text(PHOTO_WALL_PER_MILLE), text(1000)))
}

fn dressed(e: &EntityPlacement) -> Option<(Look, Um3, Um3)> {
    let LocalGeom::Box { centre, half } = &e.geom else {
        return None;
    };
    look(e.kind, e.status, &e.id, *half, 2 * half[2]).map(|l| (l, *centre, *half))
}

/// Whether the entity's own geom should be drawn at all. A tower's collision cylinder is a thin
/// stick inside its lattice, and a building drawn lower than its collision box would show the box
/// above its roof: both are drawn all but fully transparent.
pub(crate) fn hides_collision_geom(e: &EntityPlacement) -> bool {
    match e.kind {
        EntityKind::UtilityTower => true,
        EntityKind::Building => {
            dressed(e).is_some_and(|(l, _, half)| l.wall_top_um < 2 * half[2])
        }
        _ => false,
    }
}

/// `<mesh>` assets this entity needs (gable roofs, so that the triangular ends are closed).
pub(crate) fn assets(e: &EntityPlacement) -> Vec<String> {
    let Some((l, centre, half)) = dressed(e) else {
        return Vec::new();
    };
    if l.flat {
        return Vec::new();
    }
    vec![roof_mesh(e, &l, centre, half)]
}

/// A closed triangular prism: the roof of a gabled house or a shed, ridge along the longer axis.
fn roof_mesh(e: &EntityPlacement, l: &Look, centre: Um3, half: Um3) -> String {
    let [cx, cy, _] = centre;
    let x_ridge = half[0] >= half[1];
    let (along, across) = if x_ridge { (half[0], half[1]) } else { (half[1], half[0]) };
    let ov = if e.kind == EntityKind::Depot { 250_000 } else { 400_000 };
    let a = along + if e.kind == EntityKind::Depot { 100_000 } else { 200_000 };
    let w = across + ov;
    let zb = l.wall_top_um - 50_000;
    let rise = mm(l.tan, 10_000, w);
    // Corners in (u along the ridge, v across, z): four eaves and the two ends of the ridge.
    let pts: [(i64, i64, i64); 6] = [
        (-a, -w, zb),
        (a, -w, zb),
        (a, w, zb),
        (-a, w, zb),
        (-a, 0, zb + rise),
        (a, 0, zb + rise),
    ];
    // Outward-facing triangles for a right-handed (u, v, z) frame; flipped when u, v swap x, y.
    const FACES: [[usize; 3]; 8] = [
        [0, 2, 1],
        [0, 3, 2],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 4],
        [2, 4, 5],
        [0, 4, 3],
        [1, 2, 5],
    ];
    let mut verts = String::new();
    for (i, (u, v, z)) in pts.iter().enumerate() {
        let (x, y) = if x_ridge { (cx + u, cy + v) } else { (cx + v, cy + u) };
        if i > 0 {
            verts.push(' ');
        }
        verts.push_str(&p3([x, y, *z]));
    }
    let mut faces = String::new();
    for (i, f) in FACES.iter().enumerate() {
        let f = if x_ridge { *f } else { [f[0], f[2], f[1]] };
        if i > 0 {
            faces.push(' ');
        }
        faces.push_str(&format!("{} {} {}", f[0], f[1], f[2]));
    }
    format!("<mesh name=\"roof:{}\" vertex=\"{verts}\" face=\"{faces}\"/>", e.id)
}

/// The extra geoms of one entity, one line each (without indentation).
pub(crate) fn decor(e: &EntityPlacement) -> Vec<String> {
    match (e.kind, &e.geom) {
        (EntityKind::UtilityTower, LocalGeom::Cylinder { from, to, radius }) => {
            let len = (to[0] - from[0]).abs().max((to[2] - from[2]).abs());
            let fallen = e.status == EntityStatus::Fallen;
            if len >= PYLON_MIN_UM {
                pylon(len, *radius, fallen, e.arm_rot, is_far(e))
            } else {
                pole(len, *radius, fallen, e.arm_rot)
            }
        }
        (EntityKind::Building | EntityKind::Depot, LocalGeom::Box { .. }) => dwelling(e),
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

/// A house or a shed: a stone skirt below the walls (so the corners never float on a slope), extra
/// wall height where the drawn walls are taller than the collision box (or a replacement wall where
/// they are lower), a closed gable roof or a flat slab, and sometimes a chimney.
fn dwelling(e: &EntityPlacement) -> Vec<String> {
    let Some((l, centre, half)) = dressed(e) else {
        return Vec::new();
    };
    let far = is_far(e);
    let [cx, cy, _] = centre;
    let (hx, hy, hz) = (half[0], half[1], half[2]);
    let stored_top = 2 * hz;
    let photo = photo_colours(e);
    let (wall, roof): (&str, &str) = match &photo {
        Some((w, r)) => (w, r),
        None => (l.wall, l.roof),
    };
    let mut out = Vec::new();
    if !far {
        out.push(boxg(
            [cx, cy, -1_000_000],
            [hx, hy, 1_000_000],
            [0, 0, 0],
            "0.42 0.40 0.37 1",
        ));
    }
    if l.wall_top_um > stored_top + 50_000 {
        let h = l.wall_top_um - stored_top;
        out.push(boxg([cx, cy, stored_top + h / 2], [hx, hy, h / 2], [0, 0, 0], wall));
    } else if l.wall_top_um < stored_top {
        // The collision box is hidden: this lower wall takes its place.
        out.push(boxg(
            [cx, cy, l.wall_top_um / 2],
            [hx, hy, l.wall_top_um / 2],
            [0, 0, 0],
            wall,
        ));
    }
    if l.flat {
        out.push(boxg(
            [cx, cy, l.wall_top_um + 150_000],
            [hx + 200_000, hy + 200_000, 150_000],
            [0, 0, 0],
            roof,
        ));
    } else {
        out.push(format!(
            "<geom type=\"mesh\" mesh=\"roof:{}\" rgba=\"{}\" {DECOR}/>",
            e.id, roof
        ));
        if let (Some(rgba), false) = (l.chimney, far) {
            let x_ridge = hx >= hy;
            let (along, across) = if x_ridge { (hx, hy) } else { (hy, hx) };
            let rise = mm(l.tan, 10_000, across + 400_000);
            let u = l.chimney_side * along * 45 / 100;
            let (x, y) = if x_ridge { (cx + u, cy) } else { (cx, cy + u) };
            out.push(boxg(
                [x, y, l.wall_top_um + rise + 100_000],
                [300_000, 300_000, 800_000],
                [0, 0, 0],
                rgba,
            ));
        }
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

// ---------------------------------------------------------------------------------------------
// Power lines
// ---------------------------------------------------------------------------------------------

const GLASS: &str = "0.62 0.82 0.70 1";

/// Rotation of the cross-arm axis about the vertical, as (cos, sin) in millionths.
pub(crate) type ArmRot = [i64; 2];
pub(crate) const NO_ROT: ArmRot = [1_000_000, 0];

fn rot_xy(rot: ArmRot, x: i64, y: i64) -> (i64, i64) {
    (
        (x * rot[0] - y * rot[1]).div_euclid(1_000_000),
        (x * rot[1] + y * rot[0]).div_euclid(1_000_000),
    )
}

/// Dimensions of a pylon of height `h` that the conductors also need: cross-arm heights, their
/// half-lengths and the insulator length.
struct PylonDims {
    arm_low: (i64, i64),
    arm_high: (i64, i64),
    ins: i64,
}

fn pylon_dims(h: i64) -> PylonDims {
    PylonDims {
        arm_low: (mm(72, 100, h), mm(24, 100, h)),
        arm_high: (mm(86, 100, h), mm(17, 100, h)),
        ins: mm(7, 100, h),
    }
}

/// Where the conductors hang, as (offset along the cross-arm axis, height above the base) pairs:
/// three on a pylon (both ends of the lower arm, one end of the upper), one on a pole.
pub(crate) fn conductor_points(h: i64) -> Vec<(i64, i64)> {
    if h >= PYLON_MIN_UM {
        let d = pylon_dims(h);
        vec![
            (-d.arm_low.1, d.arm_low.0 - d.ins),
            (d.arm_low.1, d.arm_low.0 - d.ins),
            (d.arm_high.1, d.arm_high.0 - d.ins),
        ]
    } else {
        vec![(0, h + POLE_PIN_UM)]
    }
}

const POLE_PIN_UM: i64 = 300_000;

/// A steel lattice pylon of height `h` (micrometres): four tapered legs, a belt, one diagonal on
/// two faces, two cross-arms with a glass insulator string at each end, and a peak wire holder.
/// Fallen, it is the same frame laid on its side along local +x. `rot` turns the frame about the
/// vertical so the arms lie across the line.
fn pylon(h: i64, radius: i64, fallen: bool, rot: ArmRot, far: bool) -> Vec<String> {
    let steel = if fallen {
        "0.55 0.40 0.30 1"
    } else {
        "0.44 0.46 0.50 1"
    };
    let leg_r = (h / 100).max(80_000).max(radius / 2);
    let brace_r = (leg_r * 6 / 10).max(40_000);
    let ins_r = (leg_r * 9 / 10).max(70_000);
    let base = mm(14, 100, h); // half-width of the footprint at the ground
    let top_w = mm(30, 1000, h); // half-width at the neck
    let z_neck = mm(78, 100, h);
    let z_top = mm(96, 100, h);
    let d = pylon_dims(h);
    // Standing frame -> body frame.
    let at = |x: i64, y: i64, z: i64| -> Um3 {
        if fallen {
            [z, y, x + base]
        } else {
            let (rx, ry) = rot_xy(rot, x, y);
            [rx, ry, z]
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
    if !far {
        // Two opposite faces only: every geom costs a draw call, and a pylon is seen from afar.
        for ((x0, y0), (x1, y1)) in [((-wb, -wb), (wb, -wb)), ((wb, wb), (-wb, wb))] {
            out.push(capsule(at(x0, y0, zb), at(x1, y1, zb), brace_r, steel));
        }
    }
    for ((x0, y0), (x1, y1)) in [((-base, -base), (wb, -wb)), ((base, base), (-wb, wb))] {
        out.push(capsule(at(x0, y0, 0), at(x1, y1, zb), brace_r, steel));
    }
    // Cross-arms and insulators.
    for (z, half_len) in [d.arm_low, d.arm_high] {
        out.push(capsule(at(0, -half_len, z), at(0, half_len, z), brace_r * 18 / 10, steel));
        for y in [-half_len, half_len] {
            out.push(capsule(at(0, y, z), at(0, y, z - d.ins), ins_r, GLASS));
        }
    }
    // Peak (earth) wire holder.
    out.push(capsule(at(0, 0, z_top), at(0, 0, h), brace_r, steel));
    out
}

/// A wooden distribution pole of height `h`: the pole, a cross-arm below the top and three small
/// insulator pins. Fallen, it lies along local +x.
fn pole(h: i64, radius: i64, fallen: bool, rot: ArmRot) -> Vec<String> {
    let wood = "0.40 0.30 0.20 1";
    let dark = "0.30 0.23 0.16 1";
    let r = radius.max(110_000);
    if fallen {
        let rr = radius.max(60_000);
        return vec![
            capsule([0, 0, rr], [h, 0, rr], r, wood),
            boxg([h * 9 / 10, 0, rr + 100_000], [60_000, 900_000, 60_000], [0, 0, 0], dark),
        ];
    }
    let arm_z = h - 600_000;
    let at = |y: i64, z: i64| -> Um3 {
        let (rx, ry) = rot_xy(rot, 0, y);
        [rx, ry, z]
    };
    let mut out = vec![capsule([0, 0, 0], [0, 0, h], r, wood)];
    // The arm is a capsule so that its axis can follow the line.
    out.push(capsule(at(-900_000, arm_z), at(900_000, arm_z), 70_000, dark));
    out.push(capsule(at(0, h), at(0, h + POLE_PIN_UM), 80_000, GLASS));
    for y in [-850_000, 850_000] {
        out.push(capsule(at(y, arm_z), at(y, arm_z + POLE_PIN_UM), 80_000, GLASS));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pylon_is_decor_only_and_deterministic() {
        let a = pylon(30_000_000, 400_000, false, NO_ROT, false);
        assert_eq!(a, pylon(30_000_000, 400_000, false, NO_ROT, false));
        assert!(a.len() >= 14 && a.iter().all(|l| l.contains("contype=\"0\"")));
        let fallen = pylon(30_000_000, 400_000, true, NO_ROT, false);
        assert_eq!(fallen.len(), a.len());
        assert_ne!(fallen, a);
        // Turned a quarter turn, the arms lie along x.
        assert_ne!(a, pylon(30_000_000, 400_000, false, [0, 1_000_000], false));
        // Far away the belt is left out.
        assert!(pylon(30_000_000, 400_000, false, NO_ROT, true).len() < a.len());
    }

    #[test]
    fn conductors_hang_at_the_insulators() {
        assert_eq!(conductor_points(30_000_000).len(), 3);
        assert_eq!(conductor_points(9_000_000).len(), 1);
        for (_, z) in conductor_points(30_000_000) {
            assert!(z > 15_000_000 && z < 30_000_000);
        }
    }

    #[test]
    fn isqrt_is_exact() {
        for v in [0, 1, 2, 3, 4, 99, 100, 1_000_000_000_000] {
            let r = isqrt(v);
            assert!(r * r <= v && (r + 1) * (r + 1) > v);
        }
    }

    #[test]
    fn a_buildings_look_is_a_pure_function_of_id_and_size() {
        let half = [6_000_000, 5_000_000, 3_000_000];
        let a = look(EntityKind::Building, EntityStatus::Intact, "bldg-1", half, 6_000_000);
        assert_eq!(
            a,
            look(EntityKind::Building, EntityStatus::Intact, "bldg-1", half, 6_000_000)
        );
        // Over many IDs the wall colours, roofs and heights all vary.
        let looks: Vec<Look> = (0..200)
            .map(|k| {
                look(
                    EntityKind::Building,
                    EntityStatus::Intact,
                    &format!("bldg-{k}"),
                    half,
                    6_000_000,
                )
                .unwrap()
            })
            .collect();
        let distinct = |f: &dyn Fn(&Look) -> String| {
            let mut v: Vec<String> = looks.iter().map(f).collect();
            v.sort();
            v.dedup();
            v.len()
        };
        assert!(distinct(&|l| l.wall.to_owned()) >= 5);
        assert!(distinct(&|l| l.roof.to_owned()) >= 4);
        assert!(distinct(&|l| l.wall_top_um.to_string()) >= 5);
        assert!(looks.iter().all(|l| (4_500_000..=9_000_000).contains(&l.wall_top_um)));
        // A measured height is kept; a large footprint gets a flat roof; a depot a low shed.
        let tall = look(EntityKind::Building, EntityStatus::Intact, "x", half, 15_000_000).unwrap();
        assert_eq!(tall.wall_top_um, 15_000_000);
        assert!(tall.flat);
        let big = [11_000_000, 9_000_000, 3_000_000];
        assert!(look(EntityKind::Building, EntityStatus::Intact, "x", big, 6_000_000).unwrap().flat);
        let shed = look(EntityKind::Depot, EntityStatus::Intact, "x", big, 3_000_000).unwrap();
        assert!(!shed.flat && shed.tan < 2_000 && shed.wall_top_um == 3_000_000);
        // Damage darkens, never recolours at random.
        let hurt = look(EntityKind::Building, EntityStatus::Damaged, "bldg-1", half, 6_000_000);
        assert_ne!(a.unwrap().wall, hurt.unwrap().wall);
    }
}
