//! Bundle safety and honesty: damaged or hostile archives, the report's
//! self-containment, format and model compatibility, atomic writes, and the
//! absence of timestamps and absolute paths.

mod common;

use common::*;
use gor_analysis::Comparison;
use gor_bundle::{
    BundleBuilder, BundleError, BundleKind, FORMAT_VERSION, Reproduction, export_run, import_bundle, materialise_pack,
    rerun, rerun_each, write_bundle,
};
use gor_core::canon::sha256_hex;
use gor_profiles::ProfileRegistry;
use gor_sim::{RunRecord, RunSummary};
use std::collections::BTreeMap;

fn bundle() -> &'static [u8] {
    demo_bundle()
}

fn text(files: &BTreeMap<String, Vec<u8>>, name: &str) -> String {
    String::from_utf8(files[name].clone()).unwrap()
}

// ---------------------------------------------------------------------------
// Offsets of a standard (non-zip64) archive, for the bomb-guard patches.
// ---------------------------------------------------------------------------

fn central_headers(bytes: &[u8]) -> Vec<usize> {
    let eocd = bytes.len() - 22;
    assert_eq!(&bytes[eocd..eocd + 4], b"PK\x05\x06", "no archive comment, no zip64");
    let count = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    let mut at = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    let mut out = Vec::new();
    for _ in 0..count {
        assert_eq!(&bytes[at..at + 4], b"PK\x01\x02");
        out.push(at);
        let n = u16::from_le_bytes([bytes[at + 28], bytes[at + 29]]) as usize;
        let m = u16::from_le_bytes([bytes[at + 30], bytes[at + 31]]) as usize;
        let k = u16::from_le_bytes([bytes[at + 32], bytes[at + 33]]) as usize;
        at += 46 + n + m + k;
    }
    out
}

fn declare_size(bytes: &mut [u8], entry: usize, size: u32) {
    let at = central_headers(bytes)[entry] + 24;
    bytes[at..at + 4].copy_from_slice(&size.to_le_bytes());
}

// ---------------------------------------------------------------------------
// All-or-nothing import
// ---------------------------------------------------------------------------

#[test]
fn a_damaged_entry_is_refused_naming_exactly_that_file() {
    let sha_of_terrain = {
        let imported = import_bundle(bundle()).unwrap();
        imported.pack_files.iter().find(|f| f.path.starts_with("terrain/")).unwrap().sha256.clone()
    };
    let terrain = format!("objects/{sha_of_terrain}");
    let targets = [
        "runs/variant/events.jsonl",
        "runs/baseline/states.jsonl",
        "runs/variant/summary.json",
        terrain.as_str(),
        "objects.json",
        "report.html",
        "bundle.json",
        "metrics/variant.csv",
        "scenario/after-storm.json",
        "comparison/comparison.json",
        "ASSUMPTIONS.md",
    ];
    for name in targets {
        // The content changes but SHA256SUMS does not: a checksum mismatch.
        let damaged = tamper(bundle(), |f| {
            let data = f.get_mut(name).unwrap();
            let mid = data.len() / 2;
            data[mid] ^= 0x01;
        });
        let err = import_bundle(&damaged).expect_err(name);
        assert!(matches!(&err, BundleError::ChecksumMismatch { path, .. } if path == name), "{name}: {err}");
        assert_eq!(err.asset(), Some(name));
        assert!(err.to_string().contains(name) && err.to_string().contains("Remedy"), "{err}");

        // A byte flipped inside the compressed archive: still names the file.
        let raw = flip_stored_byte(bundle(), name);
        let err = import_bundle(&raw).expect_err(name);
        assert_eq!(err.asset(), Some(name), "{name}: {err}");
    }
}

