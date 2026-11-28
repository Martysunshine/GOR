//! `golden check` and `golden write`.
//!
//! `fixtures/golden/stage3/` holds the golden event trace of the Stage 3
//! demonstration pair (Baseline and After storm): the two canonical event logs
//! and `counts.json`, the expected totals. `check` re-runs both and compares
//! byte for byte. `write` regenerates the files; it is never run implicitly,
//! because a golden file that follows the code proves nothing.

use super::fail;
use crate::assets::AssetRoot;
use crate::demo::{
    STAGE3_DURATION_TICKS, STAGE3_OUTAGE, STAGE3_SEED, Stage3Variant, builtin_registry, stage3_manifest,
};
use crate::fmt::short;
use crate::runs::execute;
use crate::storm::after_storm_world;
use crate::worlds::load_baseline;
use gor_core::MODEL_VERSION;
use gor_exercise::ridge_road;
use gor_sim::RunRecord;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Environment variable naming the golden folder.
pub const GOLDEN_DIR_ENV: &str = "GOR_GOLDEN";
/// Path of the golden folder inside a checkout.
pub const GOLDEN_RELATIVE: &str = "fixtures/golden/stage3";
pub const BASELINE_EVENTS_FILE: &str = "baseline.events.jsonl";
pub const AFTER_STORM_EVENTS_FILE: &str = "after-storm.events.jsonl";
pub const COUNTS_FILE: &str = "counts.json";

/// The scheduled telemetry outage the fixture was recorded with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutageWindow {
    pub start_tick: u64,
    pub end_tick: u64,
}

/// Tick and segment of a vehicle's `vehicle.blocked` event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedCount {
    pub tick: u64,
    pub segment_id: String,
}

/// One vehicle's expected counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleCounts {
    pub captured: u64,
    pub delivered: u64,
    pub delayed: u64,
    pub overflow: u64,
    pub undelivered: u64,
    pub assigned_stops: Vec<String>,
    pub completed_stops: Vec<String>,
    pub first_blocked: Option<BlockedCount>,
}

/// One run's expected counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCounts {
    pub revision: Option<String>,
    pub world_hash: String,
    pub event_digest: String,
    pub events_total: u64,
    pub events_by_kind: BTreeMap<String, u64>,
    pub outage_ticks: u64,
    pub vehicles: BTreeMap<String, VehicleCounts>,
}

/// `counts.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenCounts {
    pub fixture: String,
    pub model_version: String,
    pub tick_ms: u32,
    pub duration_ticks: u64,
    pub seed: u64,
    pub outage: OutageWindow,
    /// Keyed by variant: `baseline`, `after-storm`.
    pub runs: BTreeMap<String, RunCounts>,
}

/// The regenerated fixture: the three files and the two records behind them.
pub struct GoldenSet {
    /// File name to bytes.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Variant key to record.
    pub records: BTreeMap<String, RunRecord>,
    pub counts: GoldenCounts,
}

fn counts_of(record: &RunRecord) -> RunCounts {
    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    for e in &record.events {
        *by_kind.entry(e.kind.key().to_string()).or_default() += 1;
    }
    let vehicles = record
        .summary
        .vehicles
        .iter()
        .map(|v| {
            (
                v.vehicle_id.to_string(),
                VehicleCounts {
                    captured: v.captured,
                    delivered: v.delivered,
                    delayed: v.delayed,
                    overflow: v.overflow,
                    undelivered: v.undelivered,
                    assigned_stops: v.assigned_stops.iter().map(ToString::to_string).collect(),
                    completed_stops: v.completed_stops.iter().map(ToString::to_string).collect(),
                    first_blocked: v.first_blocked.as_ref().map(|b| BlockedCount {
                        tick: b.tick,
                        segment_id: b.segment_id.to_string(),
                    }),
                },
            )
        })
        .collect();
    RunCounts {
        revision: record.manifest.plan.exercise.revision_id.as_ref().map(ToString::to_string),
        world_hash: record.manifest.world_hash.clone(),
        event_digest: record.summary.event_digest.clone(),
        events_total: record.summary.event_count,
        events_by_kind: by_kind,
        outage_ticks: record.summary.outage_ticks,
        vehicles,
    }
}

