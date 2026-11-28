//! The reference exercise (brief 02): at Valley Yard topple the tower, delete
//! the vacant building, add one debris pile, close the adjoining segment and
//! raise a patch that touches two chunks; save "After storm"; reopen it.

use crate::common::*;
use gor_core::entity::{EntityKind, EntityStatus};
use gor_core::geom::PointMm;
use gor_core::terrain::{ChunkIx, SampleIx};
use gor_scenario::{Applied, Draft, Revision, RevisionError, diff};
use std::sync::Arc;

fn edited_draft() -> (Arc<gor_core::world::World>, Draft) {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    for cmd in after_storm(&base) {
        assert!(matches!(draft.apply(cmd).unwrap(), Applied::Done(_)));
    }
    (base, draft)
}

#[test]
fn authoring_after_storm_changes_exactly_what_was_edited() {
    let (base, draft) = edited_draft();
    let w = draft.current();
    assert_eq!(
        w.entities[&eid("tower-valley-yard")].status,
        EntityStatus::Fallen
    );
    assert!(!w.entities.contains_key(&eid("vy-vacant-house")));
    assert_eq!(
        w.entities
            .values()
            .filter(|e| e.kind == EntityKind::Debris)
            .count(),
        1
    );
    assert!(w.is_segment_closed(&sid("seg-041")));
    assert_eq!(w.closed_segments.len(), 1);
    // The hill is a real change on both sides of the seam, with the seam intact.
    assert_ne!(w.terrain.terrain_hash(), base.terrain.terrain_hash());
    w.terrain.verify_seams().unwrap();
    // The world stays valid by every cross-reference rule.
    w.validate().unwrap();
    assert_eq!(draft.command_count(), 5);
}

#[test]
fn the_new_debris_id_is_deterministic() {
    let base = Arc::new(reference_world());
    let draft = Draft::new(base, None);
    assert_eq!(draft.new_entity_id(EntityKind::Debris), eid("debris-1"));
    assert_eq!(draft.new_entity_id(EntityKind::Debris), eid("debris-1"));
    assert_eq!(
        draft.new_entity_id(EntityKind::UtilityTower),
        eid("utility_tower-1")
    );
}

#[test]
fn new_entity_ids_take_the_smallest_unused_number() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base, None);
    draft
        .apply(debris("a", "debris-1", PointMm::from_m(10, 10)))
        .unwrap();
    draft
        .apply(debris("b", "debris-3", PointMm::from_m(20, 10)))
        .unwrap();
    assert_eq!(draft.new_entity_id(EntityKind::Debris), eid("debris-2"));
    draft
        .apply(debris("c", "debris-2", PointMm::from_m(30, 10)))
        .unwrap();
    assert_eq!(draft.new_entity_id(EntityKind::Debris), eid("debris-4"));
    // Removing one frees its number again.
    draft.apply(remove("d", "debris-1")).unwrap();
    assert_eq!(draft.new_entity_id(EntityKind::Debris), eid("debris-1"));
}

#[test]
fn a_saved_revision_replays_to_the_same_canonical_state() {
    let (base, draft) = edited_draft();
    let edited_hash = draft.current().state_hash();
    let base_hash_before = base.state_hash();

    let revision = Revision::from_draft(&draft, rid("after-storm"), "After storm");
    assert_eq!(revision.schema_version, 1);
    assert_eq!(revision.parent, None);
    assert_eq!(revision.base_hash, base.exercise.base_hash);
    assert_eq!(revision.commands.len(), 5);

    // Save and reopen: through JSON, onto a freshly built base.
    let json = revision.to_json_pretty();
    let reopened = Revision::from_json(&json).unwrap();
    assert_eq!(reopened, revision);
    let fresh_base = reference_world();
    let replayed = reopened.replay(&fresh_base).unwrap();

    assert_eq!(
        replayed.state_hash(),
        edited_hash,
        "Draft and stored Revision agree on the canonical state"
    );
    assert_eq!(replayed.exercise.revision_id, Some(rid("after-storm")));
    assert_eq!(
        replayed.terrain.terrain_hash(),
        draft.current().terrain.terrain_hash()
    );
    replayed.terrain.verify_seams().unwrap();

    // The baseline is untouched by drafting, saving and replaying.
    assert_eq!(base.state_hash(), base_hash_before);
    assert_eq!(fresh_base.state_hash(), base_hash_before);
    assert_eq!(fresh_base, *base);
    assert!(fresh_base.exercise.revision_id.is_none());
}

