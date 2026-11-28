//! The user story, driven through emitted actions only.
//!
//! A scenario author starts from the built-in drone profile, duplicates it as
//! `ridge-camera-pause`, sets speed 6 m/s and battery 90 Wh, chooses `pause_until_restored`,
//! validates and saves a version; assigns it to a vehicle in run setup, places three waypoints by
//! clicking the map and schedules an outage `[10, 25)`; runs; and replays the recording, seeing the
//! vehicle hold still during the outage.
//!
//! The "host" here is the test: it answers `SaveProfileVersion` with `ProfileRegistry::add`,
//! `CompilePlan` with `RunManifest::compile` and an `Engine` run to the end, and drives the replay
//! cursor from `SeekTick`.

use super::RunAction;
use super::profiles_screen::{ProfilesState, ProfilesView, profiles_screen, version_label};
use super::run_view::RunData;
use super::testkit;
use super::tests_replay::{R, harness as replay_harness};
use super::tests_setup::{self as setup, S};
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gor_core::geom::PosMm;
use gor_core::ids::{AirPathId, PlanId, ProfileId};
use gor_core::snapshot::VehicleMode;
use gor_core::world::Waypoint;
use gor_profiles::{ProfileDraft, ProfileRegistry, builtin_profiles};
use gor_sim::{Engine, RunManifest, RunPlan, RunRecord, Task, VehicleAssignment, Weather};

struct P {
    registry: ProfileRegistry,
    state: ProfilesState,
    actions: Vec<RunAction>,
}

fn profiles_harness() -> Harness<'static, P> {
    testkit::builder(vec2(1600.0, 900.0)).build_ui_state(
        |ui, p: &mut P| {
            let view = ProfilesView { registry: &p.registry, drafts: &[], feedback: None };
            let a = profiles_screen(ui, &view, &mut p.state);
            p.actions.extend(a);
        },
        P { registry: ProfileRegistry::with_builtins(), state: ProfilesState::default(), actions: Vec::new() },
    )
}

fn set(h: &mut Harness<'static, P>, label: &str, text: &str) {
    h.get_by_label(label).set_text_value_accesskit(text);
    h.run();
}

