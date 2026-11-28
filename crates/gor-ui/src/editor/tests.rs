//! Editor tests: the reference exercise authored through emitted actions only,
//! validation beside fields, and every panel. A `Host` plays the desktop host.

use super::test_host::Host;
use super::glyphs::ARROW;
use super::*;
use crate::actions::UiAction;
use crate::playback::PlaybackStatus;
use crate::relief::ReliefCache;
use crate::test_support::{FakePlayback, fixture_snapshot, fixture_world};
use crate::view::{Camera2d, ViewMode, ViewState};
use crate::view3d_panel::View3dPanelState;
use egui::{Pos2, Rect, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gor_core::entity::{EntityKind, EntityStatus};
use gor_core::geom::PointMm;
use gor_core::ids::{CommandId, EntityId, SegmentId};
use gor_core::snapshot::{Selection, WorldSnapshot};
use gor_scenario::{EditCommand, validate_command};

struct App {
    host: Host,
    st: EditorState,
    view: ViewState,
    snapshot: WorldSnapshot,
    playback: FakePlayback,
    view3d: View3dPanelState,
    relief: ReliefCache,
    ui_log: Vec<UiAction>,
}

impl App {
    fn new(mode: ViewMode) -> Self {
        let host = Host::new();
        let snapshot = fixture_snapshot(&host.baseline);
        let view = ViewState {
            mode,
            camera: Camera2d::new([400.0, 350.0], 1.0),
            fit_pending: false,
            ..ViewState::default()
        };
        Self {
            host,
            st: EditorState::default(),
            view,
            snapshot,
            playback: FakePlayback::paused_at_1(),
            view3d: View3dPanelState::default(),
            relief: ReliefCache::default(),
            ui_log: Vec::new(),
        }
    }
}

fn screen_harness(app: App) -> Harness<'static, App> {
    Harness::builder().with_size(vec2(1600.0, 900.0)).with_context_setup(crate::theme::apply).build_ui_state(
        |ui, a: &mut App| {
            let App { host, st, view, snapshot, playback, view3d, relief, .. } = &mut *a;
            let playback: &dyn PlaybackStatus = playback;
            let (ui_actions, editor_actions) = host.with_view(|ev| {
                editor_exercise_screen(ui, ev.world, snapshot, playback, view, view3d, relief, ev, st)
            });
            for u in ui_actions {
                a.view.apply(&u);
                a.ui_log.push(u);
            }
            for e in editor_actions {
                a.host.handle(e, &mut a.st);
            }
        },
        app,
    )
}

fn tool_app(tool: EditorTool) -> Harness<'static, App> {
    let mut app = App::new(ViewMode::TwoD);
    app.st.tool = tool;
    let mut h = screen_harness(app);
    h.run_steps(3);
    h
}

fn button(h: &mut Harness<'_, App>, name: &str) {
    h.get_by_label(name).click();
    h.run();
}

fn press(h: &Harness<'_, App>, pos: Pos2, pressed: bool) {
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    });
}

fn click_screen(h: &mut Harness<'_, App>, pos: Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    press(h, pos, true);
    press(h, pos, false);
    h.run();
}

fn canvas_rect(h: &Harness<'_, App>) -> Rect {
    h.state().view.canvas_rect.expect("the map is drawn")
}

/// Screen position of an exercise point given in whole metres.
fn at_m(h: &Harness<'_, App>, x_m: i64, y_m: i64) -> Pos2 {
    let s = h.state();
    let rect = canvas_rect(h);
    let p = s.view.camera.mm_to_screen(rect, PointMm::from_m(x_m, y_m));
    assert!(rect.shrink(30.0).contains(p), "({x_m}, {y_m}) m is drawn at {p:?}, outside the map {rect:?}");
    p
}

fn click_map_m(h: &mut Harness<'_, App>, x_m: i64, y_m: i64) {
    let p = at_m(h, x_m, y_m);
    click_screen(h, p);
}

fn world<'a>(h: &'a Harness<'_, App>) -> &'a gor_core::world::World {
    h.state().host.draft.current()
}

fn eid(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}

fn sid(s: &str) -> SegmentId {
    SegmentId::new(s).unwrap()
}

fn commands<'a>(h: &'a Harness<'_, App>) -> Vec<&'a EditCommand> {
    h.state()
        .host
        .log
        .iter()
        .filter_map(|a| if let EditorAction::Command(c) = a { Some(c) } else { None })
        .collect()
}

/// The label node `message` sits beside the field node `field`: the same row,
/// or the line directly under it, and not to the left of it.
fn assert_beside(h: &Harness<'_, App>, field: &str, message: &str) {
    let f = h.get_by_label(field).rect();
    let m = h.get_by_label(message).rect();
    // A wrapped message starts on the field's row and continues below it.
    let same_row = m.min.y >= f.min.y - 4.0 && m.min.y < f.max.y;
    let next_line = m.min.y >= f.max.y - 2.0 && m.min.y <= f.max.y + 30.0;
    assert!(same_row || next_line, "'{message}' ({m:?}) is not beside '{field}' ({f:?})");
}

fn is_disabled(h: &Harness<'_, App>, label: &str) -> bool {
    h.get_by_label(label).accesskit_node().is_disabled()
}

// ------------------------------------------------------------ reference

