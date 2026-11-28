//! Details of the current selection, every quantity with its unit.
//!
//! Vehicle values come from the snapshot (the canonical state); the 3D
//! read-back, when a frame is available, is shown next to it with the
//! difference in millimetres so "same position in both views" is observable.

use crate::actions::UiAction;
use crate::format;
use egui::{Grid, RichText, Ui};
use gor_core::geom::{PosMm, isqrt_round_u128};
use gor_core::scene3d::Scene3dFrame;
use gor_core::snapshot::{Selection, VehicleState, WorldSnapshot};
use gor_core::world::World;

/// The 3D read-back line for a vehicle: `"3D view: x … m y … m z … m (Δ 0 mm)"`,
/// or `None` if the frame has no body for it.
pub fn readback_line(frame: &Scene3dFrame, v: &VehicleState) -> Option<String> {
    let rb = frame.vehicles.iter().find(|r| r.id == v.id.as_str())?;
    let [x, y, z] = format::position_lines(rb.pos);
    let delta = distance_mm(rb.pos, v.pos);
    Some(format!("3D view: {x} {y} {z} (\u{394} {delta} mm)"))
}

/// Straight-line distance between two positions, whole millimetres (rounded).
pub fn distance_mm(a: PosMm, b: PosMm) -> u128 {
    let d = |p: i64, q: i64| {
        let v = i128::from(p) - i128::from(q);
        (v * v) as u128
    };
    isqrt_round_u128(d(a.x_mm, b.x_mm) + d(a.y_mm, b.y_mm) + d(a.z_mm, b.z_mm))
}

fn row(ui: &mut Ui, key: &str, value: impl Into<String>) {
    ui.label(RichText::new(key).color(crate::theme::TEXT_WEAK));
    ui.label(value.into());
    ui.end_row();
}

fn position_rows(ui: &mut Ui, pos: PosMm) {
    ui.label(RichText::new("Position").color(crate::theme::TEXT_WEAK));
    ui.vertical(|ui| {
        for line in format::position_lines(pos) {
            ui.label(RichText::new(line).monospace());
        }
    });
    ui.end_row();
}