#[test]
fn author_creates_a_pausing_drone_places_waypoints_schedules_an_outage_runs_and_replays() {
    // ------------------------------------------------------------------ 1. the profile
    let mut p = profiles_harness();
    p.get_by_label("Edit profile ridge-camera-v1").click();
    p.run();
    p.get_by_label("Duplicate profile").click();
    p.run();
    set(&mut p, "New profile ID", "ridge-camera-pause");
    set(&mut p, "New display name", "Ridge camera (pause on outage)");
    p.get_by_label("Create duplicate").click();
    p.run();
    set(&mut p, "Speed (m/s)", "6");
    set(&mut p, "Battery capacity (Wh)", "90");
    p.get_by_label("Behaviour on service outage").click();
    p.run();
    p.get_by_label("pause_until_restored").click();
    p.run();
    p.get_by_label("Validate").click();
    p.run();
    p.get_by_label_contains("Validation passed: no problems.");
    p.state_mut().actions.clear();
    p.get_by_label("Save version").click();
    p.run();

    let camera = builtin_profiles().remove(0);
    let expected_draft = ProfileDraft {
        profile_id: "ridge-camera-pause".into(),
        display_name: "Ridge camera (pause on outage)".into(),
        cruise_m_per_s: "6".into(),
        battery_wh: "90".into(),
        on_service_outage: "pause_until_restored".into(),
        ..ProfileDraft::from_profile(&camera)
    };
    assert_eq!(p.state().actions, vec![RunAction::SaveProfileVersion(expected_draft.clone())]);

    // The host stores the version. The original profile is untouched.
    let mut registry = ProfileRegistry::with_builtins();
    let before: Vec<String> = registry.versions(&camera.profile_id).iter().map(|v| v.hash.clone()).collect();
    let version = registry.add(expected_draft.validate().expect("the saved draft is valid"));
    assert_eq!(version.profile_id.as_str(), "ridge-camera-pause");
    assert_eq!(version.version, 1);
    let after: Vec<String> = registry.versions(&camera.profile_id).iter().map(|v| v.hash.clone()).collect();
    assert_eq!(before, after, "the original profile has the same versions and hashes");
    assert_eq!(registry.len(), 3);
    let stored = registry.get_by_hash(&version.hash).unwrap().profile.clone();
    assert_eq!((stored.cruise_mm_per_s, stored.battery_mwh), (6_000, 90_000));
    assert_eq!(stored.on_service_outage, gor_profiles::OutageBehaviour::PauseUntilRestored);

    // ------------------------------------------------------------------ 2. run setup
    let world = testkit::world();
    let mut s = S::new();
    s.world = world.clone();
    s.registry = registry.clone();
    let mut h = setup::harness(s);
    setup::add_vehicle(&mut h, "drone-1", "Ridge camera", None);
    setup::choose(&mut h, "Vehicle 1 profile", &version_label(&version.profile_id, 1, &version.hash));
    h.get_by_label("Vehicle 1: place waypoints on the map").click();
    h.run();
    for (x, y) in [(100.0, 100.0), (400.0, 100.0), (400.0, 400.0)] {
        let pos = setup::screen_of(&h, x, y);
        setup::click_at(&mut h, pos);
    }
    // The clicks defaulted to ground + 60 m; this story flies level at 100 m, so set that by hand.
    let defaults: Vec<String> = h.state().state.vehicles[0].aerial.waypoints.iter().map(|w| w.z_m.clone()).collect();
    assert_eq!(defaults, ["61", "64", "64"]);
    for j in 1..=3 {
        setup::set_text(&mut h, &format!("Vehicle 1 waypoint {j} height (m, absolute)"), "100");
    }
    h.get_by_label("Schedule telemetry outage").click();
    h.run();
    setup::set_text(&mut h, "Outage 1 start tick", "10");
    setup::set_text(&mut h, "Outage 1 end tick", "25");
    setup::set_text(&mut h, "Duration (ticks)", "40");
    h.state_mut().actions.clear();
    h.get_by_label("Run").click();
    h.run();

    let waypoint = |x, y| Waypoint { pos: PosMm::from_m(x, y, 100), stop_id: None, dwell_ticks: 0 };
    let expected_plan = RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("run-1").unwrap(),
        title: "Outage run".into(),
        exercise: world.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: 40,
        seed: 1,
        weather: Weather::Clear,
        vehicles: vec![VehicleAssignment {
            vehicle_id: testkit::vid("drone-1"),
            name: "Ridge camera".into(),
            profile_id: ProfileId::new("ridge-camera-pause").unwrap(),
            profile_hash: version.hash.clone(),
            depart_tick: Some(0),
            task: Task::Waypoints { waypoints: vec![waypoint(100, 100), waypoint(400, 100), waypoint(400, 400)], closed: false, laps: 1 },
        }],
        events: vec![testkit::outage("outage-1", 10, 25)],
    };
    let compile: Vec<&RunPlan> =
        h.state().actions.iter().filter_map(|a| if let RunAction::CompilePlan(p) = a { Some(p) } else { None }).collect();
    assert_eq!(compile, vec![&expected_plan]);
    // The waypoints in millimetres, as the engine will read them.
    let Task::Waypoints { waypoints, .. } = &compile[0].vehicles[0].task else { panic!() };
    assert_eq!(
        waypoints.iter().map(|w| (w.pos.x_mm, w.pos.y_mm, w.pos.z_mm)).collect::<Vec<_>>(),
        [(100_000, 100_000, 100_000), (400_000, 100_000, 100_000), (400_000, 400_000, 100_000)]
    );
    let _ = AirPathId::new("loop");

    // ------------------------------------------------------------------ 3. the host runs it
    let manifest = RunManifest::compile(&world, &expected_plan, &registry).expect("the plan compiles");
    let mut engine = Engine::new(world.clone(), manifest).unwrap();
    engine.run_to_end();
    let data = RunData::new(RunRecord::from_engine(&engine));
    data.record.validate().unwrap();
    assert_eq!(data.record.manifest.plan, expected_plan);

    // ------------------------------------------------------------------ 4. replay
    let mut r = replay_harness(R::new(world, data));
    let position = |h: &mut Harness<'static, R>, tick: u64| -> (String, String) {
        h.get_by_label("Replay tick").set_value_accesskit(tick as f64);
        h.run();
        assert_eq!(h.state().cursor.tick, tick, "the scrubber moved the cursor through SeekTick");
        let pos = h.get_by_label_contains("drone-1: x ").value().expect("a position label");
        let mode = h.get_by_label_contains("drone-1 mode: ").value().expect("a mode label");
        (pos, mode)
    };
    let (p8, m8) = position(&mut r, 8);
    assert_eq!(p8, "drone-1: x 148.000 m y 100.000 m z 100.000 m");
    assert_eq!(m8, "drone-1 mode: moving");
    let (p9, _) = position(&mut r, 9);
    assert_eq!(p9, "drone-1: x 154.000 m y 100.000 m z 100.000 m");
    for tick in 9..=24 {
        let (pos, mode) = position(&mut r, tick);
        assert_eq!(pos, p9, "tick {tick}: the drone holds position during the outage");
        if tick >= 10 {
            assert_eq!(mode, "drone-1 mode: paused_outage", "tick {tick}");
        }
    }
    let (p25, m25) = position(&mut r, 25);
    assert_eq!(p25, "drone-1: x 160.000 m y 100.000 m z 100.000 m", "the first new position is at the restoration tick");
    assert_eq!(m25, "drone-1 mode: moving");

    // What the screen shows is what was recorded at that tick.
    for tick in [9u64, 17, 25, 33] {
        let rec = &r.state().data.record.states[tick as usize];
        let v = rec.vehicles.iter().find(|v| v.id.as_str() == "drone-1").unwrap();
        let [x, y, z] = crate::format::position_lines(v.pos);
        let (pos, _) = position(&mut r, tick);
        assert_eq!(pos, format!("drone-1: {x} {y} {z}"));
    }

    // The timeline shows the paused stretch and the outage, and no observation was captured in it.
    let model = super::replay::timeline_model(&r.state().data.view(0, false));
    assert_eq!(model.outages, vec![gor_analysis::Interval { start_tick: 10, end_tick: 25 }]);
    let lane = &model.lanes[0];
    let paused = lane.modes.iter().find(|m| m.mode == VehicleMode::PausedOutage).unwrap();
    assert_eq!((paused.start_tick, paused.end_tick), (10, 24));
    let captured: Vec<u64> = lane.captures.iter().map(|m| m.tick).collect();
    assert_eq!(captured, [0, 5, 25, 30, 35, 40], "no observations while paused (ticks 10, 15, 20)");
    assert!(r.state().run_actions.iter().all(|a| matches!(a, RunAction::SeekTick(_))), "the replay only asked to seek");
}
