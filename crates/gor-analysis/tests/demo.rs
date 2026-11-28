//! The three answers of the final demonstration on the combined scenario:
//! a rover blocked by the "After storm" closure of `seg-b`, and a drone that
//! buffers observations through the telemetry outage `[60, 80)`.
//!
//! Hand derivation (TICK_SEMANTICS sections 3-6, F3):
//!
//! * Rover, 6 m/s from tick 0 on road chainage 0..1000 m. Baseline: stop-1
//!   (200 m) completed at tick 37, stop-2 (450 m) at 81, stop-3 (800 m) at 144.
//!   After storm (`seg-b` closed, entry at 300 m): stop-1 at 37, then 100 m is
//!   17 intervals, so `vehicle.blocked` (segment_closed) at tick 54 at progress
//!   300 m. Stop-2 and stop-3 are missed.
//! * Outage `[60, 80)`: `service.unavailable` at 60, `service.restored` at 80.
//! * Drone, 8 m/s along `line` from (100, 100, 50) m: at tick t it is at
//!   x = 100 + 8t m, y = 100 m, z = 50 m. Period 5: captures at 60, 65, 70, 75
//!   fall inside the outage and are queued (buffer 20); they are flushed at 80.
//!   Observation IDs count from 0 per vehicle, so tick t is `obs-(t/5)`:
//!   0012, 0013, 0014, 0015.
//! * Rover, period 10: captures at 60 and 70 (`obs-0006`, `obs-0007`), also
//!   queued and flushed at 80. It is blocked at 300 m on the road, so its
//!   position is x = 300 m, y = 200 m, z = 300 000 mm / 100 = 3 000 mm.
//! * Within a tick, captures run in vehicle-ID order (`drone-1` before
//!   `rover-1`), so the log order is 60 drone, 60 rover, 65 drone, 70 drone,
//!   70 rover, 75 drone.

mod common;

use common::*;
use gor_analysis::{Cause, Comparison, ObservationOutcome, demo_answers};
use gor_core::geom::PosMm;
use gor_sim::RunRecord;

fn pair() -> (RunRecord, RunRecord) {
    (
        combined_record(&[], None),
        combined_record(&["seg-b"], Some("after-storm")),
    )
}

fn delivered_seq(r: &RunRecord, id: &str) -> u64 {
    let hits: Vec<u64> = r
        .events
        .iter()
        .filter(|e| {
            e.kind.key() == "observation.delivered"
                && e.observation_id.as_ref().is_some_and(|o| o.as_str() == id)
        })
        .map(|e| e.seq)
        .collect();
    assert_eq!(hits.len(), 1, "{id}");
    hits[0]
}

fn queued_seq(r: &RunRecord, id: &str) -> u64 {
    let hits: Vec<u64> = r
        .events
        .iter()
        .filter(|e| {
            e.kind.key() == "observation.queued"
                && e.observation_id.as_ref().is_some_and(|o| o.as_str() == id)
        })
        .map(|e| e.seq)
        .collect();
    assert_eq!(hits.len(), 1, "{id}");
    hits[0]
}

fn captured_seq(r: &RunRecord, id: &str) -> u64 {
    let hits: Vec<u64> = r
        .events
        .iter()
        .filter(|e| {
            e.kind.key() == "observation.captured"
                && e.observation_id.as_ref().is_some_and(|o| o.as_str() == id)
        })
        .map(|e| e.seq)
        .collect();
    assert_eq!(hits.len(), 1, "{id}");
    hits[0]
}

