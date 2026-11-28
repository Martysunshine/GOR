//! # Stage 4 screens: compare two runs, trace a miss, export / import / rerun a bundle
//!
//! A reviewer picks two saved runs, sees exactly what differs (every input, side by side), the
//! metric deltas, the recorded cause of each missed inspection, what the drone recorded while
//! disconnected and when it reached the dashboard, and can export, import and rerun a portable
//! evidence bundle.
//!
//! Like every other screen these are **pure functions of state returning actions**. The actions
//! are a separate enum, [`CompareAction`] (never [`crate::UiAction`], which the host matches
//! exhaustively). The UI holds no engine, store or bundle code: the host fills the read-only
//! [`CompareView`] and [`BundleView`] every frame; the only mutable state is the view state
//! [`CompareUiState`] (the "common inputs locked" box, the path fields, the selected tab).
//!
//! | Piece | Function | Returns |
//! | --- | --- | --- |
//! | Pickers, input differences | [`compare_screen`] | `Vec<CompareAction>` |
//! | Metrics side by side + deltas | [`metrics_table`] | `Vec<CompareAction>` |
//! | Missed inspections and causes | [`cause_panel`] | `Vec<CompareAction>` |
//! | The three demonstration answers | [`answers_panel`] | `Vec<CompareAction>` |
//! | Export / import / rerun | [`bundle_panel`] | `Vec<CompareAction>` |
//! | Everything composed around the 2D canvas | [`compare_exercise_screen`] | `(Vec<UiAction>, Vec<CompareAction>)` |
//!
//! ## How the host drives it
//!
//! ```ignore
//! // Fill the views (read-only) from the store and the analysis crate:
//! let runs: Vec<RunChoice> = store.list_runs()?.runs.iter().map(|l| RunChoice {
//!     id: l.run_id.clone(), title: l.plan_title.clone(), exercise: l.exercise_id.to_string(),
//!     revision: l.revision_id.as_ref().map(|r| r.to_string()), final_tick: l.final_tick,
//!     event_digest: l.event_digest.clone(), comparable: l.comparable }).collect();
//! // After PickBaseline/PickVariant (both chosen): open both records once, compute once, cache:
//! let comparison = gor_analysis::Comparison::new(&baseline_record, &variant_record);
//! let answers = gor_analysis::demo_answers(&comparison);
//! let view = CompareView { runs: &runs, baseline: baseline_id.as_ref(), variant: variant_id.as_ref(),
//!                          comparison: Some(&comparison), answers: Some(&answers) };
//! let bundle = BundleView { export: export_outcome.as_ref(), import: import_outcome.as_ref(), rerun: rerun_outcome.as_ref() };
//! let (ui_actions, actions) = compare_exercise_screen(ui, &world, &recorded_snapshot, &view, &bundle,
//!                                                      &mut view_state, &mut relief, &mut compare_state);
//! for a in &actions { match a {
//!     CompareAction::SelectMetric { vehicle, metric } => {
//!         let ev = gor_analysis::evidence(&variant_record, vehicle.as_ref(), *metric);
//!         event_filter = ev.event_filter;          // the event list shows exactly these events
//!         cursor.tick = ev.cursor_tick;            // the replay cursor jumps there
//!     }
//!     CompareAction::SeekTick(t) => cursor.tick = *t,
//!     // recorded_snapshot = variant_record.states[cursor.tick] (what the user saw), world = the variant's world
//!     CompareAction::ExportBundle { path } => { /* BundleBuilder ... write_bundle; set ExportOutcome::Done / Failed */ }
//!     CompareAction::ImportBundle { path } => { /* import_bundle(&bytes) -> ImportOutcome::Imported(summary) / Failed(..) */ }
//!     CompareAction::RerunBundle => { /* gor_bundle::rerun(&imported, scratch) -> RerunOutcome */ }
//!     CompareAction::OpenReport => { /* open imported.report_html */ }
//!     CompareAction::Close => router.back(),
//!     _ => {}
//! } }
//! ```

mod answers_panel;
mod bundle_panel;
mod cause_panel;
mod compare_screen;
mod exercise;
mod metrics_table;
mod state;
mod views;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

pub use answers_panel::{AnswerRow, answer_rows, answers_panel};
pub use bundle_panel::{
    CHECKSUMS_ONLY_LABEL, NO_RUN_LOADED, NOTE_CHECKSUMS, REPRODUCED_LABEL, bundle_panel, format_size,
};
pub use cause_panel::{CauseRow, cause_panel, cause_rows, cause_text, cause_tick};
pub use compare_screen::{
    INPUTS_MATCHED, LOCK_LABEL, NOT_MATCHED_BANNER, compare_screen, input_rows, not_comparable_text, run_label,
};
pub use exercise::compare_exercise_screen;
pub use metrics_table::{DEFINITIONS, MetricRow, metric_button_name, metric_rows, metrics_table, vehicle_metric_rows};
pub use state::{CompareAction, CompareTab, CompareUiState, DEFAULT_EXPORT_NAME};
pub use views::{
    BundleView, CompareView, ExportOutcome, ExportResult, ImportFailure, ImportOutcome, ImportSummary, RerunOutcome,
    RunChoice,
};
