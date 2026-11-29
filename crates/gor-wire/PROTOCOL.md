# gor-wire: app <-> 3D worker protocol

`WIRE_VERSION = 1`. Source of truth: `src/wire.rs`. Promoted from the G0 spike
(`spikes/g0-view3d/PROTOCOL.md`), which proved the design on the target laptop.

The host (the desktop app, no MuJoCo linked) spawns `gor-view3d(.exe)` with three pipes and talks
to it strictly request / reply: **one request in flight, one reply per request, no unsolicited
messages** (the one exception is a best-effort fatal `Error` just before the worker exits).
The worker owns MuJoCo, the scene, a hidden OpenGL compatibility context and, optionally, a
shared-memory block it maps for frames.

```text
host                                      worker (gor-view3d)
  UI thread <-> link thread  --stdin-->   stdin reader thread -> main thread (MuJoCo + GL)
                + stderr reader  <--stdout-- (protocol messages only)
                + watchdog
```

* **stdout carries protocol messages and nothing else.** Every message starts with the magic
  `GORW`, so a stray byte sequence is a "protocol desync" error, never a bogus length. The worker
  writes through the raw handle (no `Stdout` line buffering); diagnostics go to **stderr**, which
  the host keeps the last ~40 lines of for the failure message.
* **stdin closing = shut down.** The worker reads stdin on its own thread, so even a worker that is
  busy or hung inside MuJoCo exits with code 0 when the host goes away (the OS closes the pipes
  however the host ends). `Shutdown` is the courtesy version: reply `Bye`, exit 0.
* The host should set `SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX |
  SEM_NOOPENFILEERRORBOX)` before spawning (children inherit it): a missing `mujoco.dll` is exit
  code `0xC0000135`, not a modal dialog that keeps the process alive. Spawn with
  `CREATE_NO_WINDOW`. The worker creates a hidden window but never shows one.
* The worker never writes `MUJOCO_LOG.TXT`: it installs MuJoCo's message hook first thing and moves
  to the temp directory.

## Framing

Little endian everywhere.

```text
message := magic:u32 "GORW" | kind:u16 | reserved:u16 = 0 | len:u32 | payload[len]   (12-byte header)
string  := len:u32 | utf8[len]        (invalid UTF-8 is a decode error)
option  := present:u8 (0|1) | value   (only when present = 1)
bool    := u8 (0|1)                   (anything else is a decode error)
v3      := f64 x 3
```

`len <= MAX_PAYLOAD = 256 MiB` (an 8192 x 8192 RGB frame is 192 MiB). A clean EOF before the first
header byte is "stream closed"; EOF anywhere else is an error. A payload longer than its message
defines is a decode error as well, so version skew is caught instead of silently ignored.

## Requests (host -> worker)

| kind | name | payload | reply |
|---|---|---|---|
| 0x01 | `Hello` | `wire_version:u32` | `HelloOk` (or fatal `Error` on a version mismatch, exit 4) |
| 0x02 | `LoadScene` | `scene_json:string` | `SceneLoaded` |
| 0x03 | `Render` | `width:u32 height:u32 flags:u32 lookat:v3 distance:f64 azimuth:f64 elevation:f64 selection:option<string> snapshot_json:string` | `Frame` |
| 0x04 | `Pick` | `norm_x:f64 norm_y:f64` | `PickReply` |
| 0x05 | `UpdateTerrain` | `patch_json:string` | `TerrainUpdated` |
| 0x06 | `AttachShm` | `size:u64 name:string` | `ShmAttached` |
| 0x07 | `Shutdown` | - | `Bye`, then exit 0 |

* `scene_json` is a serialized `gor_core::scene3d::SceneNeighbourhood`. The worker rebuilds the
  MuJoCo scene (and its GL context) **only when `revision` differs** from the one it has loaded; the
  same revision again answers `SceneLoaded{rebuilt: false}`. A scene that fails to build is
  refused with a non-fatal `Error` and the previous scene keeps working.
  The object may also carry a **`layers`** member: a `gor_core::layers::MapLayers` with the map
  layers of a real-terrain pack around the neighbourhood (every area and line whose bounding box
  comes within 100 m of the patch, whole; the mapped trees on the patch). The worker paints them
  into the terrain texture (about 1.5 m per texel, at most 2048 x 2048) and adds trees (visual
  geoms in group 3: no contact, no ray hits), once per revision. Without the member (packs without
  `layers.json`, such as Ridge Road) the scene is exactly what it was before layers existed. The
  per-frame messages are unchanged: layers travel only with `LoadScene`.
  Two more optional members: **`imagery`** (`{bounds, width_px, height_px, rgb}`: the pixels of the
  pack's satellite photograph that cover the patch, RGB8 north row first, the
  `gor_physics::SceneImagery` form) and **`ground`** (`{satellite, roads_over_photo}`, sent with a
  photograph only). With `satellite` the terrain texture is the photograph (roads, rail and
  waterways painted at 45 % over it with `roads_over_photo`), otherwise the land-cover painting.
  The host sends a new revision when the user switches the ground.
