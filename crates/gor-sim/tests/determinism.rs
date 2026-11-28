//! Determinism property test: 200 generated plans (fixed seed), each run
//! straight twice and once through a randomly driven controller, with the
//! invariants of the tick semantics checked on every recording.

mod common;

use common::*;
use gor_core::geom::PosMm;
use gor_core::snapshot::{MotionKind, VehicleMode};
use gor_core::world::{Waypoint, World};
use gor_profiles::{OutageBehaviour, ProfileRegistry, VehicleProfile};
use gor_sim::{Engine, ObservationFate, ResolvedPath, RunController, RunManifest, RunRecord, Task, Weather};
use std::collections::BTreeSet;
use std::sync::Arc;

const PLANS: usize = 200;

fn worlds() -> Vec<Arc<World>> {
    vec![world(&[]), world(&["seg-b"]), world(&["seg-a"]), world(&["seg-c"]), world(&["seg-b", "seg-c"])]
}

fn random_profile(rng: &mut SplitMix64, motion: MotionKind, index: usize) -> VehicleProfile {
    profile(
        &format!("gen-{index}"),
        motion,
        rng.range(1, 24) as i64 * 500,
        *rng.pick(&[50, 120, 400, 2_000, 50_000, 900_000]),
        rng.range(5, 400) as i64 * 1_000,
        rng.range(1, 80) as i64 * 1_000,
        if rng.chance(1, 2) { OutageBehaviour::BufferObservations } else { OutageBehaviour::PauseUntilRestored },
        rng.range(1, 7) as u32,
        rng.range(0, 6) as u32,
    )
}

fn random_waypoints(rng: &mut SplitMix64) -> Task {
    let count = rng.range(2, 5) as usize;
    let mut seen = BTreeSet::new();
    let mut waypoints = Vec::new();
    while waypoints.len() < count {
        let (x, y, z) = (rng.range(5, 60) as i64 * 10, rng.range(5, 60) as i64 * 10, rng.range(1, 10) as i64 * 10);
        if !seen.insert((x, y, z)) {
            continue;
        }
        let dwell = if rng.chance(1, 3) { rng.range(0, 4) as u32 } else { 0 };
        let stop_id = rng.chance(1, 4).then(|| sid(rng.pick(&["stop-0", "stop-z", "stop-1", "stop-2", "stop-3"])));
        waypoints.push(Waypoint { pos: PosMm::from_m(x, y, z), stop_id, dwell_ticks: dwell });
    }
    let closed = rng.chance(1, 2);
    Task::Waypoints { waypoints, closed, laps: if closed { rng.range(1, 3) as u32 } else { 1 } }
}

fn random_road(rng: &mut SplitMix64) -> Task {
    let marks = [0i64, 100, 300, 450, 600, 800, 1_000];
    let start = *rng.pick(&marks);
    let end = loop {
        let e = *rng.pick(&marks);
        if e != start {
            break e;
        }
    };
    let (lo, hi) = (start.min(end), start.max(end));
    let stops: Vec<&str> = [("stop-0", 0), ("stop-z", 100), ("stop-1", 200), ("stop-2", 450), ("stop-3", 800)]
        .iter()
        .filter(|(_, at)| (lo..=hi).contains(at) && rng.chance(2, 3))
        .map(|(id, _)| *id)
        .collect();
    road_task(start, end, &stops)
}

