//! Tests of the run screen: replay scrubber and timeline, dashboard, event log and metrics.

use super::RunAction;
use super::dashboard::*;
use super::event_log::{EventLogState, filter_events};
use super::replay::*;
use super::run_screen::{RunScreenInputs, RunTab, RunUiState, SavedRunEntry, run_exercise_screen};
use super::run_view::{RunData, RunView};
use super::testkit;
use crate::actions::UiAction;
use crate::relief::ReliefCache;
use crate::test_support::FakePlayback;
use crate::view::{ViewMode, ViewState};
use crate::view3d_panel::View3dPanelState;
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gor_analysis::{MetricId, evidence};
use gor_core::event::EventKind;
use gor_core::ids::{RunId, VehicleId};
use gor_core::snapshot::VehicleMode;
use gor_core::world::World;
use gor_profiles::ProfileRegistry;
use gor_sim::Task;
use std::sync::Arc;

pub(super) struct R {
    pub world: Arc<World>,
    pub data: RunData,
    pub cursor: ReplayCursor,
    pub ui: RunUiState,
    pub view: ViewState,
    pub relief: ReliefCache,
    pub playback: FakePlayback,
    pub view3d: View3dPanelState,
    pub saved: Vec<SavedRunEntry>,
    pub run_actions: Vec<RunAction>,
    pub ui_actions: Vec<UiAction>,
}

impl R {
    pub fn new(world: Arc<World>, data: RunData) -> Self {
        let duration = data.record.states.len() as u64 - 1;
        Self {
            world,
            data,
            cursor: ReplayCursor::default(),
            ui: RunUiState::default(),
            view: ViewState { mode: ViewMode::TwoD, ..ViewState::default() },
            relief: ReliefCache::default(),
            playback: FakePlayback { tick: duration, duration, tick_ms: 1_000, paused: true, finished: true, tpf: 1 },
            view3d: View3dPanelState::default(),
            saved: Vec::new(),
            run_actions: Vec::new(),
            ui_actions: Vec::new(),
        }
    }
    pub fn f1() -> Self {
        R::new(testkit::world(), testkit::f1_data())
    }
    pub fn busy() -> Self {
        R::new(testkit::world_rev(&["seg-c"], Some("after-storm")), testkit::busy_data())
    }
    pub fn final_tick(&self) -> u64 {
        self.data.record.states.len() as u64 - 1
    }
}

/// A host stand-in: applies the cursor and filter actions the way the real host does.
pub(super) fn harness(r: R) -> Harness<'static, R> {
    testkit::builder(vec2(1600.0, 900.0)).build_ui_state(
        |ui, r: &mut R| {
            let run = r.data.view(r.cursor.tick, r.cursor.playing);
            let inputs = RunScreenInputs { world: &r.world, run: &run, playback: &r.playback, view3d: &r.view3d, saved_runs: &r.saved };
            let out = run_exercise_screen(ui, &inputs, &mut r.view, &mut r.relief, &mut r.ui);
            let final_tick = run.final_tick();
            for a in &out.run {
                r.cursor.apply(a, final_tick);
                r.ui.apply(a);
            }
            for a in &out.ui {
                r.view.apply(a);
            }
            r.run_actions.extend(out.run);
            r.ui_actions.extend(out.ui);
        },
        r,
    )
}

fn view_of(r: &R, tick: u64) -> RunView<'_> {
    r.data.view(tick, false)
}

fn undelivered_data() -> RunData {
    // Outage [10, 30) over a 25-tick run: everything queued is still on board at the end.
    let w = testkit::world();
    let mut registry = ProfileRegistry::new();
    let eq = testkit::assignment(&mut registry, &testkit::equipment(5, 2), "eq-1", None, Task::Stationary);
    let p = testkit::plan(&w, 25, vec![eq], vec![testkit::outage("outage-1", 10, 30)]);
    testkit::data_of(&testkit::run_to_end(&w, &registry, &p))
}

