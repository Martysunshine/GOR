//! The exercise screen: one authored exercise, its 2D canvas, its 3D view,
//! the object list, the inspector and the playback bar.
//!
//! ```text
//! +-----------------------------------------------------------------+
//! | Ridge Road  Baseline    [2D] [3D] [Split]              [Atlas]  |  top bar
//! | Indicative simulation ... | Fictional exercise in local metres  |  banner
//! +----------+----------------------------------+-------------------+
//! | Layers   |                                  | Inspector         |
//! | Jump km  |   2D canvas  |  3D view          |                   |
//! | Objects  |                                  |                   |
//! +----------+----------------------------------+-------------------+
//! | Resume  Step +1 tick  Reset   speed   Tick 1 / 900   00:00:01   |  playback
//! +-----------------------------------------------------------------+
//! ```
//!
//! ## Why this takes `&mut egui::Ui`, not `&egui::Context`
//!
//! In egui 0.37 panels are shown *inside* a parent `Ui`
//! (`Panel::top(..).show(ui, ..)`, `CentralPanel::default().show(ui, ..)`);
//! the old `show(ctx, ..)` forms are gone. The host receives a root `Ui` from
//! `eframe::App::ui(&mut self, ui, frame)` and passes it straight in, so the
//! same function also runs inside any other container (and in the headless
//! `egui_kittest` harness, which hands the app a root `Ui` as well). No
//! `Context` is needed; the few places that need one use [`egui::Ui::ctx`].
//!
//! ## What it does and does not change
//!
//! The screen reads the world, the snapshot, the playback status and the
//! host's 3D state. It mutates only [`ViewState`] (camera, layer toggles,
//! filter and jump text, hover) and the [`ReliefCache`]. Everything else is a
//! returned [`UiAction`].

use crate::actions::UiAction;
use crate::banner::world_banner;
use crate::canvas2d::{canvas_2d, fit_world};
use crate::inspector::inspector_panel;
use crate::objects::object_list;
use crate::playback::{PlaybackStatus, playback_panel};
use crate::relief::ReliefCache;
use crate::theme;
use crate::view::{ViewMode, ViewState, side_width, split_3d_width};
use crate::view3d_panel::{View3dPanelState, view3d_panel};
use egui::{Align, Button, CentralPanel, Key, Layout, Panel, Rangef, RichText, ScrollArea, TextEdit, Ui};
use gor_core::units::{UM_PER_M, parse_decimal};
use gor_core::world::World;

/// Accessible name of the "jump to km" field.
pub const JUMP_LABEL: &str = "Jump to km";

/// What the top bar says about the revision: `"Baseline"` for the unedited
/// base pack, otherwise the revision ID.
pub fn revision_label(world: &World) -> String {
    match &world.exercise.revision_id {
        None => "Baseline".to_string(),
        Some(id) => format!("Revision {id}"),
    }
}

/// Parse the "jump to km" text into a chainage in micrometres.
///
/// Accepts a plain decimal of kilometres with at most three decimals
/// (`"41.5"`, `"0.125"`); anything else is an error message the field shows.
pub fn parse_jump_km(text: &str) -> Result<i64, String> {
    let metres = parse_decimal(text, 3).map_err(|e| e.to_string())?;
    if metres < 0 {
        return Err("a chainage cannot be negative".to_string());
    }
    metres.checked_mul(UM_PER_M).ok_or_else(|| "number is out of range".to_string())
}

