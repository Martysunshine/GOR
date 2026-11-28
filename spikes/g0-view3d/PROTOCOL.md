# G0 view3d: host <-> worker protocol

Status: spike. Version `PROTOCOL_VERSION = 1`. Source of truth: `g0-proto/src/wire.rs`.

The host (eframe window, no MuJoCo linked) spawns `g0-worker(.exe)` with three pipes and talks to it
strictly request / reply: one request in flight, one reply per request, no unsolicited messages.
The worker owns MuJoCo, the scene, a hidden OpenGL compatibility context and (optionally) a shared
memory block it maps for frames.

```text
host (g0-host)                              worker (g0-worker)
  egui UI thread  <- Mutex<Shared> ->  "worker-link" thread --stdin--> reader thread -> main thread (MuJoCo + GL)
                                         + stderr reader thread  <--stdout-- (protocol only)
                                         + watchdog thread
```

* **stdout carries protocol messages and nothing else.** Anything else printed there is detected
  because every message starts with the magic `G0V3` (a stray byte sequence becomes
  "protocol desync", never a bogus length). The worker writes to stdout through the raw handle
  (no `Stdout` line buffering); diagnostics go to **stderr**, which the host mirrors and keeps the
  last 40 lines of for the failure message.
* **stdin closing = shut down.** The worker reads stdin on its own thread, so even a worker that is
  busy or hung inside MuJoCo exits with code 0 when the host dies (pipes are closed by the OS when
  the host process ends, however it ends).
* The host sets `SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX)`
  before spawning, children inherit it: a missing DLL is an exit code (`0xC0000135`), not a modal
  dialog that keeps the process alive. The worker is spawned with `CREATE_NO_WINDOW`.

## Framing

Little endian everywhere.

```text
message := magic:u32 "G0V3" | kind:u16 | reserved:u16 = 0 | len:u32 | payload[len]      (12-byte header)
string  := len:u16 | utf8[len]
v3      := f64 x 3
```

`len <= 64 MiB` (`MAX_PAYLOAD`; a 4K RGB frame is 24 MiB). A clean EOF before the first header byte
is "stream closed"; EOF anywhere else is an error.

## Requests (host -> worker)

