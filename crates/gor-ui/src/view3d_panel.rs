//! The 3D view panel: shows the image rendered by the host's 3D worker, its
//! status, and a consistency line proving which snapshot the image shows.
//!
//! The panel never talks to the worker. The host supplies a
//! [`View3dPanelState`] each frame (status, uploaded image, latest
//! `Scene3dFrame`) and reacts to [`UiAction::Pick3d`] and
//! [`UiAction::Retry3d`]. Orbiting and zooming change only
//! [`ViewState::orbit`](crate::ViewState::orbit), which the host copies into
//! its next `Scene3dRequest`.

use crate::actions::UiAction;
use crate::theme;
use crate::view::ViewState;
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, TextureHandle, TextureId, Ui, Vec2, pos2, vec2};
use gor_core::scene3d::Scene3dFrame;
use gor_core::snapshot::WorldSnapshot;

/// Shown whenever the 3D view cannot run.
pub const FALLBACK_SENTENCE: &str = "The 2D view and the headless runner keep working.";
/// Accessible name of the 3D image widget.
pub const VIEW3D_LABEL: &str = "3D view";

/// Where the 3D worker is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum View3dStatus {
    /// Launched, no frame yet.
    #[default]
    Starting,
    /// Producing frames.
    Ready,
    /// No working 3D backend on this host (or the worker died).
    Unavailable {
        /// What failed, in one line.
        reason: String,
        /// What the user can do about it.
        remedy: String,
    },
}

/// An uploaded 3D image: the host owns the `TextureHandle`, the panel only
/// needs its ID and pixel size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View3dImage {
    pub texture: TextureId,
    pub size_px: [u32; 2],
}

impl View3dImage {
    /// Describe a texture the host keeps alive.
    pub fn from_handle(handle: &TextureHandle) -> Self {
        let [w, h] = handle.size();
        Self { texture: handle.id(), size_px: [w as u32, h as u32] }
    }
}

/// Everything the host tells the panel each frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View3dPanelState {
    pub status: View3dStatus,
    /// The latest uploaded image, if any.
    pub image: Option<View3dImage>,
    /// The worker's answer for that image (tick, snapshot digest, read-backs).
    pub frame: Option<Scene3dFrame>,
    /// What the pack offers for the ground: a map (layers) and a satellite photograph.
    pub ground: GroundChoice,
}

/// What a pack offers to colour the 3D ground with. Both `false` (Ridge Road): no ground row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroundChoice {
    pub has_map: bool,
    pub has_imagery: bool,
}

/// Names of the ground controls of the 3D panel (also their accessible names).
pub const SATELLITE_LABEL: &str = "Satellite";
pub const MAP_LABEL: &str = "Map";
pub const ROADS_OVER_PHOTO_LABEL: &str = "Roads over photo";
/// Shown instead of the switch when a pack has map layers but no imagery.
pub const MAP_ONLY_NOTE: &str = "Ground: map (this pack has no satellite imagery)";

/// The ground row above the 3D image: Satellite / Map and the road overlay, or a note.
fn ground_row(ui: &mut Ui, choice: GroundChoice, view: &mut ViewState) {
    if !choice.has_map && !choice.has_imagery {
        return;
    }
    ui.horizontal(|ui| {
        if choice.has_imagery {
            ui.label(RichText::new("Ground:").color(theme::TEXT_WEAK));
            let g = &mut view.ground3d;
            if ui.add(egui::Button::selectable(g.satellite, SATELLITE_LABEL)).on_hover_text("The Sentinel-2 photograph.").clicked() {
                g.satellite = true;
            }
            if ui.add(egui::Button::selectable(!g.satellite, MAP_LABEL)).on_hover_text("Land cover painted from OpenStreetMap.").clicked() {
                g.satellite = false;
            }
            let satellite = g.satellite;
            ui.add_enabled(satellite, egui::Checkbox::new(&mut g.roads_over_photo, ROADS_OVER_PHOTO_LABEL));
        } else {
            ui.label(RichText::new(MAP_ONLY_NOTE).small().color(theme::TEXT_WEAK));
        }
    });
}