fn generate(rng: &mut SplitMix64, worlds: &[Arc<World>]) -> (Arc<World>, RunManifest) {
    let w = Arc::clone(rng.pick(worlds));
    let duration = rng.range(5, 150);
    let mut registry = ProfileRegistry::new();
    let mut ids = ["zeta", "alpha", "mid-1", "beta"];
    for i in (1..ids.len()).rev() {
        ids.swap(i, rng.below(i as u64 + 1) as usize);
    }
    let mut vehicles = Vec::new();
    for (index, id) in ids.iter().take(rng.range(1, 4) as usize).enumerate() {
        let (task, motion) = match rng.below(5) {
            0 => (air_task("loop", rng.range(1, 3) as u32), MotionKind::AerialWaypoints),
            1 => (air_task("line", 1), MotionKind::AerialWaypoints),
            2 => (random_waypoints(rng), MotionKind::AerialWaypoints),
            3 => (random_road(rng), MotionKind::GroundRoad),
            _ => (Task::Stationary, if rng.chance(1, 2) { MotionKind::AerialWaypoints } else { MotionKind::GroundRoad }),
        };
        let depart = match task {
            Task::Stationary => None,
            _ => rng.chance(4, 5).then(|| rng.range(0, duration)),
        };
        let p = random_profile(rng, motion, index);
        vehicles.push(assign(&mut registry, &p, id, depart, task));
    }
    let events = (0..rng.range(0, 4))
        .map(|i| {
            let start = rng.range(0, duration + 3);
            outage(&format!("e{i}"), start, start + rng.range(1, 30))
        })
        .collect();
    let mut p = plan(&w, duration, vehicles, events);
    p.tick_ms = *rng.pick(&[250, 500, 1_000, 2_000]);
    p.weather = if rng.chance(1, 2) { Weather::Rain } else { Weather::Clear };
    p.seed = rng.next_u64();
    let manifest = RunManifest::compile(&w, &p, &registry).unwrap_or_else(|e| panic!("generated plan does not compile: {e:?}\n{p:#?}"));
    (w, manifest)
}

fn drive_randomly(engine: Engine, rng: &mut SplitMix64) -> Engine {
    let mut c = RunController::new(engine);
    let mut guard = 0;
    while !c.engine().is_finished() {
        guard += 1;
        assert!(guard < 50_000);
        match rng.below(5) {
            0 => c.pause(),
            1 => c.resume(),
            2 => {
                c.step();
            }
            3 => {
                c.frame(rng.below(30) as u32);
            }
            _ => {
                c.resume();
                c.frame(rng.range(1, 9) as u32);
            }
        }
    }
    c.into_engine()
}

