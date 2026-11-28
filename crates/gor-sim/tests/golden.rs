//! The worked fixtures F1-F5 of `docs/TICK_SEMANTICS.md` section 7, asserted as
//! golden event sequences. Every expected line below was derived by hand from
//! that page (and brief 03); none was copied from the engine's output.

mod common;

use common::*;
use gor_core::geom::PosMm;
use gor_core::snapshot::VehicleMode;
use gor_core::units::{UJ_PER_WH, step_energy_uj};
use gor_profiles::ProfileRegistry;
use gor_sim::{Engine, ObservationFate, RunController, Task};

// ---------------------------------------------------------------------------
// F1 - buffer, outage [10, 25), buffer limit 2, period 5, duration 25
// ---------------------------------------------------------------------------

fn f1_engine() -> Engine {
    let w = world(&[]);
    let mut registry = ProfileRegistry::new();
    let eq = assign(&mut registry, &equipment(5, 2), "eq-1", None, Task::Stationary);
    let p = plan(&w, 25, vec![eq], vec![outage("outage-1", 10, 25)]);
    let mut e = engine(&w, &registry, &p);
    e.run_to_end();
    e
}

#[test]
fn f1_buffer_overflow_and_flush_event_sequence() {
    let e = f1_engine();
    assert_lines(
        &lines(&e),
        &[
            // Tick 0: first observation, service available.
            "0 run.started run none",
            "0 observation.captured eq-1 periodic obs=eq-1.obs-0000 cap=0",
            "0 observation.delivered eq-1 immediate obs=eq-1.obs-0000 cap=0 del=0",
            // Tick 5.
            "5 observation.captured eq-1 periodic obs=eq-1.obs-0001 cap=5",
            "5 observation.delivered eq-1 immediate obs=eq-1.obs-0001 cap=5 del=5",
            // Tick 10: the outage starts (phase 1), then the capture queues (1/2).
            "10 service.unavailable service:telemetry scheduled src=outage-1",
            "10 observation.captured eq-1 periodic obs=eq-1.obs-0002 cap=10",
            "10 observation.queued eq-1 service_outage obs=eq-1.obs-0002 cap=10",
            // Tick 15: queued (2/2).
            "15 observation.captured eq-1 periodic obs=eq-1.obs-0003 cap=15",
            "15 observation.queued eq-1 service_outage obs=eq-1.obs-0003 cap=15",
            // Tick 20: buffer full, the newest observation is lost.
            "20 observation.captured eq-1 periodic obs=eq-1.obs-0004 cap=20",
            "20 observation.overflow eq-1 buffer_full obs=eq-1.obs-0004 cap=20",
            // Tick 25: restored; the flush (in capture order) precedes the new capture.
            "25 service.restored service:telemetry scheduled src=outage-1",
            "25 observation.delivered eq-1 flushed obs=eq-1.obs-0002 cap=10 del=25",
            "25 observation.delivered eq-1 flushed obs=eq-1.obs-0003 cap=15 del=25",
            "25 observation.captured eq-1 periodic obs=eq-1.obs-0005 cap=25",
            "25 observation.delivered eq-1 immediate obs=eq-1.obs-0005 cap=25 del=25",
            "25 run.finished run duration_reached",
        ],
    );
    let seqs: Vec<u64> = e.events().events().iter().map(|ev| ev.seq).collect();
    assert_eq!(seqs, (0..18).collect::<Vec<u64>>());
}

