//! Wire protocol, camera maths and the synthetic terrain generator shared by `g0-host` and
//! `g0-worker`. No MuJoCo, no windowing: this is everything the host needs to know about the 3D
//! world without linking the physics library.
//!
//! See `PROTOCOL.md` at the workspace root for the byte-level description.

pub mod camera;
pub mod shm;
pub mod terrain;
pub mod wire;

pub use camera::Camera;
pub use wire::{
    DebugOp, DepthSample, FrameHead, FrameTransport, HeightProbe, Hello, PickHit, Request, Response,
    read_message, write_message, write_message_split,
};

/// `"G0V3"` as little-endian bytes on the wire. Every message starts with it, so a stray `printf`
/// on the worker's stdout is detected as a desync instead of being parsed as a length.
pub const MAGIC: u32 = u32::from_le_bytes(*b"G0V3");

/// Bumped on any incompatible change. The worker reports it in `Hello`.
pub const PROTOCOL_VERSION: u32 = 1;

/// Upper bound for a payload the reader accepts (a 4K RGB frame is about 25 MiB).
pub const MAX_PAYLOAD: u32 = 64 * 1024 * 1024;

/// Vertical field of view of MuJoCo's free camera, degrees. Fixed in the scene XML
/// (`visual/global fovy`), so the host can project world points without asking the worker.
pub const FOVY_DEG: f64 = 45.0;
