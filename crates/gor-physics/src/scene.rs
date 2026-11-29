//! [`PhysicsScene`]: a compiled MuJoCo model for one bounded neighbourhood, with the queries the
//! rest of the program needs. No window, no OpenGL: only `MjModel` and `MjData`.

use crate::error::PhysicsError;
use crate::grid::Grid;
use crate::layout::{self, Layout, RoutePiece, Spec, Um3};
use crate::mjcf::{self, SceneOptions};
use crate::texture;
use gor_core::geom::{PointMm, PosMm, RectMm};
use crate::maplayers::SceneExtras;
use gor_core::layers::MapLayers;
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::terrain::HeightPatch;
use mujoco_rs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The simulation data of a scene; it owns the model.
pub type SceneData = MjData<Box<MjModel>>;

/// A ray stays this far (metres) inside the height field's edge, so a query exactly on the
/// boundary is not lost to the last bit of floating-point rounding.
const EDGE_INSET_M: f64 = 1e-6;

/// Size of a scene, for bounded-cost assertions and the status line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneStats {
    /// Geoms in the compiled model (terrain, entities, route pieces, vehicle parts).
    pub n_geoms: usize,
    /// Bodies, including the world body.
    pub n_bodies: usize,
    /// Height-field rows (samples south to north).
    pub hfield_rows: usize,
    /// Height-field columns (samples west to east).
    pub hfield_cols: usize,
    pub hfield_samples: usize,
    /// Bodies named `entity:<id>`.
    pub entity_count: usize,
    /// Mocap bodies named `vehicle:<id>`.
    pub vehicle_count: usize,
    /// Size of the compiled `mjModel`, bytes.
    pub mjmodel_bytes: usize,
}

/// What the map layers of a real-terrain pack added to a scene.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerStats {
    /// Areas and lines the terrain texture was painted from.
    pub areas: usize,
    pub lines: usize,
    /// Width and height of the layered terrain texture, texels (0 x 0 without layers).
    pub texture_size: [u32; 2],
    /// Individually mapped trees.
    pub mapped_trees: usize,
    /// Trees placed for illustration inside woods, parks, orchards, cemeteries and scrub.
    pub placed_trees: usize,
    /// The ground is the satellite photograph (else the land-cover painting).
    pub satellite: bool,
}

/// What a ray hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RayTarget {
    Terrain,
    Entity(String),
    Vehicle(String),
    /// A drawn route piece (by polyline ID); only reported by a ray that includes visual geometry.
    Route(String),
}

/// The nearest thing along a ray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RayHit {
    pub target: RayTarget,
    /// Distance from the ray's start, millimetres (rounded).
    pub distance_mm: i64,
    /// The hit point, exercise-wide.
    pub point: PosMm,
}

#[derive(Clone, Copy, Debug)]
struct VehicleSlot {
    body: usize,
    mocap: usize,
}

/// Ids of the model objects the scene touches after compile.
struct Ids {
    terrain_geom: usize,
    hfield_adr: usize,
    /// Parallel to `Layout::entities`.
    entity_bodies: Vec<usize>,
    /// Parallel to `Layout::routes`.
    route_geoms: Vec<usize>,
    /// Parallel to `Layout::ribbons`.
    ribbon_geoms: Vec<usize>,
    /// Parallel to `Layout::wires`.
    wire_geoms: Vec<usize>,
    /// The body that holds the wires, when there are any.
    wires_body: Option<usize>,
    /// Parallel to `Layout::trees`: the crown geom and the trunk geom, if any.
    tree_geoms: Vec<(usize, Option<usize>)>,
    vehicles: BTreeMap<String, VehicleSlot>,
}

/// A MuJoCo model of one neighbourhood.
pub struct PhysicsScene {
    data: SceneData,
    xml: String,
    revision: u64,
    spec: Spec,
    layout: Layout,
    opts: SceneOptions,
    ids: Ids,
    terrain_generation: u64,
}