#[test]
fn f1_totals_and_observation_fates() {
    let e = f1_engine();
    let s = e.summary();
    let v = s.vehicle(&vid("eq-1")).unwrap();
    assert_eq!((v.captured, v.delivered, v.delayed, v.overflow, v.undelivered), (6, 5, 2, 1, 0));
    assert_eq!(s.outage_ticks, 15);
    assert!(s.finished && !s.truncated && s.comparable);
    assert_eq!(s.final_tick, 25);

    let fates: Vec<(String, u64, ObservationFate)> =
        e.observations().iter().map(|o| (o.id.to_string(), o.capture_tick, o.fate)).collect();
    assert_eq!(
        fates,
        vec![
            ("eq-1.obs-0000".into(), 0, ObservationFate::Delivered { delivery_tick: 0 }),
            ("eq-1.obs-0001".into(), 5, ObservationFate::Delivered { delivery_tick: 5 }),
            ("eq-1.obs-0002".into(), 10, ObservationFate::Delivered { delivery_tick: 25 }),
            ("eq-1.obs-0003".into(), 15, ObservationFate::Delivered { delivery_tick: 25 }),
            ("eq-1.obs-0004".into(), 20, ObservationFate::Lost),
            ("eq-1.obs-0005".into(), 25, ObservationFate::Delivered { delivery_tick: 25 }),
        ]
    );
    let delayed: Vec<&str> = e.observations().iter().filter(|o| o.is_delayed()).map(|o| o.id.as_str()).collect();
    assert_eq!(delayed, ["eq-1.obs-0002", "eq-1.obs-0003"]);

    // The snapshots show the buffer filling and draining.
    let buffered: Vec<(u64, u32, u32)> = [9, 10, 14, 15, 19, 20, 24, 25]
        .iter()
        .map(|t| {
            let st = vehicle_at(&e, *t, "eq-1");
            (*t, st.buffered, st.overflowed)
        })
        .collect();
    assert_eq!(
        buffered,
        vec![(9, 0, 0), (10, 1, 0), (14, 1, 0), (15, 2, 0), (19, 2, 0), (20, 2, 1), (24, 2, 1), (25, 0, 1)]
    );
    let availability: Vec<bool> = [9, 10, 24, 25].iter().map(|t| e.recording()[*t].service_available).collect();
    assert_eq!(availability, [true, false, false, true]);
}

#[test]
fn f1_a_moving_vehicle_gives_the_same_observation_story() {
    // Motion does not change what the buffer does: the aerial camera (period 5,
    // pause behaviour off) flying a long line with buffer limit 2 shows the same
    // captures, queues, overflow and flush as F1.
    let w = world(&[]);
    let mut profile = camera();
    profile.buffer_limit = 2;
    let e = run_one(&w, &profile, Some(0), air_task("line", 1), 25, vec![outage("outage-1", 10, 25)]);
    let observation_lines: Vec<String> = lines_of_kind(&e, "observation.");
    assert_lines(
        &observation_lines,
        &[
            "0 observation.captured veh periodic obs=veh.obs-0000 cap=0",
            "0 observation.delivered veh immediate obs=veh.obs-0000 cap=0 del=0",
            "5 observation.captured veh periodic obs=veh.obs-0001 cap=5",
            "5 observation.delivered veh immediate obs=veh.obs-0001 cap=5 del=5",
            "10 observation.captured veh periodic obs=veh.obs-0002 cap=10",
            "10 observation.queued veh service_outage obs=veh.obs-0002 cap=10",
            "15 observation.captured veh periodic obs=veh.obs-0003 cap=15",
            "15 observation.queued veh service_outage obs=veh.obs-0003 cap=15",
            "20 observation.captured veh periodic obs=veh.obs-0004 cap=20",
            "20 observation.overflow veh buffer_full obs=veh.obs-0004 cap=20",
            "25 observation.delivered veh flushed obs=veh.obs-0002 cap=10 del=25",
            "25 observation.delivered veh flushed obs=veh.obs-0003 cap=15 del=25",
            "25 observation.captured veh periodic obs=veh.obs-0005 cap=25",
            "25 observation.delivered veh immediate obs=veh.obs-0005 cap=25 del=25",
        ],
    );
}

// ---------------------------------------------------------------------------
// F2 - energy: stationary equipment, idle draw 60 W, 1000 ms ticks, 120 ticks
// ---------------------------------------------------------------------------

