//! The generator that wrote `fixtures/legacy/*`. The fixtures are frozen: this
//! is `#[ignore]`d and only ever re-run on purpose
//! (`cargo test -p gor-store --offline -- --ignored regenerate_legacy_fixtures`),
//! after which the pinned hashes in `migration.rs` must be updated deliberately.
//!
//! The v0 file is written by an inverse mapping that shares no code with
//! `migrate`, so the migration is tested against an independent description of
//! the legacy layout.

use crate::common::*;
use gor_scenario::EditCommand;
use serde_json::{Value, json};

fn v0_edit(command: &EditCommand) -> Value {
    let v = serde_json::to_value(command).unwrap();
    let get = |k: &str| v[k].clone();
    let cid = get("command_id");
    match command {
        EditCommand::AddEntity { .. } => {
            json!({"op": "add_entity", "cid": cid, "entity": get("entity")})
        }
        EditCommand::MoveEntity { .. } => {
            let mut m = json!({"op": "move_entity", "cid": cid, "entity": get("entity_id"),
                "x_mm": v["pos"]["x_mm"], "y_mm": v["pos"]["y_mm"]});
            if !v["yaw_mdeg"].is_null() {
                m["yaw"] = get("yaw_mdeg");
            }
            m
        }
        EditCommand::RemoveEntity { .. } => {
            json!({"op": "remove_entity", "cid": cid, "entity": get("entity_id")})
        }
        EditCommand::SetEntityStatus { .. } => {
            json!({"op": "set_status", "cid": cid, "entity": get("entity_id"), "status": get("status")})
        }
        EditCommand::CloseSegment { .. } => {
            json!({"op": "close_segment", "cid": cid, "segment": get("segment_id")})
        }
        EditCommand::ReopenSegment { .. } => {
            json!({"op": "reopen_segment", "cid": cid, "segment": get("segment_id")})
        }
        EditCommand::TerrainPatch { .. } => {
            let f = &v["footprint"];
            let changes: Vec<Value> = v["changes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| json!({"i": c["ix"]["i"], "j": c["ix"]["j"], "old": c["old_q"], "new": c["new_q"]}))
                .collect();
            json!({"op": "terrain_patch", "cid": cid,
                "footprint": {"cx_mm": f["center"]["x_mm"], "cy_mm": f["center"]["y_mm"],
                    "radius_mm": f["radius_mm"], "delta_mm": f["delta_mm"], "falloff": f["falloff"]},
                "changes": changes})
        }
    }
}

#[test]
#[ignore = "regenerates frozen fixtures; run on purpose only"]
fn regenerate_legacy_fixtures() {
    let rev = after_storm();
    let mut v1 = rev.to_json_pretty();
    v1.push('\n');
    std::fs::write(fixture_path("revision-v1-sample.json"), v1).unwrap();

    let v0 = json!({
        "version": 0,
        "id": rev.revision_id,
        "parent": rev.parent,
        "base": rev.base_hash,
        "name": rev.label,
        "edits": rev.commands.iter().map(v0_edit).collect::<Vec<_>>(),
        "saved_at": "2026-03-14T09:26:53Z",
    });
    let mut text = serde_json::to_string_pretty(&v0).unwrap();
    text.push('\n');
    std::fs::write(fixture_path("revision-v0-after-storm.json"), text).unwrap();
}
