//! # gor-app
//!
//! The desktop host: one eframe (wgpu) window that shows the `gor-ui` screens, drives the run
//! through `gor-sim`'s `RunController`, and shows pictures rendered by a separate `gor-view3d`
//! worker process. This crate links no MuJoCo and no OpenGL: whatever happens to the worker, the
//! 2D app keeps running.
//!
//! * [`app_core`] - the window-free state machine (start, atlas, exercise, error) and its five
//!   modes: [`edit`], [`profile_mode`], [`run_mode`] (setup and replay), [`compare_mode`].
//! * [`host`], [`modebar`] - the mode bar and what it asks of the host.
//! * [`view3d`] - the 3D client trait and the render-on-change policy.
//! * [`worker_client`] - the real client: spawn, link thread, watchdog, fault reports.
//! * [`scene_build`] - the bounded scene around the camera (from `gor-core` only).
//! * [`script`], [`dump`] - the self-test script and `dump-state`.
//! * [`perf`] - the performance record.
//! * [`gui`], [`launch`] - the egui shell and the entry point.

pub mod app_core;
pub mod area_client;
pub mod area_mode;
pub mod cli;
pub mod compare_mode;
pub mod dump;
pub mod edit;
pub mod gui;
pub mod host;
pub mod launch;
pub mod modebar;
pub mod perf;
pub mod profile_mode;
pub mod run_mode;
pub mod scene_build;
pub mod script;
pub mod view3d;
pub mod win;
pub mod worker_client;

#[cfg(test)]
mod story_tests;
