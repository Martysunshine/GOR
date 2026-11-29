//! Binary framing and message codecs. Little-endian throughout.
//!
//! ```text
//! message := magic:u32 ("GORW") | kind:u16 | reserved:u16 (0) | len:u32 | payload[len]
//! string  := len:u32 | utf8[len]
//! option  := present:u8 | value (only when present = 1)
//! ```
//!
//! The byte-level description with every field is in `PROTOCOL.md`.

use std::io::{self, Read, Write};

use crate::fault::FaultReport;
use crate::{Camera, MAGIC, MAX_PAYLOAD};

pub const HEADER_LEN: usize = 12;

// Request kinds (host -> worker).
pub const K_HELLO: u16 = 0x01;
pub const K_LOAD_SCENE: u16 = 0x02;
pub const K_RENDER: u16 = 0x03;
pub const K_PICK: u16 = 0x04;
pub const K_UPDATE_TERRAIN: u16 = 0x05;
pub const K_ATTACH_SHM: u16 = 0x06;
pub const K_SHUTDOWN: u16 = 0x07;

// Response kinds (worker -> host).
pub const K_HELLO_OK: u16 = 0x81;
pub const K_SCENE_LOADED: u16 = 0x82;
pub const K_FRAME: u16 = 0x83;
pub const K_PICK_REPLY: u16 = 0x84;
pub const K_TERRAIN_UPDATED: u16 = 0x85;
pub const K_SHM_ATTACHED: u16 = 0x86;
pub const K_BYE: u16 = 0x87;
pub const K_ERROR: u16 = 0xEE;

/// `Render.flags`: put the pixels into the attached shared-memory block instead of the pipe.
pub const RENDER_FLAG_SHM: u32 = 1 << 0;
/// `Render.flags`: the worker may leave rows bottom-up (OpenGL order) and say so in the reply.
pub const RENDER_FLAG_ALLOW_BOTTOM_UP: u32 = 1 << 1;

/// A request from the host. One request in flight, one reply per request.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// First message of a session. `wire_version` is the host's [`crate::WIRE_VERSION`].
    Hello { wire_version: u32 },
    /// A serialized `gor_core::scene3d::SceneNeighbourhood`, optionally with a `layers` member
    /// (`gor_core::layers::MapLayers` around the neighbourhood; see `PROTOCOL.md`). The worker
    /// rebuilds the MuJoCo scene only when the neighbourhood's `revision` differs from the one it
    /// has loaded, so the layers (texture and trees) are built once per neighbourhood.
    LoadScene { scene_json: String },
    /// Render one frame. `width` x `height` are **pixels**. `camera` is in exercise-wide metres.
    /// `snapshot_json` is a serialized `gor_core::snapshot::WorldSnapshot`; the worker poses the
    /// scene's vehicles from it (it steps nothing). `selection` is a `Selection::key()` string.
    Render {
        width: u32,
        height: u32,
        flags: u32,
        camera: Camera,
        snapshot_json: String,
        selection: Option<String>,
    },
    /// Normalised image coordinates in `0..1`, measured from the image's **top-left** corner.
    /// Uses the camera, size and pose of the last `Render`.
    Pick { norm_x: f64, norm_y: f64 },
    /// A serialized `gor_core::terrain::HeightPatch` replacing samples in the loaded scene.
    UpdateTerrain { patch_json: String },
    /// Map the named shared-memory block (created by the host) for frame transport.
    AttachShm { size: u64, name: String },
    /// Ask the worker to leave: it answers `Bye` and exits with code 0.
    Shutdown,
}

/// Answer to `Hello`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HelloOk {
    pub wire_version: u32,
    pub pid: u32,
    pub backend: String,
    pub gl_vendor: String,
    pub gl_renderer: String,
    pub gl_version: String,
    pub gl_profile: String,
    pub glsl_version: String,
    pub mujoco_version: String,
    /// The driver's `GL_MAX_RENDERBUFFER_SIZE` (0 = unknown).
    pub gl_max_renderbuffer: u32,
    /// Largest accepted side and pixel count (see [`crate::limits`]).
    pub max_side: u32,
    pub max_pixels: u64,
    /// Free-form notes from initialisation.
    pub notes: String,
}

/// Answer to `LoadScene`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneLoaded {
    /// The `revision` of the loaded neighbourhood.
    pub revision: u64,
    /// `false` when the revision was already loaded and nothing was rebuilt.
    pub rebuilt: bool,
    /// Parse + validate + compile + data, milliseconds.
    pub build_ms: f32,
    /// New GL context / assets, milliseconds.
    pub upload_ms: f32,
    pub n_geoms: u32,
    pub hfield_samples: u32,
    pub n_vehicles: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameTransport {
    /// `width * height * 3` bytes follow the head in the same message.
    Inline = 0,
    /// The pixels are at offset 0 of the attached shared-memory block.
    Shm = 1,
}

