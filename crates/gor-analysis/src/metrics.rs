//! Run metrics: the numbers brief 04 step 2 defines, computed once from a
//! [`RunRecord`] for both the UI and the exported bundle.
//!
//! Everything is built on [`RunSummary::compute`] (the single source of the
//! per-vehicle counts, energy and outage time) plus the recorded observation
//! list. Nothing is a float: ratios are kept as two integers (or the explicit
//! [`Inspections::NoneAssigned`]) and Wh are decimal strings from
//! [`gor_core::units`].

use gor_core::ids::{ProfileId, SegmentId, StopId, VehicleId};
use gor_core::units::{format_decimal, uj_as_wh};
use gor_sim::{ObservationFate, RunRecord, RunSummary, TimedEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Completed over assigned unique stop IDs. With nothing assigned the value is
/// [`Inspections::NoneAssigned`]; it is never a ratio with a zero denominator.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Inspections {
    /// "No assigned inspections".
    NoneAssigned,
    /// `completed` of `assigned` unique stop IDs (`completed <= assigned`).
    Counts { completed: u64, assigned: u64 },
}

impl Inspections {
    /// Build from the unique assigned and completed stop IDs. Completed stops
    /// that are not assigned are not counted.
    pub fn from_sets(assigned: &BTreeSet<StopId>, completed: &BTreeSet<StopId>) -> Inspections {
        if assigned.is_empty() {
            return Inspections::NoneAssigned;
        }
        Inspections::Counts {
            completed: completed.intersection(assigned).count() as u64,
            assigned: assigned.len() as u64,
        }
    }

    /// Completed unique stops (0 when none are assigned).
    pub fn completed(&self) -> u64 {
        match self {
            Inspections::NoneAssigned => 0,
            Inspections::Counts { completed, .. } => *completed,
        }
    }

    /// Assigned unique stops (0 when none are assigned).
    pub fn assigned(&self) -> u64 {
        match self {
            Inspections::NoneAssigned => 0,
            Inspections::Counts { assigned, .. } => *assigned,
        }
    }

    pub fn is_none_assigned(&self) -> bool {
        matches!(self, Inspections::NoneAssigned)
    }

    /// `"2 of 3"` or `"no assigned inspections"`.
    pub fn label(&self) -> String {
        match self {
            Inspections::NoneAssigned => "no assigned inspections".to_string(),
            Inspections::Counts {
                completed,
                assigned,
            } => format!("{completed} of {assigned}"),
        }
    }
}

/// Observation counts. `captured = delivered + overflow + undelivered` and
/// `delivered = immediate + delayed`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservationCounts {
    pub captured: u64,
    /// Reached the dashboard, immediately or flushed later.
    pub delivered: u64,
    /// Delivered at the capture tick.
    pub immediate: u64,
    /// Delivered with `delivery_tick > capture_tick`.
    pub delayed: u64,
    /// Still on board when the run ended.
    pub undelivered: u64,
    /// Lost because the on-board buffer was full.
    pub overflow: u64,
}

impl ObservationCounts {
    fn add(&mut self, other: &ObservationCounts) {
        self.captured = self.captured.saturating_add(other.captured);
        self.delivered = self.delivered.saturating_add(other.delivered);
        self.immediate = self.immediate.saturating_add(other.immediate);
        self.delayed = self.delayed.saturating_add(other.delayed);
        self.undelivered = self.undelivered.saturating_add(other.undelivered);
        self.overflow = self.overflow.saturating_add(other.overflow);
    }
}

/// A half-open tick interval `[start_tick, end_tick)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Interval {
    pub start_tick: u64,
    pub end_tick: u64,
}

impl Interval {
    pub fn len(&self) -> u64 {
        self.end_tick.saturating_sub(self.start_tick)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn contains(&self, tick: u64) -> bool {
        self.start_tick <= tick && tick < self.end_tick
    }
}

/// The first closed-segment block of a vehicle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedAt {
    pub tick: u64,
    pub segment_id: SegmentId,
}

/// One vehicle's pinned profile version.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProfileVersion {
    pub vehicle_id: VehicleId,
    pub profile_id: ProfileId,
    /// Content hash of the exact profile version.
    pub profile_hash: String,
}