#[test]
fn renders_three_frames_at_1600_by_900_and_rendering_asks_for_nothing() {
    for r in [R::f1(), R::busy()] {
        let mut h = harness(r);
        h.run_steps(3);
        assert!(h.state().run_actions.is_empty(), "{:?}", h.state().run_actions);
        assert!(h.state().ui_actions.is_empty(), "{:?}", h.state().ui_actions);
        h.get_by_label(gor_core::INDICATIVE_LABEL);
        h.get_by_label(gor_core::FICTIONAL_LOCATION_LABEL);
        for mode in ViewMode::ALL {
            h.state_mut().view.mode = mode;
            h.run_steps(3);
            h.get_by_label(gor_core::INDICATIVE_LABEL);
        }
    }
}

#[test]
fn small_windows_do_not_panic() {
    let mut h = testkit::builder(vec2(640.0, 420.0)).build_ui_state(
        |ui, r: &mut R| {
            let run = r.data.view(r.cursor.tick, r.cursor.playing);
            let inputs = RunScreenInputs { world: &r.world, run: &run, playback: &r.playback, view3d: &r.view3d, saved_runs: &r.saved };
            let _ = run_exercise_screen(ui, &inputs, &mut r.view, &mut r.relief, &mut r.ui);
        },
        R::busy(),
    );
    h.run_steps(3);
}

// ---------------------------------------------------------------------------
// Dashboard
// ---------------------------------------------------------------------------

#[test]
fn dashboard_rows_show_capture_and_delivery_separately_for_f1() {
    let r = R::f1();
    let rows = dashboard_rows(&view_of(&r, 0));
    let table: Vec<(String, String, String, String)> =
        rows.iter().map(|r| (r.obs_id.clone(), r.capture_text.clone(), r.delivery_text.clone(), r.delay_text.clone())).collect();
    let row = |a: &str, b: &str, c: &str, d: &str| (a.to_string(), b.to_string(), c.to_string(), d.to_string());
    assert_eq!(
        table,
        vec![
            row("eq-1.obs-0000", "0 (00:00)", "0 (00:00)", "0"),
            row("eq-1.obs-0001", "5 (00:05)", "5 (00:05)", "0"),
            row("eq-1.obs-0002", "10 (00:10)", "25 (00:25)", "15"),
            row("eq-1.obs-0003", "15 (00:15)", "25 (00:25)", "10"),
            row("eq-1.obs-0004", "20 (00:20)", "lost: buffer full", "-"),
            row("eq-1.obs-0005", "25 (00:25)", "25 (00:25)", "0"),
        ]
    );
    let fates: Vec<DashFate> = rows.iter().map(|r| r.fate).collect();
    use DashFate::*;
    assert_eq!(fates, [Immediate, Immediate, Delayed, Delayed, Lost, Immediate]);
    assert_eq!(dashboard_summary_line(&rows), "6 captured \u{b7} 3 immediate \u{b7} 2 delayed \u{b7} 1 lost \u{b7} 0 undelivered");
    assert_eq!(rows[0].position_text, "0.000, 0.000, 0.000");
}

#[test]
fn the_dashboard_table_is_on_screen_with_the_summary_line() {
    let mut h = harness(R::f1());
    h.get_by_label("6 captured \u{b7} 3 immediate \u{b7} 2 delayed \u{b7} 1 lost \u{b7} 0 undelivered");
    h.get_by_label("lost: buffer full");
    assert_eq!(h.query_all_by_label("25 (00:25)").count(), 4, "three deliveries at 25 and the tick-25 capture");
    assert_eq!(h.query_all_by_label("10 (00:10)").count(), 1, "captured at 10, delivered at 25");
    h.get_by_label("eq-1.obs-0004");
    h.get_by_label("Sort by Captured at");
    // Clicking a row moves the cursor to its capture tick.
    h.get_by_label("Observation eq-1.obs-0003").click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::SeekTick(15)]);
    assert_eq!(h.state().cursor.tick, 15);
}