impl std::fmt::Debug for PhysicsScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhysicsScene")
            .field("revision", &self.revision)
            .field("stats", &self.stats())
            .finish()
    }
}

fn compile_error(e: MjModelError) -> PhysicsError {
    match e {
        // MuJoCo's own text, verbatim.
        MjModelError::LoadFailed(message) => PhysicsError::Compile(message),
        other => PhysicsError::Compile(other.to_string()),
    }
}

fn to_mm(metres: f64) -> i64 {
    (metres * 1000.0).round() as i64
}

fn um_to_m(um: i64) -> f64 {
    um as f64 / 1e6
}

fn um3_to_m(p: Um3) -> [f64; 3] {
    [um_to_m(p[0]), um_to_m(p[1]), um_to_m(p[2])]
}

impl Ids {
    fn look_up(model: &MjModel, layout: &Layout, grid: &Grid) -> Result<Ids, PhysicsError> {
        let find = |kind: MjtObjBase, name: &str| {
            model
                .name_to_id(kind, name)
                .ok_or_else(|| PhysicsError::Internal(format!("compiled model has no '{name}'")))
        };
        if model.ffi().nhfield != 1
            || model.hfield_nrow()[0] as u32 != grid.rows
            || model.hfield_ncol()[0] as u32 != grid.cols
        {
            return Err(PhysicsError::Internal(
                "compiled height field does not have the requested size".into(),
            ));
        }
        let terrain_geom = find(MjtObjBase::mjOBJ_GEOM, "terrain")?;
        let entity_bodies = layout
            .entities
            .iter()
            .map(|e| find(MjtObjBase::mjOBJ_BODY, &format!("entity:{}", e.id)))
            .collect::<Result<Vec<_>, _>>()?;
        let route_geoms = layout
            .routes
            .iter()
            .map(|r| find(MjtObjBase::mjOBJ_GEOM, &r.name))
            .collect::<Result<Vec<_>, _>>()?;
        let ribbon_geoms = layout
            .ribbons
            .iter()
            .map(|r| find(MjtObjBase::mjOBJ_GEOM, &r.name))
            .collect::<Result<Vec<_>, _>>()?;
        let wire_geoms = layout
            .wires
            .iter()
            .map(|r| find(MjtObjBase::mjOBJ_GEOM, &r.name))
            .collect::<Result<Vec<_>, _>>()?;
        let wires_body = if layout.wires.is_empty() {
            None
        } else {
            Some(find(MjtObjBase::mjOBJ_BODY, mjcf::WIRES_BODY)?)
        };
        let tree_geoms = layout
            .trees
            .iter()
            .map(|t| {
                let crown = find(MjtObjBase::mjOBJ_GEOM, &t.name)?;
                let trunk = if t.trunk {
                    Some(find(MjtObjBase::mjOBJ_GEOM, &format!("{}:trunk", t.name))?)
                } else {
                    None
                };
                Ok((crown, trunk))
            })
            .collect::<Result<Vec<_>, PhysicsError>>()?;
        let mut vehicles = BTreeMap::new();
        for v in &layout.vehicles {
            let body = find(MjtObjBase::mjOBJ_BODY, &format!("vehicle:{}", v.id))?;
            let mocap = model.body_mocapid()[body];
            if mocap < 0 {
                return Err(PhysicsError::Internal(format!(
                    "body of vehicle '{}' is not a mocap body",
                    v.id
                )));
            }
            vehicles.insert(
                v.id.clone(),
                VehicleSlot {
                    body,
                    mocap: mocap as usize,
                },
            );
        }
        Ok(Ids {
            terrain_geom,
            hfield_adr: model.hfield_adr()[0] as usize,
            entity_bodies,
            route_geoms,
            ribbon_geoms,
            wire_geoms,
            wires_body,
            tree_geoms,
            vehicles,
        })
    }
}

