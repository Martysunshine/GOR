//! Inspectable metrics (brief 04 step 3): every metric can be turned into the
//! event filter that selects exactly the events it is made of, plus the tick
//! the replay cursor should jump to.

use crate::metrics::RunMetrics;
use gor_core::event::{ENTITY_RUN, ENTITY_TELEMETRY, Event, EventKind, Reason};
use gor_core::ids::{ObservationId, StopId, VehicleId};
use gor_sim::{ObservationFate, RunRecord};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Every metric a run reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricId {
    /// Unique assigned stops with an `inspection.completed` event.
    CompletedInspections,
    /// Assigned stops without one.
    UnfinishedInspections,
    /// Starting minus ending energy.
    BatteryUse,
    /// Union of outage intervals clipped to the run.
    UnavailableTime,
    CapturedObservations,
    DeliveredObservations,
    /// Delivered at the capture tick.
    ImmediateObservations,
    /// Delivered with `delivery_tick > capture_tick`.
    DelayedObservations,
    /// Still on board when the run ended.
    UndeliveredObservations,
    /// Lost to a full buffer.
    OverflowObservations,
    /// The first closed-segment block.
    FirstBlocked,
    /// The tick the battery ran out.
    FirstExhausted,
}

impl MetricId {
    pub const ALL: [MetricId; 12] = [
        MetricId::CompletedInspections,
        MetricId::UnfinishedInspections,
        MetricId::BatteryUse,
        MetricId::UnavailableTime,
        MetricId::CapturedObservations,
        MetricId::DeliveredObservations,
        MetricId::ImmediateObservations,
        MetricId::DelayedObservations,
        MetricId::UndeliveredObservations,
        MetricId::OverflowObservations,
        MetricId::FirstBlocked,
        MetricId::FirstExhausted,
    ];

    pub fn key(self) -> &'static str {
        match self {
            MetricId::CompletedInspections => "completed_inspections",
            MetricId::UnfinishedInspections => "unfinished_inspections",
            MetricId::BatteryUse => "battery_use",
            MetricId::UnavailableTime => "unavailable_time",
            MetricId::CapturedObservations => "captured_observations",
            MetricId::DeliveredObservations => "delivered_observations",
            MetricId::ImmediateObservations => "immediate_observations",
            MetricId::DelayedObservations => "delayed_observations",
            MetricId::UndeliveredObservations => "undelivered_observations",
            MetricId::OverflowObservations => "overflow_observations",
            MetricId::FirstBlocked => "first_blocked",
            MetricId::FirstExhausted => "first_exhausted",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MetricId::CompletedInspections => "Completed inspections",
            MetricId::UnfinishedInspections => "Unfinished inspections",
            MetricId::BatteryUse => "Battery use",
            MetricId::UnavailableTime => "Unavailable-service time",
            MetricId::CapturedObservations => "Captured observations",
            MetricId::DeliveredObservations => "Delivered observations",
            MetricId::ImmediateObservations => "Immediate observations",
            MetricId::DelayedObservations => "Delayed observations",
            MetricId::UndeliveredObservations => "Undelivered observations",
            MetricId::OverflowObservations => "Overflow observations",
            MetricId::FirstBlocked => "First blocked",
            MetricId::FirstExhausted => "First exhausted",
        }
    }
}

/// How an observation delivery relates to its capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// `delivery_tick == capture_tick`.
    Immediate,
    /// `delivery_tick > capture_tick`.
    Delayed,
}

/// A conjunction of conditions on one event. An unset condition matches
/// everything; `Some(empty set)` matches nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventClause {
    /// Any of these kinds (empty: any kind).
    #[serde(default)]
    pub kinds: BTreeSet<EventKind>,
    /// Exactly this entity (a vehicle ID, `run` or `service:telemetry`).
    #[serde(default)]
    pub entity: Option<String>,
    /// Any of these reasons (empty: any reason).
    #[serde(default)]
    pub reasons: BTreeSet<Reason>,
    /// The event carries one of these stop IDs.
    #[serde(default)]
    pub stop_ids: Option<BTreeSet<StopId>>,
    /// The event carries one of these observation IDs.
    #[serde(default)]
    pub observation_ids: Option<BTreeSet<ObservationId>>,
    /// The event carries capture and delivery ticks in this relation.
    #[serde(default)]
    pub delivery: Option<Delivery>,
}

