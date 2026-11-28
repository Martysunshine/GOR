//! Run metrics and the metrics CSV. Every expected number is derived by hand
//! from `docs/TICK_SEMANTICS.md`, never copied from the engine's output.

mod common;

use common::*;
use gor_analysis::{Inspections, Interval, RunMetrics, metrics_csv};
use gor_core::snapshot::MotionKind;
use gor_profiles::{OutageBehaviour, ProfileRegistry};
use gor_sim::{RunRecord, RunSummary, Task};

const UJ_PER_J: i64 = 1_000_000;
const UJ_PER_WH: i64 = 3_600_000_000;

#[test]
fn f1_metrics_match_the_hand_derived_fixture() {
    let m = RunMetrics::from_record(&f1_record());
    let v = m.vehicle(&vid("eq-1")).unwrap();

    // Captured at 0, 5, 10, 15, 20, 25. Delivered at 0, 5 and 25 immediately;
    // obs-0002 and obs-0003 flushed at 25 (delayed); obs-0004 overflowed.
    let o = &v.observations;
    assert_eq!(
        (
            o.captured,
            o.delivered,
            o.immediate,
            o.delayed,
            o.undelivered,
            o.overflow
        ),
        (6, 5, 3, 2, 0, 1)
    );
    assert_eq!(
        m.observations, *o,
        "one vehicle: the run-wide counts are the vehicle's"
    );
    assert_eq!(o.captured, o.delivered + o.overflow + o.undelivered);
    assert_eq!(o.delivered, o.immediate + o.delayed);

    // Nothing is assigned to stationary equipment.
    assert_eq!(v.inspections, Inspections::NoneAssigned);
    assert_eq!(m.inspections, Inspections::NoneAssigned);
    assert_eq!(
        (v.inspections.completed(), v.inspections.assigned()),
        (0, 0)
    );
    assert_eq!(v.inspections.label(), "no assigned inspections");
    assert!(v.assigned_stops.is_empty() && v.unfinished_stops.is_empty());

    // Outage [10, 25) inside a run of 25 ticks: 15 ticks of 1000 ms.
    assert_eq!(m.unavailable_ticks, 15);
    assert_eq!(m.unavailable_ms, 15_000);
    assert_eq!(m.unavailable_seconds, "15.0");
    assert_eq!(
        m.outage_intervals,
        vec![Interval {
            start_tick: 10,
            end_tick: 25
        }]
    );

    // 25 intervals of idle draw at 60 W = 1500 J, from a 10 Wh battery.
    assert_eq!(v.energy_start_uj, 10 * UJ_PER_WH);
    assert_eq!(v.energy_used_uj, 25 * 60 * UJ_PER_J);
    assert_eq!(v.energy_end_uj, 10 * UJ_PER_WH - 1_500 * UJ_PER_J);
    assert_eq!(v.energy_start_uj - v.energy_end_uj, v.energy_used_uj);
    // 1500 J / 3600 = 0.416666.. Wh, rounded to the nearest micro-Wh.
    assert_eq!(
        (
            v.energy_start_wh.as_str(),
            v.energy_end_wh.as_str(),
            v.energy_used_wh.as_str()
        ),
        ("10.0", "9.583333", "0.416667")
    );
    assert_eq!(m.energy_used_wh, "0.416667");

    let f = &m.facts;
    assert_eq!(f.scenario_revision, None);
    assert_eq!(
        (f.tick_ms, f.seed, f.duration_ticks, f.final_tick),
        (1_000, 42, 25, 25)
    );
    assert_eq!(f.weather, "clear");
    assert_eq!(f.model_version, gor_core::MODEL_VERSION);
    assert_eq!((f.finished, f.truncated, f.comparable), (true, false, true));
    assert_eq!(f.event_count, 18);
    assert_eq!(f.profiles.len(), 1);
    assert_eq!(f.profiles[0].profile_id.as_str(), "test-equipment");
    assert_eq!(f.profiles[0].profile_hash, v.profile_hash);
    assert_eq!(f.profiles[0].profile_hash.len(), 64);
}

