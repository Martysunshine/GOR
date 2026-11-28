//! Tests of the run-setup screen and the waypoint overlay.

use super::RunAction;
use super::plan_draft::{AirSource, RunSetupState, WaypointDraft};
use super::profiles_screen::version_label;
use super::run_setup_screen::{SetupContext, run_setup_screen};
use super::testkit;
use crate::relief::ReliefCache;
use crate::view::{Camera2d, ViewState};
use egui::{Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gor_core::ids::{PlanId, ProfileId, StopId};
use gor_core::snapshot::MotionKind;
use gor_core::world::World;
use gor_profiles::{ProfileDraft, ProfileRegistry, builtin_profiles};
use gor_sim::{PlanError, RunPlan, Task, VehicleAssignment, Weather};
use std::sync::Arc;

pub(super) struct S {
    pub world: Arc<World>,
    pub registry: ProfileRegistry,
    pub drafts: Vec<(String, ProfileDraft)>,
    pub plan_errors: Vec<PlanError>,
    pub state: RunSetupState,
    pub view: ViewState,
    pub relief: ReliefCache,
    pub actions: Vec<RunAction>,
}

impl S {
    pub fn new() -> Self {
        // A fixed camera with 1 m per point, so a click position maps to exact metres.
        let view = ViewState { camera: Camera2d::new([500.0, 300.0], 1.0), fit_pending: false, ..ViewState::default() };
        Self {
            world: testkit::world(),
            registry: ProfileRegistry::with_builtins(),
            drafts: Vec::new(),
            plan_errors: Vec::new(),
            state: RunSetupState::default(),
            view,
            relief: ReliefCache::default(),
            actions: Vec::new(),
        }
    }
}

pub(super) fn harness(s: S) -> Harness<'static, S> {
    testkit::builder(vec2(1600.0, 900.0)).build_ui_state(
        |ui, s: &mut S| {
            let ctx = SetupContext { world: &s.world, registry: &s.registry, drafts: &s.drafts, plan_errors: &s.plan_errors };
            let a = run_setup_screen(ui, &ctx, &mut s.state, &mut s.view, &mut s.relief);
            s.actions.extend(a);
        },
        s,
    )
}

pub(super) fn set_text(h: &mut Harness<'static, S>, label: &str, text: &str) {
    h.get_by_label(label).set_text_value_accesskit(text);
    h.run();
}

pub(super) fn choose(h: &mut Harness<'static, S>, combo: &str, item: &str) {
    h.get_by_label(combo).click();
    h.run();
    h.get_by_label(item).click();
    h.run();
}

/// Screen position of an exercise point in metres on the canvas.
pub(super) fn screen_of(h: &Harness<'static, S>, x_m: f64, y_m: f64) -> Pos2 {
    let rect = h.state().view.canvas_rect.expect("the canvas has been drawn");
    h.state().view.camera.to_screen(rect, x_m, y_m)
}

pub(super) fn click_at(h: &mut Harness<'static, S>, pos: Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() });
    }
    h.run();
}

pub(super) fn camera_hash() -> String {
    builtin_profiles()[0].content_hash()
}

pub(super) fn rover_hash() -> String {
    builtin_profiles()[1].content_hash()
}

/// Add a vehicle through the form.
pub(super) fn add_vehicle(h: &mut Harness<'static, S>, id: &str, name: &str, motion: Option<&str>) {
    set_text(h, "New vehicle ID", id);
    set_text(h, "New vehicle name", name);
    if let Some(m) = motion {
        choose(h, "New vehicle motion", m);
    }
    h.get_by_label("Add vehicle").click();
    h.run();
}

#[test]
fn renders_three_frames_at_1600_by_900_without_actions() {
    let mut s = S::new();
    s.state.add_id = "drone-1".into();
    s.state.add_name = "Ridge camera".into();
    s.state.add_vehicle(&s.world);
    s.state.add_outage();
    s.plan_errors.push(PlanError::new("vehicles[0].profile_hash", "no profile version with hash 'x' is in the registry"));
    let mut h = harness(s);
    h.run_steps(3);
    assert!(h.state().actions.is_empty(), "rendering alone asks for nothing: {:?}", h.state().actions);
    h.get_by_label(gor_core::INDICATIVE_LABEL);
    h.get_by_label("Scenario revision: Baseline");
    h.get_by_label_contains("Exercise: Test Ridge");
}