* `snapshot_json` is a serialized `gor_core::snapshot::WorldSnapshot`. The worker poses each
  vehicle of the snapshot that has a body in the scene (kinematic: **nothing is stepped**) and
  reads MuJoCo's own body position back. Vehicles the scene has no body for are skipped.
* `selection` is a `gor_core::snapshot::Selection::key()` string (`vehicle:<id>`, `entity:<id>`).
  Vehicles and entities are highlighted in the frame; other kinds and unparseable text are ignored.
* `patch_json` is a serialized `gor_core::terrain::HeightPatch`: whole grid or any block inside it,
  same lattice. The height field is re-uploaded in place (no rebuild; ~2 ms at 33 x 33 samples,
  6-9 ms at 193 x 193 in the spike, whole-field upload only).
* `Render.flags`: bit 0 (`RENDER_FLAG_SHM`) = write pixels to the attached shared-memory block
  instead of the pipe; bit 1 (`RENDER_FLAG_ALLOW_BOTTOM_UP`) = with shared memory the worker may
  leave the rows bottom-up (OpenGL order, no flip, no copy) and says so in the reply.
* `Pick` uses the camera, size and poses of the **last `Render`**.

## Replies (worker -> host)

| kind | name | payload |
|---|---|---|
| 0x81 | `HelloOk` | `wire_version:u32 pid:u32 backend gl_vendor gl_renderer gl_version gl_profile glsl_version mujoco_version:string gl_max_renderbuffer:u32 max_side:u32 max_pixels:u64 notes:string` |
| 0x82 | `SceneLoaded` | `revision:u64 rebuilt:bool build_ms:f32 upload_ms:f32 n_geoms:u32 hfield_samples:u32 n_vehicles:u32` |
| 0x83 | `Frame` | frame head (below), then `width*height*3` RGB bytes **unless** `transport = shm` |
| 0x84 | `PickReply` | `kind:u8 id:string point:option<i64 x 3>` |
| 0x85 | `TerrainUpdated` | `changed:u32 ms:f32` |
| 0x86 | `ShmAttached` | - |
| 0x87 | `Bye` | - |
| 0xEE | `Error` | `fatal:bool summary:string detail:string remedy:string` |

`Frame` head: `tick:u64 snapshot_digest:string n:u32 n x (id:string x_mm:i64 y_mm:i64 z_mm:i64)
width:u32 height:u32 sync_ms render_ms readback_ms handle_ms:f32 transport:u8 (0 inline, 1 shm)
bottom_up:bool`. `handle_ms` is the worker's own time for the whole request, so
`round_trip - handle_ms` is the transfer cost.

* **Digest.** `snapshot_digest` is `WorldSnapshot::digest()` (SHA-256 of the canonical JSON) of the
  snapshot the worker parsed. It is computed in the worker from the parsed value, so it does not
  depend on how the host spelled the JSON; the host compares it with its own
  `WorldSnapshot::digest()` of the snapshot it sent. (Chosen over "host sends the digest, worker
  echoes it" because the worker already has to parse the snapshot, so the check proves the worker
  read the same state rather than merely repeating a string.)
* **Read-back.** `vehicles` are in snapshot order, exercise-wide millimetres, rounded to nearest,
  from MuJoCo's own `xpos` of each vehicle body after forward kinematics. For poses within the
  scene's single-precision-safe neighbourhood they equal the snapshot positions exactly; the UI
  shows `3D view: x ... y ... z ... (delta 0 mm)`.
* `PickKind`: 0 none (sky / nothing), 1 vehicle, 2 entity, 3 landmark (reserved, not produced yet),
  4 terrain, 5 other (a drawn route piece; `id` is the route id). `point` is exercise-wide mm.
* `Error{fatal: false}`: the request failed, the worker is fine. `Error{fatal: true}`: the worker is
  about to exit (MuJoCo error handler, panic, init failure, version mismatch, desync); it is sent
  best-effort and the host must also cope with the pipe simply closing. `summary` is one plain
  sentence for the user ("The 3D worker could not start"), `detail` the raw text, `remedy` what to
  do ("Reinstall, or keep using the 2D view"). `FaultReport` in this crate carries the triple and
  maps exit codes (`FaultReport::from_exit`) for the cases where the worker could not speak.

