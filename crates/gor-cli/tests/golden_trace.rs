//! The golden event trace of the Stage 3 demonstration pair (Baseline and
//! After storm), `fixtures/golden/stage3/`.
//!
//! The expected numbers below were **derived by hand** from
//! `docs/TICK_SEMANTICS.md` and the profile and pack values, not copied from
//! the engine's output. The arithmetic is written out next to each number; the
//! test then compares the committed fixture, and a fresh engine run, with it.
//!
//! ## Inputs
//!
//! * `valley-rover-v1`: 6 m/s = 6,000,000 um per 1 s tick; observation period 10, buffer 50.
//! * `ridge-camera-v1`: 8 m/s = 8,000,000 um per tick; period 5, buffer 20.
//! * Rover road task `ridge-road` 36.0 km -> 47.0 km, stops `mast-hill` (36.0 km,
//!   dwell 3), `valley-yard` (41.5 km, dwell 6), `ridge-pumping` (46.8 km, dwell 8).
//! * Drone: the closed hexagon `valley-yard-loop`, one lap; waypoint 0 is the
//!   `valley-yard` stop with dwell 3, the other five waypoints pass through.
//! * Telemetry outage [200, 420) (in effect at ticks 200..=419), duration 2,400 ticks.
//!
//! ## Rover on the Baseline (section 3 and 4 of the tick semantics)
//!
//! * Tick 0: departs (`vehicle.departed`), no motion.
//! * `mast-hill` is at distance 0 from the start: reached in the first moving
//!   interval, **tick 1** (`vehicle.arrived`, `inspection.started`). Dwell 3: the
//!   counter falls at ticks 2, 3, 4, so `inspection.completed` is at **tick 4**;
//!   the rover moves again from tick 4 + 1 = 5.
//! * To `valley-yard`: 41.5 - 36.0 = 5.5 km = 5,500 m. 5,500 / 6 = 916.67, so 917
//!   steps; step k happens at tick 4 + k, so it arrives at tick 4 + 917 = **921**,
//!   dwell 6, completes at **927**, moves again from 928.
//! * To `ridge-pumping`: 46.8 - 41.5 = 5.3 km = 5,300 m. 5,300 / 6 = 883.33, so 884
//!   steps; step k is at tick 927 + k, so it arrives at 927 + 884 = **1811**, dwell 8,
//!   completes at **1819**, moves again from 1820.
//! * To the end: 47.0 - 46.8 = 0.2 km = 200 m. 200 / 6 = 33.33, so 34 steps; step k
//!   is at tick 1819 + k, so `vehicle.finished` is at 1819 + 34 = **1853**.
//!
//! ## Rover on After storm
//!
//! Segment `seg-041` covers 41.000-42.000 km, so its entry is 41.0 - 36.0 = 5.0 km =
//! 5,000 m from the start. 5,000 / 6 = 833.33, so 834 steps from tick 5 (step k at tick
//! 4 + k): `vehicle.blocked` on `seg-041` at tick 4 + 834 = **838**. The rover stays
//! blocked; only `mast-hill` (tick 4) is completed.
//!
//! ## Drone (both variants; air paths ignore terrain edits and road closures)
//!
//! The six legs of the hexagon are the 3D distances between consecutive waypoints of
//! `world.json`: 563,136,252 + 566,765,026 + 575,977,618 + 597,718,528 + 562,909,935 +
//! 562,912,263 = 3,429,419,622 um (the test recomputes them from the file with its own
//! integer square root). 3,429,419,622 / 8,000,000 = 428.68, so 429 steps.
//! * Tick 1: arrives at waypoint 0 (stop `valley-yard`), dwell 3, completes at tick 4.
//! * Moves from tick 5; step k at tick 4 + k, so it is back at waypoint 0 at tick
//!   4 + 429 = **433** (the lap ends on the dwell point), dwell 3, completes at **436**.
//! * `vehicle.finished` in the first moving interval after that: tick **437**.
//!
//! ## Observations (section 6)
//!
//! A vehicle captures at every tick that is a multiple of its period, from tick 0 to
//! tick 2,400, including blocked or finished vehicles (clarification 6).
//! * Rover: 2,400 / 10 + 1 = 241 captures. In the outage: 200, 210, ..., 410 =
//!   (410 - 200) / 10 + 1 = 22 captures, all below the buffer of 50, so all queued;
//!   flushed at tick 420, so 22 delayed, 0 overflow, 241 delivered, 0 undelivered.
//! * Drone: 2,400 / 5 + 1 = 481 captures. In the outage: 200, 205, ..., 415 =
//!   (415 - 200) / 5 + 1 = 44. The buffer holds 20: 200..=295 (20) are queued and
//!   300..=415 (24) overflow. 20 delayed, 24 overflow, 481 - 24 = 457 delivered.
//! * Outage ticks: 420 - 200 = 220.
//!
//! ## Event totals
//!
//! * Baseline, run level: run.started 1, run.finished 1, service.unavailable 1,
//!   service.restored 1, vehicle.departed 2, which is 6.
//! * Baseline rover: arrived 3, inspection.started 3, inspection.completed 3,
//!   vehicle.finished 1, which is 10. Baseline drone: 2, 2, 2 and 1, which is 7.
//! * Observations: captured 241 + 481 = 722; queued 22 + 20 = 42; overflow 24;
//!   delivered 722 - 24 = 698 (656 immediate, 42 flushed). Together 722 + 42 + 24 +
//!   698 = 1,486.
//! * Baseline total: 6 + 10 + 7 + 1,486 = **1,509**.
//! * After storm: the rover has arrived 1, started 1, completed 1 and blocked 1, which
//!   is 4 instead of 10, so 6 + 4 + 7 + 1,486 = **1,503**.