/// Writes the normalised heights of `grid` for the block of `cols` x `rows` samples whose
/// south-west sample is (`c0`, `r0`) in the grid.
fn write_hfield_block(
    model: &mut MjModel,
    adr: usize,
    grid: &Grid,
    c0: u32,
    r0: u32,
    cols: u32,
    rows: u32,
) {
    let dst = model.hfield_data_mut();
    for r in r0..r0 + rows {
        for c in c0..c0 + cols {
            let idx = r as usize * grid.cols as usize + c as usize;
            dst[adr + idx] = grid.normalised(grid.heights_q[idx]);
        }
    }
}

/// Name of the terrain colour texture declared (empty) in the MJCF.
const TERRAIN_TEXTURE: &str = "terrain_tex";

/// Bakes the colour map of the scene's terrain into the compiled model's terrain texture: the
/// painted map layers shaded by the relief when there are layers, the relief tint otherwise.
fn write_terrain_texture(model: &mut MjModel, spec: &Spec) -> Result<(), PhysicsError> {
    let id = model
        .name_to_id(MjtObjBase::mjOBJ_TEXTURE, TERRAIN_TEXTURE)
        .ok_or_else(|| PhysicsError::Internal("compiled model has no terrain texture".into()))?;
    let (w, h, px) = match &spec.layers {
        Some(l) => (l.cover.w, l.cover.h, texture::bake_layered(&spec.grid, &l.cover)),
        None => texture::bake(&spec.grid),
    };
    let size_ok = model.tex_width()[id] as u32 == w
        && model.tex_height()[id] as u32 == h
        && model.tex_nchannel()[id] == 3;
    let adr = usize::try_from(model.tex_adr()[id]).ok();
    match adr {
        Some(adr) if size_ok && adr + px.len() <= model.tex_data().len() => {
            model.tex_data_mut()[adr..adr + px.len()].copy_from_slice(&px);
            Ok(())
        }
        _ => Err(PhysicsError::Internal(
            "compiled terrain texture does not have the baked size".into(),
        )),
    }
}

/// MuJoCo's `mjuu_z2quat`: the rotation taking +z to `d`.
fn quat_z_to(d: [f64; 3]) -> [f64; 4] {
    let (ax, ay) = (-d[1], d[0]); // z x d
    let s = (ax * ax + ay * ay).sqrt();
    if s < 1e-10 {
        return if d[2] >= 0.0 {
            [1.0, 0.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0, 0.0]
        };
    }
    let ang = s.atan2(d[2]);
    let k = (ang / 2.0).sin() / s;
    [(ang / 2.0).cos(), ax * k, ay * k, 0.0]
}

/// Everything MuJoCo derives from a `fromto` capsule, so a piece can be re-seated in place and
/// still equal a fresh compile.
struct CapsuleParams {
    pos: [f64; 3],
    quat: [f64; 4],
    size: [f64; 3],
    rbound: f64,
    aabb: [f64; 6],
}

fn capsule_params(piece: &RoutePiece) -> CapsuleParams {
    let (a, b) = (um3_to_m(piece.from), um3_to_m(piece.to));
    // For `fromto` MuJoCo points the geom's +z axis from the second point towards the first.
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let (r, half) = (um_to_m(piece.radius_um), len / 2.0);
    CapsuleParams {
        pos: [
            (a[0] + b[0]) / 2.0,
            (a[1] + b[1]) / 2.0,
            (a[2] + b[2]) / 2.0,
        ],
        quat: quat_z_to(d),
        size: [r, half, 0.0],
        rbound: r + half,
        aabb: [0.0, 0.0, 0.0, r, r, r + half],
    }
}

