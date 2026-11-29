//! The request handler: owns the physics scene and the renderer and turns one [`Request`] into
//! one reply. No I/O happens here (the caller writes the reply), so the same code serves the pipe
//! loop in `main` and the in-process `--self-test`.
//!
//! Frame of reference: the camera and the picked point are **exercise-wide metres / millimetres**
//! on the wire. The scene is rebased to `PhysicsScene::origin()` (x and y only), so the worker
//! subtracts the origin from the camera and adds it back to picked points and read-backs.

use std::collections::HashMap;
use std::time::Instant;

use gor_core::geom::PosMm;
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::snapshot::{Selection, WorldSnapshot};
use gor_core::terrain::HeightPatch;
use gor_physics::{PhysicsScene, SceneOptions};
use gor_wire::fault::EXIT_PROTOCOL;
use gor_wire::limits::{MAX_FRAME_PIXELS, MAX_FRAME_SIDE, validate_frame_size};
use gor_wire::shm::Shm;
use gor_wire::wire::{RENDER_FLAG_ALLOW_BOTTOM_UP, RENDER_FLAG_SHM};
use gor_wire::{
    Camera, FaultReport, FrameHead, FrameTransport, HelloOk, PickKind, PickReply, Request,
    Response, SceneLoaded, VehicleReadback, WIRE_VERSION,
};
use mujoco_rs::prelude::*;

use crate::backend::{Renderer, ViewCamera};
use crate::fault::request;

/// What the caller must do with the outcome of one request.
#[derive(Debug)]
pub enum Handled {
    /// Send this reply.
    Reply(Response),
    /// Send a `Frame`: this head, then [`Worker::frame_pixels`] (empty for shared memory).
    Frame(FrameHead),
    /// Send `Bye`, then exit 0.
    Bye,
    /// Send this reply, then exit with the code.
    Fatal(Response, i32),
}

pub struct Worker {
    renderer: Renderer,
    scene: Option<PhysicsScene>,
    /// Last position each vehicle was posed at, so an unchanged vehicle costs no kinematics.
    posed: HashMap<String, PosMm>,
    shm: Option<Shm>,
    hello: HelloOk,
    /// Terrain generation the GL side has uploaded.
    uploaded_terrain: u64,
}

/// Render settings of the worker's scenes. The terrain's relief is baked into its colour texture, so
/// the sun's shadow map (about three times the frame time on an integrated GPU) is opt-in with
/// `GOR_VIEW3D_SHADOWS=1`.
fn scene_options() -> SceneOptions {
    SceneOptions {
        shadows: std::env::var("GOR_VIEW3D_SHADOWS").is_ok_and(|v| v == "1"),
        // Diagnostic: `GOR_VIEW3D_MSAA=0|2|4|8` (multisampling is a large part of the fill cost).
        msaa_samples: std::env::var("GOR_VIEW3D_MSAA")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|n| *n <= 16)
            .unwrap_or(SceneOptions::default().msaa_samples),
        ..SceneOptions::default()
    }
}

fn ms(t: Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
}

impl Worker {
    pub fn new(renderer: Renderer) -> Self {
        let info = renderer.gl_info().clone();
        let hello = HelloOk {
            wire_version: WIRE_VERSION,
            pid: std::process::id(),
            backend: "raw (own hidden window + MjrContext/MjvScene)".to_owned(),
            gl_vendor: info.vendor,
            gl_renderer: info.renderer,
            gl_version: info.version,
            gl_profile: info.profile,
            glsl_version: info.glsl,
            mujoco_version: mujoco_rs::mujoco_version().to_owned(),
            gl_max_renderbuffer: info.max_renderbuffer,
            max_side: MAX_FRAME_SIDE,
            max_pixels: MAX_FRAME_PIXELS,
            notes: format!(
                "GL_MAX_SAMPLES={}; windows: {}",
                info.max_samples,
                crate::sys::describe_own_windows()
            ),
        };
        Self {
            renderer,
            scene: None,
            posed: HashMap::new(),
            shm: None,
            hello,
            uploaded_terrain: 0,
        }
    }

    pub fn renderer_mut(&mut self) -> &mut Renderer {
        &mut self.renderer
    }

    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// The loaded scene, if any.
    pub fn scene(&self) -> Option<&PhysicsScene> {
        self.scene.as_ref()
    }

    /// Pixels to send after a `Frame` head: the inline pixels, or nothing for shared memory.
    pub fn frame_pixels(&self, head: &FrameHead) -> &[u8] {
        match head.transport {
            FrameTransport::Inline => self.renderer.pixels(),
            FrameTransport::Shm => &[],
        }
    }

