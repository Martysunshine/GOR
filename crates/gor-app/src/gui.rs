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
use gor_core::snapshot::WorldSnapshot;
use gor_core::world::World;
use gor_ui::compare_ui::{BundleView, CompareAction, CompareView, compare_exercise_screen};
use gor_ui::editor::{EditorAction, EditorView, editor_exercise_screen};
use gor_ui::run_ui::{
    ProfilesView, RunAction, RunScreenInputs, SetupContext, profiles_screen, run_exercise_screen, run_setup_screen,
};
use gor_ui::{UiAction, View3dImage, View3dStatus};

use crate::app_core::{AppCore, ErrorPanel, ExerciseSession, Mode, Playback, Screen};
use crate::host::HostAction;
use crate::modebar::mode_bar;
use crate::perf::Measure;
use crate::script::{NodeInfo, ScriptHost, ScriptRunner, nodes_from_update};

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
    fn scroll_into_view(&mut self, node: egui::accesskit::NodeId) {
        self.inject.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::ScrollIntoView,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: node,
            data: None,
        }));
        self.ctx.request_repaint();
    }
}

/// The input of a frame while a script drives the window: the script's events, without the
/// operating system's own pointer events. The real cursor can sit over the window, and Windows
/// reports it moving or leaving whenever the user moves the mouse or another window opens or
/// closes over this one; such an event between a scripted press and release made egui drop
/// the click (moved more than `max_click_dist`) and the script went on against the wrong screen.
fn script_input(os_events: &mut Vec<egui::Event>, injected: &mut Vec<egui::Event>) {
    os_events.retain(|e| !is_pointer_event(e));
    os_events.append(injected);
}

fn is_pointer_event(e: &egui::Event) -> bool {
    use egui::Event as E;
    matches!(
        e,
        E::PointerMoved(_) | E::MouseMoved(_) | E::PointerButton { .. } | E::PointerGone | E::MouseWheel { .. } | E::Touch { .. } | E::Zoom(_) | E::Rotate(_)
    )
}