/// Moves entity bodies, route pieces and trees onto the current ground (`old` is the layout the
/// model was last seated with).
fn reseat(model: &mut MjModel, ids: &Ids, layout: &Layout, old: &Layout) {
    for (placement, &body) in layout.entities.iter().zip(&ids.entity_bodies) {
        model.body_pos_mut()[body][2] = um_to_m(placement.body_pos_um[2]);
    }
    for (pieces, geoms) in [
        (&layout.routes, &ids.route_geoms),
        (&layout.ribbons, &ids.ribbon_geoms),
        (&layout.wires, &ids.wire_geoms),
    ] {
        for (piece, &geom) in pieces.iter().zip(geoms) {
            let p = capsule_params(piece);
            model.geom_pos_mut()[geom] = p.pos;
            model.geom_quat_mut()[geom] = p.quat;
            model.geom_size_mut()[geom] = p.size;
            model.geom_rbound_mut()[geom] = p.rbound;
            model.geom_aabb_mut()[geom] = p.aabb;
        }
    }
    // A tree only moves up or down with the ground. MuJoCo keeps a mesh geom's frame at the
    // mesh's centre, so the crown is shifted by the change rather than set from the base.
    for ((tree, was), &(crown, trunk)) in layout.trees.iter().zip(&old.trees).zip(&ids.tree_geoms) {
        let dz = um_to_m(tree.base_um[2]) - um_to_m(was.base_um[2]);
        if dz != 0.0 {
            model.geom_pos_mut()[crown][2] += dz;
        }
        if let Some(trunk) = trunk {
            let (_, height) = crate::maplayers::trunk_box(tree.shape);
            model.geom_pos_mut()[trunk][2] = um_to_m(tree.base_um[2] + height / 2);
        }
    }
}

impl PhysicsScene {
    /// Compile a MuJoCo model for one neighbourhood with the default [`SceneOptions`].
    ///
    /// Scene coordinates are the exercise-wide coordinates minus `neighbourhood.origin` (metres,
    /// `f32`-safe); `z` is absolute. `extent`, `znear` and `zfar` are written explicitly from the
    /// patch size so a 3 km overview and a 20 m close-up of a drone both render.
    ///
    /// Everything is validated before MuJoCo is called, so bad input is an `Err`, never an abort.
    pub fn build(n: &SceneNeighbourhood) -> Result<PhysicsScene, PhysicsError> {
        Self::build_with(n, &SceneOptions::default())
    }

    /// [`build`](Self::build) with explicit shadow, multisampling and offscreen-size settings.
    pub fn build_with(
        n: &SceneNeighbourhood,
        opts: &SceneOptions,
    ) -> Result<PhysicsScene, PhysicsError> {
        Self::build_with_extras(n, &SceneExtras::default(), opts)
    }

    /// [`build_with`](Self::build_with) plus the map layers of a real-terrain pack around the
    /// neighbourhood (see [`crate::layers_for`]): the terrain texture is painted from the land
    /// cover, roads, rail and water, and trees are added. Layers are display only: nothing from
    /// them collides, is hit by [`cast_ray`](Self::cast_ray) or changes a read-back. Empty layers
    /// give exactly the scene [`build_with`](Self::build_with) gives.
    pub fn build_layered(
        n: &SceneNeighbourhood,
        layers: &MapLayers,
        opts: &SceneOptions,
    ) -> Result<PhysicsScene, PhysicsError> {
        let extras = SceneExtras { layers: layers.clone(), ..SceneExtras::default() };
        Self::build_with_extras(n, &extras, opts)
    }

    /// [`build_layered`](Self::build_layered) with a window of the pack's satellite photograph and
    /// the choice of ground ([`GroundLook`](crate::GroundLook)): with `satellite` the terrain
    /// texture is the photograph (roads, rail and waterways lightly over it with
    /// `roads_over_photo`), otherwise the land-cover painting. Trees are the same either way.
    pub fn build_with_extras(
        n: &SceneNeighbourhood,
        extras: &SceneExtras,
        opts: &SceneOptions,
    ) -> Result<PhysicsScene, PhysicsError> {
        opts.validate()?;
        let spec = layout::validate(n, extras)?;
        let layout = Layout::compute(&spec)?;
        let xml = mjcf::render(&spec, &layout, opts);

        let mut model = MjModel::from_xml_string(&xml).map_err(compile_error)?;
        let ids = Ids::look_up(&model, &layout, &spec.grid)?;
        write_hfield_block(
            &mut model,
            ids.hfield_adr,
            &spec.grid,
            0,
            0,
            spec.grid.cols,
            spec.grid.rows,
        );
        write_terrain_texture(&mut model, &spec)?;
        let mut data =
            MjData::try_new(Box::new(model)).map_err(|e| PhysicsError::Data(e.to_string()))?;
        data.forward_kinematics();
        Ok(PhysicsScene {
            data,
            xml,
            revision: n.revision,
            spec,
            layout,
            opts: *opts,
            ids,
            terrain_generation: 0,
        })
    }