/// Where the worker found a vehicle after posing it: MuJoCo's own body position, exercise-wide
/// millimetres (rounded to nearest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VehicleReadback {
    pub id: String,
    pub x_mm: i64,
    pub y_mm: i64,
    pub z_mm: i64,
}

/// Everything in a `Frame` except the pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameHead {
    /// Tick of the snapshot that was rendered.
    pub tick: u64,
    /// `WorldSnapshot::digest()` of the snapshot that was rendered, computed by the worker from the
    /// parsed snapshot (independent of how the host spelled the JSON).
    pub snapshot_digest: String,
    pub vehicles: Vec<VehicleReadback>,
    pub width: u32,
    pub height: u32,
    /// Scene update: vehicle poses + forward kinematics + `mjv_updateScene`.
    pub sync_ms: f32,
    /// `mjr_render` followed by `glFinish`.
    pub render_ms: f32,
    /// `mjr_readPixels` plus the vertical flip.
    pub readback_ms: f32,
    /// Everything the worker did for this request, from "request decoded" to "about to write".
    pub handle_ms: f32,
    pub transport: FrameTransport,
    /// True when row 0 of the pixel data is the **bottom** row of the image.
    pub bottom_up: bool,
}

/// A decoded `Frame`: the head and the complete payload (head + pixels in one allocation, so a
/// 6 MiB frame is never copied).
#[derive(Debug, Clone, PartialEq)]
pub struct FrameReply {
    pub head: FrameHead,
    payload: Vec<u8>,
    pixel_offset: usize,
}

impl FrameReply {
    /// Pixel bytes of an inline frame: RGB8, tightly packed (empty for a shared-memory frame).
    pub fn pixels(&self) -> &[u8] {
        &self.payload[self.pixel_offset..]
    }

    /// Takes the pixel bytes out, dropping the head part (one memmove).
    pub fn into_pixels(mut self) -> Vec<u8> {
        self.payload.drain(..self.pixel_offset);
        self.payload
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PickKind {
    None = 0,
    Vehicle = 1,
    Entity = 2,
    /// Reserved: the scene does not tell landmarks from other entities yet.
    Landmark = 3,
    Terrain = 4,
    /// Something else that is drawn (a route piece); `id` names it.
    Other = 5,
}

impl PickKind {
    fn from_u8(v: u8) -> io::Result<Self> {
        Ok(match v {
            0 => Self::None,
            1 => Self::Vehicle,
            2 => Self::Entity,
            3 => Self::Landmark,
            4 => Self::Terrain,
            5 => Self::Other,
            other => return Err(invalid(format!("unknown pick kind {other}"))),
        })
    }
}

/// Answer to `Pick`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickReply {
    pub kind: PickKind,
    /// The vehicle / entity / route ID (empty for `None` and `Terrain`).
    pub id: String,
    /// The world point hit, exercise-wide millimetres.
    pub point_mm: Option<[i64; 3]>,
}

impl PickReply {
    pub fn none() -> Self {
        Self {
            kind: PickKind::None,
            id: String::new(),
            point_mm: None,
        }
    }
}

/// A reply from the worker.
#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    HelloOk(HelloOk),
    SceneLoaded(SceneLoaded),
    Frame(FrameReply),
    Pick(PickReply),
    /// `changed` samples changed; the whole request took `ms` (edit + height-field upload).
    TerrainUpdated {
        changed: u32,
        ms: f32,
    },
    ShmAttached,
    Bye,
    /// The request failed (`fatal = false`, the worker is fine) or the worker is about to exit
    /// (`fatal = true`; sent best-effort, the host must also cope with the pipe just closing).
    Error {
        summary: String,
        detail: String,
        remedy: String,
        fatal: bool,
    },
}

impl Response {
    /// An `Error` reply from a report.
    pub fn error(report: FaultReport, fatal: bool) -> Self {
        Response::Error {
            summary: report.summary,
            detail: report.detail,
            remedy: report.remedy,
            fatal,
        }
    }

