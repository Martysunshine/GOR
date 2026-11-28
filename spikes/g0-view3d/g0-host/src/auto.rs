//! `--auto`: the unattended measurement script. Runs on its own thread as straight-line code;
//! anything that needs the UI thread (DPI change, synthetic click, screenshot, close) is posted
//! as a [`UiAction`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;
use g0_proto::wire::FRAME_HEAD_LEN;
use g0_proto::{Camera, DebugOp, FrameHead, PickHit, Request, Response, terrain};
use serde_json::{Map, Value, json};

use crate::app::{ClickOutcome, UiAction, UiBridge, UiStats};
use crate::link::{FrameSample, Link, Pose, Status, Transport};
use crate::win;

pub struct AutoOptions {
    pub seconds: f64,
    /// Suffix for the output files (`""` or `"_name"`).
    pub tag: String,
    pub out_dir: PathBuf,
    /// Frame sizes to measure; the first is the primary one.
    pub sizes: Vec<(u32, u32)>,
    /// Skip the functional checks, only measure frame rates.
    pub bench_only: bool,
    /// Measure every size with every transport, not just the primary combination.
    pub matrix: bool,
    pub idle_seconds: f64,
    pub expect_fault: Option<String>,
}

pub fn spawn(link: Link, bridge: UiBridge, ctx: egui::Context, options: AutoOptions, exit_code: Arc<AtomicI32>) {
    std::thread::Builder::new()
        .name("auto-script".into())
        .spawn(move || {
            let mut script = Script { link, bridge, ctx, options, report: Map::new(), problems: Vec::new() };
            let code = script.run();
            exit_code.store(code, Ordering::SeqCst);
            script.ui(UiAction::Close);
        })
        .expect("spawn auto script");
}

struct Script {
    link: Link,
    bridge: UiBridge,
    ctx: egui::Context,
    options: AutoOptions,
    report: Map<String, Value>,
    problems: Vec<String>,
}

/// The worker went away in the middle of a step.
struct Unavailable;

fn stats(values: &[f64]) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let pick = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    let r = |v: f64| (v * 1000.0).round() / 1000.0;
    json!({ "n": sorted.len(), "mean": r(mean), "p50": r(pick(0.5)), "p95": r(pick(0.95)), "min": r(sorted[0]), "max": r(sorted[sorted.len() - 1]) })
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() { f64::NAN } else { values.iter().sum::<f64>() / values.len() as f64 }
}

fn pick_json(hit: &Option<PickHit>) -> Value {
    match hit {
        Some(h) => json!({ "body": h.body, "geom": h.geom, "body_id": h.body_id, "geom_id": h.geom_id, "point": h.point }),
        None => json!({ "body": null, "geom": null }),
    }
}

/// The still view used for the pick checks and the final screenshot: 20 m from the drone, which
/// hovers beside the building so that both are in the picture.
fn pick_pose() -> Pose {
    let b = terrain::BUILDING_XY;
    let roof = terrain::height(b[0], b[1]) + 2.0 * terrain::BUILDING_HALF[2];
    let drone = [b[0] - 18.0, b[1] + 10.0, roof + 5.0];
    Pose { camera: Camera { lookat: drone, distance: 20.0, azimuth: 20.0, elevation: -15.0 }, drone }
}

fn building_centre() -> [f64; 3] {
    let b = terrain::BUILDING_XY;
    [b[0], b[1], terrain::height(b[0], b[1]) + terrain::BUILDING_HALF[2]]
}

pub fn save_rgb_png(path: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
    save_png(path, width, height, rgb, png::ColorType::Rgb)
}

fn save_png(path: &Path, width: u32, height: u32, data: &[u8], color: png::ColorType) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|e| format!("png header: {e}"))?;
    writer.write_image_data(data).map_err(|e| format!("png data: {e}"))
}

impl Script {
    fn ui(&self, action: UiAction) {
        self.bridge.actions.lock().unwrap().push_back(action);
        self.ctx.request_repaint();
    }

    fn path(&self, stem: &str, extension: &str) -> PathBuf {
        self.options.out_dir.join(format!("{stem}{}.{extension}", self.options.tag))
    }

    fn problem(&mut self, text: impl Into<String>) {
        let text = text.into();
        eprintln!("[auto] PROBLEM: {text}");
        self.problems.push(text);
    }