impl EventClause {
    /// A clause that selects the given kinds.
    pub fn of_kinds(kinds: &[EventKind]) -> EventClause {
        EventClause {
            kinds: kinds.iter().copied().collect(),
            ..EventClause::default()
        }
    }

    pub fn entity(mut self, entity: impl Into<String>) -> EventClause {
        self.entity = Some(entity.into());
        self
    }

    pub fn matches(&self, e: &Event) -> bool {
        if !self.kinds.is_empty() && !self.kinds.contains(&e.kind) {
            return false;
        }
        if self
            .entity
            .as_ref()
            .is_some_and(|entity| entity != &e.entity)
        {
            return false;
        }
        if !self.reasons.is_empty() && !self.reasons.contains(&e.reason) {
            return false;
        }
        if let Some(stops) = &self.stop_ids
            && !e.stop_id.as_ref().is_some_and(|s| stops.contains(s))
        {
            return false;
        }
        if let Some(ids) = &self.observation_ids
            && !e.observation_id.as_ref().is_some_and(|o| ids.contains(o))
        {
            return false;
        }
        if let Some(delivery) = self.delivery {
            let ok = match (e.capture_tick, e.delivery_tick, delivery) {
                (Some(c), Some(d), Delivery::Immediate) => d == c,
                (Some(c), Some(d), Delivery::Delayed) => d > c,
                _ => false,
            };
            if !ok {
                return false;
            }
        }
        true
    }
}

/// A set of clauses; an event is selected when **any** clause matches it. No
/// clauses selects nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFilter {
    pub clauses: Vec<EventClause>,
}

impl EventFilter {
    /// Selects nothing.
    pub fn none() -> EventFilter {
        EventFilter::default()
    }

    /// Selects every event.
    pub fn all() -> EventFilter {
        EventFilter {
            clauses: vec![EventClause::default()],
        }
    }

    pub fn matches(&self, e: &Event) -> bool {
        self.clauses.iter().any(|c| c.matches(e))
    }

    /// The selected events, in log order.
    pub fn apply<'a>(&self, events: &'a [Event]) -> Vec<&'a Event> {
        events.iter().filter(|e| self.matches(e)).collect()
    }

    /// The sequence numbers of the selected events, in log order.
    pub fn seqs(&self, events: &[Event]) -> Vec<u64> {
        self.apply(events).into_iter().map(|e| e.seq).collect()
    }
}

/// What to show when a metric is clicked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// Filters the event list to exactly the events the metric is made of.
    pub event_filter: EventFilter,
    /// The tick of the first selected event (0 when nothing is selected):
    /// where the replay cursor jumps to.
    pub cursor_tick: u64,
    /// Sequence numbers of the selected events, in log order.
    pub event_seqs: Vec<u64>,
    /// A sentence that states the metric and its value and names the events.
    pub description: String,
}