    /// The report inside an `Error` reply.
    pub fn fault_report(&self) -> Option<FaultReport> {
        match self {
            Response::Error {
                summary,
                detail,
                remedy,
                ..
            } => Some(FaultReport {
                summary: summary.clone(),
                detail: detail.clone(),
                remedy: remedy.clone(),
            }),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------------------------

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn header(kind: u16, len: usize) -> io::Result<[u8; HEADER_LEN]> {
    let len = u32::try_from(len)
        .ok()
        .filter(|&l| l <= MAX_PAYLOAD)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("payload of {len} bytes exceeds the protocol limit"),
            )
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
pub fn write_message_split(
    w: &mut impl Write,
    kind: u16,
    head: &[u8],
    tail: &[u8],
) -> io::Result<()> {
    // Header and head go out in one write so that a small message is a single syscall.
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
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "stream ended inside a header",
                ));
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let magic = u32::from_le_bytes(h[0..4].try_into().expect("4 bytes"));
    if magic != MAGIC {
        return Err(invalid(format!(
            "protocol desync: expected magic GORW, got bytes {:02x?} ({:?})",
            &h[0..4],
            String::from_utf8_lossy(&h)
        )));
    }
    let kind = u16::from_le_bytes(h[4..6].try_into().expect("2 bytes"));
    let len = u32::from_le_bytes(h[8..12].try_into().expect("4 bytes"));
    if len > MAX_PAYLOAD {
        return Err(invalid(format!(
            "payload length {len} exceeds the limit of {MAX_PAYLOAD}"
        )));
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
    fn u8(&mut self, v: u8) {
        self.0.push(v)
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes())
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes())
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes())
    }
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes())
    }
    fn f64(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_le_bytes())
    }
    fn v3(&mut self, v: [f64; 3]) {
        v.iter().for_each(|&c| self.f64(c))
    }
    fn str(&mut self, s: &str) {
        // A string longer than u32::MAX cannot be framed anyway (MAX_PAYLOAD); `header` refuses it.
        self.u32(u32::try_from(s.len()).unwrap_or(u32::MAX));
        self.0.extend_from_slice(s.as_bytes());
    }
    fn opt_str(&mut self, s: &Option<String>) {
        match s {
            None => self.u8(0),
            Some(s) => {
                self.u8(1);
                self.str(s);
            }
        }
    }
}

struct R<'a> {
    buf: &'a [u8],
    pos: usize,
}

fn truncated() -> io::Error {
    invalid("message payload is shorter than its fields")
}

impl<'a> R<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.buf.len())
            .ok_or_else(truncated)?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }
    fn i64(&mut self) -> io::Result<i64> {
        Ok(i64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }
    fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }
    fn f64(&mut self) -> io::Result<f64> {
        Ok(f64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }
    fn v3(&mut self) -> io::Result<[f64; 3]> {
        Ok([self.f64()?, self.f64()?, self.f64()?])
    }
    fn bool(&mut self) -> io::Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(invalid(format!("invalid boolean byte {other}"))),
        }
    }
    fn str(&mut self) -> io::Result<String> {
        let n = self.u32()? as usize;
        let bytes = self.take(n)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| invalid("string field is not valid UTF-8"))
    }
    fn opt_str(&mut self) -> io::Result<Option<String>> {
        if self.bool()? {
            Ok(Some(self.str()?))
        } else {
            Ok(None)
        }
    }
    /// Fails when bytes are left over: a longer payload than the message defines is a bug.
    fn finish(&self) -> io::Result<()> {
        if self.pos == self.buf.len() {
            Ok(())
        } else {
            Err(invalid("message payload is longer than its fields"))
        }
    }
}

fn bad_kind(kind: u16) -> io::Error {
    invalid(format!("unknown message kind 0x{kind:02x}"))
}

impl Request {
    pub fn encode(&self) -> (u16, Vec<u8>) {
        let mut w = W::default();
        let kind = match self {
            Request::Hello { wire_version } => {
                w.u32(*wire_version);
                K_HELLO
            }
            Request::LoadScene { scene_json } => {
                w.str(scene_json);
                K_LOAD_SCENE
            }
            Request::Render {
                width,
                height,
                flags,
                camera,
                snapshot_json,
                selection,
            } => {
                w.u32(*width);
                w.u32(*height);
                w.u32(*flags);
                w.v3(camera.lookat);
                w.f64(camera.distance);
                w.f64(camera.azimuth);
                w.f64(camera.elevation);
                w.opt_str(selection);
                w.str(snapshot_json);
                K_RENDER
            }
            Request::Pick { norm_x, norm_y } => {
                w.f64(*norm_x);
                w.f64(*norm_y);
                K_PICK
            }
            Request::UpdateTerrain { patch_json } => {
                w.str(patch_json);
                K_UPDATE_TERRAIN
            }
            Request::AttachShm { size, name } => {
                w.u64(*size);
                w.str(name);
                K_ATTACH_SHM
            }
            Request::Shutdown => K_SHUTDOWN,
        };
        (kind, w.0)
    }

