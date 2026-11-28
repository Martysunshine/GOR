//! Migration and the frozen legacy fixtures: these exact bytes must keep opening.

use crate::common::*;
use gor_core::canon::sha256_hex;
use gor_scenario::Revision;
use gor_store::{StoreError, migrate};

/// SHA-256 of the frozen fixture files. If one of these changes, a fixture was
/// edited: do not update the number, restore the file.
const V0_FILE_SHA256: &str = "e4c4ae16bcd8aa75a8f08592186d27d9f189923452cc382784293aca860d64fa";
const V1_FILE_SHA256: &str = "480d105e55eae5aa31bf4f26923de0dc2e63a034fb805da75aff9a845de48ac4";
/// `Revision::content_hash` of "After storm", which both fixtures must open to.
const AFTER_STORM_CONTENT_HASH: &str =
    "1a5e92daef0950841d622313630763ed3e0bbae97f46109a04d222e84fbce0b2";

#[test]
fn fixture_files_are_frozen() {
    assert_eq!(
        sha(&fixture_path("revision-v0-after-storm.json")),
        V0_FILE_SHA256
    );
    assert_eq!(
        sha(&fixture_path("revision-v1-sample.json")),
        V1_FILE_SHA256
    );
}

#[test]
fn v0_fixture_opens_with_notices_and_equals_the_v1_content() {
    let v0_bytes = read(&fixture_path("revision-v0-after-storm.json"));
    let v1_bytes = read(&fixture_path("revision-v1-sample.json"));

    let (migrated, notices) = migrate::revision(&v0_bytes).unwrap();
    let (current, current_notices) = migrate::revision(&v1_bytes).unwrap();

    assert!(current_notices.is_empty(), "a current file needs no notice");
    assert_eq!(
        migrated, current,
        "the migrated record equals the v1 record"
    );
    assert_eq!(migrated.content_hash(), current.content_hash());
    assert_eq!(migrated.content_hash(), AFTER_STORM_CONTENT_HASH);
    assert_eq!(
        migrated,
        after_storm(),
        "and equals the revision built in code"
    );
    assert_eq!(migrated.commands.len(), 5);

    // The operator is told what happened, including the dropped timestamp.
    assert_eq!(notices.len(), 2);
    assert!(
        notices[0]
            .message
            .contains("migrated in memory from legacy schema 0 to 1")
    );
    assert!(notices[0].message.contains("file was not changed"));
    assert!(
        notices[1]
            .message
            .contains("dropped saved_at '2026-03-14T09:26:53Z'"),
        "{notices:?}"
    );
    assert!(
        notices
            .iter()
            .all(|n| n.from_schema == 0 && n.to_schema == 1)
    );
    assert!(notices.iter().all(|n| n.record.contains("after-storm")));
}

#[test]
fn migrated_v0_replays_to_the_same_edited_state_as_v1() {
    let world = ridge_world();
    let (a, _) = migrate::revision(&read(&fixture_path("revision-v0-after-storm.json"))).unwrap();
    let (b, _) = migrate::revision(&read(&fixture_path("revision-v1-sample.json"))).unwrap();
    let edited_a = a.replay(&world).unwrap();
    let edited_b = b.replay(&world).unwrap();
    assert_eq!(edited_a.state_hash(), edited_b.state_hash());
    assert_ne!(
        edited_a.state_hash(),
        world.state_hash(),
        "the edits changed something"
    );
    assert!(
        edited_a.entity_pos(&eid("vy-vacant-house")).is_none(),
        "the vacant house is gone"
    );
}

#[test]
fn v1_sample_round_trips_byte_for_byte() {
    let bytes = read(&fixture_path("revision-v1-sample.json"));
    let (rev, _) = migrate::revision(&bytes).unwrap();
    let mut again = rev.to_json_pretty();
    again.push('\n');
    assert_eq!(again.as_bytes(), bytes.as_slice());
    assert_eq!(sha256_hex(again.as_bytes()), V1_FILE_SHA256);
    // The code that writes revisions today writes exactly the frozen sample.
    let mut built = after_storm().to_json_pretty();
    built.push('\n');
    assert_eq!(built.as_bytes(), bytes.as_slice());
}