/// Facts about the run itself, shown beside the timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFacts {
    pub title: String,
    pub exercise_id: String,
    /// `None`: the unedited baseline.
    pub scenario_revision: Option<String>,
    pub base_hash: String,
    pub world_hash: String,
    pub manifest_hash: String,
    pub model_version: String,
    pub tick_ms: u32,
    pub seed: u64,
    /// `clear` or `rain`.
    pub weather: String,
    pub duration_ticks: u64,
    /// The last recorded tick.
    pub final_tick: u64,
    pub finished: bool,
    pub truncated: bool,
    /// `finished && !truncated`: only such runs may be compared.
    pub comparable: bool,
    pub event_count: u64,
    pub event_digest: String,
    /// Profile id and hash per vehicle, in vehicle-ID order.
    pub profiles: Vec<ProfileVersion>,
}

/// One vehicle's metrics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleMetrics {
    pub vehicle_id: VehicleId,
    pub profile_id: ProfileId,
    pub profile_hash: String,
    pub inspections: Inspections,
    /// Unique assigned stop IDs, ascending.
    pub assigned_stops: Vec<StopId>,
    /// Unique assigned stops with an `inspection.completed` event, ascending.
    pub completed_stops: Vec<StopId>,
    /// Assigned stops without one, ascending.
    pub unfinished_stops: Vec<StopId>,
    pub energy_start_uj: i64,
    pub energy_end_uj: i64,
    /// Starting minus ending energy.
    pub energy_used_uj: i64,
    pub energy_start_wh: String,
    pub energy_end_wh: String,
    pub energy_used_wh: String,
    pub observations: ObservationCounts,
    pub first_blocked: Option<BlockedAt>,
    pub first_exhausted_tick: Option<u64>,
}

/// Metrics of a whole run: run-wide figures and one entry per vehicle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMetrics {
    pub facts: RunFacts,
    /// Unique stops across all vehicles.
    pub inspections: Inspections,
    /// Sum over vehicles.
    pub energy_start_uj: i64,
    pub energy_end_uj: i64,
    pub energy_used_uj: i64,
    pub energy_start_wh: String,
    pub energy_end_wh: String,
    pub energy_used_wh: String,
    /// Union of the outage intervals clipped to `[0, final_tick)`.
    pub unavailable_ticks: u64,
    pub unavailable_ms: u64,
    /// `unavailable_ms` as seconds, e.g. `"15.0"`.
    pub unavailable_seconds: String,
    /// The merged, clipped outage intervals.
    pub outage_intervals: Vec<Interval>,
    /// Sum over vehicles.
    pub observations: ObservationCounts,
    /// In vehicle-ID order.
    pub vehicles: Vec<VehicleMetrics>,
}