    fn sleep_watching(&self, duration: Duration) -> Result<(), Unavailable> {
        let end = Instant::now() + duration;
        while Instant::now() < end {
            if matches!(self.link.status(), Status::Unavailable(_)) {
                return Err(Unavailable);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    fn wait_ready(&self, timeout: Duration) -> Result<(), Unavailable> {
        let end = Instant::now() + timeout;
        loop {
            match self.link.status() {
                Status::Ready => return Ok(()),
                Status::Unavailable(_) => return Err(Unavailable),
                Status::Starting if Instant::now() > end => return Err(Unavailable),
                Status::Starting => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn call(&self, request: Request) -> Result<Response, Unavailable> {
        self.link.call(request).map_err(|_| Unavailable)
    }

    fn screenshot(&mut self, stem: &str) -> Option<PathBuf> {
        let (tx, rx) = mpsc::channel();
        self.ui(UiAction::Screenshot(tx));
        // The screenshot is taken on the frame after the command: keep the UI painting.
        let end = Instant::now() + Duration::from_secs(8);
        let image = loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(image) => break image,
                Err(_) if Instant::now() > end => {
                    self.problem("no screenshot arrived within 8 s (is the window visible?)");
                    return None;
                }
                Err(_) => self.ctx.request_repaint(),
            }
        };
        let path = self.path(stem, "png");
        match save_png(&path, image.size[0] as u32, image.size[1] as u32, image.as_raw(), png::ColorType::Rgba) {
            Ok(()) => {
                eprintln!("[auto] saved {} ({}x{})", path.display(), image.size[0], image.size[1]);
                Some(path)
            }
            Err(e) => {
                self.problem(e);
                None
            }
        }
    }

    fn take_ui_stats(&self) -> UiStats {
        let mut stats = self.bridge.stats.lock().unwrap();
        let taken = UiStats {
            tex_set_ms: std::mem::take(&mut stats.tex_set_ms),
            cpu_with_upload_ms: std::mem::take(&mut stats.cpu_with_upload_ms),
            cpu_without_upload_ms: std::mem::take(&mut stats.cpu_without_upload_ms),
            presented: std::mem::take(&mut stats.presented),
            ui_frames: stats.ui_frames,
            focus_lost_events: stats.focus_lost_events,
            focus_lost_to: stats.focus_lost_to.clone(),
            focused: stats.focused,
            pixels_per_point: stats.pixels_per_point,
            native_pixels_per_point: stats.native_pixels_per_point,
            image_rect_points: stats.image_rect_points,
            wgpu_adapter: stats.wgpu_adapter.clone(),
            window_inner_size_points: stats.window_inner_size_points,
        };
        taken
    }

    fn take_samples(&self) -> Vec<FrameSample> {
        std::mem::take(&mut self.link.shared.lock().unwrap().samples)
    }

    fn cpu_now(&self) -> (Option<f64>, Option<f64>) {
        self.link.sample_child();
        (win::own_cpu_seconds(), self.link.shared.lock().unwrap().child_cpu_seconds)
    }

    /// Lets the animation run for `seconds` at one size / transport and summarises it.
    fn bench(&mut self, size: (u32, u32), transport: Transport, seconds: f64) -> Result<Value, Unavailable> {
        self.link.set_transport(transport);
        self.link.set_size(size.0, size.1);
        self.link.set_flying(true);

        // Wait until frames of this size and transport actually arrive (the wrapper backend
        // has to start a new worker process for a new size).
        let end = Instant::now() + Duration::from_secs(150);
        loop {
            let (ok, soft) = {
                let s = self.link.shared.lock().unwrap();
                let ok = s.status == Status::Ready
                    && s.recent.back().is_some_and(|f| f.size == size && f.via_shm == (transport != Transport::Pipe));
                (ok, s.soft_error.clone())
            };
            if ok {
                break;
            }
            if let Some(message) = soft {
                self.problem(format!("{}x{} via {}: {message}", size.0, size.1, transport.name()));
                return Ok(json!({ "size": [size.0, size.1], "transport": transport.name(), "error": message }));
            }
            if matches!(self.link.status(), Status::Unavailable(_)) || Instant::now() > end {
                return Err(Unavailable);
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        self.sleep_watching(Duration::from_millis(600))?; // warm-up
        self.take_samples();
        self.take_ui_stats();
        let (host_cpu0, worker_cpu0) = self.cpu_now();
        let t0 = Instant::now();
        self.sleep_watching(Duration::from_secs_f64(seconds))?;
        let elapsed = t0.elapsed().as_secs_f64();
        let samples = self.take_samples();
        let ui = self.take_ui_stats();
        let (host_cpu1, worker_cpu1) = self.cpu_now();

        let column = |f: fn(&FrameSample) -> f64| samples.iter().map(f).collect::<Vec<_>>();
        let render = column(|s| s.render_ms);
        let split_available = render.iter().all(|&v| v >= 0.0);
        let upload_estimate = mean(&ui.cpu_with_upload_ms) - mean(&ui.cpu_without_upload_ms);
        let cpu_percent = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => json!(((b - a) / elapsed * 1000.0).round() / 10.0),
            _ => Value::Null,
        };
        let frame_mib = (size.0 as f64 * size.1 as f64 * 3.0) / (1024.0 * 1024.0);
        let result = json!({
            "size": [size.0, size.1],
            "transport": transport.name(),
            "frame_mib": (frame_mib * 100.0).round() / 100.0,
            "duration_s": (elapsed * 1000.0).round() / 1000.0,
            "frames_from_worker": samples.len(),
            "frames_shown": ui.presented.len(),
            "fps_from_worker": (samples.len() as f64 / elapsed * 10.0).round() / 10.0,
            "fps_shown": (ui.presented.len() as f64 / elapsed * 10.0).round() / 10.0,
            "worker_scene_sync_ms": stats(&column(|s| s.sync_ms)),
            "worker_render_ms": if split_available { stats(&render) } else { json!("not separable: MjRenderer::render() renders and reads back in one call") },
            "worker_readback_ms": stats(&column(|s| s.readback_ms)),
            "worker_readback_includes_render": !split_available,
            "worker_total_ms": stats(&column(|s| s.handle_ms)),
            "transfer_ms": stats(&column(|s| s.transfer_ms)),
            "host_rgb_to_rgba_ms": stats(&column(|s| s.convert_ms)),
            "roundtrip_ms": stats(&column(|s| s.roundtrip_ms)),
            "host_texture_set_call_ms": stats(&ui.tex_set_ms),
            "host_ui_frame_cpu_ms_with_upload": stats(&ui.cpu_with_upload_ms),
            "host_ui_frame_cpu_ms_without_upload": stats(&ui.cpu_without_upload_ms),
            "host_texture_upload_ms_estimate": if upload_estimate.is_finite() { json!((upload_estimate * 1000.0).round() / 1000.0) } else { Value::Null },
            "host_cpu_percent_of_one_core": cpu_percent(host_cpu0, host_cpu1),
            "worker_cpu_percent_of_one_core": cpu_percent(worker_cpu0, worker_cpu1),
        });
        eprintln!(
            "[auto] {}x{} {}: {:.1} fps from worker, {:.1} fps shown",
            size.0,
            size.1,
            transport.name(),
            samples.len() as f64 / elapsed,
            ui.presented.len() as f64 / elapsed
        );
        Ok(result)
    }

    fn click(&self, norm: [f64; 2]) -> Result<ClickOutcome, String> {
        let (tx, rx) = mpsc::channel();
        self.ui(UiAction::Click { norm, reply: tx });
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            match rx.recv_timeout(Duration::from_millis(30)) {
                Ok(outcome) => return outcome,
                Err(_) if Instant::now() > end => return Err("the synthetic click was never processed".into()),
                Err(_) => self.ctx.request_repaint(),
            }
        }
    }

    fn set_pixels_per_point(&self, ppp: f32) {
        let (tx, rx) = mpsc::channel();
        self.ui(UiAction::SetPixelsPerPoint(ppp, tx));
        let end = Instant::now() + Duration::from_secs(5);
        while rx.recv_timeout(Duration::from_millis(30)).is_err() && Instant::now() < end {
            self.ctx.request_repaint();
        }
    }

    fn inline_frame(&self, pose: Pose, size: (u32, u32)) -> Result<(FrameHead, Vec<u8>), Unavailable> {
        let request =
            Request::Render { width: size.0, height: size.1, flags: 0, camera: pose.camera, drone_pos: pose.drone, tick: 0 };
        match self.call(request)? {
            Response::Frame { head, payload } => Ok((head, payload[FRAME_HEAD_LEN..].to_vec())),
            _ => Err(Unavailable),
        }
    }

    fn pick_checks(&mut self, size: (u32, u32)) -> Result<Value, Unavailable> {
        let pose = pick_pose();
        let aspect = size.0 as f64 / size.1 as f64;
        self.link.render_once(pose).map_err(|_| Unavailable)?;
        let building = pose.camera.project(building_centre(), aspect);
        let Some(building) = building.filter(|p| (0.05..0.95).contains(&p[0]) && (0.05..0.95).contains(&p[1])) else {
            self.problem("the building does not project inside the pick-test image");
            return Ok(Value::Null);
        };
        // (label, where, acceptable bodies/geoms)
        let targets: [(&str, [f64; 2], &[&str]); 4] = [
            ("image centre", [0.5, 0.5], &["drone"]),
            ("bottom-left corner", [0.02, 0.98], &["terrain", "none"]),
            ("top-right corner", [0.98, 0.02], &["terrain", "none"]),
            ("building (host-projected centre)", building, &["building"]),
        ];

        // Reference: straight over the protocol, no UI involved.
        let mut direct = Vec::new();
        for (label, norm, _) in &targets {
            let hit = match self.call(Request::Pick { norm_x: norm[0], norm_y: norm[1] })? {
                Response::Pick(hit) => hit,
                _ => None,
            };
            direct.push(json!({ "target": label, "norm_top_left": norm, "hit": pick_json(&hit) }));
        }

        let native = self.bridge.stats.lock().unwrap().native_pixels_per_point.unwrap_or(1.0);
        let mut by_scale = Vec::new();
        let mut hits_by_scale: Vec<Vec<Option<PickHit>>> = Vec::new();
        for ppp in [1.0f32, 2.0, 1.5] {
            self.set_pixels_per_point(ppp);
            let mut rows = Vec::new();
            let mut hits = Vec::new();
            for (label, norm, accept) in &targets {
                match self.click(*norm) {
                    Ok(outcome) => {
                        let hit = outcome.pick.clone().unwrap_or(None);
                        let what = hit.as_ref().map_or("none".to_owned(), |h| if h.body == "world" { h.geom.clone() } else { h.body.clone() });
                        let ok = accept.contains(&what.as_str());
                        if !ok {
                            self.problem(format!("pick '{label}' at pixels_per_point {ppp}: got '{what}', expected one of {accept:?}"));
                        }
                        let dx = (outcome.norm_from_egui[0] - norm[0]).abs() * size.0 as f64;
                        let dy = (outcome.norm_from_egui[1] - norm[1]).abs() * size.1 as f64;
                        rows.push(json!({
                            "target": label,
                            "norm_requested": norm,
                            "norm_from_egui_click": outcome.norm_from_egui,
                            "click_error_frame_px": [dx, dy],
                            "image_rect_points": outcome.image_rect_points,
                            "pixels_per_point": outcome.pixels_per_point,
                            "hit": pick_json(&hit),
                            "as_expected": ok,
                            "error": outcome.pick.err(),
                        }));
                        hits.push(hit);
                    }
                    Err(e) => {
                        self.problem(format!("click '{label}' at pixels_per_point {ppp}: {e}"));
                        rows.push(json!({ "target": label, "error": e }));
                        hits.push(None);
                    }
                }
            }
            by_scale.push(json!({ "pixels_per_point": ppp, "picks": rows }));
            hits_by_scale.push(hits);
        }
        self.set_pixels_per_point(native);

        // Same thing hit at every scale, and how far apart the world points are.
        let mut identical = true;
        let mut max_point_delta = 0.0f64;
        for target in 0..targets.len() {
            let first = &hits_by_scale[0][target];
            for hits in &hits_by_scale[1..] {
                match (first, &hits[target]) {
                    (Some(a), Some(b)) => {
                        identical &= a.body == b.body && a.geom == b.geom;
                        for k in 0..3 {
                            max_point_delta = max_point_delta.max((a.point[k] - b.point[k]).abs());
                        }
                    }
                    (None, None) => {}
                    _ => identical = false,
                }
            }
        }
        if !identical {
            self.problem("picks differ between pixels_per_point settings");
        }
        Ok(json!({
            "pose": { "lookat": pose.camera.lookat, "distance": pose.camera.distance, "azimuth": pose.camera.azimuth, "elevation": pose.camera.elevation, "drone": pose.drone },
            "frame_size": [size.0, size.1],
            "native_pixels_per_point": native,
            "direct_protocol_picks": direct,
            "ui_click_picks": by_scale,
            "same_object_at_every_scale": identical,
            "max_world_point_difference_between_scales_m": max_point_delta,
        }))
    }

    fn height_checks(&mut self) -> Result<Value, Unavailable> {
        let n = 193;
        let node = |r: usize, c: usize| terrain::node_xy(n, r, c);
        let step = terrain::TILE_M / (n - 1) as f64;
        let inside = [node(100, 130)[0] + 0.3 * step, node(100, 130)[1] + 0.6 * step];
        let points = vec![
            ("hill peak (node 144,144)", terrain::HILL_CENTRE, true),
            ("valley floor (node 48,48)", terrain::VALLEY_CENTRE, true),
            ("node (10,20)", node(10, 20), true),
            ("node (191,3)", node(191, 3), true),
            ("node (5,186)", node(5, 186), true),
            ("inside cell (100,130) at u=0.3 v=0.6", inside, false),
        ];
        let Response::Heights(probes) = self.call(Request::ProbeHeights { points: points.iter().map(|p| p.1).collect() })? else {
            return Err(Unavailable);
        };
        let mut rows = Vec::new();
        let mut worst_node_vs_stored = 0.0f64;
        let mut worst_node_vs_generator = 0.0f64;
        for ((label, [x, y], is_node), probe) in points.iter().zip(&probes) {
            let exact = terrain::height(*x, *y);
            let stored = terrain::denormalise(terrain::normalise(exact));
            if *is_node {
                worst_node_vs_stored = worst_node_vs_stored.max((probe.hfield_z - stored).abs());
                worst_node_vs_generator = worst_node_vs_generator.max((probe.hfield_z - exact).abs());
            }
            rows.push(json!({
                "point": label, "x": x, "y": y,
                "generator_f64_m": exact,
                "generator_as_stored_f32_m": stored,
                "mj_rayHfield_m": probe.hfield_z,
                "mj_ray_m": probe.ray_z,
                "mj_ray_geom": probe.ray_geom,
                "rayHfield_minus_generator_m": probe.hfield_z - exact,
                "triangle_split_sw_ne_m": terrain::triangulated_height(n, *x, *y, true),
                "triangle_split_nw_se_m": terrain::triangulated_height(n, *x, *y, false),
            }));
        }
        if worst_node_vs_stored > 1e-9 {
            self.problem(format!("sample nodes are not exact: {worst_node_vs_stored:e} m"));
        }
        Ok(json!({
            "probes": rows,
            "max_node_error_vs_f32_stored_value_m": worst_node_vs_stored,
            "max_node_error_vs_f64_generator_m": worst_node_vs_generator,
        }))
    }

    fn depth_check(&mut self) -> Result<Value, Unavailable> {
        let mut passes = Map::new();
        let mut orientation_checked = false;
        // Pass 1: the model's own near plane (0.3 m). Pass 2: near plane tightened to 2000 m, which
        // is what a 24-bit depth buffer needs to resolve metres at 4.5 km (raw backend only).
        for (label, near_m) in [("near_0.3m_model_default", 0.0), ("near_2000m_override", 2000.0)] {
            let reply = self.call(Request::DepthTopDown { grid: 48, eye_height: 4500.0, near_m })?;
            let Response::Depth { render_ms, eye, grid, samples } = reply else {
                passes.insert(label.into(), json!({ "error": format!("{reply:?}") }));
                continue;
            };
            // Quadrants in world coordinates: x east, y north.
            let mut quadrants = [("NE", 0.0, 0usize), ("NW", 0.0, 0), ("SW", 0.0, 0), ("SE", 0.0, 0)];
            let mut errors = Vec::new();
            let mut highest: Option<[f32; 3]> = None;
            let mut lowest: Option<[f32; 3]> = None;
            let limit = terrain::HALF_TILE_M as f32 - 40.0;
            for s in samples.iter().filter(|s| s.z.is_finite() && s.x.abs() < limit && s.y.abs() < limit) {
                let q = match (s.x >= 0.0, s.y >= 0.0) {
                    (true, true) => 0,
                    (false, true) => 1,
                    (false, false) => 2,
                    (true, false) => 3,
                };
                quadrants[q].1 += s.z as f64;
                quadrants[q].2 += 1;
                errors.push((s.z as f64 - terrain::height(s.x as f64, s.y as f64)).abs());
                if highest.is_none_or(|h| s.z > h[2]) {
                    highest = Some([s.x, s.y, s.z]);
                }
                if lowest.is_none_or(|l| s.z < l[2]) {
                    lowest = Some([s.x, s.y, s.z]);
                }
            }
            let means: Vec<(&str, f64)> = quadrants.iter().map(|(name, sum, n)| (*name, sum / (*n).max(1) as f64)).collect();
            let highest_quadrant = means.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|m| m.0).unwrap_or("?");
            let lowest_quadrant = means.iter().min_by(|a, b| a.1.total_cmp(&b.1)).map(|m| m.0).unwrap_or("?");
            if !orientation_checked && (highest_quadrant != "NE" || lowest_quadrant != "SW") {
                self.problem(format!("orientation: highest quadrant {highest_quadrant}, lowest {lowest_quadrant} (expected NE / SW)"));
            }
            orientation_checked = true;
            passes.insert(
                label.into(),
                json!({
                    "eye": eye,
                    "grid": grid,
                    "render_ms": render_ms,
                    "samples_on_tile": errors.len(),
                    "quadrant_mean_height_m": means.iter().map(|(n, m)| ((*n).to_owned(), json!((m * 100.0).round() / 100.0))).collect::<Map<_, _>>(),
                    "highest_quadrant": highest_quadrant,
                    "lowest_quadrant": lowest_quadrant,
                    "highest_sample_xyz": highest,
                    "lowest_sample_xyz": lowest,
                    "expected_hill_xy": terrain::HILL_CENTRE,
                    "expected_valley_xy": terrain::VALLEY_CENTRE,
                    "abs_height_error_vs_generator_m": stats(&errors),
                }),
            );
        }
        Ok(Value::Object(passes))
    }

    fn edit_check(&mut self, size: (u32, u32)) -> Result<Value, Unavailable> {
        // Looks north across the 40x40-sample (640 m) patch that gets raised.
        let pose = Pose {
            camera: Camera { lookat: [224.0, -256.0, 0.0], distance: 1700.0, azimuth: 90.0, elevation: -38.0 },
            drone: fly_parking(),
        };
        let inside = terrain::node_xy(193, 60, 110);
        let probe = |script: &Self| -> Result<f64, Unavailable> {
            match script.call(Request::ProbeHeights { points: vec![inside] })? {
                Response::Heights(h) => Ok(h[0].hfield_z),
                _ => Err(Unavailable),
            }
        };
        let (_, before) = self.inline_frame(pose, size)?;
        let z0 = probe(self)?;

        let t = Instant::now();
        let Response::EditAck { edit_ms, upload_ms } =
            self.call(Request::EditHfield { row0: 40, col0: 90, rows: 40, cols: 40, delta_m: 40.0 })?
        else {
            return Err(Unavailable);
        };
        let ack_roundtrip_ms = t.elapsed().as_secs_f64() * 1000.0;
        let (head, after) = self.inline_frame(pose, size)?;
        let edit_to_frame_in_host_ms = t.elapsed().as_secs_f64() * 1000.0;
        let z1 = probe(self)?;
        let changed = before.chunks_exact(3).zip(after.chunks_exact(3)).filter(|(a, b)| a != b).count();
        let _ = save_rgb_png(&self.path("g0_edit_before", "png"), size.0, size.1, &before);
        let _ = save_rgb_png(&self.path("g0_edit_after", "png"), size.0, size.1, &after);
        // Show the edited terrain in the window too.
        let _ = self.link.render_once(pose);

        // Timing only: raise and lower the same patch a few more times.
        let (mut edits, mut uploads) = (vec![edit_ms as f64], vec![upload_ms as f64]);
        for i in 0..10 {
            let delta_m = if i % 2 == 0 { -5.0 } else { 5.0 };
            if let Response::EditAck { edit_ms, upload_ms } =
                self.call(Request::EditHfield { row0: 40, col0: 90, rows: 40, cols: 40, delta_m })?
            {
                edits.push(edit_ms as f64);
                uploads.push(upload_ms as f64);
            }
        }
        if (z1 - z0 - 40.0).abs() > 1e-3 {
            self.problem(format!("edit: height went {z0} -> {z1}, expected +40 m"));
        }
        if changed < 2000 {
            self.problem(format!("edit not visible: only {changed} pixels changed"));
        }
        Ok(json!({
            "patch_samples": [40, 40],
            "delta_m": 40.0,
            "height_before_m": z0,
            "height_after_m": z1,
            "pixels_changed": changed,
            "write_samples_ms": stats(&edits),
            "reupload_hfield_ms": stats(&uploads),
            "edit_request_roundtrip_ms": ack_roundtrip_ms,
            "next_frame_worker_ms": head.handle_ms,
            "edit_sent_to_new_frame_received_ms": edit_to_frame_in_host_ms,
            "before_png": self.path("g0_edit_before", "png"),
            "after_png": self.path("g0_edit_after", "png"),
        }))
    }

    fn rebuild_check(&mut self, size: (u32, u32)) -> Result<Value, Unavailable> {
        let pose = fly_view();
        let mut rows = Vec::new();
        for samples in [129u32, 193, 257, 513, 1025] {
            let (mut compile, mut fill, mut data, mut upload, mut total, mut first_frame) = (vec![], vec![], vec![], vec![], vec![], vec![]);
            // Alternate with another size so that every rebuild really changes the model.
            let repeats = if samples >= 513 { 2 } else { 4 };
            for _ in 0..repeats {
                self.call(Request::RebuildScene { samples: if samples == 193 { 161 } else { 193 } })?;
                let t = Instant::now();
                let Response::RebuildAck { compile_ms, fill_ms, data_ms, upload_ms, .. } = self.call(Request::RebuildScene { samples })? else {
                    return Err(Unavailable);
                };
                total.push(t.elapsed().as_secs_f64() * 1000.0);
                let (head, _) = self.inline_frame(pose, size)?;
                compile.push(compile_ms as f64);
                fill.push(fill_ms as f64);
                data.push(data_ms as f64);
                upload.push(upload_ms as f64);
                first_frame.push(head.handle_ms as f64);
            }
            // Edit re-upload cost grows with the whole field, not with the patch.
            let mut edit_upload = vec![];
            for i in 0..6 {
                if let Response::EditAck { upload_ms, .. } =
                    self.call(Request::EditHfield { row0: 40, col0: 90, rows: 40, cols: 40, delta_m: if i % 2 == 0 { 2.0 } else { -2.0 } })?
                {
                    edit_upload.push(upload_ms as f64);
                }
            }
            // Same size again: the model layout is unchanged.
            let t = Instant::now();
            let same = self.call(Request::RebuildScene { samples })?;
            let same_total = t.elapsed().as_secs_f64() * 1000.0;
            rows.push(json!({
                "hfield_samples": [samples, samples],
                "compile_xml_ms": stats(&compile),
                "fill_hfield_ms": stats(&fill),
                "make_data_ms": stats(&data),
                "gpu_upload_ms": stats(&upload),
                "request_roundtrip_ms": stats(&total),
                "first_frame_after_ms": stats(&first_frame),
                "edit_40x40_reupload_ms": stats(&edit_upload),
                "same_layout_rebuild": format!("{same:?}"),
                "same_layout_roundtrip_ms": same_total,
            }));
        }
        self.call(Request::RebuildScene { samples: 193 })?;
        Ok(Value::Array(rows))
    }

    fn resize_check(&mut self, primary: (u32, u32)) -> Result<Value, Unavailable> {
        let pose = pick_pose();
        let mut rows = Vec::new();
        for size in [(640u32, 400u32), (1001, 701), (1920, 1080), (2560, 1440), primary] {
            let starts_before = self.link.shared.lock().unwrap().session.spawn_count;
            let t = Instant::now();
            self.link.set_size(size.0, size.1);
            // In the wrapper backend this is a worker restart: wait for it.
            std::thread::sleep(Duration::from_millis(30));
            if self.wait_ready(Duration::from_secs(150)).is_err() {
                return Err(Unavailable);
            }
            let first = self.link.render_once(pose);
            let first_ms = t.elapsed().as_secs_f64() * 1000.0;
            let second = self.link.render_once(pose);
            let centre = match self.call(Request::Pick { norm_x: 0.5, norm_y: 0.5 })? {
                Response::Pick(hit) => hit.map(|h| h.body),
                _ => None,
            };
            let session = self.link.shared.lock().unwrap().session.clone();
            let restarted = session.spawn_count != starts_before;
            if first.is_err() || centre.as_deref() != Some("drone") {
                self.problem(format!("resize to {}x{}: first={first:?} centre pick={centre:?}", size.0, size.1));
            }
            rows.push(json!({
                "size": [size.0, size.1],
                "ok": first.is_ok(),
                "error": first.as_ref().err(),
                "worker_restarted": restarted,
                "size_change_to_first_frame_ms": first_ms,
                "first_frame_worker_ms": first.as_ref().ok().map(|h| h.handle_ms),
                "next_frame_worker_ms": second.as_ref().ok().map(|h| h.handle_ms),
                "centre_pick": centre,
                "spawn_to_hello_ms": if restarted { json!(session.spawn_to_hello_ms) } else { Value::Null },
            }));
        }
        Ok(Value::Array(rows))
    }

    fn idle_check(&mut self) -> Result<Value, Unavailable> {
        self.link.set_flying(false);
        self.sleep_watching(Duration::from_millis(700))?;
        let frames0 = self.link.shared.lock().unwrap().frames_delivered;
        let ui0 = self.bridge.stats.lock().unwrap().ui_frames;
        let (host0, worker0) = self.cpu_now();
        let t = Instant::now();
        self.sleep_watching(Duration::from_secs_f64(self.options.idle_seconds))?;
        let (host1, worker1) = self.cpu_now();
        let elapsed = t.elapsed().as_secs_f64();
        let frames1 = self.link.shared.lock().unwrap().frames_delivered;
        let ui1 = self.bridge.stats.lock().unwrap().ui_frames;
        let memory = self.link.shared.lock().unwrap().child_memory;
        let percent = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => json!(((b - a) / elapsed * 10000.0).round() / 100.0),
            _ => Value::Null,
        };
        Ok(json!({
            "duration_s": elapsed,
            "worker_frames_rendered": frames1 - frames0,
            "host_ui_frames": ui1 - ui0,
            "host_cpu_percent_of_one_core": percent(host0, host1),
            "worker_cpu_percent_of_one_core": percent(worker0, worker1),
            "worker_cpu_seconds_used": match (worker0, worker1) { (Some(a), Some(b)) => json!(b - a), _ => Value::Null },
            "worker_working_set_mib": memory.map(|m| m.0 as f64 / 1048576.0),
            "worker_peak_working_set_mib": memory.map(|m| m.1 as f64 / 1048576.0),
            "worker_private_commit_mib": memory.map(|m| m.2 as f64 / 1048576.0),
        }))
    }

    fn worker_info(&self) -> Value {
        let s = self.link.shared.lock().unwrap();
        let Some(h) = &s.hello else { return Value::Null };
        json!({
            "backend": h.backend,
            "pid": h.pid,
            "gl_vendor": h.gl_vendor,
            "gl_renderer": h.gl_renderer,
            "gl_version": h.gl_version,
            "gl_profile": h.gl_profile,
            "glsl_version": h.glsl_version,
            "mujoco_version": h.mujoco_version,
            "hfield_samples": h.hfield_samples,
            "offscreen_buffer": [h.off_width, h.off_height],
            "offscreen_msaa_samples": h.off_samples,
            "scene_compile_ms": h.scene_compile_ms,
            "renderer_init_ms": h.renderer_init_ms,
            "notes": h.notes,
            "spawn_to_hello_ms": s.session.spawn_to_hello_ms,
            "os_process_start_ms": s.session.os_start_ms,
        })
    }

    fn failure_json(&self) -> Value {
        let s = self.link.shared.lock().unwrap();
        match &s.last_failure {
            Some(f) => json!({
                "message_shown": format!("3D unavailable: {}", f.reason),
                "reason": f.reason,
                "exit_code": f.exit_code,
                "exit_code_hex": f.exit_code.map(|c| format!("0x{c:08X}")),
                "detected_after_ms": f.detect_ms,
                "worker_stderr_tail": f.stderr_tail,
            }),
            None => json!({ "reason": match &s.status { Status::Unavailable(r) => r.clone(), other => format!("{other:?}") } }),
        }
    }

    /// The worker is unavailable: capture the message, then prove the app is alive and Retry works.
    fn unavailable_path(&mut self, was_ready: bool) -> i32 {
        let expected = self.options.expect_fault.is_some();
        self.report.insert("unavailable".into(), self.failure_json());
        self.report.insert("worker_was_ready_before_failing".into(), json!(was_ready));
        if !expected {
            self.problem("the worker became unavailable although no fault was injected");
        }

        // The UI must still be running frames while the worker is gone.
        let ui0 = self.bridge.stats.lock().unwrap().ui_frames;
        for _ in 0..20 {
            self.ctx.request_repaint();
            std::thread::sleep(Duration::from_millis(25));
        }
        let ui1 = self.bridge.stats.lock().unwrap().ui_frames;
        self.report.insert("app_alive_while_unavailable".into(), json!({ "ui_frames_in_500ms": ui1 - ui0, "alive": ui1 > ui0 }));
        if ui1 == ui0 {
            self.problem("the UI produced no frames while the worker was unavailable");
        }
        let shot = self.screenshot("g0_window");
        self.report.insert("window_png".into(), json!(shot));

        // Retry (what the button does), with the injected fault cleared.
        let t = Instant::now();
        self.link.retry(true);
        std::thread::sleep(Duration::from_millis(50));
        let recovered = self.wait_ready(Duration::from_secs(150)).is_ok();
        let mut retry = json!({ "worker_ready_again": recovered, "ready_after_ms": t.elapsed().as_secs_f64() * 1000.0 });
        if recovered {
            self.link.set_flying(true);
            let frames0 = self.link.shared.lock().unwrap().frames_delivered;
            let _ = self.sleep_watching(Duration::from_millis(1500));
            let frames1 = self.link.shared.lock().unwrap().frames_delivered;
            retry["frames_in_1500ms_after_retry"] = json!(frames1 - frames0);
            retry["worker"] = self.worker_info();
            let shot = self.screenshot("g0_window_after_retry");
            retry["window_png"] = json!(shot);
            if frames1 == frames0 {
                self.problem("no frames after Retry");
            }
        } else {
            self.problem("Retry did not bring the worker back");
            retry["failure"] = self.failure_json();
        }
        self.report.insert("retry".into(), retry);
        self.finish()
    }

    fn finish(&mut self) -> i32 {
        let ui = self.take_ui_stats();
        self.report.insert(
            "host".into(),
            json!({
                "wgpu_adapter": ui.wgpu_adapter,
                "pixels_per_point": ui.pixels_per_point,
                "native_pixels_per_point": ui.native_pixels_per_point,
                "window_inner_size_points": ui.window_inner_size_points,
                "window_focused_at_end": ui.focused,
                "focus_lost_events": ui.focus_lost_events,
                "focus_lost_to": ui.focus_lost_to.iter().map(|(pid, what)| json!({ "pid": pid, "is_a_worker": self.link.shared.lock().unwrap().worker_pids.contains(pid), "window": what })).collect::<Vec<_>>(),
                "worker_pids_started": self.link.shared.lock().unwrap().worker_pids.clone(),
                "ui_frames_total": ui.ui_frames,
                "worker_starts": self.link.shared.lock().unwrap().session.spawn_count,
            }),
        );
        self.report.insert("problems".into(), json!(self.problems));
        let code = if self.problems.is_empty() { 0 } else { 1 };
        self.report.insert("exit_code".into(), json!(code));
        let path = self.path("g0_report", "json");
        match serde_json::to_string_pretty(&Value::Object(self.report.clone())) {
            Ok(text) => {
                if let Err(e) = std::fs::write(&path, text) {
                    eprintln!("[auto] could not write {}: {e}", path.display());
                    return 2;
                }
                eprintln!("[auto] wrote {}", path.display());
            }
            Err(e) => {
                eprintln!("[auto] report serialisation failed: {e}");
                return 2;
            }
        }
        code
    }

    fn run(&mut self) -> i32 {
        let _ = std::fs::create_dir_all(&self.options.out_dir);
        let config = self.link.config.clone();
        self.report.insert("command_line".into(), json!(std::env::args().collect::<Vec<_>>()));
        self.report.insert(
            "configuration".into(),
            json!({
                "backend": config.backend,
                "transport": config.transport.name(),
                "primary_size": [config.size.0, config.size.1],
                "fault": config.fault,
                "auto_seconds": self.options.seconds,
                "hello_timeout_s": config.hello_timeout.as_secs_f64(),
                "render_timeout_s": config.render_timeout.as_secs_f64(),
            }),
        );

        if self.wait_ready(Duration::from_secs(150)).is_err() {
            return self.unavailable_path(false);
        }
        self.report.insert("worker".into(), self.worker_info());
        match self.measure_and_check() {
            Ok(()) => {}
            Err(Unavailable) => return self.unavailable_path(true),
        }
        if self.options.expect_fault.is_some() {
            self.problem("a fault was injected but the worker never became unavailable");
        }
        self.finish()
    }

    fn measure_and_check(&mut self) -> Result<(), Unavailable> {
        let primary = self.options.sizes[0];
        let primary_transport = self.link.config.transport;
        let raw = self.link.config.backend == "raw";

        // 1. The animated flight at the primary size: this is the headline frame rate.
        let mut runs = vec![self.bench(primary, primary_transport, self.options.seconds)?];
        if self.options.matrix {
            let short = self.options.seconds.min(4.0);
            let mut transports = vec![Transport::Pipe, Transport::Shm];
            if raw {
                transports.push(Transport::ShmDirect);
            }
            for &size in &self.options.sizes.clone() {
                for &transport in &transports {
                    if (size, transport) != (primary, primary_transport) {
                        runs.push(self.bench(size, transport, short)?);
                    }
                }
            }
        }
        self.report.insert("frame_rate".into(), Value::Array(runs));
        {
            let s = self.link.shared.lock().unwrap();
            let report = json!({
                "frames_compared": s.positions_checked,
                "frames_bit_identical": s.positions_bit_identical,
                "max_abs_difference_m": s.position_max_delta,
            });
            drop(s);
            self.report.insert("drone_position_sent_vs_read_back".into(), report);
        }

        // Back to the primary configuration, standing still.
        self.link.set_transport(primary_transport);
        self.link.set_size(primary.0, primary.1);
        self.link.set_flying(false);
        std::thread::sleep(Duration::from_millis(60));
        self.wait_ready(Duration::from_secs(150))?;

        if !self.options.bench_only {
            let picks = self.pick_checks(primary)?;
            self.report.insert("picking".into(), picks);
            let heights = self.height_checks()?;
            self.report.insert("terrain_heights".into(), heights);
            let depth = self.depth_check()?;
            self.report.insert("top_down_depth".into(), depth);
            let edit = self.edit_check(primary)?;
            self.report.insert("hfield_edit".into(), edit);
            let rebuild = self.rebuild_check(primary)?;
            self.report.insert("scene_rebuild".into(), rebuild);
            let resize = self.resize_check(primary)?;
            self.report.insert("resize".into(), resize);
            if let Response::DebugResult(text) = self.call(Request::Debug { op: DebugOp::SecondRenderer })? {
                self.report.insert("second_renderer_in_same_process".into(), json!(text));
            }
            let pid = self.link.shared.lock().unwrap().session.pid;
            // Give a non-pumping window time to be noticed (Windows flags it after 5 s).
            self.report.insert("worker_windows_seen_from_host".into(), win::probe_windows(pid));
        }

        if self.options.idle_seconds > 0.0 {
            let idle = self.idle_check()?;
            if !self.options.bench_only {
                let pid = self.link.shared.lock().unwrap().session.pid;
                self.report.insert("worker_windows_seen_from_host_after_idle".into(), win::probe_windows(pid));
            }
            self.report.insert("idle".into(), idle);
        }

        // 3. Final picture: the 20 m close-up, with a pick of the drone shown in the side panel.
        let pose = pick_pose();
        self.link.render_once(pose).map_err(|_| Unavailable)?;
        if !self.options.bench_only {
            let _ = self.click([0.5, 0.5]);
        }
        std::thread::sleep(Duration::from_millis(250));
        let (_, rgb) = self.inline_frame(pose, primary)?;
        let frame_path = self.path("g0_frame", "png");
        match save_rgb_png(&frame_path, primary.0, primary.1, &rgb) {
            Ok(()) => self.report.insert("frame_png".into(), json!(frame_path)),
            Err(e) => {
                self.problem(e);
                None
            }
        };
        let shot = self.screenshot("g0_window");
        self.report.insert("window_png".into(), json!(shot));
        Ok(())
    }
}

/// A place for the drone that is out of the way of the terrain checks.
fn fly_parking() -> [f64; 3] {
    [-1300.0, 1300.0, 150.0]
}

fn fly_view() -> Pose {
    Pose { camera: Camera { lookat: [0.0, 0.0, 0.0], distance: 3600.0, azimuth: 90.0, elevation: -35.0 }, drone: fly_parking() }
}
