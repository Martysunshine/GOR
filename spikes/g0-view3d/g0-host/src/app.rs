//! The eframe application: side panel with status and timings, central panel with the worker's
//! frame as an egui texture, click-to-pick, and the "3D unavailable ... Retry" state.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Color32, Pos2, Rect, Sense, Vec2};
use g0_proto::{Camera, FrameHead, PickHit, Request, Response};

use crate::link::{Link, Pose, Status};

/// Things only the UI thread can measure. Shared with the auto-script.
#[derive(Default)]
pub struct UiStats {
    /// `TextureHandle::set` (hands the RGBA image to egui; the GPU upload happens at paint).
    pub tex_set_ms: Vec<f64>,
    /// eframe's per-frame CPU time (app + tessellation + texture upload + wgpu submit, vsync
    /// wait excluded) for frames that uploaded a new worker frame...
    pub cpu_with_upload_ms: Vec<f64>,
    /// ...and for frames that did not. The difference is the texture upload cost.
    pub cpu_without_upload_ms: Vec<f64>,
    /// When each new worker frame was handed to egui.
    pub presented: Vec<Instant>,
    pub ui_frames: u64,
    pub focus_lost_events: u32,
    /// Who held the foreground window right after each focus loss: (pid, description).
    pub focus_lost_to: Vec<(u32, String)>,
    pub focused: bool,
    pub pixels_per_point: f32,
    pub native_pixels_per_point: Option<f32>,
    pub image_rect_points: Option<[f32; 4]>,
    pub wgpu_adapter: String,
    pub window_inner_size_points: [f32; 2],
}

pub struct ClickOutcome {
    /// What the app computed from egui's click position and the image rectangle.
    pub norm_from_egui: [f64; 2],
    pub pixels_per_point: f32,
    pub image_rect_points: [f32; 4],
    pub pick: Result<Option<PickHit>, String>,
}

pub enum UiAction {
    SetPixelsPerPoint(f32, Sender<()>),
    /// Simulates a real mouse click at a normalised position inside the image.
    Click { norm: [f64; 2], reply: Sender<Result<ClickOutcome, String>> },
    Screenshot(Sender<Arc<egui::ColorImage>>),
    Close,
}

#[derive(Clone, Default)]
pub struct UiBridge {
    pub actions: Arc<Mutex<VecDeque<UiAction>>>,
    pub stats: Arc<Mutex<UiStats>>,
}

enum ClickStage {
    Press,
    Release,
    AwaitClick { frames_left: u32 },
}

struct ClickJob {
    norm: [f64; 2],
    stage: ClickStage,
    reply: Sender<Result<ClickOutcome, String>>,
}

struct PendingPick {
    norm: [f64; 2],
    rect: Rect,
    rx: Receiver<Result<Response, String>>,
    job: Option<ClickJob>,
}

pub struct App {
    link: Link,
    bridge: UiBridge,
    /// `Some` = the worker frame size is fixed; `None` = follow the panel's pixel size.
    fixed_size: Option<(u32, u32)>,
    texture: Option<egui::TextureHandle>,
    last_head: Option<FrameHead>,
    last_pose: Option<Pose>,
    image_rect: Option<Rect>,
    click_job: Option<ClickJob>,
    pending_pick: Option<PendingPick>,
    last_pick: String,
    ppp_job: Option<(u32, Sender<()>)>,
    prev_frame_uploaded: Option<bool>,
    presented_recent: VecDeque<Instant>,
    wanted_size: Option<((u32, u32), Instant)>,
    was_focused: bool,
}

impl App {
    pub fn new(link: Link, bridge: UiBridge, fixed_size: Option<(u32, u32)>) -> Self {
        Self {
            link,
            bridge,
            fixed_size,
            texture: None,
            last_head: None,
            last_pose: None,
            image_rect: None,
            click_job: None,
            pending_pick: None,
            last_pick: "click the image to pick".into(),
            ppp_job: None,
            prev_frame_uploaded: None,
            presented_recent: VecDeque::new(),
            wanted_size: None,
            was_focused: false,
        }
    }

