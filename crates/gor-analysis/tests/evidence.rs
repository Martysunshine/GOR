//! Inspectable metrics: each filter selects exactly the events the metric is
//! made of, and the cursor is the tick of the first of them.

mod common;

use common::*;
use gor_analysis::{EventFilter, MetricId, evidence};
use gor_core::snapshot::MotionKind;
use gor_profiles::{OutageBehaviour, ProfileRegistry};
use gor_sim::RunRecord;

/// Evidence for `metric`, checked against the expected event sequence numbers.
#[track_caller]
fn check(record: &RunRecord, vehicle: Option<&str>, metric: MetricId, seqs: &[u64], cursor: u64) {
    let id = vehicle.map(vid);
    let ev = evidence(record, id.as_ref(), metric);
    let applied: Vec<u64> = ev
        .event_filter
        .apply(&record.events)
        .iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(applied, seqs, "{metric:?}: {}", ev.description);
    assert_eq!(ev.event_seqs, seqs, "{metric:?}");
    assert_eq!(ev.cursor_tick, cursor, "{metric:?}");
    if let Some(first) = applied.first() {
        assert_eq!(
            ev.cursor_tick, record.events[*first as usize].tick,
            "the cursor is the first selected event's tick"
        );
    }
    assert!(!ev.description.is_empty());
}

#[test]
fn f1_filters_select_exactly_the_events_of_the_golden_log() {
    // Event log of F1 (TICK_SEMANTICS section 7), by sequence number:
    //  0 run.started                       10 captured obs-0004 (tick 20)
    //  1 captured obs-0000 (0)             11 overflow obs-0004 (20)
    //  2 delivered obs-0000 (0)            12 service.restored (25)
    //  3 captured obs-0001 (5)             13 delivered obs-0002 flushed (25)
    //  4 delivered obs-0001 (5)            14 delivered obs-0003 flushed (25)
    //  5 service.unavailable (10)          15 captured obs-0005 (25)
    //  6 captured obs-0002 (10)            16 delivered obs-0005 (25)
    //  7 queued obs-0002 (10)              17 run.finished (25)
    //  8 captured obs-0003 (15)
    //  9 queued obs-0003 (15)
    let r = f1_record();
    let all: Vec<u64> = (0..18).collect();
    assert_eq!(EventFilter::all().seqs(&r.events), all);
    assert!(EventFilter::none().apply(&r.events).is_empty());

    check(
        &r,
        Some("eq-1"),
        MetricId::CapturedObservations,
        &[1, 3, 6, 8, 10, 15],
        0,
    );
    check(
        &r,
        Some("eq-1"),
        MetricId::DeliveredObservations,
        &[2, 4, 13, 14, 16],
        0,
    );
    check(
        &r,
        Some("eq-1"),
        MetricId::ImmediateObservations,
        &[2, 4, 16],
        0,
    );
    // Delayed: delivery_tick 25 > capture_tick 10 and 15.
    check(
        &r,
        Some("eq-1"),
        MetricId::DelayedObservations,
        &[13, 14],
        25,
    );
    check(&r, Some("eq-1"), MetricId::OverflowObservations, &[11], 20);
    check(&r, Some("eq-1"), MetricId::UndeliveredObservations, &[], 0);
    check(&r, Some("eq-1"), MetricId::UnavailableTime, &[5, 12], 10);
    check(&r, Some("eq-1"), MetricId::BatteryUse, &[0, 17], 0);
    // Stationary equipment has no assigned stops, no blocks, no exhaustion.
    check(&r, Some("eq-1"), MetricId::CompletedInspections, &[], 0);
    check(&r, Some("eq-1"), MetricId::UnfinishedInspections, &[], 0);
    check(&r, Some("eq-1"), MetricId::FirstBlocked, &[], 0);
    check(&r, Some("eq-1"), MetricId::FirstExhausted, &[], 0);

    // The run-wide scope gives the same events for a one-vehicle run.
    check(&r, None, MetricId::DelayedObservations, &[13, 14], 25);
    check(&r, None, MetricId::UnavailableTime, &[5, 12], 10);
    // An unknown vehicle selects nothing.
    check(&r, Some("nobody"), MetricId::DelayedObservations, &[], 0);
    check(&r, Some("nobody"), MetricId::CompletedInspections, &[], 0);
}

#[test]
fn the_filter_of_delayed_observations_is_the_delivered_events_with_a_later_delivery() {
    for record in [
        f1_record(),
        combined_record(&["seg-b"], Some("after-storm")),
    ] {
        let ev = evidence(&record, None, MetricId::DelayedObservations);
        let by_rule: Vec<u64> = record
            .events
            .iter()
            .filter(|e| e.kind.key() == "observation.delivered" && e.delivery_tick > e.capture_tick)
            .map(|e| e.seq)
            .collect();
        assert_eq!(ev.event_seqs, by_rule);
        assert!(!by_rule.is_empty());
    }
}

