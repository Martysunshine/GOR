//! Revisions: HEAD, idempotence, ID clashes, conflicts and branches (Brief 02 "Reproducible branch").

use crate::common::*;
use gor_store::{DraftJournal, StoreError};

fn rev_dir(store: &gor_store::Store) -> std::path::PathBuf {
    store.root().join("revisions").join(EXERCISE)
}

#[test]
fn the_first_revision_becomes_head_and_a_child_follows() {
    let (_dir, store) = sandbox();
    assert_eq!(store.head(EXERCISE).unwrap(), None);

    let a = revision("rev-a", None, "A", vec![close("c-1", "seg-001")]);
    let saved = store.save_revision(EXERCISE, &a).unwrap();
    assert!(saved.head_moved && !saved.already_stored && saved.conflict.is_none());
    assert_eq!(saved.head, Some(rid("rev-a")));
    assert_eq!(read(&rev_dir(&store).join("HEAD")), b"rev-a\n");
    assert!(saved.path.ends_with("rev-a.json"));

    let b = revision(
        "rev-b",
        Some("rev-a"),
        "B",
        vec![close("c-1", "seg-001"), close("c-2", "seg-002")],
    );
    let saved = store.save_revision(EXERCISE, &b).unwrap();
    assert!(saved.head_moved);
    assert_eq!(store.head(EXERCISE).unwrap(), Some(rid("rev-b")));

    // The file is the pretty JSON of the revision, and opens to the same record.
    let mut expected = b.to_json_pretty();
    expected.push('\n');
    assert_eq!(
        read(&rev_dir(&store).join("rev-b.json")),
        expected.as_bytes()
    );
    assert_eq!(store.open_revision(EXERCISE, "rev-b").unwrap().revision, b);
    assert!(
        store
            .open_revision(EXERCISE, "rev-b")
            .unwrap()
            .notices
            .is_empty()
    );
}

#[test]
fn saving_the_identical_revision_twice_is_idempotent() {
    let (_dir, store) = sandbox();
    let a = revision("rev-a", None, "A", vec![close("c-1", "seg-001")]);
    store.save_revision(EXERCISE, &a).unwrap();
    let before = sha(&rev_dir(&store).join("rev-a.json"));

    let again = store.save_revision(EXERCISE, &a).unwrap();
    assert!(again.already_stored && !again.head_moved && again.conflict.is_none());
    assert_eq!(again.head, Some(rid("rev-a")));
    assert_eq!(sha(&rev_dir(&store).join("rev-a.json")), before);
    assert_eq!(store.list_revisions(EXERCISE).unwrap().revisions.len(), 1);
}

#[test]
fn a_different_revision_with_an_existing_id_is_refused_and_nothing_is_overwritten() {
    let (_dir, store) = sandbox();
    let a = revision("rev-a", None, "A", vec![close("c-1", "seg-001")]);
    store.save_revision(EXERCISE, &a).unwrap();
    let before = sha(&rev_dir(&store).join("rev-a.json"));

    for different in [
        revision(
            "rev-a",
            None,
            "A (relabelled)",
            vec![close("c-1", "seg-001")],
        ),
        revision("rev-a", None, "A", vec![close("c-1", "seg-002")]),
        revision("rev-a", Some("older"), "A", vec![close("c-1", "seg-001")]),
    ] {
        let err = store.save_revision(EXERCISE, &different).unwrap_err();
        assert!(
            matches!(&err, StoreError::IdConflict { kind: "revision", id, .. } if id == "rev-a"),
            "{err:?}"
        );
        assert!(err.to_string().contains("nothing was overwritten"));
    }
    assert_eq!(sha(&rev_dir(&store).join("rev-a.json")), before);
    assert_eq!(store.head(EXERCISE).unwrap(), Some(rid("rev-a")));
}