    /// The `revision` of the neighbourhood this scene was built from.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Exercise-wide position of the scene's local origin.
    pub fn origin(&self) -> PointMm {
        self.spec.origin
    }

    /// The area the height field covers, exercise-wide. `max` is the north-east-most sample and
    /// is **inclusive** (unlike [`RectMm::contains`], which is half-open).
    pub fn terrain_bounds_mm(&self) -> RectMm {
        let g = &self.spec.grid;
        RectMm {
            min: PointMm::new(g.west_mm(), g.south_mm()),
            max: PointMm::new(g.east_mm(), g.north_mm()),
        }
    }

    /// Increases every time the height-field samples change, so a renderer knows to re-upload them.
    pub fn terrain_generation(&self) -> u64 {
        self.terrain_generation
    }

    fn scene_xy(&self, x_mm: i64, y_mm: i64) -> (f64, f64) {
        let o = self.spec.origin;
        (
            (i128::from(x_mm) - i128::from(o.x_mm)) as f64 / 1000.0,
            (i128::from(y_mm) - i128::from(o.y_mm)) as f64 / 1000.0,
        )
    }

    /// Pose a vehicle body (mocap) at an exercise-wide position. `false` if the scene has no
    /// vehicle with this ID.
    pub fn set_vehicle_pos(&mut self, id: &str, pos: PosMm) -> bool {
        let Some(slot) = self.ids.vehicles.get(id).copied() else {
            return false;
        };
        let (x, y) = self.scene_xy(pos.x_mm, pos.y_mm);
        self.data.mocap_pos_mut()[slot.mocap] = [x, y, pos.z_mm as f64 / 1000.0];
        self.data.forward_kinematics();
        true
    }

    /// Turn a vehicle about +z, counter-clockwise from east, in millidegrees. `false` if unknown.
    /// The body faces +x at yaw 0.
    pub fn set_vehicle_yaw_mdeg(&mut self, id: &str, yaw_mdeg: i32) -> bool {
        let Some(slot) = self.ids.vehicles.get(id).copied() else {
            return false;
        };
        let half = (f64::from(yaw_mdeg) / 1000.0).to_radians() / 2.0;
        self.data.mocap_quat_mut()[slot.mocap] = [half.cos(), 0.0, 0.0, half.sin()];
        self.data.forward_kinematics();
        true
    }

    /// Where MuJoCo says the vehicle body is, as exercise-wide millimetres rounded to nearest:
    /// the "3D read-back" compared with the snapshot position.
    pub fn vehicle_pos(&self, id: &str) -> Option<PosMm> {
        let slot = self.ids.vehicles.get(id)?;
        let p = self.data.xpos()[slot.body];
        let o = self.spec.origin;
        Some(PosMm::new(
            to_mm(p[0]).saturating_add(o.x_mm),
            to_mm(p[1]).saturating_add(o.y_mm),
            to_mm(p[2]),
        ))
    }

    /// IDs of the scene's vehicles, sorted.
    pub fn vehicle_ids(&self) -> Vec<String> {
        self.ids.vehicles.keys().cloned().collect()
    }