#[test]
fn whole_file_damage_is_refused() {
    let b = bundle();
    for (what, bytes) in [
        ("empty", Vec::new()),
        ("wrong magic", b"this is not a bundle at all, just some text".to_vec()),
        ("ten bytes", b[..10].to_vec()),
        ("truncated by half", b[..b.len() / 2].to_vec()),
        ("truncated by one byte", b[..b.len() - 1].to_vec()),
        ("local header only", b[..64].to_vec()),
    ] {
        let err = import_bundle(&bytes).expect_err(what);
        assert!(matches!(err, BundleError::Malformed { .. }), "{what}: {err}");
    }
}

#[test]
fn consistent_checksums_do_not_hide_an_inconsistent_run() {
    // Drop the last event line and fix SHA256SUMS: the run record's own checks catch it.
    let edited = rewrite(bundle(), |f| {
        let mut lines: Vec<&str> = std::str::from_utf8(&f["runs/variant/events.jsonl"]).unwrap().lines().collect();
        lines.pop();
        let joined = lines.join("\n") + "\n";
        f.insert("runs/variant/events.jsonl".into(), joined.into_bytes());
    });
    let err = import_bundle(&edited).unwrap_err();
    assert!(matches!(&err, BundleError::RunInvalid { role, .. } if role == "variant"), "{err}");
}

#[test]
fn a_comparison_that_does_not_match_its_runs_is_refused() {
    let edited = rewrite(bundle(), |f| {
        let c = text(f, "comparison/comparison.json").replacen("\"first_blocked_tick\":838", "\"first_blocked_tick\":839", 1);
        assert!(c.contains("839"));
        f.insert("comparison/comparison.json".into(), c.into_bytes());
    });
    let err = import_bundle(&edited).unwrap_err();
    assert_eq!(err.asset(), Some("comparison/comparison.json"), "{err}");
}

#[test]
fn a_missing_scenario_revision_is_refused_by_name() {
    let edited = rewrite(bundle(), |f| {
        f.remove("scenario/after-storm.json");
    });
    let err = import_bundle(&edited).unwrap_err();
    assert!(matches!(&err, BundleError::MissingFile { path } if path == "scenario/after-storm.json"), "{err}");
}

// ---------------------------------------------------------------------------
// Zip safety
// ---------------------------------------------------------------------------

#[test]
fn hostile_entry_names_are_refused() {
    for name in ["../evil.txt", "dir/../../evil.txt", "/abs/evil.txt", "a\\b.txt", "C:/evil.txt", "C:evil.txt", "dir/", "x/./y.txt"] {
        let mut entries: Vec<(String, Vec<u8>)> = unzip(bundle()).into_iter().collect();
        entries.push((name.to_string(), b"x".to_vec()));
        let err = import_bundle(&zip_entries(&entries)).expect_err(name);
        assert!(matches!(&err, BundleError::UnsafePath { path, .. } if path == name), "{name}: {err}");
    }
}

#[test]
fn names_that_collide_after_case_folding_are_refused() {
    let mut entries: Vec<(String, Vec<u8>)> = unzip(bundle()).into_iter().collect();
    entries.push(("Report.HTML".to_string(), b"<p>other</p>".to_vec()));
    let err = import_bundle(&zip_entries(&entries)).unwrap_err();
    assert!(matches!(&err, BundleError::UnsafePath { path, .. } if path == "Report.HTML"), "{err}");
}

#[test]
fn an_exactly_duplicated_name_is_refused() {
    let entries = vec![("aaa.txt".to_string(), b"one".to_vec()), ("aab.txt".to_string(), b"two".to_vec())];
    let mut bytes = zip_entries(&entries);
    // Rename the second entry to the first's name in the local and central headers.
    let (from, to) = (b"aab.txt", b"aaa.txt");
    let mut at = 0;
    while let Some(pos) = bytes[at..].windows(from.len()).position(|w| w == from) {
        bytes[at + pos..at + pos + from.len()].copy_from_slice(to);
        at += pos + from.len();
    }
    let err = import_bundle(&bytes).unwrap_err();
    assert!(matches!(&err, BundleError::UnsafePath { path, .. } if path == "aaa.txt"), "{err}");
}

