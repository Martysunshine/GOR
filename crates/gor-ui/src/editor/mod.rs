//! # The scenario editor screens (Stage 2)
//!
//! Everything a user needs to author "After storm" from "Ridge Road /
//! Baseline" and to reopen and compare revisions, as host-agnostic egui
//! functions. Like the rest of this crate the editor is **a pure function of
//! state that returns actions**, but it returns its own enum,
//! [`EditorAction`], never [`crate::UiAction`] (the desktop host matches
//! `UiAction` exhaustively, so it must not grow).
//!
//! * The UI holds **no `Draft`**. The host owns the [`gor_scenario::Draft`],
//!   applies the commands the UI emits and refreshes the read-only
//!   [`EditorView`] mirror every frame.
//! * Every command is checked with [`gor_scenario::validate_command`] (or
//!   [`gor_scenario::plan_brush`] for terrain) **before** it is emitted. A
//!   rejected command is never emitted; its [`gor_scenario::FieldError`]s are
//!   kept in [`EditorState::errors`] and shown **beside the field they name**.
//! * Nothing is emitted by drawing. Only a click, a drag release or a button
//!   press produces an action.
//!
//! ## Per-frame host contract
//!
//! ```ignore
//! // when an exercise or revision is opened
//! let mut draft = Draft::new(Arc::new(baseline_or_parent_world), parent_revision_id);
//! view = ViewState::default();  st = EditorState::default();  relief.clear();
//!
//! // every frame: rebuild the mirror (owned vectors live in the host)
//! let history = draft.history();  let redo = draft.redo_history();  let changes = draft.changes();
//! let next_entity = |kind| draft.new_entity_id(kind);
//! let next_command = |n| CommandId::new(format!("cmd-{}", draft.command_count() + 1 + n)).unwrap();
//! let ev = EditorView {
//!     world: draft.current(), baseline: &baseline, history: &history, redo_history: &redo,
//!     can_undo: draft.can_undo(), can_redo: draft.can_redo(),
//!     revisions: &rows, current_revision: open_id.as_ref(), current_label: open_label.as_deref(),
//!     dirty, changes: &changes, parent_changes: parent_changes.as_ref(), parent_label: "Baseline",
//!     next_entity_id: &next_entity, next_command_id: &next_command,
//! };
//! let (ui_actions, editor_actions) = editor_exercise_screen(ui, draft.current(), &snapshot, &run,
//!     &mut view, &view3d, &mut relief, &ev, &mut st);
//! // ... drop `ev`, then apply:
//! for a in ui_actions { view.apply(&a); host.handle(a); }
//! for a in editor_actions {
//!     match a {
//!         EditorAction::Command(c) => match draft.apply(c) {
//!             Ok(applied) => { relief.invalidate(applied.affected_chunks()); st.clear_errors(); }
//!             Err(errors) => st.report(errors),          // shown beside the offending field
//!         },
//!         EditorAction::Group(cs) => match draft.apply_group(cs) { Ok(_) => st.clear_errors(), Err(DraftError::Invalid { errors, .. }) => st.report(errors), Err(_) => {} },
//!         EditorAction::Undo => { draft.undo(); }   // invalidate relief from the returned Effects
//!         EditorAction::Redo => { draft.redo(); }
//!         EditorAction::SaveRevision { label } => /* Revision::from_draft + store; Ok -> st.saved(); Err -> st.save_failed(errors) */,
//!         EditorAction::OpenRevision(id) => /* replay on the baseline, new Draft(parent = id), reset states */,
//!         EditorAction::OpenBaseline => /* new Draft of the baseline */,
//!         EditorAction::CompareWithParent(on) => /* optionally compute `parent_changes` */,
//!         EditorAction::DiscardDraft => /* new Draft of the same start world */,
//!         EditorAction::SelectChange(c) => /* centre the camera on it, select the entity/segment */,
//!         EditorAction::JumpToKm(metres) => /* view.jump_to_chainage(route, metres * 1_000_000) */,
//!     }
//! }
//! ```
//!
//! ## Modules
//!
//! | module | what |
//! | --- | --- |
//! | [`toolbar`] | tools, Undo/Redo, Save, Discard, the "Unsaved changes" marker |
//! | [`canvas_tools`] | the map overlay: add, move, delete, close/reopen, terrain brush, highlights |
//! | [`inspector_editor`] | position, yaw, status, Topple and Remove for the selection |
//! | [`history_panel`] | undo history with the current position and greyed redo entries |
//! | [`layers_panel`] | layer toggles plus the editor overlays and closed segments |
//! | [`save_dialog`] | change summary and label before saving |
//! | [`revisions_panel`] | saved revisions, Open and Baseline |
//! | [`compare_panel`] | added / changed / removed against the parent, per-entry highlight |
//! | [`screen`] | [`editor_exercise_screen`], the whole screen |

use gor_core::entity::EntityKind;
use gor_core::ids::{CommandId, EntityId, RevisionId, SegmentId};
use gor_core::world::World;
use gor_scenario::{ChangeSet, EditCommand, HistoryEntry};

pub mod canvas_tools;
pub mod compare_panel;
pub mod fields;
pub mod glyphs;
pub mod history_panel;
pub mod inspector_editor;
pub mod layers_panel;
pub mod revisions_panel;
pub mod save_dialog;
pub mod screen;
mod state;
pub mod toolbar;

#[cfg(test)]
mod test_host;
#[cfg(test)]
mod tests;

pub use canvas_tools::{editor_canvas_overlay, screen_to_world_mm};
pub use compare_panel::compare_panel;
pub use history_panel::history_panel;
pub use inspector_editor::inspector_editor;
pub use layers_panel::layers_panel;
pub use revisions_panel::revisions_panel;
pub use save_dialog::save_dialog;
pub use screen::editor_exercise_screen;
pub use state::{DragState, EditorState, EditorTool, PendingOpen};
pub use toolbar::toolbar;