    pub fn decode(kind: u16, payload: &[u8]) -> io::Result<Self> {
        let mut r = R::new(payload);
        let request = match kind {
            K_HELLO => Request::Hello {
                wire_version: r.u32()?,
            },
            K_LOAD_SCENE => Request::LoadScene {
                scene_json: r.str()?,
            },
            K_RENDER => {
                let (width, height, flags) = (r.u32()?, r.u32()?, r.u32()?);
                let camera = Camera {
                    lookat: r.v3()?,
                    distance: r.f64()?,
                    azimuth: r.f64()?,
                    elevation: r.f64()?,
                };
                let selection = r.opt_str()?;
                let snapshot_json = r.str()?;
                Request::Render {
                    width,
                    height,
                    flags,
                    camera,
                    snapshot_json,
                    selection,
                }
            }
            K_PICK => Request::Pick {
                norm_x: r.f64()?,
                norm_y: r.f64()?,
            },
            K_UPDATE_TERRAIN => Request::UpdateTerrain {
                patch_json: r.str()?,
            },
            K_ATTACH_SHM => Request::AttachShm {
                size: r.u64()?,
                name: r.str()?,
            },
            K_SHUTDOWN => Request::Shutdown,
            other => return Err(bad_kind(other)),
        };
        r.finish()?;
        Ok(request)
    }

    /// Encodes and writes the request as one message.
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let (kind, payload) = self.encode();
        write_message(w, kind, &payload)
    }
}

impl FrameHead {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::with_capacity(
            96 + self.snapshot_digest.len() + 40 * self.vehicles.len(),
        ));
        w.u64(self.tick);
        w.str(&self.snapshot_digest);
        w.u32(u32::try_from(self.vehicles.len()).unwrap_or(u32::MAX));
        for v in &self.vehicles {
            w.str(&v.id);
            w.i64(v.x_mm);
            w.i64(v.y_mm);
            w.i64(v.z_mm);
        }
        w.u32(self.width);
        w.u32(self.height);
        w.f32(self.sync_ms);
        w.f32(self.render_ms);
        w.f32(self.readback_ms);
        w.f32(self.handle_ms);
        w.u8(self.transport as u8);
        w.u8(self.bottom_up as u8);
        w.0
    }

    fn decode(r: &mut R<'_>) -> io::Result<Self> {
        let tick = r.u64()?;
        let snapshot_digest = r.str()?;
        let n = r.u32()? as usize;
        let mut vehicles = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            vehicles.push(VehicleReadback {
                id: r.str()?,
                x_mm: r.i64()?,
                y_mm: r.i64()?,
                z_mm: r.i64()?,
            });
        }
        Ok(FrameHead {
            tick,
            snapshot_digest,
            vehicles,
            width: r.u32()?,
            height: r.u32()?,
            sync_ms: r.f32()?,
            render_ms: r.f32()?,
            readback_ms: r.f32()?,
            handle_ms: r.f32()?,
            transport: match r.u8()? {
                0 => FrameTransport::Inline,
                1 => FrameTransport::Shm,
                other => return Err(invalid(format!("unknown frame transport {other}"))),
            },
            bottom_up: r.bool()?,
        })
    }
}

impl Response {
    /// Encodes every reply except `Frame`, which the worker writes with
    /// [`write_message_split`] straight from the renderer's pixel buffer
    /// (`FrameHead::encode` + the pixels). A `Frame` passed here is encoded with its pixels.
    pub fn encode(&self) -> (u16, Vec<u8>) {
        let mut w = W::default();
        let kind = match self {
            Response::HelloOk(h) => {
                w.u32(h.wire_version);
                w.u32(h.pid);
                w.str(&h.backend);
                w.str(&h.gl_vendor);
                w.str(&h.gl_renderer);
                w.str(&h.gl_version);
                w.str(&h.gl_profile);
                w.str(&h.glsl_version);
                w.str(&h.mujoco_version);
                w.u32(h.gl_max_renderbuffer);
                w.u32(h.max_side);
                w.u64(h.max_pixels);
                w.str(&h.notes);
                K_HELLO_OK
            }
            Response::SceneLoaded(s) => {
                w.u64(s.revision);
                w.u8(s.rebuilt as u8);
                w.f32(s.build_ms);
                w.f32(s.upload_ms);
                w.u32(s.n_geoms);
                w.u32(s.hfield_samples);
                w.u32(s.n_vehicles);
                K_SCENE_LOADED
            }
            Response::Frame(f) => {
                w.0.extend_from_slice(&f.head.encode());
                w.0.extend_from_slice(f.pixels());
                K_FRAME
            }
            Response::Pick(p) => {
                w.u8(p.kind as u8);
                w.str(&p.id);
                match p.point_mm {
                    None => w.u8(0),
                    Some(pt) => {
                        w.u8(1);
                        pt.iter().for_each(|&c| w.i64(c));
                    }
                }
                K_PICK_REPLY
            }
            Response::TerrainUpdated { changed, ms } => {
                w.u32(*changed);
                w.f32(*ms);
                K_TERRAIN_UPDATED
            }
            Response::ShmAttached => K_SHM_ATTACHED,
            Response::Bye => K_BYE,
            Response::Error {
                summary,
                detail,
                remedy,
                fatal,
            } => {
                w.u8(*fatal as u8);
                w.str(summary);
                w.str(detail);
                w.str(remedy);
                K_ERROR
            }
        };
        (kind, w.0)
    }

