//! Building a `.gorbundle`: inputs, export, atomic write.

use crate::docs::{assumptions_md, attribution_md};
use crate::error::BundleError;
use crate::format::*;
use crate::report::{ReportInput, ReportRun, render};
use crate::zipio::write_zip;
use gor_analysis::{Comparison, RunMetrics, metrics_csv};
use gor_core::INDICATIVE_LABEL;
use gor_core::canon::sha256_hex;
use gor_core::pack::AssetEntry;
use gor_core::world::World;
use gor_exercise::ExercisePack;
use gor_profiles::VehicleProfile;
use gor_scenario::Revision;
use gor_sim::RunRecord;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;

/// One finished run and the scenario revision it was made on (`None` for the
/// installed baseline).
#[derive(Clone, Copy)]
pub struct RunInput<'a> {
    pub record: &'a RunRecord,
    pub revision: Option<&'a Revision>,
}

/// Inputs of a bundle of one run.
pub struct RunBundleInputs<'a> {
    /// The installed exercise pack directory the baseline world was loaded from.
    pub pack_root: &'a Path,
    /// The baseline world of that pack (revision `None`).
    pub world: &'a World,
    pub run: RunInput<'a>,
    /// Optional git description for the build ID (`gor_core::build_id`).
    pub git_describe: Option<&'a str>,
}

/// Inputs of a bundle of two runs and their comparison.
pub struct ComparisonBundleInputs<'a> {
    pub pack_root: &'a Path,
    pub world: &'a World,
    pub baseline: RunInput<'a>,
    pub variant: RunInput<'a>,
    pub git_describe: Option<&'a str>,
}

/// A fluent way to assemble the inputs. Borrowing only; nothing is copied until export.
pub struct BundleBuilder<'a> {
    pack_root: &'a Path,
    world: &'a World,
    baseline: Option<RunInput<'a>>,
    variant: Option<RunInput<'a>>,
    run: Option<RunInput<'a>>,
    git_describe: Option<&'a str>,
}

impl<'a> BundleBuilder<'a> {
    pub fn new(pack_root: &'a Path, world: &'a World) -> Self {
        BundleBuilder { pack_root, world, baseline: None, variant: None, run: None, git_describe: None }
    }
    pub fn baseline(mut self, record: &'a RunRecord, revision: Option<&'a Revision>) -> Self {
        self.baseline = Some(RunInput { record, revision });
        self
    }
    pub fn variant(mut self, record: &'a RunRecord, revision: Option<&'a Revision>) -> Self {
        self.variant = Some(RunInput { record, revision });
        self
    }
    pub fn run(mut self, record: &'a RunRecord, revision: Option<&'a Revision>) -> Self {
        self.run = Some(RunInput { record, revision });
        self
    }
    pub fn git_describe(mut self, git: &'a str) -> Self {
        self.git_describe = Some(git);
        self
    }
    /// Export the baseline, the variant and their comparison.
    pub fn build_comparison(&self) -> Result<Vec<u8>, BundleError> {
        let (Some(baseline), Some(variant)) = (self.baseline, self.variant) else {
            return Err(BundleError::invalid("comparison bundle", "both a baseline run and a variant run are needed"));
        };
        export_comparison(&ComparisonBundleInputs {
            pack_root: self.pack_root,
            world: self.world,
            baseline,
            variant,
            git_describe: self.git_describe,
        })
    }
    /// Export one run.
    pub fn build_run(&self) -> Result<Vec<u8>, BundleError> {
        let Some(run) = self.run else {
            return Err(BundleError::invalid("run bundle", "a run is needed"));
        };
        export_run(&RunBundleInputs { pack_root: self.pack_root, world: self.world, run, git_describe: self.git_describe })
    }
}

