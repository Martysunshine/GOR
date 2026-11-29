//! The MJCF text of a scene.
//!
//! It is a **pure function** of the validated input: bodies are written in ID order, every length
//! is an integer number of micrometres printed as decimal metres, and no floating-point value is
//! ever formatted (the few ratios MuJoCo wants are integer fractions printed to nine places). Two
//! builds from the same neighbourhood, in any input order, give byte-identical text.
//!
//! The height samples are **not** in the text. MuJoCo normalises an `elevation` attribute to the
//! data's own minimum and maximum, which would rescale the whole scene on every edit; instead the
//! samples are written into the compiled model with the pack-wide fixed normalisation. A comment
//! carries the SHA-256 of the samples so that different terrain still gives different text.
//!
//! Collision groups used below: group 0 = solid geometry (terrain, obstacles, vehicle bodies),
//! group 1 = visual only (open barriers, route overlays, rotors), group 2 = findability markers,
//! group 3 = trees of the map layers (visual only; no ray query includes this group).

use crate::error::PhysicsError;
use crate::models;
use crate::layout::{
    EntityPlacement, Layout, LocalGeom, RoutePiece, Spec, TreePlacement, Um3, VehiclePlacement,
};
use gor_core::canon::sha256_hex;
use gor_core::snapshot::MotionKind;
use std::fmt::Write;

/// Name of the static body that holds the conductors between towers.
pub(crate) const WIRES_BODY: &str = "wires";
/// Name of the static body that holds the trees of the map layers.
pub(crate) const TREES_BODY: &str = "trees";

/// Rendering-related model settings. The defaults are what the 3D worker expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneOptions {
    /// Whether the sun casts shadows (an extra shadow-map pass over the whole scene).
    pub shadows: bool,
    /// Offscreen multisampling (`visual/quality offsamples`), 0..=16.
    pub msaa_samples: u32,
    /// Offscreen framebuffer size (`visual/global offwidth/offheight`). A frame can be at most this big.
    pub offscreen_width: u32,
    pub offscreen_height: u32,
}

impl Default for SceneOptions {
    fn default() -> Self {
        Self {
            shadows: false,
            msaa_samples: 4,
            offscreen_width: 1920,
            offscreen_height: 1080,
        }
    }
}

impl SceneOptions {
    pub(crate) fn validate(&self) -> Result<(), PhysicsError> {
        if self.msaa_samples > 16 {
            return Err(PhysicsError::invalid(
                "msaa_samples",
                format!("{} must be 0..=16", self.msaa_samples),
            ));
        }
        for (field, v) in [
            ("offscreen_width", self.offscreen_width),
            ("offscreen_height", self.offscreen_height),
        ] {
            if !(16..=8192).contains(&v) {
                return Err(PhysicsError::invalid(
                    field,
                    format!("{v} must be 16..=8192"),
                ));
            }
        }
        Ok(())
    }
}

/// Distance of the near clip plane, micrometres (0.2 m: a 1.2 m drone fills the view from ~2 m).
const ZNEAR_UM: i64 = 200_000;
/// Smallest far clip plane, micrometres (3 km).
const ZFAR_MIN_UM: i64 = 3_000_000_000;
/// Smallest extent, micrometres (10 m).
const EXTENT_MIN_UM: i64 = 10_000_000;
/// Height of a vehicle's findability pole, metres. Short on purpose: a tall pole over the vehicle
/// shows up as a vertical line through the sky when the camera looks along it.
pub(crate) const MARKER_POLE_M: &str = "8";

/// `value / 10^decimals` as text: no exponent, no trailing zeros, `-0` never printed.
pub(crate) fn fmt_fixed(value: i64, decimals: u32) -> String {
    let scale = 10i128.pow(decimals);
    let v = i128::from(value);
    let (ip, fp) = (v.abs() / scale, v.abs() % scale);
    let mut s = String::new();
    if v < 0 {
        s.push('-');
    }
    let _ = write!(s, "{ip}");
    if fp != 0 {
        let frac = format!("{fp:0width$}", width = decimals as usize);
        s.push('.');
        s.push_str(frac.trim_end_matches('0'));
    }
    s
}

/// Micrometres as metres.
pub(crate) fn m(um: i64) -> String {
    fmt_fixed(um, 6)
}

