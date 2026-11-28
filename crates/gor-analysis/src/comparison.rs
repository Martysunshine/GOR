//! Paired comparison of two runs (brief 04 step 1): every input side by side,
//! integer deltas for every metric, and the recorded cause of every inspection
//! the variant missed. A cause is claimed **only** when an event with the
//! matching reason exists in the variant's log.

use crate::metrics::{Inspections, RunMetrics};
use gor_core::event::{ENTITY_TELEMETRY, Event, EventKind, Reason};
use gor_core::geom::PosMm;
use gor_core::ids::{ObservationId, SegmentId, StopId, VehicleId};
use gor_sim::{ObservationFate, ResolvedPath, RunManifest, RunRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Text shown for a value that does not exist on one side.
pub const ABSENT: &str = "(absent)";

/// Whether an input is the same on both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    Locked,
    Changed,
}

/// One input compared field by field. Values are display text; integers are
/// written in full.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputDiff {
    /// A dotted name such as `run.seed` or `vehicle.rover-1.profile_hash`.
    pub field: String,
    pub baseline: String,
    pub variant: String,
    pub kind: InputKind,
}

impl InputDiff {
    fn new(field: impl Into<String>, baseline: String, variant: String) -> InputDiff {
        let kind = if baseline == variant {
            InputKind::Locked
        } else {
            InputKind::Changed
        };
        InputDiff {
            field: field.into(),
            baseline,
            variant,
            kind,
        }
    }

    /// The fields that describe the scenario edit itself. They are the
    /// *intended* difference of a baseline / variant pair, so they do not
    /// break the "locked common inputs" rule.
    pub fn is_scenario_edit(&self) -> bool {
        self.field == "scenario.revision_id"
            || self.field == "scenario.world_hash"
            || self.field.starts_with("scenario.closed_segments.")
    }
}

/// The metrics that are compared. Ratios are compared as two integers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeltaMetric {
    InspectionsCompleted,
    InspectionsAssigned,
    EnergyUsedUj,
    /// Run-wide only.
    UnavailableTicks,
    ObservationsCaptured,
    ObservationsDelivered,
    ObservationsImmediate,
    ObservationsDelayed,
    ObservationsUndelivered,
    ObservationsOverflow,
}

impl DeltaMetric {
    pub fn key(self) -> &'static str {
        match self {
            DeltaMetric::InspectionsCompleted => "inspections_completed",
            DeltaMetric::InspectionsAssigned => "inspections_assigned",
            DeltaMetric::EnergyUsedUj => "energy_used_uj",
            DeltaMetric::UnavailableTicks => "unavailable_ticks",
            DeltaMetric::ObservationsCaptured => "observations_captured",
            DeltaMetric::ObservationsDelivered => "observations_delivered",
            DeltaMetric::ObservationsImmediate => "observations_immediate",
            DeltaMetric::ObservationsDelayed => "observations_delayed",
            DeltaMetric::ObservationsUndelivered => "observations_undelivered",
            DeltaMetric::ObservationsOverflow => "observations_overflow",
        }
    }
}

/// One metric on both sides. `delta = variant - baseline`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricDelta {
    /// `None`: the run-wide value.
    pub vehicle: Option<VehicleId>,
    pub metric: DeltaMetric,
    pub baseline: i64,
    pub variant: i64,
    pub delta: i64,
}

/// Why a stop was missed. Every variant except [`Cause::NoRecordedCause`] and
/// [`Cause::NotAssignedInVariant`] names the variant-run event that records it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cause {
    /// A `vehicle.blocked` event with reason `segment_closed`.
    Closure {
        segment_id: SegmentId,
        first_blocked_tick: u64,
        event_seq: u64,
    },
    /// An `energy.exhausted` event with reason `battery_exhausted`.
    BatteryExhausted { tick: u64, event_seq: u64 },
    /// A `vehicle.paused` event with reason `service_outage` that was still in
    /// effect (never followed by `vehicle.resumed`) when the run ended.
    OutagePause { since_tick: u64, event_seq: u64 },
    /// The variant's plan does not assign the stop to that vehicle (see the
    /// input differences).
    NotAssignedInVariant,
    /// No event in the variant's log explains the miss. Nothing is guessed.
    NoRecordedCause,
}