#[test]
fn the_form_without_vehicles_cannot_run_and_says_why() {
    let mut h = harness(S::new());
    assert!(h.get_by_label("Run").accesskit_node().is_disabled());
    h.get_by_label("add at least one vehicle");
    h.get_by_label("Cannot run yet: 1 problem to fix.");
    assert!(h.query_by_label("Other problems").is_none(), "the problem is shown under the Vehicles heading");
    h.get_by_label("Run").click();
    h.run();
    assert!(h.state().actions.is_empty());
}

#[test]
fn adding_a_vehicle_validates_its_id_and_emits_plan_edited() {
    let mut h = harness(S::new());
    assert!(h.get_by_label("Add vehicle").accesskit_node().is_disabled());
    set_text(&mut h, "New vehicle ID", "Drone 1");
    h.get_by_label_contains("may only contain a-z");
    set_text(&mut h, "New vehicle ID", "drone-1");
    set_text(&mut h, "New vehicle name", "Ridge camera");
    assert!(!h.get_by_label("Add vehicle").accesskit_node().is_disabled());
    h.state_mut().actions.clear();
    h.get_by_label("Add vehicle").click();
    h.run();
    assert_eq!(h.state().state.vehicles.len(), 1);
    assert_eq!(h.state().state.vehicles[0].id, "drone-1");
    assert!(h.state().actions.contains(&RunAction::PlanEdited));
    h.get_by_label("Vehicle 1: drone-1");
    // The same ID cannot be added twice.
    set_text(&mut h, "New vehicle ID", "drone-1");
    h.get_by_label("a vehicle with this ID is already in the run");
    assert!(h.get_by_label("Add vehicle").accesskit_node().is_disabled());
}

#[test]
fn the_profile_combo_offers_only_stored_runnable_versions_of_the_vehicles_motion() {
    let mut s = S::new();
    s.drafts.push(("blank".into(), ProfileDraft::new_unknown("blank", "Blank")));
    s.drafts.push(("ok".into(), ProfileDraft::from_profile(&builtin_profiles()[0])));
    let mut broken = builtin_profiles()[0].clone();
    broken.battery_mwh = 0;
    s.registry.add(broken);
    let mut h = harness(s);
    add_vehicle(&mut h, "drone-1", "Ridge camera", None);
    h.get_by_label("Vehicle 1 profile").click();
    h.run();
    let camera = builtin_profiles()[0].content_hash();
    h.get_by_label(&version_label(&ProfileId::new("ridge-camera-v1").unwrap(), 1, &camera));
    assert!(h.query_by_label_contains("valley-rover-v1").is_none(), "a ground profile does not fit an aerial vehicle");
    assert!(h.query_by_label_contains("ridge-camera-v1 v2").is_none(), "an unrunnable stored version is not offered");
    h.get_by_label("2 saved drafts are not offered: only stored profile versions can run.");
    h.get_by_label("1 of them has 'unknown' characteristics and cannot run until filled in.");
}

