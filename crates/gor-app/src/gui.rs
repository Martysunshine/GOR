//! The egui shell: draws the current screen with `gor-ui`, hands every action to
//! [`AppCore`], keeps the 3D picture in a texture and, when a self-test script is given, lets
//! the script drive the window through real input events.
//!
//! Per frame, in this order:
//! 1. `raw_input_hook`: queued script clicks become pointer events;
//! 2. `logic`: the script takes one step, the run advances (only through `RunController`), the
//!    3D side polls the worker and asks for a new picture if something changed;
//! 3. `ui`: the screen is drawn and the actions it returns are applied.
//!
//! An idle app (paused, nothing changing) draws nothing: frames are requested only while the
//! run is playing, while a script runs, and when the worker has produced a picture.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Align, Align2, CentralPanel, ColorImage, Context, Layout, RichText, TextureHandle, TextureOptions, Ui};
use gor_ui::{UiAction, View3dImage, View3dStatus};

use crate::app_core::{AppCore, ErrorPanel, Screen};
use crate::perf::Measure;
use crate::script::{NodeInfo, ScriptHost, ScriptRunner, nodes_from_update};
use crate::view3d::FrameInputs;

/// Exit code when the script found a problem or timed out.
pub const EXIT_SCRIPT_FAILED: i32 = 1;
/// Exit code when `--auto-exit-secs` ended a script that had not finished.
pub const EXIT_TIMEOUT: i32 = 3;

/// Everything the shell needs besides the core.
pub struct GuiOptions {
    pub script: Option<ScriptRunner>,
    pub auto_exit: Option<Duration>,
    pub perf_out: Option<PathBuf>,
    /// The moment `main` started (fallback for "process start to first frame").
    pub main_started: Instant,
    pub exit_code: Arc<AtomicI32>,
    /// `debug` or `release`, for the perf record.
    pub build: &'static str,
}

/// Copies the accessibility tree of every pass so the script can find widgets by label.
struct TreeTap {
    tree: Arc<Mutex<Vec<NodeInfo>>>,
}

impl egui::Plugin for TreeTap {
    fn debug_name(&self) -> &'static str {
        "gor.tree_tap"
    }

    fn output_hook(&mut self, _ctx: &Context, output: &mut egui::FullOutput) {
        if let Some(update) = &output.platform_output.accesskit_update {
            *self.tree.lock().unwrap() = nodes_from_update(update);
        }
    }
}

pub struct GorApp {
    core: AppCore,
    texture: Option<TextureHandle>,
    script: Option<ScriptRunner>,
    tree: Arc<Mutex<Vec<NodeInfo>>>,
    inject: Vec<egui::Event>,
    shot: Arc<Mutex<Option<Arc<ColorImage>>>>,
    started: Instant,
    main_started: Instant,
    auto_exit_at: Option<Instant>,
    perf_out: Option<PathBuf>,
    exit_code: Arc<AtomicI32>,
    build: &'static str,
    first_frame_done: bool,
    closing: bool,
    adapter_noted: bool,
}

