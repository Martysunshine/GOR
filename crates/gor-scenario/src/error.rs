//! Field-level validation errors.
//!
//! Every rejection names the offending field so the editor can show the
//! message beside it. The `field` text is a path in the command being checked
//! (`pos`, `status`, `entity_id`, `segment_id`, `changes[3].old_q`, ...); for
//! `AddEntity` the path is relative to the entity being added (`id`, `pos`,
//! `shape.height_mm`, ...), because that is what the add form shows.

use serde::{Deserialize, Serialize};

/// What is wrong, and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{field}: {message}")]
pub struct FieldError {
    /// The offending field, e.g. `pos` or `changes[3].old_q`.
    pub field: String,
    /// A one-line, human-readable reason.
    pub message: String,
}

impl FieldError {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

/// `field: message; field: message` — for error enums that carry a list.
pub fn join_errors(errors: &[FieldError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}