    pub fn decode(kind: u16, payload: Vec<u8>) -> io::Result<Self> {
        if kind == K_FRAME {
            let mut r = R::new(&payload);
            let head = FrameHead::decode(&mut r)?;
            let pixel_offset = r.pos;
            let pixel_bytes = payload.len() - pixel_offset;
            match head.transport {
                FrameTransport::Inline => {
                    let want = (head.width as usize)
                        .checked_mul(head.height as usize)
                        .and_then(|p| p.checked_mul(3));
                    if want != Some(pixel_bytes) {
                        return Err(invalid(format!(
                            "frame carries {pixel_bytes} pixel bytes, expected {:?} for {} x {}",
                            want, head.width, head.height
                        )));
                    }
                }
                FrameTransport::Shm if pixel_bytes != 0 => {
                    return Err(invalid("shared-memory frame also carries inline pixels"));
                }
                FrameTransport::Shm => {}
            }
            return Ok(Response::Frame(FrameReply {
                head,
                payload,
                pixel_offset,
            }));
        }
        let mut r = R::new(&payload);
        let response = match kind {
            K_HELLO_OK => Response::HelloOk(HelloOk {
                wire_version: r.u32()?,
                pid: r.u32()?,
                backend: r.str()?,
                gl_vendor: r.str()?,
                gl_renderer: r.str()?,
                gl_version: r.str()?,
                gl_profile: r.str()?,
                glsl_version: r.str()?,
                mujoco_version: r.str()?,
                gl_max_renderbuffer: r.u32()?,
                max_side: r.u32()?,
                max_pixels: r.u64()?,
                notes: r.str()?,
            }),
            K_SCENE_LOADED => Response::SceneLoaded(SceneLoaded {
                revision: r.u64()?,
                rebuilt: r.bool()?,
                build_ms: r.f32()?,
                upload_ms: r.f32()?,
                n_geoms: r.u32()?,
                hfield_samples: r.u32()?,
                n_vehicles: r.u32()?,
            }),
            K_PICK_REPLY => {
                let kind = PickKind::from_u8(r.u8()?)?;
                let id = r.str()?;
                let point_mm = if r.bool()? {
                    Some([r.i64()?, r.i64()?, r.i64()?])
                } else {
                    None
                };
                Response::Pick(PickReply { kind, id, point_mm })
            }
            K_TERRAIN_UPDATED => Response::TerrainUpdated {
                changed: r.u32()?,
                ms: r.f32()?,
            },
            K_SHM_ATTACHED => Response::ShmAttached,
            K_BYE => Response::Bye,
            K_ERROR => {
                let fatal = r.bool()?;
                Response::Error {
                    fatal,
                    summary: r.str()?,
                    detail: r.str()?,
                    remedy: r.str()?,
                }
            }
            other => return Err(bad_kind(other)),
        };
        r.finish()?;
        Ok(response)
    }

    /// Encodes and writes any reply as one message.
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let (kind, payload) = self.encode();
        write_message(w, kind, &payload)
    }

    /// Reads and decodes one reply; `Ok(None)` is a clean end of stream.
    pub fn read(r: &mut impl Read) -> io::Result<Option<Self>> {
        match read_message(r)? {
            Some((kind, payload)) => Self::decode(kind, payload).map(Some),
            None => Ok(None),
        }
    }
}

impl Request {
    /// Reads and decodes one request; `Ok(None)` is a clean end of stream.
    pub fn read(r: &mut impl Read) -> io::Result<Option<Self>> {
        match read_message(r)? {
            Some((kind, payload)) => Self::decode(kind, &payload).map(Some),
            None => Ok(None),
        }
    }
}