#[test]
fn f2_sixty_watts_for_120_seconds_is_exactly_two_watt_hours() {
    let w = world(&[]);
    let mut registry = ProfileRegistry::new();
    let eq = assign(&mut registry, &equipment(5, 20), "eq-1", None, Task::Stationary);
    let mut e = engine(&w, &registry, &plan(&w, 120, vec![eq], vec![]));
    let capacity = 10_000 * 3_600_000; // 10 Wh in microjoules
    assert_eq!(vehicle_at(&e, 0, "eq-1").energy_uj, capacity);
    e.run_to_end();

    // 60 W for 1 s = 60 J = 60_000_000 uJ per interval, exactly.
    assert_eq!(step_energy_uj(60_000, 1_000), 60_000_000);
    assert_eq!(e.recording().len(), 121);
    for t in 0..=120u64 {
        let energy = vehicle_at(&e, t, "eq-1").energy_uj;
        assert!(energy >= 0, "energy went negative at tick {t}");
        assert_eq!(energy, capacity - 60_000_000 * t as i64, "tick {t}");
    }
    let used = capacity - vehicle_at(&e, 120, "eq-1").energy_uj;
    assert_eq!(used, 7_200_000_000);
    assert_eq!(used, 2 * UJ_PER_WH, "exactly 2 Wh, tolerance zero");
    let v = e.summary().vehicle(&vid("eq-1")).unwrap().clone();
    assert_eq!((v.energy_start_uj, v.energy_end_uj, v.energy_used_uj), (capacity, capacity - used, 7_200_000_000));
    assert_eq!(v.first_exhausted_tick, None);
    assert!(lines_of_kind(&e, "energy.").is_empty());
    // A stationary vehicle never leaves the waiting state.
    assert!(e.recording().iter().all(|s| s.vehicles[0].mode == VehicleMode::Waiting));
}

// ---------------------------------------------------------------------------
// F3 - the rover on "Baseline" and "After storm"
// ---------------------------------------------------------------------------

fn rover_run(closed: &[&str]) -> Engine {
    let w = world(closed);
    let mut registry = ProfileRegistry::new();
    let r = assign(&mut registry, &rover(), "rover-1", Some(0), road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]));
    let mut e = engine(&w, &registry, &plan(&w, 200, vec![r], vec![]));
    e.run_to_end();
    e
}

fn without_observations(e: &Engine) -> Vec<String> {
    e.events().events().iter().filter(|ev| !ev.kind.key().starts_with("observation.")).map(common::render).collect()
}

#[test]
fn f3_baseline_rover_passes_the_valley_yard_segment() {
    // 6 m/s = 6 m per tick. Stop-1 at 200 m: 33 ticks reach 198 m, tick 34
    // reaches 200 m, so it arrives at 34, dwells 3 and completes at 37.
    // Moving again from 38: stop-2 at 450 m is 250 m on, 42 intervals (252 m
    // >= 250 m), so tick 37 + 42 = 79; dwell 2, complete at 81. Moving from 82:
    // stop-3 at 800 m is 350 m on, 59 intervals, tick 81 + 59 = 140; dwell 4,
    // complete at 144. Moving from 145: the end at 1000 m is 200 m on, 34
    // intervals, tick 144 + 34 = 178.
    let e = rover_run(&[]);
    assert_lines(
        &without_observations(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed rover-1 scheduled",
            "34 vehicle.arrived rover-1 waypoint_reached stop=stop-1",
            "34 inspection.started rover-1 none stop=stop-1",
            "37 inspection.completed rover-1 none stop=stop-1",
            "79 vehicle.arrived rover-1 waypoint_reached stop=stop-2",
            "79 inspection.started rover-1 none stop=stop-2",
            "81 inspection.completed rover-1 none stop=stop-2",
            "140 vehicle.arrived rover-1 waypoint_reached stop=stop-3",
            "140 inspection.started rover-1 none stop=stop-3",
            "144 inspection.completed rover-1 none stop=stop-3",
            "178 vehicle.finished rover-1 path_end",
            "200 run.finished run duration_reached",
        ],
    );
    let s = e.summary();
    let v = s.vehicle(&vid("rover-1")).unwrap();
    assert_eq!(v.assigned_stops, [sid("stop-1"), sid("stop-2"), sid("stop-3")]);
    assert_eq!(v.completed_stops, v.assigned_stops);
    assert_eq!(v.first_blocked, None);
    // 178 intervals moving or inspecting at 350 W, 22 idle at 60 W.
    assert_eq!(v.energy_used_uj, 178 * 350_000_000 + 22 * 60_000_000);
    // Ground height follows the terrain: z = x / 100 millimetres.
    assert_eq!(vehicle_at(&e, 1, "rover-1").pos, PosMm::new(6_000, 200_000, 60));
    assert_eq!(vehicle_at(&e, 34, "rover-1").pos, road_pos(200));
    assert_eq!(vehicle_at(&e, 178, "rover-1").pos, road_pos(1_000));
    assert_eq!(vehicle_at(&e, 178, "rover-1").mode, VehicleMode::Finished);
    // The tick-140 observation is captured while inspecting stop-3, and says so.
    let at_140 = e.observations().iter().find(|o| o.capture_tick == 140).unwrap();
    assert_eq!((at_140.stop_id.clone(), at_140.pos), (Some(sid("stop-3")), road_pos(800)));
    let at_130 = e.observations().iter().find(|o| o.capture_tick == 130).unwrap();
    assert_eq!(at_130.stop_id, None);
}

