//! Every validation rule, asserting the exact `field` it is reported on.

use crate::common::*;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::PointMm;
use gor_core::terrain::{MISSING_Q, SampleIx};
use gor_core::world::World;
use gor_scenario::{
    Draft, EditCommand, FieldError, MAX_PATCH_SAMPLES, SampleChange, TerrainFootprint,
    validate_command,
};
use std::sync::Arc;

fn check(cmd: &EditCommand) -> Result<(), Vec<FieldError>> {
    validate_command(&reference_world(), cmd)
}

fn fields(cmd: &EditCommand) -> Vec<String> {
    check(cmd)
        .unwrap_err()
        .into_iter()
        .map(|e| e.field)
        .collect()
}

fn only_error(cmd: &EditCommand) -> FieldError {
    let mut errs = check(cmd).unwrap_err();
    assert_eq!(errs.len(), 1, "{errs:?}");
    errs.remove(0)
}

fn new_entity(id: &str) -> Entity {
    Entity {
        id: eid(id),
        kind: EntityKind::Depot,
        name: "Depot".into(),
        pos: PointMm::from_m(200, 60),
        yaw_mdeg: 0,
        shape: Shape::Box {
            length_mm: 20_000,
            width_mm: 10_000,
            height_mm: 5_000,
        },
        status: EntityStatus::Intact,
    }
}

fn add(e: Entity) -> EditCommand {
    EditCommand::AddEntity {
        command_id: cid("c-add"),
        entity: e,
    }
}

fn footprint() -> TerrainFootprint {
    TerrainFootprint {
        center: PointMm::from_m(64, 64),
        radius_mm: 16_000,
        delta_mm: 100,
        falloff: gor_scenario::Falloff::Flat,
    }
}

fn patch(changes: Vec<SampleChange>) -> EditCommand {
    EditCommand::TerrainPatch {
        command_id: cid("c-patch"),
        footprint: footprint(),
        changes,
    }
}

/// A change of one sample of the reference world, planned against its real value.
fn change(w: &World, i: i64, j: i64, new_q: i16) -> SampleChange {
    let ix = SampleIx::new(i, j);
    SampleChange {
        ix,
        old_q: w.terrain.height_q(ix).unwrap(),
        new_q,
    }
}

#[test]
fn a_valid_command_of_every_kind_passes() {
    let w = reference_world();
    check(&add(new_entity("depot-1"))).unwrap();
    check(&move_to(
        "m",
        "tower-valley-yard",
        PointMm::from_m(10, 10),
        Some(45_000),
    ))
    .unwrap();
    check(&remove("r", "vy-vacant-house")).unwrap();
    check(&set_status("s", "tower-valley-yard", EntityStatus::Fallen)).unwrap();
    check(&close("c", "seg-041")).unwrap();
    check(&patch(vec![change(&w, 3, 3, 500)])).unwrap();
}

// ---- AddEntity ----------------------------------------------------------

#[test]
fn add_with_a_duplicate_id_is_rejected_on_id() {
    let e = only_error(&add(new_entity("tower-valley-yard")));
    assert_eq!(e.field, "id");
    assert!(e.message.contains("already exists"), "{}", e.message);
}

#[test]
fn add_with_invalid_geometry_names_the_shape_field() {
    let mut bad = new_entity("depot-1");
    bad.shape = Shape::Box {
        length_mm: 20_000,
        width_mm: 10_000,
        height_mm: 0,
    };
    assert_eq!(only_error(&add(bad)).field, "shape.height_mm");
    let mut bad = new_entity("depot-1");
    bad.shape = Shape::Box {
        length_mm: -5,
        width_mm: 10_000,
        height_mm: 1,
    };
    assert_eq!(only_error(&add(bad)).field, "shape.length_mm");
    let mut bad = new_entity("debris-9");
    bad.kind = EntityKind::Debris;
    bad.status = EntityStatus::Present;
    bad.shape = Shape::Pile {
        radius_mm: 3_000_000,
        height_mm: 1,
    };
    assert_eq!(only_error(&add(bad)).field, "shape.radius_mm");
}

#[test]
fn add_with_a_bad_yaw_or_status_names_that_field() {
    let mut bad = new_entity("depot-1");
    bad.yaw_mdeg = 360_000;
    assert_eq!(only_error(&add(bad)).field, "yaw_mdeg");
    let mut bad = new_entity("depot-1");
    bad.yaw_mdeg = -1;
    assert_eq!(only_error(&add(bad)).field, "yaw_mdeg");
    let mut bad = new_entity("depot-1");
    bad.status = EntityStatus::Fallen; // a depot cannot fall
    let e = only_error(&add(bad));
    assert_eq!(e.field, "status");
    assert!(e.message.contains("intact, damaged"), "{}", e.message);
}

#[test]
fn add_outside_the_loaded_terrain_is_rejected_on_pos() {
    for pos in [
        PointMm::from_m(-1, 60),
        PointMm::from_m(300, 60),
        PointMm::from_m(100, 129),
        PointMm::from_m(100, -1),
    ] {
        let mut e = new_entity("depot-1");
        e.pos = pos;
        assert_eq!(only_error(&add(e)).field, "pos", "{pos:?}");
    }
    // The very edge of the loaded terrain is still on it.
    let mut e = new_entity("depot-1");
    e.pos = PointMm::from_m(256, 128);
    check(&add(e)).unwrap();
}