#[test]
fn undelivered_observations_say_not_delivered() {
    let r = R::new(testkit::world(), undelivered_data());
    let rows = dashboard_rows(&view_of(&r, 0));
    let texts: Vec<&str> = rows.iter().map(|r| r.delivery_text.as_str()).collect();
    assert_eq!(texts, ["0 (00:00)", "5 (00:05)", "not delivered", "not delivered", "lost: buffer full", "lost: buffer full"]);
    assert_eq!(rows[2].delay_text, "-");
    assert_eq!(dashboard_summary_line(&rows), "6 captured \u{b7} 2 immediate \u{b7} 0 delayed \u{b7} 2 lost \u{b7} 2 undelivered");
    let h = harness(r);
    assert_eq!(h.query_all_by_label("not delivered").count(), 2);
}

#[test]
fn sorting_by_column_and_reversing() {
    let r = R::f1();
    let mut rows = dashboard_rows(&view_of(&r, 0));
    let mut state = DashboardState::default();
    state.click_header(SortColumn::Delay);
    sort_rows(&mut rows, &state);
    let ids: Vec<&str> = rows.iter().map(|r| r.obs_id.as_str()).collect();
    assert_eq!(
        ids,
        ["eq-1.obs-0000", "eq-1.obs-0001", "eq-1.obs-0005", "eq-1.obs-0003", "eq-1.obs-0002", "eq-1.obs-0004"],
        "lost sorts last"
    );
    state.click_header(SortColumn::Delay);
    assert!(state.descending);
    sort_rows(&mut rows, &state);
    assert_eq!(rows[0].obs_id, "eq-1.obs-0004");
    state.click_header(SortColumn::Delivered);
    assert!(!state.descending, "a new column starts ascending");
    sort_rows(&mut rows, &state);
    assert_eq!(rows.last().unwrap().obs_id, "eq-1.obs-0004");

    // Through the UI: the header button reverses the same column.
    let mut h = harness(R::f1());
    h.get_by_label("Sort by Delay (ticks)").click();
    h.run();
    assert_eq!(h.state().ui.dashboard.sort, SortColumn::Delay);
    h.get_by_label("Sort by Delay (ticks)").click();
    h.run();
    assert!(h.state().ui.dashboard.descending);
}

#[test]
fn rows_at_the_scrubbed_tick_are_highlighted() {
    let r = R::f1();
    let at = |tick: u64| -> Vec<(String, RowWhen)> {
        dashboard_rows(&view_of(&r, tick)).into_iter().map(|r| (r.obs_id[r.obs_id.len() - 1..].to_string(), r.when)).collect()
    };
    use RowWhen::*;
    assert_eq!(at(25).iter().filter(|(_, w)| *w == AtCursor).map(|(i, _)| i.as_str()).collect::<Vec<_>>(), ["2", "3", "5"]);
    assert_eq!(
        at(10),
        [("0".into(), Past), ("1".into(), Past), ("2".into(), AtCursor), ("3".into(), Future), ("4".into(), Future), ("5".into(), Future)]
    );
    assert!(at(7).iter().all(|(_, w)| *w != AtCursor));
}

// ---------------------------------------------------------------------------
// Timeline and replay
// ---------------------------------------------------------------------------

#[test]
fn the_timeline_shades_the_outage_and_marks_every_observation_fate() {
    let r = R::f1();
    let model = timeline_model(&view_of(&r, 0));
    assert_eq!(model.final_tick, 25);
    assert_eq!(model.outages, vec![gor_analysis::Interval { start_tick: 10, end_tick: 25 }]);
    assert!(in_outage(&model, 10) && in_outage(&model, 24) && !in_outage(&model, 9) && !in_outage(&model, 25), "half-open [10, 25)");
    let lane = &model.lanes[0];
    assert_eq!(lane.vehicle, "eq-1");
    let captures: Vec<(u64, MarkerKind)> = lane.captures.iter().map(|m| (m.tick, m.kind)).collect();
    use MarkerKind::*;
    assert_eq!(captures, [(0, Captured), (5, Captured), (10, Queued), (15, Queued), (20, Lost), (25, Captured)]);
    let deliveries: Vec<(u64, u64)> = lane.deliveries.iter().map(|m| (m.tick, m.capture_tick)).collect();
    assert_eq!(deliveries, [(0, 0), (5, 5), (25, 10), (25, 15), (25, 25)], "flushed in capture order, then the new capture");
    assert!(lane.deliveries.iter().all(|m| m.kind == Delivered));
    // A stationary vehicle waits for the whole run.
    assert_eq!(lane.modes.len(), 1);
    assert_eq!(lane.modes[0].mode, VehicleMode::Waiting);
}

