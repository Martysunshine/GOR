//! The renderer: our hidden GL window plus MuJoCo's `MjrContext` / `MjvScene`.
//!
//! One GL context for the life of the process. The frame size is a per-request viewport on a
//! **grow-only** offscreen buffer ([`MjrContext::resize_offscreen`]), so dragging a panel edge
//! costs a re-allocation only when the panel gets larger than it has ever been.
//!
//! Conventions (see `PROTOCOL.md`):
//! * the frame size is in **pixels**;
//! * pixels leave this module top row first (OpenGL reads bottom-up; the rows are flipped, or the
//!   frame is flagged `bottom_up` when the host allowed that);
//! * [`Renderer::pick`] takes coordinates from the image's **top-left** and sends `1 - norm_y` to
//!   `mjv_select`, which measures from the bottom.

use std::time::{Duration, Instant};

use gor_physics::SceneData;
use gor_wire::limits::validate_frame_size;
use mujoco_rs::prelude::*;

use crate::fault::{InitError, check_gl_capabilities};
use crate::gl::{HiddenGl, requested_version};
use crate::sys;

/// The hidden window's message queue is read at least this often.
pub const PUMP_INTERVAL: Duration = Duration::from_millis(100);

/// Scene capacity beyond the model's own geoms (decor such as labels or perturbation arrows).
const EXTRA_GEOMS: usize = 100;

/// What the driver told us at start.
#[derive(Debug, Clone, Default)]
pub struct GlInfo {
    pub vendor: String,
    pub renderer: String,
    pub version: String,
    pub profile: String,
    pub glsl: String,
    /// `GL_MAX_RENDERBUFFER_SIZE`, 0 when unknown.
    pub max_renderbuffer: u32,
    pub max_samples: u32,
}

/// An orbit camera in **scene** coordinates (metres, already rebased to the scene origin).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewCamera {
    pub lookat: [f64; 3],
    pub distance: f64,
    pub azimuth_deg: f64,
    pub elevation_deg: f64,
}

impl ViewCamera {
    fn to_mjv(self) -> MjvCamera {
        MjvCamera {
            type_: MjtCamera::mjCAMERA_FREE as i32,
            fixedcamid: -1,
            trackbodyid: -1,
            lookat: self.lookat,
            distance: self.distance,
            azimuth: self.azimuth_deg,
            elevation: self.elevation_deg,
            orthographic: 0,
        }
    }
}

/// Timings and layout of one rendered frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct RenderOut {
    pub sync_ms: f32,
    pub render_ms: f32,
    pub readback_ms: f32,
    /// Row 0 of the produced pixels is the bottom row of the image.
    pub bottom_up: bool,
    /// The pixels were written into the caller's target buffer rather than [`Renderer::pixels`].
    pub in_target: bool,
}

/// The GL objects tied to one compiled model. Dropped (with the context current) on every rebuild.
struct SceneGl {
    context: MjrContext,
    scene: MjvScene,
}

pub struct Renderer {
    // Drop order matters: the MuJoCo GL objects go while the GL context below is still current.
    gl_scene: Option<SceneGl>,
    option: MjvOption,
    rgb: Vec<u8>,
    size: (u32, u32),
    off: (u32, u32),
    info: GlInfo,
    last_pump: Instant,
    gl: HiddenGl,
}

fn ms(t: Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
}

impl Renderer {
    /// Creates the hidden window and GL context and checks that MuJoCo can use it.
    /// Main thread only, once per process.
    pub fn new() -> Result<Self, InitError> {
        let gl = HiddenGl::new(requested_version())?;
        let version = sys::gl_string(sys::GL_VERSION);
        let profile_mask = sys::gl_integer(sys::GL_CONTEXT_PROFILE_MASK);
        check_gl_capabilities(&version, profile_mask)?;
        let info = GlInfo {
            vendor: sys::gl_string(sys::GL_VENDOR),
            renderer: sys::gl_string(sys::GL_RENDERER),
            version,
            profile: sys::gl_profile_string(),
            glsl: sys::gl_string(sys::GL_SHADING_LANGUAGE_VERSION),
            max_renderbuffer: sys::gl_integer(sys::GL_MAX_RENDERBUFFER_SIZE)
                .map_or(0, |v| v.max(0) as u32),
            max_samples: sys::gl_integer(sys::GL_MAX_SAMPLES).map_or(0, |v| v.max(0) as u32),
        };
        // Groups 0 to 2 are drawn by default; group 3 holds the trees of a real-terrain pack's map
        // layers (visual only, skipped by every ray query) and is drawn too.
        let mut option = MjvOption::default();
        option.geomgroup[usize::from(gor_physics::TREE_GROUP)] = 1;
        Ok(Self {
            gl_scene: None,
            option,
            rgb: Vec::new(),
            size: (0, 0),
            off: (0, 0),
            info,
            last_pump: Instant::now(),
            gl,
        })
    }

    pub fn gl_info(&self) -> &GlInfo {
        &self.info
    }

    /// Size of the last rendered frame (0 x 0 before the first).
    pub fn frame_size(&self) -> (u32, u32) {
        self.size
    }