#[test]
fn an_entry_not_listed_in_the_sums_is_refused() {
    let unlisted = tamper(bundle(), |f| {
        f.insert("extra.txt".into(), b"hello".to_vec());
    });
    let err = import_bundle(&unlisted).unwrap_err();
    assert!(matches!(&err, BundleError::UnsafePath { path, .. } if path == "extra.txt"), "{err}");

    // Listed and checksummed, but nothing in bundle.json refers to it.
    let unreferenced = rewrite(bundle(), |f| {
        f.insert("extra.txt".into(), b"hello".to_vec());
    });
    let err = import_bundle(&unreferenced).unwrap_err();
    assert_eq!(err.asset(), Some("extra.txt"), "{err}");
}

#[test]
fn a_listed_entry_that_is_absent_is_refused() {
    let missing = tamper(bundle(), |f| {
        f.remove("runs/variant/states.jsonl");
    });
    let err = import_bundle(&missing).unwrap_err();
    assert!(matches!(&err, BundleError::MissingFile { path } if path == "runs/variant/states.jsonl"), "{err}");
    let no_sums = tamper(bundle(), |f| {
        f.remove("SHA256SUMS");
    });
    let err = import_bundle(&no_sums).unwrap_err();
    assert!(matches!(&err, BundleError::MissingFile { path } if path == "SHA256SUMS"), "{err}");
}

#[test]
fn the_zip_bomb_guard_acts_before_inflating() {
    // One entry declaring more than the per-entry cap (256 MiB): its real data is tiny.
    let mut one = bundle().to_vec();
    declare_size(&mut one, 3, 300 * 1024 * 1024);
    let err = import_bundle(&one).unwrap_err();
    assert!(matches!(err, BundleError::TooLarge { limit, .. } if limit == 256 * 1024 * 1024), "{err}");

    // Three entries declaring 200 MiB each: each is allowed, the total (600 MiB) is not.
    let mut many = bundle().to_vec();
    for i in 0..3 {
        declare_size(&mut many, i, 200 * 1024 * 1024);
    }
    let err = import_bundle(&many).unwrap_err();
    assert!(matches!(err, BundleError::TooLarge { limit, .. } if limit == 512 * 1024 * 1024), "{err}");

    // An entry that inflates to more than it declares is refused (not read to the end).
    let mut lying = bundle().to_vec();
    let report_index = unzip(bundle()).keys().position(|k| k == "report.html").unwrap();
    declare_size(&mut lying, report_index, 10);
    let err = import_bundle(&lying).unwrap_err();
    assert_eq!(err.asset(), Some("report.html"), "{err}");

    // More than 100 000 entries.
    let entries: Vec<(String, Vec<u8>)> = (0..100_001).map(|i| (format!("f{i:06}"), Vec::new())).collect();
    let err = import_bundle(&zip_entries(&entries)).unwrap_err();
    assert!(matches!(err, BundleError::TooLarge { limit: 100_000, .. }), "{err}");
}

// ---------------------------------------------------------------------------
// Format, model, SHA256SUMS
// ---------------------------------------------------------------------------

#[test]
fn sha256sums_has_the_documented_format() {
    let files = unzip(bundle());
    let sums = text(&files, "SHA256SUMS");
    assert!(sums.ends_with('\n'));
    let mut previous = "";
    let mut listed = Vec::new();
    for line in sums.lines() {
        let (sha, path) = line.split_once("  ").expect("two spaces");
        assert_eq!(sha.len(), 64);
        assert!(sha.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)), "{line}");
        assert!(path > previous, "sorted and unique: {path}");
        previous = path;
        assert_eq!(sha, sha256_hex(&files[path]), "{path}");
        listed.push(path.to_string());
    }
    let mut others: Vec<String> = files.keys().filter(|k| *k != "SHA256SUMS").cloned().collect();
    others.sort();
    assert_eq!(listed, others, "every other file, and not SHA256SUMS itself");
    // Entries are stored sorted by path.
    let order: Vec<String> = {
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(bundle())).unwrap();
        (0..a.len()).map(|i| a.by_index(i).unwrap().name().to_string()).collect()
    };
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
}

