//! Scene construction: MJCF text in memory -> `MjModel` -> height field filled in place.
//!
//! No window, no GL: this is the part that would live in `gor-physics`.

use std::time::Instant;

use g0_proto::terrain;
use mujoco_rs::prelude::*;

pub type Data = MjData<Box<MjModel>>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneParams {
    /// Height-field samples per side.
    pub samples: u32,
    /// Offscreen framebuffer size requested from MuJoCo (`visual/global offwidth/offheight`).
    pub off_width: u32,
    pub off_height: u32,
    /// Offscreen MSAA samples (`visual/quality offsamples`).
    pub msaa: u32,
    /// Sun casts shadows (adds a shadow-map pass over the whole scene).
    pub shadows: bool,
}

impl Default for SceneParams {
    fn default() -> Self {
        Self { samples: 193, off_width: 1920, off_height: 1080, msaa: 4, shadows: false }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BuildTimings {
    /// `mj_loadXML` on the in-memory string (parse + compile).
    pub compile_ms: f32,
    /// Evaluating the generator and writing `hfield_data`.
    pub fill_ms: f32,
    /// `mj_makeData` + forward kinematics.
    pub data_ms: f32,
}

/// Ids looked up once after each (re)build.
#[derive(Debug, Clone, Copy)]
pub struct SceneIds {
    pub drone_body: usize,
    pub drone_mocap: usize,
    pub terrain_geom: usize,
}

/// The MJCF for the spike scene. The height field is declared by size only (`nrow`/`ncol`); its
/// samples are written into the compiled model by [`fill_hfield`].
pub fn scene_xml(p: &SceneParams) -> String {
    let n = p.samples;
    let half = terrain::HALF_TILE_M;
    let building_z = terrain::height(terrain::BUILDING_XY[0], terrain::BUILDING_XY[1]) + terrain::BUILDING_HALF[2];
    let tower_z = terrain::height(terrain::TOWER_XY[0], terrain::TOWER_XY[1]) + terrain::TOWER_HEIGHT_M / 2.0;
    let tower_half_len = terrain::TOWER_HEIGHT_M / 2.0 - terrain::TOWER_RADIUS_M;
    let shadow = if p.shadows { "true" } else { "false" };
    format!(
        r#"<mujoco model="g0-view3d">
  <compiler angle="degree"/>
  <!-- extent fixes the length scale MuJoCo multiplies znear/zfar by: near = 0.3 m, far = 15 km -->
  <statistic extent="3000" center="0 0 0" meansize="1"/>
  <visual>
    <global fovy="{fovy}" offwidth="{ow}" offheight="{oh}"/>
    <quality offsamples="{msaa}" shadowsize="2048"/>
    <map znear="0.0001" zfar="5" shadowclip="0.1"/>
    <headlight ambient="0.28 0.28 0.28" diffuse="0.12 0.12 0.12" specular="0 0 0"/>
  </visual>
  <asset>
    <texture name="sky" type="skybox" builtin="gradient" rgb1="0.42 0.60 0.85" rgb2="0.80 0.87 0.95" width="128" height="768"/>
    <hfield name="terrain" nrow="{n}" ncol="{n}" size="{half} {half} {zrange} 1"/>
    <!-- 2x2 checker repeated 16x16 over the tile: one check = 96 m, which makes relief, scale and
         orientation readable without any real imagery. -->
    <texture name="terrain_tex" type="2d" builtin="checker" rgb1="0.40 0.53 0.29" rgb2="0.33 0.46 0.25"
             mark="edge" markrgb="0.24 0.34 0.19" width="256" height="256"/>
    <material name="terrain_mat" texture="terrain_tex" texrepeat="16 16" texuniform="false" specular="0" shininess="0"/>
    <material name="marker" rgba="1.0 0.35 0.05 1" emission="1" specular="0" shininess="0"/>
    <material name="drone_dark" rgba="0.13 0.13 0.15 1" specular="0.3" shininess="0.5"/>
    <material name="rotor" rgba="0.20 0.55 0.90 0.75" specular="0.2" shininess="0.3"/>
  </asset>
  <worldbody>
    <light name="sun" mode="fixed" directional="true" pos="0 0 2000" dir="-0.62 -0.42 -0.66"
           diffuse="0.95 0.92 0.85" ambient="0.05 0.05 0.05" specular="0.05 0.05 0.05" castshadow="{shadow}"/>
    <geom name="terrain" type="hfield" hfield="terrain" pos="0 0 {zmin}" material="terrain_mat"/>
    <body name="building" pos="{bx} {by} {bz}">
      <geom name="building_geom" type="box" size="{bhx} {bhy} {bhz}" rgba="0.82 0.80 0.72 1"/>
    </body>
    <body name="tower" pos="{tx} {ty} {tz}">
      <geom name="tower_geom" type="capsule" size="{tr} {thl}" rgba="0.78 0.20 0.18 1"/>
    </body>
    <body name="drone" mocap="true" pos="0 0 60">
      <geom name="drone_hub" type="box" size="0.14 0.14 0.045" material="drone_dark"/>
      <geom name="drone_arm_a" type="capsule" fromto="-0.42 -0.42 0 0.42 0.42 0" size="0.022" material="drone_dark"/>
      <geom name="drone_arm_b" type="capsule" fromto="-0.42 0.42 0 0.42 -0.42 0" size="0.022" material="drone_dark"/>
      <geom name="drone_rotor_ne" type="cylinder" pos="0.42 0.42 0.05" size="0.18 0.006" material="rotor"/>
      <geom name="drone_rotor_nw" type="cylinder" pos="-0.42 0.42 0.05" size="0.18 0.006" material="rotor"/>
      <geom name="drone_rotor_sw" type="cylinder" pos="-0.42 -0.42 0.05" size="0.18 0.006" material="rotor"/>
      <geom name="drone_rotor_se" type="cylinder" pos="0.42 -0.42 0.05" size="0.18 0.006" material="rotor"/>
      <!-- Findability aid, not part of the vehicle: a thin emissive pole with a beacon on top. -->
      <geom name="drone_marker_pole" type="capsule" fromto="0 0 0.8 0 0 80" size="0.10" material="marker"/>
      <geom name="drone_marker_beacon" type="sphere" pos="0 0 80" size="5" material="marker"/>
    </body>
  </worldbody>
</mujoco>
"#,
        fovy = g0_proto::FOVY_DEG,
        ow = p.off_width,
        oh = p.off_height,
        msaa = p.msaa,
        zrange = terrain::Z_RANGE_M,
        zmin = terrain::Z_MIN_M,
        bx = terrain::BUILDING_XY[0],
        by = terrain::BUILDING_XY[1],
        bz = building_z,
        bhx = terrain::BUILDING_HALF[0],
        bhy = terrain::BUILDING_HALF[1],
        bhz = terrain::BUILDING_HALF[2],
        tx = terrain::TOWER_XY[0],
        ty = terrain::TOWER_XY[1],
        tz = tower_z,
        tr = terrain::TOWER_RADIUS_M,
        thl = tower_half_len,
    )
}

/// Writes the generator's samples into the model's (single) height field.
///
/// MuJoCo keeps `hfield_data` as `f32` normalised to `0..1`, row-major, **row 0 = south edge**,
/// column 0 = west edge. World height = `geom_pos.z + value * hfield_size[2]`.
pub fn fill_hfield(model: &mut MjModel) {
    let n = model.hfield_nrow()[0] as usize;
    assert_eq!(model.hfield_ncol()[0] as usize, n, "the spike uses square height fields");
    let adr = model.hfield_adr()[0] as usize;
    let grid = terrain::normalised_grid(n);
    model.hfield_data_mut()[adr..adr + n * n].copy_from_slice(&grid);
}

/// Compiles the scene and returns the data (which owns the model).
pub fn build(p: &SceneParams) -> Result<(Data, SceneIds, BuildTimings), String> {
    build_from_xml(&scene_xml(p))
}

pub fn build_from_xml(xml: &str) -> Result<(Data, SceneIds, BuildTimings), String> {
    let t0 = Instant::now();
    let mut model = MjModel::from_xml_string(xml).map_err(|e| format!("MJCF compile failed: {e}: {e:?}"))?;
    let compile_ms = ms(t0);

    let t1 = Instant::now();
    fill_hfield(&mut model);
    let fill_ms = ms(t1);

    let t2 = Instant::now();
    let ids = ids(&model)?;
    let mut data = MjData::try_new(Box::new(model)).map_err(|e| format!("mj_makeData failed: {e}"))?;
    data.forward_kinematics();
    let data_ms = ms(t2);

    Ok((data, ids, BuildTimings { compile_ms, fill_ms, data_ms }))
}

pub fn ids(model: &MjModel) -> Result<SceneIds, String> {
    let drone_body = model.name_to_id(MjtObjBase::mjOBJ_BODY, "drone").ok_or("no body named 'drone'")?;
    let mocap = model.body_mocapid()[drone_body];
    if mocap < 0 {
        return Err("body 'drone' is not a mocap body".into());
    }
    let terrain_geom = model.name_to_id(MjtObjBase::mjOBJ_GEOM, "terrain").ok_or("no geom named 'terrain'")?;
    Ok(SceneIds { drone_body, drone_mocap: mocap as usize, terrain_geom })
}

/// Moves the mocap drone and recomputes body/geom/light poses. Returns the body position MuJoCo
/// computed (not the value passed in).
pub fn set_drone(data: &mut Data, ids: &SceneIds, pos: [f64; 3]) -> [f64; 3] {
    data.mocap_pos_mut()[ids.drone_mocap] = pos;
    data.forward_kinematics();
    data.xpos()[ids.drone_body]
}

/// Adds `delta_m` metres to a patch of samples. Returns the number of samples that hit the
/// normalisation limits (0 as long as the fixed range has headroom).
pub fn edit_patch(data: &mut Data, row0: usize, col0: usize, rows: usize, cols: usize, delta_m: f32) -> usize {
    // SAFETY: only height samples change; no size, address or index table is touched.
    let model = unsafe { data.model_mut() };
    let nrow = model.hfield_nrow()[0] as usize;
    let ncol = model.hfield_ncol()[0] as usize;
    let adr = model.hfield_adr()[0] as usize;
    let delta = delta_m / terrain::Z_RANGE_M as f32;
    let mut clamped = 0;
    let samples = model.hfield_data_mut();
    for r in row0.min(nrow)..(row0 + rows).min(nrow) {
        for c in col0.min(ncol)..(col0 + cols).min(ncol) {
            let v = &mut samples[adr + r * ncol + c];
            let raised = *v + delta;
            if !(0.0..=1.0).contains(&raised) {
                clamped += 1;
            }
            *v = raised.clamp(0.0, 1.0);
        }
    }
    clamped
}

/// Terrain height from a vertical `mj_rayHfield` cast, or NaN on a miss.
pub fn hfield_height(data: &Data, ids: &SceneIds, x: f64, y: f64) -> f64 {
    let top = terrain::Z_MAX_M + 100.0;
    let dist = data.ray_hfield(ids.terrain_geom, &[x, y, top], &[0.0, 0.0, -1.0], None);
    if dist < 0.0 { f64::NAN } else { top - dist }
}

/// Height and geom name from a vertical `mj_ray` cast against every geom, or NaN on a miss.
pub fn ray_height(data: &mut Data, x: f64, y: f64) -> (f64, String) {
    let top = terrain::Z_MAX_M + 100.0;
    let (geom, dist) = data.ray(&[x, y, top], &[0.0, 0.0, -1.0], None, true, None, None);
    match geom {
        Some(id) if dist >= 0.0 => {
            let name = data.model().id_to_name(MjtObjBase::mjOBJ_GEOM, id).unwrap_or("").to_owned();
            (top - dist, name)
        }
        _ => (f64::NAN, String::new()),
    }
}

pub fn ms(t: Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
}
