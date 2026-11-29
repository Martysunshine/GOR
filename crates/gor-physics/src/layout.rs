//! From a [`SceneNeighbourhood`] to a validated [`Spec`] and then to a [`Layout`]: every number
//! the MJCF text and the in-place terrain update need, as integers.
//!
//! Lengths in a [`Layout`] are **micrometres in the scene frame** (exercise millimetres minus the
//! neighbourhood origin, times 1000), so half-millimetres (odd box sizes) stay exact and the text
//! built from them has no floating-point formatting in it.
//!
//! All validation happens here, before MuJoCo is called.

use crate::error::PhysicsError;
use crate::grid::{Grid, div_round};
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::{PointMm, distance_um, mul_div_round};
use gor_core::ids::VehicleId;
use gor_core::scene3d::{RoutePolyline, SceneNeighbourhood, VehicleBody};
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{HeightPatch, MISSING_Q};
use std::sync::Arc;

/// Hard bounds on what one scene accepts. A scene is a neighbourhood, never the corridor.
pub mod limits {
    /// Height samples along one side of the patch.
    pub const MAX_SAMPLES_PER_SIDE: u32 = 1025;
    /// Height samples in the whole patch.
    pub const MAX_HFIELD_SAMPLES: usize = 1025 * 1025;
    /// Placed objects.
    pub const MAX_ENTITIES: usize = 10_000;
    /// Vehicle bodies.
    pub const MAX_VEHICLES: usize = 64;
    /// Route polylines.
    pub const MAX_ROUTES: usize = 256;
    /// Vertices over all route polylines.
    pub const MAX_ROUTE_POINTS: usize = 200_000;
    /// Drawn route pieces (one geom each) after clipping to the patch.
    pub const MAX_ROUTE_PIECES: usize = 20_000;
    /// Any exercise coordinate, millimetres (1000 km): keeps every difference exact in `i64`.
    pub const MAX_COORD_MM: i64 = 1_000_000_000;
    /// Largest sample spacing, millimetres.
    pub const MAX_CELL_MM: i64 = 1_000_000;
    /// Largest `z_max - z_min`. Normalised `f32` heights then still read back to within 1 mm
    /// (measured: 1 mm at the full 16 km, 0 mm for a 500 m range).
    pub const MAX_Z_RANGE_MM: i64 = 16_000_000;
}
use limits::*;

/// Lift of a drawn route above the ground, millimetres.
const ROUTE_LIFT_MM: i64 = 100;
const ROUTE_RADIUS_MM: i64 = 350;
const ROUTE_CLOSED_RADIUS_MM: i64 = 500;
/// The asphalt strip is the top of a fat capsule sunk into the ground: radius, and how far its top
/// stands above the ground, millimetres. It is about 4.8 m wide where it meets the ground.
const RIBBON_RADIUS_MM: i64 = 12_000;
const RIBBON_TOP_MM: i64 = 250;

/// A scene-frame point in micrometres.
pub(crate) type Um3 = [i64; 3];

/// A validated copy of the input: sorted by ID, every number checked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spec {
    pub origin: PointMm,
    pub grid: Grid,
    pub entities: Vec<Entity>,
    pub routes: Vec<RoutePolyline>,
    pub vehicles: Vec<VehicleBody>,
    /// Map layers of a real-terrain pack, checked and with the painted land cover and the tree
    /// sites derived once; `None` without layers (the scene is then exactly what it was before
    /// layers existed).
    pub layers: Option<Arc<crate::maplayers::SceneLayers>>,
}

/// The height field's placement in the scene frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TerrainPlacement {
    pub centre_um: [i64; 2],
    pub half_um: [i64; 2],
    pub z_min_um: i64,
    pub z_range_um: i64,
}

