//! The canonical summary of a run: the numbers the comparison and the reports
//! are built from.
//!
//! It is computed by one pure function from the manifest, the event log, the
//! observation list and the recorded snapshots, so the engine, a re-read run
//! record and a re-run all produce it the same way. Everything is an integer;
//! a ratio is never computed here, so a zero denominator cannot arise. Where a
//! vehicle has no assigned inspections that is stated explicitly
//! (`no_assigned_inspections`) instead of being left to a division.

use crate::manifest::RunManifest;
use crate::observation::{Observation, ObservationFate};
use crate::plan::TimedEventKind;
use gor_core::event::{Event, EventKind, Reason, digest_events};
use gor_core::ids::{SegmentId, StopId, VehicleId};
use gor_core::snapshot::WorldSnapshot;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The first tick a vehicle stopped at a closed segment, and which segment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstBlocked {
    pub tick: u64,
    pub segment_id: SegmentId,
}

/// One vehicle's results.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VehicleSummary {
    pub vehicle_id: VehicleId,
    /// Observations captured.
    pub captured: u64,
    /// Observations that reached the dashboard (immediately or flushed).
    pub delivered: u64,
    /// Delivered observations whose delivery tick is later than their capture tick.
    pub delayed: u64,
    /// Observations lost because the on-board buffer was full.
    pub overflow: u64,
    /// Observations still on board when the run ended.
    pub undelivered: u64,
    /// Unique stop IDs assigned to the vehicle, ascending.
    pub assigned_stops: Vec<StopId>,
    /// Unique stop IDs with an `inspection.completed` event, ascending.
    pub completed_stops: Vec<StopId>,
    /// True when `assigned_stops` is empty: report "no assigned inspections",
    /// never a ratio.
    pub no_assigned_inspections: bool,
    /// Energy at tick 0.
    pub energy_start_uj: i64,
    /// Energy at the last recorded tick.
    pub energy_end_uj: i64,
    /// `energy_start_uj - energy_end_uj`.
    pub energy_used_uj: i64,
    /// Tick of the `energy.exhausted` event, if any.
    pub first_exhausted_tick: Option<u64>,
    /// Tick and segment of the `vehicle.blocked` event, if any.
    pub first_blocked: Option<FirstBlocked>,
}

/// The whole run's results.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSummary {
    /// Canonical digest of the run manifest.
    pub manifest_hash: String,
    /// Planned duration.
    pub duration_ticks: u64,
    /// The last recorded tick.
    pub final_tick: u64,
    /// The run is over (a `run.finished` event exists).
    pub finished: bool,
    /// The run was stopped before its planned duration.
    pub truncated: bool,
    /// `finished && !truncated`: only such runs may be compared.
    pub comparable: bool,
    /// Ticks at which the service was unavailable: the union of the outage
    /// intervals `[start, end)` clipped to `[0, final_tick)`.
    pub outage_ticks: u64,
    pub event_count: u64,
    /// Canonical SHA-256 of the event log.
    pub event_digest: String,
    /// In vehicle-ID order.
    pub vehicles: Vec<VehicleSummary>,
}

impl RunSummary {
    /// Compute the summary. `states[t]` is the snapshot of tick `t`.
    pub fn compute(
        manifest: &RunManifest,
        events: &[Event],
        observations: &[Observation],
        states: &[WorldSnapshot],
    ) -> RunSummary {
        let final_tick = states.last().map_or(0, |s| s.tick);
        let finish = events.iter().rev().find(|e| e.kind == EventKind::RunFinished);
        let finished = finish.is_some();
        let truncated = finish.is_some_and(|e| e.reason == Reason::Truncated);
        let vehicles = manifest
            .vehicles
            .iter()
            .map(|resolved| {
                let id = &resolved.vehicle_id;
                let mine = || observations.iter().filter(|o| &o.vehicle == id);
                let completed: BTreeSet<StopId> = events
                    .iter()
                    .filter(|e| e.kind == EventKind::InspectionCompleted && e.entity == id.as_str())
                    .filter_map(|e| e.stop_id.clone())
                    .collect();
                let energy_at = |s: Option<&WorldSnapshot>| s.and_then(|s| s.vehicle(id)).map_or(0, |v| v.energy_uj);
                let energy_start_uj = energy_at(states.first());
                let energy_end_uj = energy_at(states.last());
                let first = |kind: EventKind| events.iter().find(|e| e.kind == kind && e.entity == id.as_str());
                VehicleSummary {
                    vehicle_id: id.clone(),
                    captured: mine().count() as u64,
                    delivered: mine().filter(|o| matches!(o.fate, ObservationFate::Delivered { .. })).count() as u64,
                    delayed: mine().filter(|o| o.is_delayed()).count() as u64,
                    overflow: mine().filter(|o| o.fate == ObservationFate::Lost).count() as u64,
                    undelivered: mine().filter(|o| o.fate == ObservationFate::OnBoard).count() as u64,
                    assigned_stops: resolved.assigned_stops.clone(),
                    completed_stops: completed.into_iter().collect(),
                    no_assigned_inspections: resolved.assigned_stops.is_empty(),
                    energy_start_uj,
                    energy_end_uj,
                    energy_used_uj: energy_start_uj - energy_end_uj,
                    first_exhausted_tick: first(EventKind::EnergyExhausted).map(|e| e.tick),
                    first_blocked: first(EventKind::VehicleBlocked).and_then(|e| {
                        e.segment_id.clone().map(|segment_id| FirstBlocked { tick: e.tick, segment_id })
                    }),
                }
            })
            .collect();
        RunSummary {
            manifest_hash: manifest.manifest_hash(),
            duration_ticks: manifest.plan.duration_ticks,
            final_tick,
            finished,
            truncated,
            comparable: finished && !truncated,
            outage_ticks: outage_ticks(manifest, final_tick),
            event_count: events.len() as u64,
            event_digest: digest_events(events),
            vehicles,
        }
    }

