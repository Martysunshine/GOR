//! Every way a bundle can fail to export, import or rerun.
//!
//! Each variant names the failing file or asset (a path inside the bundle) and
//! the message ends with the remedy, so the UI can show the text unchanged.

use std::io;

/// Why a bundle operation failed.
#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    /// `bundle.json` declares a format this build does not read.
    #[error(
        "bundle format version {found} is not supported (this build reads version {supported}). Remedy: open the \
         bundle with a GOR build that reads format {found}, or ask the sender for a version-{supported} export"
    )]
    UnsupportedFormat { found: u32, supported: u32 },

    /// A file the bundle lists (or needs) is not in the archive.
    #[error("'{path}' is missing from the bundle. Remedy: ask the sender to export the bundle again")]
    MissingFile { path: String },

    /// A file's SHA-256 differs from `SHA256SUMS`.
    #[error(
        "'{path}' is damaged: its SHA-256 is {actual} but SHA256SUMS lists {expected}. Remedy: copy the bundle \
         again from its source; the damaged copy was not loaded"
    )]
    ChecksumMismatch { path: String, expected: String, actual: String },

    /// An archive entry name that must never be extracted or trusted.
    #[error(
        "'{path}' is not an acceptable bundle entry ({reason}). Remedy: the bundle was not made by GOR or was \
         tampered with; do not use it"
    )]
    UnsafePath { path: String, reason: String },

    /// A size or count limit (checked before anything is inflated).
    #[error(
        "{what} is too large for a bundle ({found} against a limit of {limit}). Remedy: the file is not a normal GOR \
         bundle; do not open it"
    )]
    TooLarge { what: String, limit: u64, found: u64 },

    /// A file is present and checksummed but its content is not what the format requires.
    #[error("'{path}' is not a valid part of a bundle: {detail}. Remedy: ask the sender to export the bundle again")]
    Malformed { path: String, detail: String },

    /// A run's own files fail the run record's consistency checks.
    #[error(
        "the '{role}' run is not a consistent record: {detail}. Remedy: the run was damaged or edited; ask the sender \
         to export the bundle again"
    )]
    RunInvalid { role: String, detail: String },

    /// The bundle was made by another model version. It can be displayed but not rerun.
    #[error(
        "the bundle was recorded with model {bundle} but this build runs model {this_build}. Remedy: the recorded \
         evidence can be inspected, but it cannot be reproduced here; use a GOR build that runs {bundle}"
    )]
    IncompatibleModel { bundle: String, this_build: String },

    /// The inputs to an export are inconsistent (nothing was written).
    #[error("cannot export: {what}: {detail}. Remedy: fix the input and export again")]
    InvalidInput { what: String, detail: String },

    /// A file system problem; `path` is the file or directory involved.
    #[error("{path}: {source}. Remedy: check the location exists, is writable and has free space")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
}

impl BundleError {
    /// The bundle entry (or file) this error is about, when it is about one.
    pub fn asset(&self) -> Option<&str> {
        match self {
            BundleError::MissingFile { path }
            | BundleError::ChecksumMismatch { path, .. }
            | BundleError::UnsafePath { path, .. }
            | BundleError::Malformed { path, .. } => Some(path),
            _ => None,
        }
    }

    pub(crate) fn io(path: impl Into<String>, source: io::Error) -> BundleError {
        BundleError::Io { path: path.into(), source }
    }

    pub(crate) fn malformed(path: impl Into<String>, detail: impl Into<String>) -> BundleError {
        BundleError::Malformed { path: path.into(), detail: detail.into() }
    }

    pub(crate) fn invalid(what: impl Into<String>, detail: impl Into<String>) -> BundleError {
        BundleError::InvalidInput { what: what.into(), detail: detail.into() }
    }
}