mod common;

use common::*;
use gor_cli::AssetRoot;
use gor_cli::commands::golden::{
    AFTER_STORM_EVENTS_FILE, BASELINE_EVENTS_FILE, COUNTS_FILE, GoldenCounts, GoldenSet, compare_with_dir, compute,
};
use gor_core::event::{Event, EventKind, parse_jsonl};
use std::collections::BTreeMap;
use std::sync::OnceLock;

fn read(name: &str) -> Vec<u8> {
    let path = golden_dir().join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn events(name: &str) -> Vec<Event> {
    parse_jsonl(&read(name)).unwrap()
}

fn at(events: &[Event], kind: EventKind, entity: &str) -> Vec<u64> {
    events.iter().filter(|e| e.kind == kind && e.entity == entity).map(|e| e.tick).collect()
}

fn count(events: &[Event], kind: EventKind) -> u64 {
    events.iter().filter(|e| e.kind == kind).count() as u64
}

/// The engine run of both variants, once per test binary.
fn regenerated() -> &'static GoldenSet {
    static SET: OnceLock<GoldenSet> = OnceLock::new();
    SET.get_or_init(|| compute(&AssetRoot::at(assets_dir())).unwrap())
}

/// Integer square root rounded to nearest (ties up), written for this test.
fn isqrt_round(n: i128) -> i128 {
    let mut x = (n as f64).sqrt() as i128;
    while x * x > n {
        x -= 1;
    }
    while (x + 1) * (x + 1) <= n {
        x += 1;
    }
    if n - x * x > x { x + 1 } else { x }
}

#[test]
fn the_drone_path_length_is_what_the_arithmetic_above_uses() {
    let world: serde_json::Value = serde_json::from_slice(
        &std::fs::read(assets_dir().join("exercises").join("ridge-road").join("world.json")).unwrap(),
    )
    .unwrap();
    let path = &world["air_paths"][0];
    assert_eq!(path["id"], "valley-yard-loop");
    assert_eq!(path["closed"], true);
    let wps = path["waypoints"].as_array().unwrap();
    assert_eq!(wps.len(), 6);
    assert_eq!(wps[0]["stop_id"], "valley-yard");
    assert_eq!(wps[0]["dwell_ticks"], 3);
    assert!(wps[1..].iter().all(|w| w["dwell_ticks"] == 0 && w.get("stop_id").is_none()));
    let coord = |w: &serde_json::Value, k: &str| w["pos"][k].as_i64().unwrap() as i128;
    let legs: Vec<i128> = (0..6)
        .map(|i| {
            let (a, b) = (&wps[i], &wps[(i + 1) % 6]);
            let d = |k: &str| (coord(b, k) - coord(a, k)) * 1000; // mm -> um
            isqrt_round(d("x_mm").pow(2) + d("y_mm").pow(2) + d("z_mm").pow(2))
        })
        .collect();
    assert_eq!(legs, [563_136_252, 566_765_026, 575_977_618, 597_718_528, 562_909_935, 562_912_263]);
    let total: i128 = legs.iter().sum();
    assert_eq!(total, 3_429_419_622);
    // 429 steps of 8,000,000 um (the 428th leaves 7.4 m, the 429th covers it).
    assert_eq!((total + 7_999_999) / 8_000_000, 429);
}