    /// Canonical JSON bytes (the `summary.json` file), ending in a newline.
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        let mut bytes = gor_core::canon::to_canonical_bytes(self).expect("a summary is integer-only");
        bytes.push(b'\n');
        bytes
    }

    /// The summary of one vehicle.
    pub fn vehicle(&self, id: &VehicleId) -> Option<&VehicleSummary> {
        self.vehicles.iter().find(|v| &v.vehicle_id == id)
    }
}

/// Length of the union of the telemetry outage intervals `[start, end)`
/// clipped to `[0, final_tick)`.
fn outage_ticks(manifest: &RunManifest, final_tick: u64) -> u64 {
    let mut spans: Vec<(u64, u64)> = manifest
        .events
        .iter()
        .filter(|e| e.kind == TimedEventKind::TelemetryOutage)
        .map(|e| (e.start_tick, e.end_tick.min(final_tick)))
        .filter(|(start, end)| start < end)
        .collect();
    spans.sort_unstable();
    let mut total = 0u64;
    let mut covered_to = 0u64;
    for (start, end) in spans {
        let start = start.max(covered_to);
        if end > start {
            total += end - start;
            covered_to = end;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::RunManifest;
    use crate::plan::{RunPlan, TimedEvent, Weather};
    use gor_core::ids::{EventId, ExerciseId, PlanId};
    use gor_core::world::ExerciseRef;
    use std::collections::BTreeMap;

    fn manifest_with(outages: &[(&str, u64, u64)]) -> RunManifest {
        let events: Vec<TimedEvent> = outages
            .iter()
            .map(|(id, s, e)| TimedEvent {
                id: EventId::new(*id).unwrap(),
                kind: TimedEventKind::TelemetryOutage,
                start_tick: *s,
                end_tick: *e,
            })
            .collect();
        RunManifest {
            format_version: 1,
            model_version: gor_core::MODEL_VERSION.into(),
            plan: RunPlan {
                schema_version: 1,
                plan_id: PlanId::new("p").unwrap(),
                title: String::new(),
                exercise: ExerciseRef {
                    exercise_id: ExerciseId::new("x").unwrap(),
                    base_hash: "0".repeat(64),
                    revision_id: None,
                },
                tick_ms: 1000,
                duration_ticks: 30,
                seed: 0,
                weather: Weather::Clear,
                vehicles: Vec::new(),
                events: events.clone(),
            },
            world_hash: "0".repeat(64),
            profiles: BTreeMap::new(),
            events,
            vehicles: Vec::new(),
        }
    }

    #[test]
    fn outage_time_is_the_union_clipped_to_the_run() {
        // One interval inside the run.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 10, 25)]), 30), 15);
        // Clipped at the end of the run.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 20, 100)]), 30), 10);
        // Entirely after the run.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 30, 40)]), 30), 0);
        // Overlapping intervals count once.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 10, 20), ("b", 15, 30)]), 30), 20);
        // Back to back: no gap, no double count.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 10, 20), ("b", 20, 30)]), 30), 20);
        // One inside another.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 5, 25), ("b", 10, 15)]), 30), 20);
        // A gap between two intervals stays a gap.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 2, 4), ("b", 6, 9)]), 30), 5);
        // A truncated run clips at its last tick.
        assert_eq!(outage_ticks(&manifest_with(&[("a", 10, 25)]), 12), 2);
        assert_eq!(outage_ticks(&manifest_with(&[]), 30), 0);
    }
}