#[test]
fn after_storm_is_authored_entirely_through_the_shipped_ui() {
    let mut h = tool_app(EditorTool::Select);
    let baseline_hash = h.state().host.baseline.state_hash();
    assert!(is_disabled(&h, "Undo") && is_disabled(&h, "Redo"));
    assert!(h.query_by_label("Unsaved changes").is_none());

    // 1. Topple the tower: click it on the map, press Topple.
    click_map_m(&mut h, 300, 500);
    assert_eq!(h.state().view.selection, Some(Selection::Entity(eid("tower-1"))));
    button(&mut h, "Topple");
    assert_eq!(world(&h).entities[&eid("tower-1")].status, EntityStatus::Fallen);
    assert!(is_disabled(&h, "Topple"), "an already fallen tower cannot be toppled again");

    // 2. Delete the vacant house: click it, press Remove.
    click_map_m(&mut h, 200, 300);
    assert_eq!(h.state().view.selection, Some(Selection::Entity(eid("building-1"))));
    button(&mut h, "Remove");
    assert!(!world(&h).entities.contains_key(&eid("building-1")));
    assert_eq!(h.state().view.selection, None, "removing the selection clears it");

    // 3. Add one debris pile by clicking the map in Add mode.
    button(&mut h, "Add object");
    click_map_m(&mut h, 150, 450);
    let debris = &world(&h).entities[&eid("debris-1")];
    assert_eq!(debris.kind, EntityKind::Debris);
    assert_eq!(debris.pos, PointMm::from_m(150, 450));

    // 4. Close the road segment next to the Valley Yard stop.
    button(&mut h, "Close segment");
    click_map_m(&mut h, 350, 150);
    assert!(world(&h).is_segment_closed(&sid("seg-1")));

    // 5. Raise a patch that touches two chunks with the brush.
    button(&mut h, "Raise terrain");
    h.get_by_label("Brush radius (m)").set_text_value_accesskit("150");
    h.run();
    assert_eq!(h.state().st.brush_radius_text, "150");
    click_map_m(&mut h, 400, 200);
    let changes = h.state().host.draft.changes();
    let terrain = changes.terrain.as_ref().expect("terrain changed");
    assert_eq!(terrain.chunks.len(), 2, "the patch spans the seam");

    // The toolbar shows the dirty marker and the history reads like the edits.
    h.get_by_label("Unsaved changes");
    assert_eq!(h.state().host.draft.command_count(), 5);
    let rows: Vec<String> = h.state().host.history.iter().map(|e| e.summary.clone()).collect();
    assert_eq!(rows[0], "Topple utility tower tower-1");
    assert_eq!(rows[1], "Remove building building-1");
    assert_eq!(rows[2], "Add debris debris-1");
    assert_eq!(rows[3], "Close segment seg-1");
    assert!(rows[4].starts_with("Raise terrain: "), "{rows:?}");
    for r in &rows {
        h.get_by_label(r);
    }
    h.get_by_label("-- current state --");

    // 6. Save "After storm" through the dialog.
    button(&mut h, "Save as revision...");
    h.get_by_label("Changes since the baseline");
    let golden = h.state().host.changes.summary_lines();
    assert_eq!(golden.len(), 3);
    assert_eq!(golden[0], "1 object toppled, 1 removed, 1 added");
    assert_eq!(golden[1], "1 segment closed (seg-1, 0.200\u{2013}0.400 km)");
    assert_eq!(golden[2], "terrain raised: 5 samples in 2 chunks");
    for line in &golden {
        h.get_by_label(line);
    }
    h.get_by_label("Revision label").click();
    h.run();
    h.get_by_label("Revision label").type_text("After storm");
    h.run();
    assert_eq!(h.state().st.save_label, "After storm");
    button(&mut h, "Save");
    assert_eq!(h.state().host.saves, 1);
    assert!(matches!(h.state().host.log.last(), Some(EditorAction::SaveRevision { label }) if label == "After storm"));
    assert!(!h.state().st.save_open);

    // The stored revision replays on a fresh baseline to the draft's hash.
    let draft_hash = world(&h).state_hash();
    let revision = h.state().host.revisions[0].clone();
    assert_eq!(revision.label, "After storm");
    assert_eq!(revision.commands.len(), 5);
    let replayed = revision.replay(&fixture_world()).unwrap();
    assert_eq!(replayed.state_hash(), draft_hash);
    assert_ne!(draft_hash, baseline_hash);
    assert_eq!(h.state().host.baseline.state_hash(), baseline_hash, "the baseline is untouched");
    assert!(h.query_by_label("Unsaved changes").is_none(), "saved: no dirty marker");
    h.get_by_label("Revision: After storm");

    // Every emitted command was valid and in order: topple, remove, add, close, raise.
    let names: Vec<&str> = revision.commands.iter().map(EditCommand::type_name).collect();
    assert_eq!(names, ["set_entity_status", "remove_entity", "add_entity", "close_segment", "terrain_patch"]);
}

#[test]
fn undoing_the_whole_sequence_returns_the_baseline_hash() {
    let mut h = tool_app(EditorTool::Select);
    let baseline_hash = h.state().host.baseline.state_hash();
    click_map_m(&mut h, 300, 500);
    button(&mut h, "Topple");
    click_map_m(&mut h, 200, 300);
    button(&mut h, "Remove");
    button(&mut h, "Add object");
    click_map_m(&mut h, 150, 450);
    let edited = world(&h).state_hash();
    assert!(!is_disabled(&h, "Undo"));
    assert!(is_disabled(&h, "Redo"));
    for _ in 0..3 {
        button(&mut h, "Undo");
    }
    assert!(is_disabled(&h, "Undo"), "nothing left to undo");
    assert!(!is_disabled(&h, "Redo"));
    assert_eq!(world(&h).state_hash(), baseline_hash);
    // Undone entries stay on screen, greyed, below the current marker.
    h.get_by_label("Add debris debris-1");
    h.get_by_label("Topple utility tower tower-1");
    assert!(h.query_by_label("Unsaved changes").is_none(), "no edits left");
    for _ in 0..3 {
        button(&mut h, "Redo");
    }
    assert_eq!(world(&h).state_hash(), edited);
    assert!(is_disabled(&h, "Redo"));
}

// ------------------------------------------------- errors beside fields

