//! Revision records: errors that name the incompatible record, JSON round trips.

use crate::common::*;
use gor_core::entity::EntityStatus;
use gor_core::geom::PointMm;
use gor_scenario::{Draft, EditCommand, Revision, RevisionError};
use std::sync::Arc;

fn after_storm_revision() -> (gor_core::world::World, Revision) {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    for cmd in after_storm(&base) {
        draft.apply(cmd).unwrap();
    }
    let revision = Revision::from_draft(&draft, rid("after-storm"), "After storm");
    (draft.current().clone(), revision)
}

#[test]
fn a_future_schema_is_reported_with_its_version_and_nothing_else_is_touched() {
    let (_, revision) = after_storm_revision();
    let json = revision.to_json_pretty();
    let future = json.replace("\"schema_version\": 1", "\"schema_version\": 2");
    assert_ne!(future, json);
    assert_eq!(
        Revision::from_json(&future).unwrap_err(),
        RevisionError::UnknownSchema {
            found: 2,
            supported: 1
        }
    );
    // A future file need not even look like ours: the version still wins.
    let alien = r#"{"schema_version": 7, "ops": [{"kind": "something_new"}], "revision_id": 12}"#;
    assert_eq!(
        Revision::from_json(alien).unwrap_err(),
        RevisionError::UnknownSchema {
            found: 7,
            supported: 1
        }
    );
    // The text of the error names the version.
    let message = Revision::from_json(&future).unwrap_err().to_string();
    assert!(
        message.contains('2') && message.contains("not supported"),
        "{message}"
    );
    // A version of 0 is not understood either, and neither is a huge one.
    assert_eq!(
        Revision::from_json(r#"{"schema_version": 0}"#).unwrap_err(),
        RevisionError::UnknownSchema {
            found: 0,
            supported: 1
        }
    );
    assert_eq!(
        Revision::from_json(r#"{"schema_version": 99999999999}"#).unwrap_err(),
        RevisionError::UnknownSchema {
            found: u32::MAX,
            supported: 1
        }
    );
    // Replaying a record built in memory with a future version is refused the same way.
    let mut r = revision.clone();
    r.schema_version = 2;
    assert_eq!(
        r.replay(&reference_world()).unwrap_err(),
        RevisionError::UnknownSchema {
            found: 2,
            supported: 1
        }
    );
}

#[test]
fn a_different_base_is_a_base_mismatch_naming_both_hashes() {
    let (_, mut revision) = after_storm_revision();
    let real = revision.base_hash.clone();
    revision.base_hash = "0".repeat(64);
    assert_eq!(
        revision.replay(&reference_world()).unwrap_err(),
        RevisionError::BaseMismatch {
            expected: "0".repeat(64),
            found: real
        }
    );
}

#[test]
fn a_revision_that_names_no_base_has_a_missing_base() {
    let (_, mut revision) = after_storm_revision();
    revision.base_hash = String::new();
    assert_eq!(
        revision.replay(&reference_world()).unwrap_err(),
        RevisionError::MissingBase
    );
    assert_eq!(
        Revision::from_json(&revision.to_json_pretty()).unwrap_err(),
        RevisionError::MissingBase
    );
    assert!(RevisionError::MissingBase.to_string().contains("base"));
}

#[test]
fn malformed_json_is_reported_as_malformed() {
    for text in [
        "",
        "not json",
        "[]",
        "42",
        "{}",
        r#"{"schema_version": "one"}"#,
        r#"{"schema_version": 1}"#,
        r#"{"schema_version": 1, "revision_id": "Bad Id", "parent": null, "base_hash": "x", "label": "l", "commands": []}"#,
        r#"{"schema_version": 1, "revision_id": "r", "parent": null, "base_hash": "x", "label": "l", "commands": [{"type": "explode"}]}"#,
    ] {
        match Revision::from_json(text) {
            Err(RevisionError::Malformed { detail }) => assert!(!detail.is_empty(), "{text}"),
            other => panic!("{text:?} gave {other:?}"),
        }
    }
}

#[test]
fn floats_are_not_accepted_anywhere_in_a_revision() {
    let (_, revision) = after_storm_revision();
    let json = revision.to_json_pretty();
    for float_version in [
        json.replacen("\"x_mm\": 110000", "\"x_mm\": 110000.5", 1),
        json.replacen("\"yaw_mdeg\": 0", "\"yaw_mdeg\": 1e3", 1),
    ] {
        assert_ne!(float_version, json);
        assert!(
            matches!(
                Revision::from_json(&float_version),
                Err(RevisionError::Malformed { .. })
            ),
            "{float_version}"
        );
    }
}

#[test]
fn a_json_round_trip_keeps_the_record_and_the_hash() {
    let (edited, revision) = after_storm_revision();
    let json = revision.to_json_pretty();
    let back = Revision::from_json(&json).unwrap();
    assert_eq!(back, revision);
    assert_eq!(back.to_json_pretty(), json, "writing is stable");
    assert_eq!(back.content_hash(), revision.content_hash());
    let replayed = back.replay(&reference_world()).unwrap();
    assert_eq!(replayed.state_hash(), edited.state_hash());
    // Pretty and compact forms parse to the same record.
    let compact = serde_json::to_string(&revision).unwrap();
    assert_eq!(Revision::from_json(&compact).unwrap(), revision);
}

#[test]
fn the_json_names_things_the_way_the_brief_does() {
    let (_, revision) = after_storm_revision();
    let json = revision.to_json_pretty();
    for expected in [
        "\"schema_version\": 1",
        "\"revision_id\": \"after-storm\"",
        "\"parent\": null",
        "\"label\": \"After storm\"",
        "\"type\": \"set_entity_status\"",
        "\"type\": \"remove_entity\"",
        "\"type\": \"add_entity\"",
        "\"type\": \"close_segment\"",
        "\"type\": \"terrain_patch\"",
        "\"command_id\": \"c-001\"",
        "\"falloff\": \"smooth\"",
        "\"old_q\"",
        "\"new_q\"",
    ] {
        assert!(json.contains(expected), "missing {expected} in\n{json}");
    }
}

#[test]
fn an_invalid_command_names_its_position_id_and_field() {
    let base = reference_world();
    let revision = Revision {
        schema_version: 1,
        revision_id: rid("broken"),
        parent: None,
        base_hash: base.exercise.base_hash.clone(),
        label: "Broken".into(),
        commands: vec![
            close("c-1", "seg-041"),
            set_status("c-2", "tower-valley-yard", EntityStatus::Fallen),
            remove("c-3", "nobody"),
            close("c-4", "seg-001"),
        ],
    };
    match revision.replay(&base).unwrap_err() {
        RevisionError::Invalid {
            index,
            command_id,
            errors,
        } => {
            assert_eq!(index, 2);
            assert_eq!(command_id, cid("c-3"));
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].field, "entity_id");
        }
        other => panic!("{other:?}"),
    }
    // The base given to replay is never modified, even by a revision that fails half way.
    assert_eq!(base.state_hash(), reference_world().state_hash());
    let message = revision.replay(&base).unwrap_err().to_string();
    assert!(
        message.contains("c-3") && message.contains("entity_id"),
        "{message}"
    );
}