#[test]
fn format_version_two_is_unsupported() {
    let v2 = rewrite(bundle(), |f| {
        let b = text(f, "bundle.json").replacen("\"format_version\": 1", "\"format_version\": 2", 1);
        assert!(b.contains("\"format_version\": 2"));
        f.insert("bundle.json".into(), b.into_bytes());
    });
    let err = import_bundle(&v2).unwrap_err();
    assert!(
        matches!(err, BundleError::UnsupportedFormat { found: 2, supported }  if supported == FORMAT_VERSION),
        "{err}"
    );
}

/// A pair of records stamped with another model version, summaries recomputed.
fn other_model_records() -> (RunRecord, RunRecord) {
    let d = demo();
    let restamp = |r: &RunRecord| {
        let mut r = r.clone();
        r.manifest.model_version = "gor-model-0".to_string();
        r.summary = RunSummary::compute(&r.manifest, &r.events, &r.observations, &r.states);
        r.validate().expect("still internally consistent");
        r
    };
    (restamp(&d.baseline), restamp(&d.variant))
}

#[test]
fn another_model_version_imports_for_display_but_is_not_rerun() {
    let d = demo();
    let (base, var) = other_model_records();
    let bytes = BundleBuilder::new(&pack_root(), &d.base)
        .baseline(&base, None)
        .variant(&var, Some(&d.revision))
        .build_comparison()
        .expect("export");
    let imported = import_bundle(&bytes).expect("import still works for display");
    assert_eq!(imported.manifest.model_version, "gor-model-0");
    assert_eq!(imported.runs.len(), 2);
    assert!(imported.report_html.contains("gor-model-0"));
    assert!(matches!(
        imported.check_compatible(),
        Err(BundleError::IncompatibleModel { bundle, this_build }) if bundle == "gor-model-0" && this_build == gor_core::MODEL_VERSION
    ));
    let dir = tempfile::tempdir().unwrap();
    match rerun(&imported, dir.path()).unwrap() {
        Reproduction::NotAttempted { reason } => assert!(reason.contains("incompatible conditions"), "{reason}"),
        other => panic!("expected NotAttempted, got {other:?}"),
    }
    assert!(!dir.path().join("ridge-road").exists(), "nothing was rebuilt or run");
}

#[test]
fn a_forged_but_self_consistent_run_is_imported_and_not_reproduced() {
    // Edit one event's progress and recompute the summary: validate() passes
    // (docs/TICK_SEMANTICS.md section 9, item 11) and only a re-run can tell.
    let d = demo();
    let mut forged = d.variant.clone();
    let i = forged.events.iter().position(|e| e.kind == gor_core::event::EventKind::VehicleBlocked).unwrap();
    forged.events[i].progress_um = forged.events[i].progress_um.map(|p| p + 1);
    forged.summary = RunSummary::compute(&forged.manifest, &forged.events, &forged.observations, &forged.states);
    forged.validate().expect("the forgery is internally consistent");
    let bytes = BundleBuilder::new(&pack_root(), &d.base)
        .baseline(&d.baseline, None)
        .variant(&forged, Some(&d.revision))
        .build_comparison()
        .unwrap();
    let imported = import_bundle(&bytes).expect("checksums and consistency cannot catch it");
    let dir = tempfile::tempdir().unwrap();
    let each = rerun_each(&imported, dir.path()).unwrap();
    assert!(matches!(each["baseline"], Reproduction::Reproduced { .. }));
    match &each["variant"] {
        Reproduction::NotReproduced { what_differs } => {
            assert!(what_differs.iter().any(|l| l.contains("variant")), "{what_differs:?}");
            assert!(what_differs.iter().any(|l| l.contains("event")), "{what_differs:?}");
        }
        other => panic!("expected NotReproduced, got {other:?}"),
    }
    assert!(matches!(rerun(&imported, dir.path()).unwrap(), Reproduction::NotReproduced { .. }));
}

