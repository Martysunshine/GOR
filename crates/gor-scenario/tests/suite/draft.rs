//! Draft behaviour: undo, redo, transactions, idempotency, history.

use crate::common::*;
use gor_core::entity::{EntityKind, EntityStatus};
use gor_core::geom::PointMm;
use gor_core::terrain::ChunkIx;
use gor_core::world::World;
use gor_scenario::{Applied, Draft, DraftError, Falloff, Revision, RevisionError};
use std::sync::Arc;

fn fingerprint(w: &World) -> (String, String) {
    (w.state_hash(), w.terrain.terrain_hash())
}

#[test]
fn undo_all_restores_the_base_hashes_and_redo_returns_each_intermediate() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    let mut seen = vec![fingerprint(&base)];
    for cmd in after_storm(&base) {
        draft.apply(cmd).unwrap();
        seen.push(fingerprint(draft.current()));
    }
    // Every step really changed something.
    for pair in seen.windows(2) {
        assert_ne!(pair[0].0, pair[1].0);
    }
    for k in (0..5).rev() {
        assert!(draft.can_undo());
        draft.undo().unwrap();
        assert_eq!(
            fingerprint(draft.current()),
            seen[k],
            "after undoing down to step {k}"
        );
    }
    assert!(!draft.can_undo());
    assert!(draft.undo().is_none());
    assert_eq!(
        draft.current(),
        &*base,
        "undo-all restores the whole world, not only its hashes"
    );
    assert_eq!(
        fingerprint(draft.current()).1,
        base.terrain.terrain_hash(),
        "terrain hash restored"
    );
    assert!(!draft.has_edits());

    for (k, expected) in seen.iter().enumerate().skip(1) {
        assert!(draft.can_redo());
        draft.redo().unwrap();
        assert_eq!(
            &fingerprint(draft.current()),
            expected,
            "after redoing up to step {k}"
        );
    }
    assert!(!draft.can_redo());
    assert!(draft.redo().is_none());
}

#[test]
fn applying_after_an_undo_clears_the_redo_history() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    draft
        .apply(set_status("c-1", "tower-valley-yard", EntityStatus::Fallen))
        .unwrap();
    draft.apply(remove("c-2", "vy-vacant-house")).unwrap();
    draft.undo().unwrap();
    assert!(draft.can_redo());
    assert_eq!(draft.redo_history().len(), 1);
    draft.apply(close("c-3", "seg-041")).unwrap();
    assert!(!draft.can_redo());
    assert!(draft.redo_history().is_empty());
    assert_eq!(draft.history().len(), 2);
    // The undone command's ID is free again.
    assert!(matches!(
        draft.apply(remove("c-2", "vy-vacant-house")).unwrap(),
        Applied::Done(_)
    ));
}

#[test]
fn reapplying_the_same_command_id_is_a_no_op_and_never_duplicates_debris() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base, None);
    let add = debris("c-debris", "debris-1", PointMm::from_m(110, 72));
    assert!(matches!(
        draft.apply(add.clone()).unwrap(),
        Applied::Done(_)
    ));
    let after_first = fingerprint(draft.current());
    assert_eq!(draft.apply(add.clone()).unwrap(), Applied::AlreadyApplied);
    assert_eq!(draft.apply(add.clone()).unwrap(), Applied::AlreadyApplied);
    assert_eq!(fingerprint(draft.current()), after_first);
    let count = |d: &Draft| {
        d.current()
            .entities
            .values()
            .filter(|e| e.kind == EntityKind::Debris)
            .count()
    };
    assert_eq!(count(&draft), 1);
    assert_eq!(draft.history().len(), 1, "a no-op leaves no history row");
    assert!(draft.apply(add.clone()).unwrap().is_already_applied());
    assert!(
        draft
            .apply(add.clone())
            .unwrap()
            .affected_chunks()
            .is_empty()
    );

    // After an undo the command is not applied, so it applies again, once.
    draft.undo().unwrap();
    assert_eq!(count(&draft), 0);
    assert!(matches!(
        draft.apply(add.clone()).unwrap(),
        Applied::Done(_)
    ));
    assert_eq!(count(&draft), 1);
}

