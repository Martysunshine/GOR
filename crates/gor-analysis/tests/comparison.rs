//! Paired comparison: the control pair, "Baseline" against "After storm", and
//! pairs that are unmatched, truncated or missing a cause.

mod common;

use common::*;
use gor_analysis::{Cause, Comparison, DeltaMetric, InputKind, MetricDelta};
use gor_core::snapshot::MotionKind;
use gor_profiles::{OutageBehaviour, ProfileRegistry};
use gor_sim::{RunRecord, Weather};
use std::collections::BTreeSet;

fn changed(c: &Comparison) -> BTreeSet<&str> {
    c.inputs
        .iter()
        .filter(|d| d.kind == InputKind::Changed)
        .map(|d| d.field.as_str())
        .collect()
}

fn delta<'a>(c: &'a Comparison, vehicle: Option<&str>, metric: DeltaMetric) -> &'a MetricDelta {
    c.deltas
        .iter()
        .find(|d| d.metric == metric && d.vehicle.as_ref().map(|v| v.as_str()) == vehicle)
        .unwrap_or_else(|| panic!("no delta {metric:?} for {vehicle:?}"))
}

// ---------------------------------------------------------------------------
// The control pair
// ---------------------------------------------------------------------------

#[test]
fn comparing_a_record_with_itself_gives_all_deltas_zero() {
    for record in [
        f1_record(),
        rover_record(&["seg-b"], Some("after-storm")),
        combined_record(&["seg-b"], Some("after-storm")),
    ] {
        let c = Comparison::new(&record, &record);
        assert!(c.deltas.len() >= 10);
        assert!(
            c.deltas
                .iter()
                .all(|d| d.delta == 0 && d.baseline == d.variant),
            "{:?}",
            c.deltas
        );
        assert!(c.all_deltas_zero());
        assert!(
            c.inputs.iter().all(|d| d.kind == InputKind::Locked),
            "{:?}",
            c.inputs
        );
        assert!(c.is_matched() && c.is_comparable());
        assert!(c.events_identical);
        assert!(c.missed_stops.is_empty() && c.gained_stops.is_empty() && c.causes.is_empty());
        assert_eq!(c.baseline, c.variant);
    }
}

#[test]
fn two_separate_runs_of_the_same_revision_are_a_control_pair_too() {
    let (a, b) = (combined_record(&[], None), combined_record(&[], None));
    let c = Comparison::new(&a, &b);
    assert!(c.all_deltas_zero() && c.is_matched() && c.events_identical);
    assert!(
        c.changed_inputs().next().is_none(),
        "nothing differs at all"
    );
    assert!(
        c.summary_lines()
            .iter()
            .any(|l| l == "Metrics: every delta is zero.")
    );
}

// ---------------------------------------------------------------------------
// Baseline against After storm
// ---------------------------------------------------------------------------

