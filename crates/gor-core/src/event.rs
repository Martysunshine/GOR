//! Domain events: the evidence a run leaves behind.
//!
//! Every event has a tick, a kind, the entity it concerns, a reason and a
//! sequence number (brief 03, step 6). The **canonical event digest** is the
//! SHA-256 over each event's canonical JSON line; it contains no wall-clock
//! time, camera state or build ID, so the same manifest gives the same digest
//! through the UI, the CLI and the container, at any playback speed.
//!
//! All kinds for every stage are declared here up front so that adding
//! behaviour never changes the serialised name of an existing event.

use crate::canon::{CanonError, LineDigest, to_canonical_bytes};
use crate::ids::{EventId, ObservationId, SegmentId, StopId};
use serde::{Deserialize, Serialize};

/// The `entity` value used for run-level events.
pub const ENTITY_RUN: &str = "run";
/// The `entity` value used for telemetry-service events.
pub const ENTITY_TELEMETRY: &str = "service:telemetry";

/// What happened. Serialised as dotted lowercase names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EventKind {
    #[serde(rename = "run.started")]
    RunStarted,
    #[serde(rename = "run.finished")]
    RunFinished,
    /// The telemetry service became unavailable (start of a scheduled interval).
    #[serde(rename = "service.unavailable")]
    ServiceUnavailable,
    /// The telemetry service became available again.
    #[serde(rename = "service.restored")]
    ServiceRestored,
    #[serde(rename = "vehicle.departed")]
    VehicleDeparted,
    /// Reached a waypoint or stop.
    #[serde(rename = "vehicle.arrived")]
    VehicleArrived,
    /// Stopped at the entry of a closed segment. Carries `segment_id`.
    #[serde(rename = "vehicle.blocked")]
    VehicleBlocked,
    /// Began holding position because of a service outage.
    #[serde(rename = "vehicle.paused")]
    VehiclePaused,
    /// Resumed after a service outage.
    #[serde(rename = "vehicle.resumed")]
    VehicleResumed,
    /// Reached the end of its path.
    #[serde(rename = "vehicle.finished")]
    VehicleFinished,
    #[serde(rename = "inspection.started")]
    InspectionStarted,
    /// An assigned stop was inspected. Carries `stop_id`.
    #[serde(rename = "inspection.completed")]
    InspectionCompleted,
    /// A delay attributable to a stated assumption (e.g. rain lengthens dwell).
    #[serde(rename = "delay.assumption")]
    DelayAssumption,
    /// An observation was recorded on board. Carries `observation_id`, `capture_tick`.
    #[serde(rename = "observation.captured")]
    ObservationCaptured,
    /// The observation was held on board because the service was unavailable.
    #[serde(rename = "observation.queued")]
    ObservationQueued,
    /// The observation was lost: the on-board buffer was full.
    #[serde(rename = "observation.overflow")]
    ObservationOverflow,
    /// The observation reached the dashboard. Carries `capture_tick` and `delivery_tick`.
    #[serde(rename = "observation.delivered")]
    ObservationDelivered,
    /// Battery reached zero. Emitted once per vehicle.
    #[serde(rename = "energy.exhausted")]
    EnergyExhausted,
}

impl EventKind {
    /// The serialised name, e.g. `"observation.delivered"`.
    pub fn key(self) -> &'static str {
        match self {
            EventKind::RunStarted => "run.started",
            EventKind::RunFinished => "run.finished",
            EventKind::ServiceUnavailable => "service.unavailable",
            EventKind::ServiceRestored => "service.restored",
            EventKind::VehicleDeparted => "vehicle.departed",
            EventKind::VehicleArrived => "vehicle.arrived",
            EventKind::VehicleBlocked => "vehicle.blocked",
            EventKind::VehiclePaused => "vehicle.paused",
            EventKind::VehicleResumed => "vehicle.resumed",
            EventKind::VehicleFinished => "vehicle.finished",
            EventKind::InspectionStarted => "inspection.started",
            EventKind::InspectionCompleted => "inspection.completed",
            EventKind::DelayAssumption => "delay.assumption",
            EventKind::ObservationCaptured => "observation.captured",
            EventKind::ObservationQueued => "observation.queued",
            EventKind::ObservationOverflow => "observation.overflow",
            EventKind::ObservationDelivered => "observation.delivered",
            EventKind::EnergyExhausted => "energy.exhausted",
        }
    }
}