#[test]
fn a_position_outside_the_terrain_is_refused_beside_the_position_field() {
    let mut h = tool_app(EditorTool::Select);
    click_map_m(&mut h, 300, 500);
    h.get_by_label("Position x (m)").set_text_value_accesskit("5000");
    h.run();
    let cmd = EditCommand::MoveEntity {
        command_id: CommandId::new("probe").unwrap(),
        entity_id: eid("tower-1"),
        pos: PointMm::from_m(5000, 500),
        yaw_mdeg: None,
    };
    let expected = validate_command(world(&h), &cmd).unwrap_err();
    assert_eq!(expected[0].field, "pos");
    button(&mut h, "Apply position");
    assert!(commands(&h).is_empty(), "an invalid command is never emitted");
    assert_eq!(h.state().st.errors, expected);
    assert_beside(&h, "Position x (m)", &expected[0].message);

    // A valid position is emitted exactly once and clears the error.
    h.get_by_label("Position x (m)").set_text_value_accesskit("310.5");
    h.run();
    button(&mut h, "Apply position");
    assert_eq!(commands(&h).len(), 1);
    assert_eq!(world(&h).entities[&eid("tower-1")].pos, PointMm::new(310_500, 500_000));
    assert!(h.state().st.errors.is_empty());
    assert!(h.query_by_label(&expected[0].message).is_none());
}

#[test]
fn text_that_is_not_a_number_is_refused_beside_its_field() {
    let mut h = tool_app(EditorTool::Select);
    click_map_m(&mut h, 300, 500);
    h.get_by_label("Yaw (deg)").set_text_value_accesskit("north");
    h.run();
    button(&mut h, "Apply heading");
    let err = h.state().st.errors[0].clone();
    assert_eq!(err.field, "yaw_mdeg");
    assert_beside(&h, "Yaw (deg)", &err.message);
    h.get_by_label("Yaw (deg)").set_text_value_accesskit("400");
    h.run();
    button(&mut h, "Apply heading");
    let err = h.state().st.errors[0].clone();
    assert_eq!(err.field, "yaw_mdeg", "360 degrees or more is named at yaw_mdeg: {err:?}");
    assert_beside(&h, "Yaw (deg)", &err.message);
    assert!(err.message.starts_with("yaw must be 0 to 360 degrees"), "degrees, not millidegrees: {err:?}");
    assert!(!err.message.contains("millidegrees"));
    assert!(commands(&h).is_empty());
    // The stale error goes as soon as the text is valid again (before Apply is pressed).
    h.get_by_label("Yaw (deg)").set_text_value_accesskit("45.5");
    h.run();
    assert!(h.state().st.errors.is_empty(), "{:?}", h.state().st.errors);
    assert!(h.query_by_label_contains("yaw must be 0 to 360 degrees").is_none());
    button(&mut h, "Apply heading");
    assert_eq!(world(&h).entities[&eid("tower-1")].yaw_mdeg, 45_500);
}

#[test]
fn a_tower_can_only_be_set_to_the_statuses_it_supports() {
    let mut h = tool_app(EditorTool::Select);
    click_map_m(&mut h, 300, 500);
    h.get_by_label("Object status").click();
    h.run();
    h.get_by_label("Fallen");
    assert!(h.query_by_label("Damaged").is_none(), "a tower cannot be damaged");
    assert!(h.query_by_label("Intact").is_none());
    h.get_by_label("Fallen").click();
    h.run();
    assert_eq!(world(&h).entities[&eid("tower-1")].status, EntityStatus::Fallen);
    assert_eq!(commands(&h).len(), 1);

    // An out-of-list value reported by the host is shown beside the status field.
    let cmd = EditCommand::SetEntityStatus {
        command_id: CommandId::new("probe").unwrap(),
        entity_id: eid("tower-1"),
        status: EntityStatus::Damaged,
    };
    let errors = validate_command(world(&h), &cmd).unwrap_err();
    assert_eq!(errors[0].field, "status");
    h.state_mut().st.report(errors.clone());
    h.run();
    assert_beside(&h, "Object status", &errors[0].message);
}

#[test]
fn a_brush_that_leaves_the_terrain_is_refused_beside_radius_and_centre() {
    let mut h = tool_app(EditorTool::RaiseTerrain);
    h.get_by_label("Brush radius (m)").set_text_value_accesskit("300");
    h.run();
    // 100 m from the west edge with a 300 m brush: it would leave the terrain.
    click_map_m(&mut h, 100, 300);
    let expected = gor_scenario::plan_brush(
        world(&h),
        &gor_scenario::Brush {
            command_id: CommandId::new("probe").unwrap(),
            center: PointMm::from_m(100, 300),
            radius_mm: 300_000,
            delta_mm: 1_500,
            falloff: gor_scenario::Falloff::Smooth,
        },
    )
    .unwrap_err();
    assert_eq!(expected[0].field, "radius_mm");
    assert!(commands(&h).is_empty());
    assert_beside(&h, "Brush radius (m)", &expected[0].message);

    // A centre off the terrain is named at the centre.
    h.get_by_label("Brush radius (m)").set_text_value_accesskit("48");
    h.run();
    click_map_m(&mut h, 810, 300);
    let err = h.state().st.errors[0].clone();
    assert_eq!(err.field, "center");
    h.get_by_label(&err.message);
    assert!(commands(&h).is_empty());

    // Text that is not a metre value is named at its own field.
    h.get_by_label("Brush strength (m)").set_text_value_accesskit("lots");
    h.run();
    click_map_m(&mut h, 400, 200);
    let err = h.state().st.errors[0].clone();
    assert_eq!(err.field, "delta_mm");
    assert_beside(&h, "Brush strength (m)", &err.message);
}

