//! # gor-view3d
//!
//! The 3D worker: a separate process that owns MuJoCo and a hidden OpenGL context, renders the
//! scene offscreen and answers the desktop app over stdin/stdout (`gor-wire`). A crash, hang or
//! missing driver in here can only ever make the 3D view unavailable; the app stays up.
//!
//! * [`worker::Worker`] - request handler: scene (from `gor-physics`), poses, frames, picks.
//! * [`backend::Renderer`] - hidden window + `MjrContext`/`MjvScene`, per-request viewport,
//!   grow-only offscreen buffer.
//! * [`server`] - the pipe loop, fault injection, pump, clean exit when stdin closes.
//! * [`selftest`] - `gor-view3d --self-test`.
//! * [`fault`], [`logging`] - failure reports and MuJoCo's message hook.
//! * [`testscene`] - the tiny built-in world used by the self-test and the tests.
//!
//! Conventions (documented in `crates/gor-wire/PROTOCOL.md`): frame sizes are in pixels; pick
//! coordinates are normalised from the image's top-left; pixels are top row first; the camera and
//! all positions on the wire are exercise-wide.

pub mod backend;
pub mod fault;
pub mod gl;
pub mod io;
pub mod logging;
pub mod selftest;
pub mod server;
pub mod sys;
pub mod testscene;
pub mod worker;

/// Where `build.rs` found the `mujoco.dll` it copied (Windows), for error messages.
pub const MUJOCO_DLL_SOURCE: Option<&str> = option_env!("GOR_VIEW3D_MUJOCO_DLL_SOURCE");
