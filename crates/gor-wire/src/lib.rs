//! Wire protocol between the desktop app (host) and the 3D worker process (`gor-view3d`).
//! Promoted from the G0 spike: no MuJoCo, no windowing, no dependencies.
//!
//! * [`wire`] - framing and the message set ([`Request`], [`Response`]).
//! * [`camera`] - the orbit camera and its projection (host side picking aids).
//! * [`fault`] - [`FaultReport`]: summary / detail / remedy, and exit-code mapping.
//! * [`shm`] - optional shared-memory frame transport (Windows).
//! * [`limits`] - the frame sizes a worker accepts.
//!
//! `PROTOCOL.md` in this crate's directory describes the bytes.

pub mod camera;
pub mod fault;
pub mod limits;
pub mod shm;
pub mod wire;

pub use camera::Camera;
pub use fault::FaultReport;
pub use limits::{FrameSizeError, MAX_FRAME_PIXELS, MAX_FRAME_SIDE, validate_frame_size};
pub use wire::{
    FrameHead, FrameReply, FrameTransport, HelloOk, PickKind, PickReply, Request, Response, SceneLoaded,
    VehicleReadback, read_message, write_message, write_message_split,
};

/// `"GORW"` as little-endian bytes on the wire. Every message starts with it, so a stray `printf`
/// on the worker's stdout is detected as a desync instead of being parsed as a length.
pub const MAGIC: u32 = u32::from_le_bytes(*b"GORW");

/// Bumped on any incompatible change. Independent of `gor_core::scene3d::PROTOCOL_VERSION`, which
/// versions the JSON content; this one versions the binary framing and message set. The host
/// sends it in `Hello`, the worker answers with its own, and either side refuses a mismatch.
pub const WIRE_VERSION: u32 = 1;

/// Upper bound for a payload the reader accepts. An 8192 x 8192 RGB frame is 192 MiB.
pub const MAX_PAYLOAD: u32 = 256 * 1024 * 1024;

/// Vertical field of view of the scene's free camera, degrees. `gor-physics` writes
/// `visual/global fovy="45"`, so the host can project world points without asking the worker.
pub const FOVY_DEG: f64 = 45.0;