#[test]
fn metrics_agree_with_the_recorded_summary() {
    for record in [
        f1_record(),
        combined_record(&[], None),
        combined_record(&["seg-b"], Some("after-storm")),
    ] {
        let m = RunMetrics::from_record(&record);
        let s: &RunSummary = &record.summary;
        assert_eq!(m.unavailable_ticks, s.outage_ticks);
        assert_eq!(
            m.outage_intervals.iter().map(Interval::len).sum::<u64>(),
            s.outage_ticks
        );
        assert_eq!(m.facts.event_digest, s.event_digest);
        assert_eq!(m.facts.event_count, s.event_count);
        assert_eq!(m.facts.manifest_hash, s.manifest_hash);
        for sv in &s.vehicles {
            let v = m.vehicle(&sv.vehicle_id).unwrap();
            assert_eq!(v.energy_used_uj, sv.energy_used_uj);
            assert_eq!(v.observations.captured, sv.captured);
            assert_eq!(v.observations.delivered, sv.delivered);
            assert_eq!(v.observations.delayed, sv.delayed);
            assert_eq!(v.observations.overflow, sv.overflow);
            assert_eq!(v.observations.undelivered, sv.undelivered);
            assert_eq!(v.inspections.is_none_assigned(), sv.no_assigned_inspections);
            assert_eq!(v.completed_stops, sv.completed_stops);
            assert_eq!(v.first_exhausted_tick, sv.first_exhausted_tick);
            let o = &v.observations;
            assert_eq!(o.captured, o.delivered + o.overflow + o.undelivered);
            assert_eq!(o.delivered, o.immediate + o.delayed);
        }
    }
}

#[test]
fn the_combined_scenario_metrics_are_hand_derived() {
    let m = RunMetrics::from_record(&combined_record(&["seg-b"], Some("after-storm")));
    assert_eq!(m.facts.scenario_revision.as_deref(), Some("after-storm"));
    assert_eq!(
        m.vehicles
            .iter()
            .map(|v| v.vehicle_id.as_str())
            .collect::<Vec<_>>(),
        ["drone-1", "rover-1"]
    );
    let drone = m.vehicle(&vid("drone-1")).unwrap();
    let rover = m.vehicle(&vid("rover-1")).unwrap();

    // Drone: 800 m at 8 m/s is 100 moving intervals (160 W), then 100 idle (40 W).
    assert_eq!(drone.energy_start_uj, 120 * UJ_PER_WH);
    assert_eq!(drone.energy_used_uj, (100 * 160 + 100 * 40) * UJ_PER_J);
    // 20 000 J / 3600 = 5.5555.. Wh.
    assert_eq!(drone.energy_used_wh, "5.555556");
    assert_eq!(drone.energy_start_wh, "120.0");
    assert_eq!(drone.inspections, Inspections::NoneAssigned);

    // Rover on After storm: moving or inspecting ticks 1..=54 (350 W), idle after.
    assert_eq!(rover.energy_start_uj, 900 * UJ_PER_WH);
    assert_eq!(rover.energy_used_uj, (54 * 350 + 146 * 60) * UJ_PER_J);
    assert_eq!(rover.energy_used_wh, "7.683333");
    assert_eq!(
        rover.inspections,
        Inspections::Counts {
            completed: 1,
            assigned: 3
        }
    );
    assert_eq!(rover.inspections.label(), "1 of 3");
    assert_eq!(rover.completed_stops, vec![sid("stop-1")]);
    assert_eq!(rover.unfinished_stops, vec![sid("stop-2"), sid("stop-3")]);
    assert_eq!(
        rover
            .first_blocked
            .as_ref()
            .map(|b| (b.tick, b.segment_id.as_str())),
        Some((54, "seg-b"))
    );

    // Run-wide: sums, and unique stops across vehicles.
    assert_eq!(
        m.energy_used_uj,
        drone.energy_used_uj + rover.energy_used_uj
    );
    assert_eq!(m.energy_used_wh, "13.238889");
    assert_eq!(
        m.inspections,
        Inspections::Counts {
            completed: 1,
            assigned: 3
        }
    );

    // Outage [60, 80): drone captures at 60, 65, 70, 75 and the rover at 60 and
    // 70 are queued and flushed at 80 (delayed 4 + 2). Drone: 41 captures
    // (0, 5, ... 200); rover: 21 (0, 10, ... 200). Nothing overflows or stays on board.
    assert_eq!(
        (drone.observations.captured, drone.observations.delayed),
        (41, 4)
    );
    assert_eq!(
        (rover.observations.captured, rover.observations.delayed),
        (21, 2)
    );
    let o = &m.observations;
    assert_eq!(
        (
            o.captured,
            o.delivered,
            o.immediate,
            o.delayed,
            o.undelivered,
            o.overflow
        ),
        (62, 62, 56, 6, 0, 0)
    );
    assert_eq!(
        (m.unavailable_ticks, m.unavailable_seconds.as_str()),
        (20, "20.0")
    );
}