/// A reference to one entry of a [`ChangeSet`]: what the compare panel
/// highlights on the map and what [`EditorAction::SelectChange`] names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeRef {
    /// An object that was added, changed or removed.
    Entity(EntityId),
    /// A segment that was closed or reopened.
    Closure(SegmentId),
    /// The terrain patch (all terrain changes together).
    Terrain,
}

/// Everything the editor asks the host to do. The host applies commands to its
/// [`gor_scenario::Draft`]; the UI itself never does.
#[derive(Clone, Debug, PartialEq)]
pub enum EditorAction {
    /// One command, already validated against the world the UI was shown.
    /// (The host's `Draft::apply` is the authority and may still refuse it.)
    Command(EditCommand),
    /// Several commands that undo together (`Draft::apply_group`). The built-in
    /// widgets emit single commands; the variant is for hosts and tests.
    Group(Vec<EditCommand>),
    Undo,
    Redo,
    /// Save the draft as a new revision with this label (1 to 80 characters,
    /// already trimmed and checked).
    SaveRevision { label: String },
    /// Open a saved revision (replay it on the baseline).
    OpenRevision(RevisionId),
    /// Open the immutable baseline.
    OpenBaseline,
    /// The "Compare with parent" checkbox changed (the UI has already updated
    /// [`EditorState::compare`]).
    CompareWithParent(bool),
    /// Throw the draft away (already confirmed by the user).
    DiscardDraft,
    /// A compare-panel entry was clicked (or cleared): centre the map on it.
    SelectChange(Option<ChangeRef>),
    /// Jump the 2D map to this distance along the road, in whole metres.
    JumpToKm(i64),
}

/// One saved revision of the open exercise, as the revisions panel lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionRow {
    pub id: RevisionId,
    pub label: String,
    pub parent: Option<RevisionId>,
    pub command_count: usize,
    /// The newest revision of the exercise.
    pub is_head: bool,
}

static NO_REVISIONS: [RevisionRow; 0] = [];
static NO_HISTORY: [HistoryEntry; 0] = [];
static NO_CHANGES: ChangeSet = ChangeSet { entities: Vec::new(), closures: Vec::new(), terrain: None };

/// The read-only mirror of the host's draft, refreshed every frame.
pub struct EditorView<'a> {
    /// The draft's current world (what the editor widgets read).
    pub world: &'a World,
    /// The installed baseline (immutable).
    pub baseline: &'a World,
    /// Applied commands, oldest first (`Draft::history`).
    pub history: &'a [HistoryEntry],
    /// Undone commands, next redo first (`Draft::redo_history`).
    pub redo_history: &'a [HistoryEntry],
    pub can_undo: bool,
    pub can_redo: bool,
    /// Saved revisions of this exercise.
    pub revisions: &'a [RevisionRow],
    /// The open revision, `None` for the baseline.
    pub current_revision: Option<&'a RevisionId>,
    /// Its label (`None` for the baseline).
    pub current_label: Option<&'a str>,
    /// There are edits that have not been saved.
    pub dirty: bool,
    /// What differs between the baseline and the draft (`Draft::changes`):
    /// shown before saving and used by the "changed since baseline" layer.
    pub changes: &'a ChangeSet,
    /// What differs between the open (parent) revision and the draft, for the
    /// compare panel. `None`: the panel compares with the baseline.
    pub parent_changes: Option<&'a ChangeSet>,
    /// The unsaved edits on top of the open revision (open revision against the draft), listed
    /// as their own "Unsaved changes" section of the compare panel. `None`: no section.
    pub unsaved_changes: Option<&'a ChangeSet>,
    /// Label of what `parent_changes` is relative to.
    pub parent_label: &'a str,
    /// The next free entity ID of a kind (`Draft::new_entity_id`).
    pub next_entity_id: &'a dyn Fn(EntityKind) -> EntityId,
    /// The `n`-th (0-based) fresh command ID for this frame; the UI asks for
    /// `0` for a single command and `0..k` for a group.
    pub next_command_id: &'a dyn Fn(usize) -> CommandId,
}

impl<'a> EditorView<'a> {
    /// A mirror with no history, no revisions and no changes; set the fields
    /// the host has with struct-update syntax.
    pub fn new(
        world: &'a World,
        baseline: &'a World,
        next_entity_id: &'a dyn Fn(EntityKind) -> EntityId,
        next_command_id: &'a dyn Fn(usize) -> CommandId,
    ) -> Self {
        Self {
            world,
            baseline,
            history: &NO_HISTORY,
            redo_history: &NO_HISTORY,
            can_undo: false,
            can_redo: false,
            revisions: &NO_REVISIONS,
            current_revision: None,
            current_label: None,
            dirty: false,
            changes: &NO_CHANGES,
            parent_changes: None,
            unsaved_changes: None,
            parent_label: "Baseline",
            next_entity_id,
            next_command_id,
        }
    }

    /// The change set the compare panel lists.
    pub fn compare_changes(&self) -> &'a ChangeSet {
        self.parent_changes.unwrap_or(self.changes)
    }

    /// `"Baseline"` or the open revision's label.
    pub fn revision_name(&self) -> &str {
        match (self.current_revision, self.current_label) {
            (None, _) => "Baseline",
            (Some(_), Some(label)) => label,
            (Some(id), None) => id.as_str(),
        }
    }

    /// The status-bar text: `"Revision: After storm \u{b7} Unsaved changes"`.
    pub fn status_text(&self) -> String {
        let mut text = format!("Revision: {}", self.revision_name());
        if self.dirty {
            text.push_str(" \u{b7} Unsaved changes");
        }
        text
    }
}