/// The evidence behind `metric`, for one vehicle or (with `None`) the whole run.
///
/// Event filters per metric:
///
/// * completed inspections: the vehicle's `inspection.completed` events for its
///   completed assigned stops;
/// * unfinished inspections: for each assigned stop without a completion, the
///   vehicle's `vehicle.arrived` / `inspection.started` events at that stop,
///   and the vehicle's `vehicle.blocked`, `energy.exhausted`, `vehicle.paused`
///   and `vehicle.resumed` events (the reason events that can explain it);
/// * battery use: `run.started` and `run.finished` (the first and last
///   recorded states) and the vehicle's `energy.exhausted`;
/// * unavailable time: `service.unavailable` / `service.restored`;
/// * observation counts: `observation.captured`, `.delivered` (all, immediate
///   with `delivery_tick == capture_tick`, delayed with `delivery_tick >
///   capture_tick`), `.overflow`, and for undelivered the `observation.queued`
///   events of the observations still on board;
/// * first blocked / exhausted: `vehicle.blocked` / `energy.exhausted`.
pub fn evidence(record: &RunRecord, vehicle: Option<&VehicleId>, metric: MetricId) -> Evidence {
    let metrics = RunMetrics::from_record(record);
    let selected: Vec<_> = metrics
        .vehicles
        .iter()
        .filter(|v| vehicle.is_none_or(|id| &v.vehicle_id == id))
        .collect();
    let scope = vehicle.map_or_else(|| "the run".to_string(), |v| format!("vehicle {v}"));
    let mut clauses: Vec<EventClause> = Vec::new();

    let description = match metric {
        MetricId::CompletedInspections => {
            let mut completed = 0u64;
            let mut assigned = 0u64;
            for v in &selected {
                completed += v.inspections.completed();
                assigned += v.inspections.assigned();
                if !v.completed_stops.is_empty() {
                    clauses.push(EventClause {
                        stop_ids: Some(v.completed_stops.iter().cloned().collect()),
                        ..EventClause::of_kinds(&[EventKind::InspectionCompleted])
                            .entity(v.vehicle_id.as_str())
                    });
                }
            }
            if assigned == 0 {
                format!("Completed inspections of {scope}: no assigned inspections")
            } else {
                format!(
                    "Completed inspections of {scope}: {completed} of {assigned} assigned unique stops have an \
                     inspection.completed event"
                )
            }
        }
        MetricId::UnfinishedInspections => {
            let mut unfinished = 0usize;
            for v in selected.iter().filter(|v| !v.unfinished_stops.is_empty()) {
                unfinished += v.unfinished_stops.len();
                clauses.push(EventClause {
                    stop_ids: Some(v.unfinished_stops.iter().cloned().collect()),
                    ..EventClause::of_kinds(&[
                        EventKind::VehicleArrived,
                        EventKind::InspectionStarted,
                    ])
                    .entity(v.vehicle_id.as_str())
                });
                clauses.push(
                    EventClause::of_kinds(&[
                        EventKind::VehicleBlocked,
                        EventKind::EnergyExhausted,
                        EventKind::VehiclePaused,
                        EventKind::VehicleResumed,
                    ])
                    .entity(v.vehicle_id.as_str()),
                );
            }
            format!(
                "Unfinished inspections of {scope}: {unfinished} assigned stop(s) have no inspection.completed event; \
                 the filter shows the arrival, start, block, exhaustion and pause events recorded for them"
            )
        }
        MetricId::BatteryUse => {
            if !selected.is_empty() {
                clauses.push(
                    EventClause::of_kinds(&[EventKind::RunStarted, EventKind::RunFinished])
                        .entity(ENTITY_RUN),
                );
            }
            let mut used = 0i64;
            for v in &selected {
                used = used.saturating_add(v.energy_used_uj);
                clauses.push(
                    EventClause::of_kinds(&[EventKind::EnergyExhausted])
                        .entity(v.vehicle_id.as_str()),
                );
            }
            format!(
                "Battery use of {scope}: {used} uJ (starting energy at tick 0 minus energy at tick {}); run.started \
                 and run.finished bound it, energy.exhausted marks an empty battery",
                metrics.facts.final_tick
            )
        }
        MetricId::UnavailableTime => {
            if metrics.unavailable_ticks > 0 {
                clauses.push(
                    EventClause::of_kinds(&[
                        EventKind::ServiceUnavailable,
                        EventKind::ServiceRestored,
                    ])
                    .entity(ENTITY_TELEMETRY),
                );
            }
            format!(
                "Unavailable-service time: {} tick(s) ({} s), the union of the outage intervals clipped to the run \
                 [0, {}); service.unavailable and service.restored mark them",
                metrics.unavailable_ticks, metrics.unavailable_seconds, metrics.facts.final_tick
            )
        }
        MetricId::CapturedObservations => {
            observation_clauses(&mut clauses, vehicle, EventKind::ObservationCaptured, None);
            let n: u64 = selected.iter().map(|v| v.observations.captured).sum();
            format!("Captured observations of {scope}: {n} observation.captured event(s)")
        }
        MetricId::DeliveredObservations => {
            observation_clauses(&mut clauses, vehicle, EventKind::ObservationDelivered, None);
            let n: u64 = selected.iter().map(|v| v.observations.delivered).sum();
            format!("Delivered observations of {scope}: {n} observation.delivered event(s)")
        }
        MetricId::ImmediateObservations => {
            observation_clauses(
                &mut clauses,
                vehicle,
                EventKind::ObservationDelivered,
                Some(Delivery::Immediate),
            );
            let n: u64 = selected.iter().map(|v| v.observations.immediate).sum();
            format!(
                "Immediate observations of {scope}: {n} observation.delivered event(s) with delivery_tick equal to \
                 capture_tick"
            )
        }
        MetricId::DelayedObservations => {
            observation_clauses(
                &mut clauses,
                vehicle,
                EventKind::ObservationDelivered,
                Some(Delivery::Delayed),
            );
            let n: u64 = selected.iter().map(|v| v.observations.delayed).sum();
            format!(
                "Delayed observations of {scope}: {n} observation.delivered event(s) with delivery_tick greater than \
                 capture_tick"
            )
        }
        MetricId::OverflowObservations => {
            observation_clauses(&mut clauses, vehicle, EventKind::ObservationOverflow, None);
            let n: u64 = selected.iter().map(|v| v.observations.overflow).sum();
            format!(
                "Overflow observations of {scope}: {n} observation.overflow event(s) (buffer full, newest lost)"
            )
        }
        MetricId::UndeliveredObservations => {
            let mut n = 0u64;
            for v in &selected {
                let ids: BTreeSet<ObservationId> = record
                    .observations
                    .iter()
                    .filter(|o| o.vehicle == v.vehicle_id && o.fate == ObservationFate::OnBoard)
                    .map(|o| o.id.clone())
                    .collect();
                n += ids.len() as u64;
                if !ids.is_empty() {
                    clauses.push(EventClause {
                        observation_ids: Some(ids),
                        ..EventClause::of_kinds(&[EventKind::ObservationQueued])
                            .entity(v.vehicle_id.as_str())
                    });
                }
            }
            format!(
                "Undelivered observations of {scope}: {n} observation(s) still on board at the end of the run; the \
                 filter shows their observation.queued events"
            )
        }
        MetricId::FirstBlocked => {
            for v in selected.iter().filter(|v| v.first_blocked.is_some()) {
                clauses.push(
                    EventClause::of_kinds(&[EventKind::VehicleBlocked])
                        .entity(v.vehicle_id.as_str()),
                );
            }
            let what: Vec<String> = selected
                .iter()
                .filter_map(|v| {
                    v.first_blocked.as_ref().map(|b| {
                        format!(
                            "{} at tick {} on segment {}",
                            v.vehicle_id, b.tick, b.segment_id
                        )
                    })
                })
                .collect();
            if what.is_empty() {
                format!("First blocked of {scope}: no vehicle.blocked event")
            } else {
                format!("First blocked of {scope}: {}", what.join("; "))
            }
        }
        MetricId::FirstExhausted => {
            for v in selected.iter().filter(|v| v.first_exhausted_tick.is_some()) {
                clauses.push(
                    EventClause::of_kinds(&[EventKind::EnergyExhausted])
                        .entity(v.vehicle_id.as_str()),
                );
            }
            let what: Vec<String> = selected
                .iter()
                .filter_map(|v| {
                    v.first_exhausted_tick
                        .map(|t| format!("{} at tick {t}", v.vehicle_id))
                })
                .collect();
            if what.is_empty() {
                format!("First exhausted of {scope}: no energy.exhausted event")
            } else {
                format!("First exhausted of {scope}: {}", what.join("; "))
            }
        }
    };

    let event_filter = EventFilter { clauses };
    let selected_events = event_filter.apply(&record.events);
    let cursor_tick = selected_events.first().map_or(0, |e| e.tick);
    let event_seqs: Vec<u64> = selected_events.iter().map(|e| e.seq).collect();
    let tail = if event_seqs.is_empty() {
        "no matching events; the replay cursor stays at tick 0".to_string()
    } else {
        format!(
            "{} matching event(s); the replay cursor jumps to tick {cursor_tick}",
            event_seqs.len()
        )
    };
    Evidence {
        event_filter,
        cursor_tick,
        event_seqs,
        description: format!("{description} ({tail})"),
    }
}

/// One clause for `kind` (of one vehicle, or of every vehicle), with an
/// optional delivery relation.
fn observation_clauses(
    clauses: &mut Vec<EventClause>,
    vehicle: Option<&VehicleId>,
    kind: EventKind,
    d: Option<Delivery>,
) {
    let mut clause = EventClause::of_kinds(&[kind]);
    clause.entity = vehicle.map(|v| v.as_str().to_string());
    clause.delivery = d;
    clauses.push(clause);
}