impl RunMetrics {
    /// Compute every metric of `record`. Pure: the same record always gives the
    /// same value.
    pub fn from_record(record: &RunRecord) -> RunMetrics {
        let manifest = &record.manifest;
        let summary = RunSummary::compute(
            manifest,
            &record.events,
            &record.observations,
            &record.states,
        );
        let plan = &manifest.plan;

        let mut vehicles = Vec::with_capacity(summary.vehicles.len());
        let mut profiles = Vec::with_capacity(summary.vehicles.len());
        let mut run_assigned: BTreeSet<StopId> = BTreeSet::new();
        let mut run_completed: BTreeSet<StopId> = BTreeSet::new();
        let mut totals = ObservationCounts::default();
        let (mut start, mut end) = (0i64, 0i64);
        for v in &summary.vehicles {
            let assigned: BTreeSet<StopId> = v.assigned_stops.iter().cloned().collect();
            let completed: BTreeSet<StopId> = v
                .completed_stops
                .iter()
                .filter(|s| assigned.contains(*s))
                .cloned()
                .collect();
            let unfinished: Vec<StopId> = assigned.difference(&completed).cloned().collect();
            let immediate = record
                .observations
                .iter()
                .filter(|o| o.vehicle == v.vehicle_id)
                .filter(|o| matches!(o.fate, ObservationFate::Delivered { delivery_tick } if delivery_tick == o.capture_tick))
                .count() as u64;
            let counts = ObservationCounts {
                captured: v.captured,
                delivered: v.delivered,
                immediate,
                delayed: v.delayed,
                undelivered: v.undelivered,
                overflow: v.overflow,
            };
            totals.add(&counts);
            start = start.saturating_add(v.energy_start_uj);
            end = end.saturating_add(v.energy_end_uj);
            let assignment = manifest.assignment(&v.vehicle_id);
            let (profile_id, profile_hash) = assignment.map_or_else(
                || (ProfileId::new("unknown").expect("valid id"), String::new()),
                |a| (a.profile_id.clone(), a.profile_hash.clone()),
            );
            profiles.push(ProfileVersion {
                vehicle_id: v.vehicle_id.clone(),
                profile_id: profile_id.clone(),
                profile_hash: profile_hash.clone(),
            });
            run_assigned.extend(assigned.iter().cloned());
            run_completed.extend(completed.iter().cloned());
            vehicles.push(VehicleMetrics {
                vehicle_id: v.vehicle_id.clone(),
                profile_id,
                profile_hash,
                inspections: Inspections::from_sets(&assigned, &completed),
                assigned_stops: assigned.into_iter().collect(),
                completed_stops: completed.into_iter().collect(),
                unfinished_stops: unfinished,
                energy_start_uj: v.energy_start_uj,
                energy_end_uj: v.energy_end_uj,
                energy_used_uj: v.energy_used_uj,
                energy_start_wh: uj_as_wh(v.energy_start_uj),
                energy_end_wh: uj_as_wh(v.energy_end_uj),
                energy_used_wh: uj_as_wh(v.energy_used_uj),
                observations: counts,
                first_blocked: v.first_blocked.as_ref().map(|b| BlockedAt {
                    tick: b.tick,
                    segment_id: b.segment_id.clone(),
                }),
                first_exhausted_tick: v.first_exhausted_tick,
            });
        }

        let outage_intervals = clipped_outage_union(record, summary.final_tick);
        let unavailable_ms = summary.outage_ticks.saturating_mul(u64::from(plan.tick_ms));
        let used = start.saturating_sub(end);
        let facts = RunFacts {
            title: plan.title.clone(),
            exercise_id: plan.exercise.exercise_id.to_string(),
            scenario_revision: plan.exercise.revision_id.as_ref().map(ToString::to_string),
            base_hash: plan.exercise.base_hash.clone(),
            world_hash: manifest.world_hash.clone(),
            manifest_hash: summary.manifest_hash.clone(),
            model_version: manifest.model_version.clone(),
            tick_ms: plan.tick_ms,
            seed: plan.seed,
            weather: plan.weather.key().to_string(),
            duration_ticks: summary.duration_ticks,
            final_tick: summary.final_tick,
            finished: summary.finished,
            truncated: summary.truncated,
            comparable: summary.comparable,
            event_count: summary.event_count,
            event_digest: summary.event_digest.clone(),
            profiles,
        };
        RunMetrics {
            facts,
            inspections: Inspections::from_sets(&run_assigned, &run_completed),
            energy_start_uj: start,
            energy_end_uj: end,
            energy_used_uj: used,
            energy_start_wh: uj_as_wh(start),
            energy_end_wh: uj_as_wh(end),
            energy_used_wh: uj_as_wh(used),
            unavailable_ticks: summary.outage_ticks,
            unavailable_ms,
            unavailable_seconds: seconds(unavailable_ms),
            outage_intervals,
            observations: totals,
            vehicles,
        }
    }

    /// One vehicle's metrics.
    pub fn vehicle(&self, id: &VehicleId) -> Option<&VehicleMetrics> {
        self.vehicles.iter().find(|v| &v.vehicle_id == id)
    }

    /// Canonical JSON (integers and strings only).
    pub fn to_json(&self) -> String {
        gor_core::canon::to_canonical_string(self).expect("metrics are integer-only")
    }
}

/// Milliseconds as seconds with at least one decimal, e.g. `15000 -> "15.0"`.
fn seconds(ms: u64) -> String {
    format_decimal(i64::try_from(ms).unwrap_or(i64::MAX), 3, 1)
}