/// The error screen: what failed, which asset, what to do, and a way back.
fn error_screen(ui: &mut Ui, panel: &ErrorPanel) -> Vec<UiAction> {
    let mut actions = Vec::new();
    // Every screen carries the indicative label, this one too.
    egui::Panel::top("gor.error.banner").show(ui, |ui| gor_ui::banner::banner(ui, gor_ui::banner::BannerScope::General));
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
        if self.script.is_some() {
            script_input(&mut raw_input.events, &mut self.inject);
        } else {
            raw_input.events.append(&mut self.inject);
        }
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

        // The 3D side: poll the worker, ask for a picture if anything changed. In Edit mode it
        // shows the edited draft, in Run mode the recorded snapshot at the replay cursor.
        let outcome = self.core.update_3d(ctx.pixels_per_point(), now);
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
        let mut pending = Pending::default();
        match self.core.screen {
            Screen::Start => {
                actions.extend(gor_ui::start_screen(ui, &self.core.exercises));
                self.core.pump_area(&ctx); // a field still being converted finishes in the background
            }
            Screen::Atlas => {
                if let Some(atlas) = &mut self.core.atlas {
                    actions.extend(gor_ui::atlas_screen(ui, &atlas.pack, &mut atlas.state));
                }
                self.core.pump_area(&ctx);
            }
            Screen::Exercise => {
                pending = exercise_ui(&mut self.core, ui);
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
        for a in pending.host {
            self.core.apply_host(a);
        }
        for a in pending.editor {
            self.core.apply_editor(a);
        }
        for a in pending.run {
            self.core.apply_run_action(a);
        }
        for a in pending.compare {
            self.core.apply_compare(a);
        }
        actions.extend(pending.ui);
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
        if !matches!(s.mode, Mode::Edit | Mode::Run) {
            return;
        }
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

/// What the screens of one frame asked for, applied after the frame is drawn.
#[derive(Default)]
struct Pending {
    ui: Vec<UiAction>,
    editor: Vec<EditorAction>,
    run: Vec<RunAction>,
    compare: Vec<CompareAction>,
    host: Vec<HostAction>,
}

/// A snapshot with no vehicles, to draw the map before anything has been run. View only.
fn empty_snapshot(world: &World) -> WorldSnapshot {
    WorldSnapshot {
        exercise: world.exercise.clone(),
        world_hash: String::new(),
        tick: 0,
        tick_ms: 1_000,
        service_available: true,
        vehicles: Vec::new(),
    }
}

/// The opened exercise: the mode bar, then the screen of the current mode.
fn exercise_ui(core: &mut AppCore, ui: &mut Ui) -> Pending {
    let mut p = Pending::default();
    let Some(s) = &mut core.session else { return p };
    p.host.extend(mode_bar(ui, s));
    let panel = &core.three_d.panel;
    match s.mode {
        Mode::Edit => draw_edit(ui, s, panel, &mut p),
        Mode::Profiles => {
            let sess = &mut s.profiles;
            let view = ProfilesView { registry: &sess.registry, drafts: &sess.drafts, feedback: sess.feedback.as_ref() };
            p.run.extend(profiles_screen(ui, &view, &mut sess.state));
        }
        Mode::RunSetup => {
            let ctx = SetupContext {
                world: &s.edit.open_world,
                registry: &s.profiles.registry,
                drafts: &s.profiles.drafts,
                plan_errors: &s.setup.plan_errors,
            };
            p.run.extend(run_setup_screen(ui, &ctx, &mut s.setup.state, &mut s.view, &mut s.relief));
        }
        Mode::Run => draw_run(ui, s, panel, &mut p),
        Mode::Compare => draw_compare(ui, s, &mut p),
    }
    p
}

fn draw_edit(ui: &mut Ui, s: &mut ExerciseSession, panel: &gor_ui::View3dPanelState, p: &mut Pending) {
    let ExerciseSession { edit, baseline, controller, ticks_per_frame, view, relief, .. } = s;
    let parent_label = edit.compare_parent_label().to_string();
    let crate::edit::EditSession {
        draft, st, history, redo_history, rows, open_id, open_label, dirty, changes, parent_changes, unsaved_changes, ..
    } = edit;
    let next_entity = |kind| draft.new_entity_id(kind);
    let next_command = |n: usize| {
        gor_core::ids::CommandId::new(format!("cmd-{}", draft.command_count() + 1 + n)).expect("a valid command id")
    };
    let ev = EditorView {
        world: draft.current(),
        baseline,
        history,
        redo_history,
        can_undo: draft.can_undo(),
        can_redo: draft.can_redo(),
        revisions: rows,
        current_revision: open_id.as_ref(),
        current_label: open_label.as_deref(),
        dirty: *dirty,
        changes,
        parent_changes: parent_changes.as_ref(),
        unsaved_changes: unsaved_changes.as_ref(),
        parent_label: &parent_label,
        next_entity_id: &next_entity,
        next_command_id: &next_command,
    };
    let playback = Playback { controller, ticks_per_frame: *ticks_per_frame };
    let (ui_actions, editor_actions) =
        editor_exercise_screen(ui, draft.current(), controller.engine().snapshot(), &playback, view, panel, relief, &ev, st);
    p.ui.extend(ui_actions);
    p.editor.extend(editor_actions);
}

fn draw_run(ui: &mut Ui, s: &mut ExerciseSession, panel: &gor_ui::View3dPanelState, p: &mut Pending) {
    let ExerciseSession { run, saved_runs, ticks_per_frame, view, relief, .. } = s;
    let Some(run) = run else {
        CentralPanel::default().show(ui, |ui| {
            ui.heading("No run yet");
            ui.label("Plan one in Run setup, or open a saved run.");
            for e in saved_runs.iter() {
                if ui.button(format!("Open run: {}", e.label)).clicked() {
                    p.run.push(RunAction::OpenRun(e.id.clone()));
                }
            }
        });
        return;
    };
    let playback = run.playback(*ticks_per_frame);
    let crate::run_mode::RunSession { world, data, controller, cursor, ui: run_ui, .. } = run;
    let Some(run_view) = crate::run_mode::view_of(data, controller, cursor) else { return };
    let inputs = RunScreenInputs { world, run: &run_view, playback: &playback, view3d: panel, saved_runs };
    let out = run_exercise_screen(ui, &inputs, view, relief, run_ui);
    p.ui.extend(out.ui);
    p.run.extend(out.run);
}

fn draw_compare(ui: &mut Ui, s: &mut ExerciseSession, p: &mut Pending) {
    let ExerciseSession { compare, edit, view, relief, .. } = s;
    let crate::compare_mode::CompareSession { choices, baseline, variant, loaded, state, export, import, rerun, cursor_tick, .. } = compare;
    let blank;
    let (world, recorded): (&World, &WorldSnapshot) = match loaded.as_ref() {
        Some(l) => {
            let last = l.variant.states.len().saturating_sub(1);
            (&l.world, &l.variant.states[(*cursor_tick as usize).min(last)])
        }
        None => {
            blank = empty_snapshot(&edit.open_world);
            (&edit.open_world, &blank)
        }
    };
    let cv = CompareView {
        runs: choices,
        baseline: baseline.as_ref(),
        variant: variant.as_ref(),
        comparison: loaded.as_ref().map(|l| &l.comparison),
        answers: loaded.as_ref().map(|l| &l.answers),
    };
    let bv = BundleView { export: export.as_ref(), import: import.as_ref(), rerun: rerun.as_ref() };
    let (ui_actions, actions) = compare_exercise_screen(ui, world, recorded, &cv, &bv, view, relief, state);
    p.ui.extend(ui_actions);
    p.compare.extend(actions);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::AppConfig;
    use crate::view3d::testing::{FakeClient, FakeLog};
    use crate::view3d::{ClientFactory, View3dClient};
    use gor_cli::demo::{Stage3Variant, stage3_plan};
    use gor_core::ids::ExerciseId;
    use std::sync::Mutex;
    use std::time::Instant;

    fn frame(ctx: &Context, core: &mut AppCore) -> Pending {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1360.0, 860.0))),
            ..Default::default()
        };
        let mut pending = Pending::default();
        let mut output = ctx.run_ui(input, |ui| {
            pending = exercise_ui(core, ui);
        });
        output.textures_delta.clear();
        pending
    }

    type Merge = fn(&mut Vec<egui::Event>, &mut Vec<egui::Event>);

    /// One frame with a single button; returns its rectangle and whether it was clicked.
    fn button_frame(ctx: &Context, mut os: Vec<egui::Event>, mut injected: Vec<egui::Event>, time: f64, merge: Merge) -> (egui::Rect, bool) {
        merge(&mut os, &mut injected);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))),
            time: Some(time),
            events: os,
            ..Default::default()
        };
        let (mut rect, mut clicked) = (egui::Rect::NOTHING, false);
        let mut output = ctx.run_ui(input, |ui| {
            CentralPanel::default().show(ui, |ui| {
                let r = ui.button("Open Ukraine map");
                rect = r.rect;
                clicked = r.clicked();
            });
        });
        output.textures_delta.clear();
        (rect, clicked)
    }

    /// The scripted click sequence (move, press, release) with the real cursor moving away and
    /// leaving the window between press and release. Returns whether the button was clicked.
    fn scripted_click_with_real_mouse_in_between(merge: Merge) -> bool {
        let ctx = Context::default();
        let (rect, _) = button_frame(&ctx, vec![], vec![], 0.0, merge);
        let c = rect.center();
        let press = |pressed| egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let mut clicked = false;
        clicked |= button_frame(&ctx, vec![], vec![egui::Event::PointerMoved(c)], 0.1, merge).1;
        clicked |= button_frame(&ctx, vec![], vec![press(true)], 0.2, merge).1;
        let real = vec![egui::Event::PointerMoved(egui::pos2(390.0, 290.0)), egui::Event::PointerGone];
        clicked |= button_frame(&ctx, real, vec![], 0.3, merge).1;
        clicked |= button_frame(&ctx, vec![], vec![press(false)], 0.4, merge).1;
        clicked
    }

    /// Regression (validate/06_map_convert, first run): the click on "Open Ukraine map" was lost
    /// because a real cursor event arrived between the scripted press and release; the script
    /// then failed every later step. While a script runs, the real pointer is ignored.
    #[test]
    fn a_scripted_click_is_not_cancelled_by_the_real_mouse() {
        let plain_append: Merge = |os, injected| os.append(injected);
        assert!(!scripted_click_with_real_mouse_in_between(plain_append), "the real move cancels the click when it is not filtered");
        assert!(scripted_click_with_real_mouse_in_between(script_input), "the scripted click lands");
    }

    /// Only pointer events are dropped; keys, text and focus still reach the window, and the
    /// script's events come last, in order.
    #[test]
    fn script_input_drops_only_the_real_pointer() {
        let key = egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let mut os = vec![
            egui::Event::PointerMoved(egui::pos2(1.0, 1.0)),
            key.clone(),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("a".into()),
            egui::Event::PointerGone,
            egui::Event::WindowFocused(false),
        ];
        let mut injected = vec![egui::Event::PointerMoved(egui::pos2(5.0, 5.0))];
        script_input(&mut os, &mut injected);
        assert_eq!(os, vec![key, egui::Event::Text("a".into()), egui::Event::WindowFocused(false), egui::Event::PointerMoved(egui::pos2(5.0, 5.0))]);
        assert!(injected.is_empty());
    }

    /// The error screen carries the indicative banner like every other screen.
    #[test]
    fn the_error_screen_has_the_indicative_banner() {
        let ctx = Context::default();
        gor_ui::theme::apply(&ctx);
        let panel = ErrorPanel {
            title: "This exercise cannot be opened".into(),
            asset: None,
            message: "broken".into(),
            remedy: "reinstall".into(),
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            error_screen(ui, &panel);
        });
        output.textures_delta.clear();
        let texts: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(texts.iter().any(|t| t == gor_core::INDICATIVE_LABEL), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("This exercise cannot be opened")));
    }

    /// Performance note for the 2D level of detail: one frame of the real Fastiv pack (2,154
    /// buildings, 203 supports) at whole-pack zoom and at street zoom, layout plus tessellation.
    #[test]
    fn fastiv_2d_frames_are_cheap_at_every_zoom() {
        use gor_ui::canvas2d::canvas_2d;
        use gor_ui::{Camera2d, ReliefCache, ViewState};
        let assets = gor_cli::AssetRoot::discover(None).expect("repository assets");
        let world = gor_cli::worlds::load_baseline(&assets, "ukraine-fastiv-power").expect("the Fastiv pack");
        let engine = gor_cli::demo::stage1_engine(world.clone()).expect("preview engine");
        let snapshot = engine.snapshot().clone();
        let ctx = Context::default();
        gor_ui::theme::apply(&ctx);
        let mut view = ViewState::default();
        let mut relief = ReliefCache::default();
        let frame_ms = |view: &mut ViewState, relief: &mut ReliefCache| {
            let run = |view: &mut ViewState, relief: &mut ReliefCache| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 800.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    CentralPanel::no_frame().show(ui, |ui| {
                        canvas_2d(ui, &world, &snapshot, view, relief);
                    });
                });
                out.textures_delta.clear();
                let _ = ctx.tessellate(out.shapes, 1.0);
            };
            for _ in 0..3 {
                run(view, relief); // fit settles, relief textures build
            }
            let t = Instant::now();
            for _ in 0..10 {
                run(view, relief);
            }
            t.elapsed().as_secs_f64() * 100.0
        };
        let whole = frame_ms(&mut view, &mut relief);
        let stats_whole = view.entity_stats;
        eprintln!("[perf] whole-pack camera: {:?}", view.camera);
        view.camera = Camera2d::new([4_000.0, 1_700.0], 0.4);
        let street = frame_ms(&mut view, &mut relief);
        let stats_street = view.entity_stats;
        eprintln!("[perf] Fastiv 2D frame (debug build): whole pack {whole:.1} ms {stats_whole:?}; street zoom {street:.1} ms {stats_street:?}");
        assert!(stats_whole.cells > 0 && stats_whole.clustered > 100, "dense small houses are folded into cells: {stats_whole:?}");
        assert!(stats_street.footprints > 0 || stats_street.supports > 0, "{stats_street:?}");
        assert!(whole < 150.0 && street < 150.0, "whole {whole:.1} ms, street {street:.1} ms");
    }

    /// Drawing every screen of every mode, many times, asks for nothing and moves no time.
    #[test]
    fn drawing_never_advances_time_and_never_asks_for_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let log = Arc::new(Mutex::new(FakeLog::default()));
        let factory: ClientFactory = Box::new(move || Box::new(FakeClient::new(log.clone())) as Box<dyn View3dClient>);
        let mut core = AppCore::new(AppConfig { profile_dir: Some(tmp.path().to_path_buf()), no_3d: true, ..Default::default() }, factory);
        core.apply(UiAction::OpenExercise(ExerciseId::new("ridge-road").unwrap()), Instant::now());
        let ctx = Context::default();
        gor_ui::theme::apply(&ctx);
        let s = core.session.as_ref().unwrap();
        let plan = stage3_plan(&s.edit.open_world, &s.profiles.registry, Stage3Variant::Baseline).unwrap();
        for mode in Mode::ALL {
            core.apply_host(HostAction::SetMode(mode));
            if mode == Mode::Run {
                core.apply_host(HostAction::SetMode(Mode::RunSetup));
                core.apply_run_action(RunAction::CompilePlan(plan.clone()));
                assert_eq!(core.mode(), Some(Mode::Run));
            }
            for _ in 0..6 {
                let p = frame(&ctx, &mut core);
                assert!(
                    p.ui.is_empty() && p.editor.is_empty() && p.run.is_empty() && p.compare.is_empty() && p.host.is_empty(),
                    "{mode:?}: drawing alone emitted something"
                );
                assert!(!core.advance_frame(), "{mode:?}: a paused app does not ask for more frames");
            }
            assert_eq!(core.session.as_ref().unwrap().tick(), 0, "{mode:?}: the preview did not move");
            if mode == Mode::Run {
                assert_eq!(core.tick(), Some(0), "the new run waits at tick 0");
            }
        }
    }
}
