//! The draft journal: one fsynced line per command, torn-tail tolerant.

use crate::common::*;
use gor_core::geom::PointMm;
use gor_scenario::EditCommand;
use gor_store::{DraftJournal, FaultInjector, Store, StoreError};
use std::path::PathBuf;

fn commands(n: usize) -> Vec<EditCommand> {
    (1..=n)
        .map(|k| match k % 3 {
            0 => debris(
                &format!("c-{k:03}"),
                &format!("debris-{k}"),
                PointMm::from_m(100 + k as i64, 70),
            ),
            1 => close(&format!("c-{k:03}"), &format!("seg-{:03}", k % 43)),
            _ => reopen(&format!("c-{k:03}"), &format!("seg-{:03}", k % 43)),
        })
        .collect()
}

fn journal_path(store: &Store, draft: &str) -> PathBuf {
    store
        .root()
        .join("drafts")
        .join(EXERCISE)
        .join(draft)
        .join("journal.jsonl")
}

fn new_draft(store: &Store, id: &str) -> DraftJournal {
    DraftJournal::create(store, EXERCISE, Some(rid("rev-a")), &base_hash(), Some(id)).unwrap()
}

#[test]
fn appended_commands_are_on_disk_before_append_returns_and_recover_identically() {
    let (_dir, store) = sandbox();
    let root = store.root().to_path_buf();
    let mut journal = new_draft(&store, "draft-x");
    let all = commands(7);
    for (n, c) in all.iter().enumerate() {
        journal.append(c).unwrap();
        // Read through a separate file handle with no help from the journal object.
        let on_disk = String::from_utf8(read(&journal_path(&store, "draft-x"))).unwrap();
        assert_eq!(
            on_disk.lines().count(),
            n + 1,
            "line {} is already on disk",
            n + 1
        );
        assert!(on_disk.ends_with('\n'));
    }
    assert_eq!(journal.len(), 7);

    // Drop everything and recover from a brand new handle.
    drop(journal);
    drop(store);
    let store = Store::open_with(&root, FaultInjector::none()).unwrap();
    let recovered = store.recover_draft(EXERCISE, "draft-x").unwrap();
    assert_eq!(recovered.commands, all);
    assert!(!recovered.torn_tail);
    assert_eq!(recovered.parent, Some(rid("rev-a")));
    assert_eq!(recovered.base_hash, base_hash());
    assert_eq!(recovered.exercise_id.as_str(), EXERCISE);
    assert!(store.recovery().is_clean());
}

#[test]
fn a_journal_cut_in_the_middle_of_a_line_loses_only_that_line() {
    let (_dir, store) = sandbox();
    let mut journal = new_draft(&store, "draft-x");
    let all = commands(5);
    for c in &all {
        journal.append(c).unwrap();
    }
    drop(journal);
    let path = journal_path(&store, "draft-x");
    let bytes = read(&path);
    // Chop the last line in half (a crash in the middle of the write).
    let last_start = bytes[..bytes.len() - 1]
        .iter()
        .rposition(|b| *b == b'\n')
        .unwrap()
        + 1;
    let cut = last_start + (bytes.len() - last_start) / 2;
    std::fs::write(&path, &bytes[..cut]).unwrap();
    let torn_sha = sha(&path);

    let recovered = store.recover_draft(EXERCISE, "draft-x").unwrap();
    assert_eq!(recovered.commands, all[..4], "N-1 commands");
    assert!(recovered.torn_tail);
    assert_eq!(
        sha(&path),
        torn_sha,
        "recovering reads only; the file is as it was"
    );

    // The listing and the next open report it.
    let listed = store.list_drafts(EXERCISE).unwrap();
    assert_eq!((listed[0].command_count, listed[0].torn_tail), (4, true));
    let reopened = Store::open_with(store.root(), FaultInjector::none()).unwrap();
    assert_eq!(
        reopened.recovery().torn_drafts,
        [format!("{EXERCISE}/draft-x")]
    );

    // Reopening the draft to keep editing repairs the file atomically, then appends work.
    let (mut journal, back) = DraftJournal::open(&store, EXERCISE, "draft-x").unwrap();
    assert_eq!(back.commands, all[..4]);
    assert!(back.torn_tail);
    assert_eq!(journal.len(), 4);
    journal.append(&all[4]).unwrap();
    let repaired = store.recover_draft(EXERCISE, "draft-x").unwrap();
    assert_eq!(repaired.commands, all);
    assert!(!repaired.torn_tail);
    assert!(temps_in(store.root()).is_empty());
}

