//! Saved scenario revisions: an ordered list of edit commands against a base.
//!
//! This module does no I/O. It turns a draft into a record, a record into JSON
//! and back, and replays a record onto a world. Ordering is the position in
//! `commands`; there are no timestamps in a revision, so two edits made in the
//! same instant can never swap places.
//!
//! A revision stores the commands applied on top of the world it was drafted
//! from, and [`Revision::replay`] applies them on top of whatever world it is
//! given. For a revision made from the immutable baseline that is the
//! baseline; a caller that seeds its [`crate::Draft`] with a parent revision's
//! world replays on that world instead. Either way `base_hash` is the
//! installed pack's content hash, which both worlds share.

use crate::command::EditCommand;
use crate::draft::Draft;
use crate::error::{FieldError, join_errors};
use crate::ops::apply_command;
use gor_core::canon::digest_of;
use gor_core::ids::{CommandId, RevisionId};
use gor_core::world::World;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The revision schema this build reads and writes.
pub const REVISION_SCHEMA_VERSION: u32 = 1;

/// Why a revision cannot be opened. Each variant names the incompatible record.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RevisionError {
    /// The file's `schema_version` is not one this build understands.
    #[error(
        "revision schema version {found} is not supported (this build reads version {supported})"
    )]
    UnknownSchema { found: u32, supported: u32 },
    /// The revision was made from a different base than the one supplied.
    #[error("revision was made from base {expected} but the base supplied is {found}")]
    BaseMismatch { expected: String, found: String },
    /// The revision names no base, or its base is not installed.
    #[error(
        "the revision's base is missing (no base hash is recorded, or no installed exercise matches it)"
    )]
    MissingBase,
    /// Two commands carry the same ID.
    #[error("command id '{id}' appears more than once in the revision")]
    DuplicateCommandId { id: CommandId },
    /// A command does not apply: `index` is its position in the list.
    #[error("command #{index} ({command_id}) is invalid: {}", join_errors(.errors))]
    Invalid {
        index: usize,
        command_id: CommandId,
        errors: Vec<FieldError>,
    },
    /// The bytes are not a revision at all.
    #[error("revision file is malformed: {detail}")]
    Malformed { detail: String },
}

/// A saved scenario revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    /// Always [`REVISION_SCHEMA_VERSION`] for a revision this build writes.
    pub schema_version: u32,
    pub revision_id: RevisionId,
    pub parent: Option<RevisionId>,
    /// Content hash of the installed base pack this was drafted from.
    pub base_hash: String,
    /// The scenario label shown to the user, e.g. "After storm".
    pub label: String,
    /// Ordered edits; command IDs are unique.
    pub commands: Vec<EditCommand>,
}

impl Revision {
    /// Record everything applied to `draft` (its open transaction included).
    pub fn from_draft(draft: &Draft, id: RevisionId, label: impl Into<String>) -> Self {
        Self {
            schema_version: REVISION_SCHEMA_VERSION,
            revision_id: id,
            parent: draft.parent().cloned(),
            base_hash: draft.base().exercise.base_hash.clone(),
            label: label.into(),
            commands: draft.commands(),
        }
    }

    /// Check what can be checked without a base: the schema, that a base is
    /// named, and that command IDs are unique.
    pub fn check_structure(&self) -> Result<(), RevisionError> {
        if self.schema_version != REVISION_SCHEMA_VERSION {
            return Err(RevisionError::UnknownSchema {
                found: self.schema_version,
                supported: REVISION_SCHEMA_VERSION,
            });
        }
        if self.base_hash.is_empty() {
            return Err(RevisionError::MissingBase);
        }
        let mut seen = BTreeSet::new();
        for c in &self.commands {
            if !seen.insert(c.command_id()) {
                return Err(RevisionError::DuplicateCommandId {
                    id: c.command_id().clone(),
                });
            }
        }
        Ok(())
    }

    /// Apply the commands, in order, to a copy of `base` and return the edited
    /// world, with `exercise.revision_id` set to this revision.
    ///
    /// `base` is never modified. Checks, in this order: schema version, that a
    /// base is named, that `base.exercise.base_hash` matches, that command IDs
    /// are unique, then every command.
    pub fn replay(&self, base: &World) -> Result<World, RevisionError> {
        if self.schema_version != REVISION_SCHEMA_VERSION {
            return Err(RevisionError::UnknownSchema {
                found: self.schema_version,
                supported: REVISION_SCHEMA_VERSION,
            });
        }
        if self.base_hash.is_empty() {
            return Err(RevisionError::MissingBase);
        }
        if base.exercise.base_hash != self.base_hash {
            return Err(RevisionError::BaseMismatch {
                expected: self.base_hash.clone(),
                found: base.exercise.base_hash.clone(),
            });
        }
        self.check_structure()?;
        let mut world = base.clone();
        for (index, cmd) in self.commands.iter().enumerate() {
            apply_command(&mut world, cmd).map_err(|errors| RevisionError::Invalid {
                index,
                command_id: cmd.command_id().clone(),
                errors,
            })?;
        }
        world.exercise.revision_id = Some(self.revision_id.clone());
        Ok(world)
    }

    /// Pretty-printed JSON: integers only, fields in a fixed order.
    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self)
            .expect("a revision is plain integer-only data and always serialises")
    }

    /// Parse a revision.
    ///
    /// The schema version is read first, from the raw JSON, so a file written
    /// by a newer build is reported as [`RevisionError::UnknownSchema`] even if
    /// its other fields no longer parse. Nothing is written or repaired.
    pub fn from_json(text: &str) -> Result<Self, RevisionError> {
        let malformed = |detail: String| RevisionError::Malformed { detail };
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| malformed(e.to_string()))?;
        let object = value
            .as_object()
            .ok_or_else(|| malformed("the top level is not a JSON object".to_string()))?;
        let found = object
            .get("schema_version")
            .ok_or_else(|| malformed("missing schema_version".to_string()))?
            .as_u64()
            .ok_or_else(|| malformed("schema_version is not a whole number".to_string()))?;
        let found = u32::try_from(found).unwrap_or(u32::MAX);
        if found != REVISION_SCHEMA_VERSION {
            return Err(RevisionError::UnknownSchema {
                found,
                supported: REVISION_SCHEMA_VERSION,
            });
        }
        let revision: Revision =
            serde_json::from_value(value).map_err(|e| malformed(e.to_string()))?;
        revision.check_structure()?;
        Ok(revision)
    }

    /// SHA-256 of the canonical JSON of this record (identifies the record,
    /// not the edited state; use [`World::state_hash`] for that).
    pub fn content_hash(&self) -> String {
        digest_of(self).expect("a revision is integer-only")
    }
}