## Conversation

1. Host spawns the worker and sends `Hello`; the worker answers once its GL context exists
   (`HelloOk`), or answers with a fatal `Error` and exits with code 3 when initialisation fails
   (no usable OpenGL compatibility context, no window system, ...).
2. Host sends `LoadScene`, optionally creates a named pagefile-backed block
   (`Local\gor-view3d-<pid>-<n>`, large enough for the biggest frame) and sends `AttachShm`.
3. Loop: `Render` -> `Frame`; `Pick`, `UpdateTerrain`, `LoadScene` (new revision) as needed.
   The frame size may change on every `Render`: the worker uses a per-request viewport on a
   grow-only offscreen buffer, so a panel resize costs about 50-150 ms the first time the panel
   gets larger than ever before and nothing otherwise; no restart.
4. `Shutdown` -> `Bye` -> exit 0, or close the worker's stdin.

Worker exit codes (`gor_wire::fault`): 0 clean, 1 MuJoCo error (its handler ends the process),
3 initialisation failed, 4 protocol error, 5 stdout failed, 101 panic. Windows `0xC0000409` is an
`abort()`, `0xC0000135` a missing DLL.

Timeouts are the host's business (spike values): `Hello` 90 s (the first start of a fresh exe once
sat in an antivirus scan for 26 s), `Render`/`Pick`/`AttachShm` 3 s, everything else 30 s. A
watchdog kills the worker when a deadline passes, which unblocks the blocking pipe read. No retry
inside a session: any failure ends it, the UI shows "3D unavailable: <summary>" and a Retry button
(a fresh worker starts in ~170-400 ms).

## Limits (`gor_wire::limits`)

The worker refuses, with a non-fatal `Error` and **before it touches MuJoCo** (which `exit(1)`s on
an oversized offscreen buffer): a zero side, a side above 16384, more than 8192 x 8192 pixels in
total, and a side above the driver's `GL_MAX_RENDERBUFFER_SIZE` (reported in `HelloOk`). The host
can run `validate_frame_size` itself before sending.

## Shared-memory frame path

The block is only ever written by the worker between receiving `Render` and sending `Frame`, and
only ever read by the host between receiving `Frame` and sending the next request: no locks. The
pixel layout is RGB8, tightly packed, top row first, unless `bottom_up = 1`, in which case row 0 is
the bottom row (the host samples the texture with flipped V). A block smaller than the frame is
refused with an `Error`. Windows only (`CreateFileMappingW`, pagefile backed, so frame data never
reaches the disk's dirty-page writer).

## Conventions

* World: x east, y north, z up. On the wire everything is **exercise-wide**: the camera is in
  metres (`gor_core::scene3d::OrbitCamera`), positions and picked points in millimetres. The
  scene is rebased to its own origin (MuJoCo renders in single precision); the worker subtracts
  the scene origin from the camera and adds it back to read-backs and picked points.
* Camera: MuJoCo free camera. `azimuth` degrees counter-clockwise from +x (east) seen from above,
  `elevation` degrees (negative = looking down), `distance` metres from `lookat`. `azimuth = 90`,
  `elevation = -90` is a north-up map view. Vertical field of view is 45 degrees
  (`FOVY_DEG`; `gor-physics` writes `fovy="45"`), so the host can project world points itself
  (`Camera::project`).
* **Frame sizes are in pixels** (= panel points x `pixels_per_point`). Pick coordinates are
  normalised `0..1` from the **top-left** of the image (the egui convention); the worker sends
  `1 - norm_y` to `mjv_select`, which measures from the bottom. Pixels are top row first (the
  worker flips OpenGL's bottom-up read-back, or reports `bottom_up` when allowed).
* Height field (inside the scene): `row 0 = south edge`, `col 0 = west edge`, normalised `f32`
  against the pack-wide fixed height range, so edits never renormalise.

## Test hooks

`GOR_3D_FAULT` (worker environment) injects failures so the app's recovery path can be exercised:
`abort` (answers `Hello`, then `abort()`), `timeout` (answers `Hello`, then never answers; stdin
close still ends it), `bad-gl` (initialisation fails: fatal `Error`, exit 3), `abort-late` /
`timeout-late` (the same after the 40th `Render`). Not for production use.
`gor-view3d --self-test` renders one frame of a built-in scene and prints `SELF-TEST OK` (exit 0)
or `SELF-TEST FAILED: <summary>` (exit 3).
