//! `g0-worker`: owns MuJoCo and a hidden OpenGL context, answers `g0-proto` requests on
//! stdin/stdout. Diagnostics go to stderr only; stdout carries nothing but protocol messages.
//!
//! Environment:
//! * `GOR_3D_BACKEND`  `wrapper` (default, `MjRenderer`) or `raw` (own context + `MjrContext`).
//! * `GOR_3D_SIZE`     `WxH` the wrapper backend is built for (default `1280x800`).
//! * `GOR_3D_MSAA`     offscreen multisamples (default 4). `GOR_3D_SHADOWS=1` enables sun shadows.
//! * `GOR_3D_FAULT`    `abort` | `timeout` | `bad-gl` (right after start) or `abort-late` | `timeout-late`
//!   (mid-session, after 40 frames) fault injection.
//! * `GOR_3D_NO_LOGHOOK=1` leaves MuJoCo's default message handler in place (experiment).

use std::fs::File;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use g0_proto::shm::Shm;
use g0_proto::wire::{self, FRAME_HEAD_LEN, RENDER_FLAG_ALLOW_BOTTOM_UP, RENDER_FLAG_SHM};
use g0_proto::{
    Camera, DebugOp, DepthSample, FrameHead, FrameTransport, HeightProbe, Hello, PickHit, Request, Response,
};
use g0_worker::backend::{Backend, RawBackend, WrapperBackend};
use g0_worker::scene::{self, Data, SceneIds, SceneParams, ms};
use g0_worker::sys;
use mujoco_rs::prelude::*;

/// The process's real stdout as an unbuffered file. Rust's `Stdout` is line-buffered and scans
/// every write for `\n`, which is wrong for 6 MiB of pixels; the raw handle has neither problem.
static OUT: OnceLock<Mutex<ManuallyDrop<File>>> = OnceLock::new();

fn raw_stdio() -> (File, File) {
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        // SAFETY: the handles are the process's standard handles and stay open for its lifetime;
        // the Files are never dropped (ManuallyDrop / leaked into the reader thread).
        unsafe {
            (
                File::from_raw_handle(std::io::stdin().as_raw_handle()),
                File::from_raw_handle(std::io::stdout().as_raw_handle()),
            )
        }
    }
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        // SAFETY: fds 0 and 1 are open for the life of the process.
        unsafe { (File::from_raw_fd(0), File::from_raw_fd(1)) }
    }
}

fn send(resp: &Response) -> std::io::Result<()> {
    let mut out = OUT.get().expect("stdout initialised").lock().unwrap_or_else(|p| p.into_inner());
    resp.write(&mut **out)
}

/// Best-effort last words for the host: used from the MuJoCo error handler and the panic hook,
/// both of which run on the main thread between protocol writes.
fn send_fatal(message: &str) {
    if let Some(out) = OUT.get()
        && let Ok(mut out) = out.try_lock()
    {
        let _ = Response::Error { fatal: true, message: message.to_owned() }.write(&mut **out);
    }
}

fn mujoco_log_handler(message: &MjLogMessage) {
    let level = message.level();
    let text = format!(
        "{}{}{}",
        message.func().map(|f| format!("{f}: ")).unwrap_or_default(),
        message.subject(),
        message.body().map(|b| format!(" | {b}")).unwrap_or_default()
    );
    eprintln!("[mujoco {level:?}] {text}");
    if level == MjtLogLevel::mjLOG_ERROR {
        // mujoco-rs exits the process with code 1 as soon as this handler returns.
        send_fatal(&format!("MuJoCo error (worker exits): {text}"));
    }
}

