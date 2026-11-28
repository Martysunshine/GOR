//! # gor-store — durable persistence in the user's profile directory
//!
//! Revisions, edit drafts, vehicle profiles, run plans and run records, with
//! atomic saves, crash recovery, branch-on-conflict and schema migration.
//! No windows, no network, no MuJoCo; only `std::fs`.
//!
//! ```text
//! <profile>/store.json                                  {"store_format":1}
//! <profile>/revisions/<exercise>/<revision>.json        committed revisions
//! <profile>/revisions/<exercise>/HEAD                   head of the default line
//! <profile>/drafts/<exercise>/<draft>/{meta.json,journal.jsonl}
//! <profile>/profiles/<profile>/v<NNN>-<hash12>.json     immutable profile versions
//! <profile>/profiles/<profile>/drafts/<name>.json       editable profile drafts
//! <profile>/plans/<plan>.json                           run plans
//! <profile>/runs/<run>/{manifest.json,events.jsonl,observations.jsonl,states.jsonl,summary.json}
//! <profile>/quarantine/                                 files set aside on request; never deleted
//! ```
//!
//! ## Guarantees
//!
//! * **Atomic replace.** Every committed file is written to a temp file in the
//!   same directory, synced, re-read and validated, then renamed over the
//!   target ([`atomic_write`]). A failure leaves the old file byte-identical.
//!   A run directory is built under a temp name and renamed whole.
//! * **Honest errors.** A file the store cannot read is reported with its path
//!   ([`StoreError::Corrupt`], [`StoreError::UnsupportedSchema`],
//!   [`StoreError::MissingBase`]) and its bytes are never changed. Moving it aside
//!   is an explicit request ([`Store::quarantine`]).
//! * **Recovery.** [`Store::open`] removes temp files an interrupted save left
//!   behind and never touches a committed revision ([`RecoveryReport`]).
//! * **Safe paths.** Every ID that becomes a path component is a validated
//!   `gor_core::ids` type, or is parsed as one (error naming the field) before
//!   any path is built.
//! * **No clocks.** Timestamps never enter stored content.
//!
//! ## Fault hook
//!
//! `GOR_FAULT=save_after_temp` stops every save right after its temp file is
//! written and synced; `GOR_FAULT=save_after_validate` stops it after
//! validation, before the rename. Both return [`StoreError::Interrupted`] and
//! leave the committed data untouched. Tests pass a [`FaultInjector`] instead
//! of setting environment variables ([`Store::open_with`], [`Store::with_faults`]).

#![forbid(unsafe_code)]

mod drafts;
mod error;
mod fs;
pub mod migrate;
mod profiles;
mod revisions;
mod runs;
mod store;

pub use drafts::{DraftId, DraftJournal, DraftSummary, RecoveredDraft};
pub use error::StoreError;
pub use fs::{FAULT_ENV, Fault, FaultInjector, atomic_write};
pub use migrate::MigrationNotice;
pub use profiles::StoredProfile;
pub use revisions::{
    Conflict, LoadedRevision, RevisionList, RevisionSummary, SavedRevision, UnreadableRecord,
};
pub use runs::{RunList, RunListing, SavedRun};
pub use store::{QUARANTINE_DIR, RecoveryReport, STORE_FORMAT, Store};
