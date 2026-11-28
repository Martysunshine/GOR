//! A hidden window with a current OpenGL **compatibility** context (MuJoCo's renderer is
//! fixed-function). Our own winit/glutin window rather than the wrapper's `MjRenderer`, because
//! the wrapper fixes the frame size at construction and cannot be created twice in a process.
//!
//! Unlike the wrapper's fallback this keeps the event loop, so the window's message queue can be
//! serviced ([`HiddenGl::pump`]): Windows flags a top-level window whose queue is never read as
//! "not responding".

use std::time::Duration;

use glutin::config::ConfigTemplateBuilder;
use glutin::context::{
    ContextApi, ContextAttributesBuilder, GlProfile, PossiblyCurrentContext, Version,
};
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

use crate::fault::InitError;

/// Field order is drop order: context and surface go before the window they belong to.
struct GlState {
    context: PossiblyCurrentContext,
    surface: Surface<WindowSurface>,
    _window: Window,
}

struct App {
    state: Option<GlState>,
    error: Option<InitError>,
    version: (u8, u8),
}

impl App {
    fn create(&self, event_loop: &ActiveEventLoop) -> Result<GlState, InitError> {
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
        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(0)
            .with_depth_size(24)
            .with_stencil_size(8);
        let (window, config) = DisplayBuilder::new()
            .with_preference(ApiPreference::FallbackEgl)
            .with_window_attributes(Some(attrs))
            .build(event_loop, template, |configs| {
                configs
                    .reduce(|best, c| {
                        if c.num_samples() < best.num_samples() {
                            c
                        } else {
                            best
                        }
                    })
                    .expect("the display offers no OpenGL framebuffer configuration")
            })
            .map_err(|e| InitError::NoContext(format!("GL display/config: {e}")))?;
        let window =
            window.ok_or_else(|| InitError::WindowSystem("no window was created".into()))?;
        let handle = window
            .window_handle()
            .map_err(|e| InitError::WindowSystem(format!("window handle: {e}")))?
            .as_raw();

        // MuJoCo's renderer is fixed-function: it needs the compatibility profile.
        let context_attrs = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Compatibility)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(
                self.version.0,
                self.version.1,
            ))))
            .build(Some(handle));
        let display = config.display();
        // SAFETY: `handle` belongs to `window`, which outlives the context and surface
        // (see the field order of GlState).
        let not_current =
            unsafe { display.create_context(&config, &context_attrs) }.map_err(|e| {
                InitError::NoContext(format!(
                    "create OpenGL {}.{} compatibility context: {e}",
                    self.version.0, self.version.1
                ))
            })?;
        let surface_attrs = window
            .build_surface_attributes(SurfaceAttributesBuilder::<WindowSurface>::new())
            .map_err(|e| InitError::NoContext(format!("surface attributes: {e}")))?;
        // SAFETY: as above.
        let surface = unsafe { display.create_window_surface(&config, &surface_attrs) }
            .map_err(|e| InitError::NoContext(format!("create window surface: {e}")))?;
        let context = not_current
            .make_current(&surface)
            .map_err(|e| InitError::NoContext(format!("make current: {e}")))?;
        Ok(GlState {
            context,
            surface,
            _window: window,
        })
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

/// A hidden 16 x 16 window with a current OpenGL compatibility context.
pub struct HiddenGl {
    app: App,
    event_loop: EventLoop<()>,
}

impl HiddenGl {
    /// Requested context version when `GOR_3D_GL_VERSION` is not set. A compatibility context of
    /// "2.0" is how drivers are asked for "the highest compatibility context you have".
    pub const DEFAULT_VERSION: (u8, u8) = (2, 0);

    /// Main thread only, once per process (winit restriction).
    pub fn new(version: (u8, u8)) -> Result<Self, InitError> {
        let mut event_loop = EventLoop::new()
            .map_err(|e| InitError::WindowSystem(format!("winit event loop: {e}")))?;
        let mut app = App {
            state: None,
            error: None,
            version,
        };
        let _ = event_loop.pump_app_events(Some(Duration::ZERO), &mut app);
        if let Some(e) = app.error.take() {
            return Err(e);
        }
        if app.state.is_none() {
            return Err(InitError::WindowSystem(
                "winit never delivered `resumed`: no window, no GL context".into(),
            ));
        }
        Ok(Self { app, event_loop })
    }

    /// Reads the window's pending messages so Windows does not consider it hung.
    pub fn pump(&mut self) {
        let _ = self
            .event_loop
            .pump_app_events(Some(Duration::ZERO), &mut self.app);
    }

    /// Makes the context current on this thread again (after anything else touched GL).
    pub fn make_current(&self) -> Result<(), String> {
        let s = self.app.state.as_ref().expect("state exists after new()");
        s.context
            .make_current(&s.surface)
            .map_err(|e| format!("make current: {e}"))
    }
}

/// `GOR_3D_GL_VERSION=major.minor`, else [`HiddenGl::DEFAULT_VERSION`]. A diagnostic override.
pub fn requested_version() -> (u8, u8) {
    std::env::var("GOR_3D_GL_VERSION")
        .ok()
        .and_then(|v| {
            let (a, b) = v.split_once('.')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or(HiddenGl::DEFAULT_VERSION)
}