#[test]
fn unavailable_time_is_the_union_of_outages_clipped_to_the_run() {
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let eq = assign(
        &mut registry,
        &equipment(5, 2),
        "eq-1",
        None,
        Task::Stationary,
    );
    // [5, 15) and [10, 20) overlap; [22, 100) runs past the end of a 25-tick run.
    let mut p = plan(
        &w,
        25,
        vec![eq],
        vec![
            outage("a", 5, 15),
            outage("b", 10, 20),
            outage("c", 22, 100),
        ],
    );
    p.tick_ms = 250;
    let m = RunMetrics::from_record(&record_of(&w, &registry, &p));
    // Union [5, 20) + [22, 25) = 15 + 3 ticks of 250 ms = 4500 ms.
    assert_eq!(
        m.outage_intervals,
        vec![
            Interval {
                start_tick: 5,
                end_tick: 20
            },
            Interval {
                start_tick: 22,
                end_tick: 25
            }
        ]
    );
    assert_eq!(
        (
            m.unavailable_ticks,
            m.unavailable_ms,
            m.unavailable_seconds.as_str()
        ),
        (18, 4_500, "4.5")
    );

    // Back to back: no gap and no double count; the end is clipped to the run.
    let eq = assign(
        &mut registry,
        &equipment(5, 2),
        "eq-1",
        None,
        Task::Stationary,
    );
    let p = plan(
        &w,
        25,
        vec![eq],
        vec![outage("a", 10, 20), outage("b", 20, 30)],
    );
    let m = RunMetrics::from_record(&record_of(&w, &registry, &p));
    assert_eq!(
        m.outage_intervals,
        vec![Interval {
            start_tick: 10,
            end_tick: 25
        }]
    );
    assert_eq!(m.unavailable_ticks, 15);

    // An outage entirely after the run, and no outage at all: zero, not an error.
    let eq = assign(
        &mut registry,
        &equipment(5, 2),
        "eq-1",
        None,
        Task::Stationary,
    );
    let late = RunMetrics::from_record(&record_of(
        &w,
        &registry,
        &plan(&w, 25, vec![eq.clone()], vec![outage("a", 30, 40)]),
    ));
    assert_eq!(
        (late.unavailable_ticks, late.outage_intervals.len()),
        (0, 0)
    );
    let none = RunMetrics::from_record(&record_of(&w, &registry, &plan(&w, 25, vec![eq], vec![])));
    assert_eq!(
        (none.unavailable_ticks, none.unavailable_seconds.as_str()),
        (0, "0.0")
    );
}

#[test]
fn a_buffer_limit_of_zero_overflows_every_outage_capture() {
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let eq = assign(
        &mut registry,
        &equipment(5, 0),
        "eq-1",
        None,
        Task::Stationary,
    );
    let m = RunMetrics::from_record(&record_of(
        &w,
        &registry,
        &plan(&w, 25, vec![eq], vec![outage("o", 10, 25)]),
    ));
    let o = &m.observations;
    // Captures at 0, 5 (delivered), 10, 15, 20 (nothing fits on board: lost), 25 (delivered).
    assert_eq!(
        (
            o.captured,
            o.delivered,
            o.immediate,
            o.delayed,
            o.undelivered,
            o.overflow
        ),
        (6, 3, 3, 0, 0, 3)
    );
}