    pub fn handle(&mut self, request: Request) -> Handled {
        let t0 = Instant::now();
        let result = match request {
            Request::Hello { wire_version } => {
                if wire_version != WIRE_VERSION {
                    let report = request::version_mismatch(wire_version, WIRE_VERSION);
                    return Handled::Fatal(Response::error(report, true), EXIT_PROTOCOL);
                }
                Ok(Handled::Reply(Response::HelloOk(self.hello.clone())))
            }
            Request::LoadScene { scene_json } => self
                .load_scene(&scene_json)
                .map(|s| Handled::Reply(Response::SceneLoaded(s))),
            Request::Render {
                width,
                height,
                flags,
                camera,
                snapshot_json,
                selection,
            } => self
                .render(
                    t0,
                    (width, height),
                    flags,
                    camera,
                    &snapshot_json,
                    selection.as_deref(),
                )
                .map(Handled::Frame),
            Request::Pick { norm_x, norm_y } => self
                .pick(norm_x, norm_y)
                .map(|p| Handled::Reply(Response::Pick(p))),
            Request::UpdateTerrain { patch_json } => {
                self.update_terrain(&patch_json).map(|changed| {
                    Handled::Reply(Response::TerrainUpdated {
                        changed,
                        ms: ms(t0),
                    })
                })
            }
            Request::AttachShm { size, name } => self
                .attach_shm(size, &name)
                .map(|()| Handled::Reply(Response::ShmAttached)),
            Request::Shutdown => Ok(Handled::Bye),
        };
        result.unwrap_or_else(|report| Handled::Reply(Response::error(report, false)))
    }

    fn load_scene(&mut self, json: &str) -> Result<SceneLoaded, FaultReport> {
        let t = Instant::now();
        let (n, extras) = parse_scene(json).map_err(|e| request::unreadable("scene description", &e))?;
        if let Some(scene) = &self.scene
            && scene.revision() == n.revision
            && self.renderer.has_model()
        {
            return Ok(Self::loaded(scene, false, 0.0, 0.0));
        }
        // Build the new scene first: a failure leaves the old one showing.
        let scene = PhysicsScene::build_with_extras(&n, &extras, &scene_options())
            .map_err(|e| request::scene_build(&e))?;
        let build_ms = ms(t);
        let t = Instant::now();
        self.renderer
            .load_model(scene.model())
            .map_err(|e| request::render(&e))?;
        let upload_ms = ms(t);
        let loaded = Self::loaded(&scene, true, build_ms, upload_ms);
        self.uploaded_terrain = scene.terrain_generation();
        self.posed.clear();
        self.scene = Some(scene);
        Ok(loaded)
    }

    fn loaded(scene: &PhysicsScene, rebuilt: bool, build_ms: f32, upload_ms: f32) -> SceneLoaded {
        let stats = scene.stats();
        SceneLoaded {
            revision: scene.revision(),
            rebuilt,
            build_ms,
            upload_ms,
            n_geoms: stats.n_geoms as u32,
            hfield_samples: stats.hfield_samples as u32,
            n_vehicles: stats.vehicle_count as u32,
        }
    }

    fn attach_shm(&mut self, size: u64, name: &str) -> Result<(), FaultReport> {
        let len = usize::try_from(size).map_err(|e| request::shared_memory(name, &e))?;
        self.shm = Some(Shm::open(name, len).map_err(|e| request::shared_memory(name, &e))?);
        Ok(())
    }

    fn update_terrain(&mut self, json: &str) -> Result<u32, FaultReport> {
        let patch: HeightPatch =
            serde_json::from_str(json).map_err(|e| request::unreadable("terrain patch", &e))?;
        let scene = self.scene.as_mut().ok_or_else(request::no_scene)?;
        let changed = scene
            .update_terrain(&patch)
            .map_err(|e| request::terrain_update(&e))?;
        if scene.terrain_generation() != self.uploaded_terrain {
            self.renderer
                .upload_hfield(scene.model())
                .map_err(|e| request::terrain_update(&e))?;
            // The colour map is baked from the heights, so it changes with them.
            if let Some(tex) = scene.terrain_texture_id() {
                self.renderer
                    .upload_texture(scene.model(), tex)
                    .map_err(|e| request::terrain_update(&e))?;
            }
            self.uploaded_terrain = scene.terrain_generation();
        }
        Ok(u32::try_from(changed).unwrap_or(u32::MAX))
    }