/// The inspector panel. `frame3d` is the latest 3D frame, if any.
pub fn inspector_panel(
    ui: &mut Ui,
    world: &World,
    snapshot: &WorldSnapshot,
    selection: Option<&Selection>,
    frame3d: Option<&Scene3dFrame>,
) -> Vec<UiAction> {
    let mut actions = Vec::new();
    ui.heading("Inspector");
    let Some(sel) = selection else {
        ui.label(RichText::new("Nothing selected. Click an object on the map or in the list.").color(crate::theme::TEXT_WEAK));
        return actions;
    };
    let spec = world.terrain.spec();
    let q = spec.z_quantum_mm;
    let grid = |ui: &mut Ui, f: &mut dyn FnMut(&mut Ui)| {
        Grid::new("inspector-grid").num_columns(2).spacing([12.0, 4.0]).striped(true).show(ui, |ui| f(ui));
    };
    match sel {
        Selection::Vehicle(id) => match snapshot.vehicle(id) {
            None => {
                ui.label(format!("Vehicle {id} is not in this run."));
            }
            Some(v) => {
                ui.label(RichText::new(format!("Vehicle {}", v.id)).strong());
                grid(ui, &mut |ui| {
                    row(ui, "ID", v.id.as_str());
                    row(ui, "Name", v.name.as_str());
                    row(ui, "Motion", v.motion.label());
                    row(ui, "Profile", format!("{} ({})", v.profile_id, format::short_hash(&v.profile_hash)));
                    row(ui, "Mode", v.mode.label());
                    row(ui, "Tick", snapshot.tick.to_string());
                    position_rows(ui, v.pos);
                    row(ui, "Progress", format::km(v.progress_um));
                    row(
                        ui,
                        "Energy",
                        format!("{} ({} of {})", format::wh(v.energy_uj), format::percent(v.energy_uj, v.capacity_uj), format::wh(v.capacity_uj)),
                    );
                    row(ui, "Observations on board", v.buffered.to_string());
                    row(ui, "Observations lost (buffer full)", v.overflowed.to_string());
                    if let Some(seg) = &v.blocked_segment {
                        row(ui, "Blocked at segment", seg.as_str());
                    }
                    if let Some(stop) = &v.at_stop {
                        row(ui, "Inspecting stop", stop.as_str());
                    }
                });
                ui.add_space(4.0);
                match frame3d {
                    Some(frame) => match readback_line(frame, v) {
                        Some(line) => {
                            ui.label(RichText::new(line).monospace());
                            if frame.tick != snapshot.tick {
                                ui.label(
                                    RichText::new(format!("(3D frame is from tick {}, current tick {})", frame.tick, snapshot.tick))
                                        .color(crate::theme::WARN),
                                );
                            }
                        }
                        None => {
                            ui.label(RichText::new("3D view: this vehicle is not in the 3D scene.").color(crate::theme::TEXT_WEAK));
                        }
                    },
                    None => {
                        ui.label(RichText::new("3D view: no frame yet.").color(crate::theme::TEXT_WEAK));
                    }
                }
            }
        },
        Selection::Landmark(id) => match world.landmarks.get(id) {
            None => {
                ui.label(format!("Landmark {id} is not in this world."));
            }
            Some(l) => {
                ui.label(RichText::new(format!("Landmark {}", l.name)).strong());
                let p = spec.sample_pos(l.sample);
                let h = world.terrain.height_mm(l.sample);
                grid(ui, &mut |ui| {
                    row(ui, "ID", l.id.as_str());
                    row(ui, "Name", l.name.as_str());
                    row(ui, "Sample (i, j)", format!("({}, {})", l.sample.i, l.sample.j));
                    match h {
                        Some(h) => {
                            position_rows(ui, p.with_z(h));
                            row(ui, "Stored elevation", format::stored_elevation(h, q));
                        }
                        None => {
                            row(ui, "Stored elevation", "\u{2014} (sample not loaded)");
                        }
                    }
                });
            }
        },
        Selection::Stop(id) => match world.stops.get(id) {
            None => {
                ui.label(format!("Stop {id} is not in this world."));
            }
            Some(s) => {
                ui.label(RichText::new(format!("Stop {}", s.name)).strong());
                let route = world.routes.get(&s.route_id);
                grid(ui, &mut |ui| {
                    row(ui, "ID", s.id.as_str());
                    row(ui, "Name", s.name.as_str());
                    row(ui, "Route", s.route_id.as_str());
                    row(ui, "Chainage", format::km(s.chainage_um));
                    if let Some(route) = route {
                        let seg = route.segment_at(s.chainage_um);
                        row(ui, "Segment", seg.id.as_str());
                        row(ui, "Segment status", if world.is_segment_closed(&seg.id) { "Closed" } else { "Open" });
                    }
                    if let Some(pos) = world.stop_pos(&s.id) {
                        position_rows(ui, pos);
                    }
                    row(ui, "Dwell", format!("{} ticks (clear weather)", s.dwell_ticks));
                });
            }
        },
        Selection::Entity(id) => match world.entities.get(id) {
            None => {
                ui.label(format!("Object {id} is not in this world."));
            }
            Some(e) => {
                ui.label(RichText::new(format!("{} {}", e.kind.label(), e.id)).strong());
                let (x0, y0, x1, y1) = e.shape.local_footprint_mm(e.status);
                grid(ui, &mut |ui| {
                    row(ui, "ID", e.id.as_str());
                    if !e.name.is_empty() {
                        row(ui, "Name", e.name.as_str());
                    }
                    row(ui, "Kind", e.kind.label());
                    row(ui, "Status", e.status.label());
                    row(
                        ui,
                        "Footprint",
                        format!("{} m \u{d7} {} m", format::mm_as_m3(x1 - x0), format::mm_as_m3(y1 - y0)),
                    );
                    row(ui, "Height", format!("{} m", format::mm_as_m3(e.shape.height_mm(e.status))));
                    row(ui, "Yaw", format::yaw_deg(e.yaw_mdeg));
                    match world.entity_pos(&e.id) {
                        Some(pos) => {
                            position_rows(ui, pos);
                            row(ui, "Ground height", format!("{} m", format::mm_as_m3(pos.z_mm)));
                        }
                        None => {
                            row(ui, "Ground height", "\u{2014} (terrain not loaded)");
                        }
                    }
                    row(ui, "Obstacle", if e.is_obstacle() { "Yes" } else { "No" });
                });
            }
        },
        Selection::Segment(id) => match world.route_of_segment(id) {
            None => {
                ui.label(format!("Segment {id} is not on any route."));
            }
            Some((route, index)) => {
                ui.label(RichText::new(format!("Road segment {id}")).strong());
                let (start, end) = route.segment_range_um(index);
                grid(ui, &mut |ui| {
                    row(ui, "ID", id.as_str());
                    row(ui, "Route", format!("{} ({})", route.name(), route.id()));
                    row(ui, "Chainage", format!("{} \u{2013} {}", format::km(start), format::km(end)));
                    row(ui, "Length", format::km(end - start));
                    row(ui, "Status", if world.is_segment_closed(id) { "Closed" } else { "Open" });
                });
            }
        },
    }
    ui.add_space(6.0);
    if ui.button("Clear selection").clicked() {
        actions.push(UiAction::Select(None));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture_snapshot, fixture_world};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use gor_core::ids::{EntityId, LandmarkId, SegmentId, StopId, VehicleId};
    use gor_core::scene3d::VehicleReadback;

    struct State {
        world: World,
        snapshot: WorldSnapshot,
        selection: Option<Selection>,
        frame: Option<Scene3dFrame>,
        actions: Vec<UiAction>,
    }

    fn harness(selection: Selection, frame: Option<Scene3dFrame>) -> Harness<'static, State> {
        let world = fixture_world();
        let snapshot = fixture_snapshot(&world);
        Harness::builder().with_size(egui::vec2(520.0, 700.0)).build_ui_state(
            |ui, s: &mut State| {
                let a = inspector_panel(ui, &s.world, &s.snapshot, s.selection.as_ref(), s.frame.as_ref());
                s.actions.extend(a);
            },
            State { world, snapshot, selection: Some(selection), frame, actions: Vec::new() },
        )
    }

    #[test]
    fn drone_position_is_shown_in_metres_with_millimetre_precision() {
        let h = harness(Selection::Vehicle(VehicleId::new("drone-1").unwrap()), None);
        h.get_by_label("x 500.257 m");
        h.get_by_label("y 100.000 m");
        h.get_by_label("z 150.000 m");
        h.get_by_label("Ridge camera");
        h.get_by_label("ridge-camera-v1 (01234567)");
        h.get_by_label("0.400 km");
        h.get_by_label("25.0 Wh (50.0 % of 50.0 Wh)");
        h.get_by_label("3D view: no frame yet.");
    }

    #[test]
    fn vehicle_readback_shows_the_difference_in_millimetres() {
        let world = fixture_world();
        let snap = fixture_snapshot(&world);
        let drone = snap.vehicles[0].clone();
        let mut moved = drone.pos;
        moved.z_mm += 3;
        moved.x_mm -= 4;
        let frame = Scene3dFrame {
            tick: snap.tick,
            snapshot_digest: snap.digest(),
            vehicles: vec![VehicleReadback { id: "drone-1".into(), pos: moved }],
            width: 64,
            height: 48,
            render_ms: 1.0,
        };
        assert_eq!(
            readback_line(&frame, &drone).unwrap(),
            "3D view: x 500.253 m y 100.000 m z 150.003 m (\u{394} 5 mm)"
        );
        let exact = Scene3dFrame { vehicles: vec![VehicleReadback { id: "drone-1".into(), pos: drone.pos }], ..frame };
        let h = harness(Selection::Vehicle(drone.id.clone()), Some(exact));
        h.get_by_label("3D view: x 500.257 m y 100.000 m z 150.000 m (\u{394} 0 mm)");
    }

    #[test]
    fn landmark_shows_its_stored_elevation_and_increment() {
        let h = harness(Selection::Landmark(LandmarkId::new("mast-hill").unwrap()), None);
        // Sample (6, 6): 1000 + 108 + 72 + 36 = 1216 quanta of 0.1 m.
        h.get_by_label("121.6 m (stored in 0.1 m increments)");
        h.get_by_label("(6, 6)");
        h.get_by_label("x 600.000 m");
        h.get_by_label("z 121.600 m");
    }

    #[test]
    fn stop_entity_and_segment_details() {
        let h = harness(Selection::Stop(StopId::new("valley-yard").unwrap()), None);
        h.get_by_label("0.300 km");
        h.get_by_label("seg-1");
        h.get_by_label("Open");
        let h = harness(Selection::Entity(EntityId::new("tower-2").unwrap()), None);
        h.get_by_label("Fallen");
        h.get_by_label("Utility tower");
        h.get_by_label("30.000 m \u{d7} 0.800 m");
        let h = harness(Selection::Segment(SegmentId::new("seg-2").unwrap()), None);
        h.get_by_label("Closed");
        // 400 m, then 223.607 m and 100 m of road (km shown to the whole metre).
        h.get_by_label("0.400 km \u{2013} 0.723 km");
    }

    #[test]
    fn clear_selection_emits_select_none() {
        let mut h = harness(Selection::Landmark(LandmarkId::new("low-valley").unwrap()), None);
        h.get_by_label("Clear selection").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Select(None)]);
    }
}
