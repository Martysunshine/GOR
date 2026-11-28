//! Binary framing and message codecs. Little-endian throughout.
//!
//! ```text
//! message := magic:u32 ("G0V3") | kind:u16 | reserved:u16 (0) | len:u32 | payload[len]
//! string  := len:u16 | utf8[len]
//! ```

use std::io::{self, Read, Write};

use crate::{Camera, MAGIC, MAX_PAYLOAD};

pub const HEADER_LEN: usize = 12;

// Request kinds (host -> worker).
pub const K_HELLO: u16 = 0x01;
pub const K_RENDER: u16 = 0x02;
pub const K_PICK: u16 = 0x03;
pub const K_EDIT_HFIELD: u16 = 0x04;
pub const K_REBUILD_SCENE: u16 = 0x05;
pub const K_DEPTH_TOP_DOWN: u16 = 0x06;
pub const K_QUIT: u16 = 0x07;
pub const K_PROBE_HEIGHTS: u16 = 0x08;
pub const K_ATTACH_SHM: u16 = 0x09;
pub const K_DEBUG: u16 = 0x0A;

// Response kinds (worker -> host).
pub const K_HELLO_ACK: u16 = 0x81;
pub const K_FRAME: u16 = 0x82;
pub const K_PICK_RESULT: u16 = 0x83;
pub const K_EDIT_ACK: u16 = 0x84;
pub const K_REBUILD_ACK: u16 = 0x85;
pub const K_DEPTH_RESULT: u16 = 0x86;
pub const K_BYE: u16 = 0x87;
pub const K_HEIGHTS: u16 = 0x88;
pub const K_SHM_ATTACHED: u16 = 0x89;
pub const K_DEBUG_RESULT: u16 = 0x8A;
pub const K_ERROR: u16 = 0xEE;

/// `Render.flags`: put the pixels into the attached shared-memory block instead of the pipe.
pub const RENDER_FLAG_SHM: u32 = 1 << 0;
/// `Render.flags`: the worker may leave rows bottom-up (OpenGL order) and say so in the reply.
pub const RENDER_FLAG_ALLOW_BOTTOM_UP: u32 = 1 << 1;

/// Fixed-size part of a `Frame` reply, in bytes (the pixels follow when sent inline).
pub const FRAME_HEAD_LEN: usize = 8 + 24 + 4 * 4 + 4 + 4 + 1 + 1 + 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum DebugOp {
    /// Compile deliberately invalid MJCF and report what the wrapper returned.
    InvalidXml = 1,
    /// Recompile the scene with a 100000 x 100000 offscreen buffer and recreate the GL context.
    OversizeOffscreen = 2,
    /// Try to create a second renderer (second winit event loop) in the same process.
    SecondRenderer = 3,
    /// Call `mju_error` directly.
    MjuError = 4,
    /// Rust panic on the worker's main thread.
    Panic = 5,
    /// Emit a MuJoCo warning (`mju_warning`) to see where it is printed.
    MjuWarning = 6,
    /// Ask the renderer for a frame larger than the offscreen buffer.
    RenderTooLarge = 7,
    /// Report which top-level windows the worker process owns and whether any is visible.
    Windows = 8,
}