#[test]
fn several_problems_are_all_reported_at_once() {
    let mut e = new_entity("tower-valley-yard");
    e.pos = PointMm::from_m(900, 900);
    e.yaw_mdeg = 400_000;
    assert_eq!(fields(&add(e)), ["id", "yaw_mdeg", "pos"]);
}

// ---- Move / Remove / SetStatus ------------------------------------------

#[test]
fn a_missing_entity_is_rejected_on_entity_id() {
    for cmd in [
        move_to("m", "ghost", PointMm::from_m(10, 10), None),
        remove("r", "ghost"),
        set_status("s", "ghost", EntityStatus::Fallen),
    ] {
        let e = only_error(&cmd);
        assert_eq!(e.field, "entity_id", "{cmd:?}");
        assert!(e.message.contains("ghost"), "{}", e.message);
    }
}

#[test]
fn a_status_the_kind_does_not_support_is_rejected_on_status_and_lists_the_supported_ones() {
    let e = only_error(&set_status("s", "tower-valley-yard", EntityStatus::Damaged));
    assert_eq!(e.field, "status");
    assert!(e.message.contains("standing, fallen"), "{}", e.message);
    let e = only_error(&set_status("s", "vy-vacant-house", EntityStatus::Fallen));
    assert_eq!(e.field, "status");
    assert!(e.message.contains("intact, damaged"), "{}", e.message);
    // Every kind rejects every status it does not declare.
    for kind in EntityKind::ALL {
        for status in [
            EntityStatus::Intact,
            EntityStatus::Damaged,
            EntityStatus::Standing,
            EntityStatus::Fallen,
            EntityStatus::Open,
            EntityStatus::Present,
        ] {
            let mut e = new_entity("probe");
            e.kind = kind;
            e.status = status;
            e.shape = Shape::Box {
                length_mm: 1_000,
                width_mm: 1_000,
                height_mm: 1_000,
            };
            let result = check(&add(e));
            if kind.supports(status) {
                result.unwrap();
            } else {
                assert_eq!(
                    result.unwrap_err()[0].field,
                    "status",
                    "{kind:?} {status:?}"
                );
            }
        }
    }
}

#[test]
fn moving_to_unloaded_terrain_or_a_bad_yaw_is_rejected() {
    assert_eq!(
        only_error(&move_to(
            "m",
            "tower-valley-yard",
            PointMm::from_m(257, 10),
            None
        ))
        .field,
        "pos"
    );
    assert_eq!(
        only_error(&move_to(
            "m",
            "tower-valley-yard",
            PointMm::from_m(10, -5),
            Some(0)
        ))
        .field,
        "pos"
    );
    assert_eq!(
        only_error(&move_to(
            "m",
            "tower-valley-yard",
            PointMm::from_m(10, 10),
            Some(360_000)
        ))
        .field,
        "yaw_mdeg"
    );
    assert_eq!(
        fields(&move_to("m", "ghost", PointMm::from_m(999, 10), Some(-4))),
        ["entity_id", "yaw_mdeg", "pos"]
    );
}

// ---- Segments -----------------------------------------------------------

#[test]
fn a_segment_on_no_route_is_rejected_on_segment_id() {
    for cmd in [close("c", "seg-999"), reopen("c", "seg-999")] {
        let e = only_error(&cmd);
        assert_eq!(e.field, "segment_id");
        assert!(e.message.contains("does not exist"), "{}", e.message);
    }
}

#[test]
fn closing_a_closed_segment_and_reopening_an_open_one_say_so() {
    let mut w = reference_world();
    let e = validate_command(&w, &reopen("c", "seg-041"))
        .unwrap_err()
        .remove(0);
    assert_eq!(e.field, "segment_id");
    assert!(e.message.contains("already open"), "{}", e.message);
    w.closed_segments.insert(sid("seg-041"));
    let e = validate_command(&w, &close("c", "seg-041"))
        .unwrap_err()
        .remove(0);
    assert_eq!(e.field, "segment_id");
    assert!(e.message.contains("already closed"), "{}", e.message);
    validate_command(&w, &reopen("c", "seg-041")).unwrap();
}

#[test]
fn an_object_overlapping_the_road_does_not_close_it() {
    // B2-3f: only an explicit closure closes a segment, whatever sits on the road.
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base, None);
    draft
        .apply(debris("c-1", "debris-1", PointMm::from_m(100, 64)))
        .unwrap(); // dead on the road
    draft
        .apply(set_status("c-2", "tower-valley-yard", EntityStatus::Fallen))
        .unwrap();
    assert!(draft.current().closed_segments.is_empty());
    assert!(!draft.current().is_segment_closed(&sid("seg-041")));
}

// ---- Terrain patches ----------------------------------------------------