#[test]
fn f3_after_storm_rover_stops_at_the_closure_and_records_the_segment() {
    // Same until stop-1 completes at 37. Moving from 38 the entry of seg-b
    // (300 m) is 100 m on: 17 intervals (16 x 6 = 96 m < 100 m), tick 37 + 17 = 54.
    let e = rover_run(&["seg-b"]);
    assert_lines(
        &without_observations(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed rover-1 scheduled",
            "34 vehicle.arrived rover-1 waypoint_reached stop=stop-1",
            "34 inspection.started rover-1 none stop=stop-1",
            "37 inspection.completed rover-1 none stop=stop-1",
            "54 vehicle.blocked rover-1 segment_closed seg=seg-b",
            "200 run.finished run duration_reached",
        ],
    );
    let blocked: Vec<_> = e.events().events().iter().filter(|ev| ev.kind.key() == "vehicle.blocked").collect();
    assert_eq!(blocked.len(), 1, "blocked is emitted once");
    assert_eq!(blocked[0].progress_um, Some(300 * M), "stopped exactly at the segment entry");

    assert_eq!(vehicle_at(&e, 53, "rover-1").progress_um, 296 * M);
    for t in 54..=200 {
        let st = vehicle_at(&e, t, "rover-1");
        assert_eq!((st.mode, st.pos, st.blocked_segment.clone()), (VehicleMode::Blocked, road_pos(300), Some(seg("seg-b"))), "tick {t}");
    }
    let s = e.summary();
    let v = s.vehicle(&vid("rover-1")).unwrap();
    assert_eq!(v.assigned_stops, [sid("stop-1"), sid("stop-2"), sid("stop-3")]);
    assert_eq!(v.completed_stops, [sid("stop-1")], "the stops beyond the closure are never completed");
    assert_eq!(v.first_blocked.as_ref().map(|b| (b.tick, b.segment_id.as_str())), Some((54, "seg-b")));
    // 54 intervals moving or inspecting (ticks 1..=54), 146 idle while blocked.
    assert_eq!(v.energy_used_uj, 54 * 350_000_000 + 146 * 60_000_000);
}

#[test]
fn f3_the_pair_differs_only_by_the_closure() {
    let (a, b) = (rover_run(&[]), rover_run(&["seg-b"]));
    assert_eq!(a.manifest().plan, b.manifest().plan, "same plan, same profile, same seed");
    assert_eq!(a.manifest().profiles, b.manifest().profiles);
    assert_ne!(a.manifest().world_hash, b.manifest().world_hash);
    assert_ne!(a.events().digest(), b.events().digest());
    // Up to the first blocked tick the two runs are indistinguishable.
    for t in 0..54 {
        assert_eq!(a.recording()[t].vehicles, b.recording()[t].vehicles, "tick {t}");
    }
    assert_ne!(a.recording()[54].vehicles, b.recording()[54].vehicles);
}

// ---------------------------------------------------------------------------
// F4 - pause on outage [10, 25)
// ---------------------------------------------------------------------------