/// Builds a `Frame` reply from a head and pixels (for tests and for hosts that fake a worker).
impl FrameReply {
    pub fn new(head: FrameHead, pixels: &[u8]) -> Self {
        let mut payload = head.encode();
        let pixel_offset = payload.len();
        payload.extend_from_slice(pixels);
        Self {
            head,
            payload,
            pixel_offset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAGIC;

    fn roundtrip_request(req: Request) {
        let mut buf = Vec::new();
        req.write(&mut buf).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(Request::decode(kind, &payload).unwrap(), req);
        // The convenience reader agrees.
        assert_eq!(Request::read(&mut buf.as_slice()).unwrap().unwrap(), req);
    }

    fn roundtrip_response(resp: Response) {
        let mut buf = Vec::new();
        resp.write(&mut buf).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(Response::decode(kind, payload).unwrap(), resp);
    }

    fn head(transport: FrameTransport, w: u32, h: u32) -> FrameHead {
        FrameHead {
            tick: 7,
            snapshot_digest: "ab".repeat(32),
            vehicles: vec![
                VehicleReadback {
                    id: "drone-1".into(),
                    x_mm: 41_500_000,
                    y_mm: -300,
                    z_mm: 120_000,
                },
                VehicleReadback {
                    id: "truck-2".into(),
                    x_mm: i64::MIN + 1,
                    y_mm: i64::MAX,
                    z_mm: 0,
                },
            ],
            width: w,
            height: h,
            sync_ms: 0.1,
            render_ms: 2.0,
            readback_ms: 3.0,
            handle_ms: 5.5,
            transport,
            bottom_up: false,
        }
    }

    #[test]
    fn requests_roundtrip() {
        let camera = Camera {
            lookat: [1.5, -2.25, 3.0],
            distance: 20.0,
            azimuth: 123.456,
            elevation: -30.0,
        };
        roundtrip_request(Request::Hello {
            wire_version: crate::WIRE_VERSION,
        });
        roundtrip_request(Request::LoadScene {
            scene_json: "{\"revision\":3}".into(),
        });
        roundtrip_request(Request::LoadScene {
            scene_json: String::new(),
        });
        // A real-terrain neighbourhood with its map layers is several megabytes of JSON, sent once
        // per neighbourhood; it is one ordinary message.
        let tree = "{\"x_mm\":123456789,\"y_mm\":-98765432},";
        let big = format!(
            "{{\"revision\":9,\"layers\":{{\"trees\":[{}{{\"x_mm\":0,\"y_mm\":0}}]}}}}",
            tree.repeat(150_000)
        );
        assert!(big.len() > 5_000_000);
        roundtrip_request(Request::LoadScene { scene_json: big });
        roundtrip_request(Request::Render {
            width: 1280,
            height: 800,
            flags: RENDER_FLAG_SHM | RENDER_FLAG_ALLOW_BOTTOM_UP,
            camera,
            snapshot_json: "{\"tick\":1}".into(),
            selection: Some("vehicle:drone-1".into()),
        });
        roundtrip_request(Request::Render {
            width: 1,
            height: 1,
            flags: 0,
            camera,
            snapshot_json: "\u{e9}\u{4e16}".into(),
            selection: None,
        });
        roundtrip_request(Request::Pick {
            norm_x: 0.5,
            norm_y: 0.25,
        });
        roundtrip_request(Request::UpdateTerrain {
            patch_json: "{}".into(),
        });
        roundtrip_request(Request::AttachShm {
            size: 1 << 24,
            name: "Local\\gor-view3d-1-1".into(),
        });
        roundtrip_request(Request::Shutdown);
    }

    #[test]
    fn responses_roundtrip() {
        roundtrip_response(Response::HelloOk(HelloOk {
            gl_vendor: "Intel".into(),
            pid: 42,
            wire_version: 1,
            max_pixels: crate::MAX_FRAME_PIXELS,
            ..HelloOk::default()
        }));
        roundtrip_response(Response::SceneLoaded(SceneLoaded {
            revision: u64::MAX,
            rebuilt: true,
            build_ms: 6.0,
            upload_ms: 40.5,
            n_geoms: 12,
            hfield_samples: 193 * 193,
            n_vehicles: 2,
        }));
        roundtrip_response(Response::Pick(PickReply::none()));
        roundtrip_response(Response::Pick(PickReply {
            kind: PickKind::Vehicle,
            id: "drone-1".into(),
            point_mm: Some([1, -2, 3]),
        }));
        for kind in [
            PickKind::Entity,
            PickKind::Landmark,
            PickKind::Terrain,
            PickKind::Other,
        ] {
            roundtrip_response(Response::Pick(PickReply {
                kind,
                id: String::new(),
                point_mm: None,
            }));
        }
        roundtrip_response(Response::TerrainUpdated {
            changed: 1600,
            ms: 8.5,
        });
        roundtrip_response(Response::ShmAttached);
        roundtrip_response(Response::Bye);
        roundtrip_response(Response::Error {
            summary: "The 3D worker could not start".into(),
            detail: "no OpenGL compatibility context".into(),
            remedy: "Update the graphics driver".into(),
            fatal: true,
        });
        roundtrip_response(Response::error(FaultReport::new("a", "b", "c"), false));
    }

    #[test]
    fn inline_frame_roundtrips_and_exposes_pixels() {
        let pixels = [1u8, 2, 3, 4, 5, 6];
        let h = head(FrameTransport::Inline, 2, 1);
        // The worker writes head and pixels separately; the host sees one message.
        let mut buf = Vec::new();
        write_message_split(&mut buf, K_FRAME, &h.encode(), &pixels).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        let resp = Response::decode(kind, payload).unwrap();
        let Response::Frame(frame) = &resp else {
            panic!("{resp:?}")
        };
        assert_eq!(frame.pixels(), &pixels);
        assert_eq!(frame.head, h);
        assert_eq!(frame.head.vehicles[1].y_mm, i64::MAX);
        assert_eq!(resp, Response::Frame(FrameReply::new(h, &pixels)));
        // Re-encoding through Response::write gives the same bytes.
        let mut again = Vec::new();
        resp.write(&mut again).unwrap();
        assert_eq!(again, buf);
        let Response::Frame(frame) = resp else {
            unreachable!()
        };
        assert_eq!(frame.into_pixels(), pixels);
    }

    #[test]
    fn shm_and_bottom_up_frames_roundtrip() {
        let mut h = head(FrameTransport::Shm, 640, 400);
        h.bottom_up = true;
        let frame = FrameReply::new(h.clone(), &[]);
        assert!(frame.pixels().is_empty());
        roundtrip_response(Response::Frame(frame));
    }

    #[test]
    fn frame_with_wrong_pixel_count_is_rejected() {
        let h = head(FrameTransport::Inline, 2, 2);
        let mut buf = Vec::new();
        write_message_split(&mut buf, K_FRAME, &h.encode(), &[0; 11]).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        let err = Response::decode(kind, payload).unwrap_err();
        assert!(err.to_string().contains("pixel bytes"), "{err}");

        // A shared-memory frame must not also carry pixels.
        let h = head(FrameTransport::Shm, 2, 2);
        let mut buf = Vec::new();
        write_message_split(&mut buf, K_FRAME, &h.encode(), &[0; 12]).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert!(Response::decode(kind, payload).is_err());

        // Width x height overflowing usize arithmetic is an error, not a panic.
        let mut h = head(FrameTransport::Inline, u32::MAX, u32::MAX);
        h.vehicles.clear();
        let mut buf = Vec::new();
        write_message_split(&mut buf, K_FRAME, &h.encode(), &[]).unwrap();
        let (kind, payload) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert!(Response::decode(kind, payload).is_err());
    }

    #[test]
    fn stray_bytes_are_a_desync_not_a_length() {
        let mut junk: &[u8] = b"WARNING: something printed by C code\n";
        let err = read_message(&mut junk).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("desync"), "{err}");
    }

    #[test]
    fn the_old_spike_magic_is_a_desync_too() {
        let mut spike = Vec::new();
        spike.extend_from_slice(b"G0V3");
        spike.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
        let err = read_message(&mut spike.as_slice()).unwrap_err();
        assert!(err.to_string().contains("desync"));
    }

    #[test]
    fn clean_eof_is_none() {
        let mut empty: &[u8] = &[];
        assert!(read_message(&mut empty).unwrap().is_none());
        assert!(Response::read(&mut empty).unwrap().is_none());
    }

    #[test]
    fn oversize_length_is_rejected_before_allocating() {
        let mut msg = Vec::new();
        msg.extend_from_slice(&MAGIC.to_le_bytes());
        msg.extend_from_slice(&[K_HELLO as u8, 0, 0, 0]);
        msg.extend_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
        let err = read_message(&mut msg.as_slice()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds the limit"), "{err}");

        // u32::MAX as well.
        msg[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_message(&mut msg.as_slice()).is_err());
    }

    #[test]
    fn writing_an_oversize_payload_is_refused() {
        let mut sink = Vec::new();
        let big = vec![0u8; MAX_PAYLOAD as usize + 1];
        let err = write_message(&mut sink, K_BYE, &big).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(sink.is_empty());
    }

    #[test]
    fn truncated_streams_are_errors() {
        let mut full = Vec::new();
        Request::Render {
            width: 10,
            height: 10,
            flags: 0,
            camera: Camera::default(),
            snapshot_json: "{\"tick\":1}".into(),
            selection: Some("entity:x".into()),
        }
        .write(&mut full)
        .unwrap();
        // Cut inside the header, and inside the payload, at every length.
        for cut in 1..full.len() {
            let err = read_message(&mut &full[..cut]).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof, "cut at {cut}");
        }
    }

    #[test]
    fn truncated_payloads_are_errors_for_every_message() {
        let requests = [
            Request::Hello { wire_version: 1 },
            Request::LoadScene {
                scene_json: "{\"a\":1}".into(),
            },
            Request::Render {
                width: 4,
                height: 4,
                flags: 0,
                camera: Camera::default(),
                snapshot_json: "{}".into(),
                selection: Some("vehicle:a".into()),
            },
            Request::Pick {
                norm_x: 0.1,
                norm_y: 0.2,
            },
            Request::UpdateTerrain {
                patch_json: "{}".into(),
            },
            Request::AttachShm {
                size: 5,
                name: "n".into(),
            },
        ];
        for req in requests {
            let (kind, payload) = req.encode();
            for cut in 0..payload.len() {
                assert!(
                    Request::decode(kind, &payload[..cut]).is_err(),
                    "{req:?} cut at {cut}"
                );
            }
            // Trailing garbage is an error too.
            let mut longer = payload.clone();
            longer.push(0);
            assert!(
                Request::decode(kind, &longer).is_err(),
                "{req:?} with a trailing byte"
            );
        }
        let responses = [
            Response::HelloOk(HelloOk::default()),
            Response::SceneLoaded(SceneLoaded::default()),
            Response::Pick(PickReply {
                kind: PickKind::Vehicle,
                id: "v".into(),
                point_mm: Some([1, 2, 3]),
            }),
            Response::TerrainUpdated {
                changed: 1,
                ms: 1.0,
            },
            Response::Error {
                summary: "s".into(),
                detail: "d".into(),
                remedy: "r".into(),
                fatal: false,
            },
        ];
        for resp in responses {
            let (kind, payload) = resp.encode();
            for cut in 0..payload.len() {
                assert!(
                    Response::decode(kind, payload[..cut].to_vec()).is_err(),
                    "{resp:?} cut at {cut}"
                );
            }
        }
        // A frame head cut anywhere is an error as well.
        let (kind, payload) =
            Response::Frame(FrameReply::new(head(FrameTransport::Shm, 2, 2), &[])).encode();
        for cut in 0..payload.len() {
            assert!(
                Response::decode(kind, payload[..cut].to_vec()).is_err(),
                "frame head cut at {cut}"
            );
        }
    }

    #[test]
    fn lying_string_length_is_an_error() {
        // LoadScene whose string claims 1000 bytes but carries 3.
        let mut payload = Vec::new();
        payload.extend_from_slice(&1000u32.to_le_bytes());
        payload.extend_from_slice(b"abc");
        assert!(Request::decode(K_LOAD_SCENE, &payload).is_err());
        // A u32::MAX length must not overflow the cursor arithmetic.
        let payload = u32::MAX.to_le_bytes();
        assert!(Request::decode(K_LOAD_SCENE, &payload).is_err());
    }

    #[test]
    fn invalid_utf8_and_bad_enums_are_errors() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&2u32.to_le_bytes());
        payload.extend_from_slice(&[0xff, 0xfe]);
        assert!(Request::decode(K_LOAD_SCENE, &payload).is_err());
        // Pick kind 9 does not exist.
        let payload = [9u8, 0, 0, 0, 0, 0, 0];
        assert!(Response::decode(K_PICK_REPLY, payload.to_vec()).is_err());
        // Booleans are 0 or 1.
        let mut e = Response::Error {
            summary: String::new(),
            detail: String::new(),
            remedy: String::new(),
            fatal: true,
        }
        .encode()
        .1;
        e[0] = 2;
        assert!(Response::decode(K_ERROR, e).is_err());
    }

    #[test]
    fn unknown_kinds_are_errors_in_both_directions() {
        assert!(Request::decode(0x7f, &[]).is_err());
        assert!(Response::decode(0x7f, Vec::new()).is_err());
        // A reply kind is not a request and vice versa.
        assert!(Request::decode(K_HELLO_OK, &[]).is_err());
        assert!(Response::decode(K_HELLO, Vec::new()).is_err());
    }

    #[test]
    fn several_messages_in_one_stream_are_read_in_order() {
        let mut buf = Vec::new();
        Request::Hello { wire_version: 1 }.write(&mut buf).unwrap();
        Request::Pick {
            norm_x: 0.0,
            norm_y: 1.0,
        }
        .write(&mut buf)
        .unwrap();
        Request::Shutdown.write(&mut buf).unwrap();
        let mut r = buf.as_slice();
        assert!(matches!(
            Request::read(&mut r).unwrap(),
            Some(Request::Hello { .. })
        ));
        assert!(matches!(
            Request::read(&mut r).unwrap(),
            Some(Request::Pick { .. })
        ));
        assert_eq!(Request::read(&mut r).unwrap(), Some(Request::Shutdown));
        assert_eq!(Request::read(&mut r).unwrap(), None);
    }
}