/// Why it happened. A cause may only be claimed in reports when an event with
/// the matching reason exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Nothing more specific than the kind itself.
    None,
    /// A scheduled (authored) event took effect.
    Scheduled,
    /// The next road segment in the direction of travel is closed.
    SegmentClosed,
    /// The telemetry service is unavailable.
    ServiceOutage,
    /// The telemetry service came back.
    ServiceRestored,
    /// The on-board observation buffer was full.
    BufferFull,
    /// The battery is empty.
    BatteryExhausted,
    /// The weather preset is rain (fictional effect: longer inspection dwell).
    WeatherRain,
    /// The vehicle reached a waypoint or stop.
    WaypointReached,
    /// The vehicle reached the end of its path.
    PathEnd,
    /// The run reached its planned duration.
    DurationReached,
    /// The run was stopped before its planned duration; it is not comparable.
    Truncated,
    /// Periodic observation per the profile's `observation_period_ticks`.
    Periodic,
    /// Delivered at capture time: the service was available.
    Immediate,
    /// Delivered later than captured: flushed when the service was restored.
    Flushed,
}

impl Reason {
    pub fn key(self) -> &'static str {
        match self {
            Reason::None => "none",
            Reason::Scheduled => "scheduled",
            Reason::SegmentClosed => "segment_closed",
            Reason::ServiceOutage => "service_outage",
            Reason::ServiceRestored => "service_restored",
            Reason::BufferFull => "buffer_full",
            Reason::BatteryExhausted => "battery_exhausted",
            Reason::WeatherRain => "weather_rain",
            Reason::WaypointReached => "waypoint_reached",
            Reason::PathEnd => "path_end",
            Reason::DurationReached => "duration_reached",
            Reason::Truncated => "truncated",
            Reason::Periodic => "periodic",
            Reason::Immediate => "immediate",
            Reason::Flushed => "flushed",
        }
    }
}

/// One domain event. Unknown fields are rejected on parse, so a log written
/// by a newer build cannot silently lose data in an older one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// Position in the run's event log, starting at 0, strictly increasing.
    pub seq: u64,
    /// Tick at which the event happened.
    pub tick: u64,
    pub kind: EventKind,
    /// A vehicle ID, [`ENTITY_TELEMETRY`] or [`ENTITY_RUN`].
    pub entity: String,
    pub reason: Reason,
    /// The road segment involved (blocked events).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_id: Option<SegmentId>,
    /// The stop involved (arrival / inspection events).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_id: Option<StopId>,
    /// The observation involved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_id: Option<ObservationId>,
    /// When the observation was captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_tick: Option<u64>,
    /// When the observation reached the dashboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_tick: Option<u64>,
    /// The scheduled event that caused this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_event_id: Option<EventId>,
    /// Vehicle path progress at the time of the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_um: Option<i64>,
    /// Vehicle energy at the time of the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_uj: Option<i64>,
    /// Extra ticks attributed to the stated assumption (delay events).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ticks: Option<u64>,
}

impl Event {
    /// A bare event; set the optional fields with struct update or the `with_*` helpers.
    pub fn new(tick: u64, kind: EventKind, entity: impl Into<String>, reason: Reason) -> Self {
        Self {
            seq: 0,
            tick,
            kind,
            entity: entity.into(),
            reason,
            segment_id: None,
            stop_id: None,
            observation_id: None,
            capture_tick: None,
            delivery_tick: None,
            source_event_id: None,
            progress_um: None,
            energy_uj: None,
            delay_ticks: None,
        }
    }
    pub fn with_segment(mut self, id: SegmentId) -> Self {
        self.segment_id = Some(id);
        self
    }
    pub fn with_stop(mut self, id: StopId) -> Self {
        self.stop_id = Some(id);
        self
    }
    pub fn with_observation(mut self, id: ObservationId, capture_tick: u64) -> Self {
        self.observation_id = Some(id);
        self.capture_tick = Some(capture_tick);
        self
    }
    pub fn with_delivery(mut self, delivery_tick: u64) -> Self {
        self.delivery_tick = Some(delivery_tick);
        self
    }
    pub fn with_source(mut self, id: EventId) -> Self {
        self.source_event_id = Some(id);
        self
    }
    pub fn with_progress(mut self, progress_um: i64) -> Self {
        self.progress_um = Some(progress_um);
        self
    }
    pub fn with_energy(mut self, energy_uj: i64) -> Self {
        self.energy_uj = Some(energy_uj);
        self
    }
    pub fn with_delay(mut self, delay_ticks: u64) -> Self {
        self.delay_ticks = Some(delay_ticks);
        self
    }

