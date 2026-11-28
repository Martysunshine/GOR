//! Read-only views the host fills every frame. Plain data: no store, no bundle code.

use gor_analysis::{Comparison, DemoAnswers};
use gor_core::ids::RunId;

/// One saved run in a picker (copied from the store's `RunListing`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunChoice {
    pub id: RunId,
    /// The plan title.
    pub title: String,
    pub exercise: String,
    /// `None`: the unedited baseline.
    pub revision: Option<String>,
    pub final_tick: u64,
    /// The full canonical event digest; the UI shows a short prefix.
    pub event_digest: String,
    /// Finished and not truncated.
    pub comparable: bool,
}

/// What the compare screens show (read-only).
#[derive(Clone, Copy)]
pub struct CompareView<'a> {
    /// Every saved run.
    pub runs: &'a [RunChoice],
    pub baseline: Option<&'a RunId>,
    pub variant: Option<&'a RunId>,
    /// `Comparison::new(baseline, variant)`; `None` until both runs are picked.
    /// It carries both runs' `RunMetrics` (`comparison.baseline` / `comparison.variant`).
    pub comparison: Option<&'a Comparison>,
    /// `demo_answers(comparison)`.
    pub answers: Option<&'a DemoAnswers>,
}

impl<'a> CompareView<'a> {
    /// A view with nothing picked.
    pub fn empty(runs: &'a [RunChoice]) -> Self {
        CompareView { runs, baseline: None, variant: None, comparison: None, answers: None }
    }
}

/// The result of an export, as the host reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportOutcome {
    Done(ExportResult),
    /// The `BundleError` text.
    Failed(String),
}

/// A written bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportResult {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// What an imported bundle contains (copied from `gor_bundle::ImportedBundle`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportSummary {
    pub format_version: u32,
    pub model_version: String,
    pub engine_build_id: String,
    /// One line per run, e.g. `"baseline: Test plan"`.
    pub runs: Vec<String>,
    pub revisions: Vec<String>,
    pub profiles: Vec<String>,
    pub asset_count: usize,
}

/// Why an import failed: the `BundleError` text (which ends with the remedy) and the failing asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportFailure {
    pub message: String,
    /// `BundleError::asset()`.
    pub asset: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportOutcome {
    Imported(ImportSummary),
    Failed(ImportFailure),
}

/// The result of a rerun (mirrors `gor_bundle::Reproduction`; only `Reproduced` says "Reproduced").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RerunOutcome {
    Reproduced { event_digest: String },
    NotReproduced { what_differs: Vec<String> },
    NotAttempted { reason: String },
}

/// What the bundle panel shows (read-only).
#[derive(Clone, Copy, Default)]
pub struct BundleView<'a> {
    pub export: Option<&'a ExportOutcome>,
    pub import: Option<&'a ImportOutcome>,
    pub rerun: Option<&'a RerunOutcome>,
}

impl BundleView<'_> {
    /// Whether an imported bundle is held (Rerun and Open report need one).
    pub fn has_import(&self) -> bool {
        matches!(self.import, Some(ImportOutcome::Imported(_)))
    }
}