impl DebugOp {
    pub fn from_u32(v: u32) -> Option<Self> {
        Some(match v {
            1 => Self::InvalidXml,
            2 => Self::OversizeOffscreen,
            3 => Self::SecondRenderer,
            4 => Self::MjuError,
            5 => Self::Panic,
            6 => Self::MjuWarning,
            7 => Self::RenderTooLarge,
            8 => Self::Windows,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Hello,
    Render { width: u32, height: u32, flags: u32, camera: Camera, drone_pos: [f64; 3], tick: u64 },
    /// Normalised image coordinates in `0..1`, measured from the image's **top-left** corner.
    /// Uses the camera and size of the last `Render`.
    Pick { norm_x: f64, norm_y: f64 },
    /// Add `delta_m` metres to a rectangular patch of samples and re-upload the height field.
    EditHfield { row0: u32, col0: u32, rows: u32, cols: u32, delta_m: f32 },
    /// Recompile the whole model from XML with a `samples` x `samples` height field.
    RebuildScene { samples: u32 },
    /// Render straight down from `eye_height` metres above the origin (north up) with depth
    /// read-back and return a `grid` x `grid` lattice of world-space surface points.
    /// `near_m > 0` overrides the near clip plane for this pass (0 = the model's own, 0.3 m here).
    DepthTopDown { grid: u32, eye_height: f64, near_m: f64 },
    Quit,
    /// Vertical rays at the given (x, y) positions.
    ProbeHeights { points: Vec<[f64; 2]> },
    /// Map the named shared-memory block (created by the host) for frame transport.
    AttachShm { size: u64, name: String },
    Debug { op: DebugOp },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hello {
    pub protocol_version: u32,
    pub pid: u32,
    pub backend: String,
    pub gl_vendor: String,
    pub gl_renderer: String,
    pub gl_version: String,
    pub gl_profile: String,
    pub glsl_version: String,
    pub mujoco_version: String,
    pub hfield_samples: u32,
    pub off_width: u32,
    pub off_height: u32,
    pub off_samples: u32,
    pub scene_compile_ms: f32,
    pub renderer_init_ms: f32,
    /// Free-form notes from initialisation (which features were detected, and so on).
    pub notes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameTransport {
    /// `width * height * 3` bytes follow the head in the same message.
    Inline = 0,
    /// The pixels are at offset 0 of the attached shared-memory block.
    Shm = 1,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameHead {
    pub tick: u64,
    /// Body `xpos` of the drone read back from MuJoCo after forward kinematics.
    pub drone_xpos: [f64; 3],
    /// Scene update: mocap write + forward kinematics + `mjv_updateScene`.
    pub sync_ms: f32,
    /// `mjr_render` followed by `glFinish`. Negative when the backend cannot separate it.
    pub render_ms: f32,
    /// `mjr_readPixels` plus the vertical flip. When `render_ms` is negative this is render +
    /// read-back together.
    pub readback_ms: f32,
    /// Everything the worker did for this request, from "request decoded" to "about to write".
    pub handle_ms: f32,
    pub width: u32,
    pub height: u32,
    pub transport: FrameTransport,
    /// 1 when row 0 of the pixel data is the **bottom** row of the image.
    pub bottom_up: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PickHit {
    pub body_id: i32,
    pub geom_id: i32,
    pub body: String,
    pub geom: String,
    pub point: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthSample {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeightProbe {
    pub x: f64,
    pub y: f64,
    /// Height from `mj_ray` (all geoms), NaN on a miss.
    pub ray_z: f64,
    /// Name of the geom `mj_ray` hit.
    pub ray_geom: String,
    /// Height from `mj_rayHfield` (terrain geom only), NaN on a miss.
    pub hfield_z: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    Hello(Hello),
    /// `payload` is the complete message payload; the pixels (if inline) start at
    /// [`FRAME_HEAD_LEN`]. Kept in one allocation so a 6 MiB frame is never copied here.
    Frame { head: FrameHead, payload: Vec<u8> },
    Pick(Option<PickHit>),
    EditAck { edit_ms: f32, upload_ms: f32 },
    RebuildAck { samples: u32, compile_ms: f32, fill_ms: f32, data_ms: f32, upload_ms: f32 },
    Depth { render_ms: f32, eye: [f64; 3], grid: u32, samples: Vec<DepthSample> },
    Bye,
    Heights(Vec<HeightProbe>),
    ShmAttached,
    DebugResult(String),
    Error { fatal: bool, message: String },
}

impl Response {
    /// Pixel bytes of an inline frame (empty for every other reply).
    pub fn inline_pixels(&self) -> &[u8] {
        match self {
            Response::Frame { payload, .. } if payload.len() > FRAME_HEAD_LEN => &payload[FRAME_HEAD_LEN..],
            _ => &[],
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------------------------

fn header(kind: u16, len: usize) -> io::Result<[u8; HEADER_LEN]> {
    let len = u32::try_from(len).ok().filter(|&l| l <= MAX_PAYLOAD).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, format!("payload of {len} bytes exceeds the protocol limit"))
    })?;
    let mut h = [0u8; HEADER_LEN];
    h[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    h[4..6].copy_from_slice(&kind.to_le_bytes());
    h[8..12].copy_from_slice(&len.to_le_bytes());
    Ok(h)
}

/// Writes one message and flushes.
pub fn write_message(w: &mut impl Write, kind: u16, payload: &[u8]) -> io::Result<()> {
    write_message_split(w, kind, payload, &[])
}

/// Writes one message whose payload is `head` followed by `tail`, without concatenating them
/// (the tail is the pixel buffer).
pub fn write_message_split(w: &mut impl Write, kind: u16, head: &[u8], tail: &[u8]) -> io::Result<()> {
    // Header and head go out in one write so that a small reply is a single syscall.
    let mut first = Vec::with_capacity(HEADER_LEN + head.len());
    first.extend_from_slice(&header(kind, head.len() + tail.len())?);
    first.extend_from_slice(head);
    w.write_all(&first)?;
    if !tail.is_empty() {
        w.write_all(tail)?;
    }
    w.flush()
}

/// Reads one message. `Ok(None)` means a clean end of stream before the first header byte.
pub fn read_message(r: &mut impl Read) -> io::Result<Option<(u16, Vec<u8>)>> {
    let mut h = [0u8; HEADER_LEN];
    let mut filled = 0;
    while filled < HEADER_LEN {
        match r.read(&mut h[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stream ended inside a header")),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let magic = u32::from_le_bytes(h[0..4].try_into().unwrap());
    if magic != MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("protocol desync: expected magic G0V3, got bytes {:02x?} ({:?})", &h[0..4], String::from_utf8_lossy(&h)),
        ));
    }
    let kind = u16::from_le_bytes(h[4..6].try_into().unwrap());
    let len = u32::from_le_bytes(h[8..12].try_into().unwrap());
    if len > MAX_PAYLOAD {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("payload length {len} exceeds the limit")));
    }
    let mut payload = vec![0u8; len as usize];
    r.read_exact(&mut payload)?;
    Ok(Some((kind, payload)))
}

// ---------------------------------------------------------------------------------------------
// Field codecs
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) { self.0.push(v) }
    fn u16(&mut self, v: u16) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn u32(&mut self, v: u32) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn i32(&mut self, v: i32) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn u64(&mut self, v: u64) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn f32(&mut self, v: f32) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn f64(&mut self, v: f64) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn v3(&mut self, v: [f64; 3]) { v.iter().for_each(|&c| self.f64(c)) }
    fn str(&mut self, s: &str) {
        let bytes = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
        self.u16(bytes.len() as u16);
        self.0.extend_from_slice(bytes);
    }
}

struct R<'a> {
    buf: &'a [u8],
    pos: usize,
}

fn truncated() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "message payload is shorter than its fields")
}

impl<'a> R<'a> {
    fn new(buf: &'a [u8]) -> Self { Self { buf, pos: 0 } }
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.buf.len()).ok_or_else(truncated)?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> io::Result<u8> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> io::Result<u16> { Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap())) }
    fn u32(&mut self) -> io::Result<u32> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn i32(&mut self) -> io::Result<i32> { Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> io::Result<u64> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn f32(&mut self) -> io::Result<f32> { Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn f64(&mut self) -> io::Result<f64> { Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn v3(&mut self) -> io::Result<[f64; 3]> { Ok([self.f64()?, self.f64()?, self.f64()?]) }
    fn str(&mut self) -> io::Result<String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

fn bad_kind(kind: u16) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("unknown message kind 0x{kind:02x}"))
}

impl Request {
    pub fn encode(&self) -> (u16, Vec<u8>) {
        let mut w = W::default();
        let kind = match self {
            Request::Hello => K_HELLO,
            Request::Render { width, height, flags, camera, drone_pos, tick } => {
                w.u32(*width);
                w.u32(*height);
                w.u32(*flags);
                w.v3(camera.lookat);
                w.f64(camera.distance);
                w.f64(camera.azimuth);
                w.f64(camera.elevation);
                w.v3(*drone_pos);
                w.u64(*tick);
                K_RENDER
            }
            Request::Pick { norm_x, norm_y } => {
                w.f64(*norm_x);
                w.f64(*norm_y);
                K_PICK
            }
            Request::EditHfield { row0, col0, rows, cols, delta_m } => {
                w.u32(*row0);
                w.u32(*col0);
                w.u32(*rows);
                w.u32(*cols);
                w.f32(*delta_m);
                K_EDIT_HFIELD
            }
            Request::RebuildScene { samples } => {
                w.u32(*samples);
                K_REBUILD_SCENE
            }
            Request::DepthTopDown { grid, eye_height, near_m } => {
                w.u32(*grid);
                w.f64(*eye_height);
                w.f64(*near_m);
                K_DEPTH_TOP_DOWN
            }
            Request::Quit => K_QUIT,
            Request::ProbeHeights { points } => {
                w.u32(points.len() as u32);
                for p in points {
                    w.f64(p[0]);
                    w.f64(p[1]);
                }
                K_PROBE_HEIGHTS
            }
            Request::AttachShm { size, name } => {
                w.u64(*size);
                w.str(name);
                K_ATTACH_SHM
            }
            Request::Debug { op } => {
                w.u32(*op as u32);
                K_DEBUG
            }
        };
        (kind, w.0)
    }

    pub fn decode(kind: u16, payload: &[u8]) -> io::Result<Self> {
        let mut r = R::new(payload);
        Ok(match kind {
            K_HELLO => Request::Hello,
            K_RENDER => Request::Render {
                width: r.u32()?,
                height: r.u32()?,
                flags: r.u32()?,
                camera: Camera { lookat: r.v3()?, distance: r.f64()?, azimuth: r.f64()?, elevation: r.f64()? },
                drone_pos: r.v3()?,
                tick: r.u64()?,
            },
            K_PICK => Request::Pick { norm_x: r.f64()?, norm_y: r.f64()? },
            K_EDIT_HFIELD => Request::EditHfield {
                row0: r.u32()?,
                col0: r.u32()?,
                rows: r.u32()?,
                cols: r.u32()?,
                delta_m: r.f32()?,
            },
            K_REBUILD_SCENE => Request::RebuildScene { samples: r.u32()? },
            K_DEPTH_TOP_DOWN => Request::DepthTopDown { grid: r.u32()?, eye_height: r.f64()?, near_m: r.f64()? },
            K_QUIT => Request::Quit,
            K_PROBE_HEIGHTS => {
                let n = r.u32()? as usize;
                let mut points = Vec::with_capacity(n.min(1 << 16));
                for _ in 0..n {
                    points.push([r.f64()?, r.f64()?]);
                }
                Request::ProbeHeights { points }
            }
            K_ATTACH_SHM => Request::AttachShm { size: r.u64()?, name: r.str()? },
            K_DEBUG => {
                let op = r.u32()?;
                Request::Debug { op: DebugOp::from_u32(op).ok_or_else(|| bad_kind(op as u16))? }
            }
            other => return Err(bad_kind(other)),
        })
    }

    /// Encodes and writes the request as one message.
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let (kind, payload) = self.encode();
        write_message(w, kind, &payload)
    }
}

impl FrameHead {
    pub fn encode(&self) -> [u8; FRAME_HEAD_LEN] {
        let mut w = W(Vec::with_capacity(FRAME_HEAD_LEN));
        w.u64(self.tick);
        w.v3(self.drone_xpos);
        w.f32(self.sync_ms);
        w.f32(self.render_ms);
        w.f32(self.readback_ms);
        w.f32(self.handle_ms);
        w.u32(self.width);
        w.u32(self.height);
        w.u8(self.transport as u8);
        w.u8(self.bottom_up as u8);
        w.u16(0);
        w.0.try_into().expect("FRAME_HEAD_LEN matches the encoder")
    }

    fn decode(r: &mut R<'_>) -> io::Result<Self> {
        let head = FrameHead {
            tick: r.u64()?,
            drone_xpos: r.v3()?,
            sync_ms: r.f32()?,
            render_ms: r.f32()?,
            readback_ms: r.f32()?,
            handle_ms: r.f32()?,
            width: r.u32()?,
            height: r.u32()?,
            transport: if r.u8()? == 1 { FrameTransport::Shm } else { FrameTransport::Inline },
            bottom_up: r.u8()? != 0,
        };
        r.u16()?;
        Ok(head)
    }
}

impl Response {
    /// Encodes every reply except `Frame`, which the worker writes with
    /// [`write_message_split`] straight from the renderer's pixel buffer.
    pub fn encode(&self) -> (u16, Vec<u8>) {
        let mut w = W::default();
        let kind = match self {
            Response::Hello(h) => {
                w.u32(h.protocol_version);
                w.u32(h.pid);
                w.str(&h.backend);
                w.str(&h.gl_vendor);
                w.str(&h.gl_renderer);
                w.str(&h.gl_version);
                w.str(&h.gl_profile);
                w.str(&h.glsl_version);
                w.str(&h.mujoco_version);
                w.u32(h.hfield_samples);
                w.u32(h.off_width);
                w.u32(h.off_height);
                w.u32(h.off_samples);
                w.f32(h.scene_compile_ms);
                w.f32(h.renderer_init_ms);
                w.str(&h.notes);
                K_HELLO_ACK
            }
            Response::Frame { head, payload } => {
                w.0.extend_from_slice(&head.encode());
                if payload.len() > FRAME_HEAD_LEN {
                    w.0.extend_from_slice(&payload[FRAME_HEAD_LEN..]);
                }
                K_FRAME
            }
            Response::Pick(hit) => {
                match hit {
                    None => w.u8(0),
                    Some(h) => {
                        w.u8(1);
                        w.i32(h.body_id);
                        w.i32(h.geom_id);
                        w.str(&h.body);
                        w.str(&h.geom);
                        w.v3(h.point);
                    }
                }
                K_PICK_RESULT
            }
            Response::EditAck { edit_ms, upload_ms } => {
                w.f32(*edit_ms);
                w.f32(*upload_ms);
                K_EDIT_ACK
            }
            Response::RebuildAck { samples, compile_ms, fill_ms, data_ms, upload_ms } => {
                w.u32(*samples);
                w.f32(*compile_ms);
                w.f32(*fill_ms);
                w.f32(*data_ms);
                w.f32(*upload_ms);
                K_REBUILD_ACK
            }
            Response::Depth { render_ms, eye, grid, samples } => {
                w.f32(*render_ms);
                w.v3(*eye);
                w.u32(*grid);
                for s in samples {
                    w.f32(s.x);
                    w.f32(s.y);
                    w.f32(s.z);
                }
                K_DEPTH_RESULT
            }
            Response::Bye => K_BYE,
            Response::Heights(probes) => {
                w.u32(probes.len() as u32);
                for p in probes {
                    w.f64(p.x);
                    w.f64(p.y);
                    w.f64(p.ray_z);
                    w.str(&p.ray_geom);
                    w.f64(p.hfield_z);
                }
                K_HEIGHTS
            }
            Response::ShmAttached => K_SHM_ATTACHED,
            Response::DebugResult(text) => {
                w.str(text);
                K_DEBUG_RESULT
            }
            Response::Error { fatal, message } => {
                w.u8(*fatal as u8);
                w.str(message);
                K_ERROR
            }
        };
        (kind, w.0)
    }

    pub fn decode(kind: u16, payload: Vec<u8>) -> io::Result<Self> {
        if kind == K_FRAME {
            let head = FrameHead::decode(&mut R::new(&payload))?;
            if head.transport == FrameTransport::Inline {
                let want = FRAME_HEAD_LEN + head.width as usize * head.height as usize * 3;
                if payload.len() != want {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("frame payload is {} bytes, expected {want}", payload.len()),
                    ));
                }
            }
            return Ok(Response::Frame { head, payload });
        }
        let mut r = R::new(&payload);
        Ok(match kind {
            K_HELLO_ACK => Response::Hello(Hello {
                protocol_version: r.u32()?,
                pid: r.u32()?,
                backend: r.str()?,
                gl_vendor: r.str()?,
                gl_renderer: r.str()?,
                gl_version: r.str()?,
                gl_profile: r.str()?,
                glsl_version: r.str()?,
                mujoco_version: r.str()?,
                hfield_samples: r.u32()?,
                off_width: r.u32()?,
                off_height: r.u32()?,
                off_samples: r.u32()?,
                scene_compile_ms: r.f32()?,
                renderer_init_ms: r.f32()?,
                notes: r.str()?,
            }),
            K_PICK_RESULT => Response::Pick(if r.u8()? == 0 {
                None
            } else {
                Some(PickHit { body_id: r.i32()?, geom_id: r.i32()?, body: r.str()?, geom: r.str()?, point: r.v3()? })
            }),
            K_EDIT_ACK => Response::EditAck { edit_ms: r.f32()?, upload_ms: r.f32()? },
            K_REBUILD_ACK => Response::RebuildAck {
                samples: r.u32()?,
                compile_ms: r.f32()?,
                fill_ms: r.f32()?,
                data_ms: r.f32()?,
                upload_ms: r.f32()?,
            },
            K_DEPTH_RESULT => {
                let render_ms = r.f32()?;
                let eye = r.v3()?;
                let grid = r.u32()?;
                let n = (grid as usize).checked_mul(grid as usize).ok_or_else(truncated)?;
                let mut samples = Vec::with_capacity(n.min(1 << 20));
                for _ in 0..n {
                    samples.push(DepthSample { x: r.f32()?, y: r.f32()?, z: r.f32()? });
                }
                Response::Depth { render_ms, eye, grid, samples }
            }
            K_BYE => Response::Bye,
            K_HEIGHTS => {
                let n = r.u32()? as usize;
                let mut probes = Vec::with_capacity(n.min(1 << 16));
                for _ in 0..n {
                    probes.push(HeightProbe {
                        x: r.f64()?,
                        y: r.f64()?,
                        ray_z: r.f64()?,
                        ray_geom: r.str()?,
                        hfield_z: r.f64()?,
                    });
                }
                Response::Heights(probes)
            }
            K_SHM_ATTACHED => Response::ShmAttached,
            K_DEBUG_RESULT => Response::DebugResult(r.str()?),
            K_ERROR => Response::Error { fatal: r.u8()? != 0, message: r.str()? },
            other => return Err(bad_kind(other)),
        })
    }

