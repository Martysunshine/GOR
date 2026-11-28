//! Two ways to get MuJoCo pixels out of a hidden OpenGL context.
//!
//! * [`WrapperBackend`] - `mujoco_rs::renderer::MjRenderer`, exactly as the wrapper ships it.
//! * [`RawBackend`] - our own hidden winit window + glutin compatibility context, with the
//!   wrapper's public `MjrContext` / `MjvScene` types on top. Same MuJoCo calls, but the frame
//!   size is a per-request viewport, the scene and context are reachable, the message queue of
//!   the hidden window is pumped and render / read-back can be timed separately.

use std::time::{Duration, Instant};

use g0_proto::Camera;
use mujoco_rs::prelude::*;
use mujoco_rs::renderer::MjRenderer;

use crate::scene::{Data, ms};
use crate::sys;

/// Timings of one frame, milliseconds.
#[derive(Debug, Clone, Copy, Default)]
pub struct RenderOut {
    pub sync_ms: f32,
    /// Negative when the backend cannot separate rendering from read-back.
    pub render_ms: f32,
    pub readback_ms: f32,
    /// Row 0 of the produced pixels is the bottom row of the image.
    pub bottom_up: bool,
    /// The pixels were written into the caller's target buffer rather than [`Backend::rgb`].
    pub in_target: bool,
}

pub trait Backend {
    fn name(&self) -> &'static str;

    /// Renders `data` from `cam` at `size`. With `target` (shared memory) the pixels go there.
    fn render(
        &mut self,
        data: &mut Data,
        cam: &Camera,
        size: (u32, u32),
        target: Option<&mut [u8]>,
        allow_bottom_up: bool,
    ) -> Result<RenderOut, String>;

    /// Pixels of the last inline frame: RGB8, top row first.
    fn rgb(&self) -> &[u8];

    /// Renders with depth read-back. Returns per-pixel depth in metres along the view axis, top
    /// row first, the size it was rendered at and the GL camera that produced it.
    ///
    /// `near_m` overrides the near clip plane (metres) for this pass only: the 24-bit depth buffer
    /// resolves about `z^2 / (near * 2^24)`, so a tight near plane is what makes depth usable at 4 km.
    fn render_depth(&mut self, data: &mut Data, cam: &Camera, near_m: Option<f32>) -> Result<(Vec<f32>, (u32, u32), MjvGLCamera), String>;

    /// `mjv_select` through the camera of the last render. `norm_y_top` is measured from the top.
    fn pick(&self, data: &mut Data, norm_x: f64, norm_y_top: f64) -> Result<SceneSelection, String>;

    /// Re-uploads the (single) height field after its samples changed.
    fn upload_hfield(&mut self, data: &Data) -> Result<(), String>;

    /// Switches to a freshly compiled model. Returns a note on what had to be recreated.
    fn model_changed(&mut self, data: &mut Data) -> Result<String, String>;

    fn off_size(&self) -> (u32, u32);

    /// Size of the last rendered frame.
    fn frame_size(&self) -> (u32, u32);

    /// Lets the backend service its hidden window's message queue.
    fn pump(&mut self) {}

    /// Tries to create a second, independent renderer in this process and reports the outcome.
    fn try_second_instance(&mut self, data: &Data) -> String;
}

fn mjv_camera(cam: &Camera) -> MjvCamera {
    let mut c = MjvCamera::default();
    c.type_ = MjtCamera::mjCAMERA_FREE as i32;
    c.fixedcamid = -1;
    c.trackbodyid = -1;
    c.lookat = cam.lookat;
    c.distance = cam.distance;
    c.azimuth = cam.azimuth;
    c.elevation = cam.elevation;
    c.orthographic = 0;
    c
}

fn near_far(model: &MjModel) -> (f32, f32) {
    let extent = model.stat().extent as f32;
    (model.vis().map.znear * extent, model.vis().map.zfar * extent)
}