impl GorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, core: AppCore, options: GuiOptions) -> Self {
        gor_ui::theme::apply(&cc.egui_ctx);
        let tree = Arc::new(Mutex::new(Vec::new()));
        if options.script.is_some() {
            // The script finds widgets by name in the accessibility tree.
            cc.egui_ctx.enable_accesskit();
            cc.egui_ctx.add_plugin(TreeTap { tree: tree.clone() });
        }
        let started = Instant::now();
        Self {
            core,
            texture: None,
            script: options.script,
            tree,
            inject: Vec::new(),
            shot: Arc::new(Mutex::new(None)),
            started,
            main_started: options.main_started,
            auto_exit_at: options.auto_exit.map(|d| started + d),
            perf_out: options.perf_out,
            exit_code: options.exit_code,
            build: options.build,
            first_frame_done: false,
            closing: false,
            adapter_noted: false,
        }
    }

    fn close(&mut self, ctx: &Context, code: i32) {
        if !self.closing {
            self.closing = true;
            self.exit_code.store(code, Ordering::SeqCst);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn step_script(&mut self, ctx: &Context) {
        let Some(mut runner) = self.script.take() else { return };
        let more = {
            let mut host = Host {
                core: &mut self.core,
                tree: &self.tree,
                inject: &mut self.inject,
                shot: &self.shot,
                ctx,
            };
            runner.step(&mut host)
        };
        if more {
            ctx.request_repaint_after(Duration::from_millis(16));
            self.script = Some(runner);
        } else {
            let code = if runner.failures.is_empty() { 0 } else { EXIT_SCRIPT_FAILED };
            for failure in &runner.failures {
                eprintln!("{failure}");
            }
            eprintln!("[script] finished: {} problem(s)", runner.failures.len());
            self.close(ctx, code);
        }
    }

    fn upload_3d_image(&mut self, ctx: &Context) {
        if let Some(image) = self.core.three_d.take_new_image() {
            let options = TextureOptions::LINEAR;
            match &mut self.texture {
                Some(texture) => texture.set(image, options),
                None => self.texture = Some(ctx.load_texture("gor.view3d", image, options)),
            }
            if let Some(texture) = &self.texture {
                self.core.three_d.set_uploaded(View3dImage::from_handle(texture));
            }
        }
    }

    /// Finish the measurements whose result is on screen in the frame just drawn.
    fn finish_measurements(&mut self, now: Instant) {
        let core = &mut self.core;
        match core.screen {
            Screen::Atlas => core.perf.finish(&Measure::StartToAtlas, now),
            Screen::Exercise => {
                core.perf.finish(&Measure::OpenExercise, now);
                if let Some(s) = &core.session {
                    if !s.view.mode.shows_3d() {
                        core.perf.finish(&Measure::SwitchTo2d, now);
                    } else if core.perf.is_pending(&Measure::SwitchTo3d) {
                        match &core.three_d.panel.status {
                            View3dStatus::Unavailable { reason, .. } => {
                                let why = format!("3D unavailable: {reason}");
                                core.perf.give_up(&Measure::SwitchTo3d, &why);
                            }
                            _ => {
                                let current = core.three_d.panel.frame.as_ref().is_some_and(|f| f.tick == s.tick());
                                if current && core.three_d.panel.image.is_some() {
                                    core.perf.finish(&Measure::SwitchTo3d, now);
                                }
                            }
                        }
                    }
                }
                // A jump is a view change: its result is on screen in the frame just drawn.
                for m in core.perf.pending_jumps() {
                    core.perf.finish(&m, now);
                }
            }
            Screen::Start | Screen::Error => {}
        }
    }
}

struct Host<'a> {
    core: &'a mut AppCore,
    tree: &'a Arc<Mutex<Vec<NodeInfo>>>,
    inject: &'a mut Vec<egui::Event>,
    shot: &'a Arc<Mutex<Option<Arc<ColorImage>>>>,
    ctx: &'a Context,
}

impl ScriptHost for Host<'_> {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn core(&mut self) -> &mut AppCore {
        self.core
    }
    fn nodes(&self) -> Vec<NodeInfo> {
        self.tree.lock().unwrap().clone()
    }
    fn inject(&mut self, event: egui::Event) {
        self.inject.push(event);
        self.ctx.request_repaint();
    }
    fn request_screenshot(&mut self) {
        let slot = self.shot.clone();
        *slot.lock().unwrap() = None;
        self.ctx.request_screenshot(move |image| {
            *slot.lock().unwrap() = Some(image);
        });
        self.ctx.request_repaint();
    }
    fn take_screenshot(&mut self) -> Option<Arc<ColorImage>> {
        self.shot.lock().unwrap().take()
    }
}

/// The error screen: what failed, which asset, what to do, and a way back.
fn error_screen(ui: &mut Ui, panel: &ErrorPanel) -> Vec<UiAction> {
    let mut actions = Vec::new();
    CentralPanel::default().show(ui, |ui| {
        ui.add_space(32.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(760.0);
            ui.label(RichText::new(panel.title.as_str()).size(24.0).strong().color(gor_ui::theme::ERROR));
            ui.add_space(12.0);
            if let Some(asset) = &panel.asset {
                ui.label(RichText::new(format!("Asset: {asset}")).strong());
            }
            ui.label(panel.message.as_str());
            ui.add_space(8.0);
            ui.label(RichText::new(format!("What to do: {}", panel.remedy)).color(gor_ui::theme::TEXT_WEAK));
            ui.add_space(16.0);
            if ui.button("Back").on_hover_text("Return to the start screen.").clicked() {
                actions.push(UiAction::BackToStart);
            }
        });
    });
    actions
}

impl eframe::App for GorApp {
    fn raw_input_hook(&mut self, _ctx: &Context, raw_input: &mut egui::RawInput) {
        raw_input.events.append(&mut self.inject);
    }

    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        let now = Instant::now();
        if !self.adapter_noted
            && let Some(state) = frame.wgpu_render_state()
        {
            self.adapter_noted = true;
            let info = state.adapter.get_info();
            self.core.perf.note(format!("2D renderer: wgpu {:?} on {} ({:?})", info.backend, info.name, info.device_type));
        }
        if self.script.is_some() {
            self.step_script(ctx);
        }
        if let Some(at) = self.auto_exit_at
            && now >= at
        {
            let finished = self.script.as_ref().is_none_or(|s| s.finished);
            eprintln!("[gor] --auto-exit-secs reached{}", if finished { "" } else { ": the script had not finished" });
            let code = if finished { self.exit_code.load(Ordering::SeqCst) } else { EXIT_TIMEOUT };
            self.close(ctx, code);
        } else if let Some(at) = self.auto_exit_at {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }

