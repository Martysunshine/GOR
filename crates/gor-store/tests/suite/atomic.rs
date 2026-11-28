//! The atomic write primitive, and the Brief 02 "Save failure" acceptance row.

use crate::common::*;
use gor_store::{Fault, FaultInjector, Store, StoreError, atomic_write};

fn accept(_: &[u8]) -> Result<(), String> {
    Ok(())
}

#[test]
fn atomic_write_creates_parents_and_replaces_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a").join("b").join("file.txt");
    atomic_write(&path, b"one", accept, &FaultInjector::none()).unwrap();
    assert_eq!(read(&path), b"one");
    atomic_write(&path, b"two", accept, &FaultInjector::none()).unwrap();
    assert_eq!(read(&path), b"two");
    assert!(
        temps_in(dir.path()).is_empty(),
        "no temp file is left after success"
    );
}

#[test]
fn validation_runs_on_the_bytes_re_read_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    let seen = std::cell::RefCell::new(Vec::new());
    atomic_write(
        &path,
        b"payload",
        |on_disk| {
            seen.borrow_mut().push(on_disk.to_vec());
            Ok(())
        },
        &FaultInjector::none(),
    )
    .unwrap();
    assert_eq!(seen.into_inner(), vec![b"payload".to_vec()]);
}

#[test]
fn a_failed_validation_never_leaves_a_half_written_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    atomic_write(&path, b"committed", accept, &FaultInjector::none()).unwrap();
    let before = sha(&path);

    let err = atomic_write(
        &path,
        b"half-writ",
        |_| Err("this is not a valid file".into()),
        &FaultInjector::none(),
    )
    .unwrap_err();
    assert!(
        matches!(&err, StoreError::Invalid { detail, .. } if detail.contains("not a valid file")),
        "{err:?}"
    );
    assert_eq!(sha(&path), before, "the target is byte-identical");
    assert_eq!(read(&path), b"committed");
    assert!(temps_in(dir.path()).is_empty(), "the temp file was removed");

    // The same for a target that did not exist: nothing appears.
    let fresh = dir.path().join("fresh.txt");
    assert!(atomic_write(&fresh, b"x", |_| Err("no".into()), &FaultInjector::none()).is_err());
    assert!(!fresh.exists());
    assert!(temps_in(dir.path()).is_empty());
}

#[test]
fn the_fault_hook_stops_after_the_temp_file_and_after_validation() {
    for (fault, stage) in [
        (Fault::SaveAfterTemp, "save_after_temp"),
        (Fault::SaveAfterValidate, "save_after_validate"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        atomic_write(&path, b"committed", accept, &FaultInjector::none()).unwrap();
        let before = sha(&path);

        let err = atomic_write(&path, b"new bytes", accept, &FaultInjector::at(fault)).unwrap_err();
        assert!(
            matches!(&err, StoreError::Interrupted { stage: s, .. } if *s == stage),
            "{err:?}"
        );
        assert_eq!(sha(&path), before, "{stage}: the target is untouched");
        let temps = temps_in(dir.path());
        assert_eq!(
            temps.len(),
            1,
            "{stage}: the temp file stays behind, as after a crash: {temps:?}"
        );
        assert_eq!(read(&dir.path().join(&temps[0])), b"new bytes");
    }
}

#[test]
fn save_after_validate_does_not_run_when_validation_fails_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    let err = atomic_write(
        &path,
        b"x",
        |_| Err("bad".into()),
        &FaultInjector::at(Fault::SaveAfterValidate),
    )
    .unwrap_err();
    assert!(matches!(err, StoreError::Invalid { .. }), "{err:?}");
    assert!(temps_in(dir.path()).is_empty());
}

#[test]
fn fault_text_from_the_environment_is_interpreted_strictly() {
    assert_eq!(
        FaultInjector::parse(Some("save_after_temp"))
            .unwrap()
            .fault(),
        Some(Fault::SaveAfterTemp)
    );
    assert!(matches!(
        FaultInjector::parse(Some("save_after_everything")),
        Err(StoreError::BadFault { .. })
    ));
}

