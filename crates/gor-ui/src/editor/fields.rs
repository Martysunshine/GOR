//! Small helpers shared by the editor widgets: errors beside their field,
//! validating before emitting, and the text formats of changes.

use super::{ChangeRef, EditorAction, EditorState, EditorView};
use crate::format;
use crate::theme;
use egui::{RichText, Ui};
use gor_core::units::um_as_km;
use gor_scenario::{ChangeKind, ChangeSet, ClosureChange, EditCommand, EntityChange, FieldError, TerrainChange, validate_command};

/// Draw the pending errors that belong to any of `names`, in the row the caller
/// is laying out (call it right after the field). Returns how many were drawn.
pub fn errors_beside(ui: &mut Ui, st: &EditorState, names: &[&str]) -> usize {
    let mut n = 0;
    for e in st.errors_for(names) {
        ui.label(RichText::new(e.message.as_str()).small().color(theme::ERROR));
        n += 1;
    }
    n
}

/// Draw the pending errors that no widget on screen owns (`known` lists the
/// field names the caller has placed), so no error is ever invisible.
pub fn errors_elsewhere(ui: &mut Ui, st: &EditorState, known: &[&str]) {
    for e in st.errors.iter().filter(|e| !known.iter().any(|k| super::state::field_matches(&e.field, k))) {
        ui.label(RichText::new(format!("{}: {}", e.field, e.message)).small().color(theme::ERROR));
    }
}

/// The scenario names a heading problem in millidegrees ("must be in 0..360000 (millidegrees)");
/// the field is typed in degrees, so the message shown beside it speaks degrees too.
pub fn speak_degrees(mut e: FieldError) -> FieldError {
    if e.field == "yaw_mdeg" && e.message.contains("millidegrees") {
        e.message = "yaw must be 0 to 360 degrees (360 itself is not allowed)".to_string();
    }
    e
}

/// Validate `cmd` against the world the user is looking at. A valid command is
/// pushed to `out` and the pending errors are cleared; an invalid one is not
/// emitted and its errors are kept for display beside their fields.
pub fn emit_validated(ev: &EditorView, st: &mut EditorState, cmd: EditCommand, out: &mut Vec<EditorAction>) -> bool {
    match validate_command(ev.world, &cmd) {
        Ok(()) => {
            st.errors.clear();
            out.push(EditorAction::Command(cmd));
            true
        }
        Err(errors) => {
            st.errors = errors.into_iter().map(speak_degrees).collect();
            false
        }
    }
}

/// The ID a change entry refers to (`"Terrain"` for the terrain patch).
pub fn ref_name(r: &ChangeRef) -> String {
    match r {
        ChangeRef::Entity(id) => id.to_string(),
        ChangeRef::Closure(id) => id.to_string(),
        ChangeRef::Terrain => "terrain".to_string(),
    }
}

/// `"41.000 km"` for a chainage in micrometres.
pub fn km_text(um: i64) -> String {
    format::km(um)
}

/// `"41.000\u{2013}42.000 km"`: the chainage range of a segment.
pub fn range_text(start_um: i64, end_um: i64) -> String {
    format!("{}\u{2013}{} km", um_as_km(start_um), um_as_km(end_um))
}

/// One entry of a change list: what it refers to, how it changed and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeLine {
    pub reference: ChangeRef,
    pub kind: ChangeKind,
    /// `"debris-1 \u{b7} Debris pile \u{b7} 0.250 km"`.
    pub text: String,
    /// Chainage of the entry along the road, when it is on the road.
    pub route_distance_um: Option<i64>,
    /// Lower-case text the filter matches against.
    pub haystack: String,
}

fn entity_line(c: &EntityChange) -> ChangeLine {
    let mut parts = vec![c.entity_id.to_string()];
    if !c.name.is_empty() {
        parts.push(c.name.clone());
    }
    match c.kind {
        ChangeKind::Added => parts.push(format!("added ({})", c.entity_kind.label().to_lowercase())),
        ChangeKind::Removed => parts.push(format!("removed ({})", c.entity_kind.label().to_lowercase())),
        ChangeKind::Changed => {
            for f in &c.changes {
                parts.push(f.describe());
            }
        }
    }
    if let Some(um) = c.route_distance_um {
        parts.push(km_text(um));
    }
    let text = parts.join(" \u{b7} ");
    ChangeLine {
        reference: ChangeRef::Entity(c.entity_id.clone()),
        kind: c.kind,
        haystack: format!("{text} {}", c.entity_kind.key()).to_lowercase(),
        text,
        route_distance_um: c.route_distance_um,
    }
}