#[test]
fn the_baseline_and_after_storm_are_distinct_and_the_baseline_still_opens() {
    let (base, draft) = edited_draft();
    let baseline =
        Revision::from_draft(&Draft::new(base.clone(), None), rid("baseline"), "Baseline");
    assert!(baseline.commands.is_empty());
    let baseline_world = baseline.replay(&base).unwrap();
    assert_eq!(baseline_world.state_hash(), base.state_hash());
    assert_ne!(baseline_world.state_hash(), draft.current().state_hash());
}

#[test]
fn the_hill_touches_exactly_the_two_chunks_that_share_the_seam() {
    let base = Arc::new(reference_world());
    let patch = plan(
        &base,
        "p",
        PointMm::from_m(128, 64),
        48_000,
        1_500,
        gor_scenario::Falloff::Smooth,
    );
    let mut draft = Draft::new(base.clone(), None);
    let applied = draft.apply(patch).unwrap();
    assert_eq!(
        applied.affected_chunks(),
        &[ChunkIx::new(0, 0), ChunkIx::new(1, 0)]
    );
    // The seam samples (i = 8) agree in both chunks and changed in both.
    let spec = *draft.current().terrain.spec();
    let t = &draft.current().terrain;
    t.verify_seams().unwrap();
    for j in 3..=5 {
        let s = SampleIx::new(8, j);
        let a = t.chunk(ChunkIx::new(0, 0)).unwrap().heights_q
            [spec.local_index(ChunkIx::new(0, 0), s).unwrap()];
        let b = t.chunk(ChunkIx::new(1, 0)).unwrap().heights_q
            [spec.local_index(ChunkIx::new(1, 0), s).unwrap()];
        assert_eq!(a, b, "seam sample {s:?}");
        assert_ne!(
            a,
            base.terrain.height_q(s).unwrap(),
            "seam sample {s:?} should have been raised"
        );
    }
}

#[test]
fn replaying_onto_the_wrong_base_is_refused_and_names_both_hashes() {
    let (_, draft) = edited_draft();
    let revision = Revision::from_draft(&draft, rid("after-storm"), "After storm");
    let mut other = reference_world();
    other.exercise.base_hash = "f".repeat(64);
    match revision.replay(&other).unwrap_err() {
        RevisionError::BaseMismatch { expected, found } => {
            assert_eq!(expected, reference_world().exercise.base_hash);
            assert_eq!(found, "f".repeat(64));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn the_revision_is_integer_only_and_preserves_edit_order() {
    let (_, draft) = edited_draft();
    let revision = Revision::from_draft(&draft, rid("after-storm"), "After storm");
    // Canonical serialisation rejects any float, so this proves there is none.
    gor_core::canon::to_canonical_bytes(&revision).unwrap();
    let ids: Vec<String> = Revision::from_json(&revision.to_json_pretty())
        .unwrap()
        .commands
        .iter()
        .map(|c| c.command_id().to_string())
        .collect();
    assert_eq!(ids, ["c-001", "c-002", "c-003", "c-004", "c-005"]);
    // The record carries no timestamps at all.
    let json = revision.to_json_pretty();
    assert!(!json.contains("time") && !json.contains("date"), "{json}");
}

#[test]
fn the_change_summary_matches_the_golden_text() {
    let (base, draft) = edited_draft();
    let changes = diff(&base, draft.current());
    // The smooth hill: 29 lattice samples within 48 m, of which the four on the
    // rim (weight 0) and the four at (+-2, +-2) cells (under half a quantum)
    // do not change, leaving 21.
    assert_eq!(
        changes.summary_lines(),
        [
            "1 object toppled, 1 removed, 1 added",
            "1 segment closed (seg-041, 41.000\u{2013}42.000 km)",
            "terrain raised: 21 samples in 2 chunks",
        ]
    );
    assert_eq!(
        changes.summary(),
        "1 object toppled, 1 removed, 1 added; 1 segment closed (seg-041, 41.000\u{2013}42.000 km); terrain raised: 21 samples in 2 chunks"
    );
    // The draft offers the same thing directly.
    assert_eq!(draft.changes(), changes);
}

#[test]
fn the_history_reads_like_the_edits() {
    let (_, draft) = edited_draft();
    let rows: Vec<String> = draft.history().into_iter().map(|h| h.summary).collect();
    assert_eq!(
        rows,
        [
            "Topple utility tower tower-valley-yard",
            "Remove building vy-vacant-house",
            "Add debris debris-1",
            "Close segment seg-041",
            "Raise terrain: 21 samples, +1.5 m",
        ]
    );
    let history = draft.history();
    assert_eq!(
        history.iter().map(|h| h.index).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
    assert_eq!(history[0].command_id, cid("c-001"));
    assert!(draft.redo_history().is_empty());
}
