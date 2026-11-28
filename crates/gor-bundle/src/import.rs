//! Validated import. All-or-nothing: either every file passes every check and
//! an [`ImportedBundle`] is returned, or an error names the first failing file
//! and nothing is returned.
//!
//! Order of checks: the archive (names, counts, sizes, inflate) -> `SHA256SUMS`
//! against the entries -> every checksum -> `bundle.json` format version and
//! schema -> each run, revision, profile, comparison, metrics file and exercise
//! object against the rules of the format.
//!
//! Checksums detect damage, not forgery: someone who edits a file *and*
//! `SHA256SUMS` passes them. The run records are therefore also checked for
//! internal consistency, and only [`crate::rerun`] may call a run reproduced.

use crate::error::BundleError;
use crate::format::*;
use crate::zipio::read_zip;
use gor_analysis::{Comparison, RunMetrics, metrics_csv};
use gor_core::MODEL_VERSION;
use gor_core::canon::sha256_hex;
use gor_core::pack::{ExerciseManifest, PackLabel, PackSource, find_case_collision, is_safe_relative_path, verify_assets};
use gor_profiles::VehicleProfile;
use gor_scenario::Revision;
use gor_sim::RunRecord;
use std::collections::{BTreeMap, BTreeSet};

/// A bundle that passed every check.
#[derive(Clone, Debug)]
pub struct ImportedBundle {
    pub manifest: BundleManifest,
    /// Recorded runs by role (`baseline` / `variant`, or `run`).
    pub runs: BTreeMap<String, RunRecord>,
    pub revisions: Vec<Revision>,
    pub profiles: Vec<VehicleProfile>,
    pub comparison: Option<Comparison>,
    pub report_html: String,
    pub assumptions: String,
    pub attribution: String,
    /// Number of exercise pack files the bundle carries.
    pub asset_count: usize,
    /// The exercise pack's files: original path, content address, size.
    pub pack_files: Vec<PackFile>,
    /// SHA-256 of every file, as listed in `SHA256SUMS`.
    pub checksums: BTreeMap<String, String>,
    /// Content-addressed exercise files by SHA-256.
    pub(crate) objects: BTreeMap<String, Vec<u8>>,
}

impl ImportedBundle {
    /// Whether this build can re-run the bundle: the model version must match.
    /// Import and display work either way.
    pub fn check_compatible(&self) -> Result<(), BundleError> {
        if self.manifest.model_version == MODEL_VERSION {
            Ok(())
        } else {
            Err(BundleError::IncompatibleModel {
                bundle: self.manifest.model_version.clone(),
                this_build: MODEL_VERSION.to_string(),
            })
        }
    }

    /// The revision a run was made on, if it used one.
    pub fn revision_of(&self, role: &str) -> Option<&Revision> {
        let id = self.runs.get(role)?.manifest.plan.exercise.revision_id.as_ref()?;
        self.revisions.iter().find(|r| &r.revision_id == id)
    }

    /// The bytes of an exercise pack file as stored (verified at import).
    pub fn pack_file_bytes(&self, path: &str) -> Option<&[u8]> {
        let f = self.pack_files.iter().find(|f| f.path == path)?;
        self.objects.get(&f.sha256).map(Vec::as_slice)
    }
}

