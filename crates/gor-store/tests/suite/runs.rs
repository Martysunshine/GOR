//! Run plans and run records.

use crate::common::*;
use gor_profiles::ProfileRegistry;
use gor_store::{Fault, FaultInjector, Store, StoreError};
use std::path::PathBuf;

const FILES: [&str; 5] = [
    "manifest.json",
    "events.jsonl",
    "observations.jsonl",
    "states.jsonl",
    "summary.json",
];

fn run_dir(store: &Store, id: &str) -> PathBuf {
    store.root().join("runs").join(id)
}

#[test]
fn a_real_run_saves_and_opens_identically() {
    let (_dir, store) = sandbox();
    let record = run_record();
    assert!(record.summary.finished, "the fixture run is finished");
    let saved = store.save_run("run-1", &record).unwrap();
    assert!(!saved.already_stored);
    assert_eq!(saved.path, run_dir(&store, "run-1"));

    let mut names: Vec<String> = tree(&run_dir(&store, "run-1"));
    names.sort();
    let mut expected: Vec<String> = FILES.iter().map(|s| s.to_string()).collect();
    expected.sort();
    assert_eq!(names, expected, "exactly the five files, nothing else");
    for (name, bytes) in record.to_files() {
        assert_eq!(
            read(&run_dir(&store, "run-1").join(&name)),
            bytes,
            "{name} is the record's own bytes"
        );
    }

    let opened = store.open_run("run-1").unwrap();
    assert_eq!(opened, record);
    assert!(temps_in(store.root()).is_empty());

    // Saving the same record again changes nothing; a different record under the ID is refused.
    let again = store.save_run("run-1", &record).unwrap();
    assert!(again.already_stored);
    let other = run_record_for(&["seg-a"], "Storm check, segment closed");
    assert_ne!(other.summary.event_digest, record.summary.event_digest);
    let err = store.save_run("run-1", &other).unwrap_err();
    assert!(
        matches!(&err, StoreError::IdConflict { kind: "run", id, .. } if id == "run-1"),
        "{err:?}"
    );
    assert_eq!(store.open_run("run-1").unwrap(), record);
}

#[test]
fn listing_shows_the_headline_of_each_run() {
    let (_dir, store) = sandbox();
    let first = run_record();
    let second = run_record_for(&["seg-a"], "Storm check, segment closed");
    store.save_run("run-b", &second).unwrap();
    store.save_run("run-a", &first).unwrap();

    let list = store.list_runs().unwrap();
    assert!(list.unreadable.is_empty());
    assert_eq!(
        list.runs
            .iter()
            .map(|r| r.run_id.as_str())
            .collect::<Vec<_>>(),
        ["run-a", "run-b"]
    );
    let a = &list.runs[0];
    assert_eq!(a.plan_title, "Storm check");
    assert_eq!(a.plan_id.as_str(), "storm-check");
    assert_eq!(a.exercise_id.as_str(), "test");
    assert_eq!(a.revision_id, None);
    assert_eq!(a.final_tick, first.summary.final_tick);
    assert_eq!(a.final_tick, 25);
    assert_eq!(a.event_digest, first.summary.event_digest);
    assert_eq!(a.manifest_hash, first.summary.manifest_hash);
    assert!(a.finished && a.comparable);
    assert_eq!(list.runs[1].plan_title, "Storm check, segment closed");
    assert_eq!(list.runs[1].event_digest, second.summary.event_digest);
}

/// Change the first ASCII digit of `file` to a different digit.
fn tamper(store: &Store, run: &str, file: &str) {
    let path = run_dir(store, run).join(file);
    let mut bytes = read(&path);
    let at = bytes
        .iter()
        .position(u8::is_ascii_digit)
        .expect("the file holds a digit");
    bytes[at] = if bytes[at] == b'7' { b'8' } else { b'7' };
    std::fs::write(&path, bytes).unwrap();
}