impl Cause {
    /// True when the cause is backed by a recorded reason event.
    pub fn is_recorded(&self) -> bool {
        matches!(
            self,
            Cause::Closure { .. } | Cause::BatteryExhausted { .. } | Cause::OutagePause { .. }
        )
    }

    /// The variant-run event that records the cause.
    pub fn event_seq(&self) -> Option<u64> {
        match self {
            Cause::Closure { event_seq, .. }
            | Cause::BatteryExhausted { event_seq, .. }
            | Cause::OutagePause { event_seq, .. } => Some(*event_seq),
            Cause::NotAssignedInVariant | Cause::NoRecordedCause => None,
        }
    }
}

/// An assigned stop the baseline completed and the variant did not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissedStop {
    pub vehicle_id: VehicleId,
    pub stop_id: StopId,
    /// The baseline's `inspection.completed` event for the stop.
    pub baseline_completed_tick: u64,
    pub baseline_completed_seq: u64,
    pub cause: Cause,
    /// True when `cause` is a recorded reason event and the baseline recorded
    /// no matching event (so the cause is a difference between the runs).
    pub cause_absent_in_baseline: bool,
}

/// A stop the variant completed and the baseline did not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GainedStop {
    pub vehicle_id: VehicleId,
    pub stop_id: StopId,
    pub variant_completed_tick: u64,
    pub variant_completed_seq: u64,
}

/// One interval of unavailable service, from the `service.*` events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceWindow {
    pub unavailable_tick: u64,
    pub unavailable_seq: u64,
    /// `None`: not restored before the run ended.
    pub restored_tick: Option<u64>,
    pub restored_seq: Option<u64>,
}

impl ServiceWindow {
    fn contains(&self, tick: u64) -> bool {
        self.unavailable_tick <= tick && self.restored_tick.is_none_or(|r| tick < r)
    }
}

/// What became of an observation captured while the service was unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ObservationOutcome {
    /// Held on board, then delivered.
    Delivered { delivery_tick: u64, event_seq: u64 },
    /// Lost: the buffer was full.
    Overflow { event_seq: u64 },
    /// Still on board when the run ended.
    Undelivered,
}

/// An observation the variant captured while the service was unavailable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisconnectedObservation {
    pub observation_id: ObservationId,
    pub vehicle_id: VehicleId,
    pub capture_tick: u64,
    pub capture_seq: u64,
    pub pos: PosMm,
    /// The `observation.queued` event, when it was held on board.
    pub queued_seq: Option<u64>,
    pub outcome: ObservationOutcome,
    /// Index into [`Comparison::service_windows`].
    pub window: usize,
}

/// Whether the two runs can be compared at all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparability {
    pub comparable: bool,
    /// Why not, when `comparable` is false.
    pub reasons: Vec<String>,
}

/// A baseline run and a variant run, side by side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub baseline: RunMetrics,
    pub variant: RunMetrics,
    /// Every input, in a fixed order.
    pub inputs: Vec<InputDiff>,
    /// Both runs finished and neither was truncated.
    pub comparability: Comparability,
    /// Run-wide rows first, then each vehicle present in both runs by ID.
    pub deltas: Vec<MetricDelta>,
    /// The two event logs have the same canonical digest.
    pub events_identical: bool,
    pub only_in_baseline: Vec<VehicleId>,
    pub only_in_variant: Vec<VehicleId>,
    /// Stops the baseline completed and the variant did not, by vehicle then stop.
    pub missed_stops: Vec<MissedStop>,
    /// Stops the variant completed and the baseline did not.
    pub gained_stops: Vec<GainedStop>,
    /// The distinct causes of the missed stops (including
    /// [`Cause::NoRecordedCause`] when a miss has none), in `Cause` order.
    pub causes: Vec<Cause>,
    /// The variant's unavailable-service intervals, from its `service.*` events.
    pub service_windows: Vec<ServiceWindow>,
    /// The variant's observations captured inside those intervals, in log order.
    pub disconnected: Vec<DisconnectedObservation>,
}

