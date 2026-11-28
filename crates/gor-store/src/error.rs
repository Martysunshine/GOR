//! The one error type of the store.
//!
//! Every variant names the record (a path, an ID, a field) it is about, and
//! says whether the stored bytes were touched. The store never repairs,
//! rewrites or deletes a file it cannot read: it reports it, and the caller
//! may then ask for an explicit [`crate::Store::quarantine`].

use std::path::PathBuf;

/// Why a store operation failed.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A name that would become a path component is not a valid identifier.
    /// Nothing was created.
    #[error("{field} '{value}' is not a valid identifier: {detail}")]
    InvalidId {
        field: &'static str,
        value: String,
        detail: String,
    },

    /// A value offered for saving is not valid, so nothing was written.
    #[error("{what} cannot be saved: {detail}")]
    Invalid { what: String, detail: String },

    /// The record does not exist.
    #[error("{what} was not found ({})", path.display())]
    NotFound { what: String, path: PathBuf },

    /// The bytes at `path` are not a readable record. The file was left as it is.
    #[error("{} is corrupt: {detail} (the file was left as it is)", path.display())]
    Corrupt { path: PathBuf, detail: String },

    /// The record was written by a newer (or unknown) schema. The file was left as it is.
    #[error(
        "{} uses schema version {found}, which this build does not read (it reads version {supported}); \
         the file was left as it is",
        path.display()
    )]
    UnsupportedSchema {
        path: PathBuf,
        found: u64,
        supported: u32,
    },

    /// The record names no exercise base (no base hash), so it cannot be tied to an installed exercise.
    #[error("{} does not name the exercise base it was made from (its base hash is missing)", path.display())]
    MissingBase { path: PathBuf },

    /// A different record already uses this ID. Nothing was overwritten.
    #[error("a different {kind} named '{id}' already exists ({}); nothing was overwritten", path.display())]
    IdConflict {
        kind: &'static str,
        id: String,
        path: PathBuf,
    },

    /// A save was stopped on purpose by the fault hook (`GOR_FAULT`) at `stage`.
    /// The committed data is unchanged; a temporary file may remain until the
    /// next [`crate::Store::open`] cleans it.
    #[error("save interrupted at '{stage}' ({}); the committed data is unchanged", path.display())]
    Interrupted { stage: &'static str, path: PathBuf },

    /// `GOR_FAULT` holds a value this build does not know.
    #[error(
        "GOR_FAULT='{value}' is not a known fault (known: save_after_temp, save_after_validate)"
    )]
    BadFault { value: String },

    /// The operating system refused. `op` says what was being done.
    #[error("{op} {}: {source}", path.display())]
    Io {
        op: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The request was understood and refused (nothing was changed).
    #[error("refused: {detail}")]
    Refused { detail: String },
}

impl StoreError {
    pub(crate) fn io(op: &'static str, path: &std::path::Path, source: std::io::Error) -> Self {
        StoreError::Io {
            op,
            path: path.to_path_buf(),
            source,
        }
    }

    pub(crate) fn corrupt(path: &std::path::Path, detail: impl Into<String>) -> Self {
        StoreError::Corrupt {
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn not_found(what: impl Into<String>, path: &std::path::Path) -> Self {
        StoreError::NotFound {
            what: what.into(),
            path: path.to_path_buf(),
        }
    }

    pub(crate) fn invalid(what: impl Into<String>, detail: impl Into<String>) -> Self {
        StoreError::Invalid {
            what: what.into(),
            detail: detail.into(),
        }
    }
}

/// Parse a path-component identifier, naming `field` on failure.
pub(crate) fn parse_id<T>(field: &'static str, value: &str) -> Result<T, StoreError>
where
    T: std::str::FromStr<Err = gor_core::ids::IdError>,
{
    value.parse::<T>().map_err(|e| StoreError::InvalidId {
        field,
        value: value.to_string(),
        detail: e.to_string(),
    })
}
