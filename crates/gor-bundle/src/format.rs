//! The bundle's own files: `bundle.json`, `objects.json` and `SHA256SUMS`.
//! See `FORMAT.md` for the full layout.

use crate::error::BundleError;
use gor_core::canon::sha256_hex;
use gor_core::world::ExerciseKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The bundle format this build writes and reads.
pub const FORMAT_VERSION: u32 = 1;

pub const BUNDLE_FILE: &str = "bundle.json";
pub const SUMS_FILE: &str = "SHA256SUMS";
pub const OBJECTS_INDEX_FILE: &str = "objects.json";
pub const REPORT_FILE: &str = "report.html";
pub const ASSUMPTIONS_FILE: &str = "ASSUMPTIONS.md";
pub const ATTRIBUTION_FILE: &str = "ATTRIBUTION.md";
pub const COMPARISON_FILE: &str = "comparison/comparison.json";
pub const OBJECTS_DIR: &str = "objects";

/// Largest total uncompressed size accepted on import.
pub const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Largest single uncompressed entry accepted on import.
pub const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// Most entries accepted on import.
pub const MAX_ENTRIES: u64 = 100_000;

/// Role of the single run in a run bundle.
pub const ROLE_RUN: &str = "run";
pub const ROLE_BASELINE: &str = "baseline";
pub const ROLE_VARIANT: &str = "variant";

/// What the bundle holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleKind {
    /// One run.
    Run,
    /// A baseline run, a variant run and their comparison.
    Comparison,
}

/// Units used everywhere in the bundle's canonical files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Units {
    pub time: String,
    pub distance: String,
    pub energy: String,
    pub length_precision: String,
}

impl Units {
    pub fn standard() -> Units {
        Units { time: "tick".into(), distance: "um".into(), energy: "uJ".into(), length_precision: "mm".into() }
    }
}

/// The exercise the runs were made on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExerciseInfo {
    pub id: String,
    pub title: String,
    pub kind: ExerciseKind,
    /// `content_hash` of the installed baseline pack the scenario revisions are relative to.
    pub base_hash: String,
    /// Content hash of the pack whose files are carried under `objects/`.
    pub content_hash: String,
}

/// A scenario revision file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionEntry {
    /// `baseline`, `variant` or `run`: the run that uses it.
    pub role: String,
    pub revision_id: String,
    pub base_hash: String,
    pub file: String,
}

/// One recorded run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunEntry {
    pub role: String,
    pub run_id: String,
    pub dir: String,
    pub manifest_hash: String,
    pub event_digest: String,
    /// The scenario revision the run used; `None` for the installed baseline.
    pub revision_id: Option<String>,
    pub metrics_file: String,
}

/// One vehicle profile version used by a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileEntry {
    pub id: String,
    pub hash: String,
    pub file: String,
}

/// Index of the content-addressed exercise files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetsIndex {
    pub index_file: String,
    pub object_dir: String,
    /// Exercise pack files carried (before de-duplication of equal contents).
    pub file_count: u64,
    /// Distinct objects stored.
    pub object_count: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonEntry {
    pub file: String,
}

/// `bundle.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleManifest {
    pub format_version: u32,
    pub bundle_kind: BundleKind,
    pub model_version: String,
    pub tick_ms: u32,
    pub units: Units,
    pub engine_build_id: String,
    pub exercise: ExerciseInfo,
    pub revisions: Vec<RevisionEntry>,
    pub runs: Vec<RunEntry>,
    pub profiles: Vec<ProfileEntry>,
    pub assets: AssetsIndex,
    pub comparison: Option<ComparisonEntry>,
    pub indicative_label: String,
    pub generated_by: String,
}

impl BundleManifest {
    /// Pretty JSON ending in a newline.
    pub fn to_json_pretty(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("a bundle manifest always serialises");
        s.push('\n');
        s
    }
}

/// One exercise pack file inside `objects.json`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackFile {
    /// Path relative to the pack root, `/`-separated.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

impl PackFile {
    /// Where the content lives inside the bundle.
    pub fn object_path(&self) -> String {
        object_path(&self.sha256)
    }
}

pub fn object_path(sha256: &str) -> String {
    format!("{OBJECTS_DIR}/{sha256}")
}

/// `objects.json`: original pack-relative path to content address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectsIndex {
    pub format_version: u32,
    pub files: Vec<PackFile>,
}

impl ObjectsIndex {
    pub fn to_json_pretty(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("an objects index always serialises");
        s.push('\n');
        s
    }
}

/// `SHA256SUMS` text for `files` (every path except `SHA256SUMS` itself), sorted.
pub fn sums_text(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut out = String::new();
    for (path, bytes) in files {
        if path == SUMS_FILE {
            continue;
        }
        out.push_str(&sha256_hex(bytes));
        out.push_str("  ");
        out.push_str(path);
        out.push('\n');
    }
    out
}

/// Parse `SHA256SUMS`: `<64 lowercase hex>  <path>\n` lines, sorted, no duplicates.
pub fn parse_sums(bytes: &[u8]) -> Result<BTreeMap<String, String>, BundleError> {
    let bad = |detail: String| BundleError::malformed(SUMS_FILE, detail);
    let text = std::str::from_utf8(bytes).map_err(|e| bad(format!("is not UTF-8 text: {e}")))?;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(bad("the last line does not end with a newline".into()));
    }
    let mut out = BTreeMap::new();
    let mut previous: Option<&str> = None;
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let (sha, path) = line.split_once("  ").ok_or_else(|| bad(format!("line {n} is not '<sha256>  <path>'")))?;
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(bad(format!("line {n}: '{sha}' is not a lowercase hex SHA-256")));
        }
        if previous.is_some_and(|p| p.as_bytes() >= path.as_bytes()) {
            return Err(bad(format!("line {n}: paths must be sorted and unique ('{path}')")));
        }
        previous = Some(path);
        out.insert(path.to_string(), sha.to_string());
    }
    Ok(out)
}