#[test]
fn answer_a_why_the_rover_missed_its_inspections() {
    let (baseline, storm) = pair();
    let answers = demo_answers(&Comparison::new(&baseline, &storm));
    let blocked = event_seq(&storm, 54, "vehicle.blocked", "rover-1");
    let cause = Cause::Closure {
        segment_id: seg("seg-b"),
        first_blocked_tick: 54,
        event_seq: blocked,
    };
    let got: Vec<(&str, &str, u64, &Cause)> = answers
        .missed_inspections
        .iter()
        .map(|m| {
            (
                m.vehicle_id.as_str(),
                m.stop_id.as_str(),
                m.baseline_completed_tick,
                &m.cause,
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("rover-1", "stop-2", 81, &cause),
            ("rover-1", "stop-3", 144, &cause)
        ]
    );
}

#[test]
fn answer_b_what_was_recorded_while_disconnected() {
    let (baseline, storm) = pair();
    let c = Comparison::new(&baseline, &storm);
    let answers = demo_answers(&c);

    assert_eq!(answers.service_windows.len(), 1);
    let w = &answers.service_windows[0];
    assert_eq!((w.unavailable_tick, w.restored_tick), (60, Some(80)));
    assert_eq!(
        w.unavailable_seq,
        event_seq(&storm, 60, "service.unavailable", "service:telemetry")
    );
    assert_eq!(
        w.restored_seq,
        Some(event_seq(
            &storm,
            80,
            "service.restored",
            "service:telemetry"
        ))
    );

    // (id, capture tick, position in mm), in log order.
    let drone = |t: i64| PosMm::new((100 + 8 * t) * 1_000, 100_000, 50_000);
    let rover_blocked = PosMm::new(300_000, 200_000, 3_000);
    let expected = [
        ("drone-1.obs-0012", 60, drone(60)),
        ("rover-1.obs-0006", 60, rover_blocked),
        ("drone-1.obs-0013", 65, drone(65)),
        ("drone-1.obs-0014", 70, drone(70)),
        ("rover-1.obs-0007", 70, rover_blocked),
        ("drone-1.obs-0015", 75, drone(75)),
    ];
    let got: Vec<(&str, u64, PosMm)> = answers
        .recorded_while_disconnected
        .iter()
        .map(|d| (d.observation_id.as_str(), d.capture_tick, d.pos))
        .collect();
    assert_eq!(got, expected.to_vec());
    assert_eq!(
        drone(60),
        PosMm::new(580_000, 100_000, 50_000),
        "x = 100 + 8 * 60 m"
    );

    // Every one was held on board (queued) and delivered at tick 80.
    for d in &answers.recorded_while_disconnected {
        assert_eq!(d.window, 0);
        let id = d.observation_id.as_str();
        assert_eq!(d.capture_seq, captured_seq(&storm, id));
        assert_eq!(d.queued_seq, Some(queued_seq(&storm, id)));
        assert_eq!(
            d.outcome,
            ObservationOutcome::Delivered {
                delivery_tick: 80,
                event_seq: delivered_seq(&storm, id)
            }
        );
    }
    // The captures at 55 (before) and 80 (the restoration tick, delivered
    // immediately after the flush) are not "while disconnected".
    assert!(
        answers
            .recorded_while_disconnected
            .iter()
            .all(|d| (60..80).contains(&d.capture_tick))
    );
}

#[test]
fn answer_c_when_they_reached_the_dashboard() {
    let (baseline, storm) = pair();
    let answers = demo_answers(&Comparison::new(&baseline, &storm));
    assert_eq!(answers.reached_dashboard.len(), 6);
    let restored = event_seq(&storm, 80, "service.restored", "service:telemetry");
    for a in &answers.reached_dashboard {
        assert_eq!(a.delivery_tick, Some(80), "{}", a.observation_id);
        assert_eq!(a.restoration_tick, Some(80));
        assert_eq!(a.restoration_seq, Some(restored));
        assert_eq!(
            a.delivery_seq,
            Some(delivered_seq(&storm, a.observation_id.as_str()))
        );
    }
    let ids: Vec<&str> = answers
        .reached_dashboard
        .iter()
        .map(|a| a.observation_id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "drone-1.obs-0012",
            "rover-1.obs-0006",
            "drone-1.obs-0013",
            "drone-1.obs-0014",
            "rover-1.obs-0007",
            "drone-1.obs-0015"
        ]
    );
}

