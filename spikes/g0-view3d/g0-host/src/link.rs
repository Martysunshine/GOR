//! The host's side of the worker process: spawn, talk, time out, report why it died, respawn.
//!
//! One "link" thread owns the child and its pipes. The UI thread and the auto-script only ever
//! touch [`Link`], which is a command channel plus a mutex-protected snapshot.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use g0_proto::shm::Shm;
use g0_proto::wire::{FRAME_HEAD_LEN, RENDER_FLAG_ALLOW_BOTTOM_UP, RENDER_FLAG_SHM};
use g0_proto::{Camera, FrameHead, FrameTransport, Hello, Request, Response, terrain};

use crate::win;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Pixels travel through the stdout pipe.
    Pipe,
    /// Pixels are written to shared memory, flipped to top-row-first by the worker.
    Shm,
    /// Shared memory, and the worker may leave OpenGL's bottom-up row order (raw backend:
    /// `glReadPixels` straight into the shared block); the host flips with UV coordinates.
    ShmDirect,
}

impl Transport {
    pub fn name(self) -> &'static str {
        match self {
            Transport::Pipe => "pipe",
            Transport::Shm => "shm",
            Transport::ShmDirect => "shm-direct",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LinkConfig {
    pub worker_exe: PathBuf,
    pub backend: String,
    pub transport: Transport,
    pub size: (u32, u32),
    pub fault: Option<String>,
    pub msaa: Option<u32>,
    pub shadows: bool,
    pub no_log_hook: bool,
    /// Start with the scripted flight running (false = idle until the user asks for a frame).
    pub start_flying: bool,
    /// Extra environment for the worker (experiments such as `GOR_3D_GL_VERSION`).
    pub extra_env: Vec<(String, String)>,
    /// Working directory for the worker; `None` inherits the host's.
    pub cwd: Option<PathBuf>,
    pub hello_timeout: Duration,
    pub render_timeout: Duration,
    pub slow_timeout: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Starting,
    Ready,
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub camera: Camera,
    pub drone: [f64; 3],
}

/// The scripted flight: the drone circles near the building while the camera slowly orbits it
/// and breathes between a 20 m close-up and a 45 m view.
pub fn fly_pose(t: f64) -> Pose {
    let centre = [terrain::BUILDING_XY[0] - 60.0, terrain::BUILDING_XY[1] + 40.0];
    let phase = t * std::f64::consts::TAU / 12.0;
    let (x, y) = (centre[0] + 45.0 * phase.cos(), centre[1] + 45.0 * phase.sin());
    let z = terrain::height(centre[0], centre[1]) + 30.0 + 4.0 * (t * 0.7).sin();
    let drone = [x, y, z];
    let breathe = 0.5 * (1.0 - (t * std::f64::consts::TAU / 16.0).cos());
    Pose {
        camera: Camera { lookat: drone, distance: 20.0 + 25.0 * breathe, azimuth: 30.0 + 12.0 * t, elevation: -22.0 },
        drone,
    }
}

pub struct FrameMsg {
    pub image: egui::ColorImage,
    pub head: FrameHead,
    pub pose: Pose,
}

/// Per-frame timings as seen from the host, milliseconds.
#[derive(Debug, Clone, Copy)]
pub struct FrameSample {
    pub at: Instant,
    pub size: (u32, u32),
    pub via_shm: bool,
    /// Request written -> complete reply read.
    pub roundtrip_ms: f64,
    pub sync_ms: f64,
    pub render_ms: f64,
    pub readback_ms: f64,
    /// Everything the worker did for the request.
    pub handle_ms: f64,
    /// `roundtrip - handle`: both pipe directions, i.e. the transfer cost.
    pub transfer_ms: f64,
    /// RGB8 -> egui `ColorImage` (RGBA) on the link thread.
    pub convert_ms: f64,
}

#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub pid: u32,
    pub spawn_count: u32,
    /// `Command::spawn` -> `Hello` reply.
    pub spawn_to_hello_ms: f64,
    /// `Command::spawn` -> the worker's `main` running (OS loader, antivirus).
    pub os_start_ms: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Failure {
    pub reason: String,
    pub exit_code: Option<u32>,
    /// Request sent -> failure known to the host.
    pub detect_ms: f64,
    pub stderr_tail: Vec<String>,
}

pub struct Shared {
    pub status: Status,
    pub hello: Option<Hello>,
    pub session: SessionInfo,
    pub last_failure: Option<Failure>,
    pub frame: Option<FrameMsg>,
    pub frames_delivered: u64,
    pub samples: Vec<FrameSample>,
    pub recent: VecDeque<FrameSample>,
    pub positions_checked: u64,
    pub positions_bit_identical: u64,
    pub position_max_delta: f64,
    pub flying: bool,
    pub size: (u32, u32),
    pub soft_error: Option<String>,
    pub stderr_tail: VecDeque<String>,
    pub child_cpu_seconds: Option<f64>,
    pub child_memory: Option<(u64, u64, u64)>,
    pub transport: Transport,
    pub finished: bool,
    /// Every worker pid this link ever started (to attribute foreground-window changes).
    pub worker_pids: Vec<u32>,
}

enum Cmd {
    Call(Request, Sender<Result<Response, String>>),
    RenderOnce(Pose, Sender<Result<FrameHead, String>>),
    SetFlying(bool),
    SetSize(u32, u32),
    SetTransport(Transport),
    Retry { clear_fault: bool },
    SampleChild(Sender<()>),
    Shutdown,
}

#[derive(Clone)]
pub struct Link {
    pub shared: Arc<Mutex<Shared>>,
    tx: Sender<Cmd>,
    pub config: Arc<LinkConfig>,
}

impl Link {
    pub fn start(config: LinkConfig, ctx: egui::Context) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            status: Status::Starting,
            hello: None,
            session: SessionInfo::default(),
            last_failure: None,
            frame: None,
            frames_delivered: 0,
            samples: Vec::new(),
            recent: VecDeque::new(),
            positions_checked: 0,
            positions_bit_identical: 0,
            position_max_delta: 0.0,
            flying: config.start_flying,
            size: config.size,
            soft_error: None,
            stderr_tail: VecDeque::new(),
            child_cpu_seconds: None,
            child_memory: None,
            transport: config.transport,
            finished: false,
            worker_pids: Vec::new(),
        }));
        let (tx, rx) = mpsc::channel();
        let link = Link { shared: shared.clone(), tx, config: Arc::new(config.clone()) };
        std::thread::Builder::new()
            .name("worker-link".into())
            .spawn(move || link_thread(shared, rx, config, ctx))
            .expect("spawn link thread");
        link
    }

    pub fn status(&self) -> Status {
        self.shared.lock().unwrap().status.clone()
    }

    /// Synchronous request/reply through the link thread (blocks the caller, not the UI).
    pub fn call(&self, request: Request) -> Result<Response, String> {
        self.call_async(request).recv().map_err(|_| "the link thread is gone".to_owned())?
    }

    pub fn call_async(&self, request: Request) -> Receiver<Result<Response, String>> {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Cmd::Call(request, tx));
        rx
    }

    /// Renders exactly one frame of `pose`, publishes it to the UI and returns its header.
    pub fn render_once(&self, pose: Pose) -> Result<FrameHead, String> {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Cmd::RenderOnce(pose, tx));
        rx.recv().map_err(|_| "the link thread is gone".to_owned())?
    }

    pub fn set_flying(&self, flying: bool) {
        let _ = self.tx.send(Cmd::SetFlying(flying));
    }

    pub fn set_size(&self, width: u32, height: u32) {
        let _ = self.tx.send(Cmd::SetSize(width, height));
    }

    pub fn transport(&self) -> Transport {
        self.shared.lock().unwrap().transport
    }

    /// Switches frame transport for the following frames (the shared block is always attached).
    pub fn set_transport(&self, transport: Transport) {
        let _ = self.tx.send(Cmd::SetTransport(transport));
    }

    pub fn retry(&self, clear_fault: bool) {
        let _ = self.tx.send(Cmd::Retry { clear_fault });
    }

    /// Refreshes `child_cpu_seconds` / `child_memory` in the shared snapshot.
    pub fn sample_child(&self) {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Cmd::SampleChild(tx));
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(Cmd::Shutdown);
    }

    /// Asks the worker to quit and waits until the link thread has seen it go.
    pub fn shutdown_and_wait(&self, timeout: Duration) -> bool {
        self.shutdown();
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.shared.lock().unwrap().finished {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

// ---------------------------------------------------------------------------------------------
// One worker process
// ---------------------------------------------------------------------------------------------

struct Watchdog {
    deadline: Mutex<Option<Instant>>,
    fired: AtomicBool,
    stop: AtomicBool,
}

struct Session {
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    stdout: ChildStdout,
    watchdog: Arc<Watchdog>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    shm: Option<Shm>,
    temp_dir: Option<PathBuf>,
}

static SHM_COUNTER: AtomicU32 = AtomicU32::new(0);

fn unix_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

pub fn describe_exit(code: u32) -> String {
    let meaning = match code {
        0 => "clean exit",
        1 => "exit code 1: MuJoCo's error handler ends the process with this code",
        3 => "exit code 3: the worker reported that it could not initialise",
        101 => "exit code 101: Rust panic",
        0xC000_0135 => "STATUS_DLL_NOT_FOUND: a DLL the worker needs is missing - mujoco.dll must sit next to g0-worker.exe",
        0xC000_007B => "STATUS_INVALID_IMAGE_FORMAT: a DLL of the wrong architecture was loaded",
        0xC000_0409 => "STATUS_STACK_BUFFER_OVERRUN (fast-fail): the worker aborted",
        0xC000_0005 => "STATUS_ACCESS_VIOLATION: the worker crashed",
        0xC000_013A => "STATUS_CONTROL_C_EXIT",
        _ => "unexpected exit code",
    };
    format!("0x{code:08X} ({meaning})")
}

fn request_name(request: &Request) -> &'static str {
    match request {
        Request::Hello => "Hello",
        Request::Render { .. } => "Render",
        Request::Pick { .. } => "Pick",
        Request::EditHfield { .. } => "EditHfield",
        Request::RebuildScene { .. } => "RebuildScene",
        Request::DepthTopDown { .. } => "DepthTopDown",
        Request::Quit => "Quit",
        Request::ProbeHeights { .. } => "ProbeHeights",
        Request::AttachShm { .. } => "AttachShm",
        Request::Debug { .. } => "Debug",
    }
}

/// `PATH` without any directory that contains `mujoco.dll` (Cargo puts `target/<profile>` and
/// `target/<profile>/deps` on it for `cargo run`, and that is where build.rs copies the DLL).
fn path_without_mujoco() -> std::ffi::OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(std::env::split_paths(&path).filter(|dir| !dir.join("mujoco.dll").is_file()))
        .unwrap_or_default()
}