/// `"3D frame: tick N · snapshot ✓ matches"` when the frame's digest equals
/// the current snapshot's, `"3D frame: tick N · behind (current tick M)"` when
/// it is from an earlier tick, and `"3D frame: tick N · differs from snapshot
/// (current tick M)"` otherwise (e.g. after a reset or an edit).
pub fn consistency_line(frame: &Scene3dFrame, snapshot: &WorldSnapshot, snapshot_digest: &str) -> String {
    if frame.snapshot_digest == snapshot_digest {
        format!("3D frame: tick {} \u{b7} snapshot \u{2713} matches", frame.tick)
    } else if frame.tick < snapshot.tick {
        format!("3D frame: tick {} \u{b7} behind (current tick {})", frame.tick, snapshot.tick)
    } else {
        format!("3D frame: tick {} \u{b7} differs from snapshot (current tick {})", frame.tick, snapshot.tick)
    }
}

/// Fit an image of `size_px` inside `area`, keeping its aspect ratio, centred.
pub fn fit_image(area: Rect, size_px: [u32; 2]) -> Rect {
    let (w, h) = (size_px[0].max(1) as f32, size_px[1].max(1) as f32);
    let scale = (area.width() / w).min(area.height() / h);
    Rect::from_center_size(area.center(), vec2(w * scale, h * scale))
}

