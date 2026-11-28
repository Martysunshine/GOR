//! The three answers the final demonstration needs, derived only from
//! recorded events and observations:
//!
//! 1. why a vehicle missed an inspection (stop, vehicle, segment, first
//!    blocked tick);
//! 2. what vehicles recorded while the service was unavailable (observation,
//!    capture tick, position, what became of it);
//! 3. when those observations reached the dashboard (delivery tick per
//!    observation, and the restoration tick).

use crate::comparison::{
    Cause, Comparison, DisconnectedObservation, MissedStop, ObservationOutcome, ServiceWindow,
    cause_phrase,
};
use gor_core::ids::{ObservationId, VehicleId};
use gor_core::units::mm_as_m;
use serde::{Deserialize, Serialize};

/// When one disconnected observation reached the dashboard.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardArrival {
    pub observation_id: ObservationId,
    pub vehicle_id: VehicleId,
    /// `None`: it never reached the dashboard (lost, or still on board).
    pub delivery_tick: Option<u64>,
    pub delivery_seq: Option<u64>,
    /// The `service.restored` tick that ended the outage it was captured in.
    pub restoration_tick: Option<u64>,
    pub restoration_seq: Option<u64>,
}

/// The three answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DemoAnswers {
    /// (a) Inspections the baseline completed and the variant missed, with
    /// their cause (segment and first blocked tick for a closure).
    pub missed_inspections: Vec<MissedStop>,
    /// The variant's unavailable-service intervals.
    pub service_windows: Vec<ServiceWindow>,
    /// (b) Observations captured while the service was unavailable, in log
    /// order, with position and fate.
    pub recorded_while_disconnected: Vec<DisconnectedObservation>,
    /// (c) When each of those reached the dashboard, and the restoration tick.
    pub reached_dashboard: Vec<DashboardArrival>,
}

/// Derive the answers from a comparison (which holds the evidence it needs).
pub fn demo_answers(comparison: &Comparison) -> DemoAnswers {
    let reached_dashboard = comparison
        .disconnected
        .iter()
        .map(|d| {
            let window = comparison.service_windows.get(d.window);
            let (delivery_tick, delivery_seq) = match d.outcome {
                ObservationOutcome::Delivered {
                    delivery_tick,
                    event_seq,
                } => (Some(delivery_tick), Some(event_seq)),
                ObservationOutcome::Overflow { .. } | ObservationOutcome::Undelivered => {
                    (None, None)
                }
            };
            DashboardArrival {
                observation_id: d.observation_id.clone(),
                vehicle_id: d.vehicle_id.clone(),
                delivery_tick,
                delivery_seq,
                restoration_tick: window.and_then(|w| w.restored_tick),
                restoration_seq: window.and_then(|w| w.restored_seq),
            }
        })
        .collect();
    DemoAnswers {
        missed_inspections: comparison.missed_stops.clone(),
        service_windows: comparison.service_windows.clone(),
        recorded_while_disconnected: comparison.disconnected.clone(),
        reached_dashboard,
    }
}

impl DemoAnswers {
    /// Canonical JSON (integers and strings only).
    pub fn to_json(&self) -> String {
        gor_core::canon::to_canonical_string(self).expect("demo answers are integer-only")
    }

    /// Human-readable sentences, each ending with the event sequence numbers
    /// that are its evidence.
    pub fn text_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();

        // (a)
        if self.missed_inspections.is_empty() {
            lines.push(
                "(a) No inspection that the baseline completed was missed in the variant (evidence: the completed \
                 stop lists of both runs are equal)."
                    .to_string(),
            );
        }
        for m in &self.missed_inspections {
            let difference = match (&m.cause, m.cause_absent_in_baseline) {
                (Cause::Closure { segment_id, .. }, true) => {
                    format!(" The baseline recorded no vehicle.blocked event for segment {segment_id}, so the closure is a difference between the runs.")
                }
                (_, true) => " The baseline recorded no matching event, so this is a difference between the runs.".to_string(),
                (_, false) => String::new(),
            };
            let evidence = match m.cause.event_seq() {
                Some(seq) => format!(
                    "variant event #{seq}, baseline event #{}",
                    m.baseline_completed_seq
                ),
                None => format!("baseline event #{}", m.baseline_completed_seq),
            };
            lines.push(format!(
                "(a) {} missed inspection {}: {}. The baseline completed it at tick {}.{difference} (evidence: {evidence}).",
                m.vehicle_id,
                m.stop_id,
                cause_phrase(&m.cause),
                m.baseline_completed_tick,
            ));
        }

        // (b)
        if self.recorded_while_disconnected.is_empty() {
            lines.push(
                "(b) No observation was captured while the service was unavailable (evidence: no service.unavailable \
                 interval contains a capture)."
                    .to_string(),
            );
        }
        for d in &self.recorded_while_disconnected {
            let w = self.service_windows.get(d.window);
            let since = w.map_or(0, |w| w.unavailable_tick);
            let since_seq = w.map_or(0, |w| w.unavailable_seq);
            let pos = format!(
                "({}, {}, {}) m",
                mm_as_m(d.pos.x_mm),
                mm_as_m(d.pos.y_mm),
                mm_as_m(d.pos.z_mm)
            );
            let (fate, fate_evidence) = match d.outcome {
                ObservationOutcome::Delivered {
                    delivery_tick,
                    event_seq,
                } => (
                    format!("held on board and delivered at tick {delivery_tick}"),
                    format!("#{event_seq} observation.delivered"),
                ),
                ObservationOutcome::Overflow { event_seq } => (
                    "lost: the on-board buffer was full".to_string(),
                    format!("#{event_seq} observation.overflow"),
                ),
                ObservationOutcome::Undelivered => (
                    "still on board when the run ended".to_string(),
                    "no delivery event".to_string(),
                ),
            };
            let queued = d
                .queued_seq
                .map_or_else(String::new, |q| format!(", #{q} observation.queued"));
            lines.push(format!(
                "(b) {} captured {} at tick {} at {pos} while the service was unavailable (since tick {since}); it was \
                 {fate} (evidence: events #{} observation.captured{queued}, {fate_evidence}, #{since_seq} \
                 service.unavailable).",
                d.vehicle_id, d.observation_id, d.capture_tick, d.capture_seq
            ));
        }

        // (c)
        for a in &self.reached_dashboard {
            let line = match (a.delivery_tick, a.restoration_tick) {
                (Some(d), Some(r)) => format!(
                    "(c) {} reached the dashboard at tick {d}, when the service was restored at tick {r} (evidence: \
                     events #{} observation.delivered, #{} service.restored).",
                    a.observation_id,
                    a.delivery_seq.unwrap_or_default(),
                    a.restoration_seq.unwrap_or_default()
                ),
                (Some(d), None) => format!(
                    "(c) {} reached the dashboard at tick {d} (evidence: event #{} observation.delivered).",
                    a.observation_id,
                    a.delivery_seq.unwrap_or_default()
                ),
                (None, Some(r)) => format!(
                    "(c) {} never reached the dashboard although the service was restored at tick {r} (evidence: \
                     event #{} service.restored).",
                    a.observation_id,
                    a.restoration_seq.unwrap_or_default()
                ),
                (None, None) => format!(
                    "(c) {} never reached the dashboard and the service was not restored before the run ended \
                     (evidence: no service.restored event after the outage).",
                    a.observation_id
                ),
            };
            lines.push(line);
        }
        lines
    }
}