#[test]
fn saving_needs_a_label_and_says_so_beside_the_label_field() {
    let mut h = tool_app(EditorTool::Select);
    click_map_m(&mut h, 300, 500);
    button(&mut h, "Topple");
    button(&mut h, "Save as revision...");
    button(&mut h, "Save");
    let err = h.state().st.errors.iter().find(|e| e.field == "label").cloned().expect("a label error");
    assert!(h.state().st.save_open, "the dialog stays open");
    assert_eq!(h.state().host.saves, 0);
    assert_beside(&h, "Revision label", &err.message);
    // Whitespace is as good as nothing.
    h.get_by_label("Revision label").set_text_value_accesskit("   ");
    h.run();
    button(&mut h, "Save");
    assert_eq!(h.state().host.saves, 0);
    // Too long.
    h.get_by_label("Revision label").set_text_value_accesskit(&"x".repeat(81));
    h.run();
    button(&mut h, "Save");
    let err = h.state().st.errors.iter().find(|e| e.field == "label").cloned().unwrap();
    assert!(err.message.contains("81"), "{err:?}");
    assert_eq!(h.state().host.saves, 0);
    // Cancel closes without saving and clears the error.
    button(&mut h, "Cancel");
    assert!(!h.state().st.save_open && h.state().st.errors.is_empty());
    assert_eq!(h.state().host.saves, 0);
}

// ------------------------------------------------------------- canvas

#[test]
fn a_barrier_placed_on_the_road_never_closes_it() {
    let mut h = tool_app(EditorTool::AddObject);
    h.state_mut().st.add_kind = EntityKind::Barrier;
    click_map_m(&mut h, 350, 150);
    let cmds = commands(&h);
    assert_eq!(cmds.len(), 1, "{cmds:?}");
    assert!(matches!(cmds[0], EditCommand::AddEntity { entity, .. } if entity.kind == EntityKind::Barrier));
    assert!(h.state().host.log.iter().all(|a| !matches!(a, EditorAction::Command(EditCommand::CloseSegment { .. }))));
    assert!(!world(&h).is_segment_closed(&sid("seg-1")));
    assert!(world(&h).entities.contains_key(&eid("barrier-1")));
}

#[test]
fn an_add_click_lands_on_the_exercise_point_under_the_cursor() {
    let mut h = tool_app(EditorTool::AddObject);
    let rect = canvas_rect(&h);
    let cam = h.state().view.camera;
    // East is larger x, north is larger y.
    let a = cam.to_world(rect, rect.center() + vec2(100.0, -80.0));
    let b = cam.to_world(rect, rect.center());
    assert!(a[0] > b[0] && a[1] > b[1]);
    let at = rect.center() + vec2(100.0, -80.0);
    click_screen(&mut h, at);
    let added: Vec<EditCommand> = commands(&h).into_iter().cloned().collect();
    let [EditCommand::AddEntity { entity, .. }] = added.as_slice() else {
        panic!("one AddEntity expected: {added:?}");
    };
    let want = screen_to_world_mm(&cam, rect, at);
    assert_eq!(entity.pos, want);
    assert!((want.x_mm as f64 / 1_000.0 - a[0]).abs() < 0.001 && (want.y_mm as f64 / 1_000.0 - a[1]).abs() < 0.001);
    // The back-projection lands on the same screen point.
    let back = cam.mm_to_screen(rect, entity.pos);
    assert!((back - at).length() < 0.01, "{back:?} vs {at:?}");
    // The Add tool shows the position it used.
    h.get_by_label(&format!(
        "x {} m, y {} m",
        crate::format::mm_as_m3(want.x_mm),
        crate::format::mm_as_m3(want.y_mm)
    ));
}

#[test]
fn adding_off_the_terrain_is_refused_beside_the_position() {
    let mut h = tool_app(EditorTool::AddObject);
    // The map shows x from -100 m; the terrain starts at 0.
    let p = h.state().view.camera.mm_to_screen(canvas_rect(&h), PointMm::from_m(-50, 300));
    click_screen(&mut h, p);
    assert!(commands(&h).is_empty());
    let err = h.state().st.errors.iter().find(|e| e.field == "pos").cloned().expect("a pos error");
    h.get_by_label(&err.message);
}

#[test]
fn delete_removes_the_clicked_object_and_nothing_else() {
    let mut h = tool_app(EditorTool::Delete);
    click_map_m(&mut h, 700, 600); // empty ground
    assert!(commands(&h).is_empty());
    click_map_m(&mut h, 200, 300);
    let cmds = commands(&h);
    assert_eq!(cmds.len(), 1);
    assert!(matches!(cmds[0], EditCommand::RemoveEntity { entity_id, .. } if entity_id.as_str() == "building-1"));
    assert!(!world(&h).entities.contains_key(&eid("building-1")));
    assert_eq!(h.state().view.selection, None, "the delete click does not select");
}