    /// Vertical ray from above at an exercise-wide `(x, y)`: ground height in millimetres as
    /// MuJoCo sees it (ray against the height field only). `None` outside the height field.
    pub fn ground_z_mm(&self, x_mm: i64, y_mm: i64) -> Option<i64> {
        let g = &self.spec.grid;
        if !g.contains(x_mm, y_mm) {
            return None;
        }
        let (sx, sy) = self.scene_xy(x_mm, y_mm);
        let (west, south) = self.scene_xy(g.west_mm(), g.south_mm());
        let (east, north) = self.scene_xy(g.east_mm(), g.north_mm());
        let sx = sx.clamp(west + EDGE_INSET_M, east - EDGE_INSET_M);
        let sy = sy.clamp(south + EDGE_INSET_M, north - EDGE_INSET_M);
        let top = g.z_max_mm as f64 / 1000.0 + 100.0;
        let dist = self.data.ray_hfield(
            self.ids.terrain_geom,
            &[sx, sy, top],
            &[0.0, 0.0, -1.0],
            None,
        );
        (dist >= 0.0).then(|| to_mm(top - dist))
    }

    /// Cast a ray from an exercise-wide point along `dir` (any non-zero length; it is
    /// normalised) and report the nearest hit. With `solid_only` the ray sees only collision
    /// geometry (terrain, obstacle entities, vehicle bodies): an open barrier, a drawn route and
    /// the findability markers are skipped. `None` for no hit or a non-finite / zero direction.
    pub fn cast_ray(&mut self, from: PosMm, dir: [f64; 3], solid_only: bool) -> Option<RayHit> {
        let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if !norm.is_finite() || norm < 1e-9 {
            return None;
        }
        let unit = [dir[0] / norm, dir[1] / norm, dir[2] / norm];
        let (x, y) = self.scene_xy(from.x_mm, from.y_mm);
        let start = [x, y, from.z_mm as f64 / 1000.0];
        // Trees (group 3) are for looking at: no ray sees them.
        let groups: [u8; 6] = if solid_only {
            [1, 0, 0, 0, 0, 0]
        } else {
            [1, 1, 1, 0, 1, 1]
        };
        // The conductors between towers are for looking at: no ray stops on them.
        let (geom, dist) = self
            .data
            .ray(&start, &unit, Some(&groups), true, self.ids.wires_body, None);
        let geom = geom?;
        if dist < 0.0 {
            return None;
        }
        let o = self.spec.origin;
        let point = PosMm::new(
            to_mm(start[0] + unit[0] * dist).saturating_add(o.x_mm),
            to_mm(start[1] + unit[1] * dist).saturating_add(o.y_mm),
            to_mm(start[2] + unit[2] * dist),
        );
        Some(RayHit {
            target: self.target_of(geom),
            distance_mm: to_mm(dist),
            point,
        })
    }

    fn target_of(&self, geom: usize) -> RayTarget {
        let model = self.data.model();
        let body = model.geom_bodyid()[geom] as usize;
        if body != 0 {
            let name = model.id_to_name(MjtObjBase::mjOBJ_BODY, body).unwrap_or("");
            if let Some(id) = name.strip_prefix("entity:") {
                return RayTarget::Entity(id.to_owned());
            }
            if let Some(id) = name.strip_prefix("vehicle:") {
                return RayTarget::Vehicle(id.to_owned());
            }
        }
        match model
            .id_to_name(MjtObjBase::mjOBJ_GEOM, geom)
            .and_then(|n| n.strip_prefix("route:"))
        {
            Some(rest) => {
                RayTarget::Route(rest.rsplit_once(':').map_or(rest, |(id, _)| id).to_owned())
            }
            None => RayTarget::Terrain,
        }
    }

    fn entity_bodies(&self) -> impl Iterator<Item = (usize, &str)> {
        let model = self.data.model();
        (1..model.ffi().nbody as usize).filter_map(move |b| {
            let name = model.id_to_name(MjtObjBase::mjOBJ_BODY, b)?;
            name.strip_prefix("entity:").map(|id| (b, id))
        })
    }