#[test]
fn the_committed_fixture_holds_the_hand_derived_numbers() {
    let counts: GoldenCounts = serde_json::from_slice(&read(COUNTS_FILE)).unwrap();
    assert_eq!(counts.fixture, "stage3");
    assert_eq!((counts.tick_ms, counts.duration_ticks, counts.seed), (1000, 2400, 1));
    assert_eq!((counts.outage.start_tick, counts.outage.end_tick), (200, 420));
    assert_eq!(counts.runs.keys().map(String::as_str).collect::<Vec<_>>(), ["after-storm", "baseline"]);

    let baseline = events(BASELINE_EVENTS_FILE);
    let after = events(AFTER_STORM_EVENTS_FILE);

    // --- totals ---
    assert_eq!(baseline.len(), 1_509); // 6 + 10 + 7 + 1,486
    assert_eq!(after.len(), 1_503); // 6 + 4 + 7 + 1,486
    assert_eq!(counts.runs["baseline"].events_total, 1_509);
    assert_eq!(counts.runs["after-storm"].events_total, 1_503);
    for (variant, trace) in [("baseline", &baseline), ("after-storm", &after)] {
        let run = &counts.runs[variant];
        // Observation events are the same in both runs.
        assert_eq!(count(trace, EventKind::ObservationCaptured), 722, "{variant}"); // 241 + 481
        assert_eq!(count(trace, EventKind::ObservationQueued), 42, "{variant}"); // 22 + 20
        assert_eq!(count(trace, EventKind::ObservationOverflow), 24, "{variant}"); // 44 - 20
        assert_eq!(count(trace, EventKind::ObservationDelivered), 698, "{variant}"); // 722 - 24
        assert_eq!(count(trace, EventKind::RunStarted) + count(trace, EventKind::RunFinished), 2, "{variant}");
        assert_eq!(count(trace, EventKind::ServiceUnavailable), 1, "{variant}");
        assert_eq!(count(trace, EventKind::ServiceRestored), 1, "{variant}");
        assert_eq!(count(trace, EventKind::VehicleDeparted), 2, "{variant}");
        assert_eq!(run.outage_ticks, 220, "{variant}"); // 420 - 200
        // The per-kind table in counts.json is the table of the trace itself.
        let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
        for e in trace {
            *by_kind.entry(e.kind.key().to_string()).or_default() += 1;
        }
        assert_eq!(run.events_by_kind, by_kind, "{variant}");
        assert_eq!(run.events_by_kind.values().sum::<u64>(), run.events_total, "{variant}");
        // Digest: recomputed from the committed trace.
        assert_eq!(gor_core::event::digest_events(trace), run.event_digest, "{variant}");

        // --- observations per vehicle ---
        let drone = &run.vehicles["drone-1"];
        assert_eq!((drone.captured, drone.delivered, drone.delayed, drone.overflow, drone.undelivered), (481, 457, 20, 24, 0), "{variant}");
        let rover = &run.vehicles["rover-1"];
        assert_eq!((rover.captured, rover.delivered, rover.delayed, rover.overflow, rover.undelivered), (241, 241, 22, 0, 0), "{variant}");
        assert_eq!(drone.assigned_stops, ["valley-yard"]);
        assert_eq!(drone.completed_stops, ["valley-yard"]);
        assert_eq!(rover.assigned_stops, ["mast-hill", "ridge-pumping", "valley-yard"]);
        assert!(drone.first_blocked.is_none());

        // --- outage timing ---
        assert_eq!(at(trace, EventKind::ServiceUnavailable, "service:telemetry"), [200], "{variant}");
        assert_eq!(at(trace, EventKind::ServiceRestored, "service:telemetry"), [420], "{variant}");
        // Drone queued 200..=295 and overflowed 300..=415, every 5 ticks.
        let drone_queued = at(trace, EventKind::ObservationQueued, "drone-1");
        assert_eq!(drone_queued, (200..=295).step_by(5).collect::<Vec<u64>>(), "{variant}");
        let drone_overflow = at(trace, EventKind::ObservationOverflow, "drone-1");
        assert_eq!(drone_overflow, (300..=415).step_by(5).collect::<Vec<u64>>(), "{variant}");
        // Rover queued 200..=410 every 10 ticks, nothing overflowed.
        let rover_queued = at(trace, EventKind::ObservationQueued, "rover-1");
        assert_eq!(rover_queued, (200..=410).step_by(10).collect::<Vec<u64>>(), "{variant}");
        assert!(at(trace, EventKind::ObservationOverflow, "rover-1").is_empty(), "{variant}");
        // Flushed deliveries all happen at the restoration tick.
        let flushed: Vec<&Event> = trace
            .iter()
            .filter(|e| e.kind == EventKind::ObservationDelivered && e.delivery_tick != e.capture_tick)
            .collect();
        assert_eq!(flushed.len(), 42, "{variant}");
        assert!(flushed.iter().all(|e| e.tick == 420 && e.delivery_tick == Some(420)), "{variant}");

        // --- the drone's own timeline ---
        assert_eq!(at(trace, EventKind::VehicleArrived, "drone-1"), [1, 433], "{variant}");
        assert_eq!(at(trace, EventKind::InspectionCompleted, "drone-1"), [4, 436], "{variant}");
        assert_eq!(at(trace, EventKind::VehicleFinished, "drone-1"), [437], "{variant}");
    }

    // --- Baseline rover: three stops, then the end of the road ---
    let b = &counts.runs["baseline"];
    assert_eq!(at(&baseline, EventKind::VehicleArrived, "rover-1"), [1, 921, 1811]);
    assert_eq!(at(&baseline, EventKind::InspectionCompleted, "rover-1"), [4, 927, 1819]);
    assert_eq!(at(&baseline, EventKind::VehicleFinished, "rover-1"), [1853]);
    assert!(at(&baseline, EventKind::VehicleBlocked, "rover-1").is_empty());
    assert!(b.vehicles["rover-1"].first_blocked.is_none());
    assert_eq!(b.vehicles["rover-1"].completed_stops, ["mast-hill", "ridge-pumping", "valley-yard"]);
    assert_eq!(b.events_by_kind["vehicle.finished"], 2); // rover and drone
    assert_eq!(b.events_by_kind["inspection.completed"], 5); // 3 + 2
    assert_eq!(b.revision, None);

    // --- After storm rover: blocked at the entry of seg-041 at tick 838 ---
    let a = &counts.runs["after-storm"];
    assert_eq!(at(&after, EventKind::VehicleArrived, "rover-1"), [1]);
    assert_eq!(at(&after, EventKind::InspectionCompleted, "rover-1"), [4]);
    assert_eq!(at(&after, EventKind::VehicleBlocked, "rover-1"), [838]);
    assert!(at(&after, EventKind::VehicleFinished, "rover-1").is_empty());
    let blocked = after.iter().find(|e| e.kind == EventKind::VehicleBlocked).unwrap();
    assert_eq!(blocked.segment_id.as_ref().unwrap().as_str(), "seg-041");
    assert_eq!(a.vehicles["rover-1"].first_blocked.as_ref().map(|f| (f.tick, f.segment_id.as_str())), Some((838, "seg-041")));
    assert_eq!(a.vehicles["rover-1"].completed_stops, ["mast-hill"]);
    assert_eq!(a.events_by_kind["vehicle.blocked"], 1);
    assert_eq!(a.events_by_kind["vehicle.finished"], 1); // only the drone
    assert_eq!(a.events_by_kind["inspection.completed"], 3); // 1 + 2
    assert_eq!(a.revision.as_deref(), Some("after-storm"));

    // The two logs are identical up to tick 837 and part exactly where the closure matters:
    // the first event After storm has that the Baseline lacks is the rover being blocked.
    let first_diff = baseline.iter().zip(&after).position(|(x, y)| x != y).unwrap();
    assert_eq!((after[first_diff].tick, after[first_diff].kind), (838, EventKind::VehicleBlocked));
    assert!(baseline[first_diff].tick > 837, "{:?}", baseline[first_diff]);
}

