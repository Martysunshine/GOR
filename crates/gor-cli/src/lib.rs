//! Headless commands shared by `gor-headless` and the desktop binary.
//!
//! Nothing here opens a window, touches MuJoCo or uses the network. The
//! desktop app calls [`demo::stage1_manifest`] and [`demo::stage3_plan`] too,
//! so the UI and the CLI run the same immutable inputs and must agree tick for
//! tick (same canonical event digest).
//!
//! * [`cli`] parses the command line and dispatches; the binary is one call to it.
//! * [`commands`] holds one module per command family. Each command is an
//!   in-process function taking `&mut dyn Write` for output and errors and
//!   returning an exit code, so tests run them without spawning a process.
//! * [`runs`] is the one path that executes a manifest and reads and writes
//!   run records; [`storm`] builds the reference "After storm" revision with
//!   the editor's commands.

#![forbid(unsafe_code)]

pub mod assets;
pub mod cli;
pub mod commands;
pub mod demo;
pub mod fmt;
pub mod home;
pub mod parity;
pub mod runs;
pub mod scratch;
pub mod storm;
pub mod worlds;

pub use assets::{AssetRoot, AssetRootError};