struct Worker {
    params: SceneParams,
    data: Data,
    ids: SceneIds,
    backend: Box<dyn Backend>,
    shm: Option<Shm>,
    last_camera: Option<Camera>,
    hello: Hello,
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

fn init() -> Result<Worker, String> {
    let backend_kind = std::env::var("GOR_3D_BACKEND").unwrap_or_else(|_| "wrapper".into());
    let size = std::env::var("GOR_3D_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1280u32, 800u32));
    let mut params = SceneParams {
        msaa: std::env::var("GOR_3D_MSAA").ok().and_then(|v| v.parse().ok()).unwrap_or(4),
        shadows: env_flag("GOR_3D_SHADOWS"),
        ..SceneParams::default()
    };
    if backend_kind == "wrapper" {
        // MjRenderer renders exactly its construction size, which must fit the offscreen buffer.
        (params.off_width, params.off_height) = size;
    }

    let (data, ids, timings) = scene::build(&params)?;
    let t = Instant::now();
    let backend: Box<dyn Backend> = match backend_kind.as_str() {
        "wrapper" => Box::new(WrapperBackend::new(&data, size)?),
        "raw" => Box::new(RawBackend::new(&data)?),
        other => return Err(format!("unknown GOR_3D_BACKEND '{other}' (use 'wrapper' or 'raw')")),
    };
    let renderer_init_ms = ms(t);

    let model = data.model();
    let hello = Hello {
        protocol_version: g0_proto::PROTOCOL_VERSION,
        pid: std::process::id(),
        backend: backend.name().to_owned(),
        gl_vendor: sys::gl_string(sys::GL_VENDOR),
        gl_renderer: sys::gl_string(sys::GL_RENDERER),
        gl_version: sys::gl_string(sys::GL_VERSION),
        gl_profile: sys::gl_profile_string(),
        glsl_version: sys::gl_string(sys::GL_SHADING_LANGUAGE_VERSION),
        mujoco_version: mujoco_rs::mujoco_version().to_owned(),
        hfield_samples: params.samples,
        off_width: backend.off_size().0,
        off_height: backend.off_size().1,
        off_samples: model.vis().quality.offsamples as u32,
        scene_compile_ms: timings.compile_ms + timings.fill_ms + timings.data_ms,
        renderer_init_ms,
        notes: format!(
            "znear={:.3}m zfar={:.0}m; GL_MAX_RENDERBUFFER_SIZE={:?} GL_MAX_SAMPLES={:?} GL_MAX_TEXTURE_SIZE={:?}; \
             ngeom={} nhfielddata={}; windows: {}",
            model.vis().map.znear as f64 * model.stat().extent,
            model.vis().map.zfar as f64 * model.stat().extent,
            sys::gl_integer(sys::GL_MAX_RENDERBUFFER_SIZE),
            sys::gl_integer(sys::GL_MAX_SAMPLES),
            sys::gl_integer(sys::GL_MAX_TEXTURE_SIZE),
            model.ffi().ngeom,
            model.nhfielddata(),
            sys::describe_own_windows(),
        ),
    };
    Ok(Worker { params, data, ids, backend, shm: None, last_camera: None, hello })
}

enum Flow {
    Continue,
    Quit,
}

impl Worker {
    fn handle(&mut self, request: Request) -> std::io::Result<Flow> {
        let t0 = Instant::now();
        let reply = match request {
            Request::Hello => Response::Hello(self.hello.clone()),
            Request::Render { width, height, flags, camera, drone_pos, tick } => {
                match self.render(t0, width, height, flags, camera, drone_pos, tick) {
                    Ok(done) => return done.map(|()| Flow::Continue),
                    Err(message) => Response::Error { fatal: false, message },
                }
            }
            Request::Pick { norm_x, norm_y } => match self.backend.pick(&mut self.data, norm_x, norm_y) {
                Ok(sel) => Response::Pick(self.describe_pick(&sel)),
                Err(message) => Response::Error { fatal: false, message },
            },
            Request::EditHfield { row0, col0, rows, cols, delta_m } => {
                let t = Instant::now();
                let clamped =
                    scene::edit_patch(&mut self.data, row0 as usize, col0 as usize, rows as usize, cols as usize, delta_m);
                let edit_ms = ms(t);
                if clamped > 0 {
                    eprintln!("edit: {clamped} samples hit the fixed normalisation range");
                }
                let t = Instant::now();
                match self.backend.upload_hfield(&self.data) {
                    Ok(()) => {
                        // Charge the GPU work of the upload to the upload, not to the next frame.
                        sys::gl_finish();
                        Response::EditAck { edit_ms, upload_ms: ms(t) }
                    }
                    Err(message) => Response::Error { fatal: false, message },
                }
            }
            Request::RebuildScene { samples } => match self.rebuild(SceneParams { samples, ..self.params }) {
                Ok(ack) => ack,
                Err(message) => Response::Error { fatal: false, message },
            },
            Request::DepthTopDown { grid, eye_height, near_m } => match self.depth_top_down(grid, eye_height, near_m) {
                Ok(depth) => depth,
                Err(message) => Response::Error { fatal: false, message },
            },
            Request::Quit => {
                send(&Response::Bye)?;
                return Ok(Flow::Quit);
            }
            Request::ProbeHeights { points } => Response::Heights(
                points
                    .iter()
                    .map(|&[x, y]| {
                        let (ray_z, ray_geom) = scene::ray_height(&mut self.data, x, y);
                        HeightProbe { x, y, ray_z, ray_geom, hfield_z: scene::hfield_height(&self.data, &self.ids, x, y) }
                    })
                    .collect(),
            ),
            Request::AttachShm { size, name } => match Shm::open(&name, size as usize) {
                Ok(shm) => {
                    self.shm = Some(shm);
                    Response::ShmAttached
                }
                Err(e) => Response::Error { fatal: false, message: format!("open shared memory '{name}': {e}") },
            },
            Request::Debug { op } => Response::DebugResult(self.debug(op)),
        };
        send(&reply)?;
        Ok(Flow::Continue)
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        t0: Instant,
        width: u32,
        height: u32,
        flags: u32,
        camera: Camera,
        drone_pos: [f64; 3],
        tick: u64,
    ) -> Result<std::io::Result<()>, String> {
        let t = Instant::now();
        let drone_xpos = scene::set_drone(&mut self.data, &self.ids, drone_pos);
        let kinematics_ms = ms(t);

        let use_shm = flags & RENDER_FLAG_SHM != 0;
        let target = match (use_shm, self.shm.as_mut()) {
            (true, Some(shm)) => Some(shm.as_mut_slice()),
            (true, None) => return Err("Render asked for shared memory but no block is attached".into()),
            (false, _) => None,
        };
        let out = self.backend.render(
            &mut self.data,
            &camera,
            (width, height),
            target,
            flags & RENDER_FLAG_ALLOW_BOTTOM_UP != 0,
        )?;
        self.last_camera = Some(camera);

        let head = FrameHead {
            tick,
            drone_xpos,
            sync_ms: kinematics_ms + out.sync_ms,
            render_ms: out.render_ms,
            readback_ms: out.readback_ms,
            handle_ms: ms(t0),
            width,
            height,
            transport: if out.in_target { FrameTransport::Shm } else { FrameTransport::Inline },
            bottom_up: out.bottom_up,
        };
        let head_bytes: [u8; FRAME_HEAD_LEN] = head.encode();
        let pixels: &[u8] = if out.in_target { &[] } else { self.backend.rgb() };
        let mut stdout = OUT.get().expect("stdout initialised").lock().unwrap_or_else(|p| p.into_inner());
        Ok(wire::write_message_split(&mut **stdout, wire::K_FRAME, &head_bytes, pixels))
    }

    fn describe_pick(&self, sel: &SceneSelection) -> Option<PickHit> {
        let model = self.data.model();
        let name = |kind, id: Option<usize>| {
            id.and_then(|id| model.id_to_name(kind, id)).unwrap_or("").to_owned()
        };
        // mjv_select reports body -1 when the ray leaves the scene; body 0 is the world.
        sel.body_id.map(|body_id| PickHit {
            body_id: body_id as i32,
            geom_id: sel.geom_id.map_or(-1, |g| g as i32),
            body: name(MjtObjBase::mjOBJ_BODY, sel.body_id),
            geom: name(MjtObjBase::mjOBJ_GEOM, sel.geom_id),
            point: sel.point,
        })
    }

    fn rebuild(&mut self, params: SceneParams) -> Result<Response, String> {
        let (mut data, ids, timings) = scene::build(&params)?;
        let t = Instant::now();
        let note = self.backend.model_changed(&mut data)?;
        sys::gl_finish();
        let upload_ms = ms(t);
        eprintln!("rebuild {0}x{0}: {note}", params.samples);
        // The old data (and its model) is dropped only now, after the backend let go of it.
        self.data = data;
        self.ids = ids;
        self.params = params;
        Ok(Response::RebuildAck {
            samples: params.samples,
            compile_ms: timings.compile_ms,
            fill_ms: timings.fill_ms,
            data_ms: timings.data_ms,
            upload_ms,
        })
    }

    fn depth_top_down(&mut self, grid: u32, eye_height: f64, near_m: f64) -> Result<Response, String> {
        if grid == 0 || grid > 512 {
            return Err(format!("depth grid {grid} out of range 1..=512"));
        }
        // azimuth 90 + elevation -90: looking straight down with north at the top of the image.
        let camera = Camera { lookat: [0.0, 0.0, 0.0], distance: eye_height, azimuth: 90.0, elevation: -90.0 };
        let t = Instant::now();
        let (depth, (w, h), cam) = self.backend.render_depth(&mut self.data, &camera, (near_m > 0.0).then_some(near_m as f32))?;
        let render_ms = ms(t);

        let (w, h) = (w as usize, h as usize);
        let v3 = |a: [f32; 3]| [a[0] as f64, a[1] as f64, a[2] as f64];
        let (eye, fwd, up) = (v3(cam.pos), v3(cam.forward), v3(cam.up));
        let right =
            [fwd[1] * up[2] - fwd[2] * up[1], fwd[2] * up[0] - fwd[0] * up[2], fwd[0] * up[1] - fwd[1] * up[0]];
        let (near, far) = (cam.frustum_near as f64, cam.frustum_far as f64);
        let (bottom, top) = (cam.frustum_bottom as f64, cam.frustum_top as f64);
        // mjr_render derives the horizontal extent from the viewport aspect ratio.
        let half_width = 0.5 * (w as f64 / h as f64) * (top - bottom);
        let centre = cam.frustum_center as f64;

        let mut samples = Vec::with_capacity((grid * grid) as usize);
        for gy in 0..grid as usize {
            for gx in 0..grid as usize {
                let px = (((gx as f64 + 0.5) / grid as f64 * w as f64) as usize).min(w - 1);
                let py = (((gy as f64 + 0.5) / grid as f64 * h as f64) as usize).min(h - 1);
                let d = depth[py * w + px] as f64;
                if !d.is_finite() || d >= far * 0.999 {
                    samples.push(DepthSample { x: f32::NAN, y: f32::NAN, z: f32::NAN });
                    continue;
                }
                // Pixel centre -> point on the near plane -> scale out to the measured depth.
                let u = (px as f64 + 0.5) / w as f64;
                let v_from_bottom = 1.0 - (py as f64 + 0.5) / h as f64;
                let scale = if cam.orthographic != 0 { 1.0 } else { d / near };
                let xr = (centre + (2.0 * u - 1.0) * half_width) * scale;
                let yu = (bottom + v_from_bottom * (top - bottom)) * scale;
                let p = [0, 1, 2].map(|i| eye[i] + fwd[i] * d + right[i] * xr + up[i] * yu);
                samples.push(DepthSample { x: p[0] as f32, y: p[1] as f32, z: p[2] as f32 });
            }
        }

        // Leave the scene looking through the camera of the last Render, so Pick stays valid.
        if let Some(last) = self.last_camera {
            let size = self.backend.frame_size();
            self.backend.render(&mut self.data, &last, size, None, false)?;
        }
        Ok(Response::Depth { render_ms, eye, grid, samples })
    }

    fn debug(&mut self, op: DebugOp) -> String {
        match op {
            DebugOp::InvalidXml => {
                let cases = [
                    ("not XML at all", "this is not xml".to_owned()),
                    ("unknown geom type", "<mujoco><worldbody><geom type='nonsense' size='1'/></worldbody></mujoco>".to_owned()),
                    ("missing hfield file", "<mujoco><asset><hfield name='h' file='does_not_exist.png' size='1 1 1 1'/></asset></mujoco>".to_owned()),
                    ("negative mass", "<mujoco><worldbody><body><joint/><geom size='1' mass='-1'/></body></worldbody></mujoco>".to_owned()),
                    ("valid scene with zero-size hfield", scene::scene_xml(&SceneParams { samples: 0, ..self.params })),
                ];
                cases
                    .iter()
                    .map(|(label, xml)| match MjModel::from_xml_string(xml) {
                        Ok(_) => format!("{label}: Ok(model)"),
                        Err(e) => format!("{label}: Err({e:?})"),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            DebugOp::OversizeOffscreen => {
                // A different sample count forces every backend to recreate its MjrContext.
                let params = SceneParams { samples: 65, off_width: 100_000, off_height: 100_000, ..self.params };
                match self.rebuild(params) {
                    Ok(_) => format!("survived: offscreen buffer is now {:?}", self.backend.off_size()),
                    Err(e) => format!("returned Err: {e}"),
                }
            }
            DebugOp::SecondRenderer => self.backend.try_second_instance(&self.data),
            DebugOp::MjuError => log_error("G0 deliberate mju_error"),
            DebugOp::Panic => panic!("G0 deliberate panic"),
            DebugOp::MjuWarning => {
                log_warning("G0 deliberate mju_warning");
                "mju_warning returned".into()
            }
            DebugOp::RenderTooLarge => {
                let camera = self.last_camera.unwrap_or(Camera { lookat: [0.0; 3], distance: 500.0, azimuth: 90.0, elevation: -30.0 });
                let before = self.backend.off_size();
                let result = self.backend.render(&mut self.data, &camera, (4096, 2304), None, false);
                format!("render 4096x2304 with offscreen {before:?}: {:?}; offscreen now {:?}", result.map(|o| o.readback_ms), self.backend.off_size())
            }
            DebugOp::Windows => sys::describe_own_windows(),
        }
    }
}

fn unix_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

fn main() -> ExitCode {
    // Lets the host split "the OS took this long to start the process" from our own init time.
    eprintln!("worker: main entered unix_ms={}", unix_ms());
    let fault = std::env::var("GOR_3D_FAULT").unwrap_or_default();
    let (mut stdin, stdout) = raw_stdio();
    let _ = OUT.set(Mutex::new(ManuallyDrop::new(stdout)));

    if !env_flag("GOR_3D_NO_LOGHOOK") {
        // SAFETY: nothing else has touched MuJoCo yet.
        unsafe { set_log_handler(mujoco_log_handler) };
    }

    // Requests are read on their own thread so that a closed stdin (host gone) ends the worker
    // even while the main thread is busy inside MuJoCo or stuck.
    let (tx, rx) = mpsc::channel::<Request>();
    std::thread::Builder::new()
        .name("stdin".into())
        .spawn(move || {
            loop {
                match g0_proto::read_message(&mut stdin) {
                    Ok(Some((kind, payload))) => match Request::decode(kind, &payload) {
                        Ok(request) => {
                            if tx.send(request).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            eprintln!("worker: undecodable request: {e}");
                            std::process::exit(4);
                        }
                    },
                    Ok(None) => {
                        eprintln!("worker: stdin closed (host is gone), exiting");
                        std::process::exit(0);
                    }
                    Err(e) => {
                        eprintln!("worker: stdin failed ({e}), exiting");
                        std::process::exit(0);
                    }
                }
            }
        })
        .expect("spawn stdin thread");

    let init_result = if fault == "bad-gl" {
        Err("renderer initialisation failed: no usable OpenGL compatibility context (injected by GOR_3D_FAULT=bad-gl)".to_owned())
    } else {
        // A wrapper panic during GL setup ("display produced no GL configs") is reported like
        // any other initialisation failure.
        std::panic::catch_unwind(init).unwrap_or_else(|p| {
            let text = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()));
            Err(format!("renderer initialisation panicked: {}", text.unwrap_or_else(|| "unknown panic".into())))
        })
    };
    let mut worker = match init_result {
        Ok(worker) => {
            eprintln!("worker: ready unix_ms={}", unix_ms());
            worker
        }
        Err(message) => {
            eprintln!("worker: {message}");
            // Tell the host why, in answer to its Hello, then leave with a failure code.
            let _ = rx.recv_timeout(Duration::from_secs(30));
            let _ = send(&Response::Error { fatal: true, message });
            return ExitCode::from(3);
        }
    };

    std::panic::set_hook(Box::new(|info| {
        eprintln!("worker: {info}");
        send_fatal(&format!("worker panicked: {info}"));
        std::process::exit(101);
    }));

    let mut answered_hello = false;
    // `*-late` faults strike mid-session, after this many Render requests: the realistic crash.
    const LATE_AFTER_RENDERS: u32 = 40;
    let mut renders = 0u32;
    loop {
        let request = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => {
                worker.backend.pump();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if matches!(request, Request::Render { .. }) {
            renders += 1;
            if fault == "abort-late" && renders > LATE_AFTER_RENDERS {
                eprintln!("worker: GOR_3D_FAULT=abort-late, calling std::process::abort() mid-session");
                let _ = std::io::stderr().flush();
                std::process::abort();
            }
        }
        if (fault == "timeout" && answered_hello) || (fault == "timeout-late" && renders > LATE_AFTER_RENDERS) {
            eprintln!("worker: GOR_3D_FAULT=timeout, no longer answering");
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        let is_hello = request == Request::Hello;
        match worker.handle(request) {
            Ok(Flow::Continue) => {}
            Ok(Flow::Quit) => break,
            Err(e) => {
                eprintln!("worker: stdout failed ({e}), exiting");
                return ExitCode::from(5);
            }
        }
        if is_hello {
            answered_hello = true;
            if fault == "abort" {
                eprintln!("worker: GOR_3D_FAULT=abort, calling std::process::abort()");
                let _ = std::io::stderr().flush();
                std::process::abort();
            }
        }
        worker.backend.pump();
    }
    // Dropping the worker frees the MuJoCo GL objects while the context is still current.
    drop(worker);
    ExitCode::SUCCESS
}