#[test]
fn a_fresh_engine_run_reproduces_the_committed_fixture_byte_for_byte() {
    let set = regenerated();
    for name in [BASELINE_EVENTS_FILE, AFTER_STORM_EVENTS_FILE, COUNTS_FILE] {
        assert_eq!(set.files[name], read(name), "{name} differs from the committed fixture");
    }
    // The fixture files are plain LF text: no CR bytes anywhere.
    for name in [BASELINE_EVENTS_FILE, AFTER_STORM_EVENTS_FILE, COUNTS_FILE] {
        assert!(!read(name).contains(&b'\r'), "{name} has a carriage return");
        assert!(read(name).ends_with(b"\n"));
    }
    let attrs = std::fs::read_to_string(repo_root().join("fixtures").join("golden").join(".gitattributes")).unwrap();
    assert!(attrs.lines().any(|l| l.trim() == "* -text"), "{attrs}");
}

#[test]
fn golden_check_passes_on_the_committed_fixtures() {
    let home = temp_home();
    let out = gor(home.path(), &["golden", "check"]).ok();
    assert!(out.out.contains("golden check: OK (3 files, byte for byte)"), "{}", out.out);
    for name in [BASELINE_EVENTS_FILE, AFTER_STORM_EVENTS_FILE, COUNTS_FILE] {
        assert!(out.out.contains(&format!("golden  {name}  OK")), "{}", out.out);
    }
    // An explicit --dir works the same.
    let dir = golden_dir();
    gor(home.path(), &["golden", "check", "--dir", dir.to_str().unwrap()]).ok();
}