    fn render(
        &mut self,
        t0: Instant,
        size: (u32, u32),
        flags: u32,
        camera: Camera,
        snapshot_json: &str,
        selection: Option<&str>,
    ) -> Result<FrameHead, FaultReport> {
        // Everything that can be refused is refused before MuJoCo is touched.
        validate_frame_size(
            size.0,
            size.1,
            Some(self.renderer.gl_info().max_renderbuffer),
        )
        .map_err(|e| request::frame_size(&e))?;
        if !(camera.lookat.iter().all(|c| c.is_finite())
            && camera.distance.is_finite()
            && camera.distance > 0.0
            && camera.azimuth.is_finite()
            && camera.elevation.is_finite())
        {
            return Err(request::bad_camera(&format!("{camera:?}")));
        }
        let use_shm = flags & RENDER_FLAG_SHM != 0;
        let bytes = size.0 as usize * size.1 as usize * 3;
        match (use_shm, self.shm.as_ref()) {
            (true, None) => return Err(request::shared_memory_missing()),
            (true, Some(shm)) if shm.len() < bytes => {
                return Err(request::shared_memory_small(bytes, shm.len()));
            }
            _ => {}
        }
        let scene = self.scene.as_mut().ok_or_else(request::no_scene)?;
        let snapshot: WorldSnapshot = serde_json::from_str(snapshot_json)
            .map_err(|e| request::unreadable("world snapshot", &e))?;
        // The digest of the parsed snapshot, not of the host's bytes: it is what the host's own
        // `WorldSnapshot::digest()` gives, however the JSON was spelled.
        let snapshot_digest = snapshot.digest();

        // Pose each vehicle (kinematic: nothing is stepped) and read MuJoCo's own body position back.
        let t = Instant::now();
        let mut vehicles = Vec::with_capacity(snapshot.vehicles.len());
        for v in &snapshot.vehicles {
            let id = v.id.as_str();
            if self.posed.get(id) != Some(&v.pos) && scene.set_vehicle_pos(id, v.pos) {
                self.posed.insert(id.to_owned(), v.pos);
            }
            if let Some(p) = scene.vehicle_pos(id) {
                vehicles.push(VehicleReadback {
                    id: id.to_owned(),
                    x_mm: p.x_mm,
                    y_mm: p.y_mm,
                    z_mm: p.z_mm,
                });
            }
        }
        let pose_ms = ms(t);

        let origin = scene.origin();
        let view = ViewCamera {
            lookat: [
                camera.lookat[0] - origin.x_mm as f64 / 1000.0,
                camera.lookat[1] - origin.y_mm as f64 / 1000.0,
                camera.lookat[2],
            ],
            distance: camera.distance,
            azimuth_deg: camera.azimuth,
            elevation_deg: camera.elevation,
        };
        let highlight = selection.and_then(|key| selected_body(scene.model(), key));

        let target = if use_shm {
            self.shm.as_mut().map(|s| s.as_mut_slice())
        } else {
            None
        };
        let out = self
            .renderer
            .render(
                scene.data_mut(),
                view,
                size,
                highlight,
                target,
                flags & RENDER_FLAG_ALLOW_BOTTOM_UP != 0,
            )
            .map_err(|e| request::render(&e))?;

        Ok(FrameHead {
            tick: snapshot.tick,
            snapshot_digest,
            vehicles,
            width: size.0,
            height: size.1,
            sync_ms: pose_ms + out.sync_ms,
            render_ms: out.render_ms,
            readback_ms: out.readback_ms,
            handle_ms: ms(t0),
            transport: if out.in_target {
                FrameTransport::Shm
            } else {
                FrameTransport::Inline
            },
            bottom_up: out.bottom_up,
        })
    }

    fn pick(&mut self, norm_x: f64, norm_y: f64) -> Result<PickReply, FaultReport> {
        let scene = self.scene.as_mut().ok_or_else(request::no_scene)?;
        if self.renderer.frame_size().0 == 0 {
            return Err(request::pick_before_frame());
        }
        if !(0.0..=1.0).contains(&norm_x) || !(0.0..=1.0).contains(&norm_y) {
            return Err(request::bad_pick_coordinates(norm_x, norm_y));
        }
        let sel = self
            .renderer
            .pick(scene.data_mut(), norm_x, norm_y)
            .map_err(|e| request::render(&e))?;
        let model = scene.model();
        let Some(body) = sel.body_id else {
            return Ok(PickReply::none());
        };
        let name = |kind, id: Option<usize>| {
            id.and_then(|id| model.id_to_name(kind, id))
                .unwrap_or("")
                .to_owned()
        };
        let body_name = name(MjtObjBase::mjOBJ_BODY, Some(body));
        let geom_name = name(MjtObjBase::mjOBJ_GEOM, sel.geom_id);
        let (kind, id) = classify(&body_name, &geom_name);
        let o = scene.origin();
        let to_mm = |m: f64| (m * 1000.0).round() as i64;
        let point_mm = Some([
            to_mm(sel.point[0]) + o.x_mm,
            to_mm(sel.point[1]) + o.y_mm,
            to_mm(sel.point[2]),
        ]);
        Ok(PickReply { kind, id, point_mm })
    }
}