#[test]
fn undelivered_observations_are_counted_apart_from_overflow() {
    // Outage [10, 40) beyond the 25-tick run: captures at 10 and 15 are queued
    // (limit 2), the one at 20 overflows, and the one at 25 overflows too.
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let eq = assign(
        &mut registry,
        &equipment(5, 2),
        "eq-1",
        None,
        Task::Stationary,
    );
    let m = RunMetrics::from_record(&record_of(
        &w,
        &registry,
        &plan(&w, 25, vec![eq], vec![outage("o", 10, 40)]),
    ));
    let o = &m.observations;
    assert_eq!(
        (
            o.captured,
            o.delivered,
            o.immediate,
            o.delayed,
            o.undelivered,
            o.overflow
        ),
        (6, 2, 2, 0, 2, 2)
    );
    assert_eq!(o.captured, o.delivered + o.overflow + o.undelivered);
    assert_eq!(m.unavailable_ticks, 15, "clipped to [0, 25)");
}

#[test]
fn an_exhausted_vehicle_reports_its_battery_use_and_tick() {
    // 50 mWh = 180 000 000 uJ; 60 W is 60 000 000 uJ per tick: exactly three
    // moving intervals, exhausted at tick 3. The tick-3 capture is skipped.
    let tiny = profile(
        "tiny",
        MotionKind::AerialWaypoints,
        8_000,
        50,
        60_000,
        20_000,
        OutageBehaviour::BufferObservations,
        3,
        5,
    );
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let d = assign(&mut registry, &tiny, "veh", Some(0), air_task("line", 1));
    let m = RunMetrics::from_record(&record_of(&w, &registry, &plan(&w, 10, vec![d], vec![])));
    let v = m.vehicle(&vid("veh")).unwrap();
    assert_eq!(v.first_exhausted_tick, Some(3));
    assert_eq!(
        (v.energy_start_uj, v.energy_end_uj, v.energy_used_uj),
        (180_000_000, 0, 180_000_000)
    );
    assert_eq!(
        (
            v.energy_start_wh.as_str(),
            v.energy_end_wh.as_str(),
            v.energy_used_wh.as_str()
        ),
        ("0.05", "0.0", "0.05")
    );
    assert_eq!(
        v.observations.captured, 1,
        "only the tick-0 capture: due again at 3, but exhausted"
    );
}

#[test]
fn a_truncated_run_is_flagged_and_clips_its_outage_at_the_last_tick() {
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let eq = assign(
        &mut registry,
        &equipment(5, 2),
        "eq-1",
        None,
        Task::Stationary,
    );
    let p = plan(&w, 25, vec![eq], vec![outage("o", 10, 25)]);
    let m = RunMetrics::from_record(&truncated_record_of(&w, &registry, &p, 12));
    assert_eq!(
        (m.facts.finished, m.facts.truncated, m.facts.comparable),
        (true, true, false)
    );
    assert_eq!((m.facts.final_tick, m.facts.duration_ticks), (12, 25));
    // [10, 25) clipped at the last tick 12 is 2 ticks (TICK_SEMANTICS 9.9).
    assert_eq!(m.unavailable_ticks, 2);
    assert_eq!(
        m.outage_intervals,
        vec![Interval {
            start_tick: 10,
            end_tick: 12
        }]
    );
}

#[test]
fn an_empty_record_gives_zero_metrics_without_panicking() {
    let full = f1_record();
    let summary = RunSummary::compute(&full.manifest, &[], &[], &[]);
    let empty = RunRecord {
        manifest: full.manifest.clone(),
        events: vec![],
        observations: vec![],
        states: vec![],
        summary,
    };
    let m = RunMetrics::from_record(&empty);
    assert_eq!((m.facts.event_count, m.facts.final_tick), (0, 0));
    assert_eq!((m.facts.finished, m.facts.comparable), (false, false));
    assert_eq!((m.unavailable_ticks, m.energy_used_uj), (0, 0));
    assert_eq!(m.observations, gor_analysis::ObservationCounts::default());
    assert_eq!(m.inspections, Inspections::NoneAssigned);
    assert_eq!(m.vehicles.len(), 1);
    assert!(metrics_csv(&m).starts_with("scope,vehicle_id,"));
}