/// Read, validate and open a bundle. See the module documentation.
pub fn import_bundle(bytes: &[u8]) -> Result<ImportedBundle, BundleError> {
    let files = read_zip(bytes)?;

    // ---- SHA256SUMS against the entries ----
    let sums_bytes = files.get(SUMS_FILE).ok_or_else(|| BundleError::MissingFile { path: SUMS_FILE.to_string() })?;
    let sums = parse_sums(sums_bytes)?;
    if sums.contains_key(SUMS_FILE) {
        return Err(BundleError::malformed(SUMS_FILE, "it lists itself"));
    }
    for path in files.keys().filter(|p| p.as_str() != SUMS_FILE) {
        if !sums.contains_key(path) {
            return Err(BundleError::UnsafePath {
                path: path.clone(),
                reason: "it is in the archive but not listed in SHA256SUMS".into(),
            });
        }
    }
    for path in sums.keys() {
        if !files.contains_key(path) {
            return Err(BundleError::MissingFile { path: path.clone() });
        }
    }
    for (path, expected) in &sums {
        let actual = sha256_hex(&files[path]);
        if &actual != expected {
            return Err(BundleError::ChecksumMismatch { path: path.clone(), expected: expected.clone(), actual });
        }
    }

    let mut claimed: BTreeSet<String> = BTreeSet::new();
    // ---- bundle.json ----
    claimed.insert(SUMS_FILE.to_string());
    let manifest_bytes = take_from(&files, &mut claimed, BUNDLE_FILE)?;
    let manifest = parse_manifest(&manifest_bytes)?;
    let bad = |detail: String| BundleError::malformed(BUNDLE_FILE, detail);
    if manifest.units != Units::standard() {
        return Err(bad("units are not time=tick, distance=um, energy=uJ, length_precision=mm".into()));
    }
    match manifest.bundle_kind {
        BundleKind::Run => {
            let roles: Vec<&str> = manifest.runs.iter().map(|r| r.role.as_str()).collect();
            if roles != [ROLE_RUN] || manifest.comparison.is_some() {
                return Err(bad("a run bundle has exactly one run with role 'run' and no comparison".into()));
            }
        }
        BundleKind::Comparison => {
            let roles: Vec<&str> = manifest.runs.iter().map(|r| r.role.as_str()).collect();
            if roles != [ROLE_BASELINE, ROLE_VARIANT] {
                return Err(bad("a comparison bundle has runs with roles 'baseline' and 'variant', in that order".into()));
            }
            if manifest.comparison.as_ref().map(|c| c.file.as_str()) != Some(COMPARISON_FILE) {
                return Err(bad(format!("a comparison bundle names '{COMPARISON_FILE}' as its comparison file")));
            }
        }
    }

    // ---- runs ----
    let mut runs: BTreeMap<String, RunRecord> = BTreeMap::new();
    for entry in &manifest.runs {
        if entry.dir != format!("runs/{}", entry.role) || entry.metrics_file != format!("metrics/{}.csv", entry.role) {
            return Err(bad(format!("run '{}' does not use the standard directory and metrics file names", entry.role)));
        }
        let mut run_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for name in [gor_sim::MANIFEST_FILE, gor_sim::EVENTS_FILE, gor_sim::OBSERVATIONS_FILE, gor_sim::STATES_FILE, gor_sim::SUMMARY_FILE] {
            run_files.insert(name.to_string(), take_from(&files, &mut claimed, &format!("{}/{name}", entry.dir))?);
        }
        let record = RunRecord::from_files(&run_files)
            .map_err(|detail| BundleError::RunInvalid { role: entry.role.clone(), detail })?;
        let m = &record.manifest;
        let mismatch = |what: &str| bad(format!("run '{}': {what} differs from the run's own files", entry.role));
        if entry.manifest_hash != m.manifest_hash() || entry.manifest_hash != record.summary.manifest_hash {
            return Err(mismatch("manifest_hash"));
        }
        if entry.event_digest != record.summary.event_digest {
            return Err(mismatch("event_digest"));
        }
        if entry.run_id != m.plan.plan_id.as_str() {
            return Err(mismatch("run_id"));
        }
        if entry.revision_id.as_deref() != m.plan.exercise.revision_id.as_ref().map(|r| r.as_str()) {
            return Err(mismatch("revision_id"));
        }
        if m.model_version != manifest.model_version || m.plan.tick_ms != manifest.tick_ms {
            return Err(bad(format!("run '{}' was recorded with a different model version or tick length", entry.role)));
        }
        if m.plan.exercise.exercise_id.as_str() != manifest.exercise.id || m.plan.exercise.base_hash != manifest.exercise.base_hash
        {
            return Err(bad(format!("run '{}' was made on a different exercise or base than the bundle's", entry.role)));
        }
        let csv = take_from(&files, &mut claimed, &entry.metrics_file)?;
        if csv != metrics_csv(&RunMetrics::from_record(&record)).into_bytes() {
            return Err(BundleError::malformed(entry.metrics_file.clone(), "it does not match the metrics recomputed from the run"));
        }
        runs.insert(entry.role.clone(), record);
    }

    // ---- revisions ----
    let mut revisions: Vec<Revision> = Vec::new();
    for entry in &manifest.revisions {
        let bytes = take_from(&files, &mut claimed, &entry.file)?;
        if entry.file != format!("scenario/{}.json", entry.revision_id) {
            return Err(bad(format!("revision '{}' is not at scenario/<revision_id>.json", entry.revision_id)));
        }
        let text = std::str::from_utf8(&bytes).map_err(|e| BundleError::malformed(entry.file.clone(), format!("is not UTF-8: {e}")))?;
        let rev = Revision::from_json(text).map_err(|e| BundleError::malformed(entry.file.clone(), e.to_string()))?;
        if rev.revision_id.as_str() != entry.revision_id || rev.base_hash != entry.base_hash || rev.base_hash != manifest.exercise.base_hash {
            return Err(BundleError::malformed(
                entry.file.clone(),
                "its revision ID or base hash differs from bundle.json or from the exercise base",
            ));
        }
        let owner = runs.get(&entry.role).and_then(|r| r.manifest.plan.exercise.revision_id.as_ref());
        if owner != Some(&rev.revision_id) {
            return Err(bad(format!("revision '{}' is listed for role '{}' which did not use it", entry.revision_id, entry.role)));
        }
        if !revisions.iter().any(|r| r.revision_id == rev.revision_id) {
            revisions.push(rev);
        }
    }
    for (role, r) in &runs {
        if let Some(id) = &r.manifest.plan.exercise.revision_id
            && !revisions.iter().any(|rev| &rev.revision_id == id)
        {
            return Err(BundleError::MissingFile { path: format!("scenario/{id}.json (used by the '{role}' run)") });
        }
    }

    // ---- profiles ----
    let mut profiles: Vec<VehicleProfile> = Vec::new();
    let mut by_hash: BTreeMap<String, VehicleProfile> = BTreeMap::new();
    for entry in &manifest.profiles {
        let bytes = take_from(&files, &mut claimed, &entry.file)?;
        let text = std::str::from_utf8(&bytes).map_err(|e| BundleError::malformed(entry.file.clone(), format!("is not UTF-8: {e}")))?;
        let p = VehicleProfile::from_json(text).map_err(|e| BundleError::malformed(entry.file.clone(), e.to_string()))?;
        let hash = p.content_hash();
        if hash != entry.hash || p.profile_id.as_str() != entry.id || entry.file != format!("profiles/{}/{}.json", entry.id, &hash[..12]) {
            return Err(BundleError::malformed(entry.file.clone(), "its content does not hash to the version bundle.json names"));
        }
        by_hash.insert(hash, p.clone());
        profiles.push(p);
    }
    for (role, r) in &runs {
        for (hash, p) in &r.manifest.profiles {
            if by_hash.get(hash) != Some(p) {
                return Err(bad(format!("profile version {hash} used by the '{role}' run is not in the bundle's profiles")));
            }
        }
    }

    // ---- comparison ----
    let comparison = match &manifest.comparison {
        None => None,
        Some(entry) => {
            let bytes = take_from(&files, &mut claimed, &entry.file)?;
            let text = std::str::from_utf8(&bytes).map_err(|e| BundleError::malformed(entry.file.clone(), format!("is not UTF-8: {e}")))?;
            let stored: Comparison =
                serde_json::from_str(text).map_err(|e| BundleError::malformed(entry.file.clone(), format!("is not readable: {e}")))?;
            let fresh = Comparison::new(&runs[ROLE_BASELINE], &runs[ROLE_VARIANT]);
            if stored != fresh {
                return Err(BundleError::malformed(entry.file.clone(), "it does not match the comparison recomputed from the bundled runs"));
            }
            Some(stored)
        }
    };

    // ---- exercise objects ----
    let index_bytes = take_from(&files, &mut claimed, &manifest.assets.index_file)?;
    if manifest.assets.index_file != OBJECTS_INDEX_FILE || manifest.assets.object_dir != OBJECTS_DIR {
        return Err(bad("the assets index must be objects.json with objects under objects/".into()));
    }
    let index: ObjectsIndex = serde_json::from_slice(&index_bytes)
        .map_err(|e| BundleError::malformed(OBJECTS_INDEX_FILE, format!("is not readable: {e}")))?;
    if index.format_version != FORMAT_VERSION {
        return Err(BundleError::malformed(OBJECTS_INDEX_FILE, format!("index version {} is not {FORMAT_VERSION}", index.format_version)));
    }
    let mut objects: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total = 0u64;
    for f in &index.files {
        if !is_safe_relative_path(&f.path) {
            return Err(BundleError::malformed(OBJECTS_INDEX_FILE, format!("path '{}' is not a safe relative path", f.path)));
        }
        let object = f.object_path();
        let bytes = take_from(&files, &mut claimed, &object)?;
        if bytes.len() as u64 != f.bytes {
            return Err(BundleError::malformed(OBJECTS_INDEX_FILE, format!("'{}' is listed with {} bytes but {object} has {}", f.path, f.bytes, bytes.len())));
        }
        total += f.bytes;
        objects.insert(f.sha256.clone(), bytes);
    }
    if let Some((a, b)) = find_case_collision(index.files.iter().map(|f| f.path.as_str())) {
        return Err(BundleError::malformed(OBJECTS_INDEX_FILE, format!("paths '{a}' and '{b}' differ only by letter case")));
    }
    if index.files.windows(2).any(|w| w[0] >= w[1]) {
        return Err(BundleError::malformed(OBJECTS_INDEX_FILE, "files must be sorted by path and unique"));
    }
    if manifest.assets.file_count != index.files.len() as u64
        || manifest.assets.object_count != objects.len() as u64
        || manifest.assets.total_bytes != total
    {
        return Err(bad("the asset counts do not match objects.json".into()));
    }
    verify_pack(&index, &objects, &manifest)?;

    // ---- documents ----
    let text_of = |path: &str, claimed: &mut BTreeSet<String>| -> Result<String, BundleError> {
        let bytes = take_from(&files, claimed, path)?;
        String::from_utf8(bytes).map_err(|e| BundleError::malformed(path, format!("is not UTF-8 text: {e}")))
    };
    let report_html = text_of(REPORT_FILE, &mut claimed)?;
    let assumptions = text_of(ASSUMPTIONS_FILE, &mut claimed)?;
    let attribution = text_of(ATTRIBUTION_FILE, &mut claimed)?;

    // ---- nothing may be left over ----
    for path in files.keys() {
        if !claimed.contains(path) {
            return Err(BundleError::malformed(path.clone(), "it is not referenced by bundle.json and is not part of format 1"));
        }
    }

    Ok(ImportedBundle {
        asset_count: index.files.len(),
        pack_files: index.files,
        checksums: sums,
        manifest,
        runs,
        revisions,
        profiles,
        comparison,
        report_html,
        assumptions,
        attribution,
        objects,
    })
}