#[test]
fn clicking_the_map_places_waypoints_in_exact_millimetres_and_handles_move_them() {
    let mut h = harness(S::new());
    add_vehicle(&mut h, "drone-1", "Ridge camera", None);
    h.run();
    // Clicks on the map do nothing until placing is switched on.
    let pos = screen_of(&h, 300.0, 300.0);
    h.state_mut().actions.clear();
    click_at(&mut h, pos);
    assert!(h.state().state.vehicles[0].aerial.waypoints.is_empty());
    assert!(!h.state().actions.contains(&RunAction::PlanEdited));

    h.get_by_label("Vehicle 1: place waypoints on the map").click();
    h.run();
    assert_eq!(h.state().state.placing, Some(0));
    // The default clearance is 60 m above the ground under the click (the test ground is x / 100 metres high).
    h.get_by_label("New waypoint clearance above ground (m)");
    assert_eq!(h.state().state.new_waypoint_clearance_m, "60");
    h.state_mut().actions.clear();
    for (x, y) in [(100.0, 100.0), (400.0, 100.0), (400.0, 400.0)] {
        let pos = screen_of(&h, x, y);
        click_at(&mut h, pos);
    }
    let w = &h.state().state.vehicles[0].aerial.waypoints;
    let placed: Vec<(String, String, String)> = w.iter().map(|w| (w.x_m.clone(), w.y_m.clone(), w.z_m.clone())).collect();
    assert_eq!(
        placed,
        vec![
            ("100".to_string(), "100".to_string(), "61".to_string()),
            ("400".to_string(), "100".to_string(), "64".to_string()),
            ("400".to_string(), "400".to_string(), "64".to_string()),
        ]
    );
    assert_eq!(h.state().actions.iter().filter(|a| **a == RunAction::PlanEdited).count(), 3);
    h.get_by_label("Vehicle 1 waypoint 3 x (m)");
    assert_eq!(h.get_by_label("Vehicle 1 waypoint 2 x (m)").value().as_deref(), Some("400"));

    // Drag waypoint 1 from (100, 100) to (150.25, 120.5).
    let from = screen_of(&h, 100.0, 100.0);
    let to = screen_of(&h, 150.25, 120.5);
    h.event(egui::Event::PointerMoved(from));
    h.run();
    h.drag_at(from);
    h.run();
    h.event(egui::Event::PointerMoved(from + (to - from) * 0.5));
    h.run();
    h.event(egui::Event::PointerMoved(to));
    h.run();
    h.drop_at(to);
    h.run();
    let first = &h.state().state.vehicles[0].aerial.waypoints[0];
    assert_eq!((first.x_m.as_str(), first.y_m.as_str()), ("150.25", "120.5"), "the handle moved the waypoint; the height is kept");
    assert_eq!(first.z_m, "61");
    // The ground under the waypoint is shown beside its height field.
    assert_eq!(h.query_all_by_label("ground 4.0 m").count(), 2, "waypoints 2 and 3 are at x = 400 m");
    // Panning (a drag on empty map) still works underneath the overlay.
    let before = h.state().view.camera.centre_m;
    let a = screen_of(&h, 600.0, 500.0);
    h.event(egui::Event::PointerMoved(a));
    h.run();
    h.drag_at(a);
    h.run();
    h.event(egui::Event::PointerMoved(a + vec2(40.0, 30.0)));
    h.run();
    h.drop_at(a + vec2(40.0, 30.0));
    h.run();
    assert_ne!(h.state().view.camera.centre_m, before, "a drag still pans the map");
    assert_eq!(h.state().state.vehicles[0].aerial.waypoints.len(), 3, "and does not add a waypoint");
}

#[test]
fn waypoints_can_be_reordered_and_deleted() {
    let mut s = S::new();
    s.state.add_id = "drone-1".into();
    s.state.add_name = "Ridge camera".into();
    s.state.add_vehicle(&s.world);
    s.state.vehicles[0].aerial.waypoints =
        vec![WaypointDraft::at_mm(1_000, 0, "10"), WaypointDraft::at_mm(2_000, 0, "10"), WaypointDraft::at_mm(3_000, 0, "10")];
    let mut h = harness(s);
    assert!(h.get_by_label("Vehicle 1: move waypoint 1 up").accesskit_node().is_disabled());
    h.get_by_label("Vehicle 1: move waypoint 1 down").click();
    h.run();
    let xs =
        |h: &Harness<'static, S>| -> Vec<String> { h.state().state.vehicles[0].aerial.waypoints.iter().map(|w| w.x_m.clone()).collect() };
    assert_eq!(xs(&h), ["2", "1", "3"]);
    h.get_by_label("Vehicle 1: delete waypoint 2").click();
    h.run();
    assert_eq!(xs(&h), ["2", "3"]);
}