#[test]
fn head_moves_only_when_the_parent_is_the_head() {
    let (_dir, store) = sandbox();
    store
        .save_revision(EXERCISE, &revision("rev-a", None, "A", vec![]))
        .unwrap();
    store
        .save_revision(
            EXERCISE,
            &revision("rev-b", Some("rev-a"), "B", vec![close("c-1", "seg-001")]),
        )
        .unwrap();
    assert_eq!(store.head(EXERCISE).unwrap(), Some(rid("rev-b")));

    // A sibling of B (parent A, but the head is B): stored, head untouched, conflict says why.
    let sibling = revision("rev-c", Some("rev-a"), "C", vec![close("c-2", "seg-002")]);
    let saved = store.save_revision(EXERCISE, &sibling).unwrap();
    assert!(!saved.head_moved);
    let conflict = saved.conflict.expect("a conflict is reported");
    assert_eq!(conflict.expected_head, Some(rid("rev-b")));
    assert_eq!(conflict.found_parent, Some(rid("rev-a")));
    assert_eq!(store.head(EXERCISE).unwrap(), Some(rid("rev-b")));
    assert!(
        rev_dir(&store).join("rev-c.json").is_file(),
        "the conflicting revision is still stored"
    );

    // A root revision when a head exists is a conflict too; a parentless first save on a new exercise is not.
    let root_again = revision("rev-d", None, "D", vec![]);
    let saved = store.save_revision(EXERCISE, &root_again).unwrap();
    assert_eq!(saved.conflict.unwrap().found_parent, None);
    let other = store.save_revision("other-exercise", &root_again).unwrap();
    assert!(other.head_moved && other.conflict.is_none());
}