#[test]
fn reusing_an_id_for_a_different_command_is_rejected_on_command_id() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base, None);
    draft
        .apply(debris("c-x", "debris-1", PointMm::from_m(110, 72)))
        .unwrap();
    let errs = draft
        .apply(debris("c-x", "debris-2", PointMm::from_m(10, 10)))
        .unwrap_err();
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].field, "command_id");
    assert!(!draft.current().entities.contains_key(&eid("debris-2")));
}

#[test]
fn a_failed_apply_changes_nothing() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base, None);
    draft.apply(close("c-1", "seg-041")).unwrap();
    let before = fingerprint(draft.current());
    let history_len = draft.history().len();
    assert!(draft.apply(close("c-2", "seg-041")).is_err());
    assert!(draft.apply(remove("c-3", "nobody")).is_err());
    assert_eq!(fingerprint(draft.current()), before);
    assert_eq!(draft.history().len(), history_len);
    assert!(!draft.can_redo());
}

#[test]
fn a_transaction_is_one_undo_step() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    draft.apply(close("c-0", "seg-040")).unwrap();
    let before = fingerprint(draft.current());

    draft.begin().unwrap();
    assert!(draft.in_transaction());
    assert_eq!(draft.begin(), Err(DraftError::TransactionOpen));
    draft
        .apply(set_status("c-1", "tower-valley-yard", EntityStatus::Fallen))
        .unwrap();
    draft.apply(remove("c-2", "vy-vacant-house")).unwrap();
    draft
        .apply(plan(
            &base,
            "c-3",
            PointMm::from_m(128, 64),
            32_000,
            1_000,
            Falloff::Linear,
        ))
        .unwrap();
    // While open: the work is visible, but undo and redo are off.
    assert!(
        !draft
            .current()
            .entities
            .contains_key(&eid("vy-vacant-house"))
    );
    assert!(!draft.can_undo());
    assert!(draft.undo().is_none());
    let fx = draft.commit().unwrap();
    assert!(!draft.in_transaction());
    assert_eq!(fx.affected_chunks, [ChunkIx::new(0, 0), ChunkIx::new(1, 0)]);
    assert_eq!(
        fx.affected_entities,
        [eid("tower-valley-yard"), eid("vy-vacant-house")]
    );

    // Four rows, two steps: c-0 alone, then the three together.
    let rows = draft.history();
    assert_eq!(
        rows.iter().map(|r| r.step).collect::<Vec<_>>(),
        [0, 1, 1, 1]
    );
    let after_group = fingerprint(draft.current());
    assert_ne!(after_group, before);

    let undone = draft.undo().unwrap();
    assert_eq!(
        undone.affected_chunks,
        [ChunkIx::new(0, 0), ChunkIx::new(1, 0)]
    );
    assert_eq!(
        fingerprint(draft.current()),
        before,
        "one undo takes back all three commands"
    );
    assert_eq!(draft.redo_history().len(), 3);
    draft.redo().unwrap();
    assert_eq!(fingerprint(draft.current()), after_group);
}

#[test]
fn an_empty_transaction_leaves_no_step_and_rollback_takes_everything_back() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    assert_eq!(draft.commit(), Err(DraftError::NoTransaction));
    assert_eq!(draft.rollback(), Err(DraftError::NoTransaction));
    draft.begin().unwrap();
    assert!(draft.commit().unwrap().is_empty());
    assert!(!draft.can_undo());

    draft.apply(close("keep", "seg-001")).unwrap();
    draft.undo().unwrap(); // leaves one redoable step
    draft.begin().unwrap();
    draft.apply(remove("c-1", "vy-vacant-house")).unwrap();
    draft.apply(close("c-2", "seg-041")).unwrap();
    let fx = draft.rollback().unwrap();
    assert_eq!(fx.affected_entities, [eid("vy-vacant-house")]);
    assert_eq!(draft.current(), &*base);
    assert!(!draft.has_edits());
    assert!(
        draft.can_redo(),
        "a rolled-back transaction does not disturb the redo history"
    );
    // The rolled-back IDs are free again.
    assert!(matches!(
        draft.apply(remove("c-1", "vy-vacant-house")).unwrap(),
        Applied::Done(_)
    ));
}

