//! `dump-state`: what the app shows, as JSON, so the self-test can compare the 2D view, the 3D
//! view and the headless runner without looking at pixels.
//!
//! ```json
//! { "screen": "exercise", "tick": 1, "snapshot_digest": "...",
//!   "vehicles": [ { "id": "drone-1", "x_mm": 29647192, "y_mm": 17976818, "z_mm": 224000 } ],
//!   "view2d": { "inspector_text": ["x 29647.192 m", ...], "inspector_mm": { "x_mm": ..., ... } },
//!   "view3d": { "status": "ready", "readback": [ { "id": ..., "x_mm": ... } ], "frame_tick": 1,
//!               "frame_digest": "...", "matches_snapshot": true, "max_delta_mm": 0 } }
//! ```
//!
//! `vehicles` is the one canonical snapshot (what the headless runner prints). `view2d` is read
//! from the labels the inspector drew; `view3d` is what the worker read back from MuJoCo.

use gor_core::scene3d::Scene3dFrame;
use gor_core::snapshot::WorldSnapshot;
use gor_ui::View3dStatus;
use serde_json::{Value, json};

use crate::app_core::{AppCore, Screen};
use crate::script::NodeInfo;

/// The most the 3D read-back may differ from the snapshot, per axis, millimetres (decision D-16).
pub const READBACK_TOLERANCE_MM: i64 = 1;

pub fn status_name(status: &View3dStatus) -> &'static str {
    match status {
        View3dStatus::Starting => "starting",
        View3dStatus::Ready => "ready",
        View3dStatus::Unavailable { .. } => "unavailable",
    }
}

fn screen_name(screen: Screen) -> &'static str {
    match screen {
        Screen::Start => "start",
        Screen::Atlas => "atlas",
        Screen::Exercise => "exercise",
        Screen::Error => "error",
    }
}

/// How a 3D frame compares with the snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match3d {
    pub matches: bool,
    /// Largest per-axis difference between a read-back and the snapshot, millimetres.
    pub max_delta_mm: Option<i64>,
    pub note: String,
}

/// Whether `frame` is a picture of `snapshot`: the same digest, and every vehicle's MuJoCo
/// read-back within [`READBACK_TOLERANCE_MM`] of the snapshot on each axis.
pub fn three_d_matches(snapshot: &WorldSnapshot, frame: Option<&Scene3dFrame>) -> Match3d {
    let Some(frame) = frame else {
        return Match3d { matches: false, max_delta_mm: None, note: "no 3D frame yet".into() };
    };
    if frame.snapshot_digest != snapshot.digest() {
        return Match3d {
            matches: false,
            max_delta_mm: None,
            note: format!("the 3D frame is of tick {}, the snapshot is tick {}", frame.tick, snapshot.tick),
        };
    }
    let mut max_delta = 0i64;
    for v in &snapshot.vehicles {
        let Some(rb) = frame.vehicles.iter().find(|r| r.id == v.id.as_str()) else {
            return Match3d { matches: false, max_delta_mm: None, note: format!("vehicle {} has no 3D read-back", v.id) };
        };
        let delta = [rb.pos.x_mm - v.pos.x_mm, rb.pos.y_mm - v.pos.y_mm, rb.pos.z_mm - v.pos.z_mm]
            .iter()
            .map(|d| d.abs())
            .max()
            .unwrap_or(0);
        max_delta = max_delta.max(delta);
    }
    let ok = max_delta <= READBACK_TOLERANCE_MM;
    Match3d {
        matches: ok,
        max_delta_mm: Some(max_delta),
        note: if ok { String::new() } else { format!("the 3D read-back differs by {max_delta} mm (limit {READBACK_TOLERANCE_MM} mm)") },
    }
}

/// `"x 29647.192 m"` -> `("x", 29647192)`: an exact decimal parse, no floating point.
pub fn parse_position_line(text: &str) -> Option<(char, i64)> {
    let text = text.trim();
    let mut chars = text.chars();
    let axis = chars.next().filter(|c| matches!(c, 'x' | 'y' | 'z'))?;
    let rest = chars.as_str().strip_prefix(' ')?.strip_suffix(" m")?;
    let (negative, digits) = rest.strip_prefix('-').map_or((false, rest), |d| (true, d));
    let (whole, frac) = digits.split_once('.')?;
    if frac.len() != 3 || whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mm = whole.parse::<i64>().ok()?.checked_mul(1000)?.checked_add(frac.parse::<i64>().ok()?)?;
    Some((axis, if negative { -mm } else { mm }))
}

/// The inspector's position (the first `x`, `y` and `z` lines on screen), as text and as millimetres.
fn inspector_position(nodes: &[NodeInfo]) -> Value {
    let mut lines: [Option<(String, i64)>; 3] = [None, None, None];
    for n in nodes {
        for text in [n.value.as_deref(), n.label.as_deref()].into_iter().flatten() {
            if let Some((axis, mm)) = parse_position_line(text) {
                let slot = &mut lines[(axis as u8 - b'x') as usize];
                if slot.is_none() {
                    *slot = Some((text.trim().to_owned(), mm));
                }
            }
        }
    }
    match lines {
        [Some(x), Some(y), Some(z)] => json!({
            "inspector_text": [x.0, y.0, z.0],
            "inspector_mm": { "x_mm": x.1, "y_mm": y.1, "z_mm": z.1 },
        }),
        _ => json!({ "inspector_text": [], "inspector_mm": null }),
    }
}

