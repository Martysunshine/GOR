//! The draft: a working copy of a world with transactions, undo and redo.
//!
//! A [`Draft`] never edits the base it was made from. Every applied command is
//! recorded with what it takes to invert it (removed objects, old poses and
//! statuses, old closure state, old terrain samples), so undo and redo replay
//! stored data instead of keeping a snapshot per step.

use crate::command::EditCommand;
use crate::diff::{ChangeSet, diff};
use crate::error::{FieldError, join_errors};
use crate::fmt::{group_thousands, plural, signed_m};
use crate::ops::{Effects, UndoOp, apply_validated, effects_of, revert, validate_command};
use gor_core::entity::{EntityKind, EntityStatus};
use gor_core::ids::{CommandId, EntityId, RevisionId};
use gor_core::units::mm_as_m;
use gor_core::world::World;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The result of applying one command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Applied {
    /// The command changed the draft.
    Done(Effects),
    /// A command with this ID is already in the draft's applied list: nothing
    /// happened, so nothing (such as a debris pile) was duplicated.
    AlreadyApplied,
}

impl Applied {
    /// Chunks whose stored samples changed, including neighbours across shared
    /// edges, sorted. Empty for [`Applied::AlreadyApplied`].
    pub fn affected_chunks(&self) -> &[gor_core::terrain::ChunkIx] {
        match self {
            Applied::Done(fx) => &fx.affected_chunks,
            Applied::AlreadyApplied => &[],
        }
    }

    /// What the command touched. Empty for [`Applied::AlreadyApplied`].
    pub fn effects(&self) -> Effects {
        match self {
            Applied::Done(fx) => fx.clone(),
            Applied::AlreadyApplied => Effects::default(),
        }
    }

    pub fn is_already_applied(&self) -> bool {
        matches!(self, Applied::AlreadyApplied)
    }
}

/// One row of the undo history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    /// Position in the list this entry came from (`history()` or `redo_history()`).
    pub index: usize,
    pub command_id: CommandId,
    /// One human-readable line, e.g. "Topple utility tower tower-valley-yard".
    pub summary: String,
    /// The undo step this command belongs to. Commands grouped by a
    /// transaction share a step and are undone together.
    pub step: usize,
}

/// Misuse of the transaction API, or a command group that does not apply.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DraftError {
    #[error("a transaction is already open")]
    TransactionOpen,
    #[error("no transaction is open")]
    NoTransaction,
    #[error("command {command_id} (#{index} in the group) is invalid: {}", join_errors(.errors))]
    Invalid {
        index: usize,
        command_id: CommandId,
        errors: Vec<FieldError>,
    },
}

#[derive(Clone, Debug)]
struct Entry {
    command: EditCommand,
    undo: UndoOp,
    summary: String,
}

/// Commands undone and redone together.
#[derive(Clone, Debug)]
struct Step {
    entries: Vec<Entry>,
}

/// A base world, the working copy being edited, and the history between them.
#[derive(Clone, Debug)]
pub struct Draft {
    base: Arc<World>,
    parent: Option<RevisionId>,
    current: World,
    undo_stack: Vec<Step>,
    redo_stack: Vec<Step>,
    /// Entries of the open transaction, if any.
    open: Option<Vec<Entry>>,
    /// IDs of every command currently applied (undone ones are not in it).
    applied_ids: BTreeSet<CommandId>,
}

impl Draft {
    /// Start a draft of `base`; `parent` is the revision it continues from.
    pub fn new(base: Arc<World>, parent: Option<RevisionId>) -> Self {
        let current = (*base).clone();
        Self {
            base,
            parent,
            current,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            open: None,
            applied_ids: BTreeSet::new(),
        }
    }

    /// The immutable world this draft started from.
    pub fn base(&self) -> &Arc<World> {
        &self.base
    }

    pub fn parent(&self) -> Option<&RevisionId> {
        self.parent.as_ref()
    }

    /// The working copy, with every applied command in effect.
    pub fn current(&self) -> &World {
        &self.current
    }

    /// Smallest unused `<kind>-<n>` (`n` from 1) among the working copy's
    /// objects. Deterministic: the same world always yields the same ID.
    pub fn new_entity_id(&self, kind: EntityKind) -> EntityId {
        (1u64..)
            .map(|n| format!("{}-{n}", kind.key()))
            .find_map(|text| {
                EntityId::new(text)
                    .ok()
                    .filter(|id| !self.current.entities.contains_key(id))
            })
            .expect("an unused entity id exists")
    }