#[test]
fn changing_one_byte_of_a_fixture_makes_check_fail_naming_the_file() {
    let set = regenerated();
    for target in [BASELINE_EVENTS_FILE, AFTER_STORM_EVENTS_FILE, COUNTS_FILE] {
        let dir = temp_home();
        copy_dir(&golden_dir(), dir.path());
        let path = dir.path().join(target);
        let mut bytes = std::fs::read(&path).unwrap();
        let i = bytes.len() / 2;
        bytes[i] = if bytes[i] == b'7' { b'8' } else { b'7' };
        std::fs::write(&path, &bytes).unwrap();

        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = compare_with_dir(set, dir.path(), &mut out, &mut err);
        let (out, err) = (String::from_utf8_lossy(&out), String::from_utf8_lossy(&err));
        assert_eq!(code, 1, "{target}: {err}");
        assert!(err.contains(target), "the failure names {target}: {err}");
        assert!(err.contains("first difference at line") || err.contains("differs"), "{err}");
        assert!(err.contains("golden write"), "the remedy is stated: {err}");
        // The other two files still pass and are reported as OK.
        for other in [BASELINE_EVENTS_FILE, AFTER_STORM_EVENTS_FILE, COUNTS_FILE].into_iter().filter(|n| *n != target) {
            assert!(out.contains(&format!("golden  {other}  OK")), "{other} should be OK: {out}");
            assert!(!err.contains(&format!("{other}  DIFFERS")), "{err}");
        }
        assert!(err.contains("1 file(s) differ"), "{err}");
    }
}

#[test]
fn check_through_the_command_fails_the_same_way_and_a_missing_file_is_named() {
    let home = temp_home();
    let dir = temp_home();
    copy_dir(&golden_dir(), dir.path());
    let path = dir.path().join(BASELINE_EVENTS_FILE);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[100] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    std::fs::remove_file(dir.path().join(COUNTS_FILE)).unwrap();

    let out = gor(home.path(), &["golden", "check", "--dir", dir.path().to_str().unwrap()]).code(1);
    assert!(out.err.contains(BASELINE_EVENTS_FILE) && out.err.contains("DIFFERS"), "{}", out.err);
    assert!(out.err.contains(COUNTS_FILE) && out.err.contains("UNREADABLE"), "{}", out.err);
    assert!(out.out.contains(&format!("golden  {AFTER_STORM_EVENTS_FILE}  OK")), "{}", out.out);
    assert!(out.err.contains("2 file(s) differ"), "{}", out.err);

    let nowhere = dir.path().join("nowhere");
    let out = gor(home.path(), &["golden", "check", "--dir", nowhere.to_str().unwrap()]).code(1);
    assert!(out.err.contains("UNREADABLE") && out.err.contains("Remedy"), "{}", out.err);
}

#[test]
fn golden_write_regenerates_the_same_bytes_into_a_chosen_folder() {
    let home = temp_home();
    let dir = temp_home();
    let target = dir.path().join("stage3");
    let out = gor(home.path(), &["golden", "write", "--dir", target.to_str().unwrap()]).ok();
    assert!(out.out.contains("golden write: done"), "{}", out.out);
    for name in [BASELINE_EVENTS_FILE, AFTER_STORM_EVENTS_FILE, COUNTS_FILE] {
        assert_eq!(std::fs::read(target.join(name)).unwrap(), read(name), "{name}");
    }
    // And `check` of that folder passes.
    gor(home.path(), &["golden", "check", "--dir", target.to_str().unwrap()]).ok();
}