#[test]
fn a_run_changed_by_one_byte_fails_to_open_and_names_the_file() {
    for file in [
        "events.jsonl",
        "observations.jsonl",
        "states.jsonl",
        "summary.json",
        "manifest.json",
    ] {
        let (_dir, store) = sandbox();
        store.save_run("run-1", &run_record()).unwrap();
        tamper(&store, "run-1", file);
        let err = store.open_run("run-1").unwrap_err();
        match &err {
            StoreError::Corrupt { path, detail } => {
                // The error names the file at fault, in its path or in its text. For a changed
                // manifest that may be a file that no longer agrees with it.
                let named = path.ends_with(file) || detail.contains(file);
                let named_any =
                    path.ends_with("manifest.json") || FILES.iter().any(|f| detail.contains(f));
                if file == "manifest.json" {
                    assert!(named_any, "{path:?}: {detail}");
                } else {
                    assert!(named, "{file}: {path:?}: {detail}");
                }
            }
            other => panic!("{file}: expected Corrupt, got {other:?}"),
        }
    }
}

#[test]
fn a_run_file_that_is_missing_or_truncated_is_named() {
    let (_dir, store) = sandbox();
    store.save_run("run-1", &run_record()).unwrap();
    let states = run_dir(&store, "run-1").join("states.jsonl");
    let bytes = read(&states);
    std::fs::write(&states, &bytes[..bytes.len() / 2]).unwrap();
    let err = store.open_run("run-1").unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { detail, .. } if detail.contains("states.jsonl")),
        "{err:?}"
    );

    std::fs::remove_file(run_dir(&store, "run-1").join("summary.json")).unwrap();
    let err = store.open_run("run-1").unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { path, .. } if path.ends_with("summary.json")),
        "{err:?}"
    );
    assert!(matches!(
        store.open_run("run-9"),
        Err(StoreError::NotFound { .. })
    ));
}

#[test]
fn a_run_killed_mid_save_leaves_no_partial_run_directory() {
    for fault in [Fault::SaveAfterTemp, Fault::SaveAfterValidate] {
        let (_dir, store) = sandbox();
        let root = store.root().to_path_buf();
        store.save_run("run-1", &run_record()).unwrap();
        let committed = tree(&run_dir(&store, "run-1"));

        let faulty = store.with_faults(FaultInjector::at(fault));
        let err = faulty
            .save_run("run-2", &run_record_for(&["seg-a"], "Second"))
            .unwrap_err();
        assert!(matches!(err, StoreError::Interrupted { .. }), "{err:?}");
        assert!(
            !run_dir(&store, "run-2").exists(),
            "{fault:?}: the run directory never appeared"
        );
        let temps = temps_in(&root);
        assert!(
            !temps.is_empty() && temps.iter().all(|t| t.starts_with("runs/.run-2.tmp-")),
            "{temps:?}"
        );
        // Even before recovery, the listing and open do not see a run-2 or choke on the temp directory.
        let list = store.list_runs().unwrap();
        assert_eq!(list.runs.len(), 1);
        assert!(list.unreadable.is_empty());
        assert!(matches!(
            store.open_run("run-2"),
            Err(StoreError::NotFound { .. })
        ));

        drop(faulty);
        let reopened = Store::open_with(&root, FaultInjector::none()).unwrap();
        assert!(
            reopened
                .recovery()
                .removed_temps
                .iter()
                .all(|t| t.starts_with("runs/.run-2.tmp-"))
        );
        assert_eq!(reopened.recovery().removed_temps.len(), 1);
        assert!(
            temps_in(&root).is_empty(),
            "recovery removed the incomplete run directory"
        );
        assert!(!run_dir(&reopened, "run-2").exists());
        assert_eq!(
            tree(&run_dir(&reopened, "run-1")),
            committed,
            "the committed run is untouched"
        );
        assert_eq!(reopened.open_run("run-1").unwrap(), run_record());
    }
}

#[test]
fn an_invalid_record_is_not_saved() {
    let (_dir, store) = sandbox();
    let mut record = run_record();
    record.events.pop();
    let err = store.save_run("run-1", &record).unwrap_err();
    assert!(matches!(&err, StoreError::Invalid { .. }), "{err:?}");
    assert!(!run_dir(&store, "run-1").exists());
    assert!(temps_in(store.root()).is_empty());
}

