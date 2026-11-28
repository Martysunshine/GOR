//! `bundle export | import | rerun`: the portable `.gorbundle`.
//!
//! * `export` packs one run, or a baseline run and a variant run with their
//!   comparison, together with the scenario revisions, profile snapshots and
//!   the exercise pack files they need.
//! * `import` validates **everything** (every checksum, every run record, the
//!   comparison against a fresh recomputation) and prints the recorded
//!   evidence, including the three demonstration answers. A damaged bundle is
//!   refused naming the failing asset; nothing partial is shown.
//! * `rerun` re-executes the bundled runs. Only a successful rerun under
//!   compatible conditions is called `Reproduced`.

use super::fail;
use crate::assets::AssetRoot;
use crate::fmt::short;
use crate::home::{open_store, store_message};
use crate::runs::{load_run, print_run_report, run_id_for};
use crate::scratch::ScratchDir;
use crate::worlds::{load_baseline, open_stored_revision};
use gor_analysis::demo_answers;
use gor_bundle::{BundleBuilder, BundleKind, ImportedBundle, Reproduction, import_bundle, rerun, write_bundle};
use gor_scenario::Revision;
use gor_sim::RunRecord;
use std::io::Write;
use std::path::Path;

fn revision_of(
    store: &gor_store::Store,
    record: &RunRecord,
) -> Result<Option<gor_store::LoadedRevision>, String> {
    let ex = record.manifest.plan.exercise.exercise_id.as_str();
    record
        .manifest
        .plan
        .exercise
        .revision_id
        .as_ref()
        .map(|id| open_stored_revision(store, ex, id.as_str()))
        .transpose()
}

/// `bundle export <run-a> [<run-b>] --out file.gorbundle`
pub fn export(
    assets: &AssetRoot,
    home: &Path,
    run_a: &str,
    run_b: Option<&str>,
    out_file: &Path,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let (a, a_at) = match load_run(home, run_a) {
        Ok(r) => r,
        Err(e) => return fail(err, e),
    };
    let b = match run_b.map(|r| load_run(home, r)).transpose() {
        Ok(b) => b,
        Err(e) => return fail(err, e),
    };
    let exercise = a.manifest.plan.exercise.exercise_id.to_string();
    if let Some((rb, _)) = &b
        && rb.manifest.plan.exercise.exercise_id != a.manifest.plan.exercise.exercise_id
    {
        return fail(
            err,
            format!(
                "the two runs are for different exercises ('{}' and '{}'). Remedy: export runs of one exercise",
                a.manifest.plan.exercise.exercise_id, rb.manifest.plan.exercise.exercise_id
            ),
        );
    }
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let world = match load_baseline(assets, &exercise) {
        Ok(w) => w,
        Err(e) => return fail(err, e),
    };
    let pack_root = assets.exercise_dir(&exercise);
    let rev_a = match revision_of(&store, &a) {
        Ok(r) => r,
        Err(e) => return fail(err, e),
    };
    let rev_a: Option<&Revision> = rev_a.as_ref().map(|l| &l.revision);
    let rev_b_loaded = match b.as_ref().map(|(r, _)| revision_of(&store, r)).transpose() {
        Ok(r) => r.flatten(),
        Err(e) => return fail(err, e),
    };
    let rev_b: Option<&Revision> = rev_b_loaded.as_ref().map(|l| &l.revision);

    let builder = BundleBuilder::new(&pack_root, &world);
    let bytes = match &b {
        Some((rb, _)) => builder.baseline(&a, rev_a).variant(rb, rev_b).build_comparison(),
        None => builder.run(&a, rev_a).build_run(),
    };
    let bytes = match bytes {
        Ok(b) => b,
        Err(e) => return fail(err, e),
    };
    if let Err(e) = write_bundle(out_file, &bytes) {
        return fail(err, e);
    }
    let _ = writeln!(
        out,
        "wrote {}  {} bytes  {}",
        out_file.display(),
        bytes.len(),
        if b.is_some() { "comparison bundle (baseline, variant)" } else { "run bundle" }
    );
    let _ = writeln!(out, "baseline run  {}  event digest {}", a_at.display(), short(&a.summary.event_digest));
    if let Some((rb, b_at)) = &b {
        let _ = writeln!(out, "variant run   {}  event digest {}", b_at.display(), short(&rb.summary.event_digest));
    }
    0
}

fn read_bundle(file: &Path) -> Result<ImportedBundle, String> {
    let bytes = std::fs::read(file).map_err(|e| {
        format!("cannot read {}: {e}. Remedy: check the path to the .gorbundle file", file.display())
    })?;
    import_bundle(&bytes).map_err(|e| format!("{}: {e}", file.display()))
}