#[test]
fn the_text_lines_state_each_answer_and_end_with_event_numbers() {
    let (baseline, storm) = pair();
    let lines = demo_answers(&Comparison::new(&baseline, &storm)).text_lines();
    assert_eq!(lines.len(), 2 + 6 + 6);

    let blocked = event_seq(&storm, 54, "vehicle.blocked", "rover-1");
    let done2 = event_seq(&baseline, 81, "inspection.completed", "rover-1");
    assert_eq!(
        lines[0],
        format!(
            "(a) rover-1 missed inspection stop-2: road segment seg-b was closed; first blocked at tick 54 (event \
             #{blocked}, vehicle.blocked, reason segment_closed). The baseline completed it at tick 81. The baseline \
             recorded no vehicle.blocked event for segment seg-b, so the closure is a difference between the runs. \
             (evidence: variant event #{blocked}, baseline event #{done2})."
        )
    );
    assert!(
        lines[1].starts_with("(a) rover-1 missed inspection stop-3:")
            && lines[1].contains("tick 144")
    );

    let cap = captured_seq(&storm, "drone-1.obs-0012");
    let queued = queued_seq(&storm, "drone-1.obs-0012");
    let del = delivered_seq(&storm, "drone-1.obs-0012");
    let down = event_seq(&storm, 60, "service.unavailable", "service:telemetry");
    assert_eq!(
        lines[2],
        format!(
            "(b) drone-1 captured drone-1.obs-0012 at tick 60 at (580.0, 100.0, 50.0) m while the service was \
             unavailable (since tick 60); it was held on board and delivered at tick 80 (evidence: events #{cap} \
             observation.captured, #{queued} observation.queued, #{del} observation.delivered, #{down} \
             service.unavailable)."
        )
    );
    let up = event_seq(&storm, 80, "service.restored", "service:telemetry");
    assert_eq!(
        lines[8],
        format!(
            "(c) drone-1.obs-0012 reached the dashboard at tick 80, when the service was restored at tick 80 \
             (evidence: events #{del} observation.delivered, #{up} service.restored)."
        )
    );
    assert!(
        lines.iter().all(|l| l.ends_with(").") && l.contains('#')),
        "{lines:#?}"
    );
}

#[test]
fn nothing_is_claimed_when_nothing_was_recorded() {
    // The control pair: nothing missed; the outage still gives (b) and (c).
    let (baseline, _) = pair();
    let again = combined_record(&[], None);
    let lines = demo_answers(&Comparison::new(&baseline, &again)).text_lines();
    assert!(
        lines[0].starts_with("(a) No inspection that the baseline completed was missed"),
        "{lines:#?}"
    );
    assert_eq!(lines.iter().filter(|l| l.starts_with("(b)")).count(), 6);

    // No outage at all: (b) says so and there is no (c).
    let rover_only = rover_record(&["seg-b"], Some("after-storm"));
    let c = Comparison::new(&rover_record(&[], None), &rover_only);
    let lines = demo_answers(&c).text_lines();
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(
        lines[2].starts_with("(b) No observation was captured while the service was unavailable")
    );
}

#[test]
fn a_lost_or_undelivered_observation_is_reported_as_such() {
    // Outage [10, 40) past the end of a 25-tick F1-like run, buffer limit 2:
    // captures at 10 and 15 stay on board, 20 and 25 are lost. Nothing reaches the dashboard.
    use gor_profiles::ProfileRegistry;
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
    let c = Comparison::new(&r, &r);
    let outcomes: Vec<(u64, &str)> = c
        .disconnected
        .iter()
        .map(|d| {
            (
                d.capture_tick,
                match d.outcome {
                    ObservationOutcome::Delivered { .. } => "delivered",
                    ObservationOutcome::Overflow { .. } => "overflow",
                    ObservationOutcome::Undelivered => "undelivered",
                },
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        vec![
            (10, "undelivered"),
            (15, "undelivered"),
            (20, "overflow"),
            (25, "overflow")
        ]
    );
    assert_eq!(c.service_windows[0].restored_tick, None);
    let answers = demo_answers(&c);
    assert!(
        answers
            .reached_dashboard
            .iter()
            .all(|a| a.delivery_tick.is_none() && a.restoration_tick.is_none())
    );
    let lines = answers.text_lines();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("(b)") && l.contains("lost: the on-board buffer was full"))
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("(b)") && l.contains("still on board when the run ended"))
    );
    assert!(
        lines.iter().any(|l| l.starts_with("(c)")
            && l.contains("the service was not restored before the run ended"))
    );
}

#[test]
fn the_answers_are_deterministic() {
    let (baseline, storm) = pair();
    let (a, b) = (
        demo_answers(&Comparison::new(&baseline, &storm)),
        demo_answers(&Comparison::new(&baseline, &storm)),
    );
    assert_eq!(a, b);
    assert_eq!(a.to_json(), b.to_json());
    assert_eq!(a.text_lines(), b.text_lines());
    let back: gor_analysis::DemoAnswers = serde_json::from_str(&a.to_json()).unwrap();
    assert_eq!(back, a);
}