#[test]
fn a_run_directory_missing_a_file_is_set_aside_on_open_never_deleted() {
    let (_dir, store) = sandbox();
    let root = store.root().to_path_buf();
    store.save_run("run-1", &run_record()).unwrap();
    store.save_run("run-2", &run_record()).unwrap();
    std::fs::remove_file(run_dir(&store, "run-2").join("events.jsonl")).unwrap();
    let kept = read(&run_dir(&store, "run-2").join("manifest.json"));

    let reopened = Store::open_with(&root, FaultInjector::none()).unwrap();
    assert_eq!(reopened.recovery().quarantined, ["runs/run-2"]);
    assert!(!run_dir(&reopened, "run-2").exists());
    let moved = root.join("quarantine").join("runs__run-2.q1");
    assert_eq!(
        read(&moved.join("manifest.json")),
        kept,
        "its remaining files are kept"
    );
    assert_eq!(reopened.list_runs().unwrap().runs.len(), 1);
    assert!(reopened.open_run("run-1").is_ok());
}

#[test]
fn delete_run_removes_only_the_named_run_and_only_on_request() {
    let (_dir, store) = sandbox();
    store.save_run("run-1", &run_record()).unwrap();
    store
        .save_run("run-2", &run_record_for(&["seg-a"], "Other"))
        .unwrap();
    // Nothing deletes a run implicitly: reopening and listing leave both.
    let store = Store::open_with(store.root(), FaultInjector::none()).unwrap();
    assert_eq!(store.list_runs().unwrap().runs.len(), 2);

    store.delete_run("run-1").unwrap();
    assert!(!run_dir(&store, "run-1").exists());
    assert!(temps_in(store.root()).is_empty());
    assert_eq!(store.list_runs().unwrap().runs.len(), 1);
    assert!(store.open_run("run-2").is_ok());
    assert!(matches!(
        store.delete_run("run-1"),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        store.delete_run("../run-2"),
        Err(StoreError::InvalidId { .. })
    ));
    assert!(store.open_run("run-2").is_ok());
}

#[test]
fn plans_round_trip_and_unknown_schemas_are_named() {
    let (_dir, store) = sandbox();
    let world = sim_world(&[]);
    let plan = run_plan(&world, &mut ProfileRegistry::new());
    let path = store.save_plan(&plan).unwrap();
    assert!(path.ends_with("storm-check.json"));
    assert_eq!(store.load_plan("storm-check").unwrap(), plan);
    assert_eq!(
        store
            .list_plans()
            .unwrap()
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>(),
        ["storm-check"]
    );

    // Plans are working documents: saving again replaces.
    let mut edited = plan.clone();
    edited.title = "Storm check v2".into();
    store.save_plan(&edited).unwrap();
    assert_eq!(
        store.load_plan("storm-check").unwrap().title,
        "Storm check v2"
    );

    let mut future = plan.clone();
    future.schema_version = 5;
    assert!(matches!(
        store.save_plan(&future),
        Err(StoreError::Invalid { .. })
    ));
    let text = String::from_utf8(read(&path))
        .unwrap()
        .replace("\"schema_version\": 1", "\"schema_version\": 5");
    std::fs::write(&path, &text).unwrap();
    let err = store.load_plan("storm-check").unwrap_err();
    assert!(
        matches!(
            &err,
            StoreError::UnsupportedSchema {
                found: 5,
                supported: 1,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(read(&path), text.as_bytes());

    std::fs::write(&path, b"{").unwrap();
    assert!(matches!(
        store.load_plan("storm-check"),
        Err(StoreError::Corrupt { .. })
    ));
    assert!(matches!(
        store.load_plan("missing"),
        Err(StoreError::NotFound { .. })
    ));
}

#[test]
fn an_interrupted_plan_save_keeps_the_previous_plan() {
    let (_dir, store) = sandbox();
    let plan = run_plan(&sim_world(&[]), &mut ProfileRegistry::new());
    store.save_plan(&plan).unwrap();
    let mut edited = plan.clone();
    edited.title = "Never saved".into();
    let faulty = store.with_faults(FaultInjector::at(Fault::SaveAfterTemp));
    assert!(matches!(
        faulty.save_plan(&edited),
        Err(StoreError::Interrupted { .. })
    ));
    assert_eq!(store.load_plan("storm-check").unwrap(), plan);
}