impl Session {
    fn start(config: &LinkConfig, shared: &Arc<Mutex<Shared>>) -> Result<(Session, Hello), Failure> {
        let t0 = Instant::now();
        let fail = |reason: String| Failure { reason, exit_code: None, detect_ms: ms_since(t0), stderr_tail: Vec::new() };

        if !config.worker_exe.is_file() {
            return Err(fail(format!(
                "worker executable not found at {} (build the whole workspace: `cargo build --release`)",
                config.worker_exe.display()
            )));
        }

        let mut exe = config.worker_exe.clone();
        let mut temp_dir = None;
        let missing_dll = config.fault.as_deref() == Some("missing-dll");
        if missing_dll {
            // Simulates a broken install: the worker alone in a folder, no mujoco.dll reachable.
            let dir = std::env::temp_dir().join(format!("g0-missing-dll-{}", std::process::id()));
            std::fs::create_dir_all(&dir).map_err(|e| fail(format!("create {}: {e}", dir.display())))?;
            exe = dir.join(config.worker_exe.file_name().unwrap());
            std::fs::copy(&config.worker_exe, &exe).map_err(|e| fail(format!("copy worker to {}: {e}", exe.display())))?;
            temp_dir = Some(dir);
        }

        let mut cmd = Command::new(&exe);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.env("GOR_3D_BACKEND", &config.backend);
        cmd.env("GOR_3D_SIZE", format!("{}x{}", config.size.0, config.size.1));
        match (&config.fault, missing_dll) {
            (Some(fault), false) => cmd.env("GOR_3D_FAULT", fault),
            _ => cmd.env_remove("GOR_3D_FAULT"),
        };
        if let Some(msaa) = config.msaa {
            cmd.env("GOR_3D_MSAA", msaa.to_string());
        }
        if config.shadows {
            cmd.env("GOR_3D_SHADOWS", "1");
        }
        if config.no_log_hook {
            cmd.env("GOR_3D_NO_LOGHOOK", "1");
        }
        cmd.envs(config.extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        if let Some(cwd) = &config.cwd {
            cmd.current_dir(cwd);
        }
        if missing_dll {
            cmd.env("PATH", path_without_mujoco());
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // The worker is a console program; without this flag a GUI-subsystem host would
            // flash a console window every time it spawns one.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let spawn_unix_ms = unix_ms();
        let mut child = cmd.spawn().map_err(|e| fail(format!("could not start {}: {e}", exe.display())))?;
        let pid = child.id();
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        // Keep the last lines the worker printed: they are the best explanation when it dies.
        let stderr_tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
        {
            let tail = stderr_tail.clone();
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("worker-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        eprintln!("[worker {pid}] {line}");
                        for sink in [&mut *tail.lock().unwrap(), &mut shared.lock().unwrap().stderr_tail] {
                            sink.push_back(line.clone());
                            while sink.len() > 40 {
                                sink.pop_front();
                            }
                        }
                    }
                })
                .expect("spawn stderr thread");
        }

        let child = Arc::new(Mutex::new(child));
        let watchdog = Arc::new(Watchdog { deadline: Mutex::new(None), fired: AtomicBool::new(false), stop: AtomicBool::new(false) });
        {
            let (watchdog, child) = (watchdog.clone(), child.clone());
            std::thread::Builder::new()
                .name("worker-watchdog".into())
                .spawn(move || {
                    while !watchdog.stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(20));
                        let overdue = watchdog.deadline.lock().unwrap().is_some_and(|d| Instant::now() > d);
                        if overdue {
                            // Killing the worker closes its end of the pipe, which unblocks the
                            // link thread's read with an error.
                            watchdog.fired.store(true, Ordering::SeqCst);
                            let _ = child.lock().unwrap().kill();
                            return;
                        }
                    }
                })
                .expect("spawn watchdog thread");
        }

        let mut session = Session { child, stdin, stdout, watchdog, stderr_tail, shm: None, temp_dir };
        let hello = match session.call(&Request::Hello, config.hello_timeout)? {
            Response::Hello(hello) => hello,
            other => return Err(session.failure(format!("expected Hello, got {other:?}"), t0)),
        };
        if hello.protocol_version != g0_proto::PROTOCOL_VERSION {
            return Err(session.failure(
                format!("worker speaks protocol {} but the host needs {}", hello.protocol_version, g0_proto::PROTOCOL_VERSION),
                t0,
            ));
        }

        {
            // Always attached (it costs address space, not memory, until used) so the transport
            // can be switched per frame. Room for a 4K frame: resizing never needs a new block.
            let bytes = (config.size.0 as usize * config.size.1 as usize * 3).max(3840 * 2160 * 3);
            let name = format!("Local\\gor-g0-{}-{}", std::process::id(), SHM_COUNTER.fetch_add(1, Ordering::Relaxed));
            let shm = Shm::create(&name, bytes).map_err(|e| session.failure(format!("create shared memory {name}: {e}"), t0))?;
            match session.call(&Request::AttachShm { size: bytes as u64, name: name.clone() }, config.render_timeout)? {
                Response::ShmAttached => session.shm = Some(shm),
                other => return Err(session.failure(format!("worker could not attach shared memory: {other:?}"), t0)),
            }
        }

        let os_start_ms = session.stderr_tail.lock().unwrap().iter().find_map(|line| {
            line.strip_prefix("worker: main entered unix_ms=")?.trim().parse::<f64>().ok().map(|t| t - spawn_unix_ms)
        });
        let mut s = shared.lock().unwrap();
        s.worker_pids.push(pid);
        s.session = SessionInfo {
            pid,
            spawn_count: s.session.spawn_count + 1,
            spawn_to_hello_ms: ms_since(t0),
            os_start_ms,
        };
        Ok((session, hello))
    }

    fn call(&mut self, request: &Request, timeout: Duration) -> Result<Response, Failure> {
        let t0 = Instant::now();
        *self.watchdog.deadline.lock().unwrap() = Some(t0 + timeout);
        let result = request.write(&mut self.stdin).and_then(|()| match g0_proto::read_message(&mut self.stdout)? {
            Some((kind, payload)) => Response::decode(kind, payload),
            None => Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the worker closed its stdout")),
        });
        *self.watchdog.deadline.lock().unwrap() = None;

        match result {
            Ok(Response::Error { fatal: true, message }) => Err(self.failure(message, t0)),
            Ok(response) => Ok(response),
            Err(_) if self.watchdog.fired.load(Ordering::SeqCst) => Err(self.failure(
                format!("no answer to {} within {:.1} s - worker killed", request_name(request), timeout.as_secs_f64()),
                t0,
            )),
            Err(e) => Err(self.failure(format!("worker stopped while handling {} ({e})", request_name(request)), t0)),
        }
    }

    /// Builds the user-facing reason: what happened, the exit code if the process is gone, and
    /// the last thing it printed.
    fn failure(&mut self, what: String, since: Instant) -> Failure {
        let detect_ms = ms_since(since);
        // The pipe closes a moment before the exit code becomes available.
        let mut exit_code = None;
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            match self.child.lock().unwrap().try_wait() {
                Ok(Some(status)) => {
                    exit_code = status.code().map(|c| c as u32);
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        std::thread::sleep(Duration::from_millis(30));
        let stderr_tail: Vec<String> = self.stderr_tail.lock().unwrap().iter().cloned().collect();
        let mut reason = what;
        if let Some(code) = exit_code
            && !self.watchdog.fired.load(Ordering::SeqCst)
        {
            reason.push_str(&format!("; worker exit code {}", describe_exit(code)));
        }
        if let Some(last) = stderr_tail.iter().rev().find(|l| !l.trim().is_empty() && !l.starts_with("worker: main entered"))
            && !reason.contains(last.as_str())
            && exit_code.is_some()
        {
            reason.push_str(&format!("; last output: {last}"));
        }
        Failure { reason, exit_code, detect_ms, stderr_tail }
    }

    fn quit(mut self) {
        let _ = self.call(&Request::Quit, Duration::from_millis(1500));
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            if matches!(self.child.lock().unwrap().try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.watchdog.stop.store(true, Ordering::Relaxed);
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        if let Some(dir) = self.temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The link thread
// ---------------------------------------------------------------------------------------------

enum RenderError {
    /// The worker answered with a recoverable error (it is still alive).
    Soft(String),
    Fatal(Failure),
}

struct Runner {
    shared: Arc<Mutex<Shared>>,
    config: LinkConfig,
    ctx: egui::Context,
    tick: u64,
    fly_time: f64,
    fly_last: Option<Instant>,
}

impl Runner {
    fn render(&mut self, session: &mut Session, pose: Pose) -> Result<FrameHead, RenderError> {
        let (width, height) = self.config.size;
        let mut flags = 0;
        if session.shm.is_some() && self.config.transport != Transport::Pipe {
            flags |= RENDER_FLAG_SHM;
            if self.config.transport == Transport::ShmDirect {
                flags |= RENDER_FLAG_ALLOW_BOTTOM_UP;
            }
        }
        self.tick += 1;
        let request = Request::Render { width, height, flags, camera: pose.camera, drone_pos: pose.drone, tick: self.tick };

        let t0 = Instant::now();
        let response = session.call(&request, self.config.render_timeout).map_err(RenderError::Fatal)?;
        let roundtrip_ms = ms_since(t0);
        let (head, payload) = match response {
            Response::Frame { head, payload } => (head, payload),
            Response::Error { message, .. } => return Err(RenderError::Soft(message)),
            other => return Err(RenderError::Soft(format!("unexpected reply to Render: {other:?}"))),
        };
        if head.tick != self.tick {
            return Err(RenderError::Soft(format!("tick echo mismatch: sent {}, got {}", self.tick, head.tick)));
        }

        let t = Instant::now();
        let bytes = head.width as usize * head.height as usize * 3;
        let pixels: &[u8] = match head.transport {
            FrameTransport::Inline => &payload[FRAME_HEAD_LEN..],
            FrameTransport::Shm => &session.shm.as_ref().expect("shm frame without a block").as_slice()[..bytes],
        };
        // The one unavoidable CPU pass on the host: egui textures are RGBA.
        let image = egui::ColorImage::from_rgb([head.width as usize, head.height as usize], pixels);
        let convert_ms = ms_since(t);

        let sample = FrameSample {
            at: Instant::now(),
            size: (head.width, head.height),
            via_shm: head.transport == FrameTransport::Shm,
            roundtrip_ms,
            sync_ms: head.sync_ms as f64,
            render_ms: head.render_ms as f64,
            readback_ms: head.readback_ms as f64,
            handle_ms: head.handle_ms as f64,
            transfer_ms: roundtrip_ms - head.handle_ms as f64,
            convert_ms,
        };
        {
            let mut s = self.shared.lock().unwrap();
            s.positions_checked += 1;
            let identical = (0..3).all(|k| head.drone_xpos[k].to_bits() == pose.drone[k].to_bits());
            s.positions_bit_identical += identical as u64;
            for k in 0..3 {
                s.position_max_delta = s.position_max_delta.max((head.drone_xpos[k] - pose.drone[k]).abs());
            }
            s.frames_delivered += 1;
            s.samples.push(sample);
            s.recent.push_back(sample);
            while s.recent.len() > 120 {
                s.recent.pop_front();
            }
            s.frame = Some(FrameMsg { image, head, pose });
            s.soft_error = None;
        }
        self.ctx.request_repaint();
        Ok(head)
    }

    fn set_status(&self, status: Status) {
        self.shared.lock().unwrap().status = status;
        self.ctx.request_repaint();
    }

    /// Runs one worker process until it fails or the host shuts down. `None` means shut down.
    fn run_session(&mut self, rx: &Receiver<Cmd>) -> Option<Failure> {
        self.set_status(Status::Starting);
        let (mut session, hello) = match Session::start(&self.config, &self.shared) {
            Ok(started) => started,
            Err(failure) => return Some(failure),
        };
        {
            let mut s = self.shared.lock().unwrap();
            s.hello = Some(hello);
            s.size = self.config.size;
            s.status = Status::Ready;
        }
        self.ctx.request_repaint();
        self.fly_last = None;

        loop {
            let flying = self.shared.lock().unwrap().flying;
            let cmd = if flying {
                match rx.try_recv() {
                    Ok(cmd) => Some(cmd),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Cmd::Shutdown),
                }
            } else {
                // Nothing to draw: sleep in the channel. The worker sleeps in its stdin read.
                self.fly_last = None;
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(cmd) => Some(cmd),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => Some(Cmd::Shutdown),
                }
            };
            match cmd {
                Some(Cmd::Call(request, reply)) => {
                    let timeout = match request {
                        Request::Pick { .. } | Request::ProbeHeights { .. } => self.config.render_timeout,
                        _ => self.config.slow_timeout,
                    };
                    match session.call(&request, timeout) {
                        Ok(response) => {
                            let _ = reply.send(Ok(response));
                        }
                        Err(failure) => {
                            let _ = reply.send(Err(failure.reason.clone()));
                            return Some(failure);
                        }
                    }
                }
                Some(Cmd::RenderOnce(pose, reply)) => match self.render(&mut session, pose) {
                    Ok(head) => {
                        let _ = reply.send(Ok(head));
                    }
                    Err(RenderError::Soft(message)) => {
                        let _ = reply.send(Err(message));
                    }
                    Err(RenderError::Fatal(failure)) => {
                        let _ = reply.send(Err(failure.reason.clone()));
                        return Some(failure);
                    }
                },
                Some(Cmd::SetFlying(flying)) => self.shared.lock().unwrap().flying = flying,
                Some(Cmd::SetSize(w, h)) => {
                    if (w, h) != self.config.size {
                        self.config.size = (w, h);
                        self.shared.lock().unwrap().size = (w, h);
                        if self.config.backend == "wrapper" {
                            // MjRenderer cannot change size and cannot be rebuilt in-process:
                            // the only way to another size is another process.
                            session.quit();
                            return self.run_session(rx);
                        }
                    }
                }
                Some(Cmd::SetTransport(transport)) => {
                    self.config.transport = transport;
                    self.shared.lock().unwrap().transport = transport;
                }
                Some(Cmd::Retry { .. }) => {}
                Some(Cmd::SampleChild(done)) => {
                    let child = session.child.lock().unwrap();
                    let mut s = self.shared.lock().unwrap();
                    s.child_cpu_seconds = win::child_cpu_seconds(&child);
                    s.child_memory = win::child_memory(&child);
                    let _ = done.send(());
                }
                Some(Cmd::Shutdown) => {
                    session.quit();
                    return None;
                }
                None => {}
            }

            if flying {
                let now = Instant::now();
                if let Some(last) = self.fly_last {
                    self.fly_time += (now - last).as_secs_f64();
                }
                self.fly_last = Some(now);
                match self.render(&mut session, fly_pose(self.fly_time)) {
                    Ok(_) => {}
                    Err(RenderError::Soft(message)) => {
                        let mut s = self.shared.lock().unwrap();
                        s.soft_error = Some(message);
                        s.flying = false;
                    }
                    Err(RenderError::Fatal(failure)) => return Some(failure),
                }
            }
        }
    }
}

fn link_thread(shared: Arc<Mutex<Shared>>, rx: Receiver<Cmd>, config: LinkConfig, ctx: egui::Context) {
    let mut runner = Runner { shared, config, ctx, tick: 0, fly_time: 0.0, fly_last: None };
    let finish = |runner: &Runner| runner.shared.lock().unwrap().finished = true;
    loop {
        let Some(failure) = runner.run_session(&rx) else { return finish(&runner) };
        eprintln!("[host] 3D unavailable: {}", failure.reason);
        {
            let mut s = runner.shared.lock().unwrap();
            s.status = Status::Unavailable(failure.reason.clone());
            s.last_failure = Some(failure);
            s.hello = None;
        }
        runner.ctx.request_repaint();

        // Parked: the app stays alive and answers everything with "unavailable" until Retry.
        loop {
            match rx.recv() {
                Ok(Cmd::Retry { clear_fault }) => {
                    if clear_fault {
                        runner.config.fault = None;
                    }
                    break;
                }
                Ok(Cmd::Call(_, reply)) => {
                    let _ = reply.send(Err("3D unavailable".into()));
                }
                Ok(Cmd::RenderOnce(_, reply)) => {
                    let _ = reply.send(Err("3D unavailable".into()));
                }
                Ok(Cmd::SetFlying(flying)) => runner.shared.lock().unwrap().flying = flying,
                Ok(Cmd::SetSize(w, h)) => {
                    runner.config.size = (w, h);
                    runner.shared.lock().unwrap().size = (w, h);
                }
                Ok(Cmd::SetTransport(transport)) => {
                    runner.config.transport = transport;
                    runner.shared.lock().unwrap().transport = transport;
                }
                Ok(Cmd::SampleChild(done)) => {
                    let _ = done.send(());
                }
                Ok(Cmd::Shutdown) | Err(_) => return finish(&runner),
            }
        }
    }
}

/// `g0-worker(.exe)` next to the running host executable.
pub fn default_worker_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let name = if cfg!(windows) { "g0-worker.exe" } else { "g0-worker" };
    exe.parent().unwrap_or(Path::new(".")).join(name)
}