#[test]
fn every_possible_cut_of_the_last_line_recovers_cleanly() {
    let (_dir, store) = sandbox();
    let mut journal = new_draft(&store, "draft-x");
    let all = commands(3);
    for c in &all {
        journal.append(c).unwrap();
    }
    let path = journal_path(&store, "draft-x");
    let bytes = read(&path);
    let last_start = bytes[..bytes.len() - 1]
        .iter()
        .rposition(|b| *b == b'\n')
        .unwrap()
        + 1;
    for cut in last_start..bytes.len() {
        std::fs::write(&path, &bytes[..cut]).unwrap();
        let r = store.recover_draft(EXERCISE, "draft-x").unwrap();
        if cut == bytes.len() - 1 {
            // Only the newline is missing: the command itself is whole and is kept.
            assert_eq!(r.commands, all, "cut at {cut}");
            assert!(!r.torn_tail);
        } else {
            assert_eq!(r.commands, all[..2], "cut at {cut}");
            assert_eq!(r.torn_tail, cut > last_start, "cut at {cut}");
        }
    }
    // A whole-command file without its newline is completed when reopened.
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    let (mut journal, back) = DraftJournal::open(&store, EXERCISE, "draft-x").unwrap();
    assert_eq!(back.commands, all);
    journal.append(&close("c-900", "seg-009")).unwrap();
    assert_eq!(
        store
            .recover_draft(EXERCISE, "draft-x")
            .unwrap()
            .commands
            .len(),
        4
    );
}

#[test]
fn damage_before_the_last_line_is_corruption_not_a_torn_tail() {
    let (_dir, store) = sandbox();
    let mut journal = new_draft(&store, "draft-x");
    for c in commands(3) {
        journal.append(&c).unwrap();
    }
    let path = journal_path(&store, "draft-x");
    let text = String::from_utf8(read(&path)).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines[1] = "{\"type\":\"close_seg";
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let before = sha(&path);
    let err = store.recover_draft(EXERCISE, "draft-x").unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { detail, .. } if detail.contains("line 2")),
        "{err:?}"
    );
    assert_eq!(sha(&path), before);
    let listed = store.list_drafts(EXERCISE).unwrap();
    assert!(listed[0].problem.as_ref().unwrap().contains("line 2"));
}

#[test]
fn undo_persists_through_remove_last_and_truncate_to() {
    let (_dir, store) = sandbox();
    let mut journal = new_draft(&store, "draft-x");
    let all = commands(6);
    for c in &all {
        journal.append(c).unwrap();
    }
    assert_eq!(journal.remove_last().unwrap().as_ref(), Some(&all[5]));
    assert_eq!(journal.len(), 5);
    assert_eq!(
        store.recover_draft(EXERCISE, "draft-x").unwrap().commands,
        all[..5]
    );

    journal.truncate_to(2).unwrap();
    assert_eq!(
        store.recover_draft(EXERCISE, "draft-x").unwrap().commands,
        all[..2]
    );
    journal.truncate_to(10).unwrap();
    assert_eq!(journal.len(), 2, "truncating beyond the end is a no-op");

    // Redo after undo is just appending again.
    journal.append(&all[2]).unwrap();
    assert_eq!(
        store.recover_draft(EXERCISE, "draft-x").unwrap().commands,
        all[..3]
    );

    journal.truncate_to(0).unwrap();
    assert!(journal.is_empty());
    assert_eq!(journal.remove_last().unwrap(), None);
    assert!(
        store
            .recover_draft(EXERCISE, "draft-x")
            .unwrap()
            .commands
            .is_empty()
    );
    assert!(temps_in(store.root()).is_empty());

    // A fresh handle sees the undone state.
    drop(journal);
    let (journal, back) = DraftJournal::open(&store, EXERCISE, "draft-x").unwrap();
    assert!(back.commands.is_empty() && journal.is_empty());
}