fn v3(p: Um3) -> String {
    format!("{} {} {}", m(p[0]), m(p[1]), m(p[2]))
}

/// `numerator / denominator` to nine decimals (both positive).
fn ratio(numerator: i64, denominator: i64) -> String {
    let scaled = crate::grid::div_round(
        i128::from(numerator) * 1_000_000_000,
        i128::from(denominator),
    );
    fmt_fixed(scaled as i64, 9)
}

/// View parameters derived from the patch alone.
pub(crate) struct View {
    pub extent_um: i64,
    pub zfar_um: i64,
}

pub(crate) fn view_of(spec: &Spec) -> View {
    let g = &spec.grid;
    let side_um = i64::from((g.cols - 1).max(g.rows - 1)) * g.cell_mm * 1000;
    let extent_um = side_um.max(EXTENT_MIN_UM);
    View {
        extent_um,
        zfar_um: (4 * extent_um).max(ZFAR_MIN_UM),
    }
}

pub(crate) fn render(spec: &Spec, layout: &Layout, opts: &SceneOptions) -> String {
    let g = &spec.grid;
    let view = view_of(spec);
    let t = &layout.terrain;
    let mut out =
        String::with_capacity(8 * 1024 + 400 * (layout.entities.len() + layout.routes.len()));

    let mut bytes = Vec::with_capacity(g.heights_q.len() * 2);
    for q in &g.heights_q {
        bytes.extend_from_slice(&q.to_le_bytes());
    }
    let centre_ground = g.ground_mm(
        (g.west_mm() + g.east_mm()) / 2,
        (g.south_mm() + g.north_mm()) / 2,
    );

    let _ = writeln!(out, "<mujoco model=\"gor-scene\">");
    let _ = writeln!(
        out,
        "  <!-- gor-physics scene; the height samples are written after compile, not listed here -->"
    );
    let _ = writeln!(
        out,
        "  <!-- terrain: {} x {} samples, cell {} mm, range {}..{} mm, sha256 {} -->",
        g.cols,
        g.rows,
        g.cell_mm,
        g.z_min_mm,
        g.z_max_mm,
        sha256_hex(&bytes)
    );
    if let Some(l) = &spec.layers {
        let ground = match (&l.imagery_digest, l.satellite) {
            (Some(d), true) => format!("the satellite photograph (sha256 {d}, contains modified Copernicus Sentinel data)"),
            (Some(d), false) => format!("the land-cover painting (a photograph, sha256 {d}, is available)"),
            (None, _) => "the land-cover painting".to_owned(),
        };
        let _ = writeln!(out, "  <!-- ground: {ground} -->");
        let _ = writeln!(
            out,
            "  <!-- map layers: {} areas, {} lines, sha256 {}; the terrain texture ({} x {} texels) is painted from them after compile -->",
            l.areas, l.lines, l.digest, l.cover.w, l.cover.h
        );
        let _ = writeln!(
            out,
            "  <!-- trees: {} mapped (OpenStreetMap natural=tree) and {} placed for illustration inside woods, parks, orchards, cemeteries and scrub (seeded by the polygon id; not individually mapped) -->",
            l.mapped_trees,
            l.trees.len() - l.mapped_trees
        );
    }
    let _ = writeln!(out, "  <compiler angle=\"degree\" eulerseq=\"xyz\"/>");
    let _ = writeln!(
        out,
        "  <!-- extent fixes the length scale MuJoCo multiplies znear/zfar by: near {} m, far {} m -->",
        m(ZNEAR_UM),
        m(view.zfar_um)
    );
    let _ = writeln!(
        out,
        "  <statistic center=\"{} {} {}\" extent=\"{}\" meansize=\"1\"/>",
        m(t.centre_um[0]),
        m(t.centre_um[1]),
        m(centre_ground * 1000),
        m(view.extent_um)
    );
    let _ = writeln!(out, "  <visual>");
    let _ = writeln!(
        out,
        "    <global fovy=\"45\" offwidth=\"{}\" offheight=\"{}\"/>",
        opts.offscreen_width, opts.offscreen_height
    );
    let _ = writeln!(
        out,
        "    <quality offsamples=\"{}\" shadowsize=\"2048\"/>",
        opts.msaa_samples
    );
    // Distance fog (the renderer turns the flag on) fades the far ground into the horizon colour,
    // so the edge of the patch never shows against the sky.
    let _ = writeln!(
        out,
        "    <map znear=\"{}\" zfar=\"{}\" shadowclip=\"0.1\" shadowscale=\"0.6\" fogstart=\"{}\" fogend=\"{}\" haze=\"0.3\"/>",
        ratio(ZNEAR_UM, view.extent_um),
        ratio(view.zfar_um, view.extent_um),
        ratio(view.extent_um * 45 / 100, view.extent_um),
        ratio(view.extent_um * 11 / 10, view.extent_um)
    );
    let _ = writeln!(out, "    <rgba fog=\"0.80 0.87 0.94 1\" haze=\"0.80 0.87 0.94 1\"/>");
    let _ = writeln!(
        out,
        "    <headlight ambient=\"0.38 0.39 0.41\" diffuse=\"0.10 0.10 0.10\" specular=\"0 0 0\"/>"
    );
    let _ = writeln!(out, "  </visual>");

    let (tex_w, tex_h) = match &spec.layers {
        Some(l) => (l.cover.w, l.cover.h),
        None => crate::texture::size_of(g),
    };
    let _ = writeln!(out, "  <asset>");
    let _ = writeln!(
        out,
        "    <texture name=\"sky\" type=\"skybox\" builtin=\"gradient\" rgb1=\"0.26 0.48 0.80\" rgb2=\"0.82 0.89 0.96\" width=\"128\" height=\"768\"/>"
    );
    let _ = writeln!(
        out,
        "    <hfield name=\"terrain\" nrow=\"{}\" ncol=\"{}\" size=\"{} {} {} 2\"/>",
        g.rows,
        g.cols,
        m(t.half_um[0]),
        m(t.half_um[1]),
        m(t.z_range_um)
    );
    let _ = writeln!(
        out,
        "    <!-- terrain colours are baked into this texture after compile (see texture.rs) -->"
    );
    let _ = writeln!(
        out,
        "    <texture name=\"terrain_tex\" type=\"2d\" builtin=\"flat\" rgb1=\"0.4 0.5 0.3\" width=\"{tex_w}\" height=\"{tex_h}\"/>"
    );
    let _ = writeln!(
        out,
        "    <material name=\"terrain_mat\" texture=\"terrain_tex\" texrepeat=\"1 1\" texuniform=\"false\" specular=\"0\" shininess=\"0\"/>"
    );
    for line in [
        "<material name=\"marker\" rgba=\"1 0.35 0.05 1\" emission=\"1\" specular=\"0\" shininess=\"0\"/>",
        "<material name=\"drone_dark\" rgba=\"0.13 0.13 0.15 1\" specular=\"0.3\" shininess=\"0.5\"/>",
        "<material name=\"rotor\" rgba=\"0.20 0.55 0.90 0.75\" specular=\"0.2\" shininess=\"0.3\"/>",
        "<material name=\"rover_body\" rgba=\"0.95 0.85 0.15 1\" specular=\"0.2\" shininess=\"0.3\"/>",
        "<material name=\"rover_wheel\" rgba=\"0.10 0.10 0.10 1\" specular=\"0\" shininess=\"0\"/>",
        "<material name=\"rover_cab\" rgba=\"0.16 0.18 0.22 1\" specular=\"0.3\" shininess=\"0.4\"/>",
        "<material name=\"rover_light\" rgba=\"1 0.80 0.20 1\" emission=\"1\" specular=\"0\" shininess=\"0\"/>",
        "<material name=\"drone_lens\" rgba=\"0.10 0.20 0.45 1\" specular=\"0.6\" shininess=\"0.8\"/>",
        "<material name=\"drone_front\" rgba=\"0.90 0.20 0.10 1\" specular=\"0\" shininess=\"0\"/>",
    ] {
        let _ = writeln!(out, "    {line}");
    }
    for e in &layout.entities {
        for line in models::assets(e) {
            let _ = writeln!(out, "    {line}");
        }
    }
    if !layout.trees.is_empty() {
        let _ = writeln!(
            out,
            "    <material name=\"tree\" specular=\"0\" shininess=\"0\"/>"
        );
        let mut shapes: Vec<usize> = layout.trees.iter().map(|t| t.shape).collect();
        shapes.sort_unstable();
        shapes.dedup();
        for shape in shapes {
            let _ = writeln!(out, "    {}", crate::maplayers::tree_mesh(shape));
        }
    }
    let _ = writeln!(out, "  </asset>");

    let _ = writeln!(out, "  <worldbody>");
    let _ = writeln!(
        out,
        "    <light name=\"sun\" mode=\"fixed\" directional=\"true\" pos=\"0 0 1000\" dir=\"-0.62 -0.42 -0.66\" diffuse=\"0.95 0.92 0.85\" ambient=\"0.05 0.05 0.05\" specular=\"0.05 0.05 0.05\" castshadow=\"{}\"/>",
        opts.shadows
    );
    let _ = writeln!(
        out,
        "    <geom name=\"terrain\" type=\"hfield\" hfield=\"terrain\" pos=\"{} {} {}\" material=\"terrain_mat\" contype=\"1\" conaffinity=\"1\" group=\"0\"/>",
        m(t.centre_um[0]),
        m(t.centre_um[1]),
        m(t.z_min_um)
    );
    for e in &layout.entities {
        entity(&mut out, e);
    }
    for r in &layout.ribbons {
        ribbon_piece(&mut out, r);
    }
    for r in &layout.routes {
        route_piece(&mut out, r);
    }
    if !layout.wires.is_empty() {
        // One static body holds every conductor, so that a ray can leave the whole bundle out.
        let _ = writeln!(out, "    <body name=\"{WIRES_BODY}\">");
        for w in &layout.wires {
            let _ = writeln!(
                out,
                "      <geom name=\"{}\" type=\"capsule\" fromto=\"{} {}\" size=\"{}\" rgba=\"0.14 0.14 0.16 1\" contype=\"0\" conaffinity=\"0\" group=\"1\"/>",
                w.name,
                v3(w.from),
                v3(w.to),
                m(w.radius_um)
            );
        }
        let _ = writeln!(out, "    </body>");
    }
    if !layout.trees.is_empty() {
        trees(&mut out, &layout.trees);
    }
    for v in &layout.vehicles {
        vehicle(&mut out, v);
    }
    let _ = writeln!(out, "  </worldbody>");
    let _ = writeln!(out, "</mujoco>");
    out
}