#[test]
fn fixtures_open_through_the_store_and_the_files_are_not_rewritten() {
    let (_dir, store) = sandbox();
    let dir = store.root().join("revisions").join(EXERCISE);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, id) in [
        ("revision-v0-after-storm.json", "after-storm"),
        ("revision-v1-sample.json", "after-storm-v1"),
    ] {
        let mut bytes = read(&fixture_path(name));
        if id.ends_with("-v1") {
            // The v1 file is named for the revision it holds; reuse it under its own ID.
            bytes = String::from_utf8(bytes)
                .unwrap()
                .replace("\"after-storm\"", &format!("\"{id}\""))
                .into_bytes();
        }
        std::fs::write(dir.join(format!("{id}.json")), bytes).unwrap();
    }
    let before = sha(&dir.join("after-storm.json"));

    let legacy = store.open_revision(EXERCISE, "after-storm").unwrap();
    assert_eq!(legacy.source_schema, 0);
    assert_eq!(legacy.notices.len(), 2);
    assert_eq!(legacy.file_sha256, V0_FILE_SHA256);
    assert_eq!(
        sha(&dir.join("after-storm.json")),
        before,
        "opening does not rewrite a legacy file"
    );

    let current = store.open_revision(EXERCISE, "after-storm-v1").unwrap();
    assert!(current.notices.is_empty());
    assert_eq!(current.source_schema, 1);

    let list = store.list_revisions(EXERCISE).unwrap();
    assert!(list.unreadable.is_empty());
    let legacy_flags: Vec<(&str, bool)> = list
        .revisions
        .iter()
        .map(|r| (r.revision_id.as_str(), r.legacy))
        .collect();
    assert_eq!(
        legacy_flags,
        [("after-storm", true), ("after-storm-v1", false)]
    );
}

#[test]
fn upgrade_in_place_is_explicit_keeps_the_original_and_changes_nothing_else() {
    let (_dir, store) = sandbox();
    let dir = store.root().join("revisions").join(EXERCISE);
    std::fs::create_dir_all(&dir).unwrap();
    let v0 = read(&fixture_path("revision-v0-after-storm.json"));
    std::fs::write(dir.join("after-storm.json"), &v0).unwrap();

    assert!(store.upgrade_in_place(EXERCISE, "after-storm").unwrap());
    assert_eq!(
        sha(&dir.join("after-storm.json")),
        V1_FILE_SHA256,
        "now exactly the v1 sample bytes"
    );
    assert_eq!(
        read(&dir.join("legacy").join("after-storm.v0.json")),
        v0,
        "the legacy bytes are kept"
    );
    let reopened = store.open_revision(EXERCISE, "after-storm").unwrap();
    assert!(reopened.notices.is_empty());
    assert_eq!(reopened.revision.content_hash(), AFTER_STORM_CONTENT_HASH);
    // A current file is left alone.
    assert!(!store.upgrade_in_place(EXERCISE, "after-storm").unwrap());
    // The legacy copy is not a revision of the list.
    assert_eq!(store.list_revisions(EXERCISE).unwrap().revisions.len(), 1);
}

#[test]
fn saving_the_migrated_revision_over_its_legacy_file_is_idempotent() {
    let (_dir, store) = sandbox();
    let dir = store.root().join("revisions").join(EXERCISE);
    std::fs::create_dir_all(&dir).unwrap();
    let v0 = read(&fixture_path("revision-v0-after-storm.json"));
    std::fs::write(dir.join("after-storm.json"), &v0).unwrap();
    let saved = store.save_revision(EXERCISE, &after_storm()).unwrap();
    assert!(saved.already_stored);
    assert_eq!(
        read(&dir.join("after-storm.json")),
        v0,
        "the legacy bytes were not rewritten"
    );
}