/// Draw the exercise screen in all the space `ui` has left and return what the
/// user asked for. See the module documentation for the layout.
pub fn exercise_screen(
    ui: &mut Ui,
    world: &World,
    snapshot: &gor_core::snapshot::WorldSnapshot,
    playback: &dyn PlaybackStatus,
    view: &mut ViewState,
    view3d: &View3dPanelState,
    relief: &mut ReliefCache,
) -> Vec<UiAction> {
    let mut actions = Vec::new();
    Panel::top("gor.exercise.top").show(ui, |ui| actions.extend(top_bar(ui, world, view)));
    Panel::top("gor.exercise.banner").show(ui, |ui| world_banner(ui, world));
    Panel::bottom("gor.exercise.playback").show(ui, |ui| actions.extend(playback_panel(ui, playback)));
    Panel::left("gor.exercise.left").default_size(side_width(ui.available_width(), 270.0, 0.2)).size_range(Rangef::new(150.0, 480.0)).show(ui, |ui| {
        actions.extend(left_panel(ui, world, snapshot, view));
    });
    Panel::right("gor.exercise.right").default_size(side_width(ui.available_width(), 330.0, 0.25)).size_range(Rangef::new(180.0, 560.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.inspector").auto_shrink([false, false]).show(ui, |ui| {
            actions.extend(inspector_panel(ui, world, snapshot, view.selection.as_ref(), view3d.frame.as_ref()));
        });
    });
    CentralPanel::no_frame().show(ui, |ui| actions.extend(centre(ui, world, snapshot, view, view3d, relief)));
    if !actions.is_empty() {
        // The host applies the actions after this frame has been drawn; ask for
        // one more frame so the result (selection ring, new view mode, the
        // next tick) shows without waiting for the next input event.
        ui.ctx().request_repaint();
    }
    actions
}

fn top_bar(ui: &mut Ui, world: &World, view: &ViewState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    ui.horizontal(|ui| {
        ui.heading(world.title.as_str());
        ui.label(RichText::new(revision_label(world)).color(theme::ACCENT).strong());
        ui.separator();
        for mode in ViewMode::ALL {
            let r = ui.add(Button::selectable(view.mode == mode, mode.label()));
            if r.clicked() && view.mode != mode {
                actions.push(UiAction::SetView(mode));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Atlas").on_hover_text("Open the regional atlas.").clicked() {
                actions.push(UiAction::OpenAtlas);
            }
        });
    });
    actions
}

fn left_panel(ui: &mut Ui, world: &World, snapshot: &gor_core::snapshot::WorldSnapshot, view: &mut ViewState) -> Vec<UiAction> {
    ui.heading("Layers");
    for (name, flag) in view.layers.entries_mut() {
        ui.checkbox(flag, name);
    }
    crate::map_layers::map_layer_panel(ui, world, view);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui.button("Fit whole road").on_hover_text("Show the whole exercise in the 2D map.").clicked() {
            fit_world(view, world);
        }
    });
    jump_row(ui, world, view);
    ui.separator();
    ui.heading("Objects");
    object_list(ui, world, snapshot, view)
}

/// "Jump to km": centre the 2D map on a chainage of the first route. View only.
fn jump_row(ui: &mut Ui, world: &World, view: &mut ViewState) {
    let Some(route) = world.routes.values().next() else { return };
    let parsed = parse_jump_km(&view.jump_km_text);
    ui.horizontal(|ui| {
        let label = ui.label("Jump to km");
        let edit = ui
            .add(TextEdit::singleline(&mut view.jump_km_text).hint_text("e.g. 41.5").desired_width(70.0))
            .labelled_by(label.id)
            .accessible_name(JUMP_LABEL);
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let go = ui.add_enabled(parsed.is_ok(), Button::new("Go"));
        if let Ok(um) = &parsed
            && (go.clicked() || enter)
        {
            view.jump_to_chainage(route, *um);
        }
    });
    if let Err(message) = &parsed
        && !view.jump_km_text.trim().is_empty()
    {
        ui.label(RichText::new(message.as_str()).small().color(theme::WARN));
    }
}