/// One entity's geometry in its own body frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LocalGeom {
    Box { centre: Um3, half: Um3 },
    Cylinder { from: Um3, to: Um3, radius: i64 },
    Ellipsoid { half: Um3 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EntityPlacement {
    pub id: String,
    /// Body origin: on the ground at the entity's position.
    pub body_pos_um: Um3,
    pub yaw_mdeg: i32,
    /// Whether the geom collides (`Entity::is_obstacle`).
    pub solid: bool,
    pub geom: LocalGeom,
    pub rgba: &'static str,
    /// What the entity is, so the scene can dress it (roof, lattice, rubble); never read for physics.
    pub kind: EntityKind,
    pub status: EntityStatus,
    /// Turn of a pylon's or pole's cross-arms about the vertical, (cos, sin) in millionths, so
    /// that the arms lie across the line of towers they belong to. Decorative only.
    pub arm_rot: [i64; 2],
    /// A building or depot on a satellite ground: the colour of its roof in the photograph (its
    /// walls are drawn a quarter darker). `None` keeps the palette look.
    pub photo_rgb: Option<[u8; 3]>,
}

/// One thin capsule of a drawn route, ends already on the ground.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoutePiece {
    pub name: String,
    pub from: Um3,
    pub to: Um3,
    pub radius_um: i64,
    pub closed: bool,
}

/// One tree on the ground (decoration only: a visual mesh, never collision, never hit by a ray).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreePlacement {
    pub name: String,
    /// Base of the tree in the scene frame: on the ground, or set into it by the site's sink.
    pub base_um: Um3,
    /// Index into `maplayers::TREE_SHAPES`.
    pub shape: usize,
    pub rgba: &'static str,
    /// Draw a separate brown trunk.
    pub trunk: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VehiclePlacement {
    pub id: String,
    pub motion: MotionKind,
    /// Where the body sits before anything poses it.
    pub pos_um: Um3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub terrain: TerrainPlacement,
    pub entities: Vec<EntityPlacement>,
    pub routes: Vec<RoutePiece>,
    /// The wide asphalt strip under each route piece (parallel to `routes`), decorative.
    pub ribbons: Vec<RoutePiece>,
    /// Conductors between towers, decorative; their number depends on the entities only.
    pub wires: Vec<RoutePiece>,
    pub vehicles: Vec<VehiclePlacement>,
    /// Trees from the map layers (empty without layers); their number depends on the layers only.
    pub trees: Vec<TreePlacement>,
}

// ---------------------------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------------------------

fn check_coord(field: &str, v: i64) -> Result<(), PhysicsError> {
    if v.unsigned_abs() > MAX_COORD_MM as u64 {
        return Err(PhysicsError::invalid(
            field,
            format!("{v} mm is outside +-{MAX_COORD_MM} mm"),
        ));
    }
    Ok(())
}

