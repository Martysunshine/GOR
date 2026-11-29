//! The client of the `gor-area` tool: the one place that spawns it.
//!
//! The app never links the tool (it is the only program with network code). It starts
//! `gor-area.exe` per job, reads its stdout (`--progress json`, one object per line, see
//! `crates/gor-area/README.md`) and turns it into [`AreaEvent`]s. Every job runs on its own thread,
//! so the UI thread never waits; a job is stopped by closing the tool's stdin (it was started
//! with `--watch-stdin`) and, if it does not stop within a few seconds, by killing it.
//!
//! [`AreaService`] is the small trait the host codes against. [`ProcessAreaService`] is the real
//! implementation; [`FakeAreaService`] (tests) answers from a script.
//!
//! Every call passes an absolute `--cache-dir` under the profile folder (`<profile>/map-cache`)
//! and `--cache-max-mb`, so the cache is bounded (least recently used tiles are evicted by the tool).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::ColorImage;
use gor_ui::map_ui::data::parse_viewport;
use gor_ui::map_ui::{BuildRequest, HillshadeRequest, ProgressLine, ToolFailure, ViewportData, ViewportRequest, parse_progress_line};

use crate::win;

/// File name of the tool.
pub const AREA_EXE_NAME: &str = if cfg!(windows) { "gor-area.exe" } else { "gor-area" };
/// Default cache limit, MiB (the tool evicts least recently used tiles beyond it).
pub const DEFAULT_CACHE_MAX_MB: u64 = 2048;
/// How long a stopped job gets to finish by itself before it is killed.
const GRACE: Duration = Duration::from_secs(6);

/// Where to find the tool: an explicit path (`--area-tool`), `GOR_AREA_EXE`, beside this
/// executable, then the `target*/<profile>` folders of a source checkout (newest first). Returns the
/// best guess even when nothing exists, so the message names the path that was expected.
pub fn find_area_exe(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Some(p) = std::env::var_os("GOR_AREA_EXE").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    let beside = dir.join(AREA_EXE_NAME);
    if beside.is_file() {
        return beside;
    }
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
                let candidate = entry.path().join(&p).join(AREA_EXE_NAME);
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

/// What a job reports.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // short-lived events on a channel; boxing would ripple into gor-ui
pub enum AreaEvent {
    ViewportProgress { id: u64, done: u64, total: u64, detail: String },
    ViewportDone { id: u64, result: Result<ViewportData, ToolFailure> },
    Hillshade { bbox: (f64, f64, f64, f64), result: Result<ColorImage, ToolFailure> },
    /// A line of the build's progress (including its closing `Done` or `Error`).
    Build(ProgressLine),
    /// The build process ended without a closing line.
    BuildEnded { message: String, remedy: String },
    /// Answer to cache status / clear: (bytes used, limit MiB), and a note such as "Cleared 12 files".
    Cache { result: Result<(u64, u64), ToolFailure>, note: Option<String> },
}

/// The host's view of the tool.
pub trait AreaService {
    /// Whether the tool can be started at all.
    fn check(&mut self) -> Result<(), ToolFailure>;
    /// Start a viewport request; a request still running is cancelled first.
    fn start_viewport(&mut self, req: &ViewportRequest);
    fn cancel_viewport(&mut self);
    fn start_hillshade(&mut self, req: &HillshadeRequest);
    fn start_build(&mut self, req: &BuildRequest);
    fn cancel_build(&mut self);
    fn cache_status(&mut self);
    fn cache_clear(&mut self);
    /// Events since the last call.
    fn poll(&mut self) -> Vec<AreaEvent>;
    /// Whether any job is running (the host keeps drawing at a low rate while true).
    fn busy(&self) -> bool;
    /// Called once with a function that wakes the UI when an event is ready.
    fn set_repaint(&mut self, _wake: Arc<dyn Fn() + Send + Sync>) {}
}

// ---------------------------------------------------------------------------------------------
// The real implementation
// ---------------------------------------------------------------------------------------------

/// How one process ended.
struct Ended {
    code: Option<i32>,
    stderr_tail: String,
    cancelled: bool,
}

/// Run `exe args` to the end, giving every stdout line to `on_line`. When `cancel` is set the tool's
/// stdin is closed (it stops cleanly) and, after [`GRACE`], the process is killed.
fn run_process(exe: &Path, args: &[String], cancel: &AtomicBool, mut on_line: impl FnMut(&str)) -> Result<Ended, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    win::no_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take().ok_or("no stdout pipe")?;
    let stderr = child.stderr.take().ok_or("no stderr pipe")?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
    let tail2 = tail.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut t = tail2.lock().unwrap();
            t.push_back(line);
            if t.len() > 6 {
                t.pop_front();
            }
        }
    });
    let mut stopped_at: Option<Instant> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => on_line(&line),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::SeqCst) {
            if stopped_at.is_none() {
                stopped_at = Some(Instant::now());
                drop(stdin.take()); // closing stdin is the tool's cancel signal
            } else if stopped_at.is_some_and(|t| t.elapsed() > GRACE) {
                let _ = child.kill();
            }
        }
    }
    let status = child.wait().ok();
    let stderr_tail = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join(" | ");
    Ok(Ended { code: status.and_then(|s| s.code()), stderr_tail, cancelled: cancel.load(Ordering::SeqCst) })
}