#[test]
fn mode_changes_are_coloured_segments_paused_blocked_exhausted() {
    let r = R::busy();
    let model = timeline_model(&view_of(&r, 0));
    let cam = model.lanes.iter().find(|l| l.vehicle == "cam-1").unwrap();
    let paused: Vec<_> = cam.modes.iter().filter(|m| m.mode == VehicleMode::PausedOutage).collect();
    assert_eq!(paused.len(), 1);
    assert_eq!((paused[0].start_tick, paused[0].end_tick), (20, 44), "paused for the outage [20, 45)");
    let rover = model.lanes.iter().find(|l| l.vehicle == "rover-1").unwrap();
    let blocked = rover.modes.iter().find(|m| m.mode == VehicleMode::Blocked).expect("the rover blocks at the closed segment");
    let first_blocked = r.data.metrics.vehicles.iter().find(|v| v.vehicle_id.as_str() == "rover-1").unwrap().first_blocked.clone().unwrap();
    assert_eq!(blocked.start_tick, first_blocked.tick);
    assert!(super::palette::is_notable_mode(VehicleMode::PausedOutage) && super::palette::is_notable_mode(VehicleMode::Blocked));
    assert!(super::palette::is_notable_mode(VehicleMode::Exhausted) && !super::palette::is_notable_mode(VehicleMode::Moving));
    // Every mode has its own colour except the two quiet ones, which share grey.
    let colours: std::collections::BTreeSet<_> = [
        VehicleMode::Moving,
        VehicleMode::Inspecting,
        VehicleMode::PausedOutage,
        VehicleMode::Blocked,
        VehicleMode::Exhausted,
        VehicleMode::Waiting,
    ]
    .iter()
    .map(|m| super::palette::mode_color(*m).to_array())
    .collect();
    assert_eq!(colours.len(), 6);
}

#[test]
fn tooltips_name_the_tick_the_service_and_what_happened_there() {
    let r = R::f1();
    let v = view_of(&r, 0);
    let model = timeline_model(&v);
    let t = timeline_tooltip(&v, &model, 10);
    assert!(t.starts_with("Tick 10 (00:10)"), "{t}");
    assert!(t.contains("Telemetry service: unavailable"), "{t}");
    assert!(t.contains("Scheduled outage [start, end) in effect"), "{t}");
    assert!(t.contains("eq-1.obs-0002 captured, held on board"), "{t}");
    let t = timeline_tooltip(&v, &model, 25);
    assert!(t.contains("Telemetry service: available") && !t.contains("Scheduled outage"), "{t}");
    assert!(t.contains("eq-1.obs-0002 delivered (captured at tick 10)"), "{t}");
    assert!(timeline_tooltip(&v, &model, 20).contains("eq-1.obs-0004 captured, lost (buffer full)"));
}

#[test]
fn clicking_the_timeline_seeks_to_the_tick_under_the_pointer() {
    let mut h = harness(R::f1());
    let strip = h.get_by_label(TIMELINE_LABEL).rect();
    let plot = plot_rect(strip);
    let x = tick_to_x(plot, 15, 25);
    assert_eq!(x_to_tick(plot, x, 25), 15, "the mapping round-trips");
    let pos = egui::pos2(x, strip.center().y);
    h.event(egui::Event::PointerMoved(pos));
    h.run();
    h.state_mut().run_actions.clear();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() });
    }
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::SeekTick(15)]);
    assert_eq!(h.state().cursor.tick, 15);
    h.get_by_label("Replay tick 15 / 25 (00:15)");
}

