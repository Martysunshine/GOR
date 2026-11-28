//! A minimal blocking protocol client for driving the real `gor-view3d.exe` from tests.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gor_core::geom::PosMm;
use gor_view3d::selftest::distinct_colours;
use gor_view3d::testscene::{
    DRONE_ID, DRONE_POS, demo_neighbourhood, demo_snapshot, snapshot_with,
};
use gor_wire::wire::RENDER_FLAG_ALLOW_BOTTOM_UP;
use gor_wire::{
    Camera, FrameReply, HelloOk, PickReply, Request, Response, SceneLoaded, WIRE_VERSION,
};

/// The tests start real GPU processes on a shared laptop: run them one at a time, so a test is
/// never slowed past its deadlines by seven others compiling shaders and growing multisampled
/// buffers at once. Every test that spawns the worker holds this for its whole duration.
pub fn gate() -> std::sync::MutexGuard<'static, ()> {
    static GATE: Mutex<()> = Mutex::new(());
    GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct Client {
    pub child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    pub stderr: Arc<Mutex<String>>,
}

/// Where tests leave pictures to look at.
pub fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gor-view3d-frames");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const WORKER_ENV: [&str; 4] = [
    "GOR_3D_FAULT",
    "GOR_3D_GL_VERSION",
    "GOR_3D_VERBOSE",
    "RUST_BACKTRACE",
];

/// The worker under test; `GOR_VIEW3D_TEST_EXE` points at another build (to compare timings).
pub fn worker_exe() -> &'static str {
    match std::env::var("GOR_VIEW3D_TEST_EXE") {
        Ok(path) => Box::leak(path.into_boxed_str()),
        Err(_) => env!("CARGO_BIN_EXE_gor-view3d"),
    }
}

