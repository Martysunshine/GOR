//! The editor's own UI state: active tool, tool parameters, pending errors,
//! the save dialog, the compare toggles and the drag in progress.
//!
//! None of it is canonical: the draft lives in the host.

use super::ChangeRef;
use egui::Pos2;
use gor_core::entity::EntityKind;
use gor_core::geom::PointMm;
use gor_core::ids::{EntityId, RevisionId, SegmentId};
use gor_core::units::parse_decimal;
use gor_scenario::{FieldError, Falloff};
use std::collections::BTreeSet;

/// What a click on the map does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EditorTool {
    /// Pick objects (the normal map behaviour).
    #[default]
    Select,
    /// Place a new object of [`EditorState::add_kind`].
    AddObject,
    /// Drag the selected object.
    Move,
    /// Click an object to remove it.
    Delete,
    /// Pick an object, then choose its status in the inspector.
    SetStatus,
    /// Click the road to close the segment under the cursor.
    CloseSegment,
    /// Click the road to reopen the segment under the cursor.
    ReopenSegment,
    /// Click to raise a circular patch of terrain.
    RaiseTerrain,
    /// Click to lower a circular patch of terrain.
    LowerTerrain,
}

impl EditorTool {
    /// All tools in toolbar order.
    pub const ALL: [EditorTool; 9] = [
        EditorTool::Select,
        EditorTool::AddObject,
        EditorTool::Move,
        EditorTool::Delete,
        EditorTool::SetStatus,
        EditorTool::CloseSegment,
        EditorTool::ReopenSegment,
        EditorTool::RaiseTerrain,
        EditorTool::LowerTerrain,
    ];

    /// Toolbar label (also the button's accessible name).
    pub fn label(self) -> &'static str {
        match self {
            EditorTool::Select => "Select",
            EditorTool::AddObject => "Add object",
            EditorTool::Move => "Move",
            EditorTool::Delete => "Delete",
            EditorTool::SetStatus => "Set status",
            EditorTool::CloseSegment => "Close segment",
            EditorTool::ReopenSegment => "Reopen segment",
            EditorTool::RaiseTerrain => "Raise terrain",
            EditorTool::LowerTerrain => "Lower terrain",
        }
    }

    /// One sentence on what the tool does, shown in the tool options.
    pub fn hint(self) -> &'static str {
        match self {
            EditorTool::Select => "Click an object, stop or road segment on the map to inspect it.",
            EditorTool::AddObject => "Choose a kind, then click the map to place it.",
            EditorTool::Move => "Select an object, then drag it on the map. The move is applied when you release.",
            EditorTool::Delete => "Click an object on the map to remove it.",
            EditorTool::SetStatus => "Select an object, then choose its status under Edit object.",
            EditorTool::CloseSegment => "Click the road to close the segment under the cursor. Placing objects never closes a road.",
            EditorTool::ReopenSegment => "Click a closed segment of the road to reopen it.",
            EditorTool::RaiseTerrain => "Click the map to raise a circular patch of terrain.",
            EditorTool::LowerTerrain => "Click the map to lower a circular patch of terrain.",
        }
    }

    /// Whether a click on the map still selects objects (the original canvas
    /// behaviour). The tools that act on a click do not select.
    pub fn selects_on_click(self) -> bool {
        matches!(self, EditorTool::Select | EditorTool::Move | EditorTool::SetStatus)
    }

    /// Raise or lower.
    pub fn is_brush(self) -> bool {
        matches!(self, EditorTool::RaiseTerrain | EditorTool::LowerTerrain)
    }
}

/// An object being dragged with the Move tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragState {
    pub entity: EntityId,
    /// Where it was when the drag started.
    pub from: PointMm,
    /// Where it would land now.
    pub to: PointMm,
    /// Object position minus the pointer position at the start, so the object
    /// does not jump to the cursor.
    pub grab_offset_mm: (i64, i64),
}

/// A navigation waiting for the user to confirm that unsaved edits are lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingOpen {
    Baseline,
    Revision(RevisionId),
}

/// Edit buffers of the selected object's pose fields.
#[derive(Clone, Debug, Default)]
pub(crate) struct PoseBuffer {
    pub entity: Option<EntityId>,
    /// The pose the texts were loaded from.
    pub loaded: Option<(PointMm, i32)>,
    pub x: String,
    pub y: String,
    pub yaw: String,
}