    /// The canonical JSON line for this event (no trailing newline).
    pub fn canonical_line(&self) -> Result<Vec<u8>, CanonError> {
        to_canonical_bytes(self)
    }
}

/// An append-only event log that assigns sequence numbers and maintains the
/// canonical digest incrementally.
#[derive(Clone, Default)]
pub struct EventLog {
    events: Vec<Event>,
    digest: LineDigest,
}

impl EventLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append an event, assigning the next sequence number. Returns it.
    pub fn push(&mut self, mut event: Event) -> u64 {
        event.seq = self.events.len() as u64;
        let line = event.canonical_line().expect("events are integer-only");
        self.digest.push_line(&line);
        let seq = event.seq;
        self.events.push(event);
        seq
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }
    pub fn len(&self) -> usize {
        self.events.len()
    }
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Canonical digest of everything logged so far.
    pub fn digest(&self) -> String {
        self.digest.clone().finish()
    }

    /// The log as newline-terminated canonical JSON lines (`events.jsonl`).
    pub fn to_jsonl(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for e in &self.events {
            out.extend_from_slice(&e.canonical_line().expect("events are integer-only"));
            out.push(b'\n');
        }
        out
    }
}

/// Canonical digest of a slice of events (must equal [`EventLog::digest`]).
pub fn digest_events(events: &[Event]) -> String {
    let mut d = LineDigest::new();
    for e in events {
        d.push_line(&e.canonical_line().expect("events are integer-only"));
    }
    d.finish()
}