    /// IDs of every entity that has collision geometry in the scene, sorted. Derived from the
    /// geoms actually in the compiled model (a non-zero `contype` or `conaffinity`), not from the
    /// input list: an entity that was removed, or is not an obstacle, is not in it.
    pub fn collider_entity_ids(&self) -> Vec<String> {
        let model = self.data.model();
        let (bodies, contype, conaffinity) = (
            model.geom_bodyid(),
            model.geom_contype(),
            model.geom_conaffinity(),
        );
        let mut out = BTreeSet::new();
        for g in 0..model.ffi().ngeom as usize {
            if contype[g] == 0 && conaffinity[g] == 0 {
                continue;
            }
            let body = bodies[g] as usize;
            if let Some(id) = model
                .id_to_name(MjtObjBase::mjOBJ_BODY, body)
                .and_then(|n| n.strip_prefix("entity:"))
            {
                out.insert(id.to_owned());
            }
        }
        out.into_iter().collect()
    }

    /// IDs of every entity drawn in the scene (every `entity:<id>` body of the compiled model), sorted.
    pub fn entity_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.entity_bodies().map(|(_, id)| id.to_owned()).collect();
        ids.sort();
        ids
    }

    /// Replace height samples in place: same grid, same fixed normalisation, same compiled model
    /// (a renderer re-uploads the height field when [`terrain_generation`](Self::terrain_generation)
    /// changes). The patch may be the whole grid or any block inside it, in the same lattice.
    /// Entities and drawn route pieces are re-seated on the new ground, so the scene equals one
    /// built from the edited terrain. Returns the number of samples whose value changed.
    ///
    /// All checks run first: on `Err` nothing has changed.
    pub fn update_terrain(&mut self, patch: &HeightPatch) -> Result<usize, PhysicsError> {
        let (c0, r0) = {
            let g = &self.spec.grid;
            if patch.cols == 0 || patch.rows == 0 {
                return Err(PhysicsError::invalid(
                    "terrain update",
                    "the patch has no samples",
                ));
            }
            let offset = layout::patch_offset(g, patch)?;
            layout::check_samples(patch, g.z_quantum_mm, g.z_min_mm, g.z_max_mm)?;
            offset
        };

        let mut grid = self.spec.grid.clone();
        let mut changed = 0usize;
        for pr in 0..patch.rows {
            for pc in 0..patch.cols {
                let idx = (r0 + pr) as usize * grid.cols as usize + (c0 + pc) as usize;
                let q = patch.heights_q[pr as usize * patch.cols as usize + pc as usize];
                if grid.heights_q[idx] != q {
                    grid.heights_q[idx] = q;
                    changed += 1;
                }
            }
        }
        if changed == 0 {
            return Ok(0);
        }

        let old_grid = std::mem::replace(&mut self.spec.grid, grid);
        match self.apply_terrain(c0, r0, patch.cols, patch.rows) {
            Ok(()) => {
                self.terrain_generation += 1;
                Ok(changed)
            }
            Err(e) => {
                self.spec.grid = old_grid;
                Err(e)
            }
        }
    }

    /// Re-derive the layout from `self.spec.grid` and write it into a copy of the model, which
    /// then replaces the live one. Either everything is applied or `self` is unchanged.
    fn apply_terrain(
        &mut self,
        c0: u32,
        r0: u32,
        cols: u32,
        rows: u32,
    ) -> Result<(), PhysicsError> {
        let layout = Layout::compute(&self.spec)?;
        if layout.routes.len() != self.layout.routes.len()
            || layout.ribbons.len() != self.layout.ribbons.len()
            || layout.wires.len() != self.layout.wires.len()
            || layout.entities.len() != self.layout.entities.len()
            || layout.trees.len() != self.layout.trees.len()
        {
            return Err(PhysicsError::Internal(
                "a terrain edit changed the number of drawn objects".into(),
            ));
        }
        // Clone-modify-swap keeps the wrapper's safe API: no `unsafe` access to the live model.
        let mut model = self.data.model().clone();
        write_hfield_block(
            &mut model,
            self.ids.hfield_adr,
            &self.spec.grid,
            c0,
            r0,
            cols,
            rows,
        );
        write_terrain_texture(&mut model, &self.spec)?;
        reseat(&mut model, &self.ids, &layout, &self.layout);
        self.data
            .try_swap_model(Box::new(model))
            .map_err(|e| PhysicsError::Internal(e.to_string()))?;
        self.data.forward_kinematics();
        self.xml = mjcf::render(&self.spec, &layout, &self.opts);
        self.layout = layout;
        Ok(())
    }

    /// Index of the terrain colour texture in the compiled model, for a renderer that re-uploads
    /// it (with the height field) when [`terrain_generation`](Self::terrain_generation) changes.
    pub fn terrain_texture_id(&self) -> Option<usize> {
        self.data
            .model()
            .name_to_id(MjtObjBase::mjOBJ_TEXTURE, TERRAIN_TEXTURE)
    }

    /// What the map layers added to the scene (all zero without layers).
    pub fn layer_stats(&self) -> LayerStats {
        match &self.spec.layers {
            None => LayerStats::default(),
            Some(l) => LayerStats {
                areas: l.areas,
                lines: l.lines,
                texture_size: [l.cover.w, l.cover.h],
                mapped_trees: l.mapped_trees,
                placed_trees: l.trees.len() - l.mapped_trees,
                satellite: l.satellite,
            },
        }
    }

    /// Size of the scene.
    pub fn stats(&self) -> SceneStats {
        let model = self.data.model();
        let ffi = model.ffi();
        SceneStats {
            n_geoms: ffi.ngeom as usize,
            n_bodies: ffi.nbody as usize,
            hfield_rows: model.hfield_nrow()[0] as usize,
            hfield_cols: model.hfield_ncol()[0] as usize,
            hfield_samples: ffi.nhfielddata as usize,
            entity_count: self.entity_bodies().count(),
            vehicle_count: ffi.nmocap as usize,
            mjmodel_bytes: model.size(),
        }
    }

    /// The compiled model.
    pub fn model(&self) -> &MjModel {
        self.data.model()
    }

    /// The simulation data (positions of every body, geom and mocap target).
    pub fn data(&self) -> &SceneData {
        &self.data
    }

    /// Mutable simulation data for the render worker. Posing a vehicle through
    /// [`set_vehicle_pos`](Self::set_vehicle_pos) is preferred: it keeps read-back in step.
    pub fn data_mut(&mut self) -> &mut SceneData {
        &mut self.data
    }

    /// The MJCF the current model was built from. A pure function of the neighbourhood (and the
    /// current height samples, through their SHA-256 in a comment): byte-identical for the same
    /// input in any order, and regenerated after [`update_terrain`](Self::update_terrain). The
    /// height samples themselves are written into the compiled model after loading.
    pub fn model_xml(&self) -> &str {
        &self.xml
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mujoco_compile_error_comes_back_verbatim_as_an_err() {
        let err = MjModel::from_xml_string(
            "<mujoco><worldbody><geom type='nonsense'/></worldbody></mujoco>",
        )
        .unwrap_err();
        let PhysicsError::Compile(text) = compile_error(err) else {
            panic!("not a compile error")
        };
        assert!(
            text.contains("nonsense"),
            "MuJoCo's own message is kept: {text}"
        );
        let err = MjModel::from_xml_string("<mujoco><worldbody>").unwrap_err();
        assert!(matches!(compile_error(err), PhysicsError::Compile(m) if !m.is_empty()));
    }

    #[test]
    fn fromto_capsules_point_their_z_axis_from_the_second_point_to_the_first() {
        // Standing capsule, from low to high: +z of the geom is straight down.
        let q = quat_z_to([0.0, 0.0, -1.0]);
        assert!((q[1].abs() - 1.0).abs() < 1e-12 || (q[2].abs() - 1.0).abs() < 1e-12);
        assert_eq!(quat_z_to([0.0, 0.0, 2.0]), [1.0, 0.0, 0.0, 0.0]);
        // 90 degrees about +y takes +z to +x.
        let q = quat_z_to([3.0, 0.0, 0.0]);
        assert!(
            (q[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12
                && (q[2] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12
        );
    }
}