#[test]
fn an_interrupted_rewrite_leaves_the_journal_as_it_was() {
    let (_dir, store) = sandbox();
    let mut journal = new_draft(&store, "draft-x");
    let all = commands(4);
    for c in &all {
        journal.append(c).unwrap();
    }
    let faulty = store.with_faults(FaultInjector::at(gor_store::Fault::SaveAfterValidate));
    let (mut faulty_journal, _) = DraftJournal::open(&faulty, EXERCISE, "draft-x").unwrap();
    let err = faulty_journal.remove_last().unwrap_err();
    assert!(matches!(err, StoreError::Interrupted { .. }));
    assert_eq!(
        store.recover_draft(EXERCISE, "draft-x").unwrap().commands,
        all,
        "the undo was not committed"
    );
    let reopened = Store::open_with(store.root(), FaultInjector::none()).unwrap();
    assert_eq!(reopened.recovery().removed_temps.len(), 1);
}

#[test]
fn draft_ids_are_numbered_smallest_unused_or_given() {
    let (_dir, store) = sandbox();
    let make = |id: Option<&str>| DraftJournal::create(&store, EXERCISE, None, &base_hash(), id);
    assert_eq!(make(None).unwrap().draft_id().as_str(), "draft-1");
    assert_eq!(make(None).unwrap().draft_id().as_str(), "draft-2");
    assert_eq!(make(Some("mine")).unwrap().draft_id().as_str(), "mine");
    store.discard_draft(EXERCISE, "draft-1").unwrap();
    assert_eq!(
        make(None).unwrap().draft_id().as_str(),
        "draft-1",
        "smallest unused"
    );
    assert_eq!(make(None).unwrap().draft_id().as_str(), "draft-3");

    let err = make(Some("mine")).unwrap_err();
    assert!(
        matches!(&err, StoreError::IdConflict { kind: "draft", id, .. } if id == "mine"),
        "{err:?}"
    );
    assert!(matches!(
        DraftJournal::create(&store, EXERCISE, None, "", None),
        Err(StoreError::Invalid { .. })
    ));

    let listed = store.list_drafts(EXERCISE).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|d| d.draft_id.as_str())
            .collect::<Vec<_>>(),
        ["draft-1", "draft-2", "draft-3", "mine"]
    );
    assert!(
        listed
            .iter()
            .all(|d| d.problem.is_none() && d.command_count == 0 && d.parent.is_none())
    );
}

#[test]
fn missing_or_misplaced_drafts_are_named() {
    let (_dir, store) = sandbox();
    assert!(matches!(
        store.recover_draft(EXERCISE, "nope"),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        store.discard_draft(EXERCISE, "nope"),
        Err(StoreError::NotFound { .. })
    ));
    assert!(store.list_drafts(EXERCISE).unwrap().is_empty());

    new_draft(&store, "draft-x");
    let dir = store.root().join("drafts").join(EXERCISE);
    std::fs::rename(dir.join("draft-x"), dir.join("draft-y")).unwrap();
    let err = store.recover_draft(EXERCISE, "draft-y").unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { detail, .. } if detail.contains("draft-x")),
        "{err:?}"
    );

    std::fs::write(dir.join("draft-y").join("meta.json"), r#"{"schema":4,"draft_id":"draft-y","exercise_id":"ridge-road","parent":null,"base_hash":"h"}"#).unwrap();
    assert!(matches!(
        store.recover_draft(EXERCISE, "draft-y"),
        Err(StoreError::UnsupportedSchema { found: 4, .. })
    ));
}