fn entity(out: &mut String, e: &EntityPlacement) {
    let (contact, group) = if e.solid {
        ("contype=\"1\" conaffinity=\"1\"", 0)
    } else {
        ("contype=\"0\" conaffinity=\"0\"", 1)
    };
    let _ = writeln!(
        out,
        "    <body name=\"entity:{id}\" pos=\"{pos}\" euler=\"0 0 {yaw}\">",
        id = e.id,
        pos = v3(e.body_pos_um),
        yaw = fmt_fixed(i64::from(e.yaw_mdeg), 3)
    );
    let shape = match &e.geom {
        LocalGeom::Box { centre, half } => format!(
            "type=\"box\" size=\"{}\" pos=\"{}\"",
            v3(*half),
            v3(*centre)
        ),
        LocalGeom::Cylinder { from, to, radius } => {
            format!(
                "type=\"cylinder\" fromto=\"{} {}\" size=\"{}\"",
                v3(*from),
                v3(*to),
                m(*radius)
            )
        }
        LocalGeom::Ellipsoid { half } => format!("type=\"ellipsoid\" size=\"{}\"", v3(*half)),
    };
    // A tower's collision cylinder is a thin stick inside its lattice: kept for contact and
    // picking, drawn all but fully transparent (MuJoCo rays skip alpha 0 geoms, and solid rays must still hit it).
    let photo = models::photo_colours(e);
    let rgba = if models::hides_collision_geom(e) {
        "0.5 0.5 0.5 0.003"
    } else if let Some((wall, _)) = &photo {
        // A building on the photograph: its walls in the roof's colour, a quarter darker.
        wall
    } else {
        e.rgba
    };
    let _ = writeln!(
        out,
        "      <geom name=\"entity:{}\" {shape} rgba=\"{rgba}\" {contact} group=\"{group}\"/>",
        e.id
    );
    for line in models::decor(e) {
        let _ = writeln!(out, "      {line}");
    }
    let _ = writeln!(out, "    </body>");
}