/// Run the Stage 3 pair on the installed Ridge Road pack with the builtin
/// profiles and produce the golden files.
pub fn compute(assets: &AssetRoot) -> Result<GoldenSet, String> {
    let baseline = load_baseline(assets, ridge_road::EXERCISE_ID)?;
    let registry = builtin_registry();
    let mut records = BTreeMap::new();
    for variant in Stage3Variant::ALL {
        let world = match variant {
            Stage3Variant::Baseline => baseline.clone(),
            Stage3Variant::AfterStorm => after_storm_world(&baseline)?,
        };
        let manifest = stage3_manifest(&world, &registry, variant).map_err(|e| e.to_string())?;
        records.insert(variant.key().to_string(), execute(world, manifest)?);
    }
    let counts = GoldenCounts {
        fixture: "stage3".into(),
        model_version: MODEL_VERSION.into(),
        tick_ms: gor_core::units::DEFAULT_TICK_MS,
        duration_ticks: STAGE3_DURATION_TICKS,
        seed: STAGE3_SEED,
        outage: OutageWindow { start_tick: STAGE3_OUTAGE.0, end_tick: STAGE3_OUTAGE.1 },
        runs: records.iter().map(|(k, r)| (k.clone(), counts_of(r))).collect(),
    };
    let mut files = BTreeMap::new();
    for (key, name) in [("baseline", BASELINE_EVENTS_FILE), ("after-storm", AFTER_STORM_EVENTS_FILE)] {
        let record = records.get(key).ok_or_else(|| format!("internal: the {key} run is missing"))?;
        files.insert(name.to_string(), record.to_files().remove(gor_sim::EVENTS_FILE).unwrap_or_default());
    }
    let mut counts_text = serde_json::to_string_pretty(&counts).map_err(|e| e.to_string())?;
    counts_text.push('\n');
    files.insert(COUNTS_FILE.to_string(), counts_text.into_bytes());
    Ok(GoldenSet { files, records, counts })
}

/// Find the golden folder: `--dir`, `GOR_GOLDEN`, beside the assets, or in the
/// current directory.
pub fn golden_dir(assets: &AssetRoot, explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(dir) = explicit {
        return Ok(dir.to_path_buf());
    }
    let mut searched = Vec::new();
    if let Some(env) = std::env::var_os(GOLDEN_DIR_ENV).filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(env);
        if dir.is_dir() {
            return Ok(dir);
        }
        searched.push(format!("{} ({GOLDEN_DIR_ENV})", dir.display()));
    }
    if let Some(parent) = assets.root().parent() {
        let dir = parent.join(GOLDEN_RELATIVE);
        if dir.is_dir() {
            return Ok(dir);
        }
        searched.push(format!("{} (beside the assets)", dir.display()));
    }
    if let Ok(cwd) = std::env::current_dir() {
        let dir = cwd.join(GOLDEN_RELATIVE);
        if dir.is_dir() {
            return Ok(dir);
        }
        searched.push(format!("{} (current directory)", dir.display()));
    }
    Err(format!(
        "the golden fixture folder was not found (looked in: {}). Remedy: pass --dir <folder>, set {GOLDEN_DIR_ENV}, or \
         run from a checkout that has {GOLDEN_RELATIVE}",
        searched.join("; ")
    ))
}

fn clip(line: &str) -> String {
    const MAX: usize = 200;
    if line.chars().count() > MAX {
        let cut: String = line.chars().take(MAX).collect();
        format!("{cut}...")
    } else {
        line.to_string()
    }
}

