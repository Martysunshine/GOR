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
use gor_ui::{PlaybackStatus, View3dStatus};
use serde_json::{Value, json};

use crate::app_core::{AppCore, ExerciseSession, Mode, Screen};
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

/// A value of the dump as text, by dotted path (`run.finished`, `edit.history.0`): strings as they
/// are, numbers and booleans as written, anything else as compact JSON.
pub fn json_text(json: &Value, path: &str) -> Option<String> {
    let mut at = json;
    for part in path.split('.') {
        at = match at {
            Value::Object(map) => map.get(part)?,
            Value::Array(items) => items.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(match at {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

fn names<T: ToString>(items: impl IntoIterator<Item = T>) -> Vec<String> {
    items.into_iter().map(|i| i.to_string()).collect()
}

/// The state of the editor: what is open, what changed, what the world looks like.
fn edit_json(s: &ExerciseSession) -> Value {
    let e = &s.edit;
    let world = e.draft.current();
    let fallen: Vec<String> =
        world.entities.values().filter(|x| x.status == gor_core::entity::EntityStatus::Fallen).map(|x| x.id.to_string()).collect();
    let debris = world.entities.values().filter(|x| x.kind == gor_core::entity::EntityKind::Debris).count();
    let changed: Vec<Value> = e
        .changes
        .entities
        .iter()
        .map(|c| json!({ "id": c.entity_id.as_str(), "kind": c.kind.label(), "entity_kind": c.entity_kind.key() }))
        .collect();
    json!({
        "revision_id": e.open_id.as_ref().map(ToString::to_string),
        "revision_label": e.parent_label(),
        "dirty": e.dirty,
        "command_count": e.draft.command_count(),
        "can_undo": e.draft.can_undo(),
        "can_redo": e.draft.can_redo(),
        "state_hash": e.state_hash(),
        "history": names(e.history.iter().map(|h| h.summary.as_str())),
        "changes": e.changes.summary_lines(),
        "changed_entities": changed,
        "terrain_changed": e.changes.terrain.is_some(),
        "closed_segments": names(world.closed_segments.iter()),
        "fallen": fallen,
        "has_vy_vacant_house": world.entities.contains_key(&gor_core::ids::EntityId::new("vy-vacant-house").expect("valid id")),
        "debris_count": debris,
        "entity_count": world.entities.len(),
        "revisions": e.rows.iter().map(|r| json!({
            "id": r.id.as_str(), "label": r.label, "commands": r.command_count, "is_head": r.is_head,
        })).collect::<Vec<_>>(),
        "save_dialog_open": e.st.save_open,
        "errors": e.st.errors.iter().map(|f| format!("{}: {}", f.field, f.message)).collect::<Vec<_>>(),
        "tool": e.st.tool.label(),
        "journal_commands": e.journal.as_ref().map(gor_store::DraftJournal::len),
        "recover_offer": e.recover.as_ref().map(|r| json!({ "draft": r.draft_id, "commands": r.commands })),
        "branch_offer": e.branch.as_ref().map(|b| b.message.clone()),
    })
}

fn profiles_json(s: &ExerciseSession) -> Value {
    let p = &s.profiles;
    let latest: serde_json::Map<String, Value> = p
        .registry
        .ids()
        .filter_map(|id| {
            let v = p.registry.latest(id)?;
            Some((
                id.to_string(),
                json!({
                    "version": v.version,
                    "versions": p.registry.versions(id).len(),
                    "hash": v.hash,
                    "name": v.profile.display_name,
                    "on_service_outage": v.profile.on_service_outage.key(),
                }),
            ))
        })
        .collect();
    json!({
        "ids": names(p.registry.ids()),
        "latest": latest,
        "drafts": p.drafts.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
        "feedback": p.feedback.as_ref().map(gor_ui::run_ui::ProfileFeedback::text),
    })
}

fn run_json(s: &ExerciseSession) -> Value {
    let Some(r) = &s.run else { return Value::Null };
    let (manifest, final_tick) = match (&r.data, &r.controller) {
        (Some(d), _) => (Some(&d.record.manifest), d.record.states.len().saturating_sub(1) as u64),
        (None, Some(c)) => (Some(c.engine().manifest()), c.engine().tick()),
        (None, None) => (None, 0),
    };
    let summary = r.data.as_ref().map(|d| &d.record.summary);
    let event_count = match (&r.data, &r.controller) {
        (Some(d), _) => d.record.events.len(),
        (None, Some(c)) => c.engine().events().events().len(),
        (None, None) => 0,
    };
    json!({
        "live": r.is_live(),
        "finished": r.data.is_some(),
        "paused": r.controller.as_ref().map(gor_sim::RunController::is_paused),
        "tick": r.tick(),
        "final_tick": final_tick,
        "cursor_tick": r.cursor.tick,
        "replaying": r.cursor.playing,
        "revision": r.revision_label,
        "world_revision_id": r.world.exercise.revision_id.as_ref().map(ToString::to_string),
        "plan_id": manifest.map(|m| m.plan.plan_id.to_string()),
        "title": manifest.map(|m| m.plan.title.clone()),
        "manifest_hash": manifest.map(gor_sim::RunManifest::manifest_hash),
        "event_digest": summary.map(|x| x.event_digest.clone()),
        "event_count": event_count,
        "outage_ticks": summary.map(|x| x.outage_ticks),
        "comparable": summary.map(|x| x.comparable),
        "saved_as": r.saved_as.as_ref().map(ToString::to_string),
        "manifest_path": r.manifest_path.as_ref().map(|p| p.display().to_string()),
        "vehicles": summary.map(|x| x.vehicles.iter().map(|v| json!({
            "id": v.vehicle_id.as_str(),
            "completed_stops": names(v.completed_stops.iter()),
            "assigned_stops": names(v.assigned_stops.iter()),
            "first_blocked_tick": v.first_blocked.as_ref().map(|b| b.tick),
            "first_blocked_segment": v.first_blocked.as_ref().map(|b| b.segment_id.to_string()),
            "captured": v.captured, "delivered": v.delivered, "delayed": v.delayed, "overflow": v.overflow, "undelivered": v.undelivered,
        })).collect::<Vec<_>>()),
    })
}

fn compare_json(s: &ExerciseSession) -> Value {
    use gor_ui::compare_ui::{ExportOutcome, ImportOutcome, RerunOutcome, cause_rows};
    let c = &s.compare;
    let loaded = c.loaded.as_ref();
    json!({
        "choices": c.choices.len(),
        "baseline": c.baseline.as_ref().map(ToString::to_string),
        "variant": c.variant.as_ref().map(ToString::to_string),
        "locked": c.state.locked,
        "cursor_tick": c.cursor_tick,
        "summary": loaded.map(|l| l.comparison.summary_lines()),
        "matched": loaded.map(|l| l.comparison.is_matched()),
        "comparable": loaded.map(|l| l.comparison.is_comparable()),
        "causes": loaded.map(|l| cause_rows(&l.comparison).iter().map(|r| format!("{}: {}", r.title, r.cause)).collect::<Vec<_>>()),
        "answers": loaded.map(|l| l.answers.text_lines()),
        "evidence": c.evidence.as_ref().map(|e| json!({ "cursor_tick": e.cursor_tick, "events": e.event_seqs.len(), "description": e.description })),
        "export": c.export.as_ref().map(|e| match e {
            ExportOutcome::Done(r) => json!({ "ok": true, "path": r.path, "bytes": r.bytes, "sha256": r.sha256 }),
            ExportOutcome::Failed(m) => json!({ "ok": false, "message": m }),
        }),
        "import": c.import.as_ref().map(|i| match i {
            ImportOutcome::Imported(x) => json!({ "ok": true, "runs": x.runs, "revisions": x.revisions, "profiles": x.profiles, "assets": x.asset_count }),
            ImportOutcome::Failed(f) => json!({ "ok": false, "asset": f.asset, "message": f.message }),
        }),
        "rerun": c.rerun.as_ref().map(|r| match r {
            RerunOutcome::Reproduced { event_digest } => json!({ "outcome": "Reproduced", "event_digest": event_digest }),
            RerunOutcome::NotReproduced { what_differs } => json!({ "outcome": "NotReproduced", "what_differs": what_differs }),
            RerunOutcome::NotAttempted { reason } => json!({ "outcome": "NotAttempted", "reason": reason }),
        }),
        "report_path": c.report_path.as_ref().map(|p| p.display().to_string()),
    })
}

/// The JSON `dump-state` writes.
pub fn dump_state(core: &AppCore, nodes: &[NodeInfo]) -> Value {
    let store = match &core.store {
        Ok(st) => json!({ "ok": true, "dir": st.root().display().to_string() }),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    let Some(s) = core.session.as_ref().filter(|_| core.screen == Screen::Exercise) else {
        return json!({
            "screen": screen_name(core.screen),
            "mode": null,
            "tick": null,
            "store": store,
            "error": core.error.as_ref().map(|e| json!({
                "title": e.title, "asset": e.asset, "message": e.message, "remedy": e.remedy,
            })),
        });
    };
    let snapshot = s.displayed_snapshot();
    let panel = &core.three_d.panel;
    let m = three_d_matches(snapshot, panel.frame.as_ref());
    let (reason, remedy) = match &panel.status {
        View3dStatus::Unavailable { reason, remedy } => (Some(reason.clone()), Some(remedy.clone())),
        _ => (None, None),
    };
    json!({
        "screen": screen_name(core.screen),
        "mode": s.mode.key(),
        "tick": snapshot.tick,
        "paused": match (s.mode, &s.run) { (Mode::Run, Some(r)) => r.playback(1).is_paused(), _ => s.controller.is_paused() },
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
        "notice": s.notice.as_ref().map(|n| json!({ "text": n.text, "error": n.error })),
        "store": store,
        "baseline_base_hash": s.baseline.exercise.base_hash,
        "edit": edit_json(s),
        "profiles": profiles_json(s),
        "setup": {
            "vehicles": s.setup.state.vehicles.len(),
            "outages": s.setup.state.outages.len(),
            "plan_errors": s.setup.plan_errors.iter().map(|e| format!("{}: {}", e.field, e.message)).collect::<Vec<_>>(),
        },
        "run": run_json(s),
        "compare": compare_json(s),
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
        let node = |t: &str| NodeInfo { id: egui::accesskit::NodeId(0), role: egui::accesskit::Role::Label, label: None, value: Some(t.to_owned()), bounds: None, disabled: false, clickable: false };
        let nodes = vec![node("Tick 1 / 900"), node("x 29647.192 m"), node("y 17976.818 m"), node("z 224.000 m"), node("3D view: x 29647.192 m y 17976.818 m z 224.000 m (\u{394} 0 mm)")];
        let v = inspector_position(&nodes);
        assert_eq!(v["inspector_mm"], json!({"x_mm": 29_647_192, "y_mm": 17_976_818, "z_mm": 224_000}));
        assert_eq!(inspector_position(&nodes[..2])["inspector_mm"], Value::Null);
    }
}