#[test]
fn the_scrubber_steps_jumps_and_plays_through_emitted_actions() {
    let mut h = harness(R::f1());
    h.get_by_label("Replay tick 0 / 25 (00:00)");
    assert!(h.get_by_label("Step back 1 tick").accesskit_node().is_disabled());
    h.get_by_label("Replay tick").set_value_accesskit(12.0);
    h.run();
    assert_eq!(h.state().cursor.tick, 12);
    h.get_by_label("Step forward 1 tick").click();
    h.run();
    assert_eq!(h.state().cursor.tick, 13);
    h.get_by_label("Step back 1 tick").click();
    h.run();
    assert_eq!(h.state().cursor.tick, 12);
    h.get_by_label("Next event").click();
    h.run();
    assert_eq!(h.state().cursor.tick, 15, "the next tick with an event after 12");
    h.get_by_label("Previous event").click();
    h.run();
    assert_eq!(h.state().cursor.tick, 10);
    h.state_mut().run_actions.clear();
    h.get_by_label("Play replay").click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::SetReplay(true)]);
    assert!(h.state().cursor.playing);
    h.get_by_label("Pause replay").click();
    h.run();
    assert!(!h.state().cursor.playing);
}

#[test]
fn playing_from_the_end_restarts_at_tick_zero() {
    let mut r = R::f1();
    r.cursor.tick = 25;
    let mut h = harness(r);
    h.state_mut().run_actions.clear();
    h.get_by_label("Play replay").click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::SeekTick(0), RunAction::SetReplay(true)]);
}

#[test]
fn the_cursor_applies_seek_and_play_and_stops_at_the_end() {
    let mut c = ReplayCursor::default();
    assert!(c.apply(&RunAction::SeekTick(40), 25));
    assert_eq!(c.tick, 25, "clamped to the recording");
    assert!(!c.apply(&RunAction::SaveRun, 25));
    c.apply(&RunAction::SeekTick(20), 25);
    c.apply(&RunAction::SetReplay(true), 25);
    c.advance(2, 25);
    assert_eq!((c.tick, c.playing), (22, true));
    c.advance(10, 25);
    assert_eq!((c.tick, c.playing), (25, false), "stops at the last tick");
    c.advance(1, 25);
    assert_eq!(c.tick, 25);
}

#[test]
fn the_revision_and_profile_versions_sit_beside_the_timeline() {
    let r = R::busy();
    let lines = run_input_lines(&view_of(&r, 0));
    assert_eq!(lines[0], "Scenario: test - Revision after-storm (base 00000000)");
    assert!(lines[1].starts_with("Profile versions: "), "{}", lines[1]);
    assert!(lines[1].contains("cam-1: ridge-camera-pause ("), "{}", lines[1]);
    assert!(lines[1].contains("rover-1: valley-rover-v1 ("), "{}", lines[1]);
    let h = harness(r);
    h.get_by_label("Scenario: test - Revision after-storm (base 00000000)");
    h.get_by_label_contains("cam-1: ridge-camera-pause (");
}

#[test]
fn vehicle_readouts_are_the_recorded_positions_at_the_cursor() {
    let r = R::busy();
    let at10 = vehicle_readouts(&view_of(&r, 10));
    let rover = r.data.record.states[10].vehicles.iter().find(|v| v.id.as_str() == "rover-1").unwrap();
    let [x, y, z] = crate::format::position_lines(rover.pos);
    assert!(at10.contains(&format!("rover-1: {x} {y} {z}")), "{at10:?}");
    assert!(vehicle_mode_lines(&view_of(&r, 10)).contains(&format!("rover-1 mode: {}", rover.mode.key())));
}