    /// Apply one command, atomically.
    ///
    /// * Invalid: nothing changes and every offending field is reported.
    /// * Its ID is already applied and it is the same command: a no-op,
    ///   [`Applied::AlreadyApplied`].
    /// * Its ID is already applied to a *different* command: rejected on
    ///   `command_id`; an ID names one edit.
    ///
    /// Outside a transaction the command is its own undo step and clears the
    /// redo history. Inside one it joins the open step.
    pub fn apply(&mut self, cmd: EditCommand) -> Result<Applied, Vec<FieldError>> {
        if self.applied_ids.contains(cmd.command_id()) {
            return match self.applied_command(cmd.command_id()) {
                Some(existing) if *existing == cmd => Ok(Applied::AlreadyApplied),
                _ => Err(vec![FieldError::new(
                    "command_id",
                    format!(
                        "command id '{}' is already used by a different command",
                        cmd.command_id()
                    ),
                )]),
            };
        }
        validate_command(&self.current, &cmd)?;
        let summary = describe(&self.current, &cmd);
        let effects = effects_of(&self.current, &cmd);
        let undo = apply_validated(&mut self.current, &cmd);
        self.applied_ids.insert(cmd.command_id().clone());
        let entry = Entry {
            command: cmd,
            undo,
            summary,
        };
        match &mut self.open {
            Some(open) => open.push(entry),
            None => {
                self.redo_stack.clear();
                self.undo_stack.push(Step {
                    entries: vec![entry],
                });
            }
        }
        Ok(Applied::Done(effects))
    }

    /// Open a transaction: the commands applied until [`Draft::commit`] become
    /// one undo step.
    pub fn begin(&mut self) -> Result<(), DraftError> {
        if self.open.is_some() {
            return Err(DraftError::TransactionOpen);
        }
        self.open = Some(Vec::new());
        Ok(())
    }

    /// Close the transaction as one undo step. An empty transaction leaves no
    /// step. Returns everything the group touched.
    pub fn commit(&mut self) -> Result<Effects, DraftError> {
        let entries = self.open.take().ok_or(DraftError::NoTransaction)?;
        if entries.is_empty() {
            return Ok(Effects::default());
        }
        let step = Step { entries };
        let fx = self.step_effects(&step);
        self.redo_stack.clear();
        self.undo_stack.push(step);
        Ok(fx)
    }

    /// Abandon the open transaction, taking back every command it applied.
    pub fn rollback(&mut self) -> Result<Effects, DraftError> {
        let entries = self.open.take().ok_or(DraftError::NoTransaction)?;
        Ok(self.take_back(&Step { entries }))
    }

    pub fn in_transaction(&self) -> bool {
        self.open.is_some()
    }

    /// Apply a group of commands as one undo step, all or nothing.
    pub fn apply_group(&mut self, commands: Vec<EditCommand>) -> Result<Effects, DraftError> {
        self.begin()?;
        let mut fx = Effects::default();
        for (index, cmd) in commands.into_iter().enumerate() {
            let command_id = cmd.command_id().clone();
            match self.apply(cmd) {
                Ok(applied) => fx.merge(applied.effects()),
                Err(errors) => {
                    // The transaction is open and rollback cannot fail.
                    let _rolled_back = self.rollback();
                    return Err(DraftError::Invalid {
                        index,
                        command_id,
                        errors,
                    });
                }
            }
        }
        self.commit()?;
        Ok(fx)
    }

    pub fn can_undo(&self) -> bool {
        self.open.is_none() && !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.open.is_none() && !self.redo_stack.is_empty()
    }

    /// Take back the latest undo step. `None` when there is nothing to undo or
    /// a transaction is open.
    pub fn undo(&mut self) -> Option<Effects> {
        if !self.can_undo() {
            return None;
        }
        let step = self.undo_stack.pop()?;
        let fx = self.take_back(&step);
        self.redo_stack.push(step);
        Some(fx)
    }

    /// Re-apply the latest undone step. `None` when there is nothing to redo or
    /// a transaction is open.
    pub fn redo(&mut self) -> Option<Effects> {
        if !self.can_redo() {
            return None;
        }
        let mut step = self.redo_stack.pop()?;
        let mut fx = Effects::default();
        for entry in &mut step.entries {
            // The world is exactly as it was when this command first applied.
            validate_command(&self.current, &entry.command)
                .expect("a redone command validated when it was first applied");
            entry.undo = apply_validated(&mut self.current, &entry.command);
            self.applied_ids.insert(entry.command.command_id().clone());
            fx.merge(effects_of(&self.current, &entry.command));
        }
        self.undo_stack.push(step);
        Some(fx)
    }

    /// Every applied command, oldest first, one row each. A transaction still
    /// open appears as the last step.
    pub fn history(&self) -> Vec<HistoryEntry> {
        let mut out = Vec::new();
        for (step_ix, step) in self.undo_stack.iter().enumerate() {
            push_rows(&mut out, &step.entries, step_ix);
        }
        if let Some(open) = &self.open {
            push_rows(&mut out, open, self.undo_stack.len());
        }
        out
    }