fn centre(
    ui: &mut Ui,
    world: &World,
    snapshot: &gor_core::snapshot::WorldSnapshot,
    view: &mut ViewState,
    view3d: &View3dPanelState,
    relief: &mut ReliefCache,
) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let mode = view.mode;
    // Computed once per frame, and only when a 3D panel is visible.
    let digest = mode.shows_3d().then(|| snapshot.digest());
    if !mode.shows_3d() {
        view.view3d_rect = None; // the host stops asking the worker for frames
    }
    match mode {
        ViewMode::TwoD => actions.extend(canvas_2d(ui, world, snapshot, view, relief)),
        ViewMode::ThreeD => {
            actions.extend(view3d_panel(ui, view3d, snapshot, digest.as_deref().unwrap_or_default(), view));
        }
        ViewMode::Split => {
            let width = ui.available_width();
            Panel::right("gor.exercise.split3d")
                .default_size(split_3d_width(width))
                .size_range(Rangef::new(200.0, (width - 200.0).max(200.0)))
                .show(ui, |ui| {
                    actions.extend(view3d_panel(ui, view3d, snapshot, digest.as_deref().unwrap_or_default(), view));
                });
            CentralPanel::no_frame().show(ui, |ui| actions.extend(canvas_2d(ui, world, snapshot, view, relief)));
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_core::world::ExerciseKind;
    use crate::test_support::{FakePlayback, fixture_snapshot, fixture_world};
    use crate::view3d_panel::{View3dImage, View3dStatus};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use gor_core::scene3d::{Scene3dFrame, VehicleReadback};
    use gor_core::snapshot::{Selection, WorldSnapshot};
    use gor_core::{FICTIONAL_LOCATION_LABEL, INDICATIVE_LABEL};

    struct State {
        world: World,
        snapshot: WorldSnapshot,
        playback: FakePlayback,
        view: ViewState,
        view3d: View3dPanelState,
        relief: ReliefCache,
        /// Every action returned, in order.
        actions: Vec<UiAction>,
    }

    impl State {
        fn new(mode: ViewMode, view3d: View3dPanelState) -> Self {
            let world = fixture_world();
            let snapshot = fixture_snapshot(&world);
            Self {
                world,
                snapshot,
                playback: FakePlayback::paused_at_1(),
                view: ViewState { mode, ..ViewState::default() },
                view3d,
                relief: ReliefCache::default(),
                actions: Vec::new(),
            }
        }
    }

    fn harness(state: State, size: egui::Vec2) -> Harness<'static, State> {
        Harness::builder().with_size(size).with_context_setup(crate::theme::apply).build_ui_state(
            |ui, s: &mut State| {
                let a = exercise_screen(ui, &s.world, &s.snapshot, &s.playback, &mut s.view, &s.view3d, &mut s.relief);
                // Behave like the host: apply the view-only part of every action.
                for action in &a {
                    s.view.apply(action);
                }
                s.actions.extend(a);
            },
            state,
        )
    }

    fn ready_3d(snapshot: &WorldSnapshot) -> View3dPanelState {
        View3dPanelState {
            status: View3dStatus::Ready,
            image: Some(View3dImage { texture: egui::TextureId::Managed(0), size_px: [640, 480] }),
            frame: Some(Scene3dFrame {
                tick: snapshot.tick,
                snapshot_digest: snapshot.digest(),
                vehicles: snapshot
                    .vehicles
                    .iter()
                    .map(|v| VehicleReadback { id: v.id.to_string(), pos: v.pos })
                    .collect(),
                width: 640,
                height: 480,
                render_ms: 3.0,
            }),
            ground: crate::view3d_panel::GroundChoice::default(),
        }
    }

    #[test]
    fn renders_three_frames_in_every_view_mode_at_1600_by_900() {
        for mode in ViewMode::ALL {
            let world = fixture_world();
            let snapshot = fixture_snapshot(&world);
            let panels = [
                View3dPanelState::default(),
                ready_3d(&snapshot),
                View3dPanelState {
                    status: View3dStatus::Unavailable { reason: "no GPU".into(), remedy: "Update the driver.".into() },
                    ..Default::default()
                },
            ];
            for panel in panels {
                let unavailable = matches!(panel.status, View3dStatus::Unavailable { .. });
                let mut h = harness(State::new(mode, panel), egui::vec2(1600.0, 900.0));
                for _ in 0..3 {
                    h.step();
                }
                let rect = h.state().view.canvas_rect;
                assert_eq!(rect.is_some(), mode.shows_2d(), "{mode:?}: canvas drawn only when 2D is visible");
                let expects_3d_area = mode.shows_3d() && !unavailable;
                assert_eq!(h.state().view.view3d_rect.is_some(), expects_3d_area, "{mode:?}: 3D area reserved for the host");
                if let (Some(map), Some(three_d)) = (rect, h.state().view.view3d_rect) {
                    assert!(map.max.x <= three_d.min.x + 0.5, "split view: 2D left of 3D, no overlap ({map:?} vs {three_d:?})");
                    assert!(map.width() > 300.0 && three_d.width() > 300.0, "both halves are usable: {map:?} {three_d:?}");
                }
                // Drawing alone never asks the host to do anything.
                assert!(h.state().actions.is_empty(), "{mode:?}: {:?}", h.state().actions);
            }
        }
    }

    #[test]
    fn small_windows_do_not_panic() {
        for mode in ViewMode::ALL {
            let mut h = harness(State::new(mode, View3dPanelState::default()), egui::vec2(640.0, 420.0));
            h.run_steps(3);
        }
    }

    #[test]
    fn an_empty_world_renders_and_offers_nothing_to_select() {
        use gor_core::terrain::Terrain;
        use gor_core::world::WorldData;
        let full = fixture_world();
        let world = World::from_parts(
            full.exercise.clone(),
            "Empty".into(),
            full.kind,
            Terrain::new(*full.terrain.spec()).unwrap(),
            WorldData::default(),
        )
        .unwrap();
        let snapshot = WorldSnapshot { vehicles: Vec::new(), ..fixture_snapshot(&full) };
        for mode in ViewMode::ALL {
            let mut state = State::new(mode, View3dPanelState::default());
            (state.world, state.snapshot) = (world.clone(), snapshot.clone());
            let mut h = harness(state, egui::vec2(1600.0, 900.0));
            h.run_steps(3);
            h.get_by_label("No matching objects.");
            assert!(h.query_by_label(JUMP_LABEL).is_none(), "no road, nothing to jump along");
            assert!(h.state().actions.is_empty());
        }
    }

    #[test]
    fn banner_texts_are_on_screen() {
        let h = harness(State::new(ViewMode::TwoD, View3dPanelState::default()), egui::vec2(1600.0, 900.0));
        h.get_by_label(INDICATIVE_LABEL);
        h.get_by_label(FICTIONAL_LOCATION_LABEL);
        h.get_by_label("Ridge Road");
        h.get_by_label("Baseline");
    }

    #[test]
    fn real_terrain_exercises_do_not_claim_to_be_fictional() {
        let mut state = State::new(ViewMode::TwoD, View3dPanelState::default());
        state.world.kind = ExerciseKind::RealTerrain;
        let h = harness(state, egui::vec2(1600.0, 900.0));
        h.get_by_label(INDICATIVE_LABEL);
        assert!(h.query_by_label(FICTIONAL_LOCATION_LABEL).is_none());
    }

    #[test]
    fn top_bar_emits_view_and_atlas_actions() {
        let mut h = harness(State::new(ViewMode::Split, View3dPanelState::default()), egui::vec2(1600.0, 900.0));
        h.get_by_label("Atlas").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::OpenAtlas]);
        h.state_mut().actions.clear();
        h.get_by_label("2D").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::SetView(ViewMode::TwoD)]);
        assert_eq!(h.state().view.mode, ViewMode::TwoD, "the host-side apply took effect");
        // 3D is not drawn in 2D mode.
        assert!(h.state().view.view3d_rect.is_none());
        assert!(h.query_by_label("3D frame: none yet").is_none());
    }

    #[test]
    fn playback_buttons_are_wired_into_the_screen() {
        let mut h = harness(State::new(ViewMode::TwoD, View3dPanelState::default()), egui::vec2(1600.0, 900.0));
        h.get_by_label("Tick 1 / 900");
        h.get_by_label("Step +1 tick").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Step]);
    }

    #[test]
    fn selecting_from_the_list_fills_the_inspector_and_leaves_time_alone() {
        let mut h = harness(State::new(ViewMode::TwoD, View3dPanelState::default()), egui::vec2(1600.0, 900.0));
        h.get_by_label("Nothing selected. Click an object on the map or in the list.");
        h.get_by_label("Select vehicle drone-1").click();
        h.run();
        let drone = gor_core::ids::VehicleId::new("drone-1").unwrap();
        assert_eq!(h.state().actions, vec![UiAction::Select(Some(Selection::Vehicle(drone)))]);
        h.get_by_label("x 500.257 m");
        h.get_by_label("3D view: no frame yet.");
        let c = h.state().view.camera.centre_m;
        assert!((c[0] - 500.257).abs() < 1e-9, "the canvas centred on the vehicle: {c:?}");
    }

    #[test]
    fn selected_vehicle_shows_the_3d_readback_next_to_the_snapshot() {
        let world = fixture_world();
        let snapshot = fixture_snapshot(&world);
        let mut state = State::new(ViewMode::Split, ready_3d(&snapshot));
        state.view.selection = Some(Selection::Vehicle(gor_core::ids::VehicleId::new("drone-1").unwrap()));
        let h = harness(state, egui::vec2(1600.0, 900.0));
        h.get_by_label("3D view: x 500.257 m y 100.000 m z 150.000 m (\u{394} 0 mm)");
        h.get_by_label("3D frame: tick 1 \u{b7} snapshot \u{2713} matches");
    }

    #[test]
    fn split_gives_the_3d_pane_at_least_half_of_the_centre_and_the_map_stays_usable_at_900_wide() {
        let world = fixture_world();
        let snapshot = fixture_snapshot(&world);
        for (w, min_map) in [(1600.0, 400.0), (900.0, 240.0)] {
            let mut h = harness(State::new(ViewMode::Split, ready_3d(&snapshot)), egui::vec2(w, 800.0));
            h.run_steps(4);
            let map = h.state().view.canvas_rect.unwrap().width();
            let pane = h.state().view.view3d_rect.unwrap().width();
            assert!(map >= min_map, "{w}: the map is {map} points wide");
            assert!(pane >= map * 0.9, "{w}: 3D {pane} vs map {map} (the 3D image area loses a few points to margins)");
        }
    }

    #[test]
    fn unavailable_3d_keeps_the_2d_view_running() {
        let panel = View3dPanelState {
            status: View3dStatus::Unavailable { reason: "no OpenGL 3.3 context".into(), remedy: "Update the graphics driver.".into() },
            ..Default::default()
        };
        let mut h = harness(State::new(ViewMode::Split, panel), egui::vec2(1600.0, 900.0));
        h.get_by_label("3D view unavailable: no OpenGL 3.3 context");
        h.get_by_label(crate::view3d_panel::FALLBACK_SENTENCE);
        h.get_by_label(crate::canvas2d::CANVAS_LABEL);
        h.get_by_label("Retry").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Retry3d]);
    }

    #[test]
    fn layers_toggle_and_jump_to_km_only_change_view_state() {
        let mut h = harness(State::new(ViewMode::TwoD, View3dPanelState::default()), egui::vec2(1600.0, 900.0));
        assert!(h.state().view.layers.km_markers);
        h.get_by_label("Kilometre markers").click();
        h.run();
        assert!(!h.state().view.layers.km_markers);

        h.get_by_label(JUMP_LABEL).click();
        h.run();
        h.get_by_label(JUMP_LABEL).type_text("0.3");
        h.run();
        h.get_by_label("Go").click();
        h.run();
        let route = h.state().world.routes.values().next().unwrap();
        let p = route.point_at(300_000_000);
        let c = h.state().view.camera.centre_m;
        assert!((c[0] - p.x_mm as f64 / 1_000.0).abs() < 1e-9 && (c[1] - p.y_mm as f64 / 1_000.0).abs() < 1e-9, "{c:?}");
        assert!(h.state().actions.is_empty(), "camera moves are not actions: {:?}", h.state().actions);
    }

    #[test]
    fn jump_text_is_parsed_exactly() {
        assert_eq!(parse_jump_km("41.5"), Ok(41_500_000_000));
        assert_eq!(parse_jump_km("0.125"), Ok(125_000_000));
        assert!(parse_jump_km("-1").is_err());
        assert!(parse_jump_km("1.2345").unwrap_err().contains("decimal places"));
        assert!(parse_jump_km("abc").is_err());
        assert!(parse_jump_km("").is_err());
    }
}