fn take_from(files: &BTreeMap<String, Vec<u8>>, claimed: &mut BTreeSet<String>, path: &str) -> Result<Vec<u8>, BundleError> {
    let bytes = files.get(path).ok_or_else(|| BundleError::MissingFile { path: path.to_string() })?;
    claimed.insert(path.to_string());
    Ok(bytes.clone())
}

fn parse_manifest(bytes: &[u8]) -> Result<BundleManifest, BundleError> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| BundleError::malformed(BUNDLE_FILE, format!("is not valid JSON: {e}")))?;
    let found = value
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| BundleError::malformed(BUNDLE_FILE, "format_version is missing or not a whole number"))?;
    let found = u32::try_from(found).unwrap_or(u32::MAX);
    if found != FORMAT_VERSION {
        return Err(BundleError::UnsupportedFormat { found, supported: FORMAT_VERSION });
    }
    serde_json::from_value(value).map_err(|e| BundleError::malformed(BUNDLE_FILE, e.to_string()))
}

/// An in-memory exercise pack for `verify_assets`.
struct MemPack<'a> {
    files: BTreeMap<&'a str, &'a [u8]>,
}

impl PackSource for MemPack<'_> {
    fn describe(&self) -> String {
        "the bundle's objects/".to_string()
    }
    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        Ok(self.files.get(path).map(|b| b.to_vec()))
    }
}