#[test]
fn after_storm_traces_the_missed_rover_stops_to_the_closure() {
    let baseline = rover_record(&[], None);
    let storm = rover_record(&["seg-b"], Some("after-storm"));
    let c = Comparison::new(&baseline, &storm);

    // Only the scenario edit differs; every other input is locked.
    assert_eq!(
        changed(&c),
        BTreeSet::from([
            "scenario.closed_segments.rover-1",
            "scenario.revision_id",
            "scenario.world_hash"
        ])
    );
    let rev = c
        .inputs
        .iter()
        .find(|d| d.field == "scenario.revision_id")
        .unwrap();
    assert_eq!(
        (rev.baseline.as_str(), rev.variant.as_str()),
        ("(baseline, no revision)", "after-storm")
    );
    let closed = c
        .inputs
        .iter()
        .find(|d| d.field == "scenario.closed_segments.rover-1")
        .unwrap();
    assert_eq!(
        (closed.baseline.as_str(), closed.variant.as_str()),
        ("(none)", "seg-b")
    );
    assert!(c.is_matched(), "a scenario edit is the intended difference");
    assert!(c.unlocked_changes().next().is_none());
    assert!(c.is_comparable());
    assert!(!c.events_identical);

    // From the F3 hand derivation: the baseline completes stop-1 at 37, stop-2
    // at 81 and stop-3 at 144; After storm blocks at tick 54 on seg-b.
    let blocked = event_seq(&storm, 54, "vehicle.blocked", "rover-1");
    let closure = Cause::Closure {
        segment_id: seg("seg-b"),
        first_blocked_tick: 54,
        event_seq: blocked,
    };
    assert_eq!(
        c.causes,
        vec![closure.clone()],
        "exactly one cause, claimed once"
    );
    assert_eq!(c.recorded_causes().count(), 1);
    let missed: Vec<(&str, &str, u64, u64, &Cause, bool)> = c
        .missed_stops
        .iter()
        .map(|m| {
            (
                m.vehicle_id.as_str(),
                m.stop_id.as_str(),
                m.baseline_completed_tick,
                m.baseline_completed_seq,
                &m.cause,
                m.cause_absent_in_baseline,
            )
        })
        .collect();
    assert_eq!(
        missed,
        vec![
            (
                "rover-1",
                "stop-2",
                81,
                event_seq(&baseline, 81, "inspection.completed", "rover-1"),
                &closure,
                true
            ),
            (
                "rover-1",
                "stop-3",
                144,
                event_seq(&baseline, 144, "inspection.completed", "rover-1"),
                &closure,
                true
            ),
        ]
    );
    assert!(c.gained_stops.is_empty());
    // The baseline has no such block: the closure is a difference between the runs.
    assert!(
        baseline
            .events
            .iter()
            .all(|e| e.kind.key() != "vehicle.blocked")
    );

    // Deltas: 3 of 3 stops against 1 of 3; energy 63 620 J against 27 660 J
    // (F3: 178 / 54 moving intervals at 350 W, 22 / 146 idle at 60 W);
    // observations (every 10 ticks, also while blocked) are unchanged.
    let run = |m| delta(&c, None, m);
    assert_eq!(
        (
            run(DeltaMetric::InspectionsCompleted).baseline,
            run(DeltaMetric::InspectionsCompleted).variant
        ),
        (3, 1)
    );
    assert_eq!(run(DeltaMetric::InspectionsCompleted).delta, -2);
    assert_eq!(run(DeltaMetric::InspectionsAssigned).delta, 0);
    assert_eq!(
        run(DeltaMetric::EnergyUsedUj).baseline,
        (178 * 350 + 22 * 60) * 1_000_000
    );
    assert_eq!(
        run(DeltaMetric::EnergyUsedUj).variant,
        (54 * 350 + 146 * 60) * 1_000_000
    );
    assert_eq!(run(DeltaMetric::EnergyUsedUj).delta, -35_960_000_000);
    assert_eq!(run(DeltaMetric::ObservationsCaptured).delta, 0);
    assert_eq!(run(DeltaMetric::UnavailableTicks).delta, 0);
    assert_eq!(
        delta(&c, Some("rover-1"), DeltaMetric::InspectionsCompleted).delta,
        -2
    );
    assert!(!c.all_deltas_zero());
    assert!(
        c.deltas.iter().position(|d| d.vehicle.is_some()).unwrap() > 0,
        "run-wide rows come first"
    );

    let lines = c.summary_lines();
    assert!(
        lines.iter().any(|l| l.starts_with("Inputs: matched")),
        "{lines:#?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("rover-1 missed stop-2")
            && l.contains("seg-b")
            && l.contains("tick 54")),
        "{lines:#?}"
    );
}

#[test]
fn the_reverse_comparison_gains_the_stops_and_claims_no_cause() {
    let baseline = rover_record(&[], None);
    let storm = rover_record(&["seg-b"], Some("after-storm"));
    let c = Comparison::new(&storm, &baseline);
    assert!(c.missed_stops.is_empty() && c.causes.is_empty());
    let gained: Vec<(&str, u64)> = c
        .gained_stops
        .iter()
        .map(|g| (g.stop_id.as_str(), g.variant_completed_tick))
        .collect();
    assert_eq!(gained, vec![("stop-2", 81), ("stop-3", 144)]);
    assert_eq!(delta(&c, None, DeltaMetric::InspectionsCompleted).delta, 2);
}

// ---------------------------------------------------------------------------
// Unmatched pairs
// ---------------------------------------------------------------------------