/// Name-safe identifiers for things that become part of an MJCF name (route polylines).
fn check_name(field: &str, id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    if id.len() > 80 {
        return Err(format!("{field} is longer than 80 characters"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'#' | b'~'))
    {
        return Err(format!(
            "{field} '{id}' may only contain letters, digits, '.', '_', '-', '#' and '~'"
        ));
    }
    Ok(())
}

/// The samples of a patch: right count, none missing, all inside the fixed height range.
pub(crate) fn check_samples(
    patch: &HeightPatch,
    z_quantum_mm: i64,
    z_min_mm: i64,
    z_max_mm: i64,
) -> Result<(), PhysicsError> {
    let (cols, rows) = (patch.cols, patch.rows);
    let total = cols as usize * rows as usize;
    if patch.heights_q.len() != total {
        return Err(PhysicsError::PatchSizeMismatch {
            cols,
            rows,
            expected: total,
            found: patch.heights_q.len(),
        });
    }
    let missing = patch.heights_q.iter().filter(|q| **q == MISSING_Q).count();
    if missing > 0 {
        return Err(PhysicsError::MissingSamples { missing, total });
    }
    let mut bad = 0usize;
    let mut first = None;
    for (idx, q) in patch.heights_q.iter().enumerate() {
        let h = i64::from(*q) * z_quantum_mm;
        if h < z_min_mm || h > z_max_mm {
            bad += 1;
            first.get_or_insert((idx, h));
        }
    }
    if let Some((idx, first_height_mm)) = first {
        return Err(PhysicsError::HeightOutOfRange {
            count: bad,
            z_min_mm,
            z_max_mm,
            first_col: (idx % cols as usize) as u32,
            first_row: (idx / cols as usize) as u32,
            first_height_mm,
        });
    }
    Ok(())
}

/// Check a patch against the pack-wide lattice constants and build the [`Grid`].
pub(crate) fn validate_grid(
    cell_mm: i64,
    z_quantum_mm: i64,
    z_min_mm: i64,
    z_max_mm: i64,
    terrain: &HeightPatch,
) -> Result<Grid, PhysicsError> {
    if cell_mm <= 0 || cell_mm > MAX_CELL_MM {
        return Err(PhysicsError::invalid(
            "cell_mm",
            format!("{cell_mm} must be in 1..={MAX_CELL_MM}"),
        ));
    }
    if z_quantum_mm <= 0 || z_quantum_mm > 1_000_000 {
        return Err(PhysicsError::invalid(
            "z_quantum_mm",
            format!("{z_quantum_mm} must be in 1..=1000000"),
        ));
    }
    check_coord("z_min_mm", z_min_mm)?;
    check_coord("z_max_mm", z_max_mm)?;
    if z_max_mm <= z_min_mm {
        return Err(PhysicsError::invalid(
            "z_max_mm",
            format!(
                "{z_max_mm} must be above z_min_mm ({z_min_mm}): the height range fixes the normalisation"
            ),
        ));
    }
    if z_max_mm - z_min_mm > MAX_Z_RANGE_MM {
        return Err(PhysicsError::invalid(
            "z_max_mm",
            format!(
                "height range {} mm is wider than {MAX_Z_RANGE_MM} mm, which single-precision heights cannot hold to 1 mm",
                z_max_mm - z_min_mm
            ),
        ));
    }

    let (cols, rows) = (terrain.cols, terrain.rows);
    if cols < 2 || rows < 2 {
        return Err(PhysicsError::PatchTooSmall { cols, rows });
    }
    let total = (cols as usize).checked_mul(rows as usize);
    if cols > MAX_SAMPLES_PER_SIDE
        || rows > MAX_SAMPLES_PER_SIDE
        || total.is_none_or(|t| t > MAX_HFIELD_SAMPLES)
    {
        return Err(PhysicsError::PatchTooLarge {
            cols,
            rows,
            max_side: MAX_SAMPLES_PER_SIDE,
            max_samples: MAX_HFIELD_SAMPLES,
        });
    }
    check_samples(terrain, z_quantum_mm, z_min_mm, z_max_mm)?;
    // The extent of the patch must stay inside the coordinate bound.
    for (name, o, n) in [
        ("terrain.origin.i", terrain.origin.i, cols),
        ("terrain.origin.j", terrain.origin.j, rows),
    ] {
        let lo = o.checked_mul(cell_mm);
        let hi = lo.and_then(|l| l.checked_add(i64::from(n - 1) * cell_mm));
        match (lo, hi) {
            (Some(lo), Some(hi)) if lo.abs() <= MAX_COORD_MM && hi.abs() <= MAX_COORD_MM => {}
            _ => {
                return Err(PhysicsError::invalid(
                    name,
                    format!("{o} puts the patch outside +-{MAX_COORD_MM} mm"),
                ));
            }
        }
    }
    Ok(Grid {
        origin: terrain.origin,
        cols,
        rows,
        cell_mm,
        z_min_mm,
        z_max_mm,
        z_quantum_mm,
        heights_q: terrain.heights_q.clone(),
    })
}

/// Validate a whole neighbourhood (and its map layers, which may be empty) and return a sorted,
/// owned copy.
pub(crate) fn validate(n: &SceneNeighbourhood, extras: &crate::maplayers::SceneExtras) -> Result<Spec, PhysicsError> {
    check_coord("origin.x_mm", n.origin.x_mm)?;
    check_coord("origin.y_mm", n.origin.y_mm)?;
    let grid = validate_grid(
        n.cell_mm,
        n.z_quantum_mm,
        n.z_min_mm,
        n.z_max_mm,
        &n.terrain,
    )?;

    if n.entities.len() > MAX_ENTITIES {
        return Err(PhysicsError::invalid(
            "entities",
            format!(
                "{} entities, at most {MAX_ENTITIES} per scene",
                n.entities.len()
            ),
        ));
    }
    let mut entities = n.entities.clone();
    entities.sort_by(|a, b| a.id.cmp(&b.id));
    for pair in entities.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(PhysicsError::Duplicate {
                what: "entity",
                id: pair[0].id.to_string(),
            });
        }
    }
    for e in &entities {
        e.validate().map_err(|source| PhysicsError::InvalidEntity {
            id: e.id.to_string(),
            source,
        })?;
        check_coord("entity.pos.x_mm", e.pos.x_mm)?;
        check_coord("entity.pos.y_mm", e.pos.y_mm)?;
        let r = i128::from(e.bounding_radius_mm());
        if grid.distance_sq_to_mm2(e.pos.x_mm, e.pos.y_mm) > r * r {
            return Err(PhysicsError::EntityOutsideTerrain {
                id: e.id.to_string(),
                x_mm: e.pos.x_mm,
                y_mm: e.pos.y_mm,
            });
        }
    }

    if n.vehicles.len() > MAX_VEHICLES {
        return Err(PhysicsError::invalid(
            "vehicles",
            format!(
                "{} vehicles, at most {MAX_VEHICLES} per scene",
                n.vehicles.len()
            ),
        ));
    }
    let mut vehicles = n.vehicles.clone();
    vehicles.sort_by(|a, b| a.id.cmp(&b.id));
    for v in &vehicles {
        if let Err(e) = VehicleId::new(v.id.as_str()) {
            return Err(PhysicsError::InvalidVehicleId {
                id: v.id.clone(),
                message: e.to_string(),
            });
        }
    }
    for pair in vehicles.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(PhysicsError::Duplicate {
                what: "vehicle",
                id: pair[0].id.clone(),
            });
        }
    }

    if n.routes.len() > MAX_ROUTES {
        return Err(PhysicsError::invalid(
            "routes",
            format!("{} routes, at most {MAX_ROUTES} per scene", n.routes.len()),
        ));
    }
    let mut routes = n.routes.clone();
    routes.sort_by(|a, b| a.id.cmp(&b.id));
    let mut points = 0usize;
    for r in &routes {
        check_name("route id", &r.id).map_err(|message| PhysicsError::InvalidRoute {
            id: r.id.clone(),
            message,
        })?;
        points += r.points.len();
        if points > MAX_ROUTE_POINTS {
            return Err(PhysicsError::invalid(
                "routes",
                format!("more than {MAX_ROUTE_POINTS} route vertices in one scene"),
            ));
        }
        for p in &r.points {
            check_coord("route point x_mm", p.x_mm)?;
            check_coord("route point y_mm", p.y_mm)?;
        }
        for &(first, last) in &r.closed_spans {
            if first >= last || last as usize >= r.points.len() {
                return Err(PhysicsError::InvalidRoute {
                    id: r.id.clone(),
                    message: format!(
                        "closed span ({first}, {last}) must have first < last < {} (the number of vertices)",
                        r.points.len()
                    ),
                });
            }
        }
    }
    for pair in routes.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(PhysicsError::Duplicate {
                what: "route",
                id: pair[0].id.clone(),
            });
        }
    }

    let layers = crate::maplayers::prepare(extras, &grid, n.origin, &entities)?.map(Arc::new);
    Ok(Spec {
        origin: n.origin,
        grid,
        entities,
        routes,
        vehicles,
        layers,
    })
}