#[test]
fn dragging_with_the_move_tool_emits_one_move_on_release() {
    let mut h = tool_app(EditorTool::Select);
    click_map_m(&mut h, 300, 500);
    button(&mut h, "Move");
    let from = at_m(&h, 300, 500);
    let to = at_m(&h, 340, 540);
    let centre_before = h.state().view.camera.centre_m;
    h.event(egui::Event::PointerMoved(from));
    press(&h, from, true);
    for i in 1..=8 {
        h.event(egui::Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
    }
    h.step();
    assert!(h.state().st.drag.is_some(), "the drag is in progress");
    assert!(commands(&h).is_empty(), "nothing is emitted while dragging");
    assert_eq!(h.state().view.camera.centre_m, centre_before, "the map does not pan under the object");
    press(&h, to, false);
    h.run();
    let cmds = commands(&h);
    assert_eq!(cmds.len(), 1, "{cmds:?}");
    let EditCommand::MoveEntity { entity_id, pos, .. } = cmds[0] else { panic!("{cmds:?}") };
    assert_eq!(entity_id.as_str(), "tower-1");
    assert!((pos.x_mm - 340_000).abs() <= 1_000 && (pos.y_mm - 540_000).abs() <= 1_000, "{pos:?}");
    assert!(h.state().st.drag.is_none());
    assert_eq!(world(&h).entities[&eid("tower-1")].pos, *pos);
}

#[test]
fn closing_and_reopening_a_segment_are_explicit_clicks_on_the_road() {
    let mut h = tool_app(EditorTool::CloseSegment);
    click_map_m(&mut h, 100, 300); // off the road
    assert!(commands(&h).is_empty());
    click_map_m(&mut h, 350, 150);
    assert!(world(&h).is_segment_closed(&sid("seg-1")));
    assert_eq!(h.state().st.selected_segment, Some(sid("seg-1")));
    // Closing it again is refused beside the segment.
    click_map_m(&mut h, 350, 150);
    let err = h.state().st.errors.iter().find(|e| e.field == "segment_id").cloned().expect("a segment_id error");
    assert_eq!(commands(&h).len(), 1);
    assert_beside(&h, "Segment", &err.message);
    // Reopen tool.
    button(&mut h, "Reopen segment");
    click_map_m(&mut h, 350, 150);
    assert!(!world(&h).is_segment_closed(&sid("seg-1")));
    // Closed segments are listed with a Reopen button (seg-2 is closed in the baseline).
    h.get_by_label("Closed segments (1)");
    button(&mut h, "Reopen seg-2");
    assert!(world(&h).closed_segments.is_empty());
    h.get_by_label("The whole road is open.");
}

#[test]
fn the_terrain_brush_emits_the_planned_patch() {
    let mut h = tool_app(EditorTool::LowerTerrain);
    h.get_by_label("Brush radius (m)").set_text_value_accesskit("150");
    h.run();
    click_map_m(&mut h, 400, 200);
    let cmds = commands(&h);
    assert_eq!(cmds.len(), 1);
    let EditCommand::TerrainPatch { footprint, changes, .. } = cmds[0] else { panic!() };
    assert_eq!(footprint.delta_mm, -1_500, "Lower terrain lowers");
    assert_eq!(footprint.radius_mm, 150_000);
    assert!(!changes.is_empty());
    assert!(changes.iter().all(|c| c.new_q < c.old_q));
}

#[test]
fn select_tool_keeps_the_map_picking_and_edit_tools_do_not_pick() {
    let mut h = tool_app(EditorTool::Select);
    click_map_m(&mut h, 300, 500);
    assert!(h.state().ui_log.contains(&UiAction::Select(Some(Selection::Entity(eid("tower-1"))))));
    let mut h = tool_app(EditorTool::AddObject);
    click_map_m(&mut h, 300, 500);
    assert!(h.state().ui_log.iter().all(|a| !matches!(a, UiAction::Select(_))), "{:?}", h.state().ui_log);
}

// ------------------------------------------------------------ screen

#[test]
fn rendering_never_emits_an_action() {
    for mode in ViewMode::ALL {
        let mut h = screen_harness(App::new(mode));
        for _ in 0..3 {
            h.step();
        }
        assert!(h.state().host.log.is_empty(), "{mode:?}: {:?}", h.state().host.log);
        assert!(h.state().ui_log.is_empty(), "{mode:?}: {:?}", h.state().ui_log);
        assert_eq!(h.state().view.canvas_rect.is_some(), mode.shows_2d());
    }
}

#[test]
fn the_status_bar_and_units_are_always_visible() {
    let mut h = screen_harness(App::new(ViewMode::TwoD));
    h.run_steps(2);
    h.get_by_label("Revision: Baseline");
    h.get_by_label(screen::UNITS_TEXT);
    click_map_m(&mut h, 300, 500);
    button(&mut h, "Topple");
    h.get_by_label("Revision: Baseline \u{b7} Unsaved changes");
    h.get_by_label("Unsaved changes");
}

#[test]
fn the_original_screen_is_unchanged_by_the_editor_screen() {
    // The plain exercise screen still renders with the same fixture.
    let world = fixture_world();
    let snapshot = fixture_snapshot(&world);
    let mut h = Harness::builder().with_size(vec2(1600.0, 900.0)).with_context_setup(crate::theme::apply).build_ui_state(
        |ui, s: &mut (gor_core::world::World, WorldSnapshot, ViewState, ReliefCache)| {
            let (w, snap, view, relief) = s;
            crate::exercise_screen(ui, w, snap, &FakePlayback::paused_at_1(), view, &View3dPanelState::default(), relief);
        },
        (world, snapshot, ViewState::default(), ReliefCache::default()),
    );
    h.run_steps(3);
    h.get_by_label("Ridge Road");
}

// ------------------------------------------------------------- panels

/// A host with the five reference edits applied (the UI is not involved).
fn edited_host() -> Host {
    let mut host = Host::new();
    let cid = |n: u32| CommandId::new(format!("e-{n}")).unwrap();
    let cmds = [
        EditCommand::SetEntityStatus { command_id: cid(1), entity_id: eid("tower-1"), status: EntityStatus::Fallen },
        EditCommand::RemoveEntity { command_id: cid(2), entity_id: eid("building-1") },
        EditCommand::AddEntity {
            command_id: cid(3),
            entity: canvas_tools::default_entity(EntityKind::Debris, eid("debris-1"), PointMm::from_m(350, 150), None),
        },
        EditCommand::CloseSegment { command_id: cid(4), segment_id: sid("seg-1") },
        gor_scenario::plan_brush(
            host.draft.current(),
            &gor_scenario::Brush {
                command_id: cid(5),
                center: PointMm::from_m(400, 200),
                radius_mm: 150_000,
                delta_mm: 1_500,
                falloff: gor_scenario::Falloff::Smooth,
            },
        )
        .unwrap(),
    ];
    for c in cmds {
        host.draft.apply(c).unwrap();
    }
    host.refresh();
    host
}

struct PanelApp {
    host: Host,
    st: EditorState,
    actions: Vec<EditorAction>,
}

fn panel_harness(
    host: Host,
    st: EditorState,
    panel: fn(&mut egui::Ui, &EditorView, &mut EditorState) -> Vec<EditorAction>,
) -> Harness<'static, PanelApp> {
    struct Fn(fn(&mut egui::Ui, &EditorView, &mut EditorState) -> Vec<EditorAction>);
    let f = Fn(panel);
    Harness::builder().with_size(vec2(520.0, 900.0)).with_context_setup(crate::theme::apply).build_ui_state(
        move |ui, a: &mut PanelApp| {
            let PanelApp { host, st, .. } = &mut *a;
            let out = host.with_view(|ev| (f.0)(ui, ev, st));
            a.actions.extend(out);
        },
        PanelApp { host, st, actions: Vec::new() },
    )
}

