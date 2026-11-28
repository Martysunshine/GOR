//! `bundle export | import | rerun`: a second person imports the evidence into
//! a fresh offline profile and sees the three demonstration answers.

mod common;

use common::*;
use gor_cli::runs::read_run_dir;

#[test]
fn a_comparison_bundle_exports_imports_and_reproduces() {
    let f = fixture();
    let dir = temp_home();
    let bundle = dir.path().join("storm.gorbundle");
    let out = gor(&f.home, &["bundle", "export", BASELINE_RUN_ID, AFTER_RUN_ID, "--out", bundle.to_str().unwrap()]).ok();
    assert!(out.out.contains("comparison bundle (baseline, variant)"), "{}", out.out);
    assert!(bundle.is_file());

    // Import into a fresh profile directory with no revision and no stored profile.
    let fresh = temp_home();
    let imported = gor(fresh.path(), &["bundle", "import", bundle.to_str().unwrap()]).ok();
    let text = &imported.out;
    assert!(text.contains("comparison  format 1  model gor-model-1"), "{text}");
    assert!(text.contains("every checksum, every run record and the comparison were verified"), "{text}");
    assert!(text.contains(&format!("event digest {}", &f.baseline.summary.event_digest[..12])), "{text}");
    assert!(text.contains(&format!("event digest {}", &f.after.summary.event_digest[..12])), "{text}");
    assert!(text.contains("demonstration answers:"), "{text}");
    for tag in [
        "(a) rover-1 missed inspection valley-yard: road segment seg-041 was closed; first blocked at tick 838",
        "(b) drone-1 captured drone-1.obs-0040 at tick 200",
        "(c) drone-1.obs-0040 reached the dashboard at tick 420",
    ] {
        assert!(text.contains(tag), "missing '{tag}' in the import output");
    }
    // Importing alone saved nothing.
    assert!(!fresh.path().join("runs").exists());

    // --save puts the evidence into the profile: the runs are then readable there.
    let saved = gor(fresh.path(), &["bundle", "import", bundle.to_str().unwrap(), "--save"]).ok();
    assert!(saved.out.contains("saved revision after-storm"), "{}", saved.out);
    assert!(saved.out.contains("saved run stage3-baseline-") && saved.out.contains("saved run stage3-after-storm-"), "{}", saved.out);
    let ids = gor_cli::runs::stored_run_ids(fresh.path());
    assert_eq!(ids.len(), 2, "{ids:?}");
    let reopened = read_run_dir(&fresh.path().join("runs").join(&ids[0])).unwrap();
    assert!(reopened.summary.finished);
    // The same import again is idempotent.
    let again = gor(fresh.path(), &["bundle", "import", bundle.to_str().unwrap(), "--save"]).ok();
    assert!(again.out.contains("(already stored, identical)"), "{}", again.out);
    // The imported runs compare exactly as the originals do.
    let compare = gor(fresh.path(), &["compare", &ids[1], &ids[0]]).ok();
    assert!(compare.out.contains("baseline"), "{}", compare.out);

    // Rerun: only an actual re-execution may say Reproduced.
    let rerun = gor(fresh.path(), &["bundle", "rerun", bundle.to_str().unwrap()]).ok();
    assert!(rerun.out.starts_with("Reproduced: "), "{}", rerun.out);
    assert!(rerun.out.contains("event digest"), "{}", rerun.out);
}

#[test]
fn a_single_run_bundle_round_trips() {
    let f = fixture();
    let dir = temp_home();
    let bundle = dir.path().join("one.gorbundle");
    let out = gor(&f.home, &["bundle", "export", AFTER_RUN_ID, "--out", bundle.to_str().unwrap()]).ok();
    assert!(out.out.contains("run bundle"), "{}", out.out);
    let fresh = temp_home();
    let imported = gor(fresh.path(), &["bundle", "import", bundle.to_str().unwrap()]).ok();
    assert!(imported.out.contains("first blocked at tick 838 on segment seg-041"), "{}", imported.out);
    assert!(imported.out.contains("no comparison, so no demonstration answers"), "{}", imported.out);
    let rerun = gor(fresh.path(), &["bundle", "rerun", bundle.to_str().unwrap()]).ok();
    assert!(rerun.out.starts_with("Reproduced: "), "{}", rerun.out);
}

#[test]
fn a_damaged_or_foreign_bundle_is_refused_and_nothing_partial_is_shown() {
    let f = fixture();
    let dir = temp_home();
    let bundle = dir.path().join("storm.gorbundle");
    gor(&f.home, &["bundle", "export", BASELINE_RUN_ID, AFTER_RUN_ID, "--out", bundle.to_str().unwrap()]).ok();
    let original = std::fs::read(&bundle).unwrap();
    let fresh = temp_home();

    // One byte flipped inside the archive.
    let damaged = dir.path().join("damaged.gorbundle");
    let mut bytes = original.clone();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xFF;
    std::fs::write(&damaged, &bytes).unwrap();
    let damaged_name = damaged.display().to_string();
    for cmd in ["import", "rerun"] {
        let out = gor(fresh.path(), &["bundle", cmd, &damaged_name]).code(1);
        assert!(out.err.contains(&damaged_name), "{cmd}: the error names the file: {}", out.err);
        assert!(out.err.contains("Remedy"), "{cmd}: {}", out.err);
        assert!(!out.out.contains("demonstration answers") && !out.out.contains("Reproduced"), "{cmd}: nothing partial: {}", out.out);
    }

    // Truncated.
    let short = dir.path().join("short.gorbundle");
    std::fs::write(&short, &original[..original.len() / 3]).unwrap();
    let out = gor(fresh.path(), &["bundle", "import", short.to_str().unwrap()]).code(1);
    assert!(out.err.contains("short.gorbundle"), "{}", out.err);

    // Not a bundle at all, and missing.
    let junk = dir.path().join("junk.gorbundle");
    std::fs::write(&junk, b"this is not a zip file").unwrap();
    let out = gor(fresh.path(), &["bundle", "import", junk.to_str().unwrap()]).code(1);
    assert!(out.err.contains("junk.gorbundle"), "{}", out.err);
    let missing = dir.path().join("missing.gorbundle").display().to_string();
    let out = gor(fresh.path(), &["bundle", "import", &missing]).code(1);
    assert!(out.err.contains(&missing) && out.err.contains("Remedy"), "{}", out.err);
    assert!(!fresh.path().join("runs").exists(), "a refused import saves nothing");
}

#[test]
fn export_errors_name_the_run_and_never_write_a_partial_file() {
    let f = fixture();
    let dir = temp_home();
    let bundle = dir.path().join("none.gorbundle");
    let out = gor(&f.home, &["bundle", "export", "no-such-run", "--out", bundle.to_str().unwrap()]).code(1);
    assert!(out.err.contains("'no-such-run'") && out.err.contains("Remedy"), "{}", out.err);
    assert!(!bundle.exists());
    // Missing --out is a usage error.
    gor(&f.home, &["bundle", "export", BASELINE_RUN_ID]).code(2);
    // An After storm run exported from a profile that does not hold the revision says which one.
    let empty = temp_home();
    let copy = empty.path().join("runs").join(AFTER_RUN_ID);
    copy_dir(&f.after_dir, &copy);
    let out = gor(empty.path(), &["bundle", "export", AFTER_RUN_ID, "--out", bundle.to_str().unwrap()]).code(1);
    assert!(out.err.contains("revision 'after-storm'") && out.err.contains("Remedy"), "{}", out.err);
    assert!(!bundle.exists());
}