fn flip_rows<T: Copy>(buf: &mut [T], height: usize, stride: usize) {
    for row in 0..height / 2 {
        let (top, bottom) = buf.split_at_mut((height - 1 - row) * stride);
        top[row * stride..(row + 1) * stride].swap_with_slice(&mut bottom[..stride]);
    }
}

// ---------------------------------------------------------------------------------------------
// The wrapper's MjRenderer
// ---------------------------------------------------------------------------------------------

pub struct WrapperBackend {
    renderer: MjRenderer,
    size: (u32, u32),
    off: (u32, u32),
}

impl WrapperBackend {
    /// Must run on the main thread: the wrapper creates a winit `EventLoop` inside.
    pub fn new(data: &Data, size: (u32, u32)) -> Result<Self, String> {
        let model = data.model();
        let renderer = MjRenderer::builder()
            .width(size.0)
            .height(size.1)
            .rgb(true)
            .depth(false)
            .build(model)
            .map_err(|e| format!("MjRenderer::build failed: {e}: {e:?}"))?;
        let off = (model.vis().global.offwidth as u32, model.vis().global.offheight as u32);
        Ok(Self { renderer, size, off })
    }
}

impl Backend for WrapperBackend {
    fn name(&self) -> &'static str {
        "wrapper (mujoco_rs::renderer::MjRenderer)"
    }

    fn render(
        &mut self,
        data: &mut Data,
        cam: &Camera,
        size: (u32, u32),
        target: Option<&mut [u8]>,
        _allow_bottom_up: bool,
    ) -> Result<RenderOut, String> {
        if size != self.size {
            return Err(format!(
                "frame size {}x{} requested but this MjRenderer was built for {}x{}: its size is fixed at \
                 construction and a second MjRenderer cannot be created in the same process",
                size.0, size.1, self.size.0, self.size.1
            ));
        }
        self.renderer.set_camera(mjv_camera(cam));
        let t = Instant::now();
        self.renderer.sync_data(data).map_err(|e| format!("sync_data: {e}: {e:?}"))?;
        let sync_ms = ms(t);

        let t = Instant::now();
        self.renderer.render().map_err(|e| format!("render: {e}: {e:?}"))?;
        let mut in_target = false;
        if let Some(target) = target {
            let rgb = self.renderer.rgb_flat().ok_or("rgb rendering disabled")?;
            target.get_mut(..rgb.len()).ok_or("shared memory block is smaller than the frame")?.copy_from_slice(rgb);
            in_target = true;
        }
        // MjRenderer::render() is mjr_render + mjr_readPixels + vertical flip in one call.
        Ok(RenderOut { sync_ms, render_ms: -1.0, readback_ms: ms(t), bottom_up: false, in_target })
    }

    fn rgb(&self) -> &[u8] {
        self.renderer.rgb_flat().unwrap_or(&[])
    }

    fn render_depth(&mut self, data: &mut Data, cam: &Camera, near_m: Option<f32>) -> Result<(Vec<f32>, (u32, u32), MjvGLCamera), String> {
        if near_m.is_some() {
            return Err("MjRenderer fixes its near/far at build time: no near-plane override (use the raw backend)".into());
        }
        self.renderer.set_camera(mjv_camera(cam));
        self.renderer.set_depth_rendering(true);
        let result = (|| {
            self.renderer.sync_data(data).map_err(|e| format!("sync_data: {e}: {e:?}"))?;
            self.renderer.render().map_err(|e| format!("render: {e}: {e:?}"))?;
            // Already linearised to metres and flipped to top-row-first by the wrapper.
            Ok(self.renderer.depth_flat().ok_or("depth rendering disabled")?.to_vec())
        })();
        self.renderer.set_depth_rendering(false);
        let gl_camera = self.renderer.scene().camera()[0].clone();
        result.map(|depth| (depth, self.size, gl_camera))
    }

    fn pick(&self, data: &mut Data, norm_x: f64, norm_y_top: f64) -> Result<SceneSelection, String> {
        let aspect = self.size.0 as f64 / self.size.1 as f64;
        // mjv_select wants the vertical coordinate measured from the BOTTOM edge.
        Ok(self.renderer.scene().find_selection(data, self.renderer.opts(), aspect, norm_x, 1.0 - norm_y_top))
    }

    fn upload_hfield(&mut self, data: &Data) -> Result<(), String> {
        self.renderer.update_hfield_from(data.model(), 0).map_err(|e| format!("update_hfield_from: {e}: {e:?}"))
    }

    fn model_changed(&mut self, data: &mut Data) -> Result<String, String> {
        let same_layout = self.renderer.scene().is_compatible_with_model(data.model());
        // Recreates the MjvScene and the MjrContext when the layout differs...
        self.renderer.sync_data(data).map_err(|e| format!("sync_data: {e}: {e:?}"))?;
        if same_layout {
            // ...but an equal layout keeps the old GPU assets, so they must be pushed explicitly.
            self.renderer.update_hfields_from(data.model()).map_err(|e| format!("update_hfields_from: {e}: {e:?}"))?;
            Ok("equal layout: context kept, update_hfields_from".into())
        } else {
            Ok("layout changed: sync_data recreated MjvScene + MjrContext".into())
        }
    }

    fn off_size(&self) -> (u32, u32) {
        self.off
    }

    fn frame_size(&self) -> (u32, u32) {
        self.size
    }

    fn try_second_instance(&mut self, data: &Data) -> String {
        match MjRenderer::builder().width(64).height(64).build(data.model()) {
            Ok(_second) => "second MjRenderer created: Ok".into(),
            Err(e) => {
                // The failed attempt must not leave another GL context current.
                let restore = self.renderer.set_font_scale(MjtFontScale::mjFONTSCALE_100);
                format!("second MjRenderer: Err({e}: {e:?}); first renderer still usable: {}", restore.is_ok())
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Our own hidden window + the wrapper's MjrContext / MjvScene
// ---------------------------------------------------------------------------------------------

mod hidden_gl {
    use std::time::Duration;

    use glutin::config::ConfigTemplateBuilder;
    use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, PossiblyCurrentContext, Version};
    use glutin::display::{GetGlDisplay, GlDisplay};
    use glutin::prelude::*;
    use glutin::surface::{Surface, SurfaceAttributesBuilder, WindowSurface};
    use glutin_winit::{ApiPreference, DisplayBuilder, GlWindow};
    use winit::application::ApplicationHandler;
    use winit::dpi::PhysicalSize;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop};
    use winit::platform::pump_events::EventLoopExtPumpEvents;
    use winit::raw_window_handle::HasWindowHandle;
    use winit::window::{Window, WindowId};

    /// Field order is drop order: context and surface go before the window they belong to.
    struct GlState {
        context: PossiblyCurrentContext,
        surface: Surface<WindowSurface>,
        _window: Window,
    }

    struct App {
        state: Option<GlState>,
        error: Option<String>,
        version: (u8, u8),
    }

    impl App {
        fn create(&self, event_loop: &ActiveEventLoop) -> Result<GlState, String> {
            #[allow(unused_mut)]
            let mut attrs = Window::default_attributes()
                .with_title("gor-view3d offscreen GL")
                .with_inner_size(PhysicalSize::new(16u32, 16u32))
                .with_visible(false)
                .with_active(false);
            #[cfg(windows)]
            {
                use winit::platform::windows::WindowAttributesExtWindows;
                attrs = attrs.with_skip_taskbar(true);
            }

            // The window's own framebuffer is never drawn to: no multisampling, minimal buffers.
            let template = ConfigTemplateBuilder::new().with_alpha_size(0).with_depth_size(24).with_stencil_size(8);
            let (window, config) = DisplayBuilder::new()
                .with_preference(ApiPreference::FallbackEgl)
                .with_window_attributes(Some(attrs))
                .build(event_loop, template, |configs| {
                    configs
                        .reduce(|best, c| if c.num_samples() < best.num_samples() { c } else { best })
                        .expect("the display offers no OpenGL framebuffer configuration")
                })
                .map_err(|e| format!("GL display/config: {e}"))?;
            let window = window.ok_or("no window was created")?;
            let handle = window.window_handle().map_err(|e| format!("window handle: {e}"))?.as_raw();

            // MuJoCo's renderer is fixed-function: it needs the compatibility profile.
            let context_attrs = ContextAttributesBuilder::new()
                .with_profile(GlProfile::Compatibility)
                .with_context_api(ContextApi::OpenGl(Some(Version::new(self.version.0, self.version.1))))
                .build(Some(handle));
            let display = config.display();
            // SAFETY: `handle` belongs to `window`, which outlives the context and surface
            // (see the field order of GlState).
            let not_current = unsafe { display.create_context(&config, &context_attrs) }
                .map_err(|e| format!("create OpenGL {}.{} compatibility context: {e}", self.version.0, self.version.1))?;
            let surface_attrs = window
                .build_surface_attributes(SurfaceAttributesBuilder::<WindowSurface>::new())
                .map_err(|e| format!("surface attributes: {e}"))?;
            // SAFETY: as above.
            let surface = unsafe { display.create_window_surface(&config, &surface_attrs) }
                .map_err(|e| format!("create window surface: {e}"))?;
            let context = not_current.make_current(&surface).map_err(|e| format!("make current: {e}"))?;
            Ok(GlState { context, surface, _window: window })
        }
    }

    impl ApplicationHandler for App {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.state.is_some() || self.error.is_some() {
                return;
            }
            match self.create(event_loop) {
                Ok(state) => self.state = Some(state),
                Err(e) => self.error = Some(e),
            }
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }

    /// A hidden 16x16 window with a current OpenGL compatibility context. Unlike the wrapper's
    /// fallback this keeps the event loop, so the window's message queue can be serviced.
    pub struct HiddenGl {
        app: App,
        event_loop: EventLoop<()>,
    }

    impl HiddenGl {
        /// Main thread only, once per process (winit restriction).
        pub fn new(version: (u8, u8)) -> Result<Self, String> {
            let mut event_loop = EventLoop::new().map_err(|e| format!("winit event loop: {e}"))?;
            let mut app = App { state: None, error: None, version };
            let _ = event_loop.pump_app_events(Some(Duration::ZERO), &mut app);
            if let Some(e) = app.error.take() {
                return Err(e);
            }
            if app.state.is_none() {
                return Err("winit never delivered `resumed`: no window, no GL context".into());
            }
            Ok(Self { app, event_loop })
        }

        pub fn pump(&mut self) {
            let _ = self.event_loop.pump_app_events(Some(Duration::ZERO), &mut self.app);
        }

        pub fn make_current(&self) -> Result<(), String> {
            let s = self.app.state.as_ref().expect("state exists after new()");
            s.context.make_current(&s.surface).map_err(|e| format!("make current: {e}"))
        }
    }
}

pub struct RawBackend {
    // Drop order matters: the MuJoCo GL objects go while the context below is still current.
    context: MjrContext,
    scene: MjvScene,
    option: MjvOption,
    camera: MjvCamera,
    rgb: Vec<u8>,
    size: (u32, u32),
    off: (u32, u32),
    near_far: (f32, f32),
    last_pump: Instant,
    gl: hidden_gl::HiddenGl,
}

/// Scene capacity beyond the model's own geoms (decor such as labels or perturbation arrows).
const EXTRA_GEOMS: usize = 100;

impl RawBackend {
    /// Main thread only, once per process.
    pub fn new(data: &Data) -> Result<Self, String> {
        let version = std::env::var("GOR_3D_GL_VERSION")
            .ok()
            .and_then(|v| {
                let (a, b) = v.split_once('.')?;
                Some((a.parse().ok()?, b.parse().ok()?))
            })
            .unwrap_or((2, 0));
        let gl = hidden_gl::HiddenGl::new(version)?;
        let model = data.model();
        // SAFETY: HiddenGl::new left a compatibility context current on this thread, and it stays
        // current on this thread for the life of the process.
        let mut context = unsafe { MjrContext::new(model) };
        context.offscreen();
        let scene = MjvScene::new(model, model.ffi().ngeom as usize + EXTRA_GEOMS);
        let off = (context.off_width() as u32, context.off_height() as u32);
        Ok(Self {
            context,
            scene,
            option: MjvOption::default(),
            camera: MjvCamera::default(),
            rgb: Vec::new(),
            size: (0, 0),
            off,
            near_far: near_far(model),
            last_pump: Instant::now(),
            gl,
        })
    }

    fn ensure_offscreen(&mut self, size: (u32, u32)) {
        if size.0 > self.off.0 || size.1 > self.off.1 {
            // Grow only, so a panel dragged back and forth does not reallocate every frame.
            let grown = (size.0.max(self.off.0), size.1.max(self.off.1));
            self.context.resize_offscreen(grown.0, grown.1);
            self.context.offscreen();
            self.off = (self.context.off_width() as u32, self.context.off_height() as u32);
        }
    }

    fn update_and_draw(&mut self, data: &mut Data, cam: &Camera, size: (u32, u32)) -> (f32, f32, MjrRectangle) {
        self.ensure_offscreen(size);
        self.camera = mjv_camera(cam);
        let t = Instant::now();
        self.scene.update(data, &self.option, &MjvPerturb::default(), &mut self.camera);
        let sync_ms = ms(t);

        let t = Instant::now();
        let viewport = MjrRectangle::new(0, 0, size.0 as i32, size.1 as i32);
        self.scene.render(&viewport, &self.context);
        // Only so that the GPU's work is charged to "render" and not to the read-back that
        // would otherwise wait for it.
        sys::gl_finish();
        self.size = size;
        (sync_ms, ms(t), viewport)
    }
}

impl Backend for RawBackend {
    fn name(&self) -> &'static str {
        "raw (own hidden window + MjrContext/MjvScene)"
    }

    fn render(
        &mut self,
        data: &mut Data,
        cam: &Camera,
        size: (u32, u32),
        target: Option<&mut [u8]>,
        allow_bottom_up: bool,
    ) -> Result<RenderOut, String> {
        if size.0 == 0 || size.1 == 0 || size.0 > 16384 || size.1 > 16384 {
            return Err(format!("unreasonable frame size {}x{}", size.0, size.1));
        }
        let (sync_ms, render_ms, viewport) = self.update_and_draw(data, cam, size);
        let (w, h) = (size.0 as usize, size.1 as usize);
        let bytes = w * h * 3;

        let t = Instant::now();
        let mut out = RenderOut { sync_ms, render_ms, ..RenderOut::default() };
        match target {
            Some(target) => {
                let target = target.get_mut(..bytes).ok_or("shared memory block is smaller than the frame")?;
                if allow_bottom_up {
                    // glReadPixels straight into the shared block: no copy, no flip.
                    self.context.read_pixels(Some(target), None, &viewport).map_err(|e| format!("read_pixels: {e}"))?;
                    out.bottom_up = true;
                } else {
                    self.rgb.resize(bytes, 0);
                    self.context.read_pixels(Some(&mut self.rgb), None, &viewport).map_err(|e| format!("read_pixels: {e}"))?;
                    // One pass: copy rows in reverse order instead of flip-then-copy.
                    let stride = w * 3;
                    for (dst, src) in target.chunks_exact_mut(stride).zip(self.rgb.chunks_exact(stride).rev()) {
                        dst.copy_from_slice(src);
                    }
                }
                out.in_target = true;
            }
            None => {
                self.rgb.resize(bytes, 0);
                self.context.read_pixels(Some(&mut self.rgb), None, &viewport).map_err(|e| format!("read_pixels: {e}"))?;
                flip_rows(&mut self.rgb, h, w * 3);
            }
        }
        out.readback_ms = ms(t);
        Ok(out)
    }

    fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    fn render_depth(&mut self, data: &mut Data, cam: &Camera, near_m: Option<f32>) -> Result<(Vec<f32>, (u32, u32), MjvGLCamera), String> {
        let size = if self.size.0 == 0 { (1280, 800) } else { self.size };
        let extent = data.model().stat().extent as f32;
        let original_znear = data.model().vis().map.znear;
        if let Some(near) = near_m {
            // SAFETY: only a visualisation scalar changes, and it is restored below.
            unsafe { data.model_mut() }.vis_mut().map.znear = near / extent;
        }
        let near_far = (data.model().vis().map.znear * extent, self.near_far.1);
        let (_, _, viewport) = self.update_and_draw(data, cam, size);
        let (w, h) = (size.0 as usize, size.1 as usize);
        let mut depth = vec![0f32; w * h];
        let read = self.context.read_pixels(None, Some(&mut depth), &viewport).map_err(|e| format!("read_pixels: {e}"));
        let gl_camera = self.scene.camera()[0].clone();
        if near_m.is_some() {
            // SAFETY: as above.
            unsafe { data.model_mut() }.vis_mut().map.znear = original_znear;
        }
        read?;
        flip_rows(&mut depth, h, w);
        // mjr_readPixels returns the 0..1 depth buffer value (0 = near plane); linearise it the
        // same way the wrapper does for a perspective projection.
        let (near, far) = near_far;
        for d in &mut depth {
            *d = near / (1.0 - *d * (1.0 - near / far));
        }
        Ok((depth, size, gl_camera))
    }

    fn pick(&self, data: &mut Data, norm_x: f64, norm_y_top: f64) -> Result<SceneSelection, String> {
        if self.size.0 == 0 {
            return Err("pick before the first render".into());
        }
        let aspect = self.size.0 as f64 / self.size.1 as f64;
        Ok(self.scene.find_selection(data, &self.option, aspect, norm_x, 1.0 - norm_y_top))
    }

    fn upload_hfield(&mut self, data: &Data) -> Result<(), String> {
        self.context.upload_hfield(data.model(), 0).map_err(|e| format!("upload_hfield: {e}"))
    }

    fn model_changed(&mut self, data: &mut Data) -> Result<String, String> {
        self.gl.make_current()?;
        let model = data.model();
        // Assigning drops the old context/scene (mjr_freeContext) with the GL context current.
        // SAFETY: the compatibility context is current on this thread.
        self.context = unsafe { MjrContext::new(model) };
        self.context.offscreen();
        self.scene = MjvScene::new(model, model.ffi().ngeom as usize + EXTRA_GEOMS);
        self.near_far = near_far(model);
        self.off = (self.context.off_width() as u32, self.context.off_height() as u32);
        Ok("recreated MjrContext + MjvScene".into())
    }

    fn off_size(&self) -> (u32, u32) {
        self.off
    }

    fn frame_size(&self) -> (u32, u32) {
        self.size
    }

    fn pump(&mut self) {
        // The hidden window is a real top-level window: answer the system's messages now and then
        // so that nothing broadcasting to all windows ever waits on this process.
        if self.last_pump.elapsed() >= Duration::from_millis(50) {
            self.gl.pump();
            self.last_pump = Instant::now();
        }
    }

    fn try_second_instance(&mut self, data: &Data) -> String {
        let second = MjRenderer::builder().width(64).height(64).build(data.model());
        let outcome = match second {
            Ok(_) => "second renderer (MjRenderer) created: Ok".to_owned(),
            Err(e) => format!("second renderer (MjRenderer): Err({e}: {e:?})"),
        };
        let restored = self.gl.make_current();
        format!("{outcome}; own context made current again: {}", restored.is_ok())
    }
}