// ---------------------------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------------------------

fn um(mm: i64) -> i64 {
    mm * 1000
}

fn entity_rgba(e: &Entity) -> &'static str {
    let (kind, status) = (e.kind, e.status);
    // Houses and sheds are drawn in a colour that is a pure function of their ID and footprint.
    if let LocalGeom::Box { half, .. } = local_geom(e)
        && let Some(wall) = crate::models::wall_rgba(kind, status, e.id.as_str(), half, 2 * half[2])
    {
        return wall;
    }
    match (kind, status) {
        (EntityKind::Building, EntityStatus::Damaged) => "0.62 0.52 0.45 1",
        (EntityKind::Building, _) => "0.82 0.80 0.72 1",
        (EntityKind::Depot, EntityStatus::Damaged) => "0.42 0.48 0.55 1",
        (EntityKind::Depot, _) => "0.55 0.62 0.70 1",
        (EntityKind::UtilityTower, EntityStatus::Fallen) => "0.90 0.45 0.10 1",
        (EntityKind::UtilityTower, _) => "0.78 0.20 0.18 1",
        (EntityKind::Barrier, EntityStatus::Open) => "0.35 0.75 0.35 0.45",
        (EntityKind::Barrier, _) => "0.92 0.76 0.10 1",
        (EntityKind::Debris, _) => "0.46 0.40 0.34 1",
    }
}