/// The bytes of a `.gorbundle` holding two runs and their comparison.
pub fn export_comparison(inputs: &ComparisonBundleInputs<'_>) -> Result<Vec<u8>, BundleError> {
    assemble(
        inputs.pack_root,
        inputs.world,
        &[(ROLE_BASELINE, inputs.baseline), (ROLE_VARIANT, inputs.variant)],
        BundleKind::Comparison,
        inputs.git_describe,
    )
}

/// The bytes of a `.gorbundle` holding one run.
pub fn export_run(inputs: &RunBundleInputs<'_>) -> Result<Vec<u8>, BundleError> {
    assemble(inputs.pack_root, inputs.world, &[(ROLE_RUN, inputs.run)], BundleKind::Run, inputs.git_describe)
}

/// Write `bytes` to `path` atomically: a temporary file in the same directory
/// is written, flushed and renamed over the target. A failure removes the
/// temporary file and leaves any existing `path` untouched.
pub fn write_bundle(path: &Path, bytes: &[u8]) -> Result<(), BundleError> {
    let shown = path.display().to_string();
    let file_name = path
        .file_name()
        .ok_or_else(|| BundleError::invalid("output path", format!("'{shown}' has no file name")))?
        .to_string_lossy()
        .into_owned();
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    let temp = dir.join(format!(".{file_name}.{}.partial", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temp, path)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(BundleError::io(shown, e));
    }
    Ok(())
}

// ---------------------------------------------------------------------------

struct PackContents {
    manifest: gor_core::pack::ExerciseManifest,
    /// Pack-relative path to bytes, `manifest.json` included.
    files: BTreeMap<String, Vec<u8>>,
}

fn read_pack(pack_root: &Path) -> Result<PackContents, BundleError> {
    let pack = ExercisePack::open(pack_root).map_err(|e| BundleError::invalid("exercise pack", e.to_string()))?;
    pack.verify().map_err(|e| BundleError::invalid("exercise pack", e.to_string()))?;
    let manifest = pack.manifest().clone();
    let mut files = BTreeMap::new();
    let read = |rel: &str| -> Result<Vec<u8>, BundleError> {
        std::fs::read(pack_root.join(rel)).map_err(|e| BundleError::io(format!("{} (exercise pack file)", rel), e))
    };
    files.insert(gor_exercise::MANIFEST_FILE.to_string(), read(gor_exercise::MANIFEST_FILE)?);
    for AssetEntry { path, sha256, bytes } in &manifest.assets {
        let data = read(path)?;
        if sha256_hex(&data) != *sha256 || data.len() as u64 != *bytes {
            return Err(BundleError::invalid(
                "exercise pack",
                format!("'{path}' changed while it was being read; export again"),
            ));
        }
        files.insert(path.clone(), data);
    }
    Ok(PackContents { manifest, files })
}

fn check_run(
    role: &str,
    input: &RunInput<'_>,
    world: &World,
    pack: &gor_core::pack::ExerciseManifest,
) -> Result<(), BundleError> {
    let rec = input.record;
    let fail = |detail: String| BundleError::invalid(format!("the '{role}' run"), detail);
    rec.validate().map_err(|e| BundleError::RunInvalid { role: role.to_string(), detail: e })?;
    let plan_ex = &rec.manifest.plan.exercise;
    if plan_ex.exercise_id != pack.exercise_id || plan_ex.base_hash != pack.content_hash {
        return Err(fail(format!(
            "it was made on exercise '{}' base {} but the pack is '{}' base {}",
            plan_ex.exercise_id, plan_ex.base_hash, pack.exercise_id, pack.content_hash
        )));
    }
    let rebuilt = match (&plan_ex.revision_id, input.revision) {
        (None, None) => world.clone(),
        (None, Some(r)) => {
            return Err(fail(format!("it ran on the installed baseline but revision '{}' was supplied", r.revision_id)));
        }
        (Some(id), None) => {
            return Err(fail(format!("it ran on revision '{id}' and the revision file is needed to rerun it; supply it")));
        }
        (Some(id), Some(r)) => {
            if &r.revision_id != id {
                return Err(fail(format!("it ran on revision '{id}' but revision '{}' was supplied", r.revision_id)));
            }
            r.replay(world).map_err(|e| fail(format!("revision '{id}' does not replay on the pack's baseline: {e}")))?
        }
    };
    if rebuilt.state_hash() != rec.manifest.world_hash {
        return Err(fail(
            "the world rebuilt from the pack and revision differs from the world the run recorded; the pack passed \
             in is not the one the run was made on"
                .into(),
        ));
    }
    Ok(())
}

