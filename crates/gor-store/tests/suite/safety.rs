//! Path safety: an ID that is not a valid identifier is refused before any path is built.

use crate::common::*;
use gor_profiles::ProfileDraft;
use gor_store::{DraftJournal, Store, StoreError};

const BAD_IDS: [&str; 12] = [
    "../x", "..", ".", "con", "nul.txt", "com1", "A B", "a/b", "a\\b", "C:evil", "", "UPPER",
];

#[track_caller]
fn rejected<T: std::fmt::Debug>(result: Result<T, StoreError>, field: &str) {
    match result {
        Err(StoreError::InvalidId { field: f, .. }) => assert_eq!(f, field),
        other => panic!("expected InvalidId for {field}, got {other:?}"),
    }
}

#[test]
fn bad_ids_are_rejected_naming_the_field_and_nothing_is_created_outside_the_profile() {
    let sandbox_dir = tempfile::tempdir().unwrap();
    let root = sandbox_dir.path().join("profile");
    let store = Store::open(&root).unwrap();
    let before_parent = tree(sandbox_dir.path());
    let before_profile = tree(&root);
    let a = revision("rev-a", None, "A", vec![]);
    let record = run_record();

    for bad in BAD_IDS {
        rejected(store.save_revision(bad, &a), "exercise id");
        rejected(store.head(bad), "exercise id");
        rejected(store.list_revisions(bad), "exercise id");
        rejected(store.open_revision(bad, "rev-a"), "exercise id");
        rejected(store.open_revision(EXERCISE, bad), "revision id");
        rejected(
            store.save_as_branch(EXERCISE, &a, bad, "x"),
            "new revision id",
        );
        rejected(store.upgrade_in_place(EXERCISE, bad), "revision id");

        rejected(
            DraftJournal::create(&store, bad, None, "h", None),
            "exercise id",
        );
        rejected(
            DraftJournal::create(&store, EXERCISE, None, "h", Some(bad)),
            "draft id",
        );
        rejected(store.recover_draft(EXERCISE, bad), "draft id");
        rejected(store.discard_draft(bad, "draft-1"), "exercise id");
        rejected(store.list_drafts(bad), "exercise id");

        rejected(store.load_profile(bad, 1), "profile id");
        rejected(store.latest_profile(bad), "profile id");
        rejected(store.list_profile_versions(bad), "profile id");
        rejected(
            store.save_profile_draft(bad, "d", &ProfileDraft::new_unknown("p", "P")),
            "profile id",
        );
        rejected(
            store.save_profile_draft("p", bad, &ProfileDraft::new_unknown("p", "P")),
            "profile draft name",
        );
        rejected(store.load_profile_draft("p", bad), "profile draft name");

        rejected(store.load_plan(bad), "plan id");
        rejected(store.save_run(bad, &record), "run id");
        rejected(store.open_run(bad), "run id");
        rejected(store.delete_run(bad), "run id");
    }

    assert_eq!(
        tree(&root),
        before_profile,
        "nothing was created inside the profile either"
    );
    assert_eq!(
        tree(sandbox_dir.path()),
        before_parent,
        "nothing was created beside the profile directory"
    );
}

#[test]
fn error_text_names_the_field_and_the_offending_value() {
    let (_dir, store) = sandbox();
    let err = store.open_revision("../x", "rev-a").unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("exercise id") && text.contains("../x"),
        "{text}"
    );
    let err = store.save_run("con", &run_record()).unwrap_err();
    assert!(
        err.to_string().contains("run id") && err.to_string().contains("reserved device name"),
        "{err}"
    );
}

#[test]
fn ids_found_on_disk_that_are_not_valid_are_reported_not_followed() {
    let (_dir, store) = sandbox();
    let runs = store.root().join("runs");
    std::fs::create_dir_all(runs.join("Bad Name")).unwrap();
    std::fs::create_dir_all(store.root().join("profiles").join("Odd Dir")).unwrap();
    let list = store.list_runs().unwrap();
    assert!(list.runs.is_empty());
    assert_eq!(list.unreadable.len(), 1);
    assert!(list.unreadable[0].error.contains("not a valid run id"));
    assert!(store.list_profile_ids().unwrap().is_empty());
}