// ---------------------------------------------------------------------------
// Event log
// ---------------------------------------------------------------------------

fn open_tab(h: &mut Harness<'static, R>, tab: &str) {
    h.get_by_label(&format!("{tab} tab")).click();
    h.run();
}

#[test]
fn the_event_log_shows_sequence_numbers_filters_and_seeks() {
    let mut h = harness(R::f1());
    open_tab(&mut h, "Events");
    let total = h.state().data.record.events.len();
    h.get_by_label(&format!("{total} of {total} events"));
    h.get_by_label("Event #0 at tick 0");
    h.get_by_label("#0");
    h.get_by_label("run.started");
    // Text filter.
    set_filter(&mut h, "overflow");
    let want = h.state().data.record.events.iter().filter(|e| e.kind == EventKind::ObservationOverflow).count();
    assert_eq!(want, 1);
    h.get_by_label(&format!("{want} of {total} events"));
    h.get_by_label("buffer_full");
    h.get_by_label_contains("observation eq-1.obs-0004, captured 20");
    let seq = h.state().data.record.events.iter().find(|e| e.kind == EventKind::ObservationOverflow).unwrap().seq;
    h.state_mut().run_actions.clear();
    h.get_by_label(&format!("Event #{seq} at tick 20")).click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::SeekTick(20)]);
    assert_eq!(h.state().cursor.tick, 20);
}

fn set_filter(h: &mut Harness<'static, R>, text: &str) {
    h.get_by_label(super::event_log::FILTER_TEXT_LABEL).set_text_value_accesskit(text);
    h.run();
}

#[test]
fn kind_checkboxes_and_the_entity_combo_narrow_the_rows() {
    let r = R::f1();
    let events = &r.data.record.events;
    let mut st = EventLogState::default();
    assert_eq!(filter_events(events, &st).len(), events.len());
    st.kinds.insert(EventKind::ObservationDelivered);
    assert_eq!(filter_events(events, &st).len(), 5);
    st.kinds.insert(EventKind::ServiceRestored);
    assert_eq!(filter_events(events, &st).len(), 6);
    st.entity = Some("service:telemetry".into());
    assert_eq!(filter_events(events, &st).len(), 1, "kind and entity both apply");
    st.entity = None;
    st.kinds.clear();
    st.text = "flushed 25".into();
    assert_eq!(filter_events(events, &st).len(), 2, "every word must match: the two flushed deliveries");

    let mut h = harness(R::f1());
    open_tab(&mut h, "Events");
    h.get_by_label("Kind observation.delivered").click();
    h.run();
    let total = h.state().data.record.events.len();
    h.get_by_label(&format!("5 of {total} events"));
    h.get_by_label("All kinds").click();
    h.run();
    assert!(h.state().ui.events.kinds.is_empty());
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Entity").click();
    h.run();
    h.get_by_role(egui::accesskit::Role::ListBox).get_by_label("service:telemetry").click();
    h.run();
    h.get_by_label(&format!("2 of {total} events"));
}

#[test]
fn a_pushed_filter_narrows_the_log_and_can_be_cleared() {
    let mut h = harness(R::f1());
    open_tab(&mut h, "Events");
    let ev = evidence(&h.state().data.record, None, MetricId::DelayedObservations);
    h.state_mut().ui.apply(&RunAction::Filter(ev.event_filter.clone()));
    h.run();
    let n = ev.event_seqs.len();
    let total = h.state().data.record.events.len();
    h.get_by_label(&format!("{n} of {total} events"));
    h.get_by_label("Show all events").click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::ClearFilter]);
    h.get_by_label(&format!("{total} of {total} events"));
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

