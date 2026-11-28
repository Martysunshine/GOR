//! # gor-exercise — exercise packs
//!
//! * [`ExercisePack`] opens an installed exercise pack, verifies every asset
//!   against its manifest (size, SHA-256, content hash) and builds the
//!   baseline [`gor_core::world::World`]. The loader only ever **reads** a
//!   pack: an installed pack is immutable, and every failure names the pack,
//!   the asset and the remedy.
//! * [`list_exercises`] lists the installed exercises for the start screen.
//! * [`ridge_road`] is the deterministic generator of the bundled fictional
//!   exercise "Ridge Road" (an 80 km civilian inspection road in local metres,
//!   with no geographic transformation). `gen-ridge-road` writes it to
//!   `assets/exercises/ridge-road`; a golden test proves the committed pack is
//!   byte-identical to the generator's output.
//!
//! The exercise pack has its own loader, independent of the atlas pack.

#![forbid(unsafe_code)]

mod loader;
pub mod ridge_road;

pub use loader::{
    EXERCISE_PACK_TYPE, ExerciseListing, ExercisePack, GeneratedPack, MANIFEST_FILE, list_exercises, pack_remedy,
    write_pack,
};
