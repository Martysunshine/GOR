//! The real 3D client: starts `gor-view3d.exe`, speaks `gor-wire` over its pipes, never blocks
//! the UI thread, and turns every way the worker can fail into a [`FaultReport`].
//!
//! Ported from the proven G0 spike host (`spikes/g0-view3d/g0-host`):
//!
//! * one **link thread** owns the child process and both pipes; the UI only sends commands over
//!   a channel and polls events;
//! * every request has a **watchdog**: if the worker does not answer in time it is killed, which
//!   closes its pipe and unblocks the link thread;
//! * the last lines of the worker's **stderr** are kept and added to the explanation of a crash;
//! * the worker is started with `CREATE_NO_WINDOW`; the host sets `SetErrorMode` once in `main`
//!   so a worker that cannot find a DLL fails silently with an exit code;
//! * a failed worker leaves the app alive: the client reports [`View3dEvent::Unavailable`] and
//!   waits for `retry`, which starts a fresh process.
//!
//! Pixels travel inline through the pipe (no shared memory): frames are sent only when the
//! picture changes, so the pipe is plenty.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use egui::ColorImage;
use gor_core::geom::PosMm;
use gor_core::scene3d::{Scene3dFrame, VehicleReadback};
use gor_wire::{
    Camera, FaultReport, FrameReply, HelloOk, Request, Response, WIRE_VERSION, read_message, validate_frame_size,
};

use crate::view3d::{FrameEvent, RenderJob, View3dClient, View3dEvent};
use crate::win;

/// File name of the worker.
pub const WORKER_EXE_NAME: &str = if cfg!(windows) { "gor-view3d.exe" } else { "gor-view3d" };

/// How to start and watch one worker.
#[derive(Clone, Debug)]
pub struct WorkerConfig {
    pub exe: PathBuf,
    /// Process start to `Hello` reply (a freshly installed program can sit in a virus scan).
    pub hello_timeout: Duration,
    /// The liveness check right after `Hello`.
    pub ping_timeout: Duration,
    /// Scene build and upload.
    pub load_timeout: Duration,
    /// One picture, and one pick.
    pub render_timeout: Duration,
    /// The first picture of a scene (the driver compiles and uploads).
    pub first_render_timeout: Duration,
    /// Extra environment for the worker (the worker itself reads `GOR_3D_FAULT`).
    pub env: Vec<(String, String)>,
}

impl WorkerConfig {
    pub fn new(exe: PathBuf) -> Self {
        Self {
            exe,
            hello_timeout: Duration::from_secs(60),
            ping_timeout: Duration::from_secs(3),
            // A real-terrain city scene with map layers, trees and a photograph takes ~4 s to build in a
            // debug build (the `dev` default) on the demo laptop; 30 s leaves room for a slower machine.
            load_timeout: Duration::from_secs(30),
            render_timeout: Duration::from_secs(3),
            first_render_timeout: Duration::from_secs(10),
            env: Vec::new(),
        }
    }
}