    fn drain_actions(&mut self, ctx: &egui::Context) {
        loop {
            let Some(action) = self.bridge.actions.lock().unwrap().pop_front() else { break };
            match action {
                UiAction::SetPixelsPerPoint(ppp, done) => {
                    ctx.set_pixels_per_point(ppp);
                    // Let a few frames pass so the layout (and the image rectangle) settles.
                    self.ppp_job = Some((4, done));
                }
                UiAction::Click { norm, reply } => {
                    self.click_job = Some(ClickJob { norm, stage: ClickStage::Press, reply });
                }
                UiAction::Screenshot(tx) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                        let _ = tx.send(image);
                    })));
                }
                UiAction::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
            ctx.request_repaint();
        }
        if let Some((frames, _)) = &mut self.ppp_job {
            if *frames == 0 {
                let (_, done) = self.ppp_job.take().unwrap();
                let _ = done.send(());
            } else {
                *frames -= 1;
            }
            ctx.request_repaint();
        }
    }

    fn poll_pick(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_pick else { return };
        let Ok(result) = pending.rx.try_recv() else {
            ctx.request_repaint_after(Duration::from_millis(5));
            return;
        };
        let pending = self.pending_pick.take().unwrap();
        let pick = match result {
            Ok(Response::Pick(hit)) => Ok(hit),
            Ok(Response::Error { message, .. }) => Err(message),
            Ok(other) => Err(format!("unexpected reply: {other:?}")),
            Err(e) => Err(e),
        };
        self.last_pick = match &pick {
            Ok(Some(hit)) => format!(
                "body '{}' / geom '{}'\nat ({:.2}, {:.2}, {:.2}) m\nimage ({:.4}, {:.4})",
                hit.body, hit.geom, hit.point[0], hit.point[1], hit.point[2], pending.norm[0], pending.norm[1]
            ),
            Ok(None) => format!("nothing (sky)\nimage ({:.4}, {:.4})", pending.norm[0], pending.norm[1]),
            Err(e) => format!("pick failed: {e}"),
        };
        if let Some(job) = pending.job {
            let r = pending.rect;
            let _ = job.reply.send(Ok(ClickOutcome {
                norm_from_egui: pending.norm,
                pixels_per_point: ctx.pixels_per_point(),
                image_rect_points: [r.min.x, r.min.y, r.max.x, r.max.y],
                pick,
            }));
        }
        ctx.request_repaint();
    }

    fn take_frame(&mut self, ctx: &egui::Context) -> bool {
        let Some(frame) = self.link.shared.lock().unwrap().frame.take() else { return false };
        self.last_head = Some(frame.head);
        self.last_pose = Some(frame.pose);
        let t = Instant::now();
        // Nearest when shown 1:1 would be sharper, but the panel usually scales the frame.
        let options = egui::TextureOptions::LINEAR;
        match &mut self.texture {
            Some(texture) => texture.set(frame.image, options),
            None => self.texture = Some(ctx.load_texture("worker-frame", frame.image, options)),
        }
        let set_ms = t.elapsed().as_secs_f64() * 1000.0;
        let now = Instant::now();
        self.presented_recent.push_back(now);
        let mut stats = self.bridge.stats.lock().unwrap();
        stats.tex_set_ms.push(set_ms);
        stats.presented.push(now);
        true
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let (status, hello, session, flying, size, soft_error, recent, checked, identical, max_delta) = {
            let s = self.link.shared.lock().unwrap();
            (
                s.status.clone(),
                s.hello.clone(),
                s.session.clone(),
                s.flying,
                s.size,
                s.soft_error.clone(),
                s.recent.iter().copied().collect::<Vec<_>>(),
                s.positions_checked,
                s.positions_bit_identical,
                s.position_max_delta,
            )
        };
        ui.heading("G0 view3d spike");
        ui.label(format!("backend: {}   transport: {}", self.link.config.backend, self.link.transport().name()));
        ui.separator();
        match &status {
            Status::Starting => ui.colored_label(Color32::YELLOW, "worker: starting ..."),
            Status::Ready => ui.colored_label(Color32::LIGHT_GREEN, format!("worker: ready (pid {})", session.pid)),
            Status::Unavailable(_) => ui.colored_label(Color32::LIGHT_RED, "worker: unavailable"),
        };
        if let Some(h) = &hello {
            ui.small(format!("{} | {}", h.gl_vendor, h.gl_renderer));
            ui.small(format!("OpenGL {}", h.gl_version));
            ui.small(format!("profile: {}", h.gl_profile));
            ui.small(format!("MuJoCo {}  hfield {}x{}", h.mujoco_version, h.hfield_samples, h.hfield_samples));
        }
        ui.separator();

        let now = Instant::now();
        while self.presented_recent.front().is_some_and(|t| now - *t > Duration::from_secs(1)) {
            self.presented_recent.pop_front();
        }
        let link_fps = recent.iter().filter(|s| now - s.at <= Duration::from_secs(1)).count();
        let mean = |f: fn(&crate::link::FrameSample) -> f64| {
            if recent.is_empty() { 0.0 } else { recent.iter().map(f).sum::<f64>() / recent.len() as f64 }
        };
        egui::Grid::new("timings").num_columns(2).striped(true).show(ui, |ui| {
            let mut row = |name: &str, value: String| {
                ui.label(name);
                ui.monospace(value);
                ui.end_row();
            };
            row("frame", format!("{} x {}", size.0, size.1));
            row("FPS shown", format!("{}", self.presented_recent.len()));
            row("FPS from worker", format!("{link_fps}"));
            row("scene sync", format!("{:6.2} ms", mean(|s| s.sync_ms)));
            let render = mean(|s| s.render_ms);
            row("render", if render < 0.0 { "   (in read-back)".into() } else { format!("{render:6.2} ms") });
            row("read-back", format!("{:6.2} ms", mean(|s| s.readback_ms)));
            row("transfer", format!("{:6.2} ms", mean(|s| s.transfer_ms)));
            row("RGB to RGBA", format!("{:6.2} ms", mean(|s| s.convert_ms)));
            row("round trip", format!("{:6.2} ms", mean(|s| s.roundtrip_ms)));
        });
        ui.separator();
        if let (Some(head), Some(pose)) = (&self.last_head, &self.last_pose) {
            ui.label("drone position (m)");
            ui.monospace(format!("sent {:9.3} {:9.3} {:8.3}", pose.drone[0], pose.drone[1], pose.drone[2]));
            ui.monospace(format!("read {:9.3} {:9.3} {:8.3}", head.drone_xpos[0], head.drone_xpos[1], head.drone_xpos[2]));
            ui.small(format!("{identical}/{checked} frames bit-identical, max |d| {max_delta:.1e}"));
        }
        ui.separator();
        ui.label("last pick");
        ui.monospace(&self.last_pick);
        ui.separator();
        ui.horizontal(|ui| {
            let mut fly = flying;
            if ui.checkbox(&mut fly, "fly").changed() {
                self.link.set_flying(fly);
            }
            if ui.button("raise patch").clicked() {
                let _ = self.link.call_async(Request::EditHfield { row0: 70, col0: 95, rows: 40, cols: 40, delta_m: 15.0 });
            }
        });
        ui.horizontal(|ui| {
            ui.label("rebuild");
            for n in [129u32, 193, 257] {
                if ui.button(format!("{n}")).clicked() {
                    let _ = self.link.call_async(Request::RebuildScene { samples: n });
                }
            }
        });
        if let Some(e) = soft_error {
            ui.colored_label(Color32::LIGHT_RED, e);
        }
        let ctx = ui.ctx().clone();
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.small(format!(
                "pixels_per_point {:.2} (native {:?})",
                ctx.pixels_per_point(),
                ctx.native_pixels_per_point()
            ));
            ui.small(format!("spawn to Hello {:.0} ms, starts {}", session.spawn_to_hello_ms, session.spawn_count));
        });
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        let status = self.link.status();
        if let Status::Unavailable(reason) = &status {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.35).max(8.0));
                ui.label(egui::RichText::new(format!("3D unavailable: {reason}")).size(20.0).color(Color32::LIGHT_RED));
                ui.add_space(12.0);
                if ui.add(egui::Button::new(egui::RichText::new("Retry").size(18.0))).clicked() {
                    // A real fault would simply be retried; an injected one is cleared so that
                    // the retry can show the recovery.
                    self.link.retry(true);
                }
                ui.add_space(8.0);
                ui.small("The rest of the application keeps working.");
            });
            self.image_rect = None;
            return;
        }

        let available = ui.available_size();
        let ppp = ui.ctx().pixels_per_point();
        if self.fixed_size.is_none() {
            // Resizable panel: ask for exactly as many pixels as the panel has.
            let want = (((available.x * ppp).round() as u32).max(64), ((available.y * ppp).round() as u32).max(64));
            if want != self.link.shared.lock().unwrap().size {
                match self.wanted_size {
                    Some((size, since)) if size == want => {
                        // Debounce: a drag produces a new size every frame.
                        if since.elapsed() > Duration::from_millis(150) {
                            self.link.set_size(want.0, want.1);
                            self.wanted_size = None;
                        }
                    }
                    _ => self.wanted_size = Some((want, Instant::now())),
                }
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
        }

        let (Some(texture), Some(head)) = (&self.texture, self.last_head) else {
            ui.centered_and_justified(|ui| {
                ui.label(if status == Status::Starting { "starting the 3D worker ..." } else { "waiting for the first frame ..." });
            });
            self.image_rect = None;
            return;
        };

        // Letterbox: keep the frame's aspect ratio inside whatever space the panel has.
        let aspect = head.width as f32 / head.height as f32;
        let size = if available.x / available.y > aspect {
            Vec2::new(available.y * aspect, available.y)
        } else {
            Vec2::new(available.x, available.x / aspect)
        };
        let (outer, _) = ui.allocate_exact_size(available, Sense::hover());
        let rect = Rect::from_center_size(outer.center(), size);
        let response = ui.interact(rect, ui.scope_id().with("worker-image"), Sense::click());
        // OpenGL rows are bottom-up; when the worker did not flip them the texture is simply
        // sampled upside down.
        let uv = if head.bottom_up {
            Rect::from_min_max(Pos2::new(0.0, 1.0), Pos2::new(1.0, 0.0))
        } else {
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
        };
        let painter = ui.painter_at(outer);
        painter.image(texture.id(), rect, uv, Color32::WHITE);
        self.image_rect = Some(rect);

        // Overlay drawn by egui from the host's own camera maths: if the ring sits on the
        // drone, the host-side projection agrees with MuJoCo's.
        if let Some(pose) = &self.last_pose
            && let Some(p) = project_to_rect(&pose.camera, head.drone_xpos, aspect as f64, rect)
            && rect.contains(p)
        {
            painter.circle_stroke(p, 16.0, egui::Stroke::new(1.5, Color32::YELLOW));
            painter.text(
                p + Vec2::new(20.0, -18.0),
                egui::Align2::LEFT_BOTTOM,
                "drone",
                egui::FontId::proportional(13.0),
                Color32::YELLOW,
            );
        }

        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            // egui: points, origin top-left, y down. The protocol's Pick uses the same
            // orientation, normalised by the image rectangle, so pixels_per_point cancels out.
            let norm = [((pos.x - rect.min.x) / rect.width()) as f64, ((pos.y - rect.min.y) / rect.height()) as f64];
            let rx = self.link.call_async(Request::Pick { norm_x: norm[0], norm_y: norm[1] });
            self.pending_pick = Some(PendingPick { norm, rect, rx, job: self.click_job.take() });
            ui.ctx().request_repaint();
        }
    }
}