impl Comparison {
    /// Compare `variant` against `baseline`. Never fails: an unmatched or not
    /// comparable pair still produces every side-by-side value.
    pub fn new(baseline: &RunRecord, variant: &RunRecord) -> Comparison {
        let b = RunMetrics::from_record(baseline);
        let v = RunMetrics::from_record(variant);
        let inputs = input_diffs(&baseline.manifest, &variant.manifest);
        let comparability = comparability(&b, &v, baseline, variant);
        let deltas = deltas(&b, &v);
        let in_baseline: BTreeSet<&VehicleId> = b.vehicles.iter().map(|x| &x.vehicle_id).collect();
        let in_variant: BTreeSet<&VehicleId> = v.vehicles.iter().map(|x| &x.vehicle_id).collect();
        let only_in_baseline = in_baseline
            .difference(&in_variant)
            .map(|id| (*id).clone())
            .collect();
        let only_in_variant = in_variant
            .difference(&in_baseline)
            .map(|id| (*id).clone())
            .collect();
        let (missed_stops, gained_stops) = stop_differences(&b, &v, baseline, variant);
        let causes: BTreeSet<Cause> = missed_stops.iter().map(|m| m.cause.clone()).collect();
        let service_windows = service_windows(&variant.events);
        let disconnected = disconnected_observations(variant, &service_windows);
        Comparison {
            events_identical: b.facts.event_digest == v.facts.event_digest,
            baseline: b,
            variant: v,
            inputs,
            comparability,
            deltas,
            only_in_baseline,
            only_in_variant,
            missed_stops,
            gained_stops,
            causes: causes.into_iter().collect(),
            service_windows,
            disconnected,
        }
    }

    /// The "locked common inputs" rule: every input except the scenario edit
    /// itself (revision ID, world hash, closed segments) is identical.
    pub fn is_matched(&self) -> bool {
        self.inputs
            .iter()
            .all(|d| d.kind == InputKind::Locked || d.is_scenario_edit())
    }

    /// Both runs finished and neither was truncated.
    pub fn is_comparable(&self) -> bool {
        self.comparability.comparable
    }

    /// Every changed input.
    pub fn changed_inputs(&self) -> impl Iterator<Item = &InputDiff> {
        self.inputs.iter().filter(|d| d.kind == InputKind::Changed)
    }

    /// Changed inputs that break the locked-common-inputs rule.
    pub fn unlocked_changes(&self) -> impl Iterator<Item = &InputDiff> {
        self.changed_inputs().filter(|d| !d.is_scenario_edit())
    }

    /// True when every delta is zero (the control check).
    pub fn all_deltas_zero(&self) -> bool {
        self.deltas.iter().all(|d| d.delta == 0)
    }

    /// The causes backed by a recorded reason event.
    pub fn recorded_causes(&self) -> impl Iterator<Item = &Cause> {
        self.causes.iter().filter(|c| c.is_recorded())
    }

    /// Canonical JSON (integers and strings only).
    pub fn to_json(&self) -> String {
        gor_core::canon::to_canonical_string(self).expect("a comparison is integer-only")
    }