/// The real service: one thread per job.
pub struct ProcessAreaService {
    exe: PathBuf,
    /// `<profile>/map-cache` (absolute).
    cache_dir: PathBuf,
    /// `<profile>/areas`.
    areas_dir: PathBuf,
    cache_max_mb: u64,
    tx: Sender<AreaEvent>,
    rx: Receiver<AreaEvent>,
    viewport_cancel: Option<Arc<AtomicBool>>,
    hillshade_cancel: Option<Arc<AtomicBool>>,
    build_cancel: Option<Arc<AtomicBool>>,
    running: Arc<AtomicUsize>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

fn absolute(p: PathBuf) -> PathBuf {
    if p.is_absolute() { p } else { std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p) }
}

impl ProcessAreaService {
    pub fn new(exe: PathBuf, profile_dir: &Path, cache_max_mb: u64) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            exe,
            cache_dir: absolute(profile_dir.join("map-cache")),
            areas_dir: absolute(profile_dir.join("areas")),
            cache_max_mb,
            tx,
            rx,
            viewport_cancel: None,
            hillshade_cancel: None,
            build_cancel: None,
            running: Arc::default(),
            wake: None,
        }
    }

    /// Arguments every call carries.
    fn common(&self, cache_dir: &Path) -> Vec<String> {
        vec![
            "--cache-dir".into(),
            cache_dir.display().to_string(),
            "--cache-max-mb".into(),
            self.cache_max_mb.to_string(),
        ]
    }

    fn spawn_job(&mut self, f: impl FnOnce(&Path, &Sender<AreaEvent>, &AtomicBool) + Send + 'static) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (exe, tx, wake, running, flag) = (self.exe.clone(), self.tx.clone(), self.wake.clone(), self.running.clone(), cancel.clone());
        running.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            f(&exe, &tx, &flag);
            running.fetch_sub(1, Ordering::SeqCst);
            if let Some(w) = wake {
                w();
            }
        });
        cancel
    }

    fn scratch(&self, name: &str) -> PathBuf {
        self.cache_dir.join("tmp").join(name)
    }
}

/// A failure from the tool's own closing `error` line, else from how the process ended.
fn failure_of(error: Option<(String, String)>, ended: &Result<Ended, String>) -> ToolFailure {
    if let Some((m, r)) = error {
        return ToolFailure::from_tool(m, r);
    }
    match ended {
        Err(e) => ToolFailure { message: e.clone(), remedy: "Build the tool with `cargo build -p gor-area`, or pass --area-tool <path>.".into(), offline: false },
        Ok(e) => ToolFailure {
            message: format!("gor-area stopped without a result (exit code {:?}). {}", e.code, e.stderr_tail),
            remedy: "Run the same gor-area command in a terminal to see its messages.".into(),
            offline: false,
        },
    }
}

fn decode_png(path: &Path) -> Result<ColorImage, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width as usize, info.height as usize);
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Grayscale => px.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Indexed => return Err("indexed pictures are not supported".into()),
    };
    if info.bit_depth != png::BitDepth::Eight {
        return Err("only 8-bit pictures are supported".into());
    }
    Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

fn bbox_arg(b: (f64, f64, f64, f64)) -> String {
    format!("{:.7},{:.7},{:.7},{:.7}", b.0, b.1, b.2, b.3)
}

impl AreaService for ProcessAreaService {
    fn check(&mut self) -> Result<(), ToolFailure> {
        if self.exe.is_file() {
            return Ok(());
        }
        Err(ToolFailure {
            message: format!("The map tool gor-area was not found (expected at {}).", self.exe.display()),
            remedy: "Put gor-area next to gor, build it with `cargo build -p gor-area`, pass --area-tool <path> or set GOR_AREA_EXE.".into(),
            offline: false,
        })
    }

