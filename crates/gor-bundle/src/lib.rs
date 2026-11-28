//! Portable run bundle: export, validated import, rerun.
//!
//! A `.gorbundle` is a deterministic ZIP that lets a second person inspect
//! the evidence of a run (or of a baseline/variant comparison) offline:
//!
//! * [`export_comparison`] / [`export_run`] build the bytes; [`write_bundle`]
//!   writes them atomically.
//! * [`import_bundle`] validates **everything** (archive safety, every
//!   checksum, format version, each run's internal consistency, the comparison
//!   against a fresh recomputation, the carried exercise pack) and returns
//!   either a complete [`ImportedBundle`] or the first error naming the failing
//!   file. A damaged asset never yields a partial run.
//! * [`materialise_pack`] rebuilds the exercise pack from the bundle's
//!   content-addressed objects; [`rerun`] re-executes the runs and is the only
//!   thing that may say a run was *reproduced* ([`Reproduction`]).
//!
//! The format is documented in `FORMAT.md` beside this crate's `Cargo.toml`.
//! The bundle holds no wall-clock timestamp and no absolute path, so the same
//! inputs give byte-identical bundles. `report.html` inside a bundle is
//! self-contained and makes no network request.

#![forbid(unsafe_code)]

mod docs;
mod error;
mod export;
mod format;
mod import;
mod report;
mod rerun;
mod zipio;

pub use error::BundleError;
pub use export::{
    BundleBuilder, ComparisonBundleInputs, RunBundleInputs, RunInput, export_comparison, export_run, write_bundle,
};
pub use format::{
    ASSUMPTIONS_FILE, ATTRIBUTION_FILE, AssetsIndex, BUNDLE_FILE, BundleKind, BundleManifest, COMPARISON_FILE,
    ComparisonEntry, ExerciseInfo, FORMAT_VERSION, MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_TOTAL_BYTES, OBJECTS_DIR,
    OBJECTS_INDEX_FILE, ObjectsIndex, PackFile, ProfileEntry, REPORT_FILE, ROLE_BASELINE, ROLE_RUN, ROLE_VARIANT,
    RevisionEntry, RunEntry, SUMS_FILE, Units, object_path,
};
pub use import::{ImportedBundle, import_bundle};
pub use report::esc as html_escape;
pub use rerun::{Reproduction, materialise_pack, rerun, rerun_each};