fn print_import(file: &Path, imported: &ImportedBundle, out: &mut dyn Write) {
    let m = &imported.manifest;
    let _ = writeln!(
        out,
        "bundle   {}  {}  format {}  model {}  build {}",
        file.display(),
        match m.bundle_kind {
            BundleKind::Run => "run",
            BundleKind::Comparison => "comparison",
        },
        m.format_version,
        m.model_version,
        m.engine_build_id
    );
    let _ = writeln!(
        out,
        "exercise {} \"{}\"  base {}  pack {}  {} pack files carried",
        m.exercise.id,
        m.exercise.title,
        short(&m.exercise.base_hash),
        short(&m.exercise.content_hash),
        imported.asset_count
    );
    let _ = writeln!(
        out,
        "checks   every checksum, every run record and the comparison were verified; nothing partial was loaded"
    );
    for (role, record) in &imported.runs {
        let _ = writeln!(
            out,
            "run {role:<9} manifest {}  event digest {}  revision {}  {} events",
            short(&record.summary.manifest_hash),
            short(&record.summary.event_digest),
            record.manifest.plan.exercise.revision_id.as_ref().map_or_else(|| "baseline".to_string(), ToString::to_string),
            record.summary.event_count
        );
    }
    match imported.check_compatible() {
        Ok(()) => {
            let _ = writeln!(out, "rerun    possible with this build (same model version)");
        }
        Err(e) => {
            let _ = writeln!(out, "rerun    not possible: {e}");
        }
    }
    match &imported.comparison {
        Some(c) => {
            let _ = writeln!(out, "demonstration answers:");
            for line in demo_answers(c).text_lines() {
                let _ = writeln!(out, "  {line}");
            }
        }
        None => {
            for (role, record) in &imported.runs {
                print_run_report(record, role, "from the bundle", out);
            }
            let _ = writeln!(out, "(a single-run bundle has no comparison, so no demonstration answers)");
            return;
        }
    }
    let _ = writeln!(out, "{}", gor_core::INDICATIVE_LABEL);
}

/// Copy the bundle's profiles, revisions and runs into the profile directory.
fn save_into_profile(home: &Path, imported: &ImportedBundle, out: &mut dyn Write) -> Result<(), String> {
    let store = open_store(home)?;
    for p in &imported.profiles {
        let v = store.save_profile_version(p).map_err(|e| store_message(&e))?;
        let _ = writeln!(out, "saved profile {}  v{}  {}", p.profile_id, v.version, short(&v.hash));
    }
    for r in &imported.revisions {
        let saved = store
            .save_revision(&imported.manifest.exercise.id, r)
            .map_err(|e| format!("revision '{}': {}. Remedy: import into a fresh --profile-dir", r.revision_id, store_message(&e)))?;
        let _ = writeln!(
            out,
            "saved revision {}  {}",
            r.revision_id,
            if saved.already_stored { "(already stored, identical)" } else { "(new)" }
        );
    }
    for record in imported.runs.values() {
        let id = run_id_for(&record.manifest);
        let saved = store.save_run(id.as_str(), record).map_err(|e| store_message(&e))?;
        let _ = writeln!(
            out,
            "saved run {id}  {}",
            if saved.already_stored { "(already stored, identical)" } else { "(new)" }
        );
    }
    Ok(())
}

/// `bundle import <file> [--save]`
pub fn import(home: &Path, file: &Path, save: bool, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let imported = match read_bundle(file) {
        Ok(i) => i,
        Err(e) => return fail(err, e),
    };
    print_import(file, &imported, out);
    if save && let Err(e) = save_into_profile(home, &imported, out) {
        return fail(err, e);
    }
    0
}

/// `bundle rerun <file>`: exit 0 only for `Reproduced`.
pub fn rerun_cmd(file: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let imported = match read_bundle(file) {
        Ok(i) => i,
        Err(e) => return fail(err, e),
    };
    let scratch = match ScratchDir::new("gor-rerun") {
        Ok(s) => s,
        Err(e) => return fail(err, format!("cannot make a scratch folder: {e}. Remedy: free space in the temp folder")),
    };
    match rerun(&imported, scratch.path()) {
        Ok(Reproduction::Reproduced { event_digest }) => {
            let _ = writeln!(
                out,
                "Reproduced: every run was executed again from the bundled exercise pack and matched its recording \
                 (event digest {event_digest})"
            );
            0
        }
        Ok(Reproduction::NotReproduced { what_differs }) => {
            let _ = writeln!(out, "NotReproduced: a re-run was made and it differs from the recording");
            for line in what_differs {
                let _ = writeln!(out, "  {line}");
            }
            1
        }
        Ok(Reproduction::NotAttempted { reason }) => {
            let _ = writeln!(out, "NotAttempted: {reason}");
            1
        }
        Err(e) => fail(err, format!("{}: {e}", file.display())),
    }
}