/// Describe how `actual` (regenerated) differs from `expected` (the committed file).
fn describe_difference(expected: &[u8], actual: &[u8]) -> String {
    let (e_text, a_text) = (String::from_utf8_lossy(expected), String::from_utf8_lossy(actual));
    let (e_lines, a_lines): (Vec<&str>, Vec<&str>) = (e_text.lines().collect(), a_text.lines().collect());
    for i in 0..e_lines.len().max(a_lines.len()) {
        let (e, a) = (e_lines.get(i), a_lines.get(i));
        if e != a {
            return format!(
                "first difference at line {}: the fixture has {} but the re-run gives {}",
                i + 1,
                e.map_or_else(|| "(no line)".to_string(), |l| format!("`{}`", clip(l))),
                a.map_or_else(|| "(no line)".to_string(), |l| format!("`{}`", clip(l)))
            );
        }
    }
    format!(
        "the fixture is {} bytes and the re-run is {} bytes; the text is identical, so only line endings or the final \
         newline differ",
        expected.len(),
        actual.len()
    )
}

/// Compare a regenerated fixture with the files in `dir`, byte for byte,
/// printing one line per file. Returns the exit code (`0` only if all match).
pub fn compare_with_dir(set: &GoldenSet, dir: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let mut problems = 0;
    for (name, regenerated) in &set.files {
        let path = dir.join(name);
        match std::fs::read(&path) {
            Ok(committed) if committed == *regenerated => {
                let _ = writeln!(out, "golden  {name}  OK  ({} bytes)", committed.len());
            }
            Ok(committed) => {
                problems += 1;
                let _ = writeln!(
                    err,
                    "golden  {}  DIFFERS: {}. Remedy: if the engine change is intended, review it and run `gor-headless                      golden write`; otherwise restore the file from version control",
                    path.display(),
                    describe_difference(&committed, regenerated)
                );
            }
            Err(e) => {
                problems += 1;
                let _ = writeln!(
                    err,
                    "golden  {}  UNREADABLE: {e}. Remedy: restore the file from version control, or run `gor-headless golden write`",
                    path.display()
                );
            }
        }
    }
    for (variant, counts) in &set.counts.runs {
        let _ = writeln!(
            out,
            "run     {variant}  events {}  digest {}",
            counts.events_total,
            short(&counts.event_digest)
        );
    }
    if problems == 0 {
        let _ = writeln!(out, "golden check: OK ({} files, byte for byte)", set.files.len());
        0
    } else {
        fail(err, format!("golden check failed: {problems} file(s) differ from the re-run of the Stage 3 pair"))
    }
}

/// `golden check`: re-run the pair and compare with the committed fixture.
pub fn check(assets: &AssetRoot, dir: Option<&Path>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let dir = match golden_dir(assets, dir) {
        Ok(d) => d,
        Err(e) => return fail(err, e),
    };
    match compute(assets) {
        Ok(set) => compare_with_dir(&set, &dir, out, err),
        Err(e) => fail(err, e),
    }
}

/// `golden write`: regenerate the fixture files on purpose.
pub fn write(assets: &AssetRoot, dir: Option<&Path>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let dir = match golden_dir(assets, dir) {
        Ok(d) => d,
        Err(_) if dir.is_none() => match assets.root().parent() {
            Some(parent) => parent.join(GOLDEN_RELATIVE),
            None => return fail(err, "cannot decide where to write. Remedy: pass --dir <folder>"),
        },
        Err(e) => return fail(err, e),
    };
    let set = match compute(assets) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(err, format!("cannot create {}: {e}. Remedy: choose a writable --dir", dir.display()));
    }
    for (name, bytes) in &set.files {
        let path = dir.join(name);
        if let Err(e) = std::fs::write(&path, bytes) {
            return fail(err, format!("cannot write {}: {e}. Remedy: check permissions and free space", path.display()));
        }
        let _ = writeln!(out, "wrote   {}  ({} bytes)", path.display(), bytes.len());
    }
    for (variant, counts) in &set.counts.runs {
        let _ = writeln!(out, "run     {variant}  events {}  digest {}", counts.events_total, counts.event_digest);
    }
    let _ = writeln!(out, "golden write: done. Review the change before committing it.");
    0
}