| kind | name | payload | reply |
|---|---|---|---|
| 0x01 | `Hello` | - | `HelloAck` |
| 0x02 | `Render` | `width:u32 height:u32 flags:u32 lookat:v3 distance:f64 azimuth:f64 elevation:f64 drone_pos:v3 tick:u64` | `Frame` |
| 0x03 | `Pick` | `norm_x:f64 norm_y:f64` (0..1 from the image's **top-left**) | `PickResult` |
| 0x04 | `EditHfield` | `row0 col0 rows cols:u32 delta_m:f32` | `EditAck` |
| 0x05 | `RebuildScene` | `samples:u32` | `RebuildAck` |
| 0x06 | `DepthTopDown` | `grid:u32 eye_height:f64 near_m:f64` (near_m > 0 overrides the near clip plane for the pass, raw backend only) | `DepthResult` |
| 0x07 | `Quit` | - | `Bye`, then exit 0 |
| 0x08 | `ProbeHeights` | `n:u32` then `n x (x:f64 y:f64)` | `Heights` |
| 0x09 | `AttachShm` | `size:u64 name:string` | `ShmAttached` |
| 0x0A | `Debug` | `op:u32` (fault-injection experiments, spike only) | `DebugResult` |

`Render.flags`: bit 0 = write pixels to the attached shared-memory block instead of the pipe;
bit 1 = the worker may leave the rows bottom-up (OpenGL order) and says so in the reply
(`raw` backend only). `drone_pos` is the target of the mocap body `drone` (x east, y north, z up,
metres, f64); the worker writes it, runs forward kinematics and reports the body position it read
back. `Pick` uses the camera and size of the **last `Render`**.

## Replies (worker -> host)

| kind | name | payload |
|---|---|---|
| 0x81 | `HelloAck` | `protocol_version:u32 pid:u32 backend gl_vendor gl_renderer gl_version gl_profile glsl_version mujoco_version:string hfield_samples off_width off_height off_samples:u32 scene_compile_ms renderer_init_ms:f32 notes:string` |
| 0x82 | `Frame` | 60-byte head, then `width*height*3` RGB bytes **unless** `transport = shm` |
| 0x83 | `PickResult` | `hit:u8` (0 = nothing) then `body_id:i32 geom_id:i32 body geom:string point:v3` |
| 0x84 | `EditAck` | `edit_ms:f32 upload_ms:f32` |
| 0x85 | `RebuildAck` | `samples:u32 compile_ms fill_ms data_ms upload_ms:f32` |
| 0x86 | `DepthResult` | `render_ms:f32 eye:v3 grid:u32` then `grid*grid x (x y z : f32)` world-space surface points (NaN = sky) |
| 0x87 | `Bye` | - |
| 0x88 | `Heights` | `n:u32` then `n x (x:f64 y:f64 ray_z:f64 ray_geom:string hfield_z:f64)` |
| 0x89 | `ShmAttached` | - |
| 0x8A | `DebugResult` | `text:string` |
| 0xEE | `Error` | `fatal:u8 message:string` |

`Error{fatal:false}`: the request failed, the worker is fine. `Error{fatal:true}`: the worker is
about to exit (MuJoCo error handler, panic hook, init failure); it is sent best-effort, the host
must also cope with the pipe simply closing.

`Frame` head (`FRAME_HEAD_LEN = 60`): `tick:u64 drone_xpos:v3 sync_ms render_ms readback_ms handle_ms:f32
width:u32 height:u32 transport:u8 (0 inline, 1 shm) bottom_up:u8 pad:u16`. `render_ms < 0` means
"not separable" (the wrapper's `MjRenderer::render()` does render + read-back + flip in one call).
`handle_ms` is the worker's own time for the whole request, so `round_trip - handle_ms` is the
transfer cost.

## Conversation

1. Host spawns the worker, sends `Hello`; worker answers once its GL context and scene exist
   (or `Error{fatal:true}` followed by exit code 3 when initialisation fails).
2. Host creates a named, pagefile-backed shared-memory block (`Local\gor-g0-<pid>-<n>`, large
   enough for a 4K frame), sends `AttachShm`. Always attached; per frame the host picks pipe or shm.
3. Loop: `Render` -> `Frame`; `Pick`, `EditHfield`, `RebuildScene`, ... as needed.
4. `Quit` -> `Bye` -> exit 0. Closing the worker's stdin does the same without the courtesy.

Timeouts (host side, spike values): `Hello` 90 s (the first start of a fresh exe sat in an antivirus
scan for 26 s once), `Render`/`Pick`/`AttachShm` 3 s, everything else 30 s. A watchdog thread kills the
worker when a deadline passes, which unblocks the blocking pipe read. No retry inside a session: any
failure ends the session, the UI shows "3D unavailable: <reason>" and a Retry button.

## Shared memory frame path

The block is only ever written by the worker between receiving `Render` and sending `Frame`, and
only ever read by the host between receiving `Frame` and sending the next request: no locks. The
pixel layout is RGB8, tightly packed, top row first, unless `bottom_up = 1`, in which case row 0 is
the bottom row (host samples the texture with flipped V).

## Coordinate conventions

* World: x east, y north, z up, metres.
* Camera: MuJoCo free camera. `azimuth` degrees counter-clockwise from +x seen from above,
  `elevation` degrees (negative = looking down), `distance` metres from `lookat`. `azimuth = 90`,
  `elevation = -90` is a north-up map view.
* Image coordinates on the wire (`Pick`) are normalised and measured from the **top-left**, the
  egui convention. The worker converts to MuJoCo's bottom-left (`rely = 1 - norm_y`) for `mjv_select`.
* Pixels in a `Frame` are top row first (the worker flips OpenGL's bottom-up read-back, or reports
  `bottom_up`).
* Height field: `hfield_data[row * ncol + col]`, **row 0 = south edge** (y = -half), col 0 = west
  edge, normalised `f32` in 0..1; world z = `geom_pos.z + value * size.z`. The spike fixes the
  range once (`z in [-100, 300] m`) so edits never renormalise.