#[test]
fn clicking_a_metric_pushes_its_evidence_filter_and_moves_the_cursor() {
    let mut h = harness(R::f1());
    open_tab(&mut h, "Metrics");
    let expected = evidence(&h.state().data.record, None, MetricId::DelayedObservations);
    assert_eq!(expected.cursor_tick, 25);
    h.state_mut().run_actions.clear();
    h.get_by_label("Metric: Delayed observations").click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::Filter(expected.event_filter.clone()), RunAction::SeekTick(expected.cursor_tick)]);
    assert_eq!(h.state().cursor.tick, expected.cursor_tick);
    // The event log now shows exactly the evidence.
    assert_eq!(h.state().ui.tab, RunTab::Events);
    let seqs: Vec<u64> = filter_events(&h.state().data.record.events, &h.state().ui.events).iter().map(|e| e.seq).collect();
    assert_eq!(seqs, expected.event_seqs);
    h.get_by_label("Showing only the events behind Delayed observations.");
    let total = h.state().data.record.events.len();
    h.get_by_label(&format!("{} of {total} events", expected.event_seqs.len()));
}

#[test]
fn metric_rows_cover_the_brief_and_every_row_is_clickable() {
    let r = R::busy();
    let rows = super::metrics_panel::metric_rows(&r.data.metrics);
    let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
    for want in [
        "Completed inspections",
        "Unfinished inspections",
        "Battery use (cam-1)",
        "Battery use (eq-1)",
        "Battery use (rover-1)",
        "Unavailable-service time",
        "Delayed observations",
        "Undelivered observations",
        "Overflow observations",
        "First blocked (rover-1)",
    ] {
        assert!(labels.contains(&want), "{want} missing from {labels:?}");
    }
    let results = r.data.view(0, false).results.unwrap();
    for row in &rows {
        let (actions, description) = super::metrics_panel::evidence_actions(&results, row);
        let ev = evidence(results.record, row.vehicle.as_ref(), row.metric);
        assert_eq!(actions, vec![RunAction::Filter(ev.event_filter), RunAction::SeekTick(ev.cursor_tick)], "{}", row.label);
        assert_eq!(description, ev.description);
    }
    // Per-vehicle evidence is scoped to the vehicle.
    let rover = VehicleId::new("rover-1").unwrap();
    let battery = rows.iter().find(|r| r.metric == MetricId::BatteryUse && r.vehicle.as_ref() == Some(&rover)).unwrap();
    assert!(battery.value.ends_with(" Wh)"), "{}", battery.value);
}

#[test]
fn metrics_say_no_assigned_inspections_instead_of_a_ratio() {
    let mut h = harness(R::f1());
    open_tab(&mut h, "Metrics");
    assert_eq!(h.query_all_by_label("no assigned inspections").count(), 2, "completed and unfinished");
    h.get_by_label_contains("15 ticks (");
    let mut busy = harness(R::busy());
    open_tab(&mut busy, "Metrics");
    busy.get_by_label_contains("of 4");
}

#[test]
fn a_run_still_being_computed_has_no_metrics_yet() {
    let w = testkit::world();
    let mut registry = ProfileRegistry::new();
    let eq = testkit::assignment(&mut registry, &testkit::equipment(5, 2), "eq-1", None, Task::Stationary);
    let p = testkit::plan(&w, 25, vec![eq], vec![testkit::outage("outage-1", 10, 25)]);
    let manifest = gor_sim::RunManifest::compile(&w, &p, &registry).unwrap();
    struct L {
        world: Arc<World>,
        engine: gor_sim::Engine,
        ui: RunUiState,
        view: ViewState,
        relief: ReliefCache,
        playback: FakePlayback,
        view3d: View3dPanelState,
    }
    let mut engine = gor_sim::Engine::new(Arc::clone(&w), manifest).unwrap();
    for _ in 0..12 {
        engine.advance().unwrap();
    }
    let l = L {
        world: w,
        engine,
        ui: RunUiState { tab: RunTab::Metrics, ..RunUiState::default() },
        view: ViewState { mode: ViewMode::TwoD, ..ViewState::default() },
        relief: ReliefCache::default(),
        playback: FakePlayback { tick: 12, duration: 25, tick_ms: 1_000, paused: false, finished: false, tpf: 1 },
        view3d: View3dPanelState::default(),
    };
    let mut h = testkit::builder(vec2(1600.0, 900.0)).build_ui_state(
        |ui, l: &mut L| {
            let run = RunView::live(&l.engine, l.engine.tick(), false);
            let inputs = RunScreenInputs { world: &l.world, run: &run, playback: &l.playback, view3d: &l.view3d, saved_runs: &[] };
            let _ = run_exercise_screen(ui, &inputs, &mut l.view, &mut l.relief, &mut l.ui);
        },
        l,
    );
    h.run_steps(2);
    h.get_by_label("Metrics appear when the run has finished.");
    assert!(h.get_by_label("Save run").accesskit_node().is_disabled(), "a run in progress cannot be saved");
    h.get_by_label("Replay tick 12 / 12 (00:12)");
}