/// Parse `events.jsonl`. Blank lines are ignored; a bad line is reported with
/// its 1-based line number. Unknown fields are rejected, and `seq` must start
/// at 0 and increase by exactly 1 per event (as [`EventLog`] writes it); the
/// first event that breaks that is reported with its line number.
pub fn parse_jsonl(bytes: &[u8]) -> Result<Vec<Event>, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("event log is not UTF-8: {e}"))?;
    let mut out: Vec<Event> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let e: Event = serde_json::from_str(line).map_err(|e| format!("event log line {}: {e}", i + 1))?;
        let expected = out.len() as u64;
        if e.seq != expected {
            return Err(format!(
                "event log line {}: sequence number is {} but must be {expected} (sequence numbers run 0, 1, 2, ...)",
                i + 1,
                e.seq
            ));
        }
        out.push(e);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canon::sha256_hex;

    fn sample_log() -> EventLog {
        let mut log = EventLog::new();
        log.push(Event::new(0, EventKind::RunStarted, ENTITY_RUN, Reason::None));
        log.push(
            Event::new(10, EventKind::ServiceUnavailable, ENTITY_TELEMETRY, Reason::Scheduled)
                .with_source(EventId::new("outage-1").unwrap()),
        );
        log.push(
            Event::new(10, EventKind::ObservationCaptured, "drone-1", Reason::Periodic)
                .with_observation(ObservationId::new("drone-1.obs-2").unwrap(), 10),
        );
        log.push(
            Event::new(25, EventKind::ObservationDelivered, "drone-1", Reason::Flushed)
                .with_observation(ObservationId::new("drone-1.obs-2").unwrap(), 10)
                .with_delivery(25),
        );
        log.push(
            Event::new(31, EventKind::VehicleBlocked, "rover-1", Reason::SegmentClosed)
                .with_segment(SegmentId::new("seg-041").unwrap())
                .with_progress(41_000_000_000),
        );
        log
    }

    #[test]
    fn sequence_numbers_are_assigned_in_order() {
        let log = sample_log();
        let seqs: Vec<u64> = log.events().iter().map(|e| e.seq).collect();
        assert_eq!(seqs, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn canonical_line_golden() {
        let log = sample_log();
        let line = String::from_utf8(log.events()[3].canonical_line().unwrap()).unwrap();
        assert_eq!(
            line,
            r#"{"capture_tick":10,"delivery_tick":25,"entity":"drone-1","kind":"observation.delivered","observation_id":"drone-1.obs-2","reason":"flushed","seq":3,"tick":25}"#
        );
        let line = String::from_utf8(log.events()[4].canonical_line().unwrap()).unwrap();
        assert_eq!(
            line,
            r#"{"entity":"rover-1","kind":"vehicle.blocked","progress_um":41000000000,"reason":"segment_closed","segment_id":"seg-041","seq":4,"tick":31}"#
        );
    }

    #[test]
    fn digest_is_incremental_and_matches_the_jsonl_bytes() {
        let log = sample_log();
        assert_eq!(log.digest(), digest_events(log.events()));
        assert_eq!(log.digest(), sha256_hex(&log.to_jsonl()));
    }

    #[test]
    fn order_matters_to_the_digest() {
        let a = sample_log();
        let mut b = EventLog::new();
        let mut events: Vec<Event> = a.events().to_vec();
        events.swap(2, 3);
        for e in events {
            b.push(e);
        }
        assert_ne!(a.digest(), b.digest());
    }

    #[test]
    fn jsonl_round_trips_and_reports_bad_lines() {
        let log = sample_log();
        let parsed = parse_jsonl(&log.to_jsonl()).unwrap();
        assert_eq!(parsed, log.events());
        let mut bad = log.to_jsonl();
        bad.extend_from_slice(b"{not json}\n");
        let err = parse_jsonl(&bad).unwrap_err();
        assert!(err.contains("line 6"), "{err}");
    }

    #[test]
    fn unknown_fields_are_rejected_with_the_line_number() {
        let good = r#"{"entity":"run","kind":"run.started","reason":"none","seq":0,"tick":0}"#;
        assert_eq!(parse_jsonl(good.as_bytes()).unwrap().len(), 1);
        let extra = r#"{"entity":"run","kind":"run.finished","reason":"none","seq":1,"tick":0,"bogus":1}"#;
        let bad = [good, extra, ""].join("\n");
        let err = parse_jsonl(bad.as_bytes()).unwrap_err();
        assert!(err.contains("line 2") && err.contains("bogus"), "{err}");
    }

    #[test]
    fn sequence_numbers_must_start_at_zero_and_be_contiguous() {
        let line = |seq: u64| format!(r#"{{"entity":"run","kind":"run.started","reason":"none","seq":{seq},"tick":0}}"#);
        let join = |seqs: &[u64]| seqs.iter().map(|s| line(*s)).collect::<Vec<_>>().join("\n");
        assert_eq!(parse_jsonl(join(&[0, 1, 2]).as_bytes()).unwrap().len(), 3);
        // Blank lines do not consume a sequence number.
        let spaced = [line(0), String::new(), line(1), String::new()].join("\n");
        assert_eq!(parse_jsonl(spaced.as_bytes()).unwrap().len(), 2);
        for (seqs, bad_line) in [(&[7, 3][..], 1), (&[1][..], 1), (&[0, 2][..], 2), (&[0, 1, 1][..], 3), (&[0, 0][..], 2)] {
            let err = parse_jsonl(join(seqs).as_bytes()).unwrap_err();
            assert!(err.contains(&format!("line {bad_line}")) && err.contains("sequence number"), "{seqs:?}: {err}");
        }
        // What EventLog writes always parses back.
        let log = sample_log();
        assert_eq!(parse_jsonl(&log.to_jsonl()).unwrap(), log.events());
    }

    #[test]
    fn kind_and_reason_keys_match_serialisation() {
        for kind in [
            EventKind::RunStarted,
            EventKind::RunFinished,
            EventKind::ServiceUnavailable,
            EventKind::ServiceRestored,
            EventKind::VehicleDeparted,
            EventKind::VehicleArrived,
            EventKind::VehicleBlocked,
            EventKind::VehiclePaused,
            EventKind::VehicleResumed,
            EventKind::VehicleFinished,
            EventKind::InspectionStarted,
            EventKind::InspectionCompleted,
            EventKind::DelayAssumption,
            EventKind::ObservationCaptured,
            EventKind::ObservationQueued,
            EventKind::ObservationOverflow,
            EventKind::ObservationDelivered,
            EventKind::EnergyExhausted,
        ] {
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{}\"", kind.key()));
        }
        for reason in [
            Reason::None,
            Reason::Scheduled,
            Reason::SegmentClosed,
            Reason::ServiceOutage,
            Reason::ServiceRestored,
            Reason::BufferFull,
            Reason::BatteryExhausted,
            Reason::WeatherRain,
            Reason::WaypointReached,
            Reason::PathEnd,
            Reason::DurationReached,
            Reason::Truncated,
            Reason::Periodic,
            Reason::Immediate,
            Reason::Flushed,
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), format!("\"{}\"", reason.key()));
        }
    }
}