    /// A short human-readable summary: pairing, differences, deltas, causes.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        lines.push(format!(
            "Baseline {} (event digest {}) against variant {} (event digest {})",
            revision_label(self.baseline.facts.scenario_revision.as_deref()),
            short(&self.baseline.facts.event_digest),
            revision_label(self.variant.facts.scenario_revision.as_deref()),
            short(&self.variant.facts.event_digest),
        ));
        let unlocked: Vec<&InputDiff> = self.unlocked_changes().collect();
        if unlocked.is_empty() {
            lines.push("Inputs: matched; every common input is locked and identical.".to_string());
        } else {
            lines.push(format!(
                "Inputs: NOT matched; {} common input(s) differ.",
                unlocked.len()
            ));
        }
        for d in self.changed_inputs() {
            lines.push(format!(
                "  changed {}: {} -> {}",
                d.field, d.baseline, d.variant
            ));
        }
        if self.comparability.comparable {
            lines.push("Comparable: both runs finished their planned duration.".to_string());
        } else {
            lines.push("Not comparable:".to_string());
            for r in &self.comparability.reasons {
                lines.push(format!("  {r}"));
            }
        }
        for id in &self.only_in_baseline {
            lines.push(format!("Vehicle {id} is only in the baseline."));
        }
        for id in &self.only_in_variant {
            lines.push(format!("Vehicle {id} is only in the variant."));
        }
        let changed: Vec<&MetricDelta> = self.deltas.iter().filter(|d| d.delta != 0).collect();
        if changed.is_empty() {
            lines.push("Metrics: every delta is zero.".to_string());
        }
        for d in changed {
            let scope = d
                .vehicle
                .as_ref()
                .map_or_else(|| "run".to_string(), ToString::to_string);
            lines.push(format!(
                "  {scope} {}: {} -> {} ({:+})",
                d.metric.key(),
                d.baseline,
                d.variant,
                d.delta
            ));
        }
        for m in &self.missed_stops {
            lines.push(format!(
                "  {} missed {}: {}",
                m.vehicle_id,
                m.stop_id,
                cause_phrase(&m.cause)
            ));
        }
        for g in &self.gained_stops {
            lines.push(format!(
                "  {} completed {} only in the variant (event #{})",
                g.vehicle_id, g.stop_id, g.variant_completed_seq
            ));
        }
        lines
    }
}

fn short(digest: &str) -> &str {
    digest.get(..12).unwrap_or(digest)
}

/// `"baseline"` or the revision ID.
pub fn revision_label(revision: Option<&str>) -> String {
    revision.map_or_else(
        || "baseline (no revision)".to_string(),
        |r| format!("revision {r}"),
    )
}