/// Brief 02, "Save failure": interrupt saving after the temporary write; on
/// restart the last committed revision still opens and the baseline hash is unchanged.
fn save_failure(fault: Fault) {
    let (_dir, store) = sandbox();
    let root = store.root().to_path_buf();
    let baseline = ridge_world();
    let baseline_hash_before = baseline.state_hash();
    let installed_base_hash = base_hash();

    let a = revision("rev-a", None, "A", vec![close("c-1", "seg-001")]);
    store.save_revision(EXERCISE, &a).unwrap();
    let a_path = root.join("revisions").join(EXERCISE).join("rev-a.json");
    let head_path = root.join("revisions").join(EXERCISE).join("HEAD");
    let a_bytes = read(&a_path);
    let head_bytes = read(&head_path);

    // Start saving B and be interrupted.
    let b = revision(
        "rev-b",
        Some("rev-a"),
        "B",
        vec![close("c-1", "seg-001"), close("c-2", "seg-002")],
    );
    let interrupted = store.with_faults(FaultInjector::at(fault));
    let err = interrupted.save_revision(EXERCISE, &b).unwrap_err();
    assert!(matches!(err, StoreError::Interrupted { .. }), "{err:?}");
    assert_eq!(
        temps_in(&root).len(),
        1,
        "the interrupted save left its temp file"
    );
    assert!(
        !root
            .join("revisions")
            .join(EXERCISE)
            .join("rev-b.json")
            .exists()
    );

    // "Restart": drop every handle and open the directory again.
    drop(store);
    drop(interrupted);
    let reopened = Store::open_with(&root, FaultInjector::none()).unwrap();

    let report = reopened.recovery();
    assert_eq!(report.removed_temps.len(), 1, "{report:?}");
    assert!(
        report.removed_temps[0].starts_with(&format!("revisions/{EXERCISE}/.rev-b.json.tmp-")),
        "{report:?}"
    );
    assert!(
        report.quarantined.is_empty()
            && report.torn_drafts.is_empty()
            && report.could_not_remove.is_empty()
    );
    assert!(temps_in(&root).is_empty(), "recovery cleaned the temp file");

    assert_eq!(read(&a_path), a_bytes, "A is byte-identical");
    assert_eq!(read(&head_path), head_bytes, "HEAD still names A");
    assert_eq!(reopened.head(EXERCISE).unwrap(), Some(rid("rev-a")));
    let opened = reopened.open_revision(EXERCISE, "rev-a").unwrap();
    assert_eq!(opened.revision, a);
    assert!(
        matches!(
            reopened.open_revision(EXERCISE, "rev-b"),
            Err(StoreError::NotFound { .. })
        ),
        "B is absent"
    );
    let listed = reopened.list_revisions(EXERCISE).unwrap();
    assert_eq!(listed.revisions.len(), 1);
    assert!(listed.unreadable.is_empty());

    // The installed baseline is not a file the store owns, and it did not change.
    assert_eq!(opened.revision.base_hash, installed_base_hash);
    assert_eq!(baseline.exercise.base_hash, installed_base_hash);
    assert_eq!(baseline.state_hash(), baseline_hash_before);
    // A can still be replayed on the baseline.
    opened.revision.replay(&baseline).unwrap();

    // And B can now be saved normally.
    let saved = reopened.save_revision(EXERCISE, &b).unwrap();
    assert!(saved.head_moved);
}

#[test]
fn save_failure_after_the_temp_write_keeps_the_last_committed_revision() {
    save_failure(Fault::SaveAfterTemp);
}

#[test]
fn save_failure_after_validation_keeps_the_last_committed_revision() {
    save_failure(Fault::SaveAfterValidate);
}