#[test]
fn bad_waypoint_text_is_an_error_beside_that_waypoint_and_blocks_run() {
    let mut s = S::new();
    s.state.add_id = "drone-1".into();
    s.state.add_name = "Ridge camera".into();
    s.state.add_vehicle(&s.world);
    s.state.vehicles[0].profile_hash = Some(camera_hash());
    s.state.vehicles[0].aerial.waypoints = vec![WaypointDraft::at_mm(1_000, 0, "10"), WaypointDraft::at_mm(2_000, 0, "10")];
    let mut h = harness(s);
    assert!(!h.get_by_label("Run").accesskit_node().is_disabled());
    set_text(&mut h, "Vehicle 1 waypoint 2 x (m)", "abc");
    let field = h.get_by_label("Vehicle 1 waypoint 2 x (m)").rect();
    let err = h.get_by_label_contains("x 'abc' is not a number of metres").rect();
    assert!(err.min.y >= field.max.y - 1.0 && err.min.y - field.max.y < 40.0, "directly under that waypoint's row: {err:?} vs {field:?}");
    assert!(h.get_by_label("Run").accesskit_node().is_disabled());
    set_text(&mut h, "Vehicle 1 waypoint 2 x (m)", "2000");
    assert!(!h.get_by_label("Run").accesskit_node().is_disabled());
}

#[test]
fn an_underground_waypoint_shows_its_ground_and_its_error_and_blocks_run() {
    // The test ground is x / 100 metres high: 2 m at x = 200 m.
    let mut s = S::new();
    s.state.add_id = "drone-1".into();
    s.state.add_name = "Ridge camera".into();
    s.state.add_vehicle(&s.world);
    s.state.vehicles[0].profile_hash = Some(camera_hash());
    s.state.vehicles[0].aerial.waypoints = vec![WaypointDraft::at_mm(100_000, 0, "50"), WaypointDraft::at_mm(200_000, 0, "-61")];
    let mut h = harness(s);
    h.get_by_label("ground 2.0 m");
    h.get_by_label("flies 63.0 m underground");
    let field = h.get_by_label("Vehicle 1 waypoint 2 height (m, absolute)").rect();
    let warn = h.get_by_label("flies 63.0 m underground").rect();
    assert!((warn.center().y - field.center().y).abs() < 20.0 && warn.min.x >= field.max.x - 1.0, "beside the field: {warn:?} vs {field:?}");
    h.get_by_label_contains("waypoint 2 flies 63.0 m underground (ground there is 2.0 m)");
    assert!(h.get_by_label("Run").accesskit_node().is_disabled());
    set_text(&mut h, "Vehicle 1 waypoint 2 height (m, absolute)", "50");
    assert!(h.query_by_label("flies 63.0 m underground").is_none(), "the stale warning clears");
    assert!(!h.get_by_label("Run").accesskit_node().is_disabled());
    set_text(&mut h, "Vehicle 1 waypoint 2 height (m, absolute)", "10");
    h.get_by_label_contains("only 8.0 m above ground");
    assert!(!h.get_by_label("Run").accesskit_node().is_disabled(), "low but above ground is a warning, not an error");
}

#[test]
fn outages_are_half_open_intervals_with_automatic_ids_and_validated_order() {
    let mut s = S::new();
    s.state.add_outage();
    let mut h = harness(s);
    h.get_by_label("outage-1");
    h.get_by_label(super::plan_draft::HALF_OPEN_NOTE);
    set_text(&mut h, "Outage 1 start tick", "25");
    set_text(&mut h, "Outage 1 end tick", "10");
    let end = h.get_by_label("Outage 1 end tick").rect();
    let err = h.get_by_label_contains("the end tick must be after the start tick").rect();
    assert!(err.min.x >= end.max.x - 1.0 && (err.center().y - end.center().y).abs() < 20.0, "{err:?} vs {end:?}");
    set_text(&mut h, "Outage 1 start tick", "10");
    set_text(&mut h, "Outage 1 end tick", "25");
    h.get_by_label("[10, 25)");
    assert!(h.query_by_label_contains("the end tick must be after").is_none());
    h.get_by_label("Schedule telemetry outage").click();
    h.run();
    h.get_by_label("outage-2");
    h.get_by_label("Remove outage 1").click();
    h.run();
    assert_eq!(h.state().state.outages.len(), 1);
    assert_eq!(h.state().state.outages[0].start, "", "the second outage is now the first, still blank");
}