    fn start_viewport(&mut self, req: &ViewportRequest) {
        self.cancel_viewport();
        let out = self.scratch(&format!("viewport-{}.json", req.id));
        let mut args: Vec<String> = vec![
            "viewport".into(),
            "--bbox".into(),
            bbox_arg(req.bbox),
            "--zoom-km".into(),
            format!("{:.3}", req.zoom_km),
            "--out".into(),
            out.display().to_string(),
            "--progress".into(),
            "json".into(),
            "--watch-stdin".into(),
        ];
        args.extend(self.common(&self.cache_dir));
        let id = req.id;
        let cancel = self.spawn_job(move |exe, tx, cancel| {
            let _ = std::fs::create_dir_all(out.parent().unwrap_or(Path::new(".")));
            let mut error = None;
            let ended = run_process(exe, &args, cancel, |line| match parse_progress_line(line) {
                Some(ProgressLine::Step { done, total, detail, .. }) => {
                    let _ = tx.send(AreaEvent::ViewportProgress { id, done, total, detail });
                }
                Some(ProgressLine::Error { message, remedy, .. }) => error = Some((message, remedy)),
                _ => {}
            });
            if matches!(&ended, Ok(e) if e.cancelled) {
                let _ = std::fs::remove_file(&out);
                return;
            }
            let result = match (&ended, error) {
                (Ok(e), None) if e.code == Some(0) => std::fs::read_to_string(&out)
                    .map_err(|e| format!("cannot read the map data: {e}"))
                    .and_then(|t| serde_json::from_str(&t).map_err(|e| format!("the map data is not JSON: {e}")))
                    .and_then(|v| parse_viewport(&v))
                    .map_err(|m| ToolFailure { message: m, remedy: "Retry; if it keeps failing, clear the map cache.".into(), offline: false }),
                (_, err) => Err(failure_of(err, &ended)),
            };
            let _ = std::fs::remove_file(&out);
            let _ = tx.send(AreaEvent::ViewportDone { id, result });
        });
        self.viewport_cancel = Some(cancel);
    }

    fn cancel_viewport(&mut self) {
        if let Some(c) = self.viewport_cancel.take() {
            c.store(true, Ordering::SeqCst);
        }
    }

    fn start_hillshade(&mut self, req: &HillshadeRequest) {
        if let Some(c) = self.hillshade_cancel.take() {
            c.store(true, Ordering::SeqCst);
        }
        let out = self.scratch("hillshade.png");
        let mut args: Vec<String> = vec![
            "hillshade".into(),
            "--bbox".into(),
            bbox_arg(req.bbox),
            "--size-px".into(),
            req.size_px.to_string(),
            "--out".into(),
            out.display().to_string(),
            "--progress".into(),
            "json".into(),
            "--watch-stdin".into(),
        ];
        args.extend(self.common(&self.cache_dir));
        let bbox = req.bbox;
        self.hillshade_cancel = Some(self.spawn_job(move |exe, tx, cancel| {
            let _ = std::fs::create_dir_all(out.parent().unwrap_or(Path::new(".")));
            let mut error = None;
            let ended = run_process(exe, &args, cancel, |line| {
                if let Some(ProgressLine::Error { message, remedy, .. }) = parse_progress_line(line) {
                    error = Some((message, remedy));
                }
            });
            if matches!(&ended, Ok(e) if e.cancelled) {
                return;
            }
            let result = match (&ended, error) {
                (Ok(e), None) if e.code == Some(0) => decode_png(&out).map_err(|m| ToolFailure { message: m, remedy: String::new(), offline: false }),
                (_, err) => Err(failure_of(err, &ended)),
            };
            let _ = std::fs::remove_file(&out);
            let _ = tx.send(AreaEvent::Hillshade { bbox, result });
        }));
    }

    fn start_build(&mut self, req: &BuildRequest) {
        let out = self.areas_dir.join(&req.id);
        let build_cache = self.cache_dir.join("build").join(&req.id);
        let mut args: Vec<String> = vec![
            "build".into(),
            "--id".into(),
            req.id.clone(),
            "--title".into(),
            req.title.clone(),
            "--bbox".into(),
            req.rect.bbox_arg(),
            "--out".into(),
            out.display().to_string(),
            "--progress".into(),
            "json".into(),
            "--watch-stdin".into(),
        ];
        args.extend(self.common(&build_cache));
        let areas = self.areas_dir.clone();
        let id = req.id.clone();
        self.build_cancel = Some(self.spawn_job(move |exe, tx, cancel| {
            let _ = std::fs::create_dir_all(&areas);
            let mut closed = false;
            let ended = run_process(exe, &args, cancel, |line| {
                if let Some(l) = parse_progress_line(line) {
                    closed |= matches!(l, ProgressLine::Done { .. } | ProgressLine::Error { .. });
                    let _ = tx.send(AreaEvent::Build(l));
                }
            });
            if !closed {
                // Killed or crashed: leave no partial pack (the tool builds in a hidden sibling folder).
                if let Ok(rd) = std::fs::read_dir(&areas) {
                    for e in rd.filter_map(Result::ok) {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if name.starts_with('.') && name.contains(&id) {
                            let _ = std::fs::remove_dir_all(e.path());
                        }
                    }
                }
                let f = failure_of(None, &ended);
                let _ = tx.send(AreaEvent::BuildEnded { message: f.message, remedy: f.remedy });
            }
        }));
    }

