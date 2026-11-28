//! # Stage 3 screens: profiles, run setup, replay, dashboard, event log, metrics
//!
//! A scenario author **creates a drone profile through the UI, sets its speed and battery
//! capacity, assigns waypoints on the map, chooses how it behaves during a telemetry outage,
//! schedules the outage, runs it and replays what happened**, seeing what the vehicle recorded
//! and when each observation reached the dashboard.
//!
//! Like every other screen of this crate these are **pure functions of state returning
//! actions**. The actions are a separate enum, [`RunAction`] (never [`crate::UiAction`], which the
//! desktop host matches exhaustively). The UI holds no engine: the host owns the
//! `gor_sim::Engine` / `RunController`, the profile registry and the store, and refreshes a
//! read-only [`RunView`] every frame.
//!
//! | Screen | Function | State it mutates (view state only) | Returns |
//! | --- | --- | --- | --- |
//! | Profiles | [`profiles_screen`] | [`ProfilesState`] | `Vec<RunAction>` |
//! | Run setup (form + map) | [`run_setup_screen`] | [`RunSetupState`], [`crate::ViewState`], [`crate::ReliefCache`] | `Vec<RunAction>` |
//! | Waypoint placement | [`run_canvas_overlay`] | [`RunSetupState`] | `Vec<RunAction>` |
//! | Replay / dashboard / log / metrics | [`run_exercise_screen`] | [`RunUiState`], [`crate::ViewState`] | [`RunScreenOutput`] |
//!
//! ## How the host drives them
//!
//! ```ignore
//! // --- profiles: every frame the profiles screen is shown ---------------------------------
//! let view = ProfilesView { registry: &registry, drafts: &drafts, feedback: feedback.as_ref() };
//! for action in gor_ui::run_ui::profiles_screen(ui, &view, &mut profiles_state) {
//!     match action {
//!         // The only way a version is created. Validate again, then add:
//!         RunAction::SaveProfileVersion(draft) => match draft.validate() {
//!             Ok(profile) => { let v = registry.add(profile); store.save_profile(..)?; feedback = Some(ProfileFeedback::Saved(v)); }
//!             Err(errors) => feedback = Some(ProfileFeedback::Error(format!("{errors:?}"))),
//!         },
//!         // The UI already opened the editor on the copy; nothing is stored until Save version.
//!         RunAction::DuplicateProfile { .. } => {}
//!         RunAction::SaveProfileDraft { name, draft } => drafts.save(name, draft),
//!         RunAction::DeleteProfileDraft(name) => drafts.delete(&name),
//!         RunAction::UseProfileInRun(id) => router.open_run_setup_with(id),
//!         _ => {}
//!     }
//! }
//!
//! // --- run setup: form on the left, the existing 2D map with the waypoint overlay ------------
//! let ctx = SetupContext { world: &world, registry: &registry, drafts: &drafts, plan_errors: &plan_errors };
//! for action in run_setup_screen(ui, &ctx, &mut setup_state, &mut view, &mut relief) {
//!     match action {
//!         RunAction::PlanEdited => plan_errors.clear(), // the errors shown were for the previous text
//!         RunAction::CompilePlan(plan) => match RunManifest::compile(&world, &plan, &registry) {
//!             Ok(manifest) => { engine = Engine::new(world.clone(), manifest)?; recorded = false; go_to_run_screen(); }
//!             Err(errors) => plan_errors = errors,      // shown beside the offending field
//!         },
//!         _ => {}
//!     }
//! }
//!
//! // --- the run screen: replay, dashboard, event log, metrics beside the canvas ------------
//! // `cursor` is a ReplayCursor the host owns. While the run is live the host steps the
//! // controller; once `engine.is_finished()` it builds a RunData once (RunRecord + RunMetrics).
//! let run_view = match &run_data { Some(d) => d.view(cursor.tick, cursor.playing), None => RunView::live(engine, cursor.tick, cursor.playing) };
//! let out = run_exercise_screen(ui, &RunScreenInputs { world: &world, run: &run_view, playback: &controller_status, view3d: &view3d, saved_runs: &saved }, &mut view, &mut relief, &mut run_ui);
//! for a in &out.run {
//!     cursor.apply(a, run_view.final_tick());   // SeekTick / SetReplay
//!     run_ui.apply(a);                           // Filter / ClearFilter (the screen already did)
//!     match a { RunAction::SaveRun => store.save_run(RunRecord::from_engine(&engine)), RunAction::OpenRun(id) => .., _ => {} }
//! }
//! for a in &out.ui { view.apply(a); host.handle(a); }  // Pause/Resume/Step/Reset/Select/...
//! // Each frame: if cursor.playing { cursor.advance(ticks_per_frame, run_view.final_tick()); }
//! // The canvas, inspector and 3D view show `run_view.snapshot()` = `recording[cursor]`: the
//! // recorded state, exactly what the user saw. Copy it into the 3D worker request as usual.
//! ```
//!
//! ## What is deliberately not here
//!
//! * A profile can only be given a new behaviour that the engine implements. The editor says so
//!   permanently ([`profiles_screen::LIMITATION_NOTE`]) and lists unsupported properties.
//! * The UI never runs or advances anything: `CompilePlan` is a request, the host compiles it with
//!   `RunManifest::compile` and returns the `PlanError`s.