// ---------------------------------------------------------------------------
// report.html
// ---------------------------------------------------------------------------

#[test]
fn the_report_is_self_contained_and_carries_the_answers() {
    let imported = import_bundle(bundle()).unwrap();
    let html = &imported.report_html;
    for forbidden in [
        "http://", "https://", "//cdn", "src=", "href=", "url(", "@import", "<link", "<img", "<iframe", "<object", "<embed",
        "fetch(", "XMLHttpRequest", "WebSocket", "import(", "srcset", "xlink", "data:", "file:", "<form",
    ] {
        assert!(!html.contains(forbidden), "report.html contains '{forbidden}'");
    }
    // The three answers.
    assert!(html.contains("What this bundle proves"));
    for needle in [
        "(a)",
        "Valley rover",
        "rover-1 missed inspection valley-yard",
        "rover-1 missed inspection ridge-pumping",
        "road segment seg-041 was closed; first blocked at tick 838",
        "(b)",
        "drone-1 captured drone-1.obs-0040 at tick 200",
        "lost: the on-board buffer was full",
        "(c)",
        "drone-1.obs-0047 reached the dashboard at tick 250",
        "Indicative simulation",
    ] {
        assert!(html.contains(needle), "report.html lacks '{needle}'");
    }
    // The interactive parts.
    for needle in ["type=\"range\"", "id=\"scrub\"", "id=\"ev-filter\"", "type=\"checkbox\"", "<svg", "id=\"obs\"", "id=\"ev\""] {
        assert!(html.contains(needle), "report.html lacks '{needle}'");
    }
    // Exactly two scripts: the data block and the code.
    assert_eq!(html.matches("<script").count(), 2);
    // Deterministic, and a function of the bundle alone.
    let again = import_bundle(bundle()).unwrap();
    assert_eq!(again.report_html, imported.report_html);
}

#[test]
fn the_report_escapes_text_from_the_run() {
    let d = demo();
    let mut registry = ProfileRegistry::with_builtins();
    let payload = "<script>alert(1)</script>";
    let mut plan = plan_for(&d.base, &mut registry);
    plan.vehicles[0].name = payload.to_string();
    plan.title = "Storm <b>check</b> \"quoted\"".to_string();
    let manifest = gor_sim::RunManifest::compile(&d.base, &plan, &registry).unwrap();
    let mut engine = gor_sim::Engine::new(std::sync::Arc::new(d.base.clone()), manifest).unwrap();
    engine.run_to_end();
    let record = RunRecord::from_engine(&engine);
    let bytes = export_run(&gor_bundle::RunBundleInputs {
        pack_root: &pack_root(),
        world: &d.base,
        run: gor_bundle::RunInput { record: &record, revision: None },
        git_describe: None,
    })
    .unwrap();
    let imported = import_bundle(&bytes).unwrap();
    assert_eq!(imported.manifest.bundle_kind, BundleKind::Run);
    let html = &imported.report_html;
    assert!(!html.contains(payload), "the raw payload must not appear");
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<b>check</b>"));
    assert!(html.contains("Storm &lt;b&gt;check&lt;/b&gt; &quot;quoted&quot;"));
    assert_eq!(html.matches("<script").count(), 2, "only the report's own two scripts");
    // A run bundle shows (b) and (c) but no comparison section.
    assert!(html.contains("(b)") && html.contains("(c)"));
    assert!(!html.contains("id=\"inputs\""));

    // A hostile name inside the embedded data cannot close the data block either.
    assert_eq!(gor_bundle::html_escape("a&b<c>\"d'"), "a&amp;b&lt;c&gt;&quot;d&#39;");
}

// ---------------------------------------------------------------------------
// Run bundle, materialise
// ---------------------------------------------------------------------------

