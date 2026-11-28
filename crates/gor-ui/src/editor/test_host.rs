//! A stand-in for the desktop host in tests: it owns the `Draft`, applies what
//! the editor emits and builds the read-only mirror every frame. This is also
//! the reference for how a real host drives the editor.

use super::{EditorAction, EditorState, EditorView, RevisionRow};
use crate::test_support::fixture_world;
use gor_core::entity::EntityKind;
use gor_core::ids::{CommandId, EntityId, RevisionId};
use gor_core::world::World;
use gor_scenario::{ChangeSet, Draft, DraftError, EditCommand, HistoryEntry, Revision, diff};
use std::sync::Arc;

pub struct Host {
    pub baseline: Arc<World>,
    pub draft: Draft,
    pub revisions: Vec<Revision>,
    pub rows: Vec<RevisionRow>,
    pub open: Option<RevisionId>,
    pub open_label: Option<String>,
    /// Commands of the open revision (what "saved" means for `dirty`).
    pub saved_commands: Vec<EditCommand>,
    pub history: Vec<HistoryEntry>,
    pub redo_history: Vec<HistoryEntry>,
    pub changes: ChangeSet,
    pub parent_changes: Option<ChangeSet>,
    /// The "Unsaved changes" section (tests set it; `CompareWithParent` leaves it `None`).
    pub unsaved_changes: Option<ChangeSet>,
    /// What `parent_changes` is relative to.
    pub parent_label: String,
    /// Every editor action received, in order.
    pub log: Vec<EditorAction>,
    /// Revisions saved through `SaveRevision`.
    pub saves: usize,
    pub jumps: Vec<i64>,
}

impl Host {
    pub fn new() -> Self {
        let baseline = Arc::new(fixture_world());
        let draft = Draft::new(baseline.clone(), None);
        let mut h = Self {
            baseline,
            draft,
            revisions: Vec::new(),
            rows: Vec::new(),
            open: None,
            open_label: None,
            saved_commands: Vec::new(),
            history: Vec::new(),
            redo_history: Vec::new(),
            changes: ChangeSet::default(),
            parent_changes: None,
            unsaved_changes: None,
            parent_label: "Baseline".to_string(),
            log: Vec::new(),
            saves: 0,
            jumps: Vec::new(),
        };
        h.refresh();
        h
    }

    pub fn dirty(&self) -> bool {
        self.draft.commands() != self.saved_commands
    }

    pub fn refresh(&mut self) {
        self.history = self.draft.history();
        self.redo_history = self.draft.redo_history();
        self.changes = self.draft.changes();
        let newest = self.revisions.len();
        self.rows = self
            .revisions
            .iter()
            .enumerate()
            .map(|(i, r)| RevisionRow {
                id: r.revision_id.clone(),
                label: r.label.clone(),
                parent: r.parent.clone(),
                command_count: r.commands.len(),
                is_head: i + 1 == newest,
            })
            .collect();
    }

    /// Build the mirror and hand it to `f` (the closures borrow the draft).
    pub fn with_view<R>(&self, f: impl FnOnce(&EditorView) -> R) -> R {
        let next_entity = |k: EntityKind| -> EntityId { self.draft.new_entity_id(k) };
        let next_command = |n: usize| -> CommandId {
            CommandId::new(format!("cmd-{}", self.draft.command_count() + 1 + n)).expect("a valid command id")
        };
        let ev = EditorView {
            world: self.draft.current(),
            baseline: &self.baseline,
            history: &self.history,
            redo_history: &self.redo_history,
            can_undo: self.draft.can_undo(),
            can_redo: self.draft.can_redo(),
            revisions: &self.rows,
            current_revision: self.open.as_ref(),
            current_label: self.open_label.as_deref(),
            dirty: self.dirty(),
            changes: &self.changes,
            parent_changes: self.parent_changes.as_ref(),
            unsaved_changes: self.unsaved_changes.as_ref(),
            parent_label: self.parent_label.as_str(),
            next_entity_id: &next_entity,
            next_command_id: &next_command,
        };
        f(&ev)
    }

    fn open_from(&mut self, commands: &[EditCommand], parent: Option<RevisionId>) {
        self.draft = Draft::new(self.baseline.clone(), parent);
        for c in commands {
            self.draft.apply(c.clone()).expect("a saved command replays");
        }
        self.saved_commands = self.draft.commands();
    }

    /// Apply one action the way a host must.
    pub fn handle(&mut self, action: EditorAction, st: &mut EditorState) {
        self.log.push(action.clone());
        match action {
            EditorAction::Command(c) => match self.draft.apply(c) {
                Ok(_) => st.clear_errors(),
                Err(errors) => st.report(errors),
            },
            EditorAction::Group(cs) => match self.draft.apply_group(cs) {
                Ok(_) => st.clear_errors(),
                Err(DraftError::Invalid { errors, .. }) => st.report(errors),
                Err(_) => {}
            },
            EditorAction::Undo => {
                self.draft.undo();
            }
            EditorAction::Redo => {
                self.draft.redo();
            }
            EditorAction::SaveRevision { label } => {
                let slug: String = label.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
                let id = RevisionId::new(slug).expect("a valid revision id");
                let revision = Revision::from_draft(&self.draft, id.clone(), label.clone());
                let commands = revision.commands.clone();
                self.revisions.push(revision);
                self.saves += 1;
                self.open_from(&commands, Some(id.clone()));
                self.open = Some(id);
                self.open_label = Some(label);
                st.saved();
            }
            EditorAction::OpenRevision(id) => {
                let revision = self.revisions.iter().find(|r| r.revision_id == id).expect("a listed revision").clone();
                self.open_from(&revision.commands, Some(id.clone()));
                self.open = Some(id);
                self.open_label = Some(revision.label);
                *st = EditorState::default();
            }
            EditorAction::OpenBaseline => {
                self.open_from(&[], None);
                self.open = None;
                self.open_label = None;
                *st = EditorState::default();
            }
            EditorAction::CompareWithParent(on) => {
                self.parent_changes = on.then(|| diff(&self.baseline, self.draft.current()));
            }
            EditorAction::DiscardDraft => {
                let commands = self.saved_commands.clone();
                let parent = self.open.clone();
                self.open_from(&commands, parent);
            }
            EditorAction::SelectChange(_) => {}
            EditorAction::JumpToKm(m) => self.jumps.push(m),
        }
        self.refresh();
    }
}