#[test]
fn weather_rain_shows_its_documented_effect_and_duration_shows_minutes() {
    let mut h = harness(S::new());
    assert!(h.query_by_label_contains("rain lengthens").is_none());
    h.get_by_label("Weather: Rain").click();
    h.run();
    assert_eq!(h.state().state.weather, Weather::Rain);
    h.get_by_label("Rain (fictional): rain lengthens inspection dwell by 1.5x, logged as a delay assumption");
    set_text(&mut h, "Duration (ticks)", "900");
    h.get_by_label("= 15 min");
    set_text(&mut h, "Tick length (ms)", "500");
    h.get_by_label("= 7 min 30 s");
    set_text(&mut h, "Seed", "x");
    h.get_by_label_contains("is not a seed");
}

/// The ground vehicle's plan, with the stops in checklist (travel) order.
#[test]
fn a_ground_vehicle_has_a_route_chainage_and_a_stops_checklist() {
    let mut h = harness(S::new());
    add_vehicle(&mut h, "rover-1", "Valley rover", Some("Ground, follows road"));
    assert_eq!(h.state().state.vehicles[0].motion, MotionKind::GroundRoad);
    h.state_mut().state.vehicles[0].profile_hash = Some(rover_hash());
    h.run();
    assert_eq!(h.get_by_label("Vehicle 1 start (km)").value().as_deref(), Some("0"));
    assert_eq!(h.get_by_label("Vehicle 1 end (km)").value().as_deref(), Some("1"), "the whole 1000 m road");
    set_text(&mut h, "Vehicle 1 end (km)", "1.5x");
    h.get_by_label_contains("end chainage");
    assert!(h.get_by_label("Run").accesskit_node().is_disabled());
    set_text(&mut h, "Vehicle 1 end (km)", "0.8");
    for stop in ["stop-3", "stop-0", "stop-1"] {
        h.get_by_label(&format!("Vehicle 1 stop {stop}")).click();
        h.run();
    }
    let ids: Vec<&str> = h.state().state.vehicles[0].ground.stops.iter().map(StopId::as_str).collect();
    assert_eq!(ids, ["stop-0", "stop-1", "stop-3"], "travel order, not click order");
    assert!(h.query_by_label("Vehicle 1 stop side-stop").is_none(), "only the stops on the chosen route");
    h.state_mut().actions.clear();
    h.get_by_label("Run").click();
    h.run();
    let [RunAction::CompilePlan(plan)] = h.state().actions.as_slice() else { panic!("{:?}", h.state().actions) };
    assert_eq!(
        plan.vehicles[0].task,
        Task::Road {
            route_id: gor_core::ids::RouteId::new("road").unwrap(),
            start_um: 0,
            end_um: 800_000_000,
            stops: ["stop-0", "stop-1", "stop-3"].iter().map(|s| StopId::new(*s).unwrap()).collect(),
        }
    );
}