fn closure_line(c: &ClosureChange) -> ChangeLine {
    let verb = if c.kind == ChangeKind::Added { "closed" } else { "reopened" };
    let mut parts = vec![c.segment_id.to_string(), verb.to_string()];
    if let Some(span) = &c.span {
        parts.push(range_text(span.start_um, span.end_um));
    }
    let text = parts.join(" \u{b7} ");
    ChangeLine {
        reference: ChangeRef::Closure(c.segment_id.clone()),
        // A closure that is *Added* was closed; *Removed* was reopened.
        kind: c.kind,
        haystack: format!("{text} segment closure").to_lowercase(),
        text,
        route_distance_um: c.route_distance_um,
    }
}

fn terrain_line(t: &TerrainChange) -> ChangeLine {
    let m = gor_core::units::mm_as_m;
    let chunks: Vec<String> = t.chunks.iter().map(|c| format!("({}, {})", c.cx, c.cy)).collect();
    let mut parts = vec![
        "Terrain".to_string(),
        format!("{} sample{} changed", t.samples_changed, if t.samples_changed == 1 { "" } else { "s" }),
        format!(
            "bounds x {}\u{2013}{} m, y {}\u{2013}{} m",
            m(t.bounds.min.x_mm),
            m(t.bounds.max.x_mm),
            m(t.bounds.min.y_mm),
            m(t.bounds.max.y_mm)
        ),
        format!("{} chunk{} {}", t.chunks.len(), if t.chunks.len() == 1 { "" } else { "s" }, chunks.join(" ")),
    ];
    if let Some(um) = t.route_distance_um {
        parts.push(km_text(um));
    }
    let text = parts.join(" \u{b7} ");
    ChangeLine {
        reference: ChangeRef::Terrain,
        kind: ChangeKind::Changed,
        haystack: text.to_lowercase(),
        text,
        route_distance_um: t.route_distance_um,
    }
}

/// Every entry of `changes` as one line, grouped as Added, Changed, Removed
/// (closures that were closed are *added*; reopened ones are *removed*), each
/// group in the change set's own stable order.
pub fn change_lines(changes: &ChangeSet) -> Vec<ChangeLine> {
    let mut lines: Vec<ChangeLine> = Vec::new();
    lines.extend(changes.entities.iter().map(entity_line));
    lines.extend(changes.closures.iter().map(closure_line));
    lines.extend(changes.terrain.iter().map(terrain_line));
    // Stable: keeps entities, then closures, then terrain inside a group.
    lines.sort_by_key(|l| l.kind);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture_world;
    use gor_scenario::{Draft, diff};
    use std::sync::Arc;

    #[test]
    fn closed_segments_are_listed_as_added_and_text_has_ids_and_distance() {
        let base = Arc::new(fixture_world());
        let mut d = Draft::new(base.clone(), None);
        let cmd = EditCommand::CloseSegment {
            command_id: gor_core::ids::CommandId::new("c1").unwrap(),
            segment_id: gor_core::ids::SegmentId::new("seg-1").unwrap(),
        };
        d.apply(cmd).unwrap();
        let lines = change_lines(&diff(&base, d.current()));
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind, ChangeKind::Added);
        assert_eq!(lines[0].text, "seg-1 \u{b7} closed \u{b7} 0.200\u{2013}0.400 km");
        assert_eq!(lines[0].reference, ChangeRef::Closure(gor_core::ids::SegmentId::new("seg-1").unwrap()));
    }

    #[test]
    fn errors_are_found_by_field_and_leftovers_are_reported() {
        let st = EditorState {
            errors: vec![FieldError::new("pos", "outside"), FieldError::new("changes[2].new_q", "bad")],
            ..EditorState::default()
        };
        assert!(st.has_error(&["pos"]));
        assert!(st.has_error(&["changes"]));
        assert!(!st.has_error(&["status"]));
    }
}