fn route_piece(out: &mut String, r: &RoutePiece) {
    // The open road's thin capsule is its centre line, lighter than the asphalt under it.
    let rgba = if r.closed {
        "0.90 0.10 0.10 1"
    } else {
        "0.62 0.62 0.58 1"
    };
    let _ = writeln!(
        out,
        "    <geom name=\"{}\" type=\"capsule\" fromto=\"{} {}\" size=\"{}\" rgba=\"{rgba}\" contype=\"0\" conaffinity=\"0\" group=\"1\"/>",
        r.name,
        v3(r.from),
        v3(r.to),
        m(r.radius_um)
    );
}

/// The asphalt strip under a route piece: a fat capsule whose top just clears the ground.
fn ribbon_piece(out: &mut String, r: &RoutePiece) {
    let _ = writeln!(
        out,
        "    <geom name=\"{}\" type=\"capsule\" fromto=\"{} {}\" size=\"{}\" rgba=\"0.17 0.17 0.18 1\" contype=\"0\" conaffinity=\"0\" group=\"1\"/>",
        r.name,
        v3(r.from),
        v3(r.to),
        m(r.radius_um)
    );
}

/// The trees of the map layers: one static body, a low-poly mesh per tree and a brown trunk for
/// the near ones. Visual only (no contact) and in their own group, which no ray query includes.
fn trees(out: &mut String, trees: &[TreePlacement]) {
    let group = crate::maplayers::TREE_GROUP;
    let visual = format!("contype=\"0\" conaffinity=\"0\" group=\"{group}\"");
    let _ = writeln!(out, "    <body name=\"{TREES_BODY}\">");
    for t in trees {
        let _ = writeln!(
            out,
            "      <geom name=\"{}\" type=\"mesh\" mesh=\"{}\" pos=\"{}\" material=\"tree\" rgba=\"{}\" {visual}/>",
            t.name,
            crate::maplayers::tree_mesh_name(t.shape),
            v3(t.base_um),
            t.rgba
        );
        if t.trunk {
            let (half, height) = crate::maplayers::trunk_box(t.shape);
            let centre = [t.base_um[0], t.base_um[1], t.base_um[2] + height / 2];
            let _ = writeln!(
                out,
                "      <geom name=\"{}:trunk\" type=\"box\" pos=\"{}\" size=\"{} {} {}\" material=\"tree\" rgba=\"0.33 0.25 0.18 1\" {visual}/>",
                t.name,
                v3(centre),
                m(half),
                m(half),
                m(height / 2)
            );
        }
    }
    let _ = writeln!(out, "    </body>");
}