fn project_to_rect(camera: &Camera, point: [f64; 3], aspect: f64, rect: Rect) -> Option<Pos2> {
    let [nx, ny] = camera.project(point, aspect)?;
    Some(Pos2::new(rect.min.x + nx as f32 * rect.width(), rect.min.y + ny as f32 * rect.height()))
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let Some(job) = &mut self.click_job else { return };
        let Some(rect) = self.image_rect else {
            if let Some(job) = self.click_job.take() {
                let _ = job.reply.send(Err("there is no image on screen to click".into()));
            }
            return;
        };
        // Keep the real mouse out of the experiment while the synthetic click is in flight.
        raw_input.events.retain(|e| {
            !matches!(
                e,
                egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::PointerGone | egui::Event::MouseMoved(_)
            )
        });
        let pos = Pos2::new(
            rect.min.x + job.norm[0] as f32 * rect.width(),
            rect.min.y + job.norm[1] as f32 * rect.height(),
        );
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        match job.stage {
            ClickStage::Press => {
                raw_input.events.push(egui::Event::PointerMoved(pos));
                raw_input.events.push(button(true));
                job.stage = ClickStage::Release;
            }
            ClickStage::Release => {
                raw_input.events.push(button(false));
                job.stage = ClickStage::AwaitClick { frames_left: 20 };
            }
            ClickStage::AwaitClick { ref mut frames_left } => {
                if *frames_left == 0 {
                    let job = self.click_job.take().unwrap();
                    let _ = job.reply.send(Err("egui did not report the injected click".into()));
                } else {
                    *frames_left -= 1;
                }
            }
        }
        ctx.request_repaint();
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.drain_actions(ctx);
        self.poll_pick(ctx);

        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        let mut stats = self.bridge.stats.lock().unwrap();
        stats.ui_frames += 1;
        if self.was_focused && !focused {
            stats.focus_lost_events += 1;
            let to = crate::win::foreground();
            stats.focus_lost_to.push(to);
        }
        self.was_focused = focused;
        stats.focused = focused;
        stats.pixels_per_point = ctx.pixels_per_point();
        stats.native_pixels_per_point = ctx.native_pixels_per_point();
        stats.image_rect_points = self.image_rect.map(|r| [r.min.x, r.min.y, r.max.x, r.max.y]);
        let content = ctx.content_rect();
        stats.window_inner_size_points = [content.width(), content.height()];
        if stats.wgpu_adapter.is_empty()
            && let Some(state) = frame.wgpu_render_state()
        {
            let info = state.adapter.get_info();
            stats.wgpu_adapter = format!(
                "{} | backend {:?} | {:?} | driver {} {} | surface format {:?}",
                info.name, info.backend, info.device_type, info.driver, info.driver_info, state.target_format
            );
        }
        // eframe reports the CPU time of the previous frame.
        if let (Some(uploaded), Some(seconds)) = (self.prev_frame_uploaded, frame.info().cpu_usage) {
            let ms = seconds as f64 * 1000.0;
            if uploaded { stats.cpu_with_upload_ms.push(ms) } else { stats.cpu_without_upload_ms.push(ms) }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let uploaded = self.take_frame(ui.ctx());
        self.prev_frame_uploaded = Some(uploaded);

        egui::Panel::left("side").exact_size(330.0).resizable(false).show(ui, |ui| self.side_panel(ui));
        egui::CentralPanel::default().show(ui, |ui| self.central(ui));
    }

    fn on_exit(&mut self) {
        self.link.shutdown();
    }
}