/// Two drafts from the same parent: the first saved moves HEAD, the second
/// reports a conflict, both drafts stay recoverable, the second is saved as a
/// branch, and both open and replay afterwards.
#[test]
fn two_drafts_from_one_parent_conflict_and_the_second_becomes_a_branch() {
    let (_dir, store) = sandbox();
    let world = ridge_world();
    let a = revision("rev-a", None, "A", vec![close("c-1", "seg-001")]);
    store.save_revision(EXERCISE, &a).unwrap();

    // Each draft journals its edits on top of A (full list from the baseline, decision D-25).
    let mut first = DraftJournal::create(
        &store,
        EXERCISE,
        Some(rid("rev-a")),
        &a.base_hash,
        Some("draft-one"),
    )
    .unwrap();
    let mut second = DraftJournal::create(
        &store,
        EXERCISE,
        Some(rid("rev-a")),
        &a.base_hash,
        Some("draft-two"),
    )
    .unwrap();
    for c in &a.commands {
        first.append(c).unwrap();
        second.append(c).unwrap();
    }
    first.append(&close("c-2", "seg-002")).unwrap();
    second.append(&close("c-3", "seg-003")).unwrap();
    second
        .append(&debris(
            "c-4",
            "debris-9",
            gor_core::geom::PointMm::from_m(110, 72),
        ))
        .unwrap();

    let from_draft = |id: &str, label: &str, draft: &gor_store::RecoveredDraft| {
        revision(
            id,
            draft.parent.as_ref().map(|p| p.as_str()),
            label,
            draft.commands.clone(),
        )
    };
    let b1 = from_draft("rev-b1", "First", &first.recover().unwrap());
    let b2 = from_draft("rev-b2", "Second", &second.recover().unwrap());

    let saved1 = store.save_revision(EXERCISE, &b1).unwrap();
    assert!(saved1.head_moved && saved1.conflict.is_none());
    let saved2 = store.save_revision(EXERCISE, &b2).unwrap();
    assert!(!saved2.head_moved);
    let conflict = saved2.conflict.expect("the second save conflicts");
    assert_eq!(
        (conflict.expected_head, conflict.found_parent),
        (Some(rid("rev-b1")), Some(rid("rev-a")))
    );
    assert_eq!(store.head(EXERCISE).unwrap(), Some(rid("rev-b1")));

    // Both drafts are still on disk and still recover in full.
    let drafts = store.list_drafts(EXERCISE).unwrap();
    assert_eq!(
        drafts
            .iter()
            .map(|d| (d.draft_id.as_str(), d.command_count))
            .collect::<Vec<_>>(),
        [("draft-one", 2), ("draft-two", 3)]
    );
    assert_eq!(
        store.recover_draft(EXERCISE, "draft-two").unwrap().commands,
        b2.commands
    );

    // Offer "Save as branch": a copy under a new ID, same parent, HEAD untouched.
    let branch_id = store
        .save_as_branch(EXERCISE, &b2, "rev-b2-branch", "Second (branch)")
        .unwrap();
    assert_eq!(branch_id, rid("rev-b2-branch"));
    assert_eq!(store.head(EXERCISE).unwrap(), Some(rid("rev-b1")));

    // Both open correctly and replay on the baseline.
    let opened1 = store.open_revision(EXERCISE, "rev-b1").unwrap().revision;
    let opened_branch = store
        .open_revision(EXERCISE, "rev-b2-branch")
        .unwrap()
        .revision;
    assert_eq!(opened1, b1);
    assert_eq!(
        opened_branch.parent,
        Some(rid("rev-a")),
        "a branch keeps its parent"
    );
    assert_eq!(opened_branch.label, "Second (branch)");
    assert_eq!(opened_branch.commands, b2.commands);
    let w1 = opened1.replay(&world).unwrap();
    let w2 = opened_branch.replay(&world).unwrap();
    assert!(w1.is_segment_closed(&sid("seg-002")) && !w1.is_segment_closed(&sid("seg-003")));
    assert!(w2.is_segment_closed(&sid("seg-003")) && !w2.is_segment_closed(&sid("seg-002")));
    assert_ne!(w1.state_hash(), w2.state_hash());

    // The listing shows the whole tree with exactly one head.
    let list = store.list_revisions(EXERCISE).unwrap();
    let rows: Vec<_> = list
        .revisions
        .iter()
        .map(|r| {
            (
                r.revision_id.as_str(),
                r.parent.as_ref().map(|p| p.as_str()),
                r.command_count,
                r.is_head,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("rev-a", None, 1, false),
            ("rev-b1", Some("rev-a"), 2, true),
            ("rev-b2", Some("rev-a"), 3, false),
            ("rev-b2-branch", Some("rev-a"), 3, false),
        ]
    );

    // The drafts are discarded only when asked.
    first.discard().unwrap();
    second.discard().unwrap();
    assert!(store.list_drafts(EXERCISE).unwrap().is_empty());
}

#[test]
fn a_branch_is_idempotent_and_never_overwrites() {
    let (_dir, store) = sandbox();
    let a = revision("rev-a", None, "A", vec![close("c-1", "seg-001")]);
    store.save_revision(EXERCISE, &a).unwrap();
    let id = store
        .save_as_branch(EXERCISE, &a, "rev-a-branch", "Branch")
        .unwrap();
    assert_eq!(
        store
            .save_as_branch(EXERCISE, &a, "rev-a-branch", "Branch")
            .unwrap(),
        id
    );
    // Same ID, different label: that would be a different revision.
    assert!(matches!(
        store.save_as_branch(EXERCISE, &a, "rev-a-branch", "Another label"),
        Err(StoreError::IdConflict { .. })
    ));
    // Reusing the original's ID is refused (the copy differs by label).
    assert!(matches!(
        store.save_as_branch(EXERCISE, &a, "rev-a", "A, again"),
        Err(StoreError::IdConflict { .. })
    ));
    assert!(matches!(
        store.save_as_branch(EXERCISE, &a, "Bad Id", "x"),
        Err(StoreError::InvalidId {
            field: "new revision id",
            ..
        })
    ));
    assert_eq!(store.head(EXERCISE).unwrap(), Some(rid("rev-a")));
}

#[test]
fn a_structurally_invalid_revision_is_not_written() {
    let (_dir, store) = sandbox();
    let duplicate = revision(
        "rev-x",
        None,
        "X",
        vec![close("c-1", "seg-001"), close("c-1", "seg-002")],
    );
    let err = store.save_revision(EXERCISE, &duplicate).unwrap_err();
    assert!(
        matches!(&err, StoreError::Invalid { .. }) && err.to_string().contains("c-1"),
        "{err:?}"
    );

    let mut no_base = revision("rev-y", None, "Y", vec![]);
    no_base.base_hash.clear();
    assert!(matches!(
        store.save_revision(EXERCISE, &no_base),
        Err(StoreError::MissingBase { .. })
    ));

    let mut future = revision("rev-z", None, "Z", vec![]);
    future.schema_version = 9;
    assert!(matches!(
        store.save_revision(EXERCISE, &future),
        Err(StoreError::UnsupportedSchema { found: 9, .. })
    ));
    assert!(
        !rev_dir(&store).exists() || store.list_revisions(EXERCISE).unwrap().revisions.is_empty()
    );
}

#[test]
fn a_revision_file_that_holds_another_revision_is_corrupt() {
    let (_dir, store) = sandbox();
    store
        .save_revision(EXERCISE, &revision("rev-a", None, "A", vec![]))
        .unwrap();
    std::fs::copy(
        rev_dir(&store).join("rev-a.json"),
        rev_dir(&store).join("rev-copy.json"),
    )
    .unwrap();
    let err = store.open_revision(EXERCISE, "rev-copy").unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { detail, .. } if detail.contains("rev-copy") && detail.contains("rev-a")),
        "{err:?}"
    );
}