/// The JSON `dump-state` writes.
pub fn dump_state(core: &AppCore, nodes: &[NodeInfo]) -> Value {
    let Some(s) = core.session.as_ref().filter(|_| core.screen == Screen::Exercise) else {
        return json!({
            "screen": screen_name(core.screen),
            "tick": null,
            "error": core.error.as_ref().map(|e| json!({
                "title": e.title, "asset": e.asset, "message": e.message, "remedy": e.remedy,
            })),
        });
    };
    let snapshot = s.snapshot();
    let panel = &core.three_d.panel;
    let m = three_d_matches(snapshot, panel.frame.as_ref());
    let (reason, remedy) = match &panel.status {
        View3dStatus::Unavailable { reason, remedy } => (Some(reason.clone()), Some(remedy.clone())),
        _ => (None, None),
    };
    json!({
        "screen": screen_name(core.screen),
        "tick": snapshot.tick,
        "paused": s.controller.is_paused(),
        "ticks_per_frame": s.ticks_per_frame,
        "view_mode": s.view.mode.label(),
        "selection": s.view.selection.as_ref().map(gor_core::snapshot::Selection::key),
        "snapshot_digest": snapshot.digest(),
        "vehicles": snapshot.vehicles.iter().map(|v| json!({
            "id": v.id.as_str(), "x_mm": v.pos.x_mm, "y_mm": v.pos.y_mm, "z_mm": v.pos.z_mm,
        })).collect::<Vec<_>>(),
        "view2d": inspector_position(nodes),
        "view3d": {
            "status": status_name(&panel.status),
            "reason": reason,
            "remedy": remedy,
            "detail": core.three_d.details.as_ref().map(|d| d.detail.clone()),
            "readback": panel.frame.as_ref().map(|f| f.vehicles.iter().map(|r| json!({
                "id": r.id, "x_mm": r.pos.x_mm, "y_mm": r.pos.y_mm, "z_mm": r.pos.z_mm,
            })).collect::<Vec<_>>()).unwrap_or_default(),
            "frame_tick": panel.frame.as_ref().map(|f| f.tick),
            "frame_digest": panel.frame.as_ref().map(|f| f.snapshot_digest.clone()),
            "matches_snapshot": m.matches,
            "max_delta_mm": m.max_delta_mm,
            "note": m.note,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_core::geom::PosMm;
    use gor_core::scene3d::VehicleReadback;

    #[test]
    fn position_lines_parse_exactly() {
        assert_eq!(parse_position_line("x 29647.192 m"), Some(('x', 29_647_192)));
        assert_eq!(parse_position_line("z 224.000 m"), Some(('z', 224_000)));
        assert_eq!(parse_position_line("y -0.001 m"), Some(('y', -1)));
        assert_eq!(parse_position_line("y -12.500 m"), Some(('y', -12_500)));
        for bad in ["x 1.5 m", "w 1.000 m", "x 1.000", "3D view: x 1.000 m y 2.000 m", "x  1.000 m", "x .500 m", "x a.000 m"] {
            assert_eq!(parse_position_line(bad), None, "{bad}");
        }
    }

    fn snapshot_and_frame(dx: i64) -> (WorldSnapshot, Scene3dFrame) {
        let assets = gor_cli::AssetRoot::discover(None).unwrap();
        let world = std::sync::Arc::new(
            gor_exercise::ExercisePack::open(&assets.exercise_dir("ridge-road")).unwrap().load_world().unwrap(),
        );
        let mut engine = gor_cli::demo::stage1_engine(world).unwrap();
        engine.advance().unwrap();
        let snap = engine.snapshot().clone();
        let v = &snap.vehicles[0];
        let frame = Scene3dFrame {
            tick: snap.tick,
            snapshot_digest: snap.digest(),
            vehicles: vec![VehicleReadback { id: v.id.to_string(), pos: PosMm::new(v.pos.x_mm + dx, v.pos.y_mm, v.pos.z_mm) }],
            width: 1,
            height: 1,
            render_ms: 1.0,
        };
        (snap, frame)
    }

    #[test]
    fn the_readback_must_be_within_one_millimetre() {
        let (snap, frame) = snapshot_and_frame(0);
        assert_eq!(three_d_matches(&snap, Some(&frame)), Match3d { matches: true, max_delta_mm: Some(0), note: String::new() });
        let (snap, frame) = snapshot_and_frame(1);
        assert!(three_d_matches(&snap, Some(&frame)).matches, "1 mm is allowed");
        let (snap, frame) = snapshot_and_frame(2);
        let m = three_d_matches(&snap, Some(&frame));
        assert!(!m.matches && m.max_delta_mm == Some(2), "{m:?}");
        let (snap, mut frame) = snapshot_and_frame(0);
        frame.snapshot_digest = "other".into();
        assert!(!three_d_matches(&snap, Some(&frame)).matches);
        assert!(!three_d_matches(&snap, None).matches);
    }

    #[test]
    fn the_inspector_position_is_read_from_the_labels() {
        let node = |t: &str| NodeInfo { label: None, value: Some(t.to_owned()), bounds: None, disabled: false, clickable: false };
        let nodes = vec![node("Tick 1 / 900"), node("x 29647.192 m"), node("y 17976.818 m"), node("z 224.000 m"), node("3D view: x 29647.192 m y 17976.818 m z 224.000 m (\u{394} 0 mm)")];
        let v = inspector_position(&nodes);
        assert_eq!(v["inspector_mm"], json!({"x_mm": 29_647_192, "y_mm": 17_976_818, "z_mm": 224_000}));
        assert_eq!(inspector_position(&nodes[..2])["inspector_mm"], Value::Null);
    }
}