/// The invariants of the tick semantics that every run must satisfy.
fn check_invariants(index: usize, world: &World, e: &Engine) {
    let m = e.manifest();
    let duration = m.plan.duration_ticks;
    let ctx = |what: &str| format!("plan {index}: {what}");

    // Events: contiguous sequence numbers, ordered ticks, framed by run.started / run.finished.
    let events = e.events().events();
    assert_eq!(events.first().unwrap().kind.key(), "run.started", "{}", ctx("first event"));
    let last = events.last().unwrap();
    assert_eq!((last.kind.key(), last.reason.key(), last.tick), ("run.finished", "duration_reached", duration), "{}", ctx("last event"));
    for (i, ev) in events.iter().enumerate() {
        assert_eq!(ev.seq, i as u64, "{}", ctx("sequence number"));
        if i > 0 {
            assert!(ev.tick >= events[i - 1].tick, "{}", ctx("ticks must not decrease"));
        }
    }
    assert_eq!(e.recording().len() as u64, duration + 1, "{}", ctx("one snapshot per tick"));

    // Service state follows the outage union.
    for s in e.recording() {
        let down = m.events.iter().any(|o| o.start_tick <= s.tick && s.tick < o.end_tick);
        assert_eq!(s.service_available, !down, "{}", ctx(&format!("service state at tick {}", s.tick)));
    }

    for (vi, resolved) in m.vehicles.iter().enumerate() {
        let id = &resolved.vehicle_id;
        let assignment = m.assignment(id).unwrap();
        let p = &m.profiles[&assignment.profile_hash];
        let total = resolved.path.total_um();
        let track: Vec<_> = e.recording().iter().map(|s| &s.vehicles[vi]).collect();
        let (active, idle) = (p.draw_uj(VehicleMode::Moving, m.plan.tick_ms), p.draw_uj(VehicleMode::Waiting, m.plan.tick_ms));
        let cap = p.capacity_uj();
        assert_eq!(track[0].energy_uj, cap, "{}", ctx("starts with a full battery"));

        let mut exhausted_at = None;
        for t in 0..track.len() {
            let v = track[t];
            assert!(v.energy_uj >= 0 && v.energy_uj <= cap, "{}", ctx("energy within 0..=capacity"));
            assert!(v.progress_um >= 0 && v.progress_um <= total, "{}", ctx("progress within the path"));
            assert!(v.buffered <= p.buffer_limit, "{}", ctx("buffer within its limit"));
            assert_eq!(v.energy_uj == 0, v.mode == VehicleMode::Exhausted, "{}", ctx("energy is zero exactly when exhausted"));
            assert_eq!(v.blocked_segment.is_some(), v.mode == VehicleMode::Blocked);
            assert!(v.at_stop.is_none() || v.mode == VehicleMode::Inspecting);
            if v.mode == VehicleMode::PausedOutage {
                assert_eq!(p.on_service_outage, OutageBehaviour::PauseUntilRestored, "{}", ctx("only pausing profiles pause"));
                assert!(!e.recording()[t].service_available, "{}", ctx("paused only during an outage"));
            }
            if v.mode == VehicleMode::Exhausted && exhausted_at.is_none() {
                exhausted_at = Some(t);
            }
            if t == 0 {
                continue;
            }
            let prev = track[t - 1];
            assert!(v.progress_um >= prev.progress_um, "{}", ctx("progress never decreases"));
            assert!(v.overflowed >= prev.overflowed);
            // Energy per interval: nothing, one of the two draws, or whatever was left.
            let drop = prev.energy_uj - v.energy_uj;
            assert!(drop == 0 || drop == active || drop == idle || (v.energy_uj == 0 && drop == prev.energy_uj), "{}", ctx("exact per-tick draw"));
            // Absorbing states.
            match prev.mode {
                VehicleMode::Exhausted => {
                    // (Its buffer may still be flushed when the service returns.)
                    assert_eq!((v.pos, v.progress_um, v.energy_uj, v.mode), (prev.pos, prev.progress_um, prev.energy_uj, prev.mode));
                }
                VehicleMode::Blocked => assert!(matches!(v.mode, VehicleMode::Blocked | VehicleMode::Exhausted)),
                VehicleMode::Finished => assert!(matches!(v.mode, VehicleMode::Finished | VehicleMode::Exhausted)),
                _ => {}
            }
            if prev.mode != VehicleMode::Waiting {
                assert!(v.mode != VehicleMode::Waiting, "{}", ctx("never back to waiting"));
            }
            // A paused (or waiting, blocked, finished, exhausted) vehicle does not move.
            if matches!(v.mode, VehicleMode::PausedOutage | VehicleMode::Waiting)
                || (prev.mode == VehicleMode::Inspecting && v.mode == VehicleMode::Inspecting)
            {
                assert_eq!(v.pos, prev.pos, "{}", ctx("no displacement while paused, waiting or inspecting"));
            }
        }

        // Exactly one exhaustion event per exhausted vehicle; first blocked event at most once.
        let own = |kind: &str| events.iter().filter(|ev| ev.entity == id.as_str() && ev.kind.key() == kind).count();
        assert_eq!(own("energy.exhausted"), usize::from(exhausted_at.is_some()), "{}", ctx("one energy.exhausted"));
        assert!(own("vehicle.blocked") <= 1);
        for ev in events.iter().filter(|ev| ev.entity == id.as_str() && ev.kind.key() == "vehicle.blocked") {
            assert!(world.closed_segments.contains(ev.segment_id.as_ref().unwrap()), "{}", ctx("blocked only at a closed segment"));
        }

        // Observations: numbering, timing, fates.
        let mine: Vec<_> = e.observations().iter().filter(|o| &o.vehicle == id).collect();
        for (n, o) in mine.iter().enumerate() {
            assert_eq!(o.id.as_str(), format!("{id}.obs-{n:04}"), "{}", ctx("per-vehicle numbering"));
            assert_eq!(o.capture_tick % u64::from(p.observation_period_ticks), 0);
            let at = track[o.capture_tick as usize];
            assert!(!matches!(at.mode, VehicleMode::PausedOutage | VehicleMode::Exhausted), "{}", ctx("no capture while paused or exhausted"));
            assert_eq!((o.pos, o.energy_uj), (at.pos, at.energy_uj));
            if let ObservationFate::Delivered { delivery_tick } = o.fate {
                assert!(delivery_tick >= o.capture_tick && delivery_tick <= duration);
            }
        }
        let count = |f: &dyn Fn(ObservationFate) -> bool| mine.iter().filter(|o| f(o.fate)).count() as u32;
        let last = track.last().unwrap();
        assert_eq!(count(&|f| f == ObservationFate::Lost), last.overflowed, "{}", ctx("lost = overflowed"));
        assert_eq!(count(&|f| f == ObservationFate::OnBoard), last.buffered, "{}", ctx("on board = buffered"));
        // Delivered immediately only while the service is up.
        for o in mine.iter().filter(|o| o.delivery_tick() == Some(o.capture_tick)) {
            assert!(e.recording()[o.capture_tick as usize].service_available);
        }
        // Delayed deliveries happen exactly at a restoration tick.
        for o in mine.iter().filter(|o| o.is_delayed()) {
            let t = o.delivery_tick().unwrap() as usize;
            assert!(e.recording()[t].service_available && !e.recording()[t - 1].service_available, "{}", ctx("flush at a restoration"));
        }
        if let ResolvedPath::Stationary = resolved.path {
            assert!(track.iter().all(|v| v.progress_um == 0));
        }
    }

    // Summary is consistent with the lists it summarises.
    let s = e.summary();
    for v in &s.vehicles {
        assert_eq!(v.captured, v.delivered + v.overflow + v.undelivered);
        assert!(v.delayed <= v.delivered);
        assert!(v.completed_stops.iter().all(|c| v.assigned_stops.contains(c)));
        assert_eq!(v.no_assigned_inspections, v.assigned_stops.is_empty());
        assert!(v.energy_used_uj >= 0);
    }
    assert!(s.outage_ticks <= duration);
}