#[test]
fn save_and_open_run_are_emitted_by_the_top_bar() {
    let mut r = R::f1();
    r.saved.push(SavedRunEntry { id: RunId::new("run-7").unwrap(), label: "Outage run (25 ticks)".into() });
    let mut h = harness(r);
    h.get_by_label("Save run").click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::SaveRun]);
    h.state_mut().run_actions.clear();
    h.get_by_label("Open saved run").click();
    h.run();
    h.get_by_label("Outage run (25 ticks)").click();
    h.run();
    assert_eq!(h.state().run_actions, vec![RunAction::OpenRun(RunId::new("run-7").unwrap())]);
}

#[test]
fn the_canvas_shows_the_recorded_snapshot_at_the_cursor() {
    let r = R::busy();
    let at = |tick: u64| r.data.view(tick, false).snapshot().unwrap().digest();
    assert_ne!(at(10), at(60), "different ticks record different states");
    assert_eq!(r.data.view(10_000, false).cursor(), r.data.record.states.len() as u64 - 1, "a cursor past the end is clamped");
    assert_eq!(r.data.view(10_000, false).snapshot().unwrap().tick, r.final_tick());
    // The inspector tab shows the selected vehicle at the cursor tick.
    let mut r = R::busy();
    r.cursor.tick = 30;
    r.view.selection = Some(gor_core::snapshot::Selection::Vehicle(VehicleId::new("rover-1").unwrap()));
    let mut h = harness(r);
    open_tab(&mut h, "Inspector");
    assert!(h.query_all_by_label("Vehicle rover-1").count() >= 1);
}

#[test]
fn view_mode_and_playback_actions_pass_through_as_ui_actions() {
    let mut h = harness(R::f1());
    h.get_by_label("Split").click();
    h.run();
    assert!(h.state().ui_actions.contains(&UiAction::SetView(ViewMode::Split)));
    h.state_mut().ui_actions.clear();
    h.get_by_label("Reset").click();
    h.run();
    assert_eq!(h.state().ui_actions, vec![UiAction::Reset]);
}

#[test]
fn the_layout_at_1600_by_900_keeps_every_region_usable_and_on_screen() {
    let mut h = harness(R::busy());
    h.run_steps(4);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1600.0, 900.0));
    let canvas = h.state().view.canvas_rect.expect("the canvas is drawn");
    assert!(canvas.width() > 500.0 && canvas.height() > 250.0, "{canvas:?}");
    let strip = h.get_by_label(TIMELINE_LABEL).rect();
    assert!(screen.contains_rect(strip), "{strip:?}");
    assert!(strip.width() > 700.0 && strip.min.y >= canvas.max.y - 1.0, "the timeline sits under the map: {strip:?} vs {canvas:?}");
    let header = h.get_by_label("Sort by Captured at").rect();
    assert!(
        screen.contains_rect(header) && header.min.x >= canvas.max.x - 1.0,
        "the dashboard is beside the map: {header:?} vs {canvas:?}"
    );
    let slider = h.get_by_label(SCRUBBER_LABEL).rect();
    assert!(screen.contains_rect(slider) && slider.width() > 100.0, "{slider:?}");
}