#[test]
fn an_empty_patch_is_rejected_on_changes() {
    assert_eq!(only_error(&patch(vec![])).field, "changes");
}

#[test]
fn a_patch_over_100_000_samples_is_rejected_on_changes() {
    let many: Vec<SampleChange> = (0..=MAX_PATCH_SAMPLES as i64)
        .map(|k| SampleChange {
            ix: SampleIx::new(k, 0),
            old_q: 0,
            new_q: 1,
        })
        .collect();
    assert_eq!(many.len(), 100_001);
    let e = only_error(&patch(many));
    assert_eq!(e.field, "changes");
    assert!(e.message.contains("100000"), "{}", e.message);
    // 100,000 is allowed by this rule (the samples then fail on their own fields).
    let at_limit: Vec<SampleChange> = (0..MAX_PATCH_SAMPLES as i64)
        .map(|k| SampleChange {
            ix: SampleIx::new(k, 0),
            old_q: 0,
            new_q: 1,
        })
        .collect();
    assert!(
        check(&patch(at_limit))
            .unwrap_err()
            .iter()
            .all(|e| e.field != "changes")
    );
}

#[test]
fn a_sample_that_is_not_loaded_is_rejected_on_its_ix() {
    let w = reference_world();
    let cmd = patch(vec![
        change(&w, 3, 3, 500),
        SampleChange {
            ix: SampleIx::new(500, 500),
            old_q: 0,
            new_q: 1,
        },
    ]);
    assert_eq!(only_error(&cmd).field, "changes[1].ix");
}

#[test]
fn a_duplicate_sample_is_rejected_on_the_second_occurrence() {
    let w = reference_world();
    let cmd = patch(vec![
        change(&w, 3, 3, 500),
        change(&w, 4, 4, 500),
        change(&w, 3, 3, 600),
    ]);
    let e = only_error(&cmd);
    assert_eq!(e.field, "changes[2].ix");
    assert!(e.message.contains("more than once"), "{}", e.message);
}

#[test]
fn a_stale_patch_is_rejected_on_old_q() {
    let w = reference_world();
    let mut stale = change(&w, 5, 2, 500);
    stale.old_q += 1;
    let cmd = patch(vec![change(&w, 3, 3, 500), stale]);
    let e = only_error(&cmd);
    assert_eq!(e.field, "changes[1].old_q");
    assert!(e.message.contains("stale"), "{}", e.message);
}

#[test]
fn heights_outside_the_pack_range_or_reserved_are_rejected_on_new_q() {
    // Integers cannot be NaN or infinite; the equivalents are values outside the
    // pack's height range and the reserved "missing" value. Both are refused.
    let w = reference_world();
    for bad in [Z_MAX_Q + 1, Z_MIN_Q - 1, i16::MAX, i16::MIN + 1, MISSING_Q] {
        let e = only_error(&patch(vec![change(&w, 3, 3, bad)]));
        assert_eq!(e.field, "changes[0].new_q", "new_q = {bad}");
    }
    let e = only_error(&patch(vec![change(&w, 3, 3, MISSING_Q)]));
    assert!(e.message.contains("reserved"), "{}", e.message);
    // The limits themselves are legal.
    check(&patch(vec![change(&w, 3, 3, Z_MAX_Q)])).unwrap();
    check(&patch(vec![change(&w, 3, 3, Z_MIN_Q)])).unwrap();
}

#[test]
fn every_bad_sample_is_named_in_one_report_and_the_world_is_untouched() {
    let base = Arc::new(reference_world());
    let mut stale = change(&base, 5, 2, 500);
    stale.old_q -= 2;
    let cmd = patch(vec![
        change(&base, 3, 3, 500),
        stale,
        SampleChange {
            ix: SampleIx::new(500, 0),
            old_q: 0,
            new_q: 1,
        },
        change(&base, 6, 6, Z_MAX_Q + 1),
    ]);
    let mut draft = Draft::new(base.clone(), None);
    let errs = draft.apply(cmd).unwrap_err();
    let named: Vec<&str> = errs.iter().map(|e| e.field.as_str()).collect();
    assert_eq!(
        named,
        ["changes[1].old_q", "changes[2].ix", "changes[3].new_q"]
    );
    // All or nothing: the valid first sample was not applied either.
    assert_eq!(draft.current(), &*base);
    assert!(!draft.has_edits());
}

#[test]
fn stale_patches_from_the_brush_are_caught_once_the_terrain_moves_on() {
    let base = Arc::new(reference_world());
    let first = plan(
        &base,
        "p-1",
        PointMm::from_m(64, 64),
        32_000,
        1_000,
        gor_scenario::Falloff::Flat,
    );
    let overlapping = plan(
        &base,
        "p-2",
        PointMm::from_m(80, 64),
        32_000,
        -500,
        gor_scenario::Falloff::Flat,
    );
    let mut draft = Draft::new(base, None);
    draft.apply(first).unwrap();
    let errs = draft.apply(overlapping).unwrap_err();
    assert!(
        errs.iter()
            .all(|e| e.field.starts_with("changes[") && e.field.ends_with("].old_q")),
        "{errs:?}"
    );
}