/// The 3D panel. `snapshot_digest` is `snapshot.digest()`, computed once per frame by the caller.
pub fn view3d_panel(
    ui: &mut Ui,
    state: &View3dPanelState,
    snapshot: &WorldSnapshot,
    snapshot_digest: &str,
    view: &mut ViewState,
) -> Vec<UiAction> {
    let mut actions = Vec::new();
    // egui 0.37 panels shrink to their contents on the next frame. A status line
    // is narrow, so claim the whole width: otherwise a split view would collapse
    // to its minimum width as soon as the first frame has been drawn.
    ui.set_min_width(ui.available_width());
    if !matches!(state.status, View3dStatus::Unavailable { .. }) {
        ground_row(ui, state.ground, view);
    }
    match &state.status {
        View3dStatus::Unavailable { reason, remedy } => {
            view.view3d_rect = None;
            egui::Frame::new().inner_margin(16.0).show(ui, |ui| {
                ui.label(RichText::new(format!("3D view unavailable: {reason}")).color(theme::ERROR).strong());
                ui.label(remedy.as_str());
                if ui.button("Retry").on_hover_text("Try to start the 3D view again.").clicked() {
                    actions.push(UiAction::Retry3d);
                }
                ui.label(RichText::new(FALLBACK_SENTENCE).color(theme::TEXT_WEAK));
            });
        }
        View3dStatus::Starting => {
            reserve_area(ui, view);
            ui.label(RichText::new("Starting the 3D view\u{2026}").color(theme::TEXT_WEAK));
        }
        View3dStatus::Ready => match &state.image {
            None => {
                reserve_area(ui, view);
                ui.label(RichText::new("Waiting for the first 3D frame\u{2026}").color(theme::TEXT_WEAK));
            }
            Some(image) => {
                let line_h = 22.0;
                let avail = ui.available_size().max(vec2(64.0, 64.0 + line_h));
                let (outer, _) = ui.allocate_exact_size(vec2(avail.x, avail.y - line_h), Sense::hover());
                view.view3d_rect = Some(outer);
                let img_rect = fit_image(outer, image.size_px);
                let painter = ui.painter_at(outer);
                painter.rect_filled(outer, 0.0, theme::CANVAS_BG);
                painter.image(image.texture, img_rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                let id = ui.make_persistent_id("gor.view3d");
                let response = ui.interact(img_rect, id, Sense::click_and_drag()).accessible_name(VIEW3D_LABEL);
                orbit_input(ui, &response, view);
                if response.clicked()
                    && let Some(p) = response.interact_pointer_pos()
                {
                    let n = (p - img_rect.min) / img_rect.size();
                    actions.push(UiAction::Pick3d { norm_x: n.x.clamp(0.0, 1.0), norm_y: n.y.clamp(0.0, 1.0) });
                }
                painter.text(
                    outer.left_top() + vec2(8.0, 6.0),
                    Align2::LEFT_TOP,
                    "Drag to orbit \u{b7} scroll to zoom \u{b7} click to select",
                    FontId::proportional(11.0),
                    theme::TEXT_WEAK,
                );
                match &state.frame {
                    Some(frame) => {
                        let line = consistency_line(frame, snapshot, snapshot_digest);
                        let color = if frame.snapshot_digest == snapshot_digest { theme::OK } else { theme::WARN };
                        ui.label(RichText::new(line).color(color));
                    }
                    None => {
                        ui.label(RichText::new("3D frame: none yet").color(theme::TEXT_WEAK));
                    }
                }
            }
        },
    }
    actions
}

/// Remember the area the image will occupy so the host can request the right size.
fn reserve_area(ui: &Ui, view: &mut ViewState) {
    let r = ui.available_rect_before_wrap();
    view.view3d_rect = (r.width() >= 1.0 && r.height() >= 1.0).then_some(r);
}

fn orbit_input(ui: &Ui, response: &egui::Response, view: &mut ViewState) {
    if response.dragged() {
        let d = response.drag_delta();
        let o = &mut view.orbit;
        o.azimuth_deg = (o.azimuth_deg - f64::from(d.x) * 0.4).rem_euclid(360.0);
        o.elevation_deg = (o.elevation_deg - f64::from(d.y) * 0.3).clamp(-89.0, -2.0);
    }
    if response.hovered() {
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = f64::from(zoom) * (f64::from(scroll) * 0.0015).exp();
        if (factor - 1.0).abs() > 1e-6 {
            view.orbit.distance_m = (view.orbit.distance_m / factor).clamp(2.0, 200_000.0);
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture_snapshot, fixture_world};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    struct State {
        panel: View3dPanelState,
        snapshot: WorldSnapshot,
        view: ViewState,
        actions: Vec<UiAction>,
    }

    #[test]
    fn the_ground_row_switches_satellite_and_map_or_says_there_is_no_photograph() {
        let snap = fixture_snapshot(&fixture_world());
        let ground = |has_map, has_imagery| View3dPanelState {
            status: View3dStatus::Ready,
            image: image(),
            frame: Some(frame_for(&snap)),
            ground: GroundChoice { has_map, has_imagery },
        };
        let mut h = harness(ground(true, true));
        h.run();
        assert!(h.state().view.ground3d.satellite, "Satellite by default");
        h.get_by_label(MAP_LABEL).click();
        h.run();
        assert!(!h.state().view.ground3d.satellite);
        h.get_by_label(SATELLITE_LABEL).click();
        h.run();
        assert!(h.state().view.ground3d.satellite);
        assert!(!h.state().view.ground3d.roads_over_photo, "roads over the photo are off by default");
        h.get_by_label(ROADS_OVER_PHOTO_LABEL).click();
        h.run();
        assert!(h.state().view.ground3d.roads_over_photo);
        assert!(h.state().actions.is_empty(), "view state only");
        // Layers without a photograph: Map only, and a note says why.
        let h = harness(ground(true, false));
        h.get_by_label(MAP_ONLY_NOTE);
        assert!(h.query_by_label(SATELLITE_LABEL).is_none());
        // Ridge Road: no row at all.
        let h = harness(ground(false, false));
        assert!(h.query_by_label(MAP_ONLY_NOTE).is_none() && h.query_by_label(MAP_LABEL).is_none());
    }

    fn harness(panel: View3dPanelState) -> Harness<'static, State> {
        let world = fixture_world();
        let snapshot = fixture_snapshot(&world);
        Harness::builder().with_size(egui::vec2(640.0, 480.0)).with_context_setup(crate::theme::apply).build_ui_state(
            |ui, s: &mut State| {
                let digest = s.snapshot.digest();
                let a = view3d_panel(ui, &s.panel, &s.snapshot, &digest, &mut s.view);
                s.actions.extend(a);
            },
            State { panel, snapshot, view: ViewState::default(), actions: Vec::new() },
        )
    }

    fn frame_for(snapshot: &WorldSnapshot) -> Scene3dFrame {
        Scene3dFrame {
            tick: snapshot.tick,
            snapshot_digest: snapshot.digest(),
            vehicles: Vec::new(),
            width: 320,
            height: 240,
            render_ms: 4.0,
        }
    }

    fn image() -> Option<View3dImage> {
        Some(View3dImage { texture: TextureId::Managed(0), size_px: [320, 240] })
    }

    #[test]
    fn unavailable_explains_offers_retry_and_reassures() {
        let mut h = harness(View3dPanelState {
            status: View3dStatus::Unavailable {
                reason: "no OpenGL 3.3 context".into(),
                remedy: "Update the graphics driver, then press Retry.".into(),
            },
            ..Default::default()
        });
        h.get_by_label("3D view unavailable: no OpenGL 3.3 context");
        h.get_by_label("Update the graphics driver, then press Retry.");
        h.get_by_label(FALLBACK_SENTENCE);
        h.get_by_label("Retry").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Retry3d]);
    }

    #[test]
    fn ready_frame_matching_the_snapshot_says_so() {
        let world = fixture_world();
        let snap = fixture_snapshot(&world);
        let h = harness(View3dPanelState { status: View3dStatus::Ready, image: image(), frame: Some(frame_for(&snap)), ground: GroundChoice::default() });
        h.get_by_label("3D frame: tick 1 \u{b7} snapshot \u{2713} matches");
        assert!(h.state().view.view3d_rect.is_some());
    }

    #[test]
    fn older_frame_is_reported_behind() {
        let world = fixture_world();
        let mut snap = fixture_snapshot(&world);
        snap.tick = 0;
        let old = frame_for(&snap); // rendered at tick 0
        let h = harness(View3dPanelState { status: View3dStatus::Ready, image: image(), frame: Some(old), ground: GroundChoice::default() });
        h.get_by_label("3D frame: tick 0 \u{b7} behind (current tick 1)");
    }

    #[test]
    fn clicking_the_image_picks_with_normalised_coordinates_and_drag_orbits() {
        let world = fixture_world();
        let snap = fixture_snapshot(&world);
        let mut h = harness(View3dPanelState { status: View3dStatus::Ready, image: image(), frame: Some(frame_for(&snap)), ground: GroundChoice::default() });
        let img = h.get_by_label(VIEW3D_LABEL).rect();
        let at = img.min + img.size() * vec2(0.25, 0.75);
        h.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        }
        h.run();
        match h.state().actions.as_slice() {
            [UiAction::Pick3d { norm_x, norm_y }] => {
                assert!((norm_x - 0.25).abs() < 0.01 && (norm_y - 0.75).abs() < 0.01, "{norm_x} {norm_y}");
            }
            other => panic!("expected one Pick3d, got {other:?}"),
        }
        // Drag: orbit changes, no action is emitted.
        h.state_mut().actions.clear();
        let az0 = h.state().view.orbit.azimuth_deg;
        let start = img.center();
        h.event(egui::Event::PointerMoved(start));
        h.event(egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        for i in 1..=5 {
            h.event(egui::Event::PointerMoved(start + vec2(10.0 * i as f32, 0.0)));
        }
        h.event(egui::Event::PointerButton {
            pos: start + vec2(50.0, 0.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.run();
        assert_ne!(h.state().view.orbit.azimuth_deg, az0);
        assert!(h.state().actions.is_empty());
    }

    #[test]
    fn starting_and_waiting_states_render() {
        let h = harness(View3dPanelState::default());
        h.get_by_label("Starting the 3D view\u{2026}");
        let h = harness(View3dPanelState { status: View3dStatus::Ready, image: None, frame: None, ground: GroundChoice::default() });
        h.get_by_label("Waiting for the first 3D frame\u{2026}");
    }
}