#[test]
fn plan_errors_from_the_host_appear_beside_the_offending_field() {
    let mut s = S::new();
    for id in ["rover-1", "rover-2"] {
        s.state.add_id = id.into();
        s.state.add_name = id.into();
        s.state.add_motion = MotionKind::GroundRoad;
        s.state.add_vehicle(&s.world);
    }
    for v in &mut s.state.vehicles {
        v.profile_hash = Some(rover_hash());
        v.ground.end_km = "1".into();
    }
    let road_stops = ["stop-0", "stop-1", "stop-3"].map(|x| StopId::new(x).unwrap());
    s.state.vehicles[1].ground.stops = road_stops.to_vec();
    s.state.add_outage();
    s.state.outages[0].start = "10".into();
    s.state.outages[0].end = "25".into();
    s.state.add_outage();
    s.state.outages[1].start = "30".into();
    s.state.outages[1].end = "40".into();
    s.plan_errors = vec![
        PlanError::new("vehicles[1].task.stops[2]", "stop 'stop-3' is on route 'x', not on 'road'"),
        PlanError::new("events[1].start_tick", "host says the second outage starts too early"),
        PlanError::new("vehicles[0].depart_tick", "departs at tick 999, after the run ends"),
        PlanError::new("something.unknown", "a problem no field shows"),
    ];
    let mut h = harness(s);
    h.run_steps(2);

    let beside = |h: &Harness<'static, S>, field: &str, msg: &str| {
        let f = h.get_by_label(field).rect();
        let e = h.get_by_label_contains(msg).rect();
        assert!(e.min.x >= f.max.x - 1.0, "'{msg}' ({e:?}) is right of '{field}' ({f:?})");
        assert!((e.center().y - f.center().y).abs() <= 16.0, "'{msg}' ({e:?}) is on the row of '{field}' ({f:?})");
    };
    // `vehicles[1].task.stops[2]` is the third *checked* stop of the second vehicle: stop-3.
    beside(&h, "Vehicle 2 stop stop-3", "is on route 'x', not on 'road'");
    // ... and not beside the stop checked before it, nor the first vehicle's.
    let stop1 = h.get_by_label("Vehicle 2 stop stop-1").rect();
    let msg = h.get_by_label_contains("is on route 'x', not on 'road'").rect();
    assert!((msg.center().y - stop1.center().y).abs() > 8.0);
    // `events[1].start_tick` is the second outage's start field.
    beside(&h, "Outage 2 start tick", "host says the second outage starts too early");
    assert!(h.query_by_label_contains("the first").is_none());
    beside(&h, "Vehicle 1 departure tick", "departs at tick 999");
    // Whatever no field shows is still listed, never dropped.
    h.get_by_label("Other problems");
    h.get_by_label("something.unknown: a problem no field shows");
    // Editing clears nothing by itself (the host does, on PlanEdited), but is announced.
    h.state_mut().actions.clear();
    set_text(&mut h, "Seed", "7");
    assert!(h.state().actions.contains(&RunAction::PlanEdited));
}

#[test]
fn run_emits_compile_plan_with_the_exact_plan_for_an_authored_air_path() {
    let mut h = harness(S::new());
    add_vehicle(&mut h, "drone-1", "Ridge camera", None);
    h.get_by_label("Vehicle 1: authored air path").click();
    h.run();
    assert_eq!(h.state().state.vehicles[0].aerial.source, AirSource::Authored);
    // No path or profile chosen yet: two problems, Run is disabled.
    assert!(h.get_by_label("Run").accesskit_node().is_disabled());
    h.get_by_label("choose an authored air path");
    h.get_by_label("assign a profile version");
    choose(&mut h, "Vehicle 1 air path", "Loop (loop)");
    let label = version_label(&ProfileId::new("ridge-camera-v1").unwrap(), 1, &camera_hash());
    choose(&mut h, "Vehicle 1 profile", &label);
    // `loop` is closed: laps appear.
    set_text(&mut h, "Vehicle 1 laps", "2");
    set_text(&mut h, "Vehicle 1 departure tick", "5");
    set_text(&mut h, "Title", "Loop run");
    set_text(&mut h, "Duration (ticks)", "120");
    h.state_mut().actions.clear();
    h.get_by_label("Run").click();
    h.run();
    let expected = RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("run-1").unwrap(),
        title: "Loop run".into(),
        exercise: h.state().world.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: 120,
        seed: 1,
        weather: Weather::Clear,
        vehicles: vec![VehicleAssignment {
            vehicle_id: testkit::vid("drone-1"),
            name: "Ridge camera".into(),
            profile_id: ProfileId::new("ridge-camera-v1").unwrap(),
            profile_hash: camera_hash(),
            depart_tick: Some(5),
            task: Task::AirPath { path_id: gor_core::ids::AirPathId::new("loop").unwrap(), laps: 2 },
        }],
        events: vec![],
    };
    assert_eq!(h.state().actions, vec![RunAction::CompilePlan(expected.clone())]);
    // The host would accept it.
    gor_sim::RunManifest::compile(&h.state().world, &expected, &h.state().registry).unwrap();
}

