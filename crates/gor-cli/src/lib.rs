//! Headless commands shared by `gor-headless` and the desktop binary.
//!
//! Nothing here opens a window, touches MuJoCo or uses the network. The
//! desktop app calls [`demo::stage1_manifest`] too, so the UI and the CLI run
//! the same immutable inputs and must agree tick for tick.

#![forbid(unsafe_code)]

pub mod assets;
pub mod commands;
pub mod demo;

pub use assets::{AssetRoot, AssetRootError};