/// Where to find the worker: an explicit path, `GOR_VIEW3D_EXE`, beside this executable, then
/// the `target*/<profile>` folders of a source checkout (newest first). Returns the best
/// guess even when nothing exists, so the fault names the path that was expected.
pub fn find_worker_exe(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Some(p) = std::env::var_os("GOR_VIEW3D_EXE").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    let beside = dir.join(WORKER_EXE_NAME);
    if beside.is_file() {
        return beside;
    }
    // A source checkout: `<repo>/target-x/<profile>/gor.exe` with the worker in a sibling target.
    let profile = dir.file_name().map(|n| n.to_os_string());
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for ancestor in dir.ancestors().skip(1).take(4) {
        let Ok(read) = std::fs::read_dir(ancestor) else { continue };
        for entry in read.filter_map(Result::ok) {
            if !entry.file_name().to_string_lossy().starts_with("target") {
                continue;
            }
            let mut profiles: Vec<std::ffi::OsString> = profile.iter().cloned().collect();
            profiles.extend(["debug".into(), "release".into()]);
            for p in profiles {
                let candidate = entry.path().join(&p).join(WORKER_EXE_NAME);
                if let Ok(meta) = std::fs::metadata(&candidate)
                    && meta.is_file()
                {
                    found.push((meta.modified().unwrap_or(std::time::UNIX_EPOCH), candidate));
                }
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    found.sort();
    found.pop().map_or(beside, |(_, p)| p)
}

// ---------------------------------------------------------------------------------------------
// One worker process
// ---------------------------------------------------------------------------------------------

/// Wakes only to kill an overdue worker; sleeps on a condition variable otherwise.
struct Watchdog {
    state: Mutex<WatchState>,
    wake: Condvar,
    fired: AtomicBool,
}

#[derive(Default)]
struct WatchState {
    deadline: Option<Instant>,
    stop: bool,
}

impl Watchdog {
    fn arm(&self, timeout: Duration) {
        self.state.lock().unwrap().deadline = Some(Instant::now() + timeout);
        self.wake.notify_all();
    }

    fn disarm(&self) {
        self.state.lock().unwrap().deadline = None;
    }

    fn stop(&self) {
        self.state.lock().unwrap().stop = true;
        self.wake.notify_all();
    }
}

fn watchdog_thread(watchdog: Arc<Watchdog>, child: Arc<Mutex<Child>>) {
    let mut guard = watchdog.state.lock().unwrap();
    loop {
        if guard.stop {
            return;
        }
        match guard.deadline {
            None => guard = watchdog.wake.wait(guard).unwrap(),
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    // Killing the worker closes its end of the pipe, which unblocks the
                    // link thread's read with an error.
                    watchdog.fired.store(true, Ordering::SeqCst);
                    let _ = child.lock().unwrap().kill();
                    return;
                }
                guard = watchdog.wake.wait_timeout(guard, deadline - now).unwrap().0;
            }
        }
    }
}

struct Session {
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    stdout: ChildStdout,
    watchdog: Arc<Watchdog>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    hello: HelloOk,
    loaded_revision: Option<u64>,
    rendered_once: bool,
    last_memory_sample: Instant,
}

impl Session {
    /// Start the process, say `Hello` and check it is alive with a cheap request.
    fn start(config: &WorkerConfig) -> Result<Session, FaultReport> {
        if !config.exe.is_file() {
            return Err(FaultReport::cannot_spawn(format!(
                "the worker program was not found at {}; it is installed beside gor{}",
                config.exe.display(),
                if cfg!(windows) { ".exe" } else { "" }
            )));
        }
        let mut cmd = Command::new(&config.exe);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.envs(config.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        win::no_window(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| FaultReport::cannot_spawn(format!("could not start {}: {e}", config.exe.display())))?;
        let pid = child.id();
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        // Keep the last lines the worker printed: they are the best explanation when it dies.
        let stderr_tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
        {
            let tail = stderr_tail.clone();
            std::thread::Builder::new()
                .name("worker-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        eprintln!("[worker {pid}] {line}");
                        let mut tail = tail.lock().unwrap();
                        tail.push_back(line);
                        while tail.len() > 40 {
                            tail.pop_front();
                        }
                    }
                })
                .expect("spawn stderr thread");
        }

        let child = Arc::new(Mutex::new(child));
        let watchdog = Arc::new(Watchdog {
            state: Mutex::new(WatchState::default()),
            wake: Condvar::new(),
            fired: AtomicBool::new(false),
        });
        {
            let (watchdog, child) = (watchdog.clone(), child.clone());
            std::thread::Builder::new()
                .name("worker-watchdog".into())
                .spawn(move || watchdog_thread(watchdog, child))
                .expect("spawn watchdog thread");
        }

        let mut session = Session {
            child,
            stdin,
            stdout,
            watchdog,
            stderr_tail,
            hello: HelloOk::default(),
            loaded_revision: None,
            rendered_once: false,
            last_memory_sample: Instant::now(),
        };
        session.hello = match session.call(&Request::Hello { wire_version: WIRE_VERSION }, config.hello_timeout, "the start-up")? {
            Response::HelloOk(hello) if hello.wire_version == WIRE_VERSION => hello,
            Response::HelloOk(hello) => {
                return Err(session.fault(FaultReport::protocol(format!(
                    "the worker speaks protocol {} but the app needs {WIRE_VERSION}",
                    hello.wire_version
                ))));
            }
            other => return Err(session.fault(FaultReport::protocol(format!("expected Hello, got {}", name_of(&other))))),
        };
        // A cheap request the worker answers at once (with "no scene yet") if it is alive and
        // well: this finds a worker that goes silent after `Hello` within seconds, not minutes.
        match session.call(&Request::Pick { norm_x: 0.5, norm_y: 0.5 }, config.ping_timeout, "the start-up check")? {
            Response::Pick(_) | Response::Error { fatal: false, .. } => {}
            other => return Err(session.fault(FaultReport::protocol(format!("expected a pick answer, got {}", name_of(&other))))),
        }
        Ok(session)
    }

    /// One request, one reply, under the watchdog. A fatal `Error` reply and every transport
    /// failure become a [`FaultReport`]; a soft `Error` is returned to the caller.
    fn call(&mut self, request: &Request, timeout: Duration, what: &str) -> Result<Response, FaultReport> {
        self.watchdog.arm(timeout);
        let result = request.write(&mut self.stdin).and_then(|()| match read_message(&mut self.stdout)? {
            Some((kind, payload)) => Response::decode(kind, payload),
            None => Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the worker closed its pipe")),
        });
        self.watchdog.disarm();
        match result {
            Ok(Response::Error { fatal: true, summary, detail, remedy }) => {
                Err(self.fault(FaultReport { summary, detail, remedy }))
            }
            Ok(response) => Ok(response),
            Err(_) if self.watchdog.fired.load(Ordering::SeqCst) => {
                Err(self.fault(FaultReport::not_responding(what, timeout.as_secs_f64())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Err(self.fault(FaultReport::protocol(e.to_string()))),
            Err(e) => Err(self.ended(&e.to_string())),
        }
    }

    /// The worker is gone or going: wait briefly for its exit code and explain it.
    fn ended(&mut self, io_detail: &str) -> FaultReport {
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut code = None;
        let mut exited = false;
        while Instant::now() < deadline {
            match self.child.lock().unwrap().try_wait() {
                Ok(Some(status)) => {
                    code = status.code();
                    exited = true;
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        std::thread::sleep(Duration::from_millis(30)); // let the stderr reader finish the last line
        let tail = self.tail_text();
        if !exited {
            let _ = self.child.lock().unwrap().kill();
            return FaultReport::new(
                "The 3D worker stopped answering",
                format!("{io_detail}\n{tail}").trim().to_owned(),
                "Retry, or keep using the 2D view",
            );
        }
        FaultReport::from_exit(code, &tail)
    }

    /// A fault the worker reported itself (or that the host found): add what it printed last.
    fn fault(&mut self, mut report: FaultReport) -> FaultReport {
        let _ = self.child.lock().unwrap().kill();
        let tail = self.tail_text();
        if !tail.is_empty() && !report.detail.contains(&tail) {
            if !report.detail.is_empty() {
                report.detail.push('\n');
            }
            report.detail.push_str(&tail);
        }
        report
    }

    fn tail_text(&self) -> String {
        let tail = self.stderr_tail.lock().unwrap();
        let skip = tail.len().saturating_sub(8);
        tail.iter().skip(skip).cloned().collect::<Vec<_>>().join("\n")
    }

    /// Leave politely: `Shutdown`, then wait for the process to go.
    fn quit(mut self) {
        let _ = self.call(&Request::Shutdown, Duration::from_millis(1500), "the shutdown");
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
        self.watchdog.stop();
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn name_of(response: &Response) -> &'static str {
    match response {
        Response::HelloOk(_) => "HelloOk",
        Response::SceneLoaded(_) => "SceneLoaded",
        Response::Frame(_) => "Frame",
        Response::Pick(_) => "Pick",
        Response::TerrainUpdated { .. } => "TerrainUpdated",
        Response::ShmAttached => "ShmAttached",
        Response::Bye => "Bye",
        Response::Error { .. } => "Error",
    }
}

/// Scale a requested size down until the worker's limits accept it.
pub fn fit_frame_size(size: [u32; 2], gl_max_renderbuffer: u32) -> [u32; 2] {
    let (mut w, mut h) = (size[0].max(16), size[1].max(16));
    let limit = (gl_max_renderbuffer != 0).then_some(gl_max_renderbuffer);
    while validate_frame_size(w, h, limit).is_err() && w > 16 && h > 16 {
        w = (w * 3 / 4).max(16);
        h = (h * 3 / 4).max(16);
    }
    [w, h]
}

fn frame_event(serial: u64, reply: &FrameReply, round_trip_ms: f64) -> FrameEvent {
    let head = &reply.head;
    let (w, h) = (head.width as usize, head.height as usize);
    let mut pixels = reply.pixels().to_vec();
    if head.bottom_up {
        let row = w * 3;
        let mut flipped = Vec::with_capacity(pixels.len());
        for r in (0..h).rev() {
            flipped.extend_from_slice(&pixels[r * row..(r + 1) * row]);
        }
        pixels = flipped;
    }
    FrameEvent {
        serial,
        image: ColorImage::from_rgb([w, h], &pixels),
        frame: Scene3dFrame {
            tick: head.tick,
            snapshot_digest: head.snapshot_digest.clone(),
            vehicles: head
                .vehicles
                .iter()
                .map(|v| VehicleReadback { id: v.id.clone(), pos: PosMm::new(v.x_mm, v.y_mm, v.z_mm) })
                .collect(),
            width: head.width,
            height: head.height,
            render_ms: f64::from(head.render_ms),
        },
        round_trip_ms,
    }
}

// ---------------------------------------------------------------------------------------------
// The link thread and the client handle
// ---------------------------------------------------------------------------------------------

enum Cmd {
    Render(RenderJob),
    Pick(f64, f64),
    Retry,
    Shutdown,
}

struct Shared {
    events: Mutex<VecDeque<View3dEvent>>,
    repaint: Box<dyn Fn() + Send + Sync>,
    worker_peak_ws: AtomicU64,
    finished: AtomicBool,
}

impl Shared {
    fn push(&self, event: View3dEvent) {
        self.events.lock().unwrap().push_back(event);
        (self.repaint)();
    }
}

enum End {
    Shutdown,
    Fault(FaultReport),
}

fn run_session(config: &WorkerConfig, rx: &Receiver<Cmd>, shared: &Shared) -> End {
    let mut session = match Session::start(config) {
        Ok(s) => s,
        Err(report) => return End::Fault(report),
    };
    shared.push(View3dEvent::Ready {
        description: format!("{} ({}), MuJoCo {}", session.hello.gl_renderer, session.hello.gl_version, session.hello.mujoco_version),
    });
    loop {
        let Ok(first) = rx.recv() else { return End::Shutdown };
        // Coalesce: only the newest picture matters; everything else keeps its order.
        let mut cmds = vec![first];
        while let Ok(c) = rx.try_recv() {
            cmds.push(c);
        }
        let last_render = cmds.iter().rposition(|c| matches!(c, Cmd::Render(_)));
        for (index, cmd) in cmds.into_iter().enumerate() {
            let keep = !matches!(cmd, Cmd::Render(_)) || Some(index) == last_render;
            if !keep {
                continue;
            }
            match cmd {
                Cmd::Shutdown => {
                    shared.worker_peak_ws.store(win::child_peak_working_set(&session.child.lock().unwrap()).unwrap_or(0), Ordering::Relaxed);
                    session.quit();
                    return End::Shutdown;
                }
                Cmd::Retry => {} // the worker is fine; nothing to restart
                Cmd::Pick(x, y) => match session.call(&Request::Pick { norm_x: x, norm_y: y }, config.render_timeout, "a pick") {
                    Ok(Response::Pick(reply)) => shared.push(View3dEvent::Picked(reply)),
                    Ok(Response::Error { .. }) => shared.push(View3dEvent::Picked(gor_wire::PickReply::none())),
                    Ok(_) => {}
                    Err(report) => return End::Fault(report),
                },
                Cmd::Render(job) => {
                    if let Err(report) = render(config, &mut session, shared, &job) {
                        return End::Fault(report);
                    }
                }
            }
        }
    }
}

fn render(config: &WorkerConfig, session: &mut Session, shared: &Shared, job: &RenderJob) -> Result<(), FaultReport> {
    if session.loaded_revision != Some(job.scene.revision) {
        let scene_json = crate::scene_build::scene_json(&job.scene, &job.extras)
            .map_err(|e| FaultReport::new("The 3D scene could not be prepared", e.to_string(), "Retry, or keep using the 2D view"))?;
        match session.call(&Request::LoadScene { scene_json }, config.load_timeout, "the scene")? {
            Response::SceneLoaded(loaded) => {
                session.loaded_revision = Some(loaded.revision);
                session.rendered_once = false;
            }
            Response::Error { summary, detail, remedy, .. } => {
                return Err(session.fault(FaultReport { summary, detail, remedy }));
            }
            other => return Err(session.fault(FaultReport::protocol(format!("expected SceneLoaded, got {}", name_of(&other))))),
        }
    }
    let [width, height] = fit_frame_size(job.size_px, session.hello.gl_max_renderbuffer);
    let request = Request::Render {
        width,
        height,
        flags: 0,
        camera: Camera {
            lookat: job.camera.lookat_m,
            distance: job.camera.distance_m,
            azimuth: job.camera.azimuth_deg,
            elevation: job.camera.elevation_deg,
        },
        snapshot_json: job.snapshot_json.clone(),
        selection: job.selection.clone(),
    };
    let timeout = if session.rendered_once { config.render_timeout } else { config.first_render_timeout };
    let t0 = Instant::now();
    match session.call(&request, timeout, "a picture")? {
        Response::Frame(reply) => {
            session.rendered_once = true;
            let event = frame_event(job.serial, &reply, t0.elapsed().as_secs_f64() * 1000.0);
            if session.last_memory_sample.elapsed() > Duration::from_millis(500) {
                session.last_memory_sample = Instant::now();
                if let Some(ws) = win::child_peak_working_set(&session.child.lock().unwrap()) {
                    shared.worker_peak_ws.store(ws, Ordering::Relaxed);
                }
            }
            shared.push(View3dEvent::Frame(Box::new(event)));
            Ok(())
        }
        Response::Error { summary, detail, remedy, .. } => Err(session.fault(FaultReport { summary, detail, remedy })),
        other => Err(session.fault(FaultReport::protocol(format!("expected a Frame, got {}", name_of(&other))))),
    }
}

fn link_thread(config: WorkerConfig, rx: Receiver<Cmd>, shared: Arc<Shared>) {
    loop {
        match run_session(&config, &rx, &shared) {
            End::Shutdown => break,
            End::Fault(report) => {
                eprintln!("[host] {}: {}", report.unavailable_line(), report.detail.replace('\n', " | "));
                shared.push(View3dEvent::Unavailable(report));
                // Parked: the app stays alive until Retry (or exit).
                loop {
                    match rx.recv() {
                        Ok(Cmd::Retry) => break,
                        Ok(Cmd::Shutdown) | Err(_) => {
                            shared.finished.store(true, Ordering::SeqCst);
                            return;
                        }
                        Ok(Cmd::Render(_) | Cmd::Pick(..)) => {}
                    }
                }
            }
        }
    }
    shared.finished.store(true, Ordering::SeqCst);
}

/// The client the desktop app uses. Creating it starts the link thread, which starts the worker.
pub struct WorkerClient {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
}

impl WorkerClient {
    /// `repaint` is called (from the link thread) whenever there is something to poll.
    pub fn start(config: WorkerConfig, repaint: impl Fn() + Send + Sync + 'static) -> Self {
        let shared = Arc::new(Shared {
            events: Mutex::new(VecDeque::new()),
            repaint: Box::new(repaint),
            worker_peak_ws: AtomicU64::new(0),
            finished: AtomicBool::new(false),
        });
        let (tx, rx) = mpsc::channel();
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name("worker-link".into())
            .spawn(move || link_thread(config, rx, thread_shared))
            .expect("spawn link thread");
        Self { tx, shared }
    }
}

impl View3dClient for WorkerClient {
    fn render(&mut self, job: RenderJob) {
        let _ = self.tx.send(Cmd::Render(job));
    }

    fn pick(&mut self, norm_x: f64, norm_y: f64) {
        let _ = self.tx.send(Cmd::Pick(norm_x, norm_y));
    }

    fn retry(&mut self) {
        let _ = self.tx.send(Cmd::Retry);
    }

    fn poll(&mut self) -> Vec<View3dEvent> {
        self.shared.events.lock().unwrap().drain(..).collect()
    }

    fn shutdown(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && !self.shared.finished.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn worker_peak_working_set(&self) -> Option<u64> {
        Some(self.shared.worker_peak_ws.load(Ordering::Relaxed)).filter(|v| *v > 0)
    }
}

impl Drop for WorkerClient {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
    }
}

/// `gor --probe-3d`: run `gor-view3d --self-test` and report. `Ok` carries the worker's own lines.
pub fn probe(exe: &Path, timeout: Duration) -> Result<Vec<String>, FaultReport> {
    if !exe.is_file() {
        return Err(FaultReport::cannot_spawn(format!("the worker program was not found at {}", exe.display())));
    }
    let mut cmd = Command::new(exe);
    cmd.arg("--self-test").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    win::no_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| FaultReport::cannot_spawn(format!("could not start {}: {e}", exe.display())))?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stderr, &mut text);
        text
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break None,
        }
    };
    let stdout_text = out.join().unwrap_or_default();
    let stderr_text = err.join().unwrap_or_default();
    let Some(status) = status else {
        return Err(FaultReport::not_responding("the self-test", timeout.as_secs_f64()));
    };
    let lines: Vec<String> = stdout_text.lines().map(|l| l.trim_end().to_owned()).collect();
    if status.success() && lines.first().is_some_and(|l| l.starts_with("SELF-TEST OK")) {
        return Ok(lines);
    }
    // The worker prints its own report: "SELF-TEST FAILED: <summary>", "  detail: ...", "  remedy: ...".
    let field = |name: &str| {
        lines.iter().find_map(|l| l.trim().strip_prefix(name)).map(|s| s.trim().to_owned()).unwrap_or_default()
    };
    if let Some(summary) = lines.first().and_then(|l| l.strip_prefix("SELF-TEST FAILED:")) {
        return Err(FaultReport::new(summary.trim(), field("detail:"), field("remedy:")));
    }
    Err(FaultReport::from_exit(status.code(), stderr_text.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_worker_is_a_clear_fault_not_a_panic() {
        let report = probe(Path::new("Z:/definitely/not/here/gor-view3d.exe"), Duration::from_secs(1)).unwrap_err();
        assert_eq!(report.summary, "The 3D worker could not start");
        assert!(report.detail.contains("not found"), "{report:?}");
        assert!(!report.remedy.is_empty());
    }

    #[test]
    fn frame_sizes_are_scaled_into_the_workers_limits() {
        assert_eq!(fit_frame_size([800, 600], 0), [800, 600]);
        let [w, h] = fit_frame_size([20_000, 12_000], 0);
        assert!(w <= gor_wire::MAX_FRAME_SIDE && h <= gor_wire::MAX_FRAME_SIDE && u64::from(w) * u64::from(h) <= gor_wire::MAX_FRAME_PIXELS);
        let [w, h] = fit_frame_size([4000, 3000], 2048);
        assert!(w <= 2048 && h <= 2048);
        assert_eq!(fit_frame_size([0, 0], 0), [16, 16]);
    }

    #[test]
    fn rows_are_flipped_when_the_worker_says_the_frame_is_bottom_up() {
        use gor_wire::{FrameHead, FrameTransport};
        let head = |bottom_up| FrameHead {
            tick: 3,
            snapshot_digest: "d".into(),
            vehicles: vec![],
            width: 1,
            height: 2,
            sync_ms: 0.0,
            render_ms: 0.0,
            readback_ms: 0.0,
            handle_ms: 0.0,
            transport: FrameTransport::Inline,
            bottom_up,
        };
        let pixels = [1u8, 2, 3, 4, 5, 6]; // row 0 = (1,2,3), row 1 = (4,5,6)
        let up = frame_event(1, &FrameReply::new(head(false), &pixels), 0.0);
        let down = frame_event(1, &FrameReply::new(head(true), &pixels), 0.0);
        assert_eq!(up.image.pixels[0].to_array()[..3], [1, 2, 3]);
        assert_eq!(down.image.pixels[0].to_array()[..3], [4, 5, 6]);
        assert_eq!(up.frame.tick, 3);
    }
}