fn assemble(
    pack_root: &Path,
    world: &World,
    runs: &[(&str, RunInput<'_>)],
    kind: BundleKind,
    git_describe: Option<&str>,
) -> Result<Vec<u8>, BundleError> {
    if world.exercise.revision_id.is_some() {
        return Err(BundleError::invalid("world", "pass the baseline world (no revision), not an edited one"));
    }
    let pack = read_pack(pack_root)?;
    if world.exercise.base_hash != pack.manifest.content_hash {
        return Err(BundleError::invalid("world", "the world was not loaded from the given pack directory"));
    }
    for (role, input) in runs {
        check_run(role, input, world, &pack.manifest)?;
    }
    let first = runs[0].1.record;
    for (role, input) in &runs[1..] {
        let m = &input.record.manifest;
        if m.model_version != first.manifest.model_version || m.plan.tick_ms != first.manifest.plan.tick_ms {
            return Err(BundleError::invalid(
                format!("the '{role}' run"),
                "its model version or tick length differs from the other run",
            ));
        }
    }
    let model_version = first.manifest.model_version.clone();
    let tick_ms = first.manifest.plan.tick_ms;

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    // Runs, metrics, revisions.
    let mut run_entries = Vec::new();
    let mut revision_entries = Vec::new();
    let mut revisions: Vec<Revision> = Vec::new();
    for (role, input) in runs {
        let dir = format!("runs/{role}");
        for (name, bytes) in input.record.to_files() {
            files.insert(format!("{dir}/{name}"), bytes);
        }
        let metrics_file = format!("metrics/{role}.csv");
        files.insert(metrics_file.clone(), metrics_csv(&RunMetrics::from_record(input.record)).into_bytes());
        run_entries.push(RunEntry {
            role: (*role).to_string(),
            run_id: input.record.manifest.plan.plan_id.to_string(),
            dir,
            manifest_hash: input.record.summary.manifest_hash.clone(),
            event_digest: input.record.summary.event_digest.clone(),
            revision_id: input.record.manifest.plan.exercise.revision_id.as_ref().map(ToString::to_string),
            metrics_file,
        });
        if let Some(rev) = input.revision {
            let file = format!("scenario/{}.json", rev.revision_id);
            let text = rev.to_json_pretty() + "\n";
            match files.get(&file) {
                Some(existing) if existing != text.as_bytes() => {
                    return Err(BundleError::invalid(
                        "scenario revisions",
                        format!("two different revisions are both called '{}'", rev.revision_id),
                    ));
                }
                Some(_) => {}
                None => {
                    files.insert(file.clone(), text.into_bytes());
                    revisions.push(rev.clone());
                }
            }
            revision_entries.push(RevisionEntry {
                role: (*role).to_string(),
                revision_id: rev.revision_id.to_string(),
                base_hash: rev.base_hash.clone(),
                file,
            });
        }
    }

    // Profiles: every version the runs' manifests snapshot.
    let mut profile_map: BTreeMap<&String, &VehicleProfile> = BTreeMap::new();
    for (_, input) in runs {
        profile_map.extend(input.record.manifest.profiles.iter());
    }
    let mut profile_entries = Vec::new();
    for (hash, p) in &profile_map {
        let file = format!("profiles/{}/{}.json", p.profile_id, &hash[..12]);
        if files.insert(file.clone(), p.to_json_pretty().into_bytes()).is_some() {
            return Err(BundleError::invalid("profiles", format!("two profile versions share the file name '{file}'")));
        }
        profile_entries.push(ProfileEntry { id: p.profile_id.to_string(), hash: (*hash).clone(), file });
    }
    profile_entries.sort_by(|a, b| a.file.cmp(&b.file));

    // Comparison.
    let comparison = if kind == BundleKind::Comparison {
        let c = Comparison::new(runs[0].1.record, runs[1].1.record);
        files.insert(COMPARISON_FILE.to_string(), (c.to_json() + "\n").into_bytes());
        Some(c)
    } else {
        None
    };

    // Content-addressed exercise files.
    let mut index = ObjectsIndex { format_version: FORMAT_VERSION, files: Vec::new() };
    let mut objects: BTreeSet<String> = BTreeSet::new();
    let mut total_bytes = 0u64;
    for (path, bytes) in &pack.files {
        let sha = sha256_hex(bytes);
        index.files.push(PackFile { path: path.clone(), sha256: sha.clone(), bytes: bytes.len() as u64 });
        total_bytes += bytes.len() as u64;
        if objects.insert(sha.clone()) {
            files.insert(object_path(&sha), bytes.clone());
        }
    }
    index.files.sort();
    files.insert(OBJECTS_INDEX_FILE.to_string(), index.to_json_pretty().into_bytes());

    // Text documents.
    let profile_list: Vec<&VehicleProfile> = profile_map.values().copied().collect();
    let run_pairs: Vec<(&str, &RunRecord)> = runs.iter().map(|(r, i)| (*r, i.record)).collect();
    files.insert(
        ASSUMPTIONS_FILE.to_string(),
        assumptions_md(&run_pairs, &revisions, &profile_list, &model_version, tick_ms).into_bytes(),
    );
    files.insert(ATTRIBUTION_FILE.to_string(), attribution_md(&pack.manifest).into_bytes());

    let manifest = BundleManifest {
        format_version: FORMAT_VERSION,
        bundle_kind: kind,
        model_version,
        tick_ms,
        units: Units::standard(),
        engine_build_id: gor_core::build_id(git_describe),
        exercise: ExerciseInfo {
            id: pack.manifest.exercise_id.to_string(),
            title: pack.manifest.title.clone(),
            kind: pack.manifest.kind,
            base_hash: pack.manifest.content_hash.clone(),
            content_hash: pack.manifest.content_hash.clone(),
        },
        revisions: revision_entries,
        runs: run_entries,
        profiles: profile_entries,
        assets: AssetsIndex {
            index_file: OBJECTS_INDEX_FILE.to_string(),
            object_dir: OBJECTS_DIR.to_string(),
            file_count: index.files.len() as u64,
            object_count: objects.len() as u64,
            total_bytes,
        },
        comparison: comparison.as_ref().map(|_| ComparisonEntry { file: COMPARISON_FILE.to_string() }),
        indicative_label: INDICATIVE_LABEL.to_string(),
        generated_by: format!("gor-bundle {}", env!("CARGO_PKG_VERSION")),
    };
    files.insert(BUNDLE_FILE.to_string(), manifest.to_json_pretty().into_bytes());

    // The report lists the checksums of everything else, so it is built last.
    let sums: BTreeMap<String, String> = files.iter().map(|(p, b)| (p.clone(), sha256_hex(b))).collect();
    let report = render(&ReportInput {
        bundle: &manifest,
        runs: runs.iter().map(|(role, input)| ReportRun { role, record: input.record }).collect(),
        comparison: comparison.as_ref(),
        world,
        revisions: &revisions,
        sums: &sums,
    });
    files.insert(REPORT_FILE.to_string(), report.into_bytes());
    let sums_file = sums_text(&files);
    files.insert(SUMS_FILE.to_string(), sums_file.into_bytes());

    write_zip(&files)
}