/// One phrase naming the cause and the event that records it.
pub fn cause_phrase(cause: &Cause) -> String {
    match cause {
        Cause::Closure {
            segment_id,
            first_blocked_tick,
            event_seq,
        } => format!(
            "road segment {segment_id} was closed; first blocked at tick {first_blocked_tick} (event #{event_seq}, \
             vehicle.blocked, reason segment_closed)"
        ),
        Cause::BatteryExhausted { tick, event_seq } => {
            format!(
                "battery exhausted at tick {tick} (event #{event_seq}, energy.exhausted, reason battery_exhausted)"
            )
        }
        Cause::OutagePause {
            since_tick,
            event_seq,
        } => format!(
            "paused for a service outage since tick {since_tick} and never resumed (event #{event_seq}, vehicle.paused, \
             reason service_outage)"
        ),
        Cause::NotAssignedInVariant => {
            "the variant's plan does not assign this stop to the vehicle".to_string()
        }
        Cause::NoRecordedCause => "no event in the variant's log records a cause".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

fn opt(v: Option<String>) -> String {
    v.unwrap_or_else(|| ABSENT.to_string())
}

fn kind_key(kind: &gor_sim::TimedEventKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn closed_segments(manifest: &RunManifest, id: &VehicleId) -> Option<String> {
    let resolved = manifest.vehicles.iter().find(|v| &v.vehicle_id == id)?;
    match &resolved.path {
        ResolvedPath::Road {
            closed_segments, ..
        } => {
            let mut ids: Vec<String> = closed_segments.iter().map(ToString::to_string).collect();
            ids.sort();
            Some(if ids.is_empty() {
                "(none)".to_string()
            } else {
                ids.join(", ")
            })
        }
        ResolvedPath::Air { .. } | ResolvedPath::Stationary => None,
    }
}

fn input_diffs(b: &RunManifest, v: &RunManifest) -> Vec<InputDiff> {
    let mut out = Vec::new();
    let rev = |m: &RunManifest| {
        m.plan.exercise.revision_id.as_ref().map_or_else(
            || "(baseline, no revision)".to_string(),
            ToString::to_string,
        )
    };
    out.push(InputDiff::new("scenario.revision_id", rev(b), rev(v)));
    out.push(InputDiff::new(
        "scenario.world_hash",
        b.world_hash.clone(),
        v.world_hash.clone(),
    ));
    out.push(InputDiff::new(
        "scenario.exercise_id",
        b.plan.exercise.exercise_id.to_string(),
        v.plan.exercise.exercise_id.to_string(),
    ));
    out.push(InputDiff::new(
        "scenario.base_hash",
        b.plan.exercise.base_hash.clone(),
        v.plan.exercise.base_hash.clone(),
    ));

    let ids: BTreeSet<&VehicleId> = b
        .plan
        .vehicles
        .iter()
        .chain(&v.plan.vehicles)
        .map(|a| &a.vehicle_id)
        .collect();
    for id in &ids {
        let (cb, cv) = (closed_segments(b, id), closed_segments(v, id));
        if cb.is_some() || cv.is_some() {
            out.push(InputDiff::new(
                format!("scenario.closed_segments.{id}"),
                opt(cb),
                opt(cv),
            ));
        }
    }

    out.push(InputDiff::new(
        "model.version",
        b.model_version.clone(),
        v.model_version.clone(),
    ));
    out.push(InputDiff::new(
        "run.tick_ms",
        b.plan.tick_ms.to_string(),
        v.plan.tick_ms.to_string(),
    ));
    out.push(InputDiff::new(
        "run.duration_ticks",
        b.plan.duration_ticks.to_string(),
        v.plan.duration_ticks.to_string(),
    ));
    out.push(InputDiff::new(
        "run.seed",
        b.plan.seed.to_string(),
        v.plan.seed.to_string(),
    ));
    out.push(InputDiff::new(
        "run.weather",
        b.plan.weather.key().to_string(),
        v.plan.weather.key().to_string(),
    ));

    let schedule = |m: &RunManifest| -> BTreeMap<String, Vec<String>> {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for e in &m.events {
            map.entry(e.id.to_string()).or_default().push(format!(
                "{} [{}, {})",
                kind_key(&e.kind),
                e.start_tick,
                e.end_tick
            ));
        }
        map
    };
    let (sb, sv) = (schedule(b), schedule(v));
    let event_ids: BTreeSet<&String> = sb.keys().chain(sv.keys()).collect();
    for id in event_ids {
        out.push(InputDiff::new(
            format!("schedule.{id}"),
            sb.get(id)
                .map_or_else(|| ABSENT.to_string(), |x| x.join("; ")),
            sv.get(id)
                .map_or_else(|| ABSENT.to_string(), |x| x.join("; ")),
        ));
    }

    for id in ids {
        let (ab, av) = (b.assignment(id), v.assignment(id));
        let text =
            |f: &dyn Fn(&gor_sim::VehicleAssignment) -> String| (opt(ab.map(f)), opt(av.map(f)));
        let (pb, pv) = text(&|a| a.profile_id.to_string());
        out.push(InputDiff::new(format!("vehicle.{id}.profile_id"), pb, pv));
        let (hb, hv) = text(&|a| a.profile_hash.clone());
        out.push(InputDiff::new(format!("vehicle.{id}.profile_hash"), hb, hv));
        let (db, dv) = text(&|a| {
            a.depart_tick
                .map_or_else(|| "never".to_string(), |t| t.to_string())
        });
        out.push(InputDiff::new(format!("vehicle.{id}.depart_tick"), db, dv));
        let (tb, tv) = text(&|a| gor_core::canon::to_canonical_string(&a.task).unwrap_or_default());
        out.push(InputDiff::new(format!("vehicle.{id}.task"), tb, tv));
    }
    out
}

// ---------------------------------------------------------------------------
// Comparability and deltas
// ---------------------------------------------------------------------------

fn not_comparable_reason(side: &str, m: &RunMetrics, record: &RunRecord) -> Option<String> {
    let f = &m.facts;
    if f.truncated {
        let seq = record
            .events
            .iter()
            .rev()
            .find(|e| e.kind == EventKind::RunFinished && e.reason == Reason::Truncated)
            .map(|e| format!(", event #{}", e.seq))
            .unwrap_or_default();
        Some(format!(
            "the {side} run was stopped early at tick {} of {} (run.finished, reason truncated{seq})",
            f.final_tick, f.duration_ticks
        ))
    } else if !f.finished {
        Some(format!(
            "the {side} run has no run.finished event (last recorded tick {} of {})",
            f.final_tick, f.duration_ticks
        ))
    } else {
        None
    }
}

fn comparability(b: &RunMetrics, v: &RunMetrics, br: &RunRecord, vr: &RunRecord) -> Comparability {
    let reasons: Vec<String> = [
        not_comparable_reason("baseline", b, br),
        not_comparable_reason("variant", v, vr),
    ]
    .into_iter()
    .flatten()
    .collect();
    Comparability {
        comparable: reasons.is_empty(),
        reasons,
    }
}

fn signed(x: u64) -> i64 {
    i64::try_from(x).unwrap_or(i64::MAX)
}

fn delta(
    vehicle: Option<&VehicleId>,
    metric: DeltaMetric,
    baseline: i64,
    variant: i64,
) -> MetricDelta {
    MetricDelta {
        vehicle: vehicle.cloned(),
        metric,
        baseline,
        variant,
        delta: variant.saturating_sub(baseline),
    }
}

fn deltas(b: &RunMetrics, v: &RunMetrics) -> Vec<MetricDelta> {
    let mut out = Vec::new();
    let mut push = |id: Option<&VehicleId>,
                    bi: &Inspections,
                    vi: &Inspections,
                    be: i64,
                    ve: i64,
                    bo: &crate::metrics::ObservationCounts,
                    vo: &crate::metrics::ObservationCounts| {
        out.push(delta(
            id,
            DeltaMetric::InspectionsCompleted,
            signed(bi.completed()),
            signed(vi.completed()),
        ));
        out.push(delta(
            id,
            DeltaMetric::InspectionsAssigned,
            signed(bi.assigned()),
            signed(vi.assigned()),
        ));
        out.push(delta(id, DeltaMetric::EnergyUsedUj, be, ve));
        if id.is_none() {
            out.push(delta(
                id,
                DeltaMetric::UnavailableTicks,
                signed(b.unavailable_ticks),
                signed(v.unavailable_ticks),
            ));
        }
        out.push(delta(
            id,
            DeltaMetric::ObservationsCaptured,
            signed(bo.captured),
            signed(vo.captured),
        ));
        out.push(delta(
            id,
            DeltaMetric::ObservationsDelivered,
            signed(bo.delivered),
            signed(vo.delivered),
        ));
        out.push(delta(
            id,
            DeltaMetric::ObservationsImmediate,
            signed(bo.immediate),
            signed(vo.immediate),
        ));
        out.push(delta(
            id,
            DeltaMetric::ObservationsDelayed,
            signed(bo.delayed),
            signed(vo.delayed),
        ));
        out.push(delta(
            id,
            DeltaMetric::ObservationsUndelivered,
            signed(bo.undelivered),
            signed(vo.undelivered),
        ));
        out.push(delta(
            id,
            DeltaMetric::ObservationsOverflow,
            signed(bo.overflow),
            signed(vo.overflow),
        ));
    };
    push(
        None,
        &b.inspections,
        &v.inspections,
        b.energy_used_uj,
        v.energy_used_uj,
        &b.observations,
        &v.observations,
    );
    for bv in &b.vehicles {
        if let Some(vv) = v.vehicle(&bv.vehicle_id) {
            push(
                Some(&bv.vehicle_id),
                &bv.inspections,
                &vv.inspections,
                bv.energy_used_uj,
                vv.energy_used_uj,
                &bv.observations,
                &vv.observations,
            );
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Missed stops and their causes
// ---------------------------------------------------------------------------

/// `(tick, seq)` of each vehicle's first `inspection.completed` per stop.
fn first_completions(events: &[Event]) -> BTreeMap<(&str, &StopId), (u64, u64)> {
    let mut map = BTreeMap::new();
    for e in events
        .iter()
        .filter(|e| e.kind == EventKind::InspectionCompleted)
    {
        if let Some(stop) = &e.stop_id {
            map.entry((e.entity.as_str(), stop))
                .or_insert((e.tick, e.seq));
        }
    }
    map
}

/// The last `vehicle.paused` event of `entity` that no `vehicle.resumed`
/// followed, when its reason is `service_outage`.
fn unresumed_pause<'a>(events: &'a [Event], entity: &str) -> Option<&'a Event> {
    events
        .iter()
        .rev()
        .find(|e| {
            e.entity == entity
                && matches!(e.kind, EventKind::VehiclePaused | EventKind::VehicleResumed)
        })
        .filter(|e| e.kind == EventKind::VehiclePaused && e.reason == Reason::ServiceOutage)
}

/// The recorded cause of a miss by `entity`: the earliest of the terminal
/// reason events in the variant's log that the baseline's log does not have
/// at or before the same tick. `None` when no such event exists.
fn recorded_cause(variant: &[Event], baseline: &[Event], entity: &str) -> Option<Cause> {
    let baseline_has = |kind: EventKind, reason: Reason, segment: Option<&SegmentId>, tick: u64| {
        baseline.iter().any(|e| {
            e.entity == entity
                && e.kind == kind
                && e.reason == reason
                && e.segment_id.as_ref() == segment
                && e.tick <= tick
        })
    };
    let mut candidates: Vec<(u64, Cause)> = Vec::new();
    for e in variant.iter().filter(|e| e.entity == entity) {
        match (e.kind, e.reason) {
            (EventKind::VehicleBlocked, Reason::SegmentClosed) => {
                if let Some(segment) = &e.segment_id
                    && !baseline_has(e.kind, e.reason, Some(segment), e.tick)
                {
                    candidates.push((
                        e.seq,
                        Cause::Closure {
                            segment_id: segment.clone(),
                            first_blocked_tick: e.tick,
                            event_seq: e.seq,
                        },
                    ));
                }
            }
            (EventKind::EnergyExhausted, Reason::BatteryExhausted)
                if !baseline_has(e.kind, e.reason, None, e.tick) =>
            {
                candidates.push((
                    e.seq,
                    Cause::BatteryExhausted {
                        tick: e.tick,
                        event_seq: e.seq,
                    },
                ));
            }
            _ => {}
        }
    }
    if let Some(p) = unresumed_pause(variant, entity) {
        let baseline_same = unresumed_pause(baseline, entity).is_some_and(|b| b.tick <= p.tick);
        if !baseline_same {
            candidates.push((
                p.seq,
                Cause::OutagePause {
                    since_tick: p.tick,
                    event_seq: p.seq,
                },
            ));
        }
    }
    candidates.sort_by_key(|(seq, _)| *seq);
    candidates.into_iter().next().map(|(_, c)| c)
}

fn stop_differences(
    b: &RunMetrics,
    v: &RunMetrics,
    br: &RunRecord,
    vr: &RunRecord,
) -> (Vec<MissedStop>, Vec<GainedStop>) {
    let done_b = first_completions(&br.events);
    let done_v = first_completions(&vr.events);
    let mut missed = Vec::new();
    for bv in &b.vehicles {
        let vv = v.vehicle(&bv.vehicle_id);
        for stop in &bv.completed_stops {
            if vv.is_some_and(|x| x.completed_stops.contains(stop)) {
                continue;
            }
            let Some(&(baseline_completed_tick, baseline_completed_seq)) =
                done_b.get(&(bv.vehicle_id.as_str(), stop))
            else {
                continue;
            };
            let assigned = vv.is_some_and(|x| x.assigned_stops.contains(stop));
            let cause = if assigned {
                recorded_cause(&vr.events, &br.events, bv.vehicle_id.as_str())
                    .unwrap_or(Cause::NoRecordedCause)
            } else {
                Cause::NotAssignedInVariant
            };
            let cause_absent_in_baseline = cause.is_recorded();
            missed.push(MissedStop {
                vehicle_id: bv.vehicle_id.clone(),
                stop_id: stop.clone(),
                baseline_completed_tick,
                baseline_completed_seq,
                cause,
                cause_absent_in_baseline,
            });
        }
    }
    let mut gained = Vec::new();
    for vv in &v.vehicles {
        let bv = b.vehicle(&vv.vehicle_id);
        for stop in &vv.completed_stops {
            if bv.is_some_and(|x| x.completed_stops.contains(stop)) {
                continue;
            }
            if let Some(&(variant_completed_tick, variant_completed_seq)) =
                done_v.get(&(vv.vehicle_id.as_str(), stop))
            {
                gained.push(GainedStop {
                    vehicle_id: vv.vehicle_id.clone(),
                    stop_id: stop.clone(),
                    variant_completed_tick,
                    variant_completed_seq,
                });
            }
        }
    }
    (missed, gained)
}

// ---------------------------------------------------------------------------
// Service windows and observations captured while disconnected
// ---------------------------------------------------------------------------

fn service_windows(events: &[Event]) -> Vec<ServiceWindow> {
    let mut windows: Vec<ServiceWindow> = Vec::new();
    for e in events.iter().filter(|e| e.entity == ENTITY_TELEMETRY) {
        match e.kind {
            EventKind::ServiceUnavailable => windows.push(ServiceWindow {
                unavailable_tick: e.tick,
                unavailable_seq: e.seq,
                restored_tick: None,
                restored_seq: None,
            }),
            EventKind::ServiceRestored => {
                if let Some(w) = windows.last_mut().filter(|w| w.restored_tick.is_none()) {
                    w.restored_tick = Some(e.tick);
                    w.restored_seq = Some(e.seq);
                }
            }
            _ => {}
        }
    }
    windows
}

#[derive(Default)]
struct ObservationEvents {
    captured: Option<u64>,
    queued: Option<u64>,
    delivered: Option<u64>,
    overflow: Option<u64>,
}

fn disconnected_observations(
    record: &RunRecord,
    windows: &[ServiceWindow],
) -> Vec<DisconnectedObservation> {
    let mut by_id: BTreeMap<&ObservationId, ObservationEvents> = BTreeMap::new();
    for e in &record.events {
        let Some(id) = &e.observation_id else {
            continue;
        };
        let slot = by_id.entry(id).or_default();
        match e.kind {
            EventKind::ObservationCaptured => slot.captured = Some(e.seq),
            EventKind::ObservationQueued => slot.queued = Some(e.seq),
            EventKind::ObservationDelivered => slot.delivered = Some(e.seq),
            EventKind::ObservationOverflow => slot.overflow = Some(e.seq),
            _ => {}
        }
    }
    let mut out: Vec<DisconnectedObservation> = record
        .observations
        .iter()
        .filter_map(|o| {
            let window = windows.iter().position(|w| w.contains(o.capture_tick))?;
            let ev = by_id.get(&o.id)?;
            let capture_seq = ev.captured?;
            let outcome = match o.fate {
                ObservationFate::Delivered { delivery_tick } => ObservationOutcome::Delivered {
                    delivery_tick,
                    event_seq: ev.delivered?,
                },
                ObservationFate::Lost => ObservationOutcome::Overflow {
                    event_seq: ev.overflow?,
                },
                ObservationFate::OnBoard => ObservationOutcome::Undelivered,
            };
            Some(DisconnectedObservation {
                observation_id: o.id.clone(),
                vehicle_id: o.vehicle.clone(),
                capture_tick: o.capture_tick,
                capture_seq,
                pos: o.pos,
                queued_seq: ev.queued,
                outcome,
                window,
            })
        })
        .collect();
    out.sort_by_key(|d| d.capture_seq);
    out
}