#[test]
fn removing_a_vehicle_keeps_the_placing_index_consistent() {
    let mut s = S::new();
    for id in ["a-1", "b-2"] {
        s.state.add_id = id.into();
        s.state.add_name = id.into();
        s.state.add_vehicle(&s.world);
    }
    s.state.placing = Some(1);
    let mut h = harness(s);
    h.get_by_label("Remove vehicle 1").click();
    h.run();
    assert_eq!(h.state().state.vehicles.len(), 1);
    assert_eq!(h.state().state.vehicles[0].id, "b-2");
    assert_eq!(h.state().state.placing, Some(0));
    h.get_by_label("Remove vehicle 1").click();
    h.run();
    assert_eq!(h.state().state.placing, None);
}

#[test]
fn the_setup_layout_keeps_run_visible_and_the_map_usable() {
    let mut s = S::new();
    for id in ["a-1", "b-2", "c-3"] {
        s.state.add_id = id.into();
        s.state.add_name = id.into();
        s.state.add_vehicle(&s.world);
        s.state.vehicles.last_mut().unwrap().aerial.waypoints =
            vec![WaypointDraft::at_mm(1_000, 0, "10"), WaypointDraft::at_mm(2_000, 0, "10")];
    }
    let mut h = harness(s);
    h.run_steps(4);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1600.0, 900.0));
    let canvas = h.state().view.canvas_rect.expect("the map is drawn");
    assert!(canvas.width() > 500.0 && canvas.height() > 400.0, "{canvas:?}");
    let run = h.get_by_label("Run").rect();
    assert!(
        screen.contains_rect(run) && run.max.x <= canvas.min.x + 1.0,
        "Run stays visible beside the map even with a long form: {run:?}"
    );
}

#[test]
fn closed_loops_laps_dwell_and_waypoint_stops_flow_into_the_plan() {
    let mut s = S::new();
    s.state.add_id = "drone-1".into();
    s.state.add_name = "Ridge camera".into();
    s.state.add_vehicle(&s.world);
    s.state.vehicles[0].profile_hash = Some(camera_hash());
    s.state.vehicles[0].aerial.waypoints = vec![
        WaypointDraft::at_mm(100_000, 100_000, "50"),
        WaypointDraft::at_mm(140_000, 100_000, "50"),
        WaypointDraft::at_mm(140_000, 140_000, "50"),
    ];
    let mut h = harness(s);
    assert!(h.query_by_label("Vehicle 1 laps").is_none(), "laps only matter for a closed loop");
    h.get_by_label("Vehicle 1 closed loop").click();
    h.run();
    set_text(&mut h, "Vehicle 1 laps", "3");
    set_text(&mut h, "Vehicle 1 waypoint 2 dwell (ticks)", "4");
    choose(&mut h, "Vehicle 1 waypoint 2 stop", "Stop stop-0 (stop-0)");
    h.state_mut().actions.clear();
    h.get_by_label("Run").click();
    h.run();
    let [RunAction::CompilePlan(plan)] = h.state().actions.as_slice() else { panic!("{:?}", h.state().actions) };
    let Task::Waypoints { waypoints, closed, laps } = &plan.vehicles[0].task else { panic!("{:?}", plan.vehicles[0].task) };
    assert!(*closed);
    assert_eq!(*laps, 3);
    assert_eq!((waypoints[1].dwell_ticks, waypoints[1].stop_id.as_ref().map(StopId::as_str)), (4, Some("stop-0")));
    assert_eq!((waypoints[0].dwell_ticks, waypoints[0].stop_id.clone()), (0, None));
    gor_sim::RunManifest::compile(&h.state().world, plan, &h.state().registry).expect("the host accepts it");
}