#[test]
fn the_compare_panel_lists_added_changed_and_removed_with_ids_and_distance() {
    let st = EditorState { compare: true, ..EditorState::default() };
    let mut h = panel_harness(edited_host(), st, compare_panel);
    h.run_steps(2);
    h.get_by_label("Added (2)");
    h.get_by_label("Changed (2)");
    h.get_by_label("Removed (1)");
    h.get_by_label("Parent: Baseline");
    // IDs, names and route distance (the tower is 200 m off the road: no distance).
    h.get_by_label("debris-1 \u{b7} Debris pile \u{b7} added (debris) \u{b7} 0.300 km");
    h.get_by_label("seg-1 \u{b7} closed \u{b7} 0.200\u{2013}0.400 km");
    h.get_by_label(&format!("tower-1 \u{b7} Yard tower \u{b7} status: standing {ARROW} fallen"));
    h.get_by_label("building-1 \u{b7} Vacant house \u{b7} removed (building) \u{b7} 0.150 km");
    let terrain = h.state().host.changes.terrain.clone().unwrap();
    let text = fields::change_lines(&h.state().host.changes).into_iter().find(|l| l.reference == ChangeRef::Terrain).unwrap().text;
    assert!(text.starts_with(&format!("Terrain \u{b7} {} samples changed", terrain.samples_changed)), "{text}");
    assert!(text.contains("2 chunks (0, 0) (1, 0)"), "{text}");
    h.get_by_label(&text);
    assert!(h.state().actions.is_empty(), "listing emits nothing");
}

#[test]
fn compare_checkboxes_toggle_highlights_and_clicking_selects_the_change() {
    let st = EditorState { compare: true, ..EditorState::default() };
    let mut h = panel_harness(edited_host(), st, compare_panel);
    h.run_steps(2);
    let debris = ChangeRef::Entity(eid("debris-1"));
    assert!(h.state().st.highlight.is_empty());
    h.get_by_label("Highlight debris-1").click();
    h.run();
    assert!(h.state().st.highlight.contains(&debris));
    h.get_by_label("Highlight seg-1").click();
    h.run();
    assert!(h.state().st.highlight.contains(&ChangeRef::Closure(sid("seg-1"))));
    h.get_by_label("Highlight debris-1").click();
    h.run();
    assert!(!h.state().st.highlight.contains(&debris));
    assert!(h.state().actions.is_empty(), "highlighting is view state");
    // Clicking an entry asks the host to centre on it.
    h.get_by_label("seg-1 \u{b7} closed \u{b7} 0.200\u{2013}0.400 km").click();
    h.run();
    assert_eq!(h.state().actions, vec![EditorAction::SelectChange(Some(ChangeRef::Closure(sid("seg-1"))))]);
    assert_eq!(h.state().st.selected_change, Some(ChangeRef::Closure(sid("seg-1"))));
    // The jump button names the distance in whole metres.
    h.state_mut().actions.clear();
    h.get_by_label("Jump to seg-1").click();
    h.run();
    assert_eq!(h.state().actions, vec![EditorAction::JumpToKm(200)]);
    // The filter narrows the list.
    h.get_by_label("Filter changes").set_text_value_accesskit("tower");
    h.run();
    h.get_by_label("Changed (1)");
    assert!(h.query_by_label("Added (2)").is_none());
}

#[test]
fn unsaved_edits_are_their_own_section_under_the_changes_since_the_parent() {
    let mut host = edited_host();
    host.parent_changes = Some(host.changes.clone());
    host.parent_label = "Rev A".to_string();
    // Pretend the draft has since moved the tower: one unsaved change on top of the listed ones.
    let mut unsaved = gor_scenario::ChangeSet::default();
    unsaved.entities.push(host.changes.entities[0].clone());
    host.unsaved_changes = Some(unsaved);
    let st = EditorState { compare: true, ..EditorState::default() };
    let mut h = panel_harness(host, st, compare_panel);
    h.run_steps(2);
    h.get_by_label("Parent: Rev A");
    h.get_by_label("Added (2)");
    h.get_by_label("Unsaved changes (1)");
    assert!(h.query_by_label_contains("Unsaved Added (1)").is_some() || h.query_by_label_contains("Unsaved Changed (1)").is_some());
}

#[test]
fn turning_the_comparison_on_emits_once_and_shows_the_list() {
    let mut h = panel_harness(edited_host(), EditorState::default(), compare_panel);
    h.run_steps(2);
    assert!(h.query_by_label("Added (2)").is_none(), "off: no list");
    assert!(h.state().actions.is_empty());
    h.get_by_label("Compare with parent").click();
    h.run();
    assert_eq!(h.state().actions, vec![EditorAction::CompareWithParent(true)]);
    assert!(h.state().st.compare);
    h.get_by_label("Added (2)");
}