/// The entity's geometry in its own frame, matching `Shape::local_footprint_mm` and `height_mm`.
fn local_geom(e: &Entity) -> LocalGeom {
    let h = e.shape.height_mm(e.status);
    match &e.shape {
        Shape::Box { .. } | Shape::Asset { .. } => {
            let (x0, y0, x1, y1) = e.shape.local_footprint_mm(e.status);
            // centre = (x0 + x1) / 2 mm = (x0 + x1) * 500 um; half = (x1 - x0) / 2 mm.
            LocalGeom::Box {
                centre: [(x0 + x1) * 500, (y0 + y1) * 500, h * 500],
                half: [(x1 - x0) * 500, (y1 - y0) * 500, h * 500],
            }
        }
        Shape::Mast {
            height_mm,
            radius_mm,
        } => {
            if e.status == EntityStatus::Fallen {
                // Lying along local +x from the base, resting on the ground.
                LocalGeom::Cylinder {
                    from: [0, 0, um(*radius_mm)],
                    to: [um(*height_mm), 0, um(*radius_mm)],
                    radius: um(*radius_mm),
                }
            } else {
                LocalGeom::Cylinder {
                    from: [0, 0, 0],
                    to: [0, 0, um(*height_mm)],
                    radius: um(*radius_mm),
                }
            }
        }
        // A dome: the lower half of the ellipsoid is below the ground.
        Shape::Pile {
            radius_mm,
            height_mm,
        } => LocalGeom::Ellipsoid {
            half: [um(*radius_mm), um(*radius_mm), um(*height_mm)],
        },
    }
}

/// Segment/rectangle clip (Liang-Barsky) in exact rational arithmetic. `None` when no part of the
/// segment, or only a single point of it, lies on the closed rectangle.
pub(crate) fn clip_segment(
    a: PointMm,
    b: PointMm,
    rect: (i64, i64, i64, i64),
) -> Option<(PointMm, PointMm)> {
    let (west, south, east, north) = rect;
    // Nonsense coordinates (beyond 10^18 mm) are simply outside; this keeps the products below in range.
    if [a.x_mm, a.y_mm, b.x_mm, b.y_mm]
        .iter()
        .any(|v| v.unsigned_abs() > 1 << 60)
    {
        return None;
    }
    let (ax, ay, bx, by) = (
        i128::from(a.x_mm),
        i128::from(a.y_mm),
        i128::from(b.x_mm),
        i128::from(b.y_mm),
    );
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
        PointMm::new(
            a.x_mm + div_round(dx * t.0, t.1) as i64,
            a.y_mm + div_round(dy * t.0, t.1) as i64,
        )
    };
    let (p, q) = (at(t0), at(t1));
    (p != q).then_some((p, q))
}