#[test]
fn unknown_future_schema_names_the_record_and_leaves_its_bytes_alone() {
    let (_dir, store) = sandbox();
    let dir = store.root().join("revisions").join(EXERCISE);
    std::fs::create_dir_all(&dir).unwrap();
    let text = String::from_utf8(read(&fixture_path("revision-v1-sample.json")))
        .unwrap()
        .replace("\"schema_version\": 1", "\"schema_version\": 2")
        .replace("\"label\"", "\"title_with_a_new_shape\"");
    let path = dir.join("future-1.json");
    std::fs::write(&path, text.replace("\"after-storm\"", "\"future-1\"")).unwrap();
    let before = sha(&path);

    let err = store.open_revision(EXERCISE, "future-1").unwrap_err();
    match &err {
        StoreError::UnsupportedSchema {
            path: p,
            found,
            supported,
        } => {
            assert_eq!((*found, *supported), (2, 1));
            assert!(p.ends_with("future-1.json"), "names the record: {p:?}");
        }
        other => panic!("expected UnsupportedSchema, got {other:?}"),
    }
    assert!(err.to_string().contains("future-1.json"));
    assert_eq!(sha(&path), before, "bytes unchanged");

    // The same through every route that could touch it.
    assert!(matches!(
        store.upgrade_in_place(EXERCISE, "future-1"),
        Err(StoreError::UnsupportedSchema { .. })
    ));
    let mut clash = after_storm();
    clash.revision_id = rid("future-1");
    assert!(matches!(
        store.save_revision(EXERCISE, &clash),
        Err(StoreError::UnsupportedSchema { .. })
    ));
    let listed = store.list_revisions(EXERCISE).unwrap();
    assert!(listed.revisions.is_empty());
    assert_eq!(listed.unreadable.len(), 1);
    assert!(listed.unreadable[0].error.contains("schema version 2"));
    assert_eq!(sha(&path), before);

    // Unknown legacy version numbers too.
    let err = migrate::revision(br#"{"version": 7, "id": "x"}"#).unwrap_err();
    assert!(
        matches!(
            err,
            StoreError::UnsupportedSchema {
                found: 7,
                supported: 1,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn corrupt_json_is_reported_and_left_as_it_is() {
    let (_dir, store) = sandbox();
    let dir = store.root().join("revisions").join(EXERCISE);
    std::fs::create_dir_all(&dir).unwrap();
    let mut bytes = read(&fixture_path("revision-v1-sample.json"));
    bytes.truncate(bytes.len() / 2);
    let path = dir.join("broken.json");
    std::fs::write(&path, &bytes).unwrap();
    let before = sha(&path);

    let err = store.open_revision(EXERCISE, "broken").unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { path: p, .. } if p.ends_with("broken.json")),
        "{err:?}"
    );
    assert_eq!(sha(&path), before);

    // It is only ever moved on explicit request, and then it is kept.
    let moved = store.quarantine(&path).unwrap();
    assert!(!path.exists());
    assert_eq!(sha256_hex(&read(&moved)), before);
    assert!(moved.starts_with(store.root().join("quarantine")));
}

#[test]
fn a_missing_base_names_the_incompatible_record() {
    // v1 without base_hash, and with an empty one.
    let v1 = String::from_utf8(read(&fixture_path("revision-v1-sample.json"))).unwrap();
    let hash = base_hash();
    let without = v1.replace(&format!("  \"base_hash\": \"{hash}\",\n"), "");
    assert_ne!(without, v1);
    let empty = v1.replace(&hash, "");
    for text in [without, empty] {
        let err = migrate::revision(text.as_bytes()).unwrap_err();
        assert!(matches!(err, StoreError::MissingBase { .. }), "{err:?}");
    }
    // v0 without base.
    let v0 = String::from_utf8(read(&fixture_path("revision-v0-after-storm.json"))).unwrap();
    let without = v0.replace(&format!("  \"base\": \"{hash}\",\n"), "");
    assert_ne!(without, v0);
    assert!(matches!(
        migrate::revision(without.as_bytes()).unwrap_err(),
        StoreError::MissingBase { .. }
    ));

    // Through the store the error carries the file's path.
    let (_dir, store) = sandbox();
    let dir = store.root().join("revisions").join(EXERCISE);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("after-storm.json"), v0.replace(&hash, "")).unwrap();
    let err = store.open_revision(EXERCISE, "after-storm").unwrap_err();
    assert!(
        matches!(&err, StoreError::MissingBase { path } if path.ends_with("after-storm.json")),
        "{err:?}"
    );
    assert!(err.to_string().contains("after-storm.json"));
}

#[test]
fn legacy_files_with_fields_this_schema_does_not_define_are_refused_not_trimmed() {
    let v0 = String::from_utf8(read(&fixture_path("revision-v0-after-storm.json"))).unwrap();
    let extra_top = v0.replacen("{\n", "{\n  \"colour\": \"red\",\n", 1);
    let err = migrate::revision(extra_top.as_bytes()).unwrap_err();
    assert!(err.to_string().contains("colour"), "{err}");
    let bad_op = v0.replace("close_segment", "teleport");
    let err = migrate::revision(bad_op.as_bytes()).unwrap_err();
    assert!(
        err.to_string().contains("edits[3]") && err.to_string().contains("teleport"),
        "{err}"
    );
    let no_cid = v0.replacen("\"cid\": \"c-001\",", "", 1);
    let err = migrate::revision(no_cid.as_bytes()).unwrap_err();
    assert!(
        err.to_string().contains("edits[0]") && err.to_string().contains("cid"),
        "{err}"
    );
    assert!(matches!(err, StoreError::Corrupt { .. }));
}

#[test]
fn every_legacy_operation_maps_to_its_current_command() {
    let v0 = r#"{"version":0,"id":"all-ops","parent":"older","base":"abc","name":"All ops","edits":[
        {"op":"move_entity","cid":"m-1","entity":"tower","x_mm":5000,"y_mm":6000,"yaw":90000},
        {"op":"move_entity","cid":"m-2","entity":"tower","x_mm":1,"y_mm":2},
        {"op":"reopen_segment","cid":"r-1","segment":"seg-001"},
        {"op":"set_status","cid":"s-1","entity":"tower","status":"fallen"}
    ]}"#;
    let (rev, notices) = migrate::revision(v0.as_bytes()).unwrap();
    assert_eq!(
        notices.len(),
        1,
        "no saved_at, so no dropped-timestamp notice"
    );
    assert_eq!(rev.parent, Some(rid("older")));
    assert_eq!(rev.label, "All ops");
    let json = serde_json::to_value(&rev.commands).unwrap();
    assert_eq!(
        json,
        serde_json::json!([
            {"type":"move_entity","command_id":"m-1","entity_id":"tower","pos":{"x_mm":5000,"y_mm":6000},"yaw_mdeg":90000},
            {"type":"move_entity","command_id":"m-2","entity_id":"tower","pos":{"x_mm":1,"y_mm":2}},
            {"type":"reopen_segment","command_id":"r-1","segment_id":"seg-001"},
            {"type":"set_entity_status","command_id":"s-1","entity_id":"tower","status":"fallen"}
        ])
    );
    // List order is edit order, and a repeated command ID is refused as the v1 rule says.
    let dup = v0.replace("\"r-1\"", "\"m-1\"");
    assert!(matches!(
        migrate::revision(dup.as_bytes()).unwrap_err(),
        StoreError::Corrupt { .. }
    ));
    let _: Revision = rev;
}

#[test]
fn files_that_are_not_revisions_are_corrupt_not_misread() {
    for (bytes, needle) in [
        (&b"\xff\xfe"[..], "UTF-8"),
        (b"[1,2,3]", "not a JSON object"),
        (b"{\"hello\":1}", "neither a schema_version"),
        (b"{\"schema_version\":\"one\"}", "whole number"),
        (b"", "not readable JSON"),
    ] {
        let err = migrate::revision(bytes).unwrap_err();
        assert!(matches!(&err, StoreError::Corrupt { .. }), "{err:?}");
        assert!(err.to_string().contains(needle), "{err}");
    }
}