/// State of the editor widgets.
#[derive(Clone, Debug)]
pub struct EditorState {
    pub tool: EditorTool,
    /// Kind placed by the Add tool.
    pub add_kind: EntityKind,
    /// Optional height override (metres) for the Add tool; empty = the default.
    pub add_height_text: String,
    /// Brush radius in metres (16 to 400).
    pub brush_radius_text: String,
    /// Brush strength in metres (0.1 to 100); the tool decides the sign.
    pub brush_delta_text: String,
    pub brush_falloff: Falloff,
    /// The road segment picked last.
    pub selected_segment: Option<SegmentId>,
    /// The map point last clicked with a placing tool, or under the brush.
    pub last_point: Option<PointMm>,
    /// Validation errors of the command the user tried last, plus anything the
    /// host reports with [`EditorState::report`]. Each is shown beside the
    /// field it names.
    pub errors: Vec<FieldError>,
    /// The save dialog is open.
    pub save_open: bool,
    /// The label typed in the save dialog.
    pub save_label: String,
    /// "Compare with parent" is on.
    pub compare: bool,
    /// Outline everything in the change set against the baseline on the map.
    pub show_changed: bool,
    /// Draw the highlights ticked in the compare panel ("Toggle changed objects").
    pub show_highlights: bool,
    /// Filter text of the compare panel.
    pub change_filter: String,
    /// Entries ticked in the compare panel.
    pub highlight: BTreeSet<ChangeRef>,
    /// The entry last clicked in the compare panel.
    pub selected_change: Option<ChangeRef>,
    /// "Discard changes" was pressed once and waits for confirmation.
    pub confirm_discard: bool,
    /// Opening another revision waits for confirmation (there are unsaved edits).
    pub pending_open: Option<PendingOpen>,
    /// The Move drag in progress.
    pub drag: Option<DragState>,
    /// The pointer position of the last press that may become a click.
    pub press: Option<Pos2>,
    pub(crate) pose: PoseBuffer,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            tool: EditorTool::Select,
            add_kind: EntityKind::Debris,
            add_height_text: String::new(),
            brush_radius_text: "48".to_string(),
            brush_delta_text: "1.5".to_string(),
            brush_falloff: Falloff::Smooth,
            selected_segment: None,
            last_point: None,
            errors: Vec::new(),
            save_open: false,
            save_label: String::new(),
            compare: false,
            show_changed: false,
            show_highlights: true,
            change_filter: String::new(),
            highlight: BTreeSet::new(),
            selected_change: None,
            confirm_discard: false,
            pending_open: None,
            drag: None,
            press: None,
            pose: PoseBuffer::default(),
        }
    }
}

/// Whether an error on `field` belongs to the widget named `name`
/// (`pos` owns `pos` and `pos.x_mm`; `changes` owns `changes[3].new_q`).
pub fn field_matches(field: &str, name: &str) -> bool {
    field == name
        || field.strip_prefix(name).is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
}

impl EditorState {
    /// Switch tool; leaves nothing half-done behind.
    pub fn set_tool(&mut self, tool: EditorTool) {
        if self.tool != tool {
            self.tool = tool;
            self.errors.clear();
            self.drag = None;
            self.press = None;
        }
    }

    /// Show these errors beside their fields (the host calls this when
    /// `Draft::apply` refuses a command).
    pub fn report(&mut self, errors: Vec<FieldError>) {
        self.errors = errors;
    }

    pub fn clear_errors(&mut self) {
        self.errors.clear();
    }

    /// The errors that belong to any of `names`.
    pub fn errors_for<'a>(&'a self, names: &'a [&str]) -> impl Iterator<Item = &'a FieldError> + 'a {
        self.errors.iter().filter(move |e| names.iter().any(|n| field_matches(&e.field, n)))
    }

    /// Whether any error belongs to one of `names`.
    pub fn has_error(&self, names: &[&str]) -> bool {
        self.errors_for(names).next().is_some()
    }

    /// Open the save dialog.
    pub fn open_save_dialog(&mut self) {
        self.save_open = true;
        self.errors.retain(|e| !field_matches(&e.field, "label"));
    }

    /// The host saved the revision: forget the label.
    pub fn saved(&mut self) {
        self.save_open = false;
        self.save_label.clear();
        self.errors.clear();
    }

    /// The host could not save: reopen the dialog with the reason beside the label.
    pub fn save_failed(&mut self, errors: Vec<FieldError>) {
        self.save_open = true;
        self.errors = errors;
    }

    /// The Add tool's height override in millimetres, `None` when empty.
    pub fn add_height_mm(&self) -> Result<Option<i64>, FieldError> {
        let text = self.add_height_text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        parse_decimal(text, 3).map(Some).map_err(|e| FieldError::new("shape.height_mm", e.to_string()))
    }

    /// The brush radius in millimetres.
    pub fn brush_radius_mm(&self) -> Result<i64, FieldError> {
        parse_decimal(self.brush_radius_text.trim(), 3).map_err(|e| FieldError::new("radius_mm", e.to_string()))
    }

    /// The brush strength in millimetres, signed by the active tool
    /// (positive raises, negative lowers).
    pub fn brush_delta_mm(&self) -> Result<i64, FieldError> {
        let magnitude = parse_decimal(self.brush_delta_text.trim(), 3)
            .map_err(|e| FieldError::new("delta_mm", e.to_string()))?
            .abs();
        Ok(if self.tool == EditorTool::LowerTerrain { -magnitude } else { magnitude })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_names_own_their_sub_fields() {
        assert!(field_matches("pos", "pos"));
        assert!(field_matches("pos.x_mm", "pos"));
        assert!(field_matches("changes[3].new_q", "changes"));
        assert!(!field_matches("position", "pos"));
        assert!(!field_matches("pos", "pos.x_mm"));
    }

    #[test]
    fn brush_texts_parse_exactly_and_the_tool_signs_the_delta() {
        let mut st = EditorState::default();
        assert_eq!(st.brush_radius_mm(), Ok(48_000));
        st.tool = EditorTool::RaiseTerrain;
        assert_eq!(st.brush_delta_mm(), Ok(1_500));
        st.tool = EditorTool::LowerTerrain;
        assert_eq!(st.brush_delta_mm(), Ok(-1_500));
        st.brush_radius_text = "48.0005".into();
        assert_eq!(st.brush_radius_mm().unwrap_err().field, "radius_mm");
        st.brush_delta_text = "abc".into();
        assert_eq!(st.brush_delta_mm().unwrap_err().field, "delta_mm");
    }

    #[test]
    fn changing_tool_clears_pending_state() {
        let mut st = EditorState::default();
        st.errors.push(FieldError::new("pos", "x"));
        st.set_tool(EditorTool::Delete);
        assert!(st.errors.is_empty());
    }
}