        // Simulation time moves only through the run controller.
        if self.core.advance_frame() {
            ctx.request_repaint();
        }

        // The 3D side: poll the worker, ask for a picture if anything changed.
        let outcome = {
            let core = &mut self.core;
            match (&core.session, core.screen) {
                (Some(s), Screen::Exercise) => Some(core.three_d.update(&FrameInputs {
                    world: &s.world,
                    snapshot: s.snapshot(),
                    view: &s.view,
                    pixels_per_point: ctx.pixels_per_point(),
                    now,
                })),
                _ => None,
            }
        };
        if let Some(out) = outcome {
            for action in out.actions {
                self.core.apply(action, now);
            }
            if out.repaint {
                ctx.request_repaint();
            }
            if let Some(after) = out.repaint_after {
                ctx.request_repaint_after(after);
            }
        }
        self.upload_3d_image(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let ctx = ui.ctx().clone();
        let mut actions: Vec<UiAction> = Vec::new();
        match self.core.screen {
            Screen::Start => actions.extend(gor_ui::start_screen(ui, &self.core.exercises)),
            Screen::Atlas => {
                if let Some(atlas) = &mut self.core.atlas {
                    actions.extend(gor_ui::atlas_screen(ui, &atlas.pack, &mut atlas.state));
                }
            }
            Screen::Exercise => {
                if let Some(s) = &mut self.core.session {
                    let panel = &self.core.three_d.panel;
                    let playback = crate::app_core::Playback { controller: &s.controller, ticks_per_frame: s.ticks_per_frame };
                    actions.extend(gor_ui::exercise_screen(
                        ui,
                        &s.world,
                        s.controller.engine().snapshot(),
                        &playback,
                        &mut s.view,
                        panel,
                        &mut s.relief,
                    ));
                }
                self.three_d_details(&ctx);
            }
            Screen::Error => {
                if let Some(panel) = &self.core.error {
                    actions.extend(error_screen(ui, panel));
                }
            }
        }
        // What this frame drew is the result of what happened before it: measure first,
        // then apply this frame's actions (their result shows in the next frame).
        self.finish_measurements(Instant::now());
        for action in actions {
            if matches!(action, UiAction::Exit) {
                self.close(&ctx, self.exit_code.load(Ordering::SeqCst));
            }
            self.core.apply(action, now);
        }
        if self.core.exit_requested {
            let code = self.exit_code.load(Ordering::SeqCst);
            self.close(&ctx, code);
        }
        if !self.first_frame_done {
            self.first_frame_done = true;
            self.core.perf.first_frame(self.main_started, now);
        }
    }

    fn on_exit(&mut self) {
        if let Some(path) = self.perf_out.clone() {
            let worker_peak = self.core.three_d.worker_peak_working_set();
            let st = &self.core.three_d.stats;
            if let (Some(a), Some(b)) = (st.started_at, st.first_frame_at) {
                self.core.perf.note(format!(
                    "3D worker cold start: first picture {:.0} ms after the worker was started; {} picture(s) in this run (switches that find a picture of the current tick already showing complete in a few ms)",
                    b.saturating_duration_since(a).as_secs_f64() * 1000.0,
                    st.frames
                ));
            }
            let json = self.core.perf.to_json(worker_peak, self.build);
            match crate::script::write_text(&path, &serde_json::to_string_pretty(&json).unwrap_or_default()) {
                Ok(()) => eprintln!("[gor] wrote {}", path.display()),
                Err(e) => eprintln!("[gor] cannot write {}: {e}", path.display()),
            }
        }
        self.core.shutdown();
        eprintln!("[gor] closed after {:.1} s", self.started.elapsed().as_secs_f64());
    }
}

impl GorApp {
    /// While the 3D view is unavailable: a collapsed "3D details" box with the raw reason.
    /// (The panel in `gor-ui` shows the summary, the remedy and Retry.)
    fn three_d_details(&self, ctx: &Context) {
        let Some(s) = &self.core.session else { return };
        let (View3dStatus::Unavailable { .. }, Some(report)) = (&self.core.three_d.panel.status, &self.core.three_d.details) else {
            return;
        };
        if !s.view.mode.shows_3d() {
            return;
        }
        egui::Window::new("3D details")
            .default_open(false)
            .resizable(false)
            .anchor(Align2::RIGHT_BOTTOM, [-16.0, -56.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(report.summary.as_str()).strong());
                if !report.detail.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(report.detail.as_str()).monospace().small());
                }
                if !report.remedy.is_empty() {
                    ui.add_space(4.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| ui.label(format!("What to do: {}", report.remedy)));
                }
            });
    }
}