#[test]
fn two_computations_give_byte_identical_json_and_csv() {
    let record = combined_record(&["seg-b"], Some("after-storm"));
    let (a, b) = (
        RunMetrics::from_record(&record),
        RunMetrics::from_record(&record),
    );
    assert_eq!(a, b);
    assert_eq!(a.to_json(), b.to_json());
    assert_eq!(metrics_csv(&a), metrics_csv(&b));
    assert!(
        a.to_json()
            .contains("\"inspections\":{\"state\":\"none_assigned\"}"),
        "{}",
        a.to_json()
    );
    let back: RunMetrics = serde_json::from_str(&a.to_json()).unwrap();
    assert_eq!(back, a);
}

#[test]
fn the_csv_golden_string() {
    let record = f1_record();
    let m = RunMetrics::from_record(&record);
    let hash = &record.manifest.plan.vehicles[0].profile_hash;
    // Run row first, then vehicles by ID. Hand-written from section 7 (F1):
    // 6 captured, 5 delivered (3 immediate, 2 delayed), 1 overflow, 15 outage
    // ticks, 25 x 60 J = 1500 J = 0.416667 Wh of a 10 Wh battery.
    let expected = format!(
        "scope,vehicle_id,profile_id,profile_hash,inspections_status,inspections_completed,inspections_assigned,\
         energy_start_wh,energy_end_wh,energy_used_wh,unavailable_ticks,unavailable_seconds,observations_captured,\
         observations_delivered,observations_immediate,observations_delayed,observations_undelivered,\
         observations_overflow,first_blocked_tick,first_blocked_segment,first_exhausted_tick\n\
         run,,,,none_assigned,0,0,10.0,9.583333,0.416667,15,15.0,6,5,3,2,0,1,,,\n\
         vehicle,eq-1,test-equipment,{hash},none_assigned,0,0,10.0,9.583333,0.416667,,,6,5,3,2,0,1,,,\n"
    );
    assert_eq!(metrics_csv(&m), expected);
}

#[test]
fn the_csv_orders_vehicles_by_id_and_reports_blocks_and_ratios() {
    let record = combined_record(&["seg-b"], Some("after-storm"));
    let csv = metrics_csv(&RunMetrics::from_record(&record));
    assert!(!csv.contains('\r') && csv.ends_with('\n'));
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 4, "header, run, drone-1, rover-1");
    assert!(lines[1].starts_with("run,,,,assigned,1,3,"), "{}", lines[1]);
    assert!(
        lines[2].starts_with("vehicle,drone-1,ridge-camera-v1,"),
        "{}",
        lines[2]
    );
    assert!(
        lines[3].starts_with("vehicle,rover-1,valley-rover-v1,"),
        "{}",
        lines[3]
    );
    // Rover: 1 of 3 stops, energy 7.683333 Wh, blocked at tick 54 on seg-b, never exhausted.
    assert!(
        lines[3].contains(",assigned,1,3,900.0,892.316667,7.683333,,,21,21,"),
        "{}",
        lines[3]
    );
    assert!(lines[3].ends_with(",54,seg-b,"), "{}", lines[3]);
    // Drone: no assignments.
    assert!(
        lines[2].contains(",none_assigned,0,0,120.0,114.444444,5.555556,,,41,41,37,4,0,0,,,"),
        "{}",
        lines[2]
    );
    let columns = lines[0].split(',').count();
    assert!(
        lines.iter().all(|l| l.split(',').count() == columns),
        "every row has {columns} cells"
    );
    assert_eq!(columns, gor_analysis::CSV_COLUMNS.len());
    assert!(!csv.contains("NaN") && !csv.contains("inf"));
}