/// The carried files must be exactly one exercise pack: its manifest, every
/// asset the manifest lists (size and SHA-256) and the pack's content hash.
fn verify_pack(index: &ObjectsIndex, objects: &BTreeMap<String, Vec<u8>>, manifest: &BundleManifest) -> Result<(), BundleError> {
    let bad = |detail: String| BundleError::malformed(OBJECTS_INDEX_FILE, detail);
    let mut files: BTreeMap<&str, &[u8]> = BTreeMap::new();
    for f in &index.files {
        let bytes = objects.get(&f.sha256).expect("every index entry's object was read");
        if sha256_hex(bytes) != f.sha256 {
            return Err(BundleError::malformed(f.object_path(), "its content does not match its content address"));
        }
        files.insert(f.path.as_str(), bytes.as_slice());
    }
    let manifest_bytes = files.get(gor_exercise::MANIFEST_FILE).ok_or_else(|| bad("the pack's manifest.json is not carried".into()))?;
    let pack: ExerciseManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| bad(format!("the pack's manifest.json is not readable: {e}")))?;
    if pack.exercise_id.as_str() != manifest.exercise.id
        || pack.content_hash != manifest.exercise.content_hash
        || manifest.exercise.content_hash != manifest.exercise.base_hash
    {
        return Err(bad("the carried pack is not the exercise (or base hash) bundle.json names".into()));
    }
    let listed: BTreeSet<&str> = pack.assets.iter().map(|a| a.path.as_str()).chain([gor_exercise::MANIFEST_FILE]).collect();
    if let Some(extra) = files.keys().find(|p| !listed.contains(*p)) {
        return Err(bad(format!("'{extra}' is carried but the pack's manifest does not list it")));
    }
    let label = PackLabel { pack_type: "exercise".into(), pack_id: pack.exercise_id.to_string(), root: "the bundle".into() };
    verify_assets(&MemPack { files }, &label, &pack.assets, &pack.content_hash, "ask the sender to export the bundle again")
        .map_err(|e| bad(e.to_string()))
}