fn f4_engine() -> Engine {
    let w = world(&[]);
    let mut registry = ProfileRegistry::new();
    let cam = assign(&mut registry, &camera_pausing(), "drone-1", Some(0), air_task("line", 1));
    let mut e = engine(&w, &registry, &plan(&w, 30, vec![cam], vec![outage("outage-1", 10, 25)]));
    e.run_to_end();
    e
}

#[test]
fn f4_pause_and_resume_event_sequence() {
    // 8 m/s. Paused at 10 (service_outage), resumed at 25 (service_restored).
    // Observations are due at 0, 5, 10, 15, 20, 25, 30; none at 10, 15 or 20
    // (paused). At 25 the service is back, the vehicle has resumed, so the
    // capture is delivered immediately.
    let e = f4_engine();
    assert_lines(
        &lines(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed drone-1 scheduled",
            "0 observation.captured drone-1 periodic obs=drone-1.obs-0000 cap=0",
            "0 observation.delivered drone-1 immediate obs=drone-1.obs-0000 cap=0 del=0",
            "5 observation.captured drone-1 periodic obs=drone-1.obs-0001 cap=5",
            "5 observation.delivered drone-1 immediate obs=drone-1.obs-0001 cap=5 del=5",
            "10 service.unavailable service:telemetry scheduled src=outage-1",
            "10 vehicle.paused drone-1 service_outage",
            "25 service.restored service:telemetry scheduled src=outage-1",
            "25 vehicle.resumed drone-1 service_restored",
            "25 observation.captured drone-1 periodic obs=drone-1.obs-0002 cap=25",
            "25 observation.delivered drone-1 immediate obs=drone-1.obs-0002 cap=25 del=25",
            "30 observation.captured drone-1 periodic obs=drone-1.obs-0003 cap=30",
            "30 observation.delivered drone-1 immediate obs=drone-1.obs-0003 cap=30 del=30",
            "30 run.finished run duration_reached",
        ],
    );
    let captured_ticks: Vec<u64> = e.observations().iter().map(|o| o.capture_tick).collect();
    for paused_tick in [10, 15, 20] {
        assert!(!captured_ticks.contains(&paused_tick), "no capture at {paused_tick}");
    }
}

#[test]
fn f4_positions_are_equal_from_9_to_24_and_change_at_25() {
    let e = f4_engine();
    // 8 m per tick from (100, 100, 50): tick 9 is 72 m along.
    assert_eq!(vehicle_at(&e, 0, "drone-1").pos, PosMm::from_m(100, 100, 50));
    assert_eq!(vehicle_at(&e, 9, "drone-1").pos, PosMm::from_m(172, 100, 50));
    for t in 9..=24 {
        let st = vehicle_at(&e, t, "drone-1");
        assert_eq!(st.pos, PosMm::from_m(172, 100, 50), "tick {t}");
        assert_eq!(st.progress_um, 72 * M, "tick {t}");
        if t >= 10 {
            assert_eq!(st.mode, VehicleMode::PausedOutage, "tick {t}");
        }
    }
    assert_ne!(vehicle_at(&e, 25, "drone-1").pos, vehicle_at(&e, 24, "drone-1").pos);
    assert_eq!(vehicle_at(&e, 25, "drone-1").pos, PosMm::from_m(180, 100, 50), "it moves during the interval ending at 25");
    assert_eq!(vehicle_at(&e, 25, "drone-1").mode, VehicleMode::Moving);
    assert_eq!(vehicle_at(&e, 30, "drone-1").pos, PosMm::from_m(220, 100, 50));
}

#[test]
fn f4_paused_intervals_draw_idle_power_and_the_resume_interval_draws_active_power() {
    // 120 Wh = 432_000_000_000 uJ. Ticks 1..=9: moving, 160 J each. Ticks
    // 10..=24: 15 paused intervals at 40 J. Tick 25: moving again.
    let e = f4_engine();
    let cap = 432_000_000_000i64;
    assert_eq!(vehicle_at(&e, 9, "drone-1").energy_uj, cap - 9 * 160_000_000);
    assert_eq!(vehicle_at(&e, 24, "drone-1").energy_uj, cap - 9 * 160_000_000 - 15 * 40_000_000);
    assert_eq!(vehicle_at(&e, 25, "drone-1").energy_uj, cap - 10 * 160_000_000 - 15 * 40_000_000);
}