    fn cancel_build(&mut self) {
        if let Some(c) = &self.build_cancel {
            c.store(true, Ordering::SeqCst);
        }
    }

    fn cache_status(&mut self) {
        let mut args: Vec<String> = vec!["cache".into(), "status".into(), "--json".into()];
        args.extend(self.common(&self.cache_dir));
        self.spawn_json_job(args, None);
    }

    fn cache_clear(&mut self) {
        let args: Vec<String> = vec!["cache".into(), "clear".into(), "--cache-dir".into(), self.cache_dir.display().to_string()];
        self.spawn_json_job(args, Some(self.common_status_args()));
    }

    fn poll(&mut self) -> Vec<AreaEvent> {
        self.rx.try_iter().collect()
    }

    fn busy(&self) -> bool {
        self.running.load(Ordering::SeqCst) > 0
    }

    fn set_repaint(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.wake = Some(wake);
    }
}

impl ProcessAreaService {
    fn common_status_args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["cache".into(), "status".into(), "--json".into()];
        a.extend(self.common(&self.cache_dir));
        a
    }

    /// Run a `cache` command; for `clear` (`then_status` given) the message line is kept as the
    /// note and the status is read afterwards.
    fn spawn_json_job(&mut self, args: Vec<String>, then_status: Option<Vec<String>>) {
        self.spawn_job(move |exe, tx, cancel| {
            let note = if then_status.is_some() {
                let mut lines = Vec::new();
                let _ = run_process(exe, &args, cancel, |l| lines.push(l.to_owned()));
                lines.last().cloned()
            } else {
                None
            };
            let status_args = then_status.unwrap_or(args);
            let mut text = String::new();
            let ended = run_process(exe, &status_args, cancel, |l| {
                text.push_str(l);
                text.push('\n');
            });
            let result = match ended {
                Ok(e) if e.code == Some(0) => serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| Some((v.get("total_bytes")?.as_u64()?, v.get("cap_bytes")?.as_u64()? / 1_048_576)))
                    .ok_or_else(|| ToolFailure { message: "The map cache status could not be read.".into(), remedy: "Update gor-area.".into(), offline: false }),
                other => Err(failure_of(None, &other)),
            };
            let _ = tx.send(AreaEvent::Cache { result, note });
        });
    }
}

// ---------------------------------------------------------------------------------------------
// The fake
// ---------------------------------------------------------------------------------------------

/// What a [`FakeAreaService`] saw and what it will answer.
#[cfg(test)]
#[derive(Default)]
pub struct FakeState {
    pub problem: Option<ToolFailure>,
    pub viewports: Vec<ViewportRequest>,
    pub hillshades: Vec<HillshadeRequest>,
    pub builds: Vec<BuildRequest>,
    pub viewport_cancels: u32,
    pub build_cancels: u32,
    pub status_calls: u32,
    pub clear_calls: u32,
    pub events: Vec<AreaEvent>,
    pub busy: bool,
}

/// A scripted service for tests: records what was asked and returns queued events. Clones share
/// one state, so a test keeps a handle after boxing the service into the app.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct FakeAreaService(pub Arc<Mutex<FakeState>>);

#[cfg(test)]
impl FakeAreaService {
    pub fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.0.lock().unwrap()
    }
}

#[cfg(test)]
impl AreaService for FakeAreaService {
    fn check(&mut self) -> Result<(), ToolFailure> {
        self.state().problem.clone().map_or(Ok(()), Err)
    }
    fn start_viewport(&mut self, req: &ViewportRequest) {
        self.state().viewports.push(req.clone());
    }
    fn cancel_viewport(&mut self) {
        self.state().viewport_cancels += 1;
    }
    fn start_hillshade(&mut self, req: &HillshadeRequest) {
        self.state().hillshades.push(req.clone());
    }
    fn start_build(&mut self, req: &BuildRequest) {
        self.state().builds.push(req.clone());
    }
    fn cancel_build(&mut self) {
        self.state().build_cancels += 1;
    }
    fn cache_status(&mut self) {
        self.state().status_calls += 1;
    }
    fn cache_clear(&mut self) {
        self.state().clear_calls += 1;
    }
    fn poll(&mut self) -> Vec<AreaEvent> {
        std::mem::take(&mut self.state().events)
    }
    fn busy(&self) -> bool {
        self.0.lock().unwrap().busy
    }
}
