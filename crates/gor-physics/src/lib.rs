//! # gor-physics
//!
//! Turns a bounded neighbourhood of the world ([`gor_core::scene3d::SceneNeighbourhood`]) into a
//! MuJoCo model, poses vehicles, answers ray and collision queries and reports scene statistics.
//! It uses only `MjModel` and `MjData`: **no window and no OpenGL**, so it runs headless and in
//! tests. The 3D worker process renders the model offscreen; this crate never renders.
//!
//! * [`neighbourhood_for`] cuts the input out of a [`gor_core::world::World`].
//! * [`PhysicsScene::build`] validates it, writes the MJCF ([`PhysicsScene::model_xml`], a pure
//!   function of the input) and compiles it.
//! * [`PhysicsScene::update_terrain`] swaps height samples in place for brush edits.
//! * [`layers_for`] cuts a real-terrain pack's map layers for a neighbourhood and
//!   [`PhysicsScene::build_layered`] paints them into the terrain texture and adds trees
//!   (display only: no collision, no ray hits).
//!
//! Frame: x east, y north, z up. Scene coordinates are exercise-wide millimetres minus the
//! neighbourhood origin (x and y only; z is absolute), in metres.
//!
//! ## What can still end the process
//!
//! Input is validated before MuJoCo is called, so bad input is a [`PhysicsError`]. MuJoCo reports
//! some conditions by *ending the process* (its default `mjERROR` handler calls `exit`), which no
//! `Result` can intercept. They are not reachable through this crate's safe API with validated
//! input, but they are what remains:
//!
//! * out of memory inside MuJoCo (`mju_malloc` failure); the size limits in [`limits`] keep a
//!   scene to a few MiB, but a nearly full machine can still hit it;
//! * misuse through the escape hatches [`PhysicsScene::model`], [`PhysicsScene::data`] and
//!   [`PhysicsScene::data_mut`] (for example stepping a model with a non-positive time step, or
//!   calling an `mj_*` function with an out-of-range id from unsafe code);
//! * a `mujoco.dll` that is missing or of another version: a missing DLL stops the process
//!   before `main`, a wrong version makes the wrapper panic on first use;
//! * a MuJoCo compile failure is **not** in this list: it is returned as
//!   [`PhysicsError::Compile`] with MuJoCo's message verbatim.
//!
//! MuJoCo also appends warnings and errors to `MUJOCO_LOG.TXT` in the working directory.
//!
//! ## `mujoco.dll` on Windows
//!
//! `build.rs` copies the DLL next to the test and run executables, so `cargo test` needs no
//! `PATH` change. A crate that merely *depends on* `gor-physics` needs the same build script
//! (Cargo hands `DEP_MUJOCO_LIB_DIR` to direct dependents of the `mujoco-rs` crate only).
//! Documentation examples would not find the DLL either, so none of them is compiled and run.

mod error;
mod grid;
mod layout;
mod lines;
mod maplayers;
mod mjcf;
mod models;
mod neighbourhood;
mod scene;
mod texture;

pub use error::PhysicsError;
pub use layout::limits;
pub use maplayers::{
    GroundLook, LAYER_TEXEL_MM, MAX_IMAGERY_SIDE, MAX_LAYER_TEXTURE_SIDE, MAX_TREES, SceneExtras, SceneImagery,
    TREE_GROUP, layers_for, scene_input_from_json,
};
pub use mjcf::SceneOptions;
pub use neighbourhood::neighbourhood_for;
pub use scene::{LayerStats, PhysicsScene, RayHit, RayTarget, SceneData, SceneStats};

/// Where `build.rs` found the `mujoco.dll` it copied (Windows), for error messages.
pub const MUJOCO_DLL_SOURCE: Option<&str> = option_env!("GOR_MUJOCO_DLL_SOURCE");