fn vehicle(out: &mut String, v: &VehiclePlacement) {
    let id = &v.id;
    let _ = writeln!(
        out,
        "    <body name=\"vehicle:{id}\" mocap=\"true\" pos=\"{}\">",
        v3(v.pos_um)
    );
    let solid = "contype=\"2\" conaffinity=\"1\" group=\"0\"";
    let visual = "contype=\"0\" conaffinity=\"0\" group=\"1\"";
    let marker = "contype=\"0\" conaffinity=\"0\" group=\"2\"";
    let mut geom = |line: String| {
        let _ = writeln!(out, "      {line}");
    };
    match v.motion {
        MotionKind::AerialWaypoints => {
            // A small quadrotor. The hub is the body that is read back and collides; the arms,
            // rotors and camera pod are decoration, about 1.5 times life size so that the drone
            // can be seen from 150-250 m. Rotor tip to rotor tip is about 1.9 m.
            geom(format!(
                "<geom name=\"vehicle:{id}:hub\" type=\"box\" size=\"0.14 0.14 0.045\" material=\"drone_dark\" {solid}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:arm_a\" type=\"capsule\" fromto=\"-0.63 -0.63 0 0.63 0.63 0\" size=\"0.035\" material=\"drone_dark\" {visual}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:arm_b\" type=\"capsule\" fromto=\"-0.63 0.63 0 0.63 -0.63 0\" size=\"0.035\" material=\"drone_dark\" {visual}/>"
            ));
            for (name, x, y) in [
                ("ne", "0.63", "0.63"),
                ("nw", "-0.63", "0.63"),
                ("sw", "-0.63", "-0.63"),
                ("se", "0.63", "-0.63"),
            ] {
                geom(format!(
                    "<geom name=\"vehicle:{id}:rotor_{name}\" type=\"cylinder\" pos=\"{x} {y} 0.06\" size=\"0.30 0.008\" material=\"rotor\" {visual}/>"
                ));
            }
            // Camera pod under the nose, and a red bar that shows which way is forward (+x).
            geom(format!(
                "<geom name=\"vehicle:{id}:camera_pod\" type=\"sphere\" pos=\"0.17 0 -0.08\" size=\"0.08\" material=\"drone_dark\" {visual}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:camera_lens\" type=\"sphere\" pos=\"0.235 0 -0.08\" size=\"0.04\" material=\"drone_lens\" {visual}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:front_bar\" type=\"box\" pos=\"0.16 0 0.055\" size=\"0.04 0.12 0.015\" material=\"drone_front\" {visual}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:marker_pole\" type=\"capsule\" fromto=\"0 0 0.2 0 0 {MARKER_POLE_M}\" size=\"0.05\" material=\"marker\" {marker}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:marker_beacon\" type=\"sphere\" pos=\"0 0 {MARKER_POLE_M}\" size=\"0.7\" material=\"marker\" {marker}/>"
            ));
        }
        MotionKind::GroundRoad => {
            // The body origin is the point on the ground between the wheels. The chassis box is
            // the body that is read back and collides; wheels, cab and mast are decoration, up to
            // 1.6 times life size.
            geom(format!(
                "<geom name=\"vehicle:{id}:chassis\" type=\"box\" pos=\"0 0 0.32\" size=\"0.6 0.35 0.14\" material=\"rover_body\" {solid}/>"
            ));
            for (name, x, y) in [
                ("fl", "0.42", "0.46"),
                ("fr", "0.42", "-0.46"),
                ("rl", "-0.42", "0.46"),
                ("rr", "-0.42", "-0.46"),
            ] {
                geom(format!(
                    "<geom name=\"vehicle:{id}:wheel_{name}\" type=\"cylinder\" pos=\"{x} {y} 0.26\" euler=\"90 0 0\" size=\"0.26 0.09\" material=\"rover_wheel\" {visual}/>"
                ));
            }
            geom(format!(
                "<geom name=\"vehicle:{id}:cab\" type=\"box\" pos=\"0.12 0 0.58\" size=\"0.30 0.27 0.12\" material=\"rover_cab\" {visual}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:mast\" type=\"capsule\" fromto=\"-0.4 0 0.46 -0.4 0 1.7\" size=\"0.035\" material=\"rover_cab\" {visual}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:mast_light\" type=\"sphere\" pos=\"-0.4 0 1.75\" size=\"0.12\" material=\"rover_light\" {visual}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:marker_pole\" type=\"capsule\" fromto=\"0 0 1.9 0 0 6\" size=\"0.05\" material=\"marker\" {marker}/>"
            ));
            geom(format!(
                "<geom name=\"vehicle:{id}:marker_beacon\" type=\"sphere\" pos=\"0 0 6\" size=\"0.7\" material=\"marker\" {marker}/>"
            ));
        }
    }
    let _ = writeln!(out, "    </body>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_point_text_is_exact_and_trimmed() {
        assert_eq!(fmt_fixed(0, 6), "0");
        assert_eq!(fmt_fixed(1_000_000, 6), "1");
        assert_eq!(fmt_fixed(1_500_000, 6), "1.5");
        assert_eq!(fmt_fixed(-250, 6), "-0.00025");
        assert_eq!(fmt_fixed(-12_345_678, 6), "-12.345678");
        assert_eq!(fmt_fixed(90_000, 3), "90");
        assert_eq!(fmt_fixed(359_999, 3), "359.999");
        assert_eq!(fmt_fixed(7, 9), "0.000000007");
    }

    #[test]
    fn ratios_are_integer_fractions() {
        assert_eq!(ratio(200_000, 1_024_000_000), "0.000195313");
        assert_eq!(ratio(4_096_000_000, 1_024_000_000), "4");
    }

    #[test]
    fn options_are_checked() {
        assert!(SceneOptions::default().validate().is_ok());
        assert!(
            SceneOptions {
                msaa_samples: 99,
                ..SceneOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            SceneOptions {
                offscreen_width: 0,
                ..SceneOptions::default()
            }
            .validate()
            .is_err()
        );
    }
}