#[test]
fn after_storm_unfinished_stops_trace_to_the_blocked_event() {
    let storm = rover_record(&["seg-b"], Some("after-storm"));
    let blocked = event_seq(&storm, 54, "vehicle.blocked", "rover-1");
    let completed = event_seq(&storm, 37, "inspection.completed", "rover-1");
    // The rover never reached stop-2 or stop-3, so the only recorded events
    // behind the unfinished stops are the block (tick 54).
    check(
        &storm,
        Some("rover-1"),
        MetricId::UnfinishedInspections,
        &[blocked],
        54,
    );
    check(
        &storm,
        Some("rover-1"),
        MetricId::FirstBlocked,
        &[blocked],
        54,
    );
    check(
        &storm,
        Some("rover-1"),
        MetricId::CompletedInspections,
        &[completed],
        37,
    );
    check(
        &storm,
        None,
        MetricId::UnfinishedInspections,
        &[blocked],
        54,
    );
    let ev = evidence(
        &storm,
        Some(&vid("rover-1")),
        MetricId::UnfinishedInspections,
    );
    assert!(
        ev.description.contains("2 assigned stop(s)"),
        "{}",
        ev.description
    );

    // Baseline: all three completed (ticks 37, 81, 144), nothing unfinished.
    let base = rover_record(&[], None);
    let done: Vec<u64> = [
        (37, "inspection.completed"),
        (81, "inspection.completed"),
        (144, "inspection.completed"),
    ]
    .iter()
    .map(|(t, k)| event_seq(&base, *t, k, "rover-1"))
    .collect();
    check(
        &base,
        Some("rover-1"),
        MetricId::CompletedInspections,
        &done,
        37,
    );
    check(
        &base,
        Some("rover-1"),
        MetricId::UnfinishedInspections,
        &[],
        0,
    );
}

#[test]
fn an_exhausted_vehicle_is_traced_to_its_energy_event() {
    // 180 000 000 uJ at 60 W: exactly three intervals, exhausted at tick 3,
    // before the first stop (200 m at 6 m/s is tick 34).
    let tiny = profile(
        "tiny-rover",
        MotionKind::GroundRoad,
        6_000,
        50,
        60_000,
        20_000,
        OutageBehaviour::BufferObservations,
        10,
        5,
    );
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let v = assign(
        &mut registry,
        &tiny,
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1"]),
    );
    let r = record_of(&w, &registry, &plan(&w, 10, vec![v], vec![]));
    let exhausted = event_seq(&r, 3, "energy.exhausted", "rover-1");
    check(
        &r,
        Some("rover-1"),
        MetricId::UnfinishedInspections,
        &[exhausted],
        3,
    );
    check(
        &r,
        Some("rover-1"),
        MetricId::FirstExhausted,
        &[exhausted],
        3,
    );
    check(
        &r,
        Some("rover-1"),
        MetricId::BatteryUse,
        &[0, exhausted, event_seq(&r, 10, "run.finished", "run")],
        0,
    );
}

#[test]
fn undelivered_observations_select_their_queued_events() {
    // Outage [10, 40) beyond the run end: obs-0002 (tick 10) and obs-0003
    // (tick 15) are queued and never delivered; ticks 20 and 25 overflow.
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let eq = assign(
        &mut registry,
        &equipment(5, 2),
        "eq-1",
        None,
        gor_sim::Task::Stationary,
    );
    let r = record_of(
        &w,
        &registry,
        &plan(&w, 25, vec![eq], vec![outage("o", 10, 40)]),
    );
    let queued: Vec<u64> = r
        .events
        .iter()
        .filter(|e| e.kind.key() == "observation.queued")
        .map(|e| e.seq)
        .collect();
    assert_eq!(queued.len(), 2);
    check(
        &r,
        Some("eq-1"),
        MetricId::UndeliveredObservations,
        &queued,
        10,
    );
    // Only the unavailable event: nothing restored it before the run ended.
    check(
        &r,
        Some("eq-1"),
        MetricId::UnavailableTime,
        &[event_seq(
            &r,
            10,
            "service.unavailable",
            "service:telemetry",
        )],
        10,
    );
}

#[test]
fn run_wide_and_per_vehicle_scopes_split_the_combined_log() {
    let r = combined_record(&["seg-b"], Some("after-storm"));
    let run_wide = evidence(&r, None, MetricId::DelayedObservations);
    let drone = evidence(&r, Some(&vid("drone-1")), MetricId::DelayedObservations);
    let rover = evidence(&r, Some(&vid("rover-1")), MetricId::DelayedObservations);
    assert_eq!(
        (
            run_wide.event_seqs.len(),
            drone.event_seqs.len(),
            rover.event_seqs.len()
        ),
        (6, 4, 2)
    );
    let mut merged: Vec<u64> = drone
        .event_seqs
        .iter()
        .chain(&rover.event_seqs)
        .copied()
        .collect();
    merged.sort_unstable();
    assert_eq!(merged, run_wide.event_seqs);
    assert_eq!(
        run_wide.cursor_tick, 80,
        "all six are flushed at the restoration tick"
    );
}

#[test]
fn evidence_is_serialisable_and_deterministic() {
    let r = combined_record(&["seg-b"], Some("after-storm"));
    for metric in MetricId::ALL {
        let a = evidence(&r, None, metric);
        let b = evidence(&r, None, metric);
        assert_eq!(a, b);
        let json = gor_core::canon::to_canonical_string(&a).unwrap();
        let back: gor_analysis::Evidence = serde_json::from_str(&json).unwrap();
        assert_eq!(back, a, "{metric:?}");
    }
    assert_eq!(MetricId::ALL.len(), 12);
    let keys: std::collections::BTreeSet<&str> = MetricId::ALL.iter().map(|m| m.key()).collect();
    assert_eq!(keys.len(), 12);
}