#[test]
fn a_single_run_bundle_round_trips_and_reproduces() {
    let d = demo();
    let bytes = BundleBuilder::new(&pack_root(), &d.base).run(&d.variant, Some(&d.revision)).build_run().unwrap();
    let imported = import_bundle(&bytes).unwrap();
    assert_eq!(imported.manifest.bundle_kind, BundleKind::Run);
    assert_eq!(imported.runs.keys().collect::<Vec<_>>(), ["run"]);
    assert!(imported.comparison.is_none());
    assert_eq!(imported.revisions.len(), 1);
    assert_eq!(imported.profiles.len(), 2, "rover and the author-created drone profile");
    assert!(imported.asset_count > 300, "the pack's files travel with the run");
    assert_eq!(imported.runs["run"], d.variant);
    let dir = tempfile::tempdir().unwrap();
    let Reproduction::Reproduced { event_digest } = rerun(&imported, dir.path()).unwrap() else { panic!("expected reproduced") };
    assert_eq!(event_digest, d.variant.summary.event_digest);
}

#[test]
fn exports_validate_their_inputs() {
    let d = demo();
    // A revision run without its revision file.
    let err = BundleBuilder::new(&pack_root(), &d.base).run(&d.variant, None).build_run().unwrap_err();
    assert!(matches!(err, BundleError::InvalidInput { .. }), "{err}");
    // A baseline run given a revision.
    let err = BundleBuilder::new(&pack_root(), &d.base).run(&d.baseline, Some(&d.revision)).build_run().unwrap_err();
    assert!(matches!(err, BundleError::InvalidInput { .. }), "{err}");
    // An edited world instead of the baseline.
    let err = BundleBuilder::new(&pack_root(), &d.storm_world).run(&d.variant, Some(&d.revision)).build_run().unwrap_err();
    assert!(matches!(err, BundleError::InvalidInput { .. }), "{err}");
    // Missing inputs.
    assert!(BundleBuilder::new(&pack_root(), &d.base).build_comparison().is_err());
    assert!(BundleBuilder::new(&pack_root(), &d.base).build_run().is_err());
}

#[test]
fn materialise_rebuilds_a_verifying_pack_and_refuses_to_clobber_other_directories() {
    let imported = import_bundle(bundle()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = materialise_pack(&imported, dir.path()).unwrap();
    assert!(root.ends_with("ridge-road"));
    gor_exercise::ExercisePack::open(&root).unwrap().verify().unwrap();
    assert_eq!(hash_tree(&root), hash_tree(&pack_root()));
    // A second call replaces the first rebuild.
    std::fs::write(root.join("stray.txt"), "x").unwrap();
    let again = materialise_pack(&imported, dir.path()).unwrap();
    assert_eq!(again, root);
    assert!(!root.join("stray.txt").exists());
    // A directory of that name that is not a pack is left alone.
    let other = tempfile::tempdir().unwrap();
    std::fs::create_dir(other.path().join("ridge-road")).unwrap();
    std::fs::write(other.path().join("ridge-road").join("precious.txt"), "keep").unwrap();
    let err = materialise_pack(&imported, other.path()).unwrap_err();
    assert!(matches!(err, BundleError::InvalidInput { .. }), "{err}");
    assert!(other.path().join("ridge-road").join("precious.txt").exists());
}

// ---------------------------------------------------------------------------
// write_bundle
// ---------------------------------------------------------------------------

#[test]
fn write_bundle_is_atomic() {
    let dir = tempfile::tempdir().unwrap();
    // Success: the file appears whole and no temporary file remains.
    let target = dir.path().join("a.gorbundle");
    write_bundle(&target, b"first").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"first");
    write_bundle(&target, b"second, longer").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"second, longer");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temporary file is left");

    // Failure before anything is written: the directory does not exist.
    let missing = dir.path().join("nope").join("b.gorbundle");
    let err = write_bundle(&missing, b"data").unwrap_err();
    assert!(matches!(err, BundleError::Io { .. }), "{err}");
    assert!(!dir.path().join("nope").exists());

    // Failure at the last step (the target is a directory): nothing partial is left behind.
    let blocked = dir.path().join("c.gorbundle");
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(blocked.join("keep.txt"), "keep").unwrap();
    let before: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    let err = write_bundle(&blocked, b"data").unwrap_err();
    assert!(matches!(err, BundleError::Io { .. }), "{err}");
    let mut after: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    let mut before = before;
    before.sort();
    after.sort();
    assert_eq!(before, after, "no .partial file survives a failed write");
    assert!(blocked.join("keep.txt").exists());
}