    /// The undone commands that [`Draft::redo`] would re-apply, in the order it
    /// would apply them (next first).
    pub fn redo_history(&self) -> Vec<HistoryEntry> {
        let mut out = Vec::new();
        for (n, step) in self.redo_stack.iter().rev().enumerate() {
            push_rows(&mut out, &step.entries, self.undo_stack.len() + n);
        }
        out
    }

    /// Every applied command, oldest first. This is what a revision stores.
    pub fn commands(&self) -> Vec<EditCommand> {
        self.applied_entries().map(|e| e.command.clone()).collect()
    }

    /// Number of applied commands.
    pub fn command_count(&self) -> usize {
        self.applied_ids.len()
    }

    /// Whether any command is applied.
    pub fn has_edits(&self) -> bool {
        !self.applied_ids.is_empty()
    }

    /// What differs between the base and the working copy (the change summary
    /// shown before saving).
    pub fn changes(&self) -> ChangeSet {
        diff(&self.base, &self.current)
    }

    fn applied_entries(&self) -> impl Iterator<Item = &Entry> {
        self.undo_stack
            .iter()
            .flat_map(|s| s.entries.iter())
            .chain(self.open.iter().flatten())
    }

    fn applied_command(&self, id: &CommandId) -> Option<&EditCommand> {
        self.applied_entries()
            .map(|e| &e.command)
            .find(|c| c.command_id() == id)
    }

    fn step_effects(&self, step: &Step) -> Effects {
        let mut fx = Effects::default();
        for entry in &step.entries {
            fx.merge(effects_of(&self.current, &entry.command));
        }
        fx
    }

    /// Revert a step's commands newest first; they leave the applied list.
    fn take_back(&mut self, step: &Step) -> Effects {
        let mut fx = Effects::default();
        for entry in step.entries.iter().rev() {
            revert(&mut self.current, &entry.command, &entry.undo);
            self.applied_ids.remove(entry.command.command_id());
            fx.merge(effects_of(&self.current, &entry.command));
        }
        fx
    }
}

fn push_rows(out: &mut Vec<HistoryEntry>, entries: &[Entry], step: usize) {
    for e in entries {
        out.push(HistoryEntry {
            index: out.len(),
            command_id: e.command.command_id().clone(),
            summary: e.summary.clone(),
            step,
        });
    }
}

/// One-line description of `cmd`, written against the world it is about to change.
pub(crate) fn describe(world: &World, cmd: &EditCommand) -> String {
    let kind_of = |id: &EntityId| {
        world
            .entities
            .get(id)
            .map_or_else(|| "object".to_string(), |e| kind_name(e.kind))
    };
    match cmd {
        EditCommand::AddEntity { entity, .. } => {
            format!("Add {} {}", kind_name(entity.kind), entity.id)
        }
        EditCommand::MoveEntity { entity_id, pos, .. } => {
            format!(
                "Move {} {entity_id} to ({}, {}) m",
                kind_of(entity_id),
                mm_as_m(pos.x_mm),
                mm_as_m(pos.y_mm)
            )
        }
        EditCommand::RemoveEntity { entity_id, .. } => {
            format!("Remove {} {entity_id}", kind_of(entity_id))
        }
        EditCommand::SetEntityStatus {
            entity_id, status, ..
        } => {
            let kind = kind_of(entity_id);
            if *status == EntityStatus::Fallen {
                format!("Topple {kind} {entity_id}")
            } else {
                let old = world
                    .entities
                    .get(entity_id)
                    .map_or("?", |e| e.status.key());
                format!(
                    "Set {kind} {entity_id} status: {old} \u{2192} {}",
                    status.key()
                )
            }
        }
        EditCommand::CloseSegment { segment_id, .. } => format!("Close segment {segment_id}"),
        EditCommand::ReopenSegment { segment_id, .. } => format!("Reopen segment {segment_id}"),
        EditCommand::TerrainPatch { changes, .. } => {
            let quantum = world.terrain.spec().z_quantum_mm;
            let (mut n, mut up, mut down, mut peak) = (0usize, false, false, 0i64);
            for c in changes {
                let mm = (i64::from(c.new_q) - i64::from(c.old_q)) * quantum;
                if mm == 0 {
                    continue;
                }
                n += 1;
                up |= mm > 0;
                down |= mm < 0;
                if mm.abs() > peak.abs() || (mm.abs() == peak.abs() && mm > peak) {
                    peak = mm;
                }
            }
            if n == 0 {
                return "Terrain patch (no change)".to_string();
            }
            let verb = match (up, down) {
                (true, false) => "Raise",
                (false, true) => "Lower",
                _ => "Reshape",
            };
            format!(
                "{verb} terrain: {} sample{}, {} m",
                group_thousands(n),
                plural(n),
                signed_m(peak)
            )
        }
    }
}

fn kind_name(kind: EntityKind) -> String {
    kind.label().to_lowercase()
}