#[test]
fn replaying_the_same_commands_twice_in_a_row_is_refused_not_applied_twice() {
    // A revision is a list of distinct edits. Closing one segment twice under two
    // different IDs is a real error (it is already closed), not a silent merge.
    let base = reference_world();
    let revision = Revision {
        schema_version: 1,
        revision_id: rid("twice"),
        parent: None,
        base_hash: base.exercise.base_hash.clone(),
        label: "Twice".into(),
        commands: vec![close("c-1", "seg-041"), close("c-2", "seg-041")],
    };
    match revision.replay(&base).unwrap_err() {
        RevisionError::Invalid {
            index: 1, errors, ..
        } => assert_eq!(errors[0].field, "segment_id"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn edit_order_is_the_list_order_and_it_matters() {
    let base = reference_world();
    let to = |id: &str, x: i64| move_to(id, "tower-valley-yard", PointMm::from_m(x, 80), None);
    let make = |commands: Vec<EditCommand>| Revision {
        schema_version: 1,
        revision_id: rid("order"),
        parent: None,
        base_hash: base.exercise.base_hash.clone(),
        label: "Order".into(),
        commands,
    };
    let forward = make(vec![to("c-a", 20), to("c-b", 30)]);
    let backward = make(vec![to("c-b", 30), to("c-a", 20)]);
    let end = |r: &Revision| r.replay(&base).unwrap().entities[&eid("tower-valley-yard")].pos;
    assert_eq!(end(&forward), PointMm::from_m(30, 80));
    assert_eq!(end(&backward), PointMm::from_m(20, 80));
    // The order survives a save and reopen.
    for r in [&forward, &backward] {
        let ids: Vec<String> = r
            .commands
            .iter()
            .map(|c| c.command_id().to_string())
            .collect();
        let back = Revision::from_json(&r.to_json_pretty()).unwrap();
        let back_ids: Vec<String> = back
            .commands
            .iter()
            .map(|c| c.command_id().to_string())
            .collect();
        assert_eq!(back_ids, ids);
    }
    assert_ne!(forward.content_hash(), backward.content_hash());
}

#[test]
fn a_child_revision_replays_on_its_parents_world() {
    // Revisions store what was done on top of the world the draft started from.
    let base = Arc::new(reference_world());
    let mut parent_draft = Draft::new(base.clone(), None);
    parent_draft.apply(close("c-1", "seg-041")).unwrap();
    let parent = Revision::from_draft(&parent_draft, rid("storm-1"), "Storm 1");
    let parent_world = parent.replay(&base).unwrap();

    let mut child_draft = Draft::new(Arc::new(parent_world.clone()), Some(rid("storm-1")));
    child_draft.apply(remove("c-2", "vy-vacant-house")).unwrap();
    let child = Revision::from_draft(&child_draft, rid("storm-2"), "Storm 2");
    assert_eq!(child.parent, Some(rid("storm-1")));
    assert_eq!(
        child.base_hash, parent.base_hash,
        "both name the same installed base pack"
    );

    let replayed = child.replay(&parent_world).unwrap();
    assert_eq!(replayed.state_hash(), child_draft.current().state_hash());
    assert!(replayed.is_segment_closed(&sid("seg-041")));
    assert!(!replayed.entities.contains_key(&eid("vy-vacant-house")));
    assert_eq!(replayed.exercise.revision_id, Some(rid("storm-2")));
}