#[test]
fn the_revisions_panel_opens_revisions_and_the_baseline() {
    let mut host = edited_host();
    // Save the edits as a revision the way the host does.
    let mut st = EditorState::default();
    host.handle(EditorAction::SaveRevision { label: "After storm".into() }, &mut st);
    host.handle(EditorAction::OpenBaseline, &mut st);
    host.log.clear();
    let mut h = panel_harness(host, EditorState::default(), revisions_panel);
    h.run_steps(2);
    h.get_by_label("Baseline (open)");
    h.get_by_label("After storm");
    h.get_by_label("(latest)");
    h.get_by_label("5 commands, parent Baseline");
    h.get_by_label(revisions_panel::BASELINE_NOTE);
    assert!(h.get_by_label("Open baseline").accesskit_node().is_disabled(), "the baseline is already open");
    h.get_by_label("Open revision After storm").click();
    h.run();
    let id = gor_core::ids::RevisionId::new("after-storm").unwrap();
    assert_eq!(h.state().actions, vec![EditorAction::OpenRevision(id.clone())]);
    // Apply as the host does, then the panel marks it and offers the baseline.
    let PanelApp { host, st, .. } = h.state_mut();
    host.handle(EditorAction::OpenRevision(id), st);
    h.run_steps(2);
    h.get_by_label("(open)");
    h.get_by_label("Baseline");
    h.state_mut().actions.clear();
    h.get_by_label("Open baseline").click();
    h.run();
    assert_eq!(h.state().actions, vec![EditorAction::OpenBaseline]);
}

#[test]
fn opening_another_revision_with_unsaved_edits_asks_first() {
    let mut host = edited_host();
    let mut st = EditorState::default();
    host.handle(EditorAction::SaveRevision { label: "After storm".into() }, &mut st);
    // New unsaved edit on top.
    host.draft
        .apply(EditCommand::RemoveEntity { command_id: CommandId::new("z-1").unwrap(), entity_id: eid("tower-2") })
        .unwrap();
    host.refresh();
    let mut h = panel_harness(host, EditorState::default(), revisions_panel);
    h.run_steps(2);
    h.get_by_label("Open baseline").click();
    h.run();
    assert!(h.state().actions.is_empty(), "the first click only asks");
    h.get_by_label("Unsaved changes will be lost if you open the baseline.");
    h.get_by_label("Cancel opening").click();
    h.run();
    assert!(h.state().st.pending_open.is_none() && h.state().actions.is_empty());
    h.get_by_label("Open baseline").click();
    h.run();
    h.get_by_label("Open anyway").click();
    h.run();
    assert_eq!(h.state().actions, vec![EditorAction::OpenBaseline]);
}

#[test]
fn discarding_asks_for_confirmation() {
    let mut app = App::new(ViewMode::TwoD);
    app.st.tool = EditorTool::Select;
    let mut h = screen_harness(app);
    h.run_steps(2);
    assert!(is_disabled(&h, "Discard changes"));
    click_map_m(&mut h, 300, 500);
    button(&mut h, "Topple");
    button(&mut h, "Discard changes");
    assert!(h.state().host.log.iter().all(|a| *a != EditorAction::DiscardDraft));
    button(&mut h, "Keep editing");
    assert!(!h.state().st.confirm_discard);
    button(&mut h, "Discard changes");
    button(&mut h, "Confirm discard");
    assert_eq!(h.state().host.log.last(), Some(&EditorAction::DiscardDraft));
    assert_eq!(world(&h).state_hash(), h.state().host.baseline.state_hash());
}

#[test]
fn the_layers_panel_keeps_the_original_toggles_and_adds_the_changed_layer() {
    let mut h = panel_harness(edited_host(), EditorState::default(), |ui, ev, st| {
        let mut view = ViewState::default();
        layers_panel(ui, &mut view, ev, st)
    });
    h.run_steps(2);
    for name in ["Shaded relief", "Road", "Kilometre markers", "Stops", "Landmarks", "Objects", "Air paths", "Vehicles", "Labels"] {
        h.get_by_label(name);
    }
    assert!(!h.state().st.show_changed);
    h.get_by_label("Changed since baseline").click();
    h.run();
    assert!(h.state().st.show_changed);
    h.get_by_label("Closed segments (2)");
    assert!(h.state().actions.is_empty());
    // The edit's own closure is marked, the baseline one is not.
    h.get_by_label("(closed by an edit)");
    h.get_by_label("Reopen seg-1").click();
    h.run();
    assert!(matches!(h.state().actions.as_slice(), [EditorAction::Command(EditCommand::ReopenSegment { segment_id, .. })] if segment_id.as_str() == "seg-1"));
}

#[test]
fn the_history_panel_marks_the_current_position() {
    let mut host = edited_host();
    host.draft.undo();
    host.draft.undo();
    host.refresh();
    let mut h = panel_harness(host, EditorState::default(), |ui, ev, _| {
        history_panel(ui, ev);
        Vec::new()
    });
    h.run_steps(2);
    for e in h.state().host.history.clone().iter().chain(h.state().host.redo_history.clone().iter()) {
        h.get_by_label(&e.summary);
    }
    h.get_by_label("-- current state --");
    h.get_by_label("Greyed entries were undone; Redo brings them back.");
    let marker = h.get_by_label("-- current state --").rect();
    let applied = h.get_by_label("Topple utility tower tower-1").rect();
    let undone = h.get_by_label("Close segment seg-1").rect();
    assert!(applied.max.y <= marker.min.y + 1.0 && undone.min.y >= marker.max.y - 1.0, "applied above, undone below");
}

#[test]
fn an_empty_world_edit_state_renders_every_panel() {
    let mut h = panel_harness(Host::new(), EditorState::default(), |ui, ev, st| {
        let mut out = toolbar(ui, ev, st);
        out.extend(inspector_editor(ui, ev, None, st));
        history_panel(ui, ev);
        out.extend(compare_panel(ui, ev, st));
        out.extend(revisions_panel(ui, ev, st));
        out
    });
    h.run_steps(3);
    h.get_by_label("No edits yet.");
    h.get_by_label("No saved revisions yet.");
    assert!(h.state().actions.is_empty());
    assert!(is_disabled_panel(&h, "Save as revision..."));
}