#[test]
fn a_head_that_names_a_missing_revision_is_reported() {
    let (_dir, store) = sandbox();
    store
        .save_revision(EXERCISE, &revision("rev-a", None, "A", vec![]))
        .unwrap();
    std::fs::write(rev_dir(&store).join("HEAD"), "rev-gone\n").unwrap();
    let err = store.head(EXERCISE).unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { path, .. } if path.ends_with("HEAD")),
        "{err:?}"
    );
    std::fs::write(rev_dir(&store).join("HEAD"), "Not A Valid Id\n").unwrap();
    assert!(matches!(
        store.head(EXERCISE),
        Err(StoreError::Corrupt { .. })
    ));
    // A damaged HEAD does not stop the revisions from listing or opening.
    assert_eq!(store.list_revisions(EXERCISE).unwrap().revisions.len(), 1);
    assert!(store.open_revision(EXERCISE, "rev-a").is_ok());
}

#[test]
fn listing_reports_unreadable_files_and_hides_nothing_else() {
    let (_dir, store) = sandbox();
    store
        .save_revision(EXERCISE, &revision("rev-a", None, "A", vec![]))
        .unwrap();
    std::fs::write(rev_dir(&store).join("rev-bad.json"), b"{ nope").unwrap();
    std::fs::write(rev_dir(&store).join("Not Valid.json"), b"{}").unwrap();
    std::fs::write(rev_dir(&store).join("README.txt"), b"hello").unwrap();
    let list = store.list_revisions(EXERCISE).unwrap();
    assert_eq!(list.revisions.len(), 1);
    assert_eq!(list.unreadable.len(), 2);
    assert!(
        list.unreadable
            .iter()
            .any(|u| u.path.ends_with("rev-bad.json") && u.error.contains("corrupt"))
    );
    assert!(
        list.unreadable
            .iter()
            .any(|u| u.path.ends_with("Not Valid.json"))
    );
    assert_eq!(
        store
            .list_exercises()
            .unwrap()
            .iter()
            .map(|e| e.as_str())
            .collect::<Vec<_>>(),
        [EXERCISE]
    );
}

#[test]
fn quarantine_moves_files_aside_only_on_request_and_never_outside_the_profile() {
    let (_dir, store) = sandbox();
    store
        .save_revision(EXERCISE, &revision("rev-a", None, "A", vec![]))
        .unwrap();
    let path = rev_dir(&store).join("rev-a.json");
    let bytes = read(&path);
    let moved = store.quarantine(&path).unwrap();
    assert!(!path.exists());
    assert_eq!(read(&moved), bytes);
    assert!(moved.starts_with(store.root().join("quarantine")));

    // Same name again lands beside the first, never over it.
    store
        .save_revision("other", &revision("rev-a", None, "A", vec![]))
        .unwrap();
    let again = store
        .quarantine(
            &store
                .root()
                .join("revisions")
                .join("other")
                .join("rev-a.json"),
        )
        .unwrap();
    assert_ne!(again, moved);
    assert!(moved.exists() && again.exists());

    let outside = tempfile::NamedTempFile::new().unwrap();
    assert!(matches!(
        store.quarantine(outside.path()),
        Err(StoreError::Refused { .. })
    ));
    assert!(matches!(
        store.quarantine(&store.root().join("..").join("x")),
        Err(StoreError::Refused { .. })
    ));
    assert!(matches!(
        store.quarantine(store.root()),
        Err(StoreError::Refused { .. })
    ));
    assert!(matches!(
        store.quarantine(&store.root().join("store.json")),
        Err(StoreError::Refused { .. })
    ));
    assert!(matches!(
        store.quarantine(&moved),
        Err(StoreError::Refused { .. })
    ));
    assert!(matches!(
        store.quarantine(&store.root().join("nothing-here")),
        Err(StoreError::NotFound { .. })
    ));
}