/// A command for the worker with the test-hook variables cleared and no console window, the way
/// the desktop app starts it.
pub fn command() -> Command {
    let mut cmd = Command::new(worker_exe());
    for name in WORKER_ENV {
        cmd.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

impl Client {
    pub fn spawn(envs: &[(&str, &str)]) -> Self {
        Self::spawn_in(None, envs)
    }

    pub fn spawn_in(dir: Option<&std::path::Path>, envs: &[(&str, &str)]) -> Self {
        let mut cmd = command();
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        cmd.envs(envs.iter().copied());
        let mut child = cmd.spawn().expect("spawn gor-view3d");
        let stderr = Arc::new(Mutex::new(String::new()));
        let mut pipe = child.stderr.take().unwrap();
        let sink = stderr.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        });
        Client {
            stdin: child.stdin.take(),
            stdout: child.stdout.take().unwrap(),
            child,
            stderr,
        }
    }

    pub fn send(&mut self, request: &Request) {
        request
            .write(self.stdin.as_mut().expect("stdin open"))
            .expect("write request");
    }

    /// Writes raw bytes (to provoke a desync).
    pub fn send_raw(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
    }

    /// `Ok(None)` when the worker closed its stdout.
    pub fn recv(&mut self) -> std::io::Result<Option<Response>> {
        Response::read(&mut self.stdout)
    }

    pub fn call(&mut self, request: &Request) -> Response {
        self.send(request);
        match self.recv() {
            Ok(Some(response)) => response,
            other => panic!(
                "no reply to {request:?}: {other:?}\nstderr:\n{}",
                self.stderr_text()
            ),
        }
    }

    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    pub fn wait(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            if start.elapsed() > timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn stderr_text(&self) -> String {
        // Give the reader thread a moment to drain the pipe.
        std::thread::sleep(Duration::from_millis(100));
        self.stderr.lock().unwrap().clone()
    }

    // --- typed conveniences -------------------------------------------------------------------

    pub fn hello(&mut self) -> HelloOk {
        match self.call(&Request::Hello {
            wire_version: WIRE_VERSION,
        }) {
            Response::HelloOk(h) => h,
            other => panic!(
                "expected HelloOk, got {other:?}\nstderr:\n{}",
                self.stderr_text()
            ),
        }
    }

    pub fn load(&mut self, revision: u64) -> SceneLoaded {
        let scene_json = serde_json::to_string(&demo_neighbourhood(revision)).unwrap();
        match self.call(&Request::LoadScene { scene_json }) {
            Response::SceneLoaded(s) => s,
            other => panic!(
                "expected SceneLoaded, got {other:?}\nstderr:\n{}",
                self.stderr_text()
            ),
        }
    }

    /// Hello + LoadScene(revision 1); returns the hello.
    pub fn start(&mut self) -> HelloOk {
        let h = self.hello();
        let s = self.load(1);
        assert!(s.rebuilt);
        h
    }

    pub fn render_request(
        &self,
        w: u32,
        h: u32,
        camera: Camera,
        snapshot_json: String,
        selection: Option<&str>,
    ) -> Request {
        Request::Render {
            width: w,
            height: h,
            flags: 0,
            camera,
            snapshot_json,
            selection: selection.map(str::to_owned),
        }
    }

    /// Renders the demo snapshot with the drone at [`DRONE_POS`] and returns the frame.
    pub fn frame(&mut self, w: u32, h: u32, camera: Camera, tick: u64) -> FrameReply {
        let json = serde_json::to_string(&demo_snapshot(tick)).unwrap();
        self.frame_with(w, h, camera, json, None)
    }

    pub fn frame_with(
        &mut self,
        w: u32,
        h: u32,
        camera: Camera,
        snapshot_json: String,
        selection: Option<&str>,
    ) -> FrameReply {
        let request = self.render_request(w, h, camera, snapshot_json, selection);
        match self.call(&request) {
            Response::Frame(f) => f,
            other => panic!(
                "expected Frame, got {other:?}\nstderr:\n{}",
                self.stderr_text()
            ),
        }
    }

    pub fn pick(&mut self, x: f64, y: f64) -> PickReply {
        match self.call(&Request::Pick {
            norm_x: x,
            norm_y: y,
        }) {
            Response::Pick(p) => p,
            other => panic!("expected Pick, got {other:?}"),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn expect_error(response: Response) -> (gor_wire::FaultReport, bool) {
    match response {
        Response::Error {
            summary,
            detail,
            remedy,
            fatal,
        } => (
            gor_wire::FaultReport {
                summary,
                detail,
                remedy,
            },
            fatal,
        ),
        other => panic!("expected Error, got {other:?}"),
    }
}

/// Close-up of the demo drone from the south-east, 20 m away.
pub fn closeup() -> Camera {
    gor_view3d::selftest::drone_closeup()
}

/// Looking north from 40 m south of the drone and 40 m above it: every pixel sees ground or the drone.
pub fn looking_north() -> Camera {
    Camera {
        lookat: [
            DRONE_POS.x_mm as f64 / 1000.0,
            DRONE_POS.y_mm as f64 / 1000.0,
            30.0,
        ],
        distance: 60.0,
        azimuth: 90.0,
        elevation: -45.0,
    }
}

pub fn snapshot_json_at(tick: u64, pos: PosMm) -> String {
    serde_json::to_string(&snapshot_with(tick, &[(DRONE_ID, pos)])).unwrap()
}

pub fn save_png(name: &str, width: u32, height: u32, rgb: &[u8]) -> PathBuf {
    let path = out_dir().join(name);
    let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(rgb)
        .unwrap();
    path
}

pub fn blank(rgb: &[u8]) -> bool {
    distinct_colours(rgb) < gor_view3d::selftest::MIN_DISTINCT_COLOURS
}

/// Mean colour of rows `from..to` of an RGB8 image.
pub fn mean_rows(rgb: &[u8], width: usize, from: usize, to: usize) -> [f64; 3] {
    let mut sum = [0f64; 3];
    let mut n = 0f64;
    for row in from..to {
        for px in rgb[row * width * 3..(row + 1) * width * 3]
            .as_chunks::<3>()
            .0
        {
            for k in 0..3 {
                sum[k] += f64::from(px[k]);
            }
            n += 1.0;
        }
    }
    sum.map(|s| s / n)
}

pub const ALLOW_BOTTOM_UP: u32 = RENDER_FLAG_ALLOW_BOTTOM_UP;

/// Number of pixels that differ between two RGB8 images of the same size.
pub fn count_differing(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.as_chunks::<3>()
        .0
        .iter()
        .zip(b.as_chunks::<3>().0)
        .filter(|(x, y)| x != y)
        .count()
}
