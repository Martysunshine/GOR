//! # gor-scenario — the Stage 2 domain core
//!
//! Edit commands, drafts with undo and redo, validation, revisions and diffs
//! for the editable corridor. It depends only on `gor-core`, does no I/O and
//! has no UI: the editor and the headless tests drive exactly the same code.
//!
//! ## Shape of the crate
//!
//! * [`EditCommand`] — add, move and remove objects, change status, close and
//!   reopen a segment, raise or lower a terrain patch. Every command carries a
//!   [`gor_core::ids::CommandId`]; applying the same ID twice is a no-op.
//! * [`plan_brush`] — turns a [`Brush`] into a [`EditCommand::TerrainPatch`] of
//!   exact sample changes. Reopening a revision applies those stored samples
//!   and never re-evaluates the brush.
//! * [`Draft`] — a working copy of a world: atomic `apply`, transactions,
//!   undo and redo, a readable history, and the chunks each edit touched.
//! * [`Revision`] — the ordered, saved list of commands; [`Revision::replay`]
//!   rebuilds the edited world, and [`RevisionError`] names the incompatible
//!   record when it cannot.
//! * [`diff()`] — "compare with parent": added, changed and removed entries
//!   with IDs and route distance, and the short summary shown before saving.
//! * [`queries`] — picking, rendering and collision all derive from one entity
//!   set, so they agree after every edit, undo, redo and reload.
//!
//! ## Rules
//!
//! * **Integers only.** No floats, no clock, no randomness; ordered maps and
//!   lists only. Two machines replaying a revision get the same
//!   [`gor_core::world::World::state_hash`].
//! * **Errors name the field.** Validation reports [`FieldError`]s with the
//!   offending field (`pos`, `status`, `entity_id`, `segment_id`,
//!   `changes[3].old_q`, ...), all of them at once, never a bare string.
//! * **Canonical edited state** is `World::state_hash`: it excludes revision
//!   and command IDs, titles and timestamps, so the same edits made through a
//!   draft and through a stored revision hash alike.

#![forbid(unsafe_code)]

pub mod brush;
pub mod command;
pub mod diff;
pub mod draft;
pub mod error;
mod fmt;
mod ops;
pub mod queries;
pub mod revision;

pub use brush::{
    Brush, MAX_ABS_DELTA_MM, MAX_RADIUS_MM, MIN_ABS_DELTA_MM, MIN_RADIUS_MM, plan_brush,
};
pub use command::{EditCommand, Falloff, SampleChange, TerrainFootprint};
pub use diff::{
    ChangeKind, ChangeSet, ClosureChange, EntityChange, FieldChange, NEAR_ROUTE_UM, SegmentSpan,
    TerrainChange, diff,
};
pub use draft::{Applied, Draft, DraftError, HistoryEntry};
pub use error::FieldError;
pub use ops::{Effects, MAX_PATCH_SAMPLES, validate_command};
pub use revision::{REVISION_SCHEMA_VERSION, Revision, RevisionError};