#[test]
fn two_hundred_generated_plans_are_deterministic_and_obey_the_semantics() {
    let worlds = worlds();
    let mut rng = SplitMix64(0x6F72_2D67_656E_2031);
    let mut features = [0usize; 6]; // exhausted, blocked, paused, flushed, overflow, finished
    for index in 0..PLANS {
        let (w, manifest) = generate(&mut rng, &worlds);

        let run = |m: &RunManifest| {
            let mut e = Engine::new(Arc::clone(&w), m.clone()).unwrap();
            e.run_to_end();
            e
        };
        let a = run(&manifest);
        let b = run(&manifest);
        assert_eq!(a.events().digest(), b.events().digest(), "plan {index}: digests");
        assert_eq!(a.events().events(), b.events().events(), "plan {index}");
        assert_eq!(a.recording(), b.recording(), "plan {index}");
        assert_eq!(a.observations(), b.observations(), "plan {index}");
        assert_eq!(a.summary(), b.summary(), "plan {index}");

        check_invariants(index, &w, &a);

        // Through a controller with random pauses, steps and frames.
        let driven = drive_randomly(Engine::new(Arc::clone(&w), manifest.clone()).unwrap(), &mut rng);
        assert_eq!(driven.events().digest(), a.events().digest(), "plan {index}: controller digest");
        assert_eq!(driven.recording(), a.recording(), "plan {index}: controller recording");

        // The record round-trips, validates and reproduces.
        let record = RunRecord::from_engine(&a);
        let files = record.to_files();
        let back = RunRecord::from_files(&files).unwrap_or_else(|err| panic!("plan {index}: {err}"));
        assert_eq!(back, record, "plan {index}");
        back.reproduce(Arc::clone(&w)).unwrap_or_else(|err| panic!("plan {index}: {err}"));

        // Manifest JSON round trip keeps the identity.
        let again = RunManifest::from_json(&manifest.to_json_pretty()).unwrap();
        assert_eq!(again.manifest_hash(), manifest.manifest_hash(), "plan {index}");

        let kinds = |k: &str| a.events().events().iter().any(|ev| ev.kind.key() == k);
        let flushed = a.events().events().iter().any(|ev| ev.reason.key() == "flushed");
        for (slot, hit) in features.iter_mut().zip([
            kinds("energy.exhausted"),
            kinds("vehicle.blocked"),
            kinds("vehicle.paused"),
            flushed,
            kinds("observation.overflow"),
            kinds("vehicle.finished"),
        ]) {
            *slot += usize::from(hit);
        }
    }
    // The generator really exercises each feature.
    for (name, n) in ["exhausted", "blocked", "paused", "flushed", "overflow", "finished"].iter().zip(features) {
        assert!(n >= 5, "only {n} of {PLANS} generated plans exercised '{name}'");
    }
}

#[test]
fn the_generator_is_itself_deterministic() {
    let worlds = worlds();
    let digest = |seed: u64| {
        let mut rng = SplitMix64(seed);
        (0..5)
            .map(|_| {
                let (w, m) = generate(&mut rng, &worlds);
                let mut e = Engine::new(w, m).unwrap();
                e.run_to_end();
                e.events().digest()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(digest(7), digest(7));
    assert_ne!(digest(7), digest(8));
}