/// The union of the telemetry outage intervals `[start, end)` clipped to
/// `[0, final_tick)`, as sorted, disjoint, non-adjacent intervals. Its total
/// length equals [`RunSummary::outage_ticks`].
pub fn clipped_outage_union(record: &RunRecord, final_tick: u64) -> Vec<Interval> {
    let mut spans: Vec<Interval> = record
        .manifest
        .events
        .iter()
        .filter(|e| e.kind == TimedEventKind::TelemetryOutage)
        .map(|e| Interval {
            start_tick: e.start_tick,
            end_tick: e.end_tick.min(final_tick),
        })
        .filter(|i| !i.is_empty())
        .collect();
    spans.sort_unstable();
    let mut merged: Vec<Interval> = Vec::with_capacity(spans.len());
    for s in spans {
        match merged.last_mut() {
            Some(last) if s.start_tick <= last.end_tick => {
                last.end_tick = last.end_tick.max(s.end_tick)
            }
            _ => merged.push(s),
        }
    }
    merged
}

// ---------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------

/// The column names of [`metrics_csv`], in order. Units are in the names.
pub const CSV_COLUMNS: [&str; 21] = [
    "scope",
    "vehicle_id",
    "profile_id",
    "profile_hash",
    "inspections_status",
    "inspections_completed",
    "inspections_assigned",
    "energy_start_wh",
    "energy_end_wh",
    "energy_used_wh",
    "unavailable_ticks",
    "unavailable_seconds",
    "observations_captured",
    "observations_delivered",
    "observations_immediate",
    "observations_delayed",
    "observations_undelivered",
    "observations_overflow",
    "first_blocked_tick",
    "first_blocked_segment",
    "first_exhausted_tick",
];

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn csv_row(fields: &[String]) -> String {
    let mut line = fields
        .iter()
        .map(|f| csv_field(f))
        .collect::<Vec<_>>()
        .join(",");
    line.push('\n');
    line
}

fn status(i: &Inspections) -> &'static str {
    if i.is_none_assigned() {
        "none_assigned"
    } else {
        "assigned"
    }
}

fn count_cells(c: &ObservationCounts) -> [String; 6] {
    [
        c.captured.to_string(),
        c.delivered.to_string(),
        c.immediate.to_string(),
        c.delayed.to_string(),
        c.undelivered.to_string(),
        c.overflow.to_string(),
    ]
}

/// The metrics as a deterministic CSV: one header row, the run row, then one
/// row per vehicle in ID order. `\n` line endings, integers and decimal
/// strings only. Service availability is a run-level fact, so the
/// `unavailable_*` columns are filled on the run row only; blank cells mean
/// "not applicable".
pub fn metrics_csv(metrics: &RunMetrics) -> String {
    let mut out = csv_row(&CSV_COLUMNS.map(str::to_string));
    let mut cells: Vec<String> = vec![
        "run".into(),
        String::new(),
        String::new(),
        String::new(),
        status(&metrics.inspections).into(),
        metrics.inspections.completed().to_string(),
        metrics.inspections.assigned().to_string(),
        metrics.energy_start_wh.clone(),
        metrics.energy_end_wh.clone(),
        metrics.energy_used_wh.clone(),
        metrics.unavailable_ticks.to_string(),
        metrics.unavailable_seconds.clone(),
    ];
    cells.extend(count_cells(&metrics.observations));
    cells.extend([String::new(), String::new(), String::new()]);
    out.push_str(&csv_row(&cells));
    for v in &metrics.vehicles {
        let mut cells: Vec<String> = vec![
            "vehicle".into(),
            v.vehicle_id.to_string(),
            v.profile_id.to_string(),
            v.profile_hash.clone(),
            status(&v.inspections).into(),
            v.inspections.completed().to_string(),
            v.inspections.assigned().to_string(),
            v.energy_start_wh.clone(),
            v.energy_end_wh.clone(),
            v.energy_used_wh.clone(),
            String::new(),
            String::new(),
        ];
        cells.extend(count_cells(&v.observations));
        cells.push(
            v.first_blocked
                .as_ref()
                .map_or_else(String::new, |b| b.tick.to_string()),
        );
        cells.push(
            v.first_blocked
                .as_ref()
                .map_or_else(String::new, |b| b.segment_id.to_string()),
        );
        cells.push(
            v.first_exhausted_tick
                .map_or_else(String::new, |t| t.to_string()),
        );
        out.push_str(&csv_row(&cells));
    }
    out
}