fn is_disabled_panel(h: &Harness<'_, PanelApp>, label: &str) -> bool {
    h.get_by_label(label).accesskit_node().is_disabled()
}

#[test]
fn the_save_dialog_golden_summary_and_details() {
    let st = EditorState { save_open: true, ..EditorState::default() };
    let host = edited_host();
    let mut h = Harness::builder().with_size(vec2(900.0, 700.0)).with_context_setup(crate::theme::apply).build_ui_state(
        |ui, a: &mut PanelApp| {
            let PanelApp { host, st, .. } = &mut *a;
            let out = host.with_view(|ev| save_dialog(ui.ctx(), ev, st));
            a.actions.extend(out);
        },
        PanelApp { host, st, actions: Vec::new() },
    );
    h.run_steps(3);
    let n = h.state().host.changes.terrain.as_ref().unwrap().samples_changed;
    h.get_by_label("1 object toppled, 1 removed, 1 added");
    h.get_by_label("1 segment closed (seg-1, 0.200\u{2013}0.400 km)");
    h.get_by_label(&format!("terrain raised: {n} samples in 2 chunks"));
    h.get_by_label(&format!("  tower-1 \u{b7} Yard tower \u{b7} status: standing {ARROW} fallen"));
    h.get_by_label("  seg-1 \u{b7} closed \u{b7} 0.200\u{2013}0.400 km");
    assert!(h.state().actions.is_empty());
    h.get_by_label("Revision label").set_text_value_accesskit("  After storm  ");
    h.run();
    h.get_by_label("Save").click();
    h.run();
    assert_eq!(h.state().actions, vec![EditorAction::SaveRevision { label: "After storm".into() }], "the label is trimmed");
}

#[test]
fn every_gui_text_of_the_editor_can_be_drawn_in_every_view_mode() {
    // 3 frames at 1600 x 900 with edits applied and every panel open.
    for mode in ViewMode::ALL {
        let mut app = App::new(mode);
        app.host = edited_host();
        app.st.compare = true;
        app.st.show_changed = true;
        app.st.save_open = true;
        app.st.highlight.insert(ChangeRef::Terrain);
        app.view.selection = Some(Selection::Entity(eid("tower-1")));
        let mut h = screen_harness(app);
        for _ in 0..3 {
            h.step();
        }
        assert!(h.state().host.log.is_empty());
    }
}

#[test]
fn draft_and_host_agree_on_ids() {
    let host = Host::new();
    host.with_view(|ev| {
        assert_eq!((ev.next_entity_id)(EntityKind::Debris).as_str(), "debris-1");
        assert_eq!((ev.next_command_id)(0).as_str(), "cmd-1");
        assert_eq!((ev.next_command_id)(2).as_str(), "cmd-3");
        assert_eq!(ev.status_text(), "Revision: Baseline");
    });
}


#[test]
fn reopening_both_revisions_and_comparing_through_the_screen() {
    let mut app = App::new(ViewMode::TwoD);
    app.host = edited_host();
    let mut h = screen_harness(app);
    h.run_steps(2);
    let edited_hash = world(&h).state_hash();
    let baseline_hash = h.state().host.baseline.state_hash();
    // Save "After storm".
    button(&mut h, "Save as revision...");
    h.get_by_label("Revision label").set_text_value_accesskit("After storm");
    h.run();
    button(&mut h, "Save");
    h.get_by_label("(open)");
    // Reopen the baseline: the draft is the baseline again, the revision is listed.
    button(&mut h, "Open baseline");
    assert_eq!(world(&h).state_hash(), baseline_hash);
    h.get_by_label("Baseline (open)");
    h.get_by_label("Revision: Baseline");
    // Reopen the revision: the canonical edited state is back.
    button(&mut h, "Open revision After storm");
    assert_eq!(world(&h).state_hash(), edited_hash);
    h.get_by_label("Revision: After storm");
    assert!(h.query_by_label("Unsaved changes").is_none());
    // Compare with the parent and toggle changed objects.
    h.get_by_label("Compare with parent").click();
    h.run();
    assert_eq!(h.state().host.log.last(), Some(&EditorAction::CompareWithParent(true)));
    h.get_by_label("Highlight debris-1").click();
    h.run();
    assert!(h.state().st.highlight.contains(&ChangeRef::Entity(eid("debris-1"))));
    assert!(h.state().st.show_highlights);
    h.get_by_label("Show changed objects").click();
    h.run();
    assert!(!h.state().st.show_highlights, "the comparison highlights can be switched off");
}

#[test]
fn a_group_is_one_undo_step() {
    let mut host = Host::new();
    let mut st = EditorState::default();
    let cid = |n: u32| CommandId::new(format!("g-{n}")).unwrap();
    host.handle(
        EditorAction::Group(vec![
            EditCommand::RemoveEntity { command_id: cid(1), entity_id: eid("building-1") },
            EditCommand::RemoveEntity { command_id: cid(2), entity_id: eid("tower-1") },
        ]),
        &mut st,
    );
    assert_eq!(host.draft.history().len(), 2);
    assert!(host.draft.history().iter().all(|h| h.step == 0));
    host.handle(EditorAction::Undo, &mut st);
    assert_eq!(host.draft.current().state_hash(), host.baseline.state_hash());
    // A group with one bad command reports the field and applies nothing.
    host.handle(
        EditorAction::Group(vec![
            EditCommand::RemoveEntity { command_id: cid(3), entity_id: eid("building-1") },
            EditCommand::RemoveEntity { command_id: cid(4), entity_id: eid("nothing-1") },
        ]),
        &mut st,
    );
    assert_eq!(st.errors[0].field, "entity_id");
    assert_eq!(host.draft.current().state_hash(), host.baseline.state_hash());
}