/// A `LoadScene` scene description: a `SceneNeighbourhood` object that may also carry `layers`,
/// `imagery` and `ground` members (a real-terrain pack's map context, see `PROTOCOL.md`).
pub fn parse_scene(json: &str) -> Result<(SceneNeighbourhood, gor_physics::SceneExtras), serde_json::Error> {
    gor_physics::scene_input_from_json(json)
}

/// `"vehicle:drone-1"` -> the id of body `vehicle:drone-1`. Other selection kinds (stops,
/// segments, landmarks) have no body of their own and are not highlighted.
fn selected_body(model: &MjModel, key: &str) -> Option<usize> {
    let name = match Selection::parse(key)? {
        Selection::Vehicle(id) => format!("vehicle:{id}"),
        Selection::Entity(id) => format!("entity:{id}"),
        _ => return None,
    };
    model.name_to_id(MjtObjBase::mjOBJ_BODY, &name)
}

/// Names a hit from the names `gor-physics` gives bodies and geoms: bodies `vehicle:<id>` and
/// `entity:<id>`, route pieces as geoms `route:<id>:<n>`, the height field as geom `terrain`.
pub fn classify(body_name: &str, geom_name: &str) -> (PickKind, String) {
    if let Some(id) = body_name.strip_prefix("vehicle:") {
        return (PickKind::Vehicle, id.to_owned());
    }
    if let Some(id) = body_name.strip_prefix("entity:") {
        return (PickKind::Entity, id.to_owned());
    }
    if let Some(rest) = geom_name.strip_prefix("route:") {
        return (
            PickKind::Other,
            rest.rsplit_once(':').map_or(rest, |(id, _)| id).to_owned(),
        );
    }
    if geom_name == "terrain" {
        return (PickKind::Terrain, String::new());
    }
    (PickKind::Other, geom_name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_description_may_carry_layers() {
        let n = SceneNeighbourhood {
            revision: 3,
            origin: gor_core::geom::PointMm::new(0, 0),
            cell_mm: 1000,
            z_quantum_mm: 100,
            z_min_mm: 0,
            z_max_mm: 1000,
            terrain: HeightPatch { origin: gor_core::terrain::SampleIx::new(0, 0), cols: 2, rows: 2, heights_q: vec![0; 4] },
            entities: Vec::new(),
            routes: Vec::new(),
            vehicles: Vec::new(),
        };
        // Without a `layers` member: no layers.
        let plain = serde_json::to_string(&n).unwrap();
        let (back, extras) = parse_scene(&plain).unwrap();
        assert_eq!(back, n);
        assert!(extras.is_empty());
        // With one: the neighbourhood is unchanged and the layers come along.
        let with = format!(
            "{},\"layers\":{{\"trees\":[{{\"x_mm\":5,\"y_mm\":6}}]}}}}",
            plain.trim_end_matches('}')
        );
        let (back, extras) = parse_scene(&with).unwrap();
        assert_eq!(back, n);
        assert_eq!(extras.layers.trees, vec![gor_core::geom::PointMm::new(5, 6)]);
        assert!(extras.imagery.is_none() && extras.ground.satellite);
        assert!(parse_scene("{\"layers\":{}}").is_err(), "the neighbourhood is required");
    }

    #[test]
    fn hits_are_named_from_body_and_geom_names() {
        assert_eq!(
            classify("vehicle:drone-1", "vehicle:drone-1:hub"),
            (PickKind::Vehicle, "drone-1".into())
        );
        assert_eq!(
            classify("entity:tower-1", "x"),
            (PickKind::Entity, "tower-1".into())
        );
        assert_eq!(
            classify("world", "route:ridge-road:12"),
            (PickKind::Other, "ridge-road".into())
        );
        assert_eq!(
            classify("world", "route:solo"),
            (PickKind::Other, "solo".into())
        );
        assert_eq!(
            classify("world", "terrain"),
            (PickKind::Terrain, String::new())
        );
        assert_eq!(
            classify("world", "mystery"),
            (PickKind::Other, "mystery".into())
        );
        assert_eq!(classify("", ""), (PickKind::Other, String::new()));
    }
}