    /// Encodes and writes any reply as one message.
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let (kind, payload) = self.encode();
        write_message(w, kind, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip_request(req: Request) {
        let mut buf = Vec::new();
        req.write(&mut buf).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(Request::decode(kind, &payload).unwrap(), req);
    }

    fn roundtrip_response(resp: Response) {
        let mut buf = Vec::new();
        resp.write(&mut buf).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(Response::decode(kind, payload).unwrap(), resp);
    }

    #[test]
    fn requests_roundtrip() {
        let camera = Camera { lookat: [1.5, -2.25, 3.0], distance: 20.0, azimuth: 123.456, elevation: -30.0 };
        roundtrip_request(Request::Hello);
        roundtrip_request(Request::Render {
            width: 1280,
            height: 800,
            flags: RENDER_FLAG_SHM,
            camera,
            drone_pos: [0.1, 0.2, 0.3],
            tick: u64::MAX - 3,
        });
        roundtrip_request(Request::Pick { norm_x: 0.5, norm_y: 0.25 });
        roundtrip_request(Request::EditHfield { row0: 1, col0: 2, rows: 40, cols: 40, delta_m: 25.0 });
        roundtrip_request(Request::RebuildScene { samples: 257 });
        roundtrip_request(Request::DepthTopDown { grid: 64, eye_height: 4500.0, near_m: 2000.0 });
        roundtrip_request(Request::Quit);
        roundtrip_request(Request::ProbeHeights { points: vec![[1.0, 2.0], [-3.0, 4.5]] });
        roundtrip_request(Request::AttachShm { size: 1 << 24, name: "Local\\gor-g0-1-1".into() });
        roundtrip_request(Request::Debug { op: DebugOp::InvalidXml });
    }

    #[test]
    fn responses_roundtrip() {
        roundtrip_response(Response::Hello(Hello { gl_vendor: "Intel".into(), pid: 42, ..Hello::default() }));
        roundtrip_response(Response::Pick(None));
        roundtrip_response(Response::Pick(Some(PickHit {
            body_id: 1,
            geom_id: 4,
            body: "drone".into(),
            geom: "drone_hub".into(),
            point: [1.0, 2.0, 3.0],
        })));
        roundtrip_response(Response::EditAck { edit_ms: 0.1, upload_ms: 12.5 });
        roundtrip_response(Response::RebuildAck { samples: 193, compile_ms: 1.0, fill_ms: 2.0, data_ms: 0.5, upload_ms: 3.0 });
        roundtrip_response(Response::Depth {
            render_ms: 9.0,
            eye: [0.0, 0.0, 4500.0],
            grid: 2,
            samples: vec![DepthSample { x: 1.0, y: 2.0, z: 3.0 }; 4],
        });
        roundtrip_response(Response::Bye);
        roundtrip_response(Response::Heights(vec![HeightProbe {
            x: 1.0,
            y: 2.0,
            ray_z: 3.0,
            ray_geom: "terrain".into(),
            hfield_z: 3.0,
        }]));
        roundtrip_response(Response::ShmAttached);
        roundtrip_response(Response::DebugResult("ok".into()));
        roundtrip_response(Response::Error { fatal: true, message: "boom".into() });

        let head = FrameHead {
            tick: 7,
            drone_xpos: [1.0, 2.0, 3.0],
            sync_ms: 0.1,
            render_ms: 2.0,
            readback_ms: 3.0,
            handle_ms: 5.5,
            width: 2,
            height: 1,
            transport: FrameTransport::Inline,
            bottom_up: false,
        };
        let mut buf = Vec::new();
        write_message_split(&mut buf, K_FRAME, &head.encode(), &[1, 2, 3, 4, 5, 6]).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        let resp = Response::decode(kind, payload).unwrap();
        assert_eq!(resp.inline_pixels(), &[1, 2, 3, 4, 5, 6]);
        match resp {
            Response::Frame { head: h, .. } => assert_eq!(h, head),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stray_bytes_are_a_desync_not_a_length() {
        let mut junk: &[u8] = b"WARNING: something printed by C code\n";
        let err = read_message(&mut junk).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("desync"));
    }

    #[test]
    fn clean_eof_is_none() {
        let mut empty: &[u8] = &[];
        assert!(read_message(&mut empty).unwrap().is_none());
    }
}