pub mod dashboard;
pub mod event_log;
pub mod metrics_panel;
pub mod palette;
pub mod plan_draft;
pub mod profiles_screen;
pub mod replay;
pub mod run_overlay;
pub mod run_screen;
pub mod run_setup_screen;
pub mod run_view;
pub mod table;
pub mod widgets;

#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests_profiles;
#[cfg(test)]
mod tests_replay;
#[cfg(test)]
mod tests_setup;
#[cfg(test)]
mod user_story;

use gor_analysis::EventFilter;
use gor_core::ids::{ProfileId, RunId};
use gor_profiles::ProfileDraft;
use gor_sim::RunPlan;

pub use dashboard::{DashRow, DashboardState, SortColumn, dashboard_rows, dashboard_summary_line};
pub use event_log::{EventLogState, filter_events};
pub use metrics_panel::MetricsState;
pub use plan_draft::{AerialDraft, AirSource, GroundDraft, OutageDraft, RunSetupState, VehicleDraft, WaypointDraft};
pub use profiles_screen::{ProfileFeedback, ProfilesState, ProfilesView, profiles_screen};
pub use replay::{ReplayCursor, TimelineModel, timeline_model};
pub use run_overlay::run_canvas_overlay;
pub use run_screen::{RunScreenInputs, RunScreenOutput, RunTab, RunUiState, SavedRunEntry, run_exercise_screen};
pub use run_setup_screen::{SetupContext, run_setup_screen};
pub use run_view::{RunData, RunResults, RunView};

/// Everything the Stage 3 screens can ask the host to do.
///
/// Buttons only *emit* these; nothing here changes the engine by itself. `SeekTick`,
/// `SetReplay`, `Filter` and `ClearFilter` are view state: the screens already applied the filter to
/// their [`RunUiState`]; the host applies the cursor ones to its [`ReplayCursor`].
#[derive(Clone, Debug, PartialEq)]
pub enum RunAction {
    /// Store the draft as the next version of its profile ID (the host validates again).
    SaveProfileVersion(ProfileDraft),
    /// The author duplicated a profile under a new ID and name. The editor already shows the copy;
    /// nothing is stored until [`RunAction::SaveProfileVersion`].
    DuplicateProfile { from: ProfileId, new_id: String, new_name: String },
    /// Keep an unfinished draft (possibly "unknown") under `name`.
    SaveProfileDraft { name: String, draft: ProfileDraft },
    /// Forget a stored draft.
    DeleteProfileDraft(String),
    /// Take the saved profile into run setup.
    UseProfileInRun(ProfileId),
    /// Some part of the run-setup form changed (so errors returned for the old text are stale).
    PlanEdited,
    /// Compile this plan and start the run; return the `PlanError`s to show beside the fields.
    CompilePlan(RunPlan),
    /// Save the finished run through the store.
    SaveRun,
    /// Open a saved run for replay.
    OpenRun(RunId),
    /// Move the replay cursor to this tick.
    SeekTick(u64),
    /// Start (`true`) or stop (`false`) advancing the replay cursor.
    SetReplay(bool),
    /// Show only the events this filter selects (pushed by a clicked metric).
    Filter(EventFilter),
    /// Show every event again.
    ClearFilter,
}