#[test]
fn apply_group_is_all_or_nothing() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    let err = draft
        .apply_group(vec![
            set_status("c-1", "tower-valley-yard", EntityStatus::Fallen),
            close("c-2", "seg-041"),
            remove("c-3", "nobody"),
        ])
        .unwrap_err();
    match err {
        DraftError::Invalid {
            index,
            command_id,
            errors,
        } => {
            assert_eq!(index, 2);
            assert_eq!(command_id, cid("c-3"));
            assert_eq!(errors[0].field, "entity_id");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(draft.current(), &*base);
    assert!(!draft.in_transaction());
    assert!(!draft.has_edits());

    let fx = draft
        .apply_group(vec![
            set_status("c-1", "tower-valley-yard", EntityStatus::Fallen),
            close("c-2", "seg-041"),
        ])
        .unwrap();
    assert_eq!(fx.affected_segments, [sid("seg-041")]);
    assert_eq!(draft.history().len(), 2);
    assert!(draft.undo().is_some());
    assert_eq!(draft.current(), &*base, "the group undoes as one step");
}

#[test]
fn history_lists_undone_commands_separately_in_redo_order() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base, None);
    draft.apply(close("c-1", "seg-041")).unwrap();
    draft.apply(remove("c-2", "vy-vacant-house")).unwrap();
    draft
        .apply(set_status("c-3", "barrier-yard", EntityStatus::Open))
        .unwrap();
    draft.undo().unwrap();
    draft.undo().unwrap();
    assert_eq!(draft.history().len(), 1);
    let redo: Vec<String> = draft
        .redo_history()
        .into_iter()
        .map(|h| h.command_id.to_string())
        .collect();
    assert_eq!(redo, ["c-2", "c-3"], "the next command to redo comes first");
    assert_eq!(
        draft.redo_history()[0].summary,
        "Remove building vy-vacant-house"
    );
    assert_eq!(
        draft.redo_history()[1].summary,
        "Set barrier barrier-yard status: intact \u{2192} open"
    );
}

#[test]
fn a_draft_never_modifies_its_base() {
    let base = Arc::new(reference_world());
    let before = base.state_hash();
    let mut draft = Draft::new(base.clone(), Some(rid("parent-rev")));
    for cmd in after_storm(&base) {
        draft.apply(cmd).unwrap();
    }
    draft.undo().unwrap();
    assert_eq!(base.state_hash(), before);
    assert_eq!(draft.parent(), Some(&rid("parent-rev")));
    let revision = Revision::from_draft(&draft, rid("child"), "Child");
    assert_eq!(revision.parent, Some(rid("parent-rev")));
    assert_eq!(revision.commands.len(), 4, "an undone command is not saved");
}

#[test]
fn terrain_undo_restores_every_chunk_hash_across_the_seam() {
    let base = Arc::new(build(3, 64_000, rolling));
    let chunk_hashes = |w: &World| {
        w.terrain
            .chunk_ids()
            .map(|c| w.terrain.chunk_hash(c).unwrap())
            .collect::<Vec<_>>()
    };
    let before = chunk_hashes(&base);
    let mut draft = Draft::new(base.clone(), None);
    let applied = draft
        .apply(plan(
            &base,
            "p",
            PointMm::from_m(128, 64),
            64_000,
            -2_000,
            Falloff::Smooth,
        ))
        .unwrap();
    assert_eq!(
        applied.affected_chunks(),
        &[ChunkIx::new(0, 0), ChunkIx::new(1, 0)],
        "chunk 2 is far away and untouched"
    );
    assert_ne!(chunk_hashes(draft.current()), before);
    draft.current().terrain.verify_seams().unwrap();
    draft.undo().unwrap();
    assert_eq!(chunk_hashes(draft.current()), before);
    assert_eq!(
        draft.current().terrain.terrain_hash(),
        base.terrain.terrain_hash()
    );
}

#[test]
fn replay_rejects_a_duplicate_command_id() {
    let base = reference_world();
    let one = close("same", "seg-041");
    let revision = Revision {
        schema_version: 1,
        revision_id: rid("dup"),
        parent: None,
        base_hash: base.exercise.base_hash.clone(),
        label: "Dup".into(),
        commands: vec![one.clone(), remove("other", "vy-vacant-house"), one],
    };
    assert_eq!(
        revision.replay(&base).unwrap_err(),
        RevisionError::DuplicateCommandId { id: cid("same") }
    );
    // The JSON loader refuses it too.
    assert_eq!(
        Revision::from_json(&revision.to_json_pretty()).unwrap_err(),
        RevisionError::DuplicateCommandId { id: cid("same") }
    );
}