fn route_pieces(spec: &Spec) -> Result<Vec<RoutePiece>, PhysicsError> {
    let g = &spec.grid;
    let rect = (g.west_mm(), g.south_mm(), g.east_mm(), g.north_mm());
    // One piece per sample cell, but never finer than 2 m or coarser than 32 m.
    let step_um = g.cell_mm.clamp(2_000, 32_000) * 1000;
    let (ox, oy) = (spec.origin.x_mm, spec.origin.y_mm);
    let mut out: Vec<RoutePiece> = Vec::new();
    for poly in &spec.routes {
        let is_closed = |edge: usize| {
            poly.closed_spans
                .iter()
                .any(|&(first, last)| (first as usize) <= edge && edge < last as usize)
        };
        let mut k = 0usize;
        for edge in 0..poly.points.len().saturating_sub(1) {
            let Some((p, q)) = clip_segment(poly.points[edge], poly.points[edge + 1], rect) else {
                continue;
            };
            let pieces = (distance_um(p, q) + step_um - 1) / step_um;
            let pieces = pieces.max(1);
            if out.len() as i64 + pieces > MAX_ROUTE_PIECES as i64 {
                return Err(PhysicsError::InvalidRoute {
                    id: poly.id.clone(),
                    message: format!(
                        "needs more than {MAX_ROUTE_PIECES} drawn pieces in this neighbourhood; use a smaller neighbourhood"
                    ),
                });
            }
            let closed = is_closed(edge);
            let node = |j: i64| {
                let x = p.x_mm + mul_div_round(q.x_mm - p.x_mm, j, pieces);
                let y = p.y_mm + mul_div_round(q.y_mm - p.y_mm, j, pieces);
                [
                    um(x - ox),
                    um(y - oy),
                    um(g.ground_mm(x, y) + ROUTE_LIFT_MM),
                ]
            };
            let mut from = node(0);
            for j in 1..=pieces {
                let to = node(j);
                if from[..2] != to[..2] {
                    out.push(RoutePiece {
                        name: format!("route:{}:{k}", poly.id),
                        from,
                        to,
                        radius_um: um(if closed {
                            ROUTE_CLOSED_RADIUS_MM
                        } else {
                            ROUTE_RADIUS_MM
                        }),
                        closed,
                    });
                    k += 1;
                }
                from = to;
            }
        }
    }
    Ok(out)
}