#[test]
fn a_mismatched_pair_lists_every_difference_and_still_returns_deltas() {
    let baseline = rover_record(&[], None);
    // Same world, but another seed, rain, and a different profile (copy of the rover).
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let alt = rover().duplicate(
        gor_core::ids::ProfileId::new("rover-alt").unwrap(),
        "Rover alternative",
    );
    let r = assign(
        &mut registry,
        &alt,
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    let mut p = plan(&w, 200, vec![r], vec![]);
    p.seed = 7;
    p.weather = Weather::Rain;
    let variant = record_of(&w, &registry, &p);

    let c = Comparison::new(&baseline, &variant);
    assert_eq!(
        changed(&c),
        BTreeSet::from([
            "run.seed",
            "run.weather",
            "vehicle.rover-1.profile_id",
            "vehicle.rover-1.profile_hash"
        ])
    );
    assert!(!c.is_matched());
    assert_eq!(c.unlocked_changes().count(), 4);
    let seed = c.inputs.iter().find(|d| d.field == "run.seed").unwrap();
    assert_eq!(
        (seed.baseline.as_str(), seed.variant.as_str(), seed.kind),
        ("42", "7", InputKind::Changed)
    );
    let weather = c.inputs.iter().find(|d| d.field == "run.weather").unwrap();
    assert_eq!(
        (weather.baseline.as_str(), weather.variant.as_str()),
        ("clear", "rain")
    );
    let locked: BTreeSet<&str> = c
        .inputs
        .iter()
        .filter(|d| d.kind == InputKind::Locked)
        .map(|d| d.field.as_str())
        .collect();
    for field in [
        "run.tick_ms",
        "run.duration_ticks",
        "model.version",
        "scenario.base_hash",
        "scenario.exercise_id",
        "vehicle.rover-1.task",
        "vehicle.rover-1.depart_tick",
    ] {
        assert!(
            locked.contains(field),
            "{field} should be locked: {:?}",
            c.inputs
        );
    }
    // Still a full side-by-side.
    assert!(!c.deltas.is_empty());
    assert_eq!(c.baseline.facts.seed, 42);
    assert_eq!(c.variant.facts.seed, 7);
    assert!(
        c.summary_lines()
            .iter()
            .any(|l| l.starts_with("Inputs: NOT matched; 4 common input(s) differ"))
    );
}

#[test]
fn a_changed_schedule_task_and_vehicle_set_are_all_listed() {
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let one = assign(
        &mut registry,
        &rover(),
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    let base = record_of(
        &w,
        &registry,
        &plan(&w, 100, vec![one.clone()], vec![outage("outage-1", 10, 20)]),
    );

    let mut registry = ProfileRegistry::new();
    let one_stop = assign(
        &mut registry,
        &rover(),
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1"]),
    );
    let drone = assign(
        &mut registry,
        &camera(),
        "drone-1",
        Some(0),
        air_task("line", 1),
    );
    let var = record_of(
        &w,
        &registry,
        &plan(
            &w,
            100,
            vec![one_stop, drone],
            vec![outage("outage-1", 10, 30), outage("outage-2", 50, 60)],
        ),
    );
    let c = Comparison::new(&base, &var);
    assert!(!c.is_matched());
    let got = changed(&c);
    for field in [
        "schedule.outage-1",
        "schedule.outage-2",
        "vehicle.rover-1.task",
        "vehicle.drone-1.profile_id",
        "vehicle.drone-1.profile_hash",
        "vehicle.drone-1.depart_tick",
        "vehicle.drone-1.task",
    ] {
        assert!(got.contains(field), "{field} missing from {got:?}");
    }
    let out2 = c
        .inputs
        .iter()
        .find(|d| d.field == "schedule.outage-2")
        .unwrap();
    assert_eq!(
        (out2.baseline.as_str(), out2.variant.as_str()),
        ("(absent)", "telemetry_outage [50, 60)")
    );
    assert_eq!(c.only_in_variant, vec![vid("drone-1")]);
    assert!(c.only_in_baseline.is_empty());
    // stop-2 and stop-3 are no longer assigned: the miss is an input change, not an event.
    assert!(
        c.missed_stops
            .iter()
            .all(|m| m.cause == Cause::NotAssignedInVariant && !m.cause_absent_in_baseline),
        "{:?}",
        c.missed_stops
    );
    assert_eq!(
        c.missed_stops.len(),
        1,
        "only stop-2: the baseline completes stop-1 and stop-2 within 100 ticks"
    );
    assert_eq!(c.causes, vec![Cause::NotAssignedInVariant]);
}

// ---------------------------------------------------------------------------
// No cause is claimed without a matching reason event
// ---------------------------------------------------------------------------

fn rover_plan_run(closed: &[&str], truncate_at: Option<u64>) -> RunRecord {
    let w = world(closed, None);
    let mut registry = ProfileRegistry::new();
    let r = assign(
        &mut registry,
        &rover(),
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    let p = plan(&w, 200, vec![r], vec![]);
    match truncate_at {
        Some(t) => truncated_record_of(&w, &registry, &p, t),
        None => record_of(&w, &registry, &p),
    }
}

#[test]
fn an_early_stop_misses_stops_without_a_recorded_cause_and_is_not_comparable() {
    let baseline = rover_plan_run(&[], None);
    // Stopped at tick 60: stop-1 done at 37, stop-2 (81) and stop-3 (144) not reached.
    let variant = rover_plan_run(&[], Some(60));
    let c = Comparison::new(&baseline, &variant);
    let missed: Vec<(&str, &Cause)> = c
        .missed_stops
        .iter()
        .map(|m| (m.stop_id.as_str(), &m.cause))
        .collect();
    assert_eq!(
        missed,
        vec![
            ("stop-2", &Cause::NoRecordedCause),
            ("stop-3", &Cause::NoRecordedCause)
        ]
    );
    assert!(c.missed_stops.iter().all(|m| !m.cause_absent_in_baseline));
    assert_eq!(c.causes, vec![Cause::NoRecordedCause]);
    assert_eq!(c.recorded_causes().count(), 0);
    // Reported as not comparable, with the reason, and the values are still there.
    assert!(!c.is_comparable());
    assert_eq!(c.comparability.reasons.len(), 1);
    assert!(
        c.comparability.reasons[0].starts_with(
            "the variant run was stopped early at tick 60 of 200 (run.finished, reason truncated"
        ),
        "{}",
        c.comparability.reasons[0]
    );
    assert!(
        c.is_matched(),
        "the inputs are identical; only the run was cut short"
    );
    assert_eq!(delta(&c, None, DeltaMetric::InspectionsCompleted).delta, -2);
    assert!(c.summary_lines().iter().any(|l| l == "Not comparable:"));

    // Both truncated: two reasons.
    let both = Comparison::new(&variant, &variant);
    assert_eq!(both.comparability.reasons.len(), 2);
    assert!(both.all_deltas_zero());
}

#[test]
fn a_run_without_run_finished_is_not_comparable() {
    let full = rover_plan_run(&[], None);
    // A record cut before run.finished: drop the last event and the last states.
    let mut cut = full.clone();
    cut.states.truncate(100);
    cut.events.retain(|e| e.tick < 100);
    cut.observations.retain(|o| o.capture_tick < 100);
    for o in &mut cut.observations {
        if matches!(o.fate, gor_sim::ObservationFate::Delivered { delivery_tick } if delivery_tick >= 100)
        {
            o.fate = gor_sim::ObservationFate::OnBoard;
        }
    }
    let c = Comparison::new(&full, &cut);
    assert!(!c.is_comparable());
    assert!(
        c.comparability.reasons[0].starts_with(
            "the variant run has no run.finished event (last recorded tick 99 of 200)"
        ),
        "{:?}",
        c.comparability
    );
}

#[test]
fn an_exhausted_battery_is_the_recorded_cause() {
    let baseline = rover_plan_run(&[], None);
    // Same plan, but a battery for exactly three intervals (50 mWh = 180 000 000 uJ at
    // 60 W): exhausted at tick 3, long before stop-1 (tick 34).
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
    let r = assign(
        &mut registry,
        &tiny,
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    let variant = record_of(&w, &registry, &plan(&w, 200, vec![r], vec![]));
    let exhausted = event_seq(&variant, 3, "energy.exhausted", "rover-1");

    let c = Comparison::new(&baseline, &variant);
    assert_eq!(c.missed_stops.len(), 3, "stop-1, stop-2 and stop-3");
    let cause = Cause::BatteryExhausted {
        tick: 3,
        event_seq: exhausted,
    };
    assert!(
        c.missed_stops
            .iter()
            .all(|m| m.cause == cause && m.cause_absent_in_baseline)
    );
    assert_eq!(c.causes, vec![cause]);
    assert!(
        !c.is_matched(),
        "a different profile is a changed common input"
    );
}

#[test]
fn a_pause_still_in_effect_at_the_end_is_the_recorded_cause() {
    let baseline = rover_plan_run(&[], None);
    // A rover that pauses on an outage, with [30, 300) running past the end of the run.
    let mut pausing = rover().duplicate(
        gor_core::ids::ProfileId::new("rover-pausing").unwrap(),
        "Pausing rover",
    );
    pausing.on_service_outage = OutageBehaviour::PauseUntilRestored;
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let r = assign(
        &mut registry,
        &pausing,
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    let variant = record_of(
        &w,
        &registry,
        &plan(&w, 200, vec![r], vec![outage("outage-1", 30, 300)]),
    );
    // The rover is moving at tick 30 (stop-1 is reached at 34), so it pauses at tick 30.
    let paused = event_seq(&variant, 30, "vehicle.paused", "rover-1");
    let c = Comparison::new(&baseline, &variant);
    assert_eq!(c.missed_stops.len(), 3);
    assert!(c.missed_stops.iter().all(|m| m.cause
        == Cause::OutagePause {
            since_tick: 30,
            event_seq: paused
        }));
    assert_eq!(
        c.variant.unavailable_ticks, 170,
        "[30, 300) clipped to the run end at 200"
    );
}

#[test]
fn a_pause_that_was_resumed_is_not_claimed_as_the_cause() {
    // An outage [30, 40) pauses and resumes the rover; a run that stops at tick 60
    // is short of stop-2 but the log names no terminal reason.
    let baseline = rover_plan_run(&[], None);
    let mut pausing = rover().duplicate(
        gor_core::ids::ProfileId::new("rover-pausing").unwrap(),
        "Pausing rover",
    );
    pausing.on_service_outage = OutageBehaviour::PauseUntilRestored;
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let r = assign(
        &mut registry,
        &pausing,
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    let variant = truncated_record_of(
        &w,
        &registry,
        &plan(&w, 200, vec![r], vec![outage("outage-1", 30, 40)]),
        60,
    );
    assert!(
        variant
            .events
            .iter()
            .any(|e| e.kind.key() == "vehicle.resumed")
    );
    let c = Comparison::new(&baseline, &variant);
    assert!(!c.missed_stops.is_empty());
    assert!(
        c.missed_stops
            .iter()
            .all(|m| m.cause == Cause::NoRecordedCause),
        "{:?}",
        c.missed_stops
    );
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

#[test]
fn the_json_is_canonical_integer_only_and_deterministic() {
    let baseline = combined_record(&[], None);
    let storm = combined_record(&["seg-b"], Some("after-storm"));
    let (a, b) = (
        Comparison::new(&baseline, &storm),
        Comparison::new(&baseline, &storm),
    );
    assert_eq!(a.to_json(), b.to_json());
    assert_eq!(a.to_json().as_bytes(), b.to_json().as_bytes());
    assert_eq!(a.summary_lines(), b.summary_lines());
    let back: Comparison = serde_json::from_str(&a.to_json()).unwrap();
    assert_eq!(back, a);
    assert!(a.to_json().contains("\"kind\":\"closure\""));
    let again = Comparison::new(&storm, &baseline);
    assert_ne!(a.to_json(), again.to_json());
}

#[test]
fn a_comparison_of_empty_runs_does_not_panic() {
    let full = f1_record();
    let summary = gor_sim::RunSummary::compute(&full.manifest, &[], &[], &[]);
    let empty = RunRecord {
        manifest: full.manifest.clone(),
        events: vec![],
        observations: vec![],
        states: vec![],
        summary,
    };
    let c = Comparison::new(&empty, &empty);
    assert!(c.all_deltas_zero() && c.is_matched());
    assert!(!c.is_comparable());
    assert!(c.service_windows.is_empty() && c.disconnected.is_empty());
    let _ = c.to_json();
}