    /// The offscreen buffer's current size.
    pub fn offscreen_size(&self) -> (u32, u32) {
        self.off
    }

    /// Pixels of the last inline frame: RGB8, top row first.
    pub fn pixels(&self) -> &[u8] {
        &self.rgb
    }

    /// Reads the hidden window's messages if [`PUMP_INTERVAL`] has passed since the last time.
    pub fn pump(&mut self) {
        if self.last_pump.elapsed() >= PUMP_INTERVAL {
            self.gl.pump();
            self.last_pump = Instant::now();
        }
    }

    /// Switches to a freshly compiled model: new `MjrContext` (uploads every asset, height field
    /// included) and a new `MjvScene`. The offscreen buffer is rebuilt at the model's own size and
    /// grows again on demand.
    pub fn load_model(&mut self, model: &MjModel) -> Result<(), String> {
        self.gl.make_current()?;
        // Assigning drops the old context/scene (mjr_freeContext) with the GL context current.
        self.gl_scene = None;
        // SAFETY: the compatibility context made current above stays current on this thread for
        // the life of the process (only this module touches GL).
        let mut context = unsafe { MjrContext::new(model) };
        context.offscreen();
        let scene = MjvScene::new(model, model.ffi().ngeom as usize + EXTRA_GEOMS);
        self.off = (context.off_width() as u32, context.off_height() as u32);
        self.gl_scene = Some(SceneGl { context, scene });
        self.size = (0, 0);
        Ok(())
    }

    pub fn has_model(&self) -> bool {
        self.gl_scene.is_some()
    }

    /// Re-uploads the (single) height field after its samples changed.
    pub fn upload_hfield(&mut self, model: &MjModel) -> Result<(), String> {
        let s = self.gl_scene.as_ref().ok_or("no scene is loaded")?;
        s.context
            .upload_hfield(model, 0)
            .map_err(|e| format!("upload_hfield: {e}"))?;
        // Charge the GPU work of the upload to the upload, not to the next frame.
        sys::gl_finish();
        Ok(())
    }

    /// Re-uploads one texture after its pixels changed (the terrain colour map).
    pub fn upload_texture(&mut self, model: &MjModel, texture: usize) -> Result<(), String> {
        let s = self.gl_scene.as_ref().ok_or("no scene is loaded")?;
        s.context
            .upload_texture(model, texture)
            .map_err(|e| format!("upload_texture: {e}"))?;
        sys::gl_finish();
        Ok(())
    }

    fn ensure_offscreen(&mut self, size: (u32, u32)) {
        let Some(s) = self.gl_scene.as_mut() else {
            return;
        };
        if size.0 > self.off.0 || size.1 > self.off.1 {
            // Grow only, so a panel dragged back and forth does not reallocate every frame.
            let grown = (size.0.max(self.off.0), size.1.max(self.off.1));
            s.context.resize_offscreen(grown.0, grown.1);
            s.context.offscreen();
            self.off = (s.context.off_width() as u32, s.context.off_height() as u32);
        }
    }

    /// Renders `data` from `camera` into a `size` frame (pixels).
    ///
    /// With `target` (the shared-memory block) the pixels go there; otherwise into
    /// [`Renderer::pixels`]. `highlight_body` brightens that body's geoms (the selection).
    /// The size is validated here against the fixed limits and `GL_MAX_RENDERBUFFER_SIZE`
    /// *before* MuJoCo is touched: MuJoCo ends the process on an oversized buffer.
    pub fn render(
        &mut self,
        data: &mut SceneData,
        camera: ViewCamera,
        size: (u32, u32),
        highlight_body: Option<usize>,
        target: Option<&mut [u8]>,
        allow_bottom_up: bool,
    ) -> Result<RenderOut, String> {
        validate_frame_size(size.0, size.1, Some(self.info.max_renderbuffer))
            .map_err(|e| e.to_string())?;
        if self.gl_scene.is_none() {
            return Err("no scene is loaded".into());
        }
        let (w, h) = (size.0 as usize, size.1 as usize);
        let bytes = w * h * 3;
        if let Some(t) = target.as_deref()
            && t.len() < bytes
        {
            return Err(format!(
                "shared memory block holds {} bytes, the frame needs {bytes}",
                t.len()
            ));
        }

        self.ensure_offscreen(size);
        let s = self.gl_scene.as_mut().expect("checked above");
        let mut camera = camera.to_mjv();
        let t = Instant::now();
        s.scene
            .update(data, &self.option, &MjvPerturb::default(), &mut camera);
        apply_atmosphere(&mut s.scene);
        if let Some(body) = highlight_body {
            highlight(&mut s.scene, data.model(), body);
        }
        let sync_ms = ms(t);

        let t = Instant::now();
        let viewport = MjrRectangle::new(0, 0, size.0 as i32, size.1 as i32);
        s.scene.render(&viewport, &s.context);
        // Only so that the GPU's work is charged to "render" and not to the read-back that would
        // otherwise wait for it.
        sys::gl_finish();
        let render_ms = ms(t);
        self.size = size;

        let t = Instant::now();
        let mut out = RenderOut {
            sync_ms,
            render_ms,
            ..RenderOut::default()
        };
        let read = |e| format!("read_pixels: {e}");
        match target {
            Some(target) => {
                let target = &mut target[..bytes];
                if allow_bottom_up {
                    // glReadPixels straight into the shared block: no copy, no flip.
                    s.context
                        .read_pixels(Some(target), None, &viewport)
                        .map_err(read)?;
                    out.bottom_up = true;
                } else {
                    self.rgb.resize(bytes, 0);
                    s.context
                        .read_pixels(Some(&mut self.rgb), None, &viewport)
                        .map_err(read)?;
                    // One pass: copy rows in reverse order instead of flip-then-copy.
                    let stride = w * 3;
                    for (dst, src) in target
                        .chunks_exact_mut(stride)
                        .zip(self.rgb.chunks_exact(stride).rev())
                    {
                        dst.copy_from_slice(src);
                    }
                }
                out.in_target = true;
            }
            None => {
                self.rgb.resize(bytes, 0);
                s.context
                    .read_pixels(Some(&mut self.rgb), None, &viewport)
                    .map_err(read)?;
                flip_rows(&mut self.rgb, h, w * 3);
            }
        }
        out.readback_ms = ms(t);
        Ok(out)
    }