// ---------------------------------------------------------------------------
// No timestamps, no absolute paths
// ---------------------------------------------------------------------------

/// The current calendar year (UTC), computed from the system clock.
fn current_year() -> i64 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let mut days = secs / 86_400;
    let mut year = 1970;
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let len = if leap { 366 } else { 365 };
        if days < len {
            return year;
        }
        days -= len;
        year += 1;
    }
}

/// Whether `needle` occurs not glued to other letters or digits (hex digests may hold "2026" by chance).
fn contains_standalone(haystack: &str, needle: &str) -> bool {
    let b = haystack.as_bytes();
    haystack.match_indices(needle).any(|(i, _)| {
        let before = i.checked_sub(1).map(|j| b[j]);
        let after = b.get(i + needle.len()).copied();
        !before.is_some_and(|c| c.is_ascii_alphanumeric()) && !after.is_some_and(|c| c.is_ascii_alphanumeric())
    })
}

#[test]
fn the_bundle_holds_no_timestamps_and_no_absolute_paths() {
    let files = unzip(bundle());
    let root = pack_root().canonicalize().unwrap();
    let root_text = root.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let years = [current_year().to_string(), "2026".to_string()];
    for (name, data) in &files {
        let lossy = String::from_utf8_lossy(data);
        for abs in ["C:\\", "C:/", "/Users/", "/home/", "\\\\?\\", "marti"] {
            assert!(!lossy.contains(abs), "{name} contains '{abs}'");
        }
        assert!(!lossy.contains(&root_text), "{name} contains the pack's absolute path");
        if name.starts_with("objects/") {
            continue; // raw pack content; its manifest names a calendar-dated pack version
        }
        for y in &years {
            assert!(!contains_standalone(&lossy, y), "{name} contains the year {y}");
        }
        // No ISO-8601 style date or clock time: 4 digits, '-', 2 digits, '-', 2 digits.
        let b = data.as_slice();
        for w in b.windows(10) {
            let date = w[..4].iter().all(u8::is_ascii_digit)
                && w[4] == b'-'
                && w[5..7].iter().all(u8::is_ascii_digit)
                && w[7] == b'-'
                && w[8..10].iter().all(u8::is_ascii_digit);
            assert!(!date, "{name} contains something date-like: {}", String::from_utf8_lossy(w));
        }
    }
    // The archive's own entry timestamps are the fixed 1980-01-01 00:00:00.
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bundle())).unwrap();
    for i in 0..archive.len() {
        let f = archive.by_index(i).unwrap();
        let t = f.last_modified().expect("a timestamp field is present");
        assert_eq!((t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second()), (1980, 1, 1, 0, 0, 0), "{}", f.name());
        assert!(f.extra_data().is_none_or(<[u8]>::is_empty), "{} has extra fields", f.name());
    }
}

#[test]
fn the_control_pair_bundle_has_matching_runs() {
    // A baseline-against-baseline bundle: the comparison inside says every delta is zero.
    let d = demo();
    let mut registry = ProfileRegistry::with_builtins();
    let again = run(&d.base, &mut registry);
    let bytes = BundleBuilder::new(&pack_root(), &d.base).baseline(&d.baseline, None).variant(&again, None).build_comparison().unwrap();
    let imported = import_bundle(&bytes).unwrap();
    let c: &Comparison = imported.comparison.as_ref().unwrap();
    assert!(c.all_deltas_zero() && c.is_matched() && c.missed_stops.is_empty());
    assert!(imported.revisions.is_empty());
}