impl Layout {
    /// Everything derived from the validated input and the current height samples.
    pub fn compute(spec: &Spec) -> Result<Layout, PhysicsError> {
        let g = &spec.grid;
        let (ox, oy) = (spec.origin.x_mm, spec.origin.y_mm);
        let half_x = i64::from(g.cols - 1) * g.cell_mm * 500;
        let half_y = i64::from(g.rows - 1) * g.cell_mm * 500;
        let terrain = TerrainPlacement {
            centre_um: [
                um(g.west_mm() - ox) + half_x,
                um(g.south_mm() - oy) + half_y,
            ],
            half_um: [half_x, half_y],
            z_min_um: um(g.z_min_mm),
            z_range_um: um(g.z_max_mm - g.z_min_mm),
        };

        let mut entities: Vec<EntityPlacement> = spec
            .entities
            .iter()
            .map(|e| EntityPlacement {
                id: e.id.to_string(),
                body_pos_um: [
                    um(e.pos.x_mm - ox),
                    um(e.pos.y_mm - oy),
                    um(g.ground_mm(e.pos.x_mm, e.pos.y_mm)),
                ],
                yaw_mdeg: e.yaw_mdeg,
                solid: e.is_obstacle(),
                geom: local_geom(e),
                rgba: entity_rgba(e),
                kind: e.kind,
                status: e.status,
                arm_rot: crate::models::NO_ROT,
                photo_rgb: spec.layers.as_ref().and_then(|l| l.roofs.get(e.id.as_str()).copied()),
            })
            .collect();
        let wires = crate::lines::power_lines(&mut entities);

        let routes = route_pieces(spec)?;
        // Beyond the detail radius the road is just its thin line: a geom budget.
        let near = |r: &&RoutePiece| {
            let (x, y) = (i128::from(r.from[0]), i128::from(r.from[1]));
            x * x + y * y <= i128::from(crate::models::DETAIL_RADIUS_UM).pow(2)
        };
        let ribbons = routes
            .iter()
            .filter(near)
            .map(|r| {
                // The piece's nodes are ROUTE_LIFT_MM above the ground.
                let sink = um(RIBBON_RADIUS_MM + ROUTE_LIFT_MM - RIBBON_TOP_MM);
                let name = match r.name.rsplit_once(':') {
                    Some((head, k)) => format!("{head}:r{k}"),
                    None => format!("{}:r", r.name),
                };
                RoutePiece {
                    name,
                    from: [r.from[0], r.from[1], r.from[2] - sink],
                    to: [r.to[0], r.to[1], r.to[2] - sink],
                    radius_um: um(RIBBON_RADIUS_MM),
                    closed: false,
                }
            })
            .collect();

        // Parked under the middle of the patch, 200 m below the lowest ground the pack allows and
        // so out of sight, until something poses them. Independent of the terrain on purpose: a
        // height edit never has to touch a vehicle.
        let (cx, cy) = (
            (g.west_mm() + g.east_mm()) / 2,
            (g.south_mm() + g.north_mm()) / 2,
        );
        let vehicles = spec
            .vehicles
            .iter()
            .enumerate()
            .map(|(i, v)| VehiclePlacement {
                id: v.id.clone(),
                motion: v.motion,
                pos_um: [
                    um(cx + 4_000 * i as i64 - ox),
                    um(cy - oy),
                    um(g.z_min_mm - 200_000),
                ],
            })
            .collect();

        let trees = spec.layers.as_ref().map_or_else(Vec::new, |l| {
            l.trees
                .iter()
                .enumerate()
                .map(|(k, t)| TreePlacement {
                    name: format!("tree:{k}"),
                    base_um: [
                        um(t.x_mm - ox),
                        um(t.y_mm - oy),
                        um(g.ground_mm(t.x_mm, t.y_mm)) - t.sink_um,
                    ],
                    shape: t.shape,
                    rgba: t.rgba,
                    trunk: t.trunk,
                })
                .collect()
        });

        Ok(Layout {
            terrain,
            entities,
            routes,
            ribbons,
            wires,
            vehicles,
            trees,
        })
    }
}