#[test]
fn a_failed_first_save_leaves_the_exercise_without_a_revision() {
    let (_dir, store) = sandbox();
    let faulty = store.with_faults(FaultInjector::at(Fault::SaveAfterTemp));
    let a = revision("rev-a", None, "A", vec![]);
    assert!(matches!(
        faulty.save_revision(EXERCISE, &a),
        Err(StoreError::Interrupted { .. })
    ));
    let reopened = Store::open_with(store.root(), FaultInjector::none()).unwrap();
    assert_eq!(reopened.head(EXERCISE).unwrap(), None);
    assert!(
        reopened
            .list_revisions(EXERCISE)
            .unwrap()
            .revisions
            .is_empty()
    );
    assert!(temps_in(reopened.root()).is_empty());
}

#[test]
fn recovery_removes_only_temp_files_and_never_committed_data() {
    let (_dir, store) = sandbox();
    let root = store.root().to_path_buf();
    let a = revision("rev-a", None, "A", vec![close("c-1", "seg-001")]);
    store.save_revision(EXERCISE, &a).unwrap();
    store.install_builtin_profiles().unwrap();
    store
        .save_plan(&run_plan(
            &sim_world(&[]),
            &mut gor_profiles::ProfileRegistry::new(),
        ))
        .unwrap();
    store.save_run("run-1", &run_record()).unwrap();

    // Files that look like another process's interrupted writes, and files that merely look odd.
    let rev_dir = root.join("revisions").join(EXERCISE);
    std::fs::write(rev_dir.join(".rev-z.json.tmp-1-7"), b"partial").unwrap();
    std::fs::create_dir_all(root.join("runs").join(".run-9.tmp-1-8")).unwrap();
    std::fs::write(
        root.join("runs")
            .join(".run-9.tmp-1-8")
            .join("manifest.json"),
        b"partial",
    )
    .unwrap();
    std::fs::write(rev_dir.join(".keep"), b"mine").unwrap();
    std::fs::write(rev_dir.join("notes.tmp"), b"mine").unwrap();
    let committed_before: Vec<String> = tree(&root)
        .into_iter()
        .filter(|p| !p.contains(".tmp-"))
        .collect();
    let shas_before: Vec<String> = committed_before
        .iter()
        .filter(|p| !p.ends_with('/'))
        .map(|p| sha(&root.join(p)))
        .collect();

    let reopened = Store::open_with(&root, FaultInjector::none()).unwrap();
    let mut removed = reopened.recovery().removed_temps.clone();
    removed.sort();
    assert_eq!(
        removed,
        [
            format!("revisions/{EXERCISE}/.rev-z.json.tmp-1-7"),
            "runs/.run-9.tmp-1-8".to_string()
        ]
    );

    let committed_after = tree(&root);
    assert_eq!(
        committed_after, committed_before,
        "everything else is exactly as it was"
    );
    let shas_after: Vec<String> = committed_after
        .iter()
        .filter(|p| !p.ends_with('/'))
        .map(|p| sha(&root.join(p)))
        .collect();
    assert_eq!(shas_after, shas_before);

    // A second open has nothing left to do.
    assert!(
        Store::open_with(&root, FaultInjector::none())
            .unwrap()
            .recovery()
            .is_clean()
    );
}

#[test]
fn a_directory_that_is_not_a_store_of_this_format_is_refused_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("profile");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("store.json"), br#"{"store_format":2}"#).unwrap();
    let err = Store::open_with(&root, FaultInjector::none()).unwrap_err();
    assert!(
        matches!(&err, StoreError::UnsupportedSchema { found: 2, supported: 1, path } if path.ends_with("store.json")),
        "{err:?}"
    );
    assert_eq!(read(&root.join("store.json")), br#"{"store_format":2}"#);

    std::fs::write(root.join("store.json"), b"not json").unwrap();
    assert!(matches!(
        Store::open_with(&root, FaultInjector::none()),
        Err(StoreError::Corrupt { .. })
    ));
    assert_eq!(read(&root.join("store.json")), b"not json");
}

#[test]
fn a_new_profile_directory_gets_its_marker() {
    let (_dir, store) = sandbox();
    assert_eq!(
        read(&store.root().join("store.json")),
        b"{\"store_format\":1}\n"
    );
    assert!(store.recovery().is_clean());
}
