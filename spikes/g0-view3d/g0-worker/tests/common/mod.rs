//! A minimal blocking protocol client for driving the real worker executable from tests.
#![allow(dead_code)]

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use g0_proto::{Camera, Request, Response};

pub struct Client {
    pub child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    pub stderr: Arc<Mutex<String>>,
}

pub fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("out").join("tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const WORKER_ENV: [&str; 7] = [
    "GOR_3D_FAULT",
    "GOR_3D_BACKEND",
    "GOR_3D_SIZE",
    "GOR_3D_MSAA",
    "GOR_3D_SHADOWS",
    "GOR_3D_NO_LOGHOOK",
    "GOR_3D_GL_VERSION",
];

impl Client {
    pub fn spawn(envs: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_g0-worker"));
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for name in WORKER_ENV {
            cmd.env_remove(name);
        }
        cmd.envs(envs.iter().copied());
        let mut child = cmd.spawn().expect("spawn g0-worker");
        let stderr = Arc::new(Mutex::new(String::new()));
        let mut pipe = child.stderr.take().unwrap();
        let sink = stderr.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        });
        Client { stdin: child.stdin.take(), stdout: child.stdout.take().unwrap(), child, stderr }
    }

    pub fn send(&mut self, request: &Request) {
        request.write(self.stdin.as_mut().expect("stdin open")).expect("write request");
    }

    /// `Ok(None)` when the worker closed its stdout.
    pub fn recv(&mut self) -> std::io::Result<Option<Response>> {
        match g0_proto::read_message(&mut self.stdout)? {
            Some((kind, payload)) => Response::decode(kind, payload).map(Some),
            None => Ok(None),
        }
    }

    pub fn call(&mut self, request: &Request) -> Response {
        self.send(request);
        match self.recv() {
            Ok(Some(response)) => response,
            other => panic!("no reply to {request:?}: {other:?}\nstderr:\n{}", self.stderr.lock().unwrap()),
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
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn render(width: u32, height: u32, camera: Camera, drone_pos: [f64; 3], tick: u64) -> Request {
    Request::Render { width, height, flags: 0, camera, drone_pos, tick }
}

pub fn save_png(name: &str, width: u32, height: u32, rgb: &[u8]) -> PathBuf {
    use mujoco_rs::renderer::png;
    let path = out_dir().join(name);
    let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header().unwrap().write_image_data(rgb).unwrap();
    path
}

/// Number of distinct colours among a coarse sample of the image: a blank frame has 1.
pub fn distinct_colours(rgb: &[u8]) -> usize {
    let mut seen = std::collections::HashSet::new();
    for px in rgb.chunks_exact(3).step_by(97) {
        seen.insert([px[0], px[1], px[2]]);
    }
    seen.len()
}