    /// `mjv_select` through the camera of the last render. `norm_y_top` is measured from the top.
    pub fn pick(
        &self,
        data: &mut SceneData,
        norm_x: f64,
        norm_y_top: f64,
    ) -> Result<SceneSelection, String> {
        let s = self.gl_scene.as_ref().ok_or("no scene is loaded")?;
        if self.size.0 == 0 {
            return Err("pick before the first render".into());
        }
        let aspect = self.size.0 as f64 / self.size.1 as f64;
        // mjv_select wants the vertical coordinate measured from the BOTTOM edge.
        Ok(s.scene
            .find_selection(data, &self.option, aspect, norm_x, 1.0 - norm_y_top))
    }
}

/// Distance fog and haze fade the far ground into the horizon (the model carries the distances and
/// colours); the sun's shadow map and the skybox are left as the model asks.
fn apply_atmosphere(scene: &mut MjvScene) {
    let flags = scene.flags_mut();
    flags[MjtRndFlag::mjRND_FOG as usize] = 1;
    flags[MjtRndFlag::mjRND_HAZE as usize] = 1;
}

/// Mixes the selected body's colours towards amber and makes them glow a little, in the scene's
/// own geom buffer (the model is untouched).
fn highlight(scene: &mut MjvScene, model: &MjModel, body: usize) {
    const AMBER: [f32; 3] = [1.0, 0.78, 0.1];
    let geom_body = model.geom_bodyid();
    // SAFETY: only colour fields of geoms that `MjvScene::update` just wrote are changed; no
    // count, index or pointer in the scene is touched.
    for g in unsafe { scene.geoms_mut() } {
        if g.objtype == MjtObjBase::mjOBJ_GEOM as i32
            && g.objid >= 0
            && geom_body
                .get(g.objid as usize)
                .is_some_and(|&b| b as usize == body)
        {
            for (c, a) in g.rgba.iter_mut().zip(AMBER) {
                *c = *c * 0.4 + a * 0.6;
            }
            g.emission = g.emission.max(0.45);
        }
    }
}

/// Reverses the order of the `height` rows of `stride` elements.
pub fn flip_rows<T: Copy>(buf: &mut [T], height: usize, stride: usize) {
    for row in 0..height / 2 {
        let (top, bottom) = buf.split_at_mut((height - 1 - row) * stride);
        top[row * stride..(row + 1) * stride].swap_with_slice(&mut bottom[..stride]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flip_rows_reverses_whole_rows() {
        let mut v = vec![1, 2, 3, 4, 5, 6, 7, 8, 9]; // 3 rows of 3
        flip_rows(&mut v, 3, 3);
        assert_eq!(v, [7, 8, 9, 4, 5, 6, 1, 2, 3]);
        let mut even = vec![1, 2, 3, 4]; // 2 rows of 2
        flip_rows(&mut even, 2, 2);
        assert_eq!(even, [3, 4, 1, 2]);
        let mut one = vec![1, 2];
        flip_rows(&mut one, 1, 2);
        assert_eq!(one, [1, 2]);
    }

    #[test]
    fn view_camera_maps_to_a_free_mujoco_camera() {
        let c = ViewCamera {
            lookat: [1.0, 2.0, 3.0],
            distance: 40.0,
            azimuth_deg: 60.0,
            elevation_deg: -20.0,
        }
        .to_mjv();
        assert_eq!(c.type_, MjtCamera::mjCAMERA_FREE as i32);
        assert_eq!(
            (c.lookat, c.distance, c.azimuth, c.elevation),
            ([1.0, 2.0, 3.0], 40.0, 60.0, -20.0)
        );
        assert_eq!((c.fixedcamid, c.trackbodyid, c.orthographic), (-1, -1, 0));
    }
}
