//! Run metrics and paired comparison; one implementation for the UI and for export.
//!
//! * [`RunMetrics::from_record`] computes every metric of brief 04 step 2 from a
//!   [`gor_sim::RunRecord`], building on [`gor_sim::RunSummary::compute`]; and
//!   [`metrics_csv`] writes them as a deterministic CSV.
//! * [`evidence`] turns a [`MetricId`] into the [`EventFilter`] that selects exactly
//!   the events the metric is made of, and the tick the replay cursor jumps to.
//! * [`Comparison::new`] lays two runs side by side: every input, integer deltas, and
//!   the recorded cause of each missed inspection. A cause is claimed only when an
//!   event with the matching reason exists. [`demo_answers`] derives the three
//!   answers the final demonstration needs.
//!
//! Pure Rust: no I/O, no clock, no floats, ordered collections only.

#![forbid(unsafe_code)]

mod comparison;
mod demo;
mod evidence;
mod metrics;

pub use comparison::{
    ABSENT, Cause, Comparability, Comparison, DeltaMetric, DisconnectedObservation, GainedStop,
    InputDiff, InputKind, MetricDelta, MissedStop, ObservationOutcome, ServiceWindow, cause_phrase,
    revision_label,
};
pub use demo::{DashboardArrival, DemoAnswers, demo_answers};
pub use evidence::{Delivery, EventClause, EventFilter, Evidence, MetricId, evidence};
pub use metrics::{
    BlockedAt, CSV_COLUMNS, Inspections, Interval, ObservationCounts, ProfileVersion, RunFacts,
    RunMetrics, VehicleMetrics, clipped_outage_union, metrics_csv,
};