#[test]
fn f4_the_duplicated_profile_is_a_new_version_and_the_original_is_untouched() {
    let mut registry = ProfileRegistry::with_builtins();
    let original = camera();
    let v1 = registry.latest(&original.profile_id).unwrap().version_ref();
    let pausing = camera_pausing();
    let v2 = registry.add(pausing.clone());
    assert_eq!((v2.profile_id.as_str(), v2.version), ("ridge-camera-pause", 1));
    assert_ne!(v1.hash, v2.hash);
    assert_eq!(registry.get_by_hash(&v1.hash).unwrap().profile.on_service_outage, gor_profiles::OutageBehaviour::BufferObservations);

    // Two runs, one per profile version: the original keeps buffering and moving.
    let w = world(&[]);
    let moving = |p: &gor_profiles::VehicleProfile| {
        let mut reg = ProfileRegistry::new();
        let a = assign(&mut reg, p, "drone-1", Some(0), air_task("line", 1));
        let mut e = engine(&w, &reg, &plan(&w, 30, vec![a], vec![outage("outage-1", 10, 25)]));
        e.run_to_end();
        e
    };
    let buffer_run = moving(&original);
    let pause_run = moving(&pausing);
    assert_eq!(vehicle_at(&buffer_run, 20, "drone-1").progress_um, 160 * M, "buffering vehicle keeps flying");
    assert_eq!(vehicle_at(&pause_run, 20, "drone-1").progress_um, 72 * M, "pausing vehicle holds position");
    // The old run still names the old profile hash.
    assert_eq!(buffer_run.snapshot().vehicles[0].profile_hash, v1.hash);
    assert_eq!(pause_run.snapshot().vehicles[0].profile_hash, v2.hash);
}

// ---------------------------------------------------------------------------
// F5 - same manifest straight through and through the controller
// ---------------------------------------------------------------------------

fn straight_run() -> Engine {
    let (w, m) = busy_manifest();
    let mut e = Engine::new(w, m).unwrap();
    e.run_to_end();
    e
}

#[test]
fn f5_random_pauses_steps_and_frames_give_the_same_digest_and_recording() {
    let straight = straight_run();
    assert!(straight.events().len() > 100, "the manifest is busy enough to be a meaningful test");
    for seed in [1u64, 2, 3, 0xDEAD_BEEF, 0x1234_5678_9ABC_DEF0] {
        let (w, m) = busy_manifest();
        let mut c = RunController::new(Engine::new(w, m).unwrap());
        let mut rng = SplitMix64(seed);
        let mut guard = 0;
        while !c.engine().is_finished() {
            guard += 1;
            assert!(guard < 100_000, "controller made no progress");
            match rng.below(6) {
                0 => c.pause(),
                1 => c.resume(),
                2 => {
                    c.step();
                }
                3 => {
                    c.frame(rng.below(40) as u32);
                }
                4 => {
                    c.resume();
                    c.frame(rng.range(1, 13) as u32);
                }
                _ => {
                    // Pause, look at the state, and leave the engine untouched.
                    c.pause();
                    let before = c.engine().tick();
                    assert_eq!(c.frame(50), 0);
                    assert_eq!(c.engine().tick(), before);
                }
            }
        }
        let e = c.engine();
        assert_eq!(e.events().digest(), straight.events().digest(), "seed {seed}");
        assert_eq!(e.events().events(), straight.events().events(), "seed {seed}");
        assert_eq!(e.recording(), straight.recording(), "seed {seed}");
        assert_eq!(e.observations(), straight.observations(), "seed {seed}");
        assert_eq!(e.summary(), straight.summary(), "seed {seed}");
    }
}

#[test]
fn f5_pausing_is_never_a_domain_event() {
    let (w, m) = busy_manifest();
    let mut c = RunController::new(Engine::new(w, m).unwrap());
    let before = c.engine().events().len();
    c.resume();
    c.pause();
    c.resume();
    c.pause();
    assert_eq!(c.engine().events().len(), before);
    assert_eq!(c.engine().tick(), 0);
}