/// Where a patch lies inside a grid, as local offsets, or why it does not.
pub(crate) fn patch_offset(grid: &Grid, patch: &HeightPatch) -> Result<(u32, u32), PhysicsError> {
    let (i0, j0) = (patch.origin.i, patch.origin.j);
    let (i1, j1) = (
        i0.saturating_add(i64::from(patch.cols) - 1),
        j0.saturating_add(i64::from(patch.rows) - 1),
    );
    let (gi0, gj0) = (grid.origin.i, grid.origin.j);
    let (gi1, gj1) = (
        gi0 + i64::from(grid.cols) - 1,
        gj0 + i64::from(grid.rows) - 1,
    );
    if i0 < gi0 || j0 < gj0 || i1 > gi1 || j1 > gj1 {
        return Err(PhysicsError::UpdateOutsideGrid {
            i0,
            j0,
            i1,
            j1,
            gi0,
            gj0,
            gi1,
            gj1,
        });
    }
    Ok(((i0 - gi0) as u32, (j0 - gj0) as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: (i64, i64, i64, i64) = (0, 0, 100_000, 100_000);

    #[test]
    fn clip_keeps_inside_segments_whole() {
        let a = PointMm::new(10_000, 10_000);
        let b = PointMm::new(90_000, 50_000);
        assert_eq!(clip_segment(a, b, RECT), Some((a, b)));
    }

    #[test]
    fn clip_cuts_at_the_boundary_exactly() {
        // Crosses the east edge at x = 100_000, y = 25_000 (slope 1/4).
        let a = PointMm::new(0, 0);
        let b = PointMm::new(200_000, 50_000);
        assert_eq!(
            clip_segment(a, b, RECT),
            Some((a, PointMm::new(100_000, 25_000)))
        );
        // Reversed direction gives the same piece, reversed.
        assert_eq!(
            clip_segment(b, a, RECT),
            Some((PointMm::new(100_000, 25_000), a))
        );
        // Passes through the middle from outside to outside.
        let (p, q) = clip_segment(
            PointMm::new(-50_000, 50_000),
            PointMm::new(150_000, 50_000),
            RECT,
        )
        .unwrap();
        assert_eq!(
            (p, q),
            (PointMm::new(0, 50_000), PointMm::new(100_000, 50_000))
        );
    }

    #[test]
    fn clip_drops_outside_and_corner_touching_segments() {
        assert_eq!(
            clip_segment(
                PointMm::new(-10, 200_000),
                PointMm::new(500_000, 200_000),
                RECT
            ),
            None
        );
        assert_eq!(
            clip_segment(PointMm::new(-10, -10), PointMm::new(-5, 500_000), RECT),
            None
        );
        // Touches the corner (100_000, 100_000) at a single point.
        assert_eq!(
            clip_segment(
                PointMm::new(50_000, 150_000),
                PointMm::new(150_000, 50_000),
                RECT
            ),
            None
        );
        // Zero-length.
        assert_eq!(
            clip_segment(PointMm::new(5, 5), PointMm::new(5, 5), RECT),
            None
        );
    }

    #[test]
    fn fallen_and_standing_masts_have_the_footprint_of_the_shape() {
        use gor_core::ids::EntityId;
        let mut e = Entity {
            id: EntityId::new("tower").unwrap(),
            kind: EntityKind::UtilityTower,
            name: String::new(),
            pos: PointMm::from_m(0, 0),
            yaw_mdeg: 0,
            shape: Shape::Mast {
                height_mm: 30_000,
                radius_mm: 400,
            },
            status: EntityStatus::Standing,
        };
        assert_eq!(
            local_geom(&e),
            LocalGeom::Cylinder {
                from: [0, 0, 0],
                to: [0, 0, 30_000_000],
                radius: 400_000
            }
        );
        e.status = EntityStatus::Fallen;
        assert_eq!(
            local_geom(&e),
            LocalGeom::Cylinder {
                from: [0, 0, 400_000],
                to: [30_000_000, 0, 400_000],
                radius: 400_000
            }
        );
    }

    #[test]
    fn odd_box_sizes_stay_exact_in_micrometres() {
        use gor_core::ids::EntityId;
        let e = Entity {
            id: EntityId::new("hut").unwrap(),
            kind: EntityKind::Building,
            name: String::new(),
            pos: PointMm::from_m(0, 0),
            yaw_mdeg: 0,
            shape: Shape::Box {
                length_mm: 5_001,
                width_mm: 4_000,
                height_mm: 3_000,
            },
            status: EntityStatus::Intact,
        };
        // Footprint x: -2500 .. 2501 -> centre 0.5 mm, half 2500.5 mm.
        assert_eq!(
            local_geom(&e),
            LocalGeom::Box {
                centre: [500, 0, 1_500_000],
                half: [2_500_500, 2_000_000, 1_500_000]
            }
        );
    }
}
